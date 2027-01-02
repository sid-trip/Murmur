use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc};

/// Commands accepted from CLI clients over `$XDG_RUNTIME_DIR/murmur.sock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ClientCommand {
    Toggle,
    Cancel,
    Quit,
}

/// High-level daemon states reported to UI subscribers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonState {
    Idle,
    Listening,
    Speaking,
    Finalizing,
}

/// Reasons for daemon state transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateReason {
    Hotkey,
    Speech,
    Cooldown,
    Done,
    Error,
}

/// Dismiss exit animation styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DismissAnimation {
    Drop,
    Fade,
}

/// Events streamed from `murmurd` to `murmur-ui`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DaemonEvent {
    State {
        state: DaemonState,
        reason: StateReason,
    },
    Level {
        rms: f32,
        vad: bool,
    },
    Preview {
        text: String,
    },
    Dismiss {
        animation: DismissAnimation,
        chars: usize,
    },
    Error {
        code: String,
        message: String,
    },
}

impl DaemonEvent {
    /// Serializes this event as a single newline-delimited JSON line.
    pub fn to_json_line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("DaemonEvent serialization is infallible");
        s.push('\n');
        s
    }
}

/// Returns the IPC Unix domain socket path (`$XDG_RUNTIME_DIR/murmur.sock`).
pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("murmur.sock")
    } else {
        PathBuf::from("/tmp/murmur.sock")
    }
}

/// Broadcasts pre-serialized newline-delimited JSON events to all connected UI clients.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<String>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    pub fn emit(&self, event: DaemonEvent) {
        let _ = self.tx.send(event.to_json_line());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

/// Binds `$XDG_RUNTIME_DIR/murmur.sock` (removing stale socket file) and serves clients.
pub async fn run_server(
    path: &Path,
    cmd_tx: mpsc::Sender<ClientCommand>,
    events: EventBus,
) -> Result<()> {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let listener = UnixListener::bind(path)
        .with_context(|| format!("failed to bind IPC socket at {}", path.display()))?;

    loop {
        let (stream, _) = listener.accept().await?;
        let cmd_tx = cmd_tx.clone();
        let mut rx = events.subscribe();
        tokio::spawn(async move {
            let _ = handle_client(stream, cmd_tx, &mut rx).await;
        });
    }
}

async fn handle_client(
    stream: UnixStream,
    cmd_tx: mpsc::Sender<ClientCommand>,
    rx: &mut broadcast::Receiver<String>,
) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        tokio::select! {
            read_res = reader.read_line(&mut line) => {
                let n = read_res?;
                if n == 0 {
                    break;
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if let Ok(cmd) = serde_json::from_str::<ClientCommand>(trimmed) {
                        let _ = cmd_tx.send(cmd).await;
                    }
                }
                line.clear();
            }
            ev_res = rx.recv() => {
                match ev_res {
                    Ok(json_line) => {
                        if write_half.write_all(json_line.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialize_contract_events() {
        let state = DaemonEvent::State {
            state: DaemonState::Listening,
            reason: StateReason::Hotkey,
        };
        assert_eq!(
            state.to_json_line(),
            "{\"event\":\"state\",\"state\":\"listening\",\"reason\":\"hotkey\"}\n"
        );

        let level = DaemonEvent::Level {
            rms: 0.42,
            vad: true,
        };
        assert_eq!(
            level.to_json_line(),
            "{\"event\":\"level\",\"rms\":0.42,\"vad\":true}\n"
        );

        let preview = DaemonEvent::Preview {
            text: "testing draft".into(),
        };
        assert_eq!(
            preview.to_json_line(),
            "{\"event\":\"preview\",\"text\":\"testing draft\"}\n"
        );

        let dismiss = DaemonEvent::Dismiss {
            animation: DismissAnimation::Drop,
            chars: 48,
        };
        assert_eq!(
            dismiss.to_json_line(),
            "{\"event\":\"dismiss\",\"animation\":\"drop\",\"chars\":48}\n"
        );

        let err = DaemonEvent::Error {
            code: "portal_denied".into(),
            message: "RemoteDesktop permission required".into(),
        };
        assert_eq!(
            err.to_json_line(),
            "{\"event\":\"error\",\"code\":\"portal_denied\",\"message\":\"RemoteDesktop permission required\"}\n"
        );
    }

    #[test]
    fn deserialize_commands() {
        assert_eq!(
            serde_json::from_str::<ClientCommand>(r#"{"cmd":"toggle"}"#).unwrap(),
            ClientCommand::Toggle
        );
        assert_eq!(
            serde_json::from_str::<ClientCommand>(r#"{"cmd":"cancel"}"#).unwrap(),
            ClientCommand::Cancel
        );
        assert_eq!(
            serde_json::from_str::<ClientCommand>(r#"{"cmd":"quit"}"#).unwrap(),
            ClientCommand::Quit
        );
    }
}
