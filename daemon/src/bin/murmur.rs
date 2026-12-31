use std::env;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process;

fn socket_path() -> PathBuf {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        PathBuf::from(dir).join("murmur.sock")
    } else {
        PathBuf::from("/tmp/murmur.sock")
    }
}

fn main() {
    let arg = env::args().nth(1);
    let payload = match arg.as_deref() {
        Some("toggle") => "{\"cmd\":\"toggle\"}\n",
        Some("cancel") => "{\"cmd\":\"cancel\"}\n",
        Some("quit") => "{\"cmd\":\"quit\"}\n",
        _ => {
            eprintln!("Usage: murmur <toggle|cancel|quit>");
            process::exit(2);
        }
    };

    let sock = socket_path();
    let mut stream = match UnixStream::connect(&sock) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("Failed to connect to murmurd at {}: {err}", sock.display());
            process::exit(1);
        }
    };

    if let Err(err) = stream.write_all(payload.as_bytes()).and_then(|_| stream.flush()) {
        eprintln!("Failed to send command to murmurd: {err}");
        process::exit(1);
    }
}
