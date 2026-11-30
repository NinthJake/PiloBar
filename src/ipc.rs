//! Control socket for keybinds and scripts: one line in, one line out.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

pub struct Server {
    listener: UnixListener,
    path: PathBuf,
}

impl Server {
    pub fn bind() -> std::io::Result<Self> {
        let path = socket_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // A stale socket from a dead instance: connect-then-remove.
        if path.exists() {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "pilo is already running",
                    ))
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, path })
    }

    pub fn fd(&self) -> RawFd {
        self.listener.as_raw_fd()
    }

    pub fn serve(&self, mut handle: impl FnMut(&str) -> String) {
        loop {
            let Ok((mut stream, _)) = self.listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
            let mut line = String::new();
            {
                let mut reader = BufReader::new(&stream);
                let _ = reader.read_line(&mut line);
            }
            let response = handle(line.trim());
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(b"\n");
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    PathBuf::from(dir).join(format!("pilo-{display}.sock"))
}

pub fn client(args: &[String]) -> i32 {
    let path = socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pilo: cannot reach the bar at {}: {e}", path.display());
            return 1;
        }
    };
    let line = args.join(" ");
    if let Err(e) = writeln!(stream, "{line}") {
        eprintln!("pilo: {e}");
        return 1;
    }
    let mut out = String::new();
    let mut reader = BufReader::new(stream);
    let _ = reader.read_to_string(&mut out);
    print!("{out}");
    if out.trim_start().starts_with("error") {
        2
    } else {
        0
    }
}
