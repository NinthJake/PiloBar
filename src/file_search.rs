//! `plocate` file results for the launcher, off the UI thread.
//!
//! Each query gets a generation; a 120 ms quiet period before the lookup keeps
//! typing from spawning a process per key, and stale answers are dropped.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

pub struct FileSearch {
    tx: Sender<(u64, Vec<String>)>,
    rx: Receiver<(u64, Vec<String>)>,
    read: OwnedFd,
    write: Arc<OwnedFd>,
    generation: u64,
}

impl FileSearch {
    pub fn new() -> Self {
        let mut fds = [0i32; 2];
        unsafe {
            libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK);
        }
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            read: unsafe { OwnedFd::from_raw_fd(fds[0]) },
            write: Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) }),
            generation: 0,
        }
    }

    pub fn fd(&self) -> i32 {
        self.read.as_raw_fd()
    }

    pub fn request(&mut self, query: &str) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let query = query.to_string();
        let tx = self.tx.clone();
        let write = self.write.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            let files = locate(&query);
            let _ = tx.send((generation, files));
            let _ = unsafe { libc::write(write.as_raw_fd(), [1u8].as_ptr() as *const _, 1) };
        });
    }

    /// Drain the wake pipe and return the newest result for the live query.
    pub fn take(&mut self) -> Option<Vec<String>> {
        let mut b = [0u8; 64];
        let _ = unsafe { libc::read(self.read.as_raw_fd(), b.as_mut_ptr() as *mut _, b.len()) };
        let mut latest = None;
        for (generation, files) in self.rx.try_iter() {
            if generation == self.generation {
                latest = Some(files);
            }
        }
        latest
    }
}

fn locate(query: &str) -> Vec<String> {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let raw = run("plocate", &["-l", "20", "--", query])
        .or_else(|| run("locate", &["-l", "20", "--", query]))
        .or_else(|| {
            // This machine has no locate database; fd is a fast fallback.
            let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
            run(
                "fd",
                &[
                    "--absolute-path",
                    "--hidden",
                    "--type",
                    "f",
                    "--max-results",
                    "20",
                    "--fixed-strings",
                    query,
                    &home,
                ],
            )
        });
    let Some(raw) = raw else { return Vec::new() };
    let mut v: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(10)
        .map(str::to_string)
        .collect();
    v.dedup();
    v
}
