use crate::ipc::ClientCommand;
use anyhow::{Context, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};
use ashpd::AppID;
use futures_util::StreamExt;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::str::FromStr;
use tokio::sync::mpsc;

const APP_ID: &str = "dev.murmur.Murmur";
const DESKTOP_TEMPLATE: &str = include_str!("../dev.murmur.Murmur.desktop");

/// Installs `dev.murmur.Murmur.desktop` into `~/.local/share/applications/` if absent
/// and registers our host app ID with `xdg-desktop-portal`.
pub async fn init_app_identity() {
    if let Err(err) = ensure_desktop_entry() {
        eprintln!("[portal] warning: failed to install desktop entry: {err:#}");
    }
    if let Ok(app_id) = AppID::from_str(APP_ID) {
        if let Err(err) = ashpd::register_host_app(app_id).await {
            eprintln!("[portal] warning: register_host_app failed: {err:#}");
        }
    }
}

pub fn ensure_desktop_entry() -> Result<PathBuf> {
    let data_dir = if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(xdg)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local/share")
    } else {
        anyhow::bail!("HOME/XDG_DATA_HOME not set");
    };

    let apps_dir = data_dir.join("applications");
    std::fs::create_dir_all(&apps_dir)?;
    let desktop_name = format!("{APP_ID}.desktop");
    let system_installed = [
        PathBuf::from("/usr/share/applications").join(&desktop_name),
        PathBuf::from("/usr/local/share/applications").join(&desktop_name),
    ]
    .into_iter()
    .any(|p| p.is_file());

    let dest = apps_dir.join(desktop_name);
    if !dest.exists() && !system_installed {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "murmurd".to_string());
        let rendered = DESKTOP_TEMPLATE.replace("Exec=murmurd", &format!("Exec={exe}"));
        std::fs::write(&dest, rendered)
            .with_context(|| format!("failed to write {}", dest.display()))?;
    }
    Ok(dest)
}

/// Starts the XDG `GlobalShortcuts` v2 listener.
pub fn spawn_global_shortcuts(cmd_tx: mpsc::Sender<ClientCommand>) {
    tokio::spawn(async move {
        if let Err(err) = run_global_shortcuts(cmd_tx).await {
            eprintln!("[portal] GlobalShortcuts disabled: {err:#}");
        }
    });
}

async fn run_global_shortcuts(cmd_tx: mpsc::Sender<ClientCommand>) -> Result<()> {
    let gs = GlobalShortcuts::new().await?;
    let session = gs.create_session(Default::default()).await?;

    // Always bind so xdg-desktop-portal-kde activates loaded KGlobalAccel actions without showing a dialog when already saved.
    let shortcut = NewShortcut::new("toggle", "Toggle Murmur dictation")
        .preferred_trigger("CTRL+ALT+space");
    let _ = gs
        .bind_shortcuts(&session, &[shortcut], None, Default::default())
        .await?
        .response()?;

    let mut activated = gs.receive_activated().await?;
    while let Some(ev) = activated.next().await {
        if ev.shortcut_id() == "toggle" {
            if cmd_tx.send(ClientCommand::Toggle).await.is_err() {
                break;
            }
        }
    }
    drop(session);
    Ok(())
}

pub struct RemoteDesktopEis {
    _proxy: RemoteDesktop,
    _session: Session<RemoteDesktop>,
    pub fd: OwnedFd,
}

/// Opens a persistent `RemoteDesktop` session and returns an EIS file descriptor.
pub async fn connect_remote_desktop_eis() -> Result<RemoteDesktopEis> {
    let token_path = restore_token_path()?;
    let saved_token = std::fs::read_to_string(&token_path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let rd = RemoteDesktop::new().await?;
    let session = rd.create_session(Default::default()).await?;

    let mut opts = SelectDevicesOptions::default()
        .set_devices(DeviceType::KEYBOARD)
        .set_persist_mode(PersistMode::ExplicitlyRevoked);
    if let Some(ref tok) = saved_token {
        opts = opts.set_restore_token(tok.as_str());
    }

    rd.select_devices(&session, opts).await?.response()?;
    let started = rd.start(&session, None, Default::default()).await?.response()?;

    if let Some(new_token) = started.restore_token() {
        if let Some(parent) = token_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&token_path, new_token);
    }

    let fd = rd.connect_to_eis(&session, Default::default()).await?;
    Ok(RemoteDesktopEis {
        _proxy: rd,
        _session: session,
        fd,
    })
}

pub fn restore_token_path() -> Result<PathBuf> {
    let state_dir = if let Some(xdg) = std::env::var_os("XDG_STATE_HOME") {
        PathBuf::from(xdg)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local/state")
    } else {
        anyhow::bail!("HOME/XDG_STATE_HOME not set");
    };
    Ok(state_dir.join("murmur/remote_desktop_token"))
}
