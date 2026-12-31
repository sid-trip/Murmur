mod audio;
mod inject;
mod ipc;
mod portal;
mod stt;
mod vad;

use anyhow::{Context, Result};
use audio::{load_wav_mono_16k, play_sound_cue, Agc, CaptureHandle, SoundCue};
use inject::TextInjector;
use ipc::{
    socket_path, ClientCommand, DaemonEvent, DaemonState, DismissAnimation, EventBus, StateReason,
};
use std::path::Path;
use std::time::{Duration, Instant};
use stt::{join_chunks, ModelPaths, ParakeetEngine};
use tokio::sync::{mpsc, oneshot};
use vad::{FlushResult, ListenPhase, VadAction, VadStateMachine, FRAME_SAMPLES};

enum InferRequest {
    Chunk {
        session_id: u64,
        samples: Vec<f32>,
    },
    Finalize {
        session_id: u64,
        tail: Vec<f32>,
        reply: oneshot::Sender<Result<String>>,
    },
    DiscardSession {
        session_id: u64,
    },
}

fn spawn_inference_worker(mut engine: ParakeetEngine) -> mpsc::Sender<InferRequest> {
    let (tx, mut rx) = mpsc::channel::<InferRequest>(32);
    std::thread::Builder::new()
        .name("murmur-infer".into())
        .spawn(move || {
            let mut active_session: u64 = 0;
            let mut chunks: Vec<String> = Vec::new();

            while let Some(req) = rx.blocking_recv() {
                match req {
                    InferRequest::Chunk {
                        session_id,
                        samples,
                    } => {
                        if session_id < active_session {
                            continue;
                        }
                        if session_id > active_session {
                            active_session = session_id;
                            chunks.clear();
                        }
                        match engine.transcribe(&samples) {
                            Ok(text) if !text.is_empty() => chunks.push(text),
                            Ok(_) => {}
                            Err(err) => eprintln!("[stt] chunk inference error: {err:#}"),
                        }
                    }
                    InferRequest::Finalize {
                        session_id,
                        tail,
                        reply,
                    } => {
                        if session_id > active_session {
                            active_session = session_id;
                            chunks.clear();
                        }
                        let mut all = std::mem::take(&mut chunks);
                        let res = if tail.is_empty() {
                            Ok(join_chunks(&all))
                        } else {
                            engine.transcribe(&tail).map(|tail_text| {
                                if !tail_text.is_empty() {
                                    all.push(tail_text);
                                }
                                join_chunks(&all)
                            })
                        };
                        let _ = reply.send(res);
                    }
                    InferRequest::DiscardSession { session_id } => {
                        if session_id >= active_session {
                            active_session = session_id + 1;
                            chunks.clear();
                        }
                    }
                }
            }
        })
        .expect("failed to spawn inference thread");
    tx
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

    let model_paths = ModelPaths::discover()?;
    let t0 = Instant::now();
    let engine = ParakeetEngine::load(&model_paths)?;
    eprintln!(
        "[stt] pv2 loaded in {:.2}s (RSS: {} MB)",
        t0.elapsed().as_secs_f64(),
        read_vm_rss_mb().unwrap_or(0)
    );

    let infer_tx = spawn_inference_worker(engine);
    let events = EventBus::new();
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<ClientCommand>(32);

    portal::init_app_identity().await;
    portal::spawn_global_shortcuts(cmd_tx.clone());
    let injector = TextInjector::spawn(true);

    let sock_path = socket_path();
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
    let mut agc = Agc::new();
    let mut vad = VadStateMachine::new();
    let mut raw_pcm: Vec<f32> = Vec::with_capacity(FRAME_SAMPLES * 8);
    let mut session_id: u64 = 1;

    let mut audio_tick = tokio::time::interval(Duration::from_millis(10));
    audio_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    ClientCommand::Quit => break,
                    ClientCommand::Cancel => {
                        capture.take();
                        raw_pcm.clear();
                        if vad.phase() != ListenPhase::Idle {
                            vad.cancel();
                            let _ = infer_tx.send(InferRequest::DiscardSession { session_id }).await;
                            session_id += 1;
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
                                        agc.reset();
                                        raw_pcm.clear();
                                        session_id += 1;
                                        vad.start_listening();
                                        play_sound_cue(SoundCue::Start);
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Listening,
                                            reason: StateReason::Hotkey,
                                        });
                                    }
                                    Err(err) => {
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
                                    &mut agc,
                                    &mut vad,
                                    session_id,
                                    &infer_tx,
                                    &events,
                                )
                                .await;
                                raw_pcm.clear();

                                match vad.stop_and_flush() {
                                    FlushResult::None | FlushResult::NoSpeech => {
                                        let _ = infer_tx
                                            .send(InferRequest::DiscardSession { session_id })
                                            .await;
                                        events.emit(DaemonEvent::Dismiss {
                                            animation: DismissAnimation::Fade,
                                            chars: 0,
                                        });
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Idle,
                                            reason: StateReason::Done,
                                        });
                                    }
                                    FlushResult::Tail(tail) => {
                                        events.emit(DaemonEvent::State {
                                            state: DaemonState::Finalizing,
                                            reason: StateReason::Hotkey,
                                        });

                                        let (reply_tx, reply_rx) = oneshot::channel();
                                        let _ = infer_tx
                                            .send(InferRequest::Finalize {
                                                session_id,
                                                tail,
                                                reply: reply_tx,
                                            })
                                            .await;

                                        let text = match reply_rx.await {
                                            Ok(Ok(t)) => t,
                                            Ok(Err(err)) => {
                                                eprintln!("[stt] finalize error: {err:#}");
                                                String::new()
                                            }
                                            Err(_) => String::new(),
                                        };

                                        let char_count = text.chars().count();
                                        if !text.is_empty() {
                                            if let Err(err) = injector.inject(text).await {
                                                eprintln!("[inject] {err:#}");
                                                events.emit(DaemonEvent::Error {
                                                    code: "portal_denied".into(),
                                                    message: err.to_string(),
                                                });
                                            }
                                        }

                                        play_sound_cue(SoundCue::End);
                                        events.emit(DaemonEvent::Dismiss {
                                            animation: DismissAnimation::Drop,
                                            chars: char_count,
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
                    &mut agc,
                    &mut vad,
                    session_id,
                    &infer_tx,
                    &events,
                )
                .await;

                if expired {
                    capture.take();
                    raw_pcm.clear();
                    let _ = infer_tx.send(InferRequest::DiscardSession { session_id }).await;
                    events.emit(DaemonEvent::Dismiss {
                        animation: DismissAnimation::Fade,
                        chars: 0,
                    });
                    events.emit(DaemonEvent::State {
                        state: DaemonState::Idle,
                        reason: StateReason::Cooldown,
                    });
                }
            }
        }
    }

    let _ = std::fs::remove_file(&sock_path);
    Ok(())
}

async fn drain_frames(
    raw_pcm: &mut Vec<f32>,
    agc: &mut Agc,
    vad: &mut VadStateMachine,
    session_id: u64,
    infer_tx: &mpsc::Sender<InferRequest>,
    events: &EventBus,
) -> bool {
    let mut consumed = 0usize;
    let mut cooldown_expired = false;

    while raw_pcm.len() - consumed >= FRAME_SAMPLES {
        let frame = &mut raw_pcm[consumed..consumed + FRAME_SAMPLES];
        let post_rms = agc.process_frame(frame);
        let actions = vad.push_frame(frame, post_rms);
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
                    let _ = infer_tx
                        .send(InferRequest::Chunk {
                            session_id,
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
