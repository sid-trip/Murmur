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
    Replace {
        backspaces: usize,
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

    pub async fn replace(&self, backspaces: usize, text: String) -> Result<InjectMethod> {
        if backspaces == 0 && text.is_empty() {
            return Ok(InjectMethod::EiTextUtf8);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(InjectMsg::Replace {
                backspaces,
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

    fn next_seq(&mut self) -> u32 {
        let s = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        s
    }

    fn apply_edit(&mut self, backspaces: usize, text: &str) -> Result<InjectMethod> {
        let serial = self.conn.serial();
        let text_idx = self
            .devices
            .iter()
            .position(|d| d.resumed && d.device.interface::<ei::Text>().is_some());
        let kb_idx = self.devices.iter().position(|d| {
            d.resumed
                && d.device.interface::<ei::Keyboard>().is_some()
                && d.keymap
                    .as_ref()
                    .and_then(|k| k.by_keysym.get(&xkb::Keysym::BackSpace.raw()))
                    .is_some()
        });

        // Keep BackSpace + subsequent typing on the same wl_keyboard channel when all chars map in XKB,
        // preventing ei_text (InputMethod) vs ei_keyboard (wl_keyboard) out-of-order races.
        if backspaces > 0 {
            if let Some(ki) = kb_idx {
                let norm = normalize_ascii_for_xkb(text);
                let all_mappable = {
                    let lookup = self.devices[ki].keymap.as_ref().unwrap();
                    norm.chars().all(|ch| lookup_xkb_char(lookup, ch).is_some())
                };
                if all_mappable {
                    let seq = self.next_seq();
                    let dev = &self.devices[ki];
                    let kb = dev.device.interface::<ei::Keyboard>().unwrap();
                    let lookup = dev.keymap.as_ref().unwrap();
                    let (bs_kc, _) = lookup.by_keysym[&xkb::Keysym::BackSpace.raw()];
                    dev.device.device().start_emulating(serial, seq);
                    send_backspaces_kb(dev.device.device(), &kb, bs_kc, backspaces, serial);
                    if !norm.is_empty() {
                        type_with_xkb(dev.device.device(), &kb, lookup, &norm, serial);
                    }
                    dev.device.device().stop_emulating(serial);
                    self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
                    return Ok(InjectMethod::EiKeyboard);
                }
            }
        }

        if let Some(ti) = text_idx {
            if backspaces > 0 && kb_idx.is_some() && kb_idx != Some(ti) {
                let ki = kb_idx.unwrap();
                let seq_bs = self.next_seq();
                {
                    let kb_dev = &self.devices[ki];
                    let kb = kb_dev.device.interface::<ei::Keyboard>().unwrap();
                    let (bs_kc, _) = kb_dev.keymap.as_ref().unwrap().by_keysym[&xkb::Keysym::BackSpace.raw()];
                    kb_dev.device.device().start_emulating(serial, seq_bs);
                    send_backspaces_kb(kb_dev.device.device(), &kb, bs_kc, backspaces, serial);
                    kb_dev.device.device().stop_emulating(serial);
                }
                self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
                if text.is_empty() {
                    return Ok(InjectMethod::EiKeyboard);
                }
            }

            let seq = self.next_seq();
            let dev = &self.devices[ti];
            let ei_text = dev.device.interface::<ei::Text>().unwrap();
            dev.device.device().start_emulating(serial, seq);
            if backspaces > 0 && kb_idx == Some(ti) {
                let kb = dev.device.interface::<ei::Keyboard>().unwrap();
                let (bs_kc, _) = dev.keymap.as_ref().unwrap().by_keysym[&xkb::Keysym::BackSpace.raw()];
                send_backspaces_kb(dev.device.device(), &kb, bs_kc, backspaces, serial);
            } else if backspaces > 0 && kb_idx.is_none() {
                send_backspaces_keysym(dev.device.device(), &ei_text, backspaces, serial);
            }
            if !text.is_empty() {
                send_utf8_chunks(dev.device.device(), &ei_text, text, serial);
            }
            dev.device.device().stop_emulating(serial);
            self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
            return Ok(InjectMethod::EiTextUtf8);
        }

        // Fallback to `ei_keyboard` XKB keymap synthesis.
        if let Some(ki) = self.devices.iter().position(|d| {
            d.resumed && d.device.interface::<ei::Keyboard>().is_some() && d.keymap.is_some()
        }) {
            let seq = self.next_seq();
            let dev = &self.devices[ki];
            let kb = dev.device.interface::<ei::Keyboard>().unwrap();
            let keymap = dev.keymap.as_ref().unwrap();
            dev.device.device().start_emulating(serial, seq);
            if backspaces > 0 {
                if let Some(&(bs_kc, _)) = keymap.by_keysym.get(&xkb::Keysym::BackSpace.raw()) {
                    send_backspaces_kb(dev.device.device(), &kb, bs_kc, backspaces, serial);
                }
            }
            if !text.is_empty() {
                type_with_xkb(dev.device.device(), &kb, keymap, text, serial);
            }
            dev.device.device().stop_emulating(serial);
            self.conn.flush().map_err(|e| anyhow!("EIS flush failed: {e}"))?;
            return Ok(InjectMethod::EiKeyboard);
        }

        Err(anyhow!("no resumed EIS text or keyboard device available"))
    }
}

fn send_backspaces_kb(
    device: &ei::Device,
    kb: &ei::Keyboard,
    bs_kc: u32,
    count: usize,
    serial: u32,
) {
    for _ in 0..count {
        kb.key(bs_kc - 8, ei::keyboard::KeyState::Press);
        device.frame(serial, now_micros());
        kb.key(bs_kc - 8, ei::keyboard::KeyState::Released);
        device.frame(serial, now_micros());
    }
}

fn send_backspaces_keysym(
    device: &ei::Device,
    ei_text: &ei::Text,
    count: usize,
    serial: u32,
) {
    let sym = xkb::Keysym::BackSpace.raw();
    for _ in 0..count {
        ei_text.keysym(sym, ei::keyboard::KeyState::Press);
        device.frame(serial, now_micros());
        ei_text.keysym(sym, ei::keyboard::KeyState::Released);
        device.frame(serial, now_micros());
    }
}

fn send_utf8_chunks(device: &ei::Device, ei_text: &ei::Text, text: &str, serial: u32) {
    // libei ei_text.utf8 requires <= 254 bytes per request (255 incl. NUL).
    for chunk in utf8_chunks(text, 254) {
        ei_text.utf8(chunk);
        device.frame(serial, now_micros());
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
            InjectMsg::Replace {
                backspaces,
                text,
                reply,
            } => {
                let res = handle_replace(&mut session, backspaces, &text).await;
                let _ = reply.send(res);
            }
        }
    }
}

async fn handle_replace(
    session: &mut Option<EisSession>,
    backspaces: usize,
    text: &str,
) -> Result<InjectMethod> {
    if let Some(sess) = session.as_mut() {
        if !sess.pump_pending() {
            *session = None;
        }
    }

    if session.is_none() {
        match EisSession::connect().await {
            Ok(s) => *session = Some(s),
            Err(err) => {
                if backspaces == 0 && !text.is_empty() {
                    let _ = copy_to_clipboard(text).await;
                }
                return Err(anyhow!("RemoteDesktop EIS unavailable ({err:#})"));
            }
        }
    }

    let sess = session.as_mut().unwrap();
    if !sess.has_ready_device() {
        sess.pump_until_ready(Duration::from_millis(800)).await;
    }

    match sess.apply_edit(backspaces, text) {
        Ok(method) => Ok(method),
        Err(err) => {
            *session = None;
            if backspaces == 0 && !text.is_empty() {
                let _ = copy_to_clipboard(text).await;
            }
            Err(anyhow!("EIS injection failed ({err:#})"))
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

fn normalize_ascii_for_xkb(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{2018}' | '\u{2019}' => out.push('\''),
            '\u{201C}' | '\u{201D}' => out.push('"'),
            '\u{2013}' | '\u{2014}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            _ => out.push(ch),
        }
    }
    out
}

fn lookup_xkb_char(lookup: &KeyLookup, ch: char) -> Option<(u32, bool)> {
    let keysym = match ch {
        '\n' => xkb::Keysym::Return,
        '\t' => xkb::Keysym::Tab,
        other => xkb::Keysym::from_char(other),
    };
    lookup.by_keysym.get(&keysym.raw()).copied()
}

fn type_with_xkb(
    device: &ei::Device,
    kb: &ei::Keyboard,
    lookup: &KeyLookup,
    text: &str,
    serial: u32,
) {
    for ch in text.chars() {
        let Some((kc, needs_shift)) = lookup_xkb_char(lookup, ch) else {
            continue;
        };

        if needs_shift {
            if let Some(sk) = lookup.shift_kc {
                kb.key(sk - 8, ei::keyboard::KeyState::Press);
                device.frame(serial, now_micros());
            }
        }
        kb.key(kc - 8, ei::keyboard::KeyState::Press);
        device.frame(serial, now_micros());
        kb.key(kc - 8, ei::keyboard::KeyState::Released);
        device.frame(serial, now_micros());
        if needs_shift {
            if let Some(sk) = lookup.shift_kc {
                kb.key(sk - 8, ei::keyboard::KeyState::Released);
                device.frame(serial, now_micros());
            }
        }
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
