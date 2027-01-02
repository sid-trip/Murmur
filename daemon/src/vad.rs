use std::collections::VecDeque;

pub const FRAME_SAMPLES: usize = 320; // 20 ms @ 16 kHz
pub const PREROLL_SAMPLES: usize = 4_800; // 300 ms
pub const COOLDOWN_FRAMES: usize = 150; // 3.0 s
pub const PAUSE_COMMIT_FRAMES: usize = 40; // 800 ms (only split window on true sentence pauses)
pub const MAX_TRAILING_SILENCE_FRAMES: usize = 8; // 160 ms kept at chunk end
pub const MIN_CHUNK_SAMPLES: usize = 9_600; // 0.6 s
pub const SOFT_COMMIT_SAMPLES: usize = 160_000; // 10.0 s soft cap on brief inter-word gap
pub const MAX_CHUNK_SAMPLES: usize = 240_000; // 15.0 s hard cap
pub const MIN_FLUSH_SAMPLES: usize = 1_600; // 100 ms
const ONSET_DEBOUNCE_FRAMES: usize = 4; // 80 ms initial onset
const POST_COMMIT_ONSET_FRAMES: usize = 3; // 60 ms post-pause continuation (still rejects 2-frame clicks)
const CUE_BLANKING_FRAMES: usize = 20; // 400 ms post-start-cue VAD blanking

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenPhase {
    Idle,
    Listening,
    Speaking,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VadAction {
    Level { rms: f32, vad: bool },
    SpeechStarted,
    CommitChunk(Vec<f32>),
    CooldownExpired,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FlushResult {
    None,
    NoSpeech,
    Tail(Vec<f32>),
}

/// Adaptive RMS/ZCR VAD and chunking state machine for `16 kHz` mono audio.
pub struct VadStateMachine {
    phase: ListenPhase,
    noise_rms: f32,
    preroll: VecDeque<f32>,
    onset_buf: Vec<f32>,
    onset_frames: usize,
    listening_frames: usize,
    silence_frames: usize,
    speech_frames: usize,
    active_segment: Vec<f32>,
}

impl VadStateMachine {
    pub fn new() -> Self {
        Self {
            phase: ListenPhase::Idle,
            noise_rms: 0.008,
            preroll: VecDeque::with_capacity(PREROLL_SAMPLES + FRAME_SAMPLES),
            onset_buf: Vec::with_capacity(FRAME_SAMPLES * ONSET_DEBOUNCE_FRAMES),
            onset_frames: 0,
            listening_frames: 0,
            silence_frames: 0,
            speech_frames: 0,
            active_segment: Vec::new(),
        }
    }

    pub fn phase(&self) -> ListenPhase {
        self.phase
    }

    pub fn active_segment(&self) -> &[f32] {
        &self.active_segment
    }

    pub fn start_listening(&mut self) {
        self.reset_buffers();
        self.phase = ListenPhase::Listening;
        self.noise_rms = 0.008;
    }

    pub fn cancel(&mut self) {
        self.reset_buffers();
        self.phase = ListenPhase::Idle;
    }

    fn reset_buffers(&mut self) {
        self.preroll.clear();
        self.onset_buf.clear();
        self.onset_frames = 0;
        self.listening_frames = 0;
        self.silence_frames = 0;
        self.speech_frames = 0;
        self.active_segment.clear();
    }

    pub fn push_frame(&mut self, frame: &[f32], vad_rms: f32, ui_rms: f32) -> Vec<VadAction> {
        let mut actions = Vec::new();
        if self.phase == ListenPhase::Idle || frame.is_empty() {
            return actions;
        }

        let blanked =
            self.phase == ListenPhase::Listening && self.listening_frames < CUE_BLANKING_FRAMES;
        let is_speech = if blanked {
            false
        } else {
            let zcr = zero_crossing_rate(frame);
            self.classify_frame(vad_rms, zcr)
        };
        let ui_level = (ui_rms / 0.35).clamp(0.0, 1.0);
        actions.push(VadAction::Level {
            rms: ui_level,
            vad: is_speech,
        });

        match self.phase {
            ListenPhase::Idle => {}
            ListenPhase::Listening => {
                self.listening_frames += 1;
                if blanked {
                    // Seed noise estimate from tail of blanking (after start.wav finishes) if quiet.
                    if self.listening_frames >= 16 && vad_rms < 0.05 {
                        self.noise_rms = (0.75 * self.noise_rms + 0.25 * vad_rms).clamp(0.002, 0.15);
                    }
                    if self.listening_frames >= COOLDOWN_FRAMES {
                        self.reset_buffers();
                        self.phase = ListenPhase::Idle;
                        actions.push(VadAction::CooldownExpired);
                    }
                } else if is_speech {
                    self.onset_frames += 1;
                    self.onset_buf.extend_from_slice(frame);
                    if self.onset_frames >= ONSET_DEBOUNCE_FRAMES {
                        self.phase = ListenPhase::Speaking;
                        self.active_segment.clear();
                        self.active_segment.extend(self.preroll.iter().copied());
                        self.active_segment.extend_from_slice(&self.onset_buf);
                        self.preroll.clear();
                        self.onset_buf.clear();
                        self.speech_frames = self.onset_frames;
                        self.onset_frames = 0;
                        self.silence_frames = 0;
                        actions.push(VadAction::SpeechStarted);
                    }
                } else {
                    if !self.onset_buf.is_empty() {
                        self.push_preroll(&self.onset_buf.clone());
                        self.onset_buf.clear();
                        self.onset_frames = 0;
                    }
                    self.push_preroll(frame);
                    self.noise_rms = (0.85 * self.noise_rms + 0.15 * vad_rms).clamp(0.002, 0.15);

                    if self.listening_frames >= COOLDOWN_FRAMES {
                        self.reset_buffers();
                        self.phase = ListenPhase::Idle;
                        actions.push(VadAction::CooldownExpired);
                    }
                }
            }
            ListenPhase::Speaking => {
                self.active_segment.extend_from_slice(frame);
                if self.speech_frames < POST_COMMIT_ONSET_FRAMES {
                    if is_speech {
                        self.speech_frames += 1;
                        self.silence_frames = 0;
                    } else {
                        self.speech_frames = 0;
                        self.silence_frames += 1;
                        self.noise_rms =
                            (0.95 * self.noise_rms + 0.05 * vad_rms).clamp(0.002, 0.15);
                        if self.active_segment.len() > PREROLL_SAMPLES {
                            let excess = self.active_segment.len() - PREROLL_SAMPLES;
                            self.active_segment.drain(..excess);
                        }
                    }
                } else {
                    if is_speech {
                        self.silence_frames = 0;
                        self.speech_frames += 1;
                    } else {
                        self.silence_frames += 1;
                        self.noise_rms =
                            (0.95 * self.noise_rms + 0.05 * vad_rms).clamp(0.002, 0.15);
                    }

                    let pause_ready = self.silence_frames >= PAUSE_COMMIT_FRAMES
                        && self.active_segment.len() >= MIN_CHUNK_SAMPLES;
                    let soft_cap_hit =
                        !is_speech && self.active_segment.len() >= SOFT_COMMIT_SAMPLES;
                    let max_cap_hit = self.active_segment.len() >= MAX_CHUNK_SAMPLES;

                    if pause_ready || soft_cap_hit || max_cap_hit {
                        let mut chunk = std::mem::take(&mut self.active_segment);
                        let sil = self.silence_frames;
                        self.silence_frames = 0;
                        self.speech_frames = 0;
                        trim_trailing_silence(&mut chunk, sil);
                        actions.push(VadAction::CommitChunk(chunk));
                    }
                }
            }
        }

        actions
    }

    pub fn stop_and_flush(&mut self) -> FlushResult {
        match self.phase {
            ListenPhase::Idle => FlushResult::None,
            ListenPhase::Listening => {
                self.cancel();
                FlushResult::NoSpeech
            }
            ListenPhase::Speaking => {
                let has_speech = self.speech_frames >= POST_COMMIT_ONSET_FRAMES;
                let mut tail = std::mem::take(&mut self.active_segment);
                let sil = self.silence_frames;
                self.reset_buffers();
                self.phase = ListenPhase::Idle;
                if !has_speech || tail.is_empty() {
                    FlushResult::NoSpeech
                } else {
                    trim_trailing_silence(&mut tail, sil);
                    if tail.len() < MIN_FLUSH_SAMPLES {
                        tail.resize(MIN_FLUSH_SAMPLES, 0.0);
                    }
                    FlushResult::Tail(tail)
                }
            }
        }
    }

    pub fn silence_frames(&self) -> usize {
        self.silence_frames
    }

    pub fn should_boost_agc(&self, frame: &[f32], vad_rms: f32) -> bool {
        if self.phase != ListenPhase::Speaking {
            return false;
        }
        let zcr = zero_crossing_rate(frame);
        let soft_thresh = (self.noise_rms * 1.75).max(0.012);
        vad_rms > soft_thresh && (zcr <= 0.55 || vad_rms > 0.05)
    }

    fn classify_frame(&self, vad_rms: f32, zcr: f32) -> bool {
        let thresh = (self.noise_rms * 2.25).max(0.015);
        vad_rms > thresh && (zcr <= 0.55 || vad_rms > 0.06)
    }

    fn push_preroll(&mut self, samples: &[f32]) {
        for &s in samples {
            if self.preroll.len() >= PREROLL_SAMPLES {
                self.preroll.pop_front();
            }
            self.preroll.push_back(s);
        }
    }
}

impl Default for VadStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

fn trim_trailing_silence(samples: &mut Vec<f32>, silence_frames: usize) {
    let excess = silence_frames.saturating_sub(MAX_TRAILING_SILENCE_FRAMES) * FRAME_SAMPLES;
    if excess > 0 && samples.len() > FRAME_SAMPLES {
        let keep = samples.len().saturating_sub(excess).max(FRAME_SAMPLES);
        samples.truncate(keep);
    }
}

fn zero_crossing_rate(samples: &[f32]) -> f32 {
    if samples.len() < 2 {
        return 0.0;
    }
    let mut crossings = 0usize;
    for w in samples.windows(2) {
        if (w[0] >= 0.0) != (w[1] >= 0.0) {
            crossings += 1;
        }
    }
    crossings as f32 / (samples.len() - 1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_frame(amp: f32) -> Vec<f32> {
        (0..FRAME_SAMPLES)
            .map(|i| amp * (i as f32 * 0.15).sin())
            .collect()
    }

    fn silence_frame() -> Vec<f32> {
        vec![0.001_f32; FRAME_SAMPLES]
    }

    #[test]
    fn cooldown_after_3_seconds_silence() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let sil = silence_frame();
        let mut expired = false;
        for _ in 0..COOLDOWN_FRAMES {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if matches!(act, VadAction::CooldownExpired) {
                    expired = true;
                }
            }
        }
        assert!(expired);
        assert_eq!(vad.phase(), ListenPhase::Idle);
    }

    #[test]
    fn cue_blanking_ignores_early_echo_and_preserves_3s_cooldown() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let echo = tone_frame(0.25);

        for _ in 0..CUE_BLANKING_FRAMES {
            for act in vad.push_frame(&echo, 0.18, 0.18) {
                match act {
                    VadAction::Level { vad: is_vad, .. } => assert!(!is_vad),
                    VadAction::SpeechStarted | VadAction::CooldownExpired => {
                        panic!("unexpected action during cue blanking: {act:?}");
                    }
                    VadAction::CommitChunk(_) => {}
                }
            }
        }
        assert_eq!(vad.phase(), ListenPhase::Listening);

        let sil = silence_frame();
        let mut expired_at = None;
        for idx in 0..(COOLDOWN_FRAMES - CUE_BLANKING_FRAMES) {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if matches!(act, VadAction::CooldownExpired) {
                    expired_at = Some(CUE_BLANKING_FRAMES + idx + 1);
                }
            }
        }
        assert_eq!(expired_at, Some(COOLDOWN_FRAMES));
        assert_eq!(vad.phase(), ListenPhase::Idle);

        // Also confirm blanked high-RMS frames did not pollute preroll or active_segment.
        vad.start_listening();
        for _ in 0..CUE_BLANKING_FRAMES {
            vad.push_frame(&echo, 0.18, 0.18);
        }
        let sp = tone_frame(0.15);
        for _ in 0..42 {
            vad.push_frame(&sp, 0.11, 0.11);
        }
        assert_eq!(vad.phase(), ListenPhase::Speaking);
        let mut committed = None;
        for _ in 0..PAUSE_COMMIT_FRAMES {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if let VadAction::CommitChunk(chunk) = act {
                    committed = Some(chunk);
                }
            }
        }
        let chunk = committed.expect("pause >= PAUSE_COMMIT_FRAMES should commit chunk");
        assert_eq!(chunk.len(), (42 + MAX_TRAILING_SILENCE_FRAMES) * FRAME_SAMPLES);
    }

    #[test]
    fn speech_onset_prepends_preroll_and_commits_on_pause() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let sil = silence_frame();
        for _ in 0..(CUE_BLANKING_FRAMES + 20) {
            vad.push_frame(&sil, 0.001, 0.001);
        }

        let sp = tone_frame(0.15);
        let mut started = false;
        // 2 onset frames + 30 speech frames (640ms + 300ms preroll = 940ms >= 0.6s)
        for _ in 0..32 {
            for act in vad.push_frame(&sp, 0.11, 0.11) {
                if matches!(act, VadAction::SpeechStarted) {
                    started = true;
                }
            }
        }
        assert!(started);
        assert_eq!(vad.phase(), ListenPhase::Speaking);

        let mut committed = None;
        for _ in 0..PAUSE_COMMIT_FRAMES {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if let VadAction::CommitChunk(chunk) = act {
                    committed = Some(chunk);
                }
            }
        }
        let chunk = committed.expect("pause >= PAUSE_COMMIT_FRAMES should commit chunk");
        assert!(chunk.len() >= PREROLL_SAMPLES + 32 * FRAME_SAMPLES);
    }

    #[test]
    fn max_cap_forces_commit() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let sp = tone_frame(0.15);
        let mut commits = 0;
        for _ in 0..(CUE_BLANKING_FRAMES + (MAX_CHUNK_SAMPLES / FRAME_SAMPLES) + 10) {
            for act in vad.push_frame(&sp, 0.11, 0.11) {
                if matches!(act, VadAction::CommitChunk(_)) {
                    commits += 1;
                }
            }
        }
        assert_eq!(commits, 1);
    }

    #[test]
    fn stop_and_flush_pads_short_tail_and_handles_listening() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        assert_eq!(vad.stop_and_flush(), FlushResult::NoSpeech);

        vad.start_listening();
        let sil = silence_frame();
        for _ in 0..CUE_BLANKING_FRAMES {
            vad.push_frame(&sil, 0.001, 0.001);
        }
        let sp = tone_frame(0.15);
        // Trigger speaking (no prior preroll -> 1280 samples < 1600)
        for _ in 0..ONSET_DEBOUNCE_FRAMES {
            vad.push_frame(&sp, 0.11, 0.11);
        }
        match vad.stop_and_flush() {
            FlushResult::Tail(t) => assert_eq!(t.len(), MIN_FLUSH_SAMPLES),
            other => panic!("unexpected flush result: {other:?}"),
        }
        assert_eq!(vad.phase(), ListenPhase::Idle);
    }

    #[test]
    fn soft_cap_commits_on_brief_gap() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let sil = silence_frame();
        for _ in 0..CUE_BLANKING_FRAMES {
            vad.push_frame(&sil, 0.001, 0.001);
        }
        let sp = tone_frame(0.15);
        for _ in 0..(SOFT_COMMIT_SAMPLES / FRAME_SAMPLES) {
            vad.push_frame(&sp, 0.11, 0.11);
        }
        let mut committed = None;
        for act in vad.push_frame(&sil, 0.001, 0.001) {
            if let VadAction::CommitChunk(chunk) = act {
                committed = Some(chunk);
            }
        }
        let chunk = committed.expect("brief gap at >= SOFT_COMMIT_SAMPLES should commit chunk");
        assert!(chunk.len() >= SOFT_COMMIT_SAMPLES);
    }

    #[test]
    fn noisy_room_silence_does_not_false_trigger_or_block_pause() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let room = tone_frame(0.032); // ~0.023 RMS room noise (matches measured mic floor)
        for _ in 0..16 {
            vad.push_frame(&room, 0.001, 0.001);
        }
        for _ in 16..COOLDOWN_FRAMES {
            for act in vad.push_frame(&room, 0.023, 0.125) {
                assert!(!matches!(act, VadAction::SpeechStarted));
            }
        }
        assert_eq!(vad.phase(), ListenPhase::Idle);

        vad.start_listening();
        for _ in 0..16 {
            vad.push_frame(&room, 0.001, 0.001);
        }
        for _ in 16..30 {
            vad.push_frame(&room, 0.023, 0.125);
        }
        let sp = tone_frame(0.14);
        for _ in 0..32 {
            vad.push_frame(&sp, 0.095, 0.13);
        }
        assert_eq!(vad.phase(), ListenPhase::Speaking);
        let mut committed = false;
        for _ in 0..PAUSE_COMMIT_FRAMES {
            for act in vad.push_frame(&room, 0.023, 0.125) {
                if matches!(act, VadAction::CommitChunk(_)) {
                    committed = true;
                }
            }
        }
        assert!(committed, "pause in noisy room must commit chunk");
    }

    #[test]
    fn silence_after_pause_commit_does_not_emit_empty_chunks_or_tail() {
        let mut vad = VadStateMachine::new();
        vad.start_listening();
        let sil = silence_frame();
        for _ in 0..CUE_BLANKING_FRAMES {
            vad.push_frame(&sil, 0.001, 0.001);
        }
        let sp = tone_frame(0.15);
        for _ in 0..32 {
            vad.push_frame(&sp, 0.11, 0.11);
        }
        let mut first_commits = 0;
        for _ in 0..PAUSE_COMMIT_FRAMES {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if matches!(act, VadAction::CommitChunk(_)) {
                    first_commits += 1;
                }
            }
        }
        assert_eq!(first_commits, 1);

        // 4 seconds of silence + a 2-frame click (< ONSET_DEBOUNCE_FRAMES) must not commit or pad tail.
        let mut spurious_commits = 0;
        for _ in 0..100 {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if matches!(act, VadAction::CommitChunk(_)) {
                    spurious_commits += 1;
                }
            }
        }
        for _ in 0..2 {
            vad.push_frame(&sp, 0.11, 0.11);
        }
        for _ in 0..100 {
            for act in vad.push_frame(&sil, 0.001, 0.001) {
                if matches!(act, VadAction::CommitChunk(_)) {
                    spurious_commits += 1;
                }
            }
        }
        assert_eq!(spurious_commits, 0);
        assert!(vad.active_segment().len() <= PREROLL_SAMPLES);
        assert_eq!(vad.stop_and_flush(), FlushResult::NoSpeech);
    }
}
