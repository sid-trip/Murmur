use crate::portal::{connect_remote_desktop_eis, RemoteDesktopEis};
use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use reis::ei;
use reis::enumflags2::BitFlags;
use reis::event::{Connection, Device, DeviceCapability, EiEvent};
use reis::tokio::EiConvertEventStream;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};
use xkbcommon::xkb;

/// Persistent Wayland text injector backed by `xdg-desktop-portal` RemoteDesktop + `reis` (`libei`),
/// with `wl-copy` clipboard fallback if portal permission is unavailable.
#[derive(Clone)]
pub struct TextInjector {
    tx: mpsc::Sender<InjectMsg>,
}

enum InjectMsg {
    TypeText {
        text: String,
        reply: oneshot::Sender<Result<InjectMethod>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectMethod {
    EiTextUtf8,
    EiKeyboard,
}

impl TextInjector {
    pub fn spawn(connect_on_startup: bool) -> Self {
        let (tx, rx) = mpsc::channel(16);
        std::thread::Builder::new()
            .name("murmur-inject".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("failed to build injector runtime");
                let local = tokio::task::LocalSet::new();
                local.block_on(&rt, injector_task(rx, connect_on_startup));
            })
            .expect("failed to spawn injector thread");
        Self { tx }
    }

    pub async fn inject(&self, text: String) -> Result<InjectMethod> {
        if text.is_empty() {
            return Ok(InjectMethod::EiTextUtf8);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(InjectMsg::TypeText {
                text,
                reply: reply_tx,
            })
            .await
            .map_err(|_| anyhow!("injector task exited"))?;
        reply_rx.await.map_err(|_| anyhow!("injector reply dropped"))?
    }
}

struct EisSession {
    _portal: Option<RemoteDesktopEis>,
    conn: Connection,
    stream: EiConvertEventStream,
    devices: Vec<ActiveDevice>,
    sequence: u32,
}

use std::collections::HashMap;

struct ActiveDevice {
    device: Device,
    resumed: bool,
    keymap: Option<KeyLookup>,
}

struct KeyLookup {
    shift_kc: Option<u32>,
    by_keysym: HashMap<u32, (u32, bool)>,
}

impl EisSession {
    async fn connect() -> Result<Self> {
        let (portal, context) = if let Some(ctx) = ei::Context::connect_to_env()? {
            (None, ctx)
        } else {
            let rd = connect_remote_desktop_eis().await?;
            let std_stream = UnixStream::from(rd.fd.try_clone()?);
            std_stream.set_nonblocking(true)?;
            let ctx = ei::Context::new(std_stream)?;
            (Some(rd), ctx)
        };

        let (conn, stream) = context
            .handshake_tokio("dev.murmur.Murmur", ei::handshake::ContextType::Sender)
            .await
            .context("EIS handshake failed")?;

        let mut sess = Self {
            _portal: portal,
            conn,
            stream,
            devices: Vec::new(),
            sequence: 1,
        };
        sess.pump_until_ready(Duration::from_millis(1200)).await;
        Ok(sess)
    }

    async fn pump_until_ready(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while !self.has_ready_device() {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            match tokio::time::timeout(rem, self.stream.next()).await {
                Ok(Some(Ok(ev))) => {
                    if !self.handle_event(ev) {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn pump_pending(&mut self) -> bool {
        while let Some(res) = futures_util::FutureExt::now_or_never(self.stream.next()).flatten() {
            match res {
                Ok(ev) => {
                    if !self.handle_event(ev) {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        true
    }

    fn handle_event(&mut self, ev: EiEvent) -> bool {
        match ev {
            EiEvent::Disconnected(_) => return false,
            EiEvent::SeatAdded(added) => {
                let caps: BitFlags<DeviceCapability> =
                    DeviceCapability::Keyboard | DeviceCapability::Text;
                added.seat.bind_capabilities(caps);
                let _ = self.conn.flush();
            }
            EiEvent::DeviceAdded(added) => {
                let keymap = added.device.keymap().and_then(compile_xkb_keymap);
                self.devices.push(ActiveDevice {
                    device: added.device,
                    resumed: false,
                    keymap,
                });
            }
            EiEvent::DeviceRemoved(rem) => {
                self.devices.retain(|d| d.device != rem.device);
            }
            EiEvent::DevicePaused(p) => {
                if let Some(dev) = self.devices.iter_mut().find(|d| d.device == p.device) {
                    dev.resumed = false;
                }
            }
            EiEvent::DeviceResumed(r) => {
                if let Some(dev) = self.devices.iter_mut().find(|d| d.device == r.device) {
                    dev.resumed = true;
                }
            }
            _ => {}
        }
        true
    }

    fn has_ready_device(&self) -> bool {
        self.devices.iter().any(|d| {
            d.resumed
                && (d.device.interface::<ei::Text>().is_some()
                    || (d.device.interface::<ei::Keyboard>().is_some() && d.keymap.is_some()))
        })
    }

    fn type_text(&mut self, text: &str) -> Result<InjectMethod> {
        let serial = self.conn.serial();
        let seq = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);

        // Prefer `ei_text` UTF-8 injection (libei 1.6.0) when advertised.
        if let Some(dev) = self
            .devices
            .iter()
            .find(|d| d.resumed && d.device.interface::<ei::Text>().is_some())
        {
            let ei_text = dev.device.interface::<ei::Text>().unwrap();
            dev.device.device().start_emulating(serial, seq);
            for chunk in utf8_chunks(text, 512) {
                ei_text.utf8(chunk);
                dev.device.device().frame(serial, now_micros());
            }
            dev.device.device().stop_emulating(serial);
            self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
            return Ok(InjectMethod::EiTextUtf8);
        }

        // Fallback to `ei_keyboard` XKB keymap synthesis.
        if let Some(dev) = self
            .devices
            .iter()
            .find(|d| d.resumed && d.device.interface::<ei::Keyboard>().is_some() && d.keymap.is_some())
        {
            let kb = dev.device.interface::<ei::Keyboard>().unwrap();
            let keymap = dev.keymap.as_ref().unwrap();
            dev.device.device().start_emulating(serial, seq);
            type_with_xkb(dev.device.device(), &kb, keymap, text, serial);
            dev.device.device().stop_emulating(serial);
            self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
            return Ok(InjectMethod::EiKeyboard);
        }

        Err(anyhow!("no resumed EIS text or keyboard device available"))
    }
}

async fn injector_task(mut rx: mpsc::Receiver<InjectMsg>, connect_on_startup: bool) {
    let mut session: Option<EisSession> = None;

    if connect_on_startup {
        match EisSession::connect().await {
            Ok(s) => {
                eprintln!(
                    "[inject] EIS connected (ready={})",
                    s.has_ready_device()
                );
                session = Some(s);
            }
            Err(err) => {
                eprintln!("[inject] EIS not active at startup (will retry on demand / fallback to wl-copy): {err:#}");
            }
        }
    }

    while let Some(msg) = rx.recv().await {
        match msg {
            InjectMsg::TypeText { text, reply } => {
                let res = handle_inject(&mut session, &text).await;
                let _ = reply.send(res);
            }
        }
    }
}

async fn handle_inject(session: &mut Option<EisSession>, text: &str) -> Result<InjectMethod> {
    if let Some(sess) = session.as_mut() {
        if !sess.pump_pending() {
            *session = None;
        }
    }

    if session.is_none() {
        match EisSession::connect().await {
            Ok(s) => *session = Some(s),
            Err(err) => {
                let _ = copy_to_clipboard(text).await;
                return Err(anyhow!("RemoteDesktop EIS unavailable ({err:#}); copied to clipboard"));
            }
        }
    }

    let sess = session.as_mut().unwrap();
    if !sess.has_ready_device() {
        sess.pump_until_ready(Duration::from_millis(800)).await;
    }

    match sess.type_text(text) {
        Ok(method) => Ok(method),
        Err(err) => {
            *session = None;
            let _ = copy_to_clipboard(text).await;
            Err(anyhow!("EIS injection failed ({err:#}); copied to clipboard"))
        }
    }
}

async fn copy_to_clipboard(text: &str) -> Result<()> {
    let mut child = tokio::process::Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).await?;
    }
    let _ = child.wait().await;
    Ok(())
}

fn compile_xkb_keymap(km: &reis::event::Keymap) -> Option<KeyLookup> {
    if km.type_ != ei::keyboard::KeymapType::Xkb {
        return None;
    }
    let fd = km.fd.try_clone().ok()?;
    let ctx = xkb::Context::new(0);
    let keymap = unsafe {
        xkb::Keymap::new_from_fd(&ctx, fd, km.size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, 0)
    }
    .ok()
    .flatten()?;

    let min_kc = keymap.min_keycode().raw();
    let max_kc = keymap.max_keycode().raw();
    let mut shift_kc = None;
    let mut by_keysym = HashMap::new();

    for kc in min_kc..=max_kc {
        for level in 0..=1 {
            let syms = keymap.key_get_syms_by_level(xkb::Keycode::new(kc), 0, level);
            for &sym in syms {
                if level == 0 && sym == xkb::Keysym::Shift_L && shift_kc.is_none() {
                    shift_kc = Some(kc);
                }
                by_keysym.entry(sym.raw()).or_insert((kc, level == 1));
            }
        }
    }

    Some(KeyLookup {
        shift_kc,
        by_keysym,
    })
}

fn type_with_xkb(
    device: &ei::Device,
    kb: &ei::Keyboard,
    lookup: &KeyLookup,
    text: &str,
    serial: u32,
) {
    for ch in text.chars() {
        let keysym = match ch {
            '\n' => xkb::Keysym::Return,
            '\t' => xkb::Keysym::Tab,
            other => xkb::Keysym::from_char(other),
        };

        let Some(&(kc, needs_shift)) = lookup.by_keysym.get(&keysym.raw()) else {
            continue;
        };

        if needs_shift {
            if let Some(sk) = lookup.shift_kc {
                kb.key(sk - 8, ei::keyboard::KeyState::Press);
            }
        }
        kb.key(kc - 8, ei::keyboard::KeyState::Press);
        device.frame(serial, now_micros());
        kb.key(kc - 8, ei::keyboard::KeyState::Released);
        if needs_shift {
            if let Some(sk) = lookup.shift_kc {
                kb.key(sk - 8, ei::keyboard::KeyState::Released);
            }
        }
        device.frame(serial, now_micros());
    }
}

fn utf8_chunks(s: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let mut end = (start + max_bytes).min(s.len());
        while end > start && !s.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(&s[start..end]);
        start = end;
    }
    chunks
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
