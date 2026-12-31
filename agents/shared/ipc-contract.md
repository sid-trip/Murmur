# Murmur IPC Contract (Locked — Stage 01 Approved)

Transport: Unix domain stream socket at `$XDG_RUNTIME_DIR/murmur.sock`.
Framing: Newline-delimited JSON (`\n`), UTF-8, one message per line.

## Client -> Daemon Commands (`murmur` CLI / portal bridge)

```json
{"cmd": "toggle"}
{"cmd": "cancel"}
{"cmd": "quit"}
```

## Daemon -> UI Events (`murmurd` -> `murmur-ui`)

1. **`state`**: Sent on every state machine transition (`idle`, `listening`, `speaking`, `finalizing`).
   ```json
   {"event": "state", "state": "listening", "reason": "hotkey"}
   ```
   `reason` values: `"hotkey"`, `"speech"`, `"cooldown"`, `"done"`, `"error"`.

2. **`level`**: Emitted at ~30–60 Hz while `listening` or `speaking` for liquid-glass wave reactivity (`rms` normalized `0.0..=1.0`, `vad` boolean).
   ```json
   {"event": "level", "rms": 0.42, "vad": true}
   ```

3. **`dismiss`**: Triggers exit animation (`"drop"` water-drop for completed dictation, `"fade"` for 3s no-speech cooldown or error) and returns UI to hidden `idle`.
   ```json
   {"event": "dismiss", "animation": "drop", "chars": 48}
   ```

4. **`error`**: Optional short status code for visual error pulse before dismiss.
   ```json
   {"event": "error", "code": "portal_denied", "message": "RemoteDesktop permission required"}
   ```
