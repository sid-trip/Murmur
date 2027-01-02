mod audio;
mod inject;
mod ipc;
mod portal;
mod semantic;
mod stt;
mod vad;

use anyhow::{Context, Result};
use audio::{load_wav_mono_16k, play_sound_cue, Agc, CaptureHandle, SoundCue, VadHighPass};
use inject::TextInjector;
use ipc::{
    socket_path, ClientCommand, DaemonEvent, DaemonState, DismissAnimation, EventBus, StateReason,
};
use semantic::SemanticScorer;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use stt::{ModelPaths, ParakeetEngine, StreamDiff, StreamEdit};
use tokio::sync::{mpsc, oneshot};
use vad::{FlushResult, ListenPhase, VadAction, VadStateMachine, FRAME_SAMPLES};

const MIN_PREVIEW_SAMPLES: usize = 16_000; // 1.0 s (300 ms pre-roll + 700 ms speech)
const PREVIEW_HOP_SAMPLES: usize = 5_600; // 350 ms

enum InferRequest {
    Preview {
        session_id: u64,
        window_id: u64,
        samples: Vec<f32>,
    },
    Commit {
        session_id: u64,
        window_id: u64,
        samples: Vec<f32>,
    },
    Finalize {
        tail: Vec<f32>,
        reply: oneshot::Sender<Result<String>>,
    },
}

enum InferOutput {
    Preview {
        session_id: u64,
        window_id: u64,
        text: String,
    },
    Commit {
        session_id: u64,
        window_id: u64,
        text: String,
    },
}

fn spawn_inference_worker(
    mut engine: ParakeetEngine,
    out_tx: mpsc::Sender<InferOutput>,
    active_session: Arc<AtomicU64>,
) -> mpsc::Sender<InferRequest> {
    let (tx, mut rx) = mpsc::channel::<InferRequest>(32);
    std::thread::Builder::new()
        .name("murmur-infer".into())
        .spawn(move || {
            while let Some(req) = rx.blocking_recv() {
                match req {
                    InferRequest::Preview {
                        session_id,
                        window_id,
                        samples,
                    } => {
                        let text = if session_id != active_session.load(Ordering::Relaxed) {
                            String::new()
                        } else {
                            match engine.transcribe(&samples) {
                                Ok(t) => t,
                                Err(err) => {
                                    eprintln!("[stt] preview inference error: {err:#}");
                                    String::new()
                                }
                            }
                        };
                        let _ = out_tx.blocking_send(InferOutput::Preview {
                            session_id,
                            window_id,
                            text,
                        });
                    }
                    InferRequest::Commit {
                        session_id,
                        window_id,
                        samples,
                    } => {
                        if session_id != active_session.load(Ordering::Relaxed) {
                            continue;
                        }
                        match engine.transcribe(&samples) {
                            Ok(text) => {
                                let _ = out_tx.blocking_send(InferOutput::Commit {
                                    session_id,
                                    window_id,
                                    text,
                                });
                            }
                            Err(err) => eprintln!("[stt] commit inference error: {err:#}"),
                        }
                    }
                    InferRequest::Finalize { tail, reply } => {
                        let res = if tail.is_empty() {
                            Ok(String::new())
                        } else {
                            engine.transcribe(&tail)
                        };
                        let _ = reply.send(res);
                    }
                }
            }
        })
        .expect("failed to spawn inference thread");
    tx
}

async fn inject_edit(
    session_chars: &mut usize,
    edit: StreamEdit,
    injector: &TextInjector,
    events: &EventBus,
    tag: &str,
) {
    let added = edit.append.chars().count();
    *session_chars = session_chars.saturating_sub(edit.backspaces) + added;
    match injector.replace(edit.backspaces, edit.append).await {
        Ok(method) => eprintln!(
            "[{tag}] bs={} +{added} chars ({method:?})",
            edit.backspaces
        ),
        Err(err) => {
            eprintln!("[{tag}] inject error: {err:#}");
            events.emit(DaemonEvent::Error {
                code: "portal_denied".into(),
                message: err.to_string(),
            });
        }
    }
}

async fn handle_infer_output(
    out: InferOutput,
    session_id: u64,
    stream_window_id: &mut u64,
    preview_in_flight: &mut bool,
    diff: &mut StreamDiff,
    semantic: Option<&mut SemanticScorer>,
    events: &EventBus,
) {
    match out {
        InferOutput::Preview {
            session_id: sid,
            window_id: wid,
            text,
        } => {
            *preview_in_flight = false;
            if sid == session_id && wid == *stream_window_id {
                let step = diff.step(&text, false);
                events.emit(DaemonEvent::Preview { text: step.draft });
            }
        }
        InferOutput::Commit {
            session_id: sid,
            window_id: wid,
            text,
        } => {
            if sid == session_id && wid == *stream_window_id {
                let step = diff.step_with(&text, true, semantic);
                events.emit(DaemonEvent::Preview { text: step.draft });
                *stream_window_id += 1;
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--smoke") {
        let wav_path = args
            .get(2)
            .context("usage: murmurd --smoke <wav_path>")?;
        return run_smoke_test(Path::new(wav_path));
    }

    let sock_path = socket_path();
    let lock_path = sock_path.with_extension("lock");
    let _instance_lock = acquire_instance_lock(&lock_path)?;

    let model_paths = ModelPaths::discover()?;
    let t0 = Instant::now();
    let engine = ParakeetEngine::load(&model_paths)?;
    eprintln!(
        "[stt] pv2 loaded in {:.2}s (RSS: {} MB)",
        t0.elapsed().as_secs_f64(),
        read_vm_rss_mb().unwrap_or(0)
    );
    let mut semantic = SemanticScorer::try_load_with_env(Some(engine.ort_env()));

    let (out_tx, mut out_rx) = mpsc::channel::<InferOutput>(32);
    let active_session = Arc::new(AtomicU64::new(1));
    let infer_tx = spawn_inference_worker(engine, out_tx, Arc::clone(&active_session));
    let events = EventBus::new();
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<ClientCommand>(32);

    portal::init_app_identity().await;
    portal::spawn_global_shortcuts(cmd_tx.clone());
    let injector = TextInjector::spawn(true);

    let server_sock = sock_path.clone();
    let server_cmd_tx = cmd_tx.clone();
    let server_events = events.clone();
    tokio::spawn(async move {
        if let Err(err) = ipc::run_server(&server_sock, server_cmd_tx, server_events).await {
            eprintln!("[ipc] server error: {err:#}");
        }
    });
    eprintln!("[ipc] listening on {}", sock_path.display());

    let mut capture: Option<CaptureHandle> = None;
    let mut vad_hp = VadHighPass::new();
    let mut agc = Agc::new();
    let mut vad = VadStateMachine::new();
    let mut diff = StreamDiff::default();
    let mut raw_pcm: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 8);
    let mut session_id: u64 = 1;
    let mut vad_window_id: u64 = 1;
    let mut stream_window_id: u64 = 1;
    let mut preview_in_flight = false;
    let mut last_preview_samples: usize = 0;
    let mut session_chars: usize = 0;

    let mut audio_tick = tokio::time::interval(Duration::from_millis(10));
    audio_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
            Some(out) = out_rx.recv() => {
                if vad.phase() != ListenPhase::Idle {
                    handle_infer_output(
                        out,
                        session_id,
                        &mut stream_window_id,
                        &mut preview_in_flight,
                        &mut diff,
                        semantic.as_mut(),
                        &events,
                    )
                    .await;
                } else if matches!(out, InferOutput::Preview { .. }) {
                    preview_in_flight = false;
                }
            }
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    ClientCommand::Quit => break,
                    ClientCommand::Cancel => {
                        capture.take();
                        raw_pcm.clear();
                        if vad.phase() != ListenPhase::Idle {
                            vad.cancel();
                            session_id += 1;
                            active_session.store(session_id, Ordering::Relaxed);
                            diff.reset_session();
                            preview_in_flight = false;
                            last_preview_samples = 0;
                            session_chars = 0;
                            events.emit(DaemonEvent::Dismiss {
                                animation: DismissAnimation::Fade,
                                chars: 0,
                            });
                            events.emit(DaemonEvent::State {
                                state: DaemonState::Idle,
                                reason: StateReason::Done,
                            });
                        }
                    }
                    ClientCommand::Toggle => {
                        match vad.phase() {
                            ListenPhase::Idle => {
                                match CaptureHandle::start() {
                                    Ok(cap) => {
                                        capture = Some(cap);
                                        vad_hp.reset();
                                        agc.reset();
                                        raw_pcm.clear();
                                        session_id += 1;
                                        active_session.store(session_id, Ordering::Relaxed);
                                        vad_window_id = 1;
                                        stream_window_id = 1;
                                        diff.reset_session();
                                        preview_in_flight = false;
                                        last_preview_samples = 0;
                                        session_chars = 0;
                                        vad.start_listening();
                                        play_sound_cue(SoundCue::Start);
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Listening,
                                            reason: StateReason::Hotkey,
                                        });
                                    }
                                    Err(err) => {
                                        eprintln!("[audio] capture start failed: {err:#}");
                                        events.emit(DaemonEvent::Error {
                                            code: "audio_unavailable".into(),
                                            message: err.to_string(),
                                        });
                                        events.emit(DaemonEvent::Dismiss {
                                            animation: DismissAnimation::Fade,
                                            chars: 0,
                                        });
                                    }
                                }
                            }
                            ListenPhase::Listening | ListenPhase::Speaking => {
                                if let Some(mut cap) = capture.take() {
                                    cap.drain_into(&mut raw_pcm);
                                }
                                drain_frames(
                                    &mut raw_pcm,
                                    &mut vad_hp,
                                    &mut agc,
                                    &mut vad,
                                    session_id,
                                    &mut vad_window_id,
                                    &mut last_preview_samples,
                                    &infer_tx,
                                    &events,
                                )
                                .await;
                                raw_pcm.clear();

                                let was_speaking = vad.phase() == ListenPhase::Speaking;
                                let tail = match vad.stop_and_flush() {
                                    FlushResult::Tail(t) => Some(t),
                                    FlushResult::None | FlushResult::NoSpeech if was_speaking => Some(Vec::new()),
                                    FlushResult::None | FlushResult::NoSpeech => None,
                                };

                                match tail {
                                    None => {
                                        session_id += 1;
                                        active_session.store(session_id, Ordering::Relaxed);
                                        diff.reset_session();
                                        preview_in_flight = false;
                                        last_preview_samples = 0;
                                        session_chars = 0;
                                        events.emit(DaemonEvent::Dismiss {
                                            animation: DismissAnimation::Fade,
                                            chars: 0,
                                        });
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Idle,
                                            reason: StateReason::Done,
                                        });
                                    }
                                    Some(tail) => {
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Finalizing,
                                            reason: StateReason::Hotkey,
                                        });

                                        let (reply_tx, reply_rx) = oneshot::channel();
                                        let _ = infer_tx
                                            .send(InferRequest::Finalize {
                                                tail,
                                                reply: reply_tx,
                                            })
                                            .await;

                                        let tail_text = match reply_rx.await {
                                            Ok(Ok(t)) => t,
                                            Ok(Err(err)) => {
                                                eprintln!("[stt] finalize error: {err:#}");
                                                String::new()
                                            }
                                            Err(_) => String::new(),
                                        };

                                        while let Ok(out) = out_rx.try_recv() {
                                            handle_infer_output(
                                                out,
                                                session_id,
                                                &mut stream_window_id,
                                                &mut preview_in_flight,
                                                &mut diff,
                                                semantic.as_mut(),
                                                &events,
                                            )
                                            .await;
                                        }
                                        let _ = diff.step_with(&tail_text, true, semantic.as_mut());
                                        let raw_session = diff.take_session_text();
                                        events.emit(DaemonEvent::Preview { text: String::new() });

                                        if !raw_session.is_empty() {
                                            inject_edit(
                                                &mut session_chars,
                                                StreamEdit {
                                                    backspaces: 0,
                                                    append: raw_session,
                                                },
                                                &injector,
                                                &events,
                                                "finalize",
                                            )
                                            .await;
                                        }

                                        let total_chars = session_chars;
                                        diff.reset_session();
                                        preview_in_flight = false;
                                        last_preview_samples = 0;
                                        session_chars = 0;
                                        play_sound_cue(SoundCue::End);
                                        events.emit(DaemonEvent::Dismiss {
                                            animation: DismissAnimation::Drop,
                                            chars: total_chars,
                                        });
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Idle,
                                            reason: StateReason::Done,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ = audio_tick.tick(), if capture.is_some() => {
                if let Some(cap) = capture.as_mut() {
                    if cap.take_dropped_flag() {
                        eprintln!("[audio] warning: ring buffer overflow dropped frames");
                    }
                    cap.drain_into(&mut raw_pcm);
                }

                let expired = drain_frames(
                    &mut raw_pcm,
                    &mut vad_hp,
                    &mut agc,
                    &mut vad,
                    session_id,
                    &mut vad_window_id,
                    &mut last_preview_samples,
                    &infer_tx,
                    &events,
                )
                .await;

                if expired {
                    capture.take();
                    raw_pcm.clear();
                    session_id += 1;
                    active_session.store(session_id, Ordering::Relaxed);
                    diff.reset_session();
                    preview_in_flight = false;
                    last_preview_samples = 0;
                    session_chars = 0;
                    events.emit(DaemonEvent::Dismiss {
                        animation: DismissAnimation::Fade,
                        chars: 0,
                    });
                    events.emit(DaemonEvent::State {
                        state: DaemonState::Idle,
                        reason: StateReason::Cooldown,
                    });
                } else if !preview_in_flight
                    && vad.phase() == ListenPhase::Speaking
                    && vad.silence_frames() <= 4
                {
                    let seg_len = vad.active_segment().len();
                    if seg_len >= MIN_PREVIEW_SAMPLES
                        && (last_preview_samples == 0
                            || seg_len.saturating_sub(last_preview_samples) >= PREVIEW_HOP_SAMPLES)
                    {
                        last_preview_samples = seg_len;
                        if infer_tx
                            .try_send(InferRequest::Preview {
                                session_id,
                                window_id: vad_window_id,
                                samples: vad.active_segment().to_vec(),
                            })
                            .is_ok()
                        {
                            preview_in_flight = true;
                        }
                    }
                }
            }
        }
    }

    let _ = std::fs::remove_file(&sock_path);
    Ok(())
}

async fn drain_frames(
    raw_pcm: &mut Vec<f32>,
    vad_hp: &mut VadHighPass,
    agc: &mut Agc,
    vad: &mut VadStateMachine,
    session_id: u64,
    vad_window_id: &mut u64,
    last_preview_samples: &mut usize,
    infer_tx: &mpsc::Sender<InferRequest>,
    events: &EventBus,
) -> bool {
    let mut consumed = 0usize;
    let mut cooldown_expired = false;

    while raw_pcm.len() - consumed >= FRAME_SAMPLES {
        let frame = &mut raw_pcm[consumed..consumed + FRAME_SAMPLES];
        let vad_rms = vad_hp.frame_rms(frame);
        let allow_boost = vad.should_boost_agc(frame, vad_rms);
        let post_rms = agc.process_frame_gated(frame, allow_boost);
        let actions = vad.push_frame(frame, vad_rms, post_rms);
        consumed += FRAME_SAMPLES;

        for action in actions {
            match action {
                VadAction::Level { rms, vad } => {
                    events.emit(DaemonEvent::Level { rms, vad });
                }
                VadAction::SpeechStarted => {
                    events.emit(DaemonEvent::State {
                        state: DaemonState::Speaking,
                        reason: StateReason::Speech,
                    });
                }
                VadAction::CommitChunk(samples) => {
                    let wid = *vad_window_id;
                    *vad_window_id += 1;
                    *last_preview_samples = 0;
                    eprintln!("[vad] commit {:.2}s window #{wid}", samples.len() as f32 / 16_000.0);
                    let _ = infer_tx
                        .send(InferRequest::Commit {
                            session_id,
                            window_id: wid,
                            samples,
                        })
                        .await;
                }
                VadAction::CooldownExpired => {
                    cooldown_expired = true;
                }
            }
        }
        if cooldown_expired {
            break;
        }
    }

    if consumed > 0 {
        raw_pcm.drain(..consumed);
    }
    cooldown_expired
}

fn run_smoke_test(wav_path: &Path) -> Result<()> {
    let model_paths = ModelPaths::discover()?;
    let t_load = Instant::now();
    let mut engine = ParakeetEngine::load(&model_paths)?;
    let load_secs = t_load.elapsed().as_secs_f64();

    let mut samples = load_wav_mono_16k(wav_path)?;
    let audio_secs = samples.len() as f64 / audio::TARGET_SAMPLE_RATE as f64;

    let mut agc = Agc::new();
    for frame in samples.chunks_mut(FRAME_SAMPLES) {
        agc.process_frame(frame);
    }

    // Warmup + timed run
    let t_infer = Instant::now();
    let transcript = engine.transcribe(&samples)?;
    let infer_secs = t_infer.elapsed().as_secs_f64();
    let rss_mb = read_vm_rss_mb().unwrap_or(0);

    println!("wav: {}", wav_path.display());
    println!("audio_duration_s: {audio_secs:.3}");
    println!("model_load_s: {load_secs:.3}");
    println!("inference_s: {infer_secs:.3}");
    println!("vm_rss_mb: {rss_mb}");
    println!("transcript: {transcript}");
    Ok(())
}

fn read_vm_rss_mb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024);
        }
    }
    None
}

/// Locates a bundled asset (e.g. `models/nemo128.onnx` or `sounds/start.wav`) across dev, tarball, user, and system prefixes.
pub(crate) fn find_bundled_asset(rel: &str) -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("assets").join(rel));
            candidates.push(dir.join("../assets").join(rel));
            candidates.push(dir.join("../../assets").join(rel));
            candidates.push(dir.join("../../../assets").join(rel));
            candidates.push(dir.join("../share/murmur/assets").join(rel));
        }
    }
    candidates.push(std::path::PathBuf::from("assets").join(rel));
    candidates.push(std::path::PathBuf::from("../assets").join(rel));
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        candidates.push(std::path::PathBuf::from(xdg).join("murmur/assets").join(rel));
    } else if let Some(home) = std::env::var_os("HOME") {
        candidates.push(
            std::path::PathBuf::from(home)
                .join(".local/share/murmur/assets")
                .join(rel),
        );
    }
    candidates.push(std::path::PathBuf::from("/usr/local/share/murmur/assets").join(rel));
    candidates.push(std::path::PathBuf::from("/usr/share/murmur/assets").join(rel));
    #[cfg(debug_assertions)]
    candidates.push(
        std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../assets")).join(rel),
    );
    candidates.into_iter().find(|p| p.is_file())
}

fn acquire_instance_lock(lock_path: &Path) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            anyhow::bail!("murmurd is already running (lock held at {})", lock_path.display());
        }
        Err(err) => Err(err).context("failed to acquire murmurd instance lock"),
    }
}

#[cfg(test)]
mod tests {
    use super::{acquire_instance_lock, find_bundled_asset};

    #[test]
    fn bundled_assets_discoverable() {
        assert!(find_bundled_asset("models/nemo128.onnx").is_some());
        assert!(find_bundled_asset("sounds/start.wav").is_some());
        assert!(find_bundled_asset("sounds/end.wav").is_some());
    }

    #[test]
    fn instance_lock_prevents_second_daemon() {
        let lock_path = std::env::temp_dir().join(format!("murmur_test_{}.lock", std::process::id()));
        let _first = acquire_instance_lock(&lock_path).unwrap();
        assert!(acquire_instance_lock(&lock_path).is_err());
        let _ = std::fs::remove_file(&lock_path);
    }
}
