use anyhow::{bail, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Downmixes multi-channel audio and resamples to `16 kHz` mono `f32`.
pub struct DownmixResampler {
    channels: usize,
    // For integer decimation (e.g. 48000 -> 16000, factor 3)
    decim_factor: Option<usize>,
    decim_acc: f32,
    decim_count: usize,
    // For fractional linear interpolation (e.g. 44100 -> 16000)
    step: f64,
    pos: f64,
    prev_sample: f32,
    has_prev: bool,
}

impl DownmixResampler {
    pub fn new(src_rate: u32, channels: u16) -> Self {
        let channels = (channels as usize).max(1);
        let decim_factor = if src_rate >= TARGET_SAMPLE_RATE && src_rate % TARGET_SAMPLE_RATE == 0 {
            Some((src_rate / TARGET_SAMPLE_RATE) as usize)
        } else {
            None
        };
        Self {
            channels,
            decim_factor,
            decim_acc: 0.0,
            decim_count: 0,
            step: src_rate as f64 / TARGET_SAMPLE_RATE as f64,
            pos: 0.0,
            prev_sample: 0.0,
            has_prev: false,
        }
    }

    pub fn process_interleaved<T: Sample>(&mut self, input: &[T], out: &mut Vec<f32>)
    where
        f32: FromSample<T>,
    {
        let ch = self.channels;
        let frames = input.len() / ch;
        if frames == 0 {
            return;
        }

        if let Some(factor) = self.decim_factor {
            if factor == 1 {
                for frame in input.chunks_exact(ch) {
                    out.push(downmix_frame(frame));
                }
                return;
            }
            for frame in input.chunks_exact(ch) {
                self.decim_acc += downmix_frame(frame);
                self.decim_count += 1;
                if self.decim_count == factor {
                    out.push(self.decim_acc / factor as f32);
                    self.decim_acc = 0.0;
                    self.decim_count = 0;
                }
            }
            return;
        }

        // General linear-interpolation resampler for arbitrary sample rates (e.g. 44.1 kHz).
        let mut mono = Vec::with_capacity(frames);
        for frame in input.chunks_exact(ch) {
            mono.push(downmix_frame(frame));
        }

        if !self.has_prev {
            self.prev_sample = mono[0];
            self.has_prev = true;
        }

        let len = mono.len() as f64;
        while self.pos < len {
            let idx = self.pos.floor() as isize;
            let frac = (self.pos - idx as f64) as f32;
            let s0 = if idx <= 0 {
                self.prev_sample
            } else {
                mono[(idx - 1) as usize]
            };
            let s1 = mono[(idx as usize).min(mono.len() - 1)];
            out.push(s0 + (s1 - s0) * frac);
            self.pos += self.step;
        }
        self.pos -= len;
        self.prev_sample = *mono.last().unwrap();
    }
}

#[inline]
fn downmix_frame<T: Sample>(frame: &[T]) -> f32
where
    f32: FromSample<T>,
{
    if frame.len() == 1 {
        return f32::from_sample(frame[0]);
    }
    let mut sum = 0.0_f32;
    for &s in frame {
        sum += f32::from_sample(s);
    }
    sum / frame.len() as f32
}

/// Software AGC with `-18 dBFS` target, `-50 dBFS` noise gate, `+20 dB` max gain,
/// `50 ms` attack / `400 ms` release, and `tanh` soft limiter at `-1.0 dBFS`.
pub struct Agc {
    gain: f32,
    target_rms: f32,
    noise_floor: f32,
    min_gain: f32,
    max_gain: f32,
    limiter_ceil: f32,
}

impl Agc {
    pub fn new() -> Self {
        Self {
            gain: 1.0,
            target_rms: db_to_lin(-18.0),
            noise_floor: db_to_lin(-50.0),
            min_gain: db_to_lin(-12.0),
            max_gain: db_to_lin(20.0),
            limiter_ceil: db_to_lin(-1.0),
        }
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    #[cfg(test)]
    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    /// Processes a mono `16 kHz` frame in-place and returns the post-AGC RMS.
    pub fn process_frame(&mut self, samples: &mut [f32]) -> f32 {
        self.process_frame_gated(samples, true)
    }

    /// Processes a mono `16 kHz` frame, updating upward AGC gain only when `allow_boost` is true.
    pub fn process_frame_gated(&mut self, samples: &mut [f32], allow_boost: bool) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }

        let dt = samples.len() as f32 / TARGET_SAMPLE_RATE as f32;
        let in_rms = rms(samples);

        if allow_boost && in_rms > self.noise_floor {
            let desired = (self.target_rms / in_rms).clamp(self.min_gain, self.max_gain);
            let tau = if desired < self.gain { 0.050 } else { 0.400 };
            let alpha = 1.0 - (-dt / tau).exp();
            self.gain += alpha * (desired - self.gain);
        } else {
            // Decay toward unity during silence/noise so pre-roll and pauses aren't boosted to -18 dBFS.
            let tau = if allow_boost { 2.0 } else { 0.8 };
            let alpha = 1.0 - (-dt / tau).exp();
            self.gain += alpha * (1.0 - self.gain);
        }

        let g = self.gain;
        let ceil = self.limiter_ceil;
        let mut out_sq = 0.0_f32;
        for s in samples.iter_mut() {
            let scaled = *s * g;
            let limited = ceil * (scaled / ceil).tanh();
            *s = limited;
            out_sq += limited * limited;
        }
        (out_sq / samples.len() as f32).sqrt()
    }
}

impl Default for Agc {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

#[inline]
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|&s| s * s).sum();
    (sum_sq / samples.len() as f32).sqrt()
}

/// 1-pole ~270 Hz high-pass filter for pre-AGC VAD energy (rejects room/fan rumble).
pub struct VadHighPass {
    prev_in: f32,
    prev_out: f32,
}

impl VadHighPass {
    pub fn new() -> Self {
        Self {
            prev_in: 0.0,
            prev_out: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.prev_in = 0.0;
        self.prev_out = 0.0;
    }

    pub fn frame_rms(&mut self, samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let mut sum_sq = 0.0_f32;
        for &x in samples {
            let y = 0.90 * (self.prev_out + x - self.prev_in);
            self.prev_in = x;
            self.prev_out = y;
            sum_sq += y * y;
        }
        (sum_sq / samples.len() as f32).sqrt()
    }
}

/// Active PipeWire audio capture session feeding a lock-free SPSC ring buffer.
pub struct CaptureHandle {
    _stream: Stream,
    consumer: HeapCons<f32>,
    dropped: Arc<AtomicBool>,
}

impl CaptureHandle {
    pub fn start() -> Result<Self> {
        let host = cpal::host_from_id(cpal::HostId::PipeWire)
            .unwrap_or_else(|_| cpal::default_host());
        let device = host
            .default_input_device()
            .context("no PipeWire/default input microphone found")?;
        let supported = device
            .default_input_config()
            .context("failed to query default input config")?;

        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let src_rate = config.sample_rate;
        let channels = config.channels;

        let rb = HeapRb::<f32>::new(TARGET_SAMPLE_RATE as usize * 4);
        let (producer, consumer) = rb.split();
        let dropped = Arc::new(AtomicBool::new(false));
        let dropped_flag = Arc::clone(&dropped);

        let stream = match sample_format {
            SampleFormat::F32 => build_input_stream::<f32>(&device, config, src_rate, channels, producer, dropped_flag)?,
            SampleFormat::I16 => build_input_stream::<i16>(&device, config, src_rate, channels, producer, dropped_flag)?,
            SampleFormat::U16 => build_input_stream::<u16>(&device, config, src_rate, channels, producer, dropped_flag)?,
            SampleFormat::I32 => build_input_stream::<i32>(&device, config, src_rate, channels, producer, dropped_flag)?,
            SampleFormat::F64 => build_input_stream::<f64>(&device, config, src_rate, channels, producer, dropped_flag)?,
            other => bail!("unsupported input sample format: {other:?}"),
        };

        stream.play().context("failed to start PipeWire capture stream")?;

        Ok(Self {
            _stream: stream,
            consumer,
            dropped,
        })
    }

    pub fn drain_into(&mut self, dst: &mut Vec<f32>) -> usize {
        let mut tmp = [0.0_f32; 1024];
        let mut total = 0;
        loop {
            let n = self.consumer.pop_slice(&mut tmp);
            if n == 0 {
                break;
            }
            dst.extend_from_slice(&tmp[..n]);
            total += n;
        }
        total
    }

    pub fn take_dropped_flag(&self) -> bool {
        self.dropped.swap(false, Ordering::Relaxed)
    }
}

fn build_input_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    src_rate: u32,
    channels: u16,
    mut producer: HeapProd<f32>,
    dropped: Arc<AtomicBool>,
) -> Result<Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let mut resampler = DownmixResampler::new(src_rate, channels);
    let mut scratch = Vec::with_capacity(2048);

    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            scratch.clear();
            resampler.process_interleaved(data, &mut scratch);
            let pushed = producer.push_slice(&scratch);
            if pushed < scratch.len() {
                dropped.store(true, Ordering::Relaxed);
            }
        },
        |err| {
            eprintln!("[audio] input stream error: {err}");
        },
        None,
    )?;

    Ok(stream)
}

#[derive(Debug, Clone, Copy)]
pub enum SoundCue {
    Start,
    End,
}

/// Plays `assets/sounds/start.wav` or `end.wav` asynchronously via `pw-play`.
pub fn play_sound_cue(cue: SoundCue) {
    let filename = match cue {
        SoundCue::Start => "start.wav",
        SoundCue::End => "end.wav",
    };
    let Some(path) = find_sound_asset(filename) else {
        return;
    };

    tokio::spawn(async move {
        let _ = tokio::process::Command::new("pw-play")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    });
}

fn find_sound_asset(filename: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets/sounds").join(filename));
            candidates.push(dir.join("../assets/sounds").join(filename));
            candidates.push(dir.join("../../assets/sounds").join(filename));
            candidates.push(dir.join("../../../assets/sounds").join(filename));
        }
    }
    candidates.push(PathBuf::from("assets/sounds").join(filename));
    candidates.push(PathBuf::from("../assets/sounds").join(filename));
    candidates.push(
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets/sounds")).join(filename),
    );
    candidates.into_iter().find(|p| p.is_file())
}

/// Minimal RIFF/WAV loader (PCM `i16` or IEEE `f32`) converting to `16 kHz` mono `f32`.
pub fn load_wav_mono_16k(path: &Path) -> Result<Vec<f32>> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read WAV file {}", path.display()))?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!("invalid RIFF/WAVE header in {}", path.display());
    }

    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body_start = pos + 8;
        let body_end = (body_start + size).min(bytes.len());

        if id == b"fmt " && body_end - body_start >= 16 {
            let fmt = &bytes[body_start..body_end];
            audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[body_start..body_end]);
            break;
        }

        pos = body_start + size + (size & 1);
    }

    let raw = data_slice.context("WAV file missing data chunk")?;
    if channels == 0 || sample_rate == 0 {
        bail!("WAV file missing valid fmt chunk");
    }

    let mut resampler = DownmixResampler::new(sample_rate, channels);
    let mut out = Vec::new();

    match (audio_format, bits_per_sample) {
        (1, 16) => {
            let samples: Vec<i16> = raw
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            resampler.process_interleaved(&samples, &mut out);
        }
        (3, 32) => {
            let samples: Vec<f32> = raw
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            resampler.process_interleaved(&samples, &mut out);
        }
        _ => bail!(
            "unsupported WAV format (format={audio_format}, bits={bits_per_sample})"
        ),
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_48k_stereo_to_16k_mono() {
        let mut r = DownmixResampler::new(48_000, 2);
        // 6 stereo frames at 48kHz -> 2 mono samples at 16kHz
        let input = [
            0.3_f32, 0.3, 0.3, 0.3, 0.3, 0.3, // avg 0.3
            -0.6, 0.0, -0.6, 0.0, -0.6, 0.0, // avg -0.3
        ];
        let mut out = Vec::new();
        r.process_interleaved(&input, &mut out);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.3).abs() < 1e-6);
        assert!((out[1] + 0.3).abs() < 1e-6);
    }

    #[test]
    fn resampler_44k1_mono_length() {
        let mut r = DownmixResampler::new(44_100, 1);
        let input = vec![0.1_f32; 44_100];
        let mut out = Vec::new();
        r.process_interleaved(&input, &mut out);
        assert!((out.len() as i32 - 16_000).abs() <= 2);
        assert!(out.iter().all(|&s| (s - 0.1).abs() < 1e-5));
    }

    #[test]
    fn agc_boosts_quiet_and_limits_loud() {
        let mut agc = Agc::new();
        let quiet_amp = db_to_lin(-35.0);
        let mut quiet_frame = vec![0.0_f32; 320];
        for (i, s) in quiet_frame.iter_mut().enumerate() {
            *s = quiet_amp * ((i as f32 * 0.2).sin()) * 1.414;
        }
        for _ in 0..40 {
            let mut f = quiet_frame.clone();
            let out_rms = agc.process_frame(&mut f);
            assert!(out_rms > 0.0);
        }
        assert!(agc.current_gain() > 3.0, "gain={}", agc.current_gain());

        // Loud burst must never exceed -1.0 dBFS ceiling.
        let mut loud = vec![2.5_f32; 320];
        agc.process_frame(&mut loud);
        let ceil = db_to_lin(-1.0);
        assert!(loud.iter().all(|&s| s.abs() <= ceil + 1e-6));
    }

    #[test]
    fn agc_gated_ignores_room_noise_without_boost() {
        let mut agc = Agc::new();
        // ~0.030 RMS room noise (well above -50 dBFS noise_floor)
        let noise_amp = 0.030 * 1.414;
        let frame: Vec<f32> = (0..320)
            .map(|i| noise_amp * (i as f32 * 0.25).sin())
            .collect();
        for _ in 0..50 {
            let mut f = frame.clone();
            let out_rms = agc.process_frame_gated(&mut f, false);
            assert!(out_rms < 0.04, "ungated boost leaked on silence: {out_rms}");
        }
        assert!((agc.current_gain() - 1.0).abs() < 1e-5);
    }
}
