//! Changes made to audio outside pilo, by event: a `pactl subscribe` child
//! whose lines tell the services worker to read again. The thread blocks on
//! the child's output, so it costs nothing while audio is left alone. The
//! worker's periodic read stays as the fallback.

use std::io::{BufRead, BufReader, ErrorKind};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FIRST_DELAY: Duration = Duration::from_secs(1);
const LAST_DELAY: Duration = Duration::from_secs(60);
/// A child that ran this long was working: its restart starts over.
const HEALTHY: Duration = Duration::from_secs(30);

/// The running child, held where the worker's owner can end it.
pub type Slot = Arc<Mutex<Option<Child>>>;

/// Whether a `pactl subscribe` line can change what pilo shows: an output, a
/// source, or the server (which names the defaults). Streams and clients are
/// left out, and pilo's own reads are clients.
pub fn is_audio_change(line: &str) -> bool {
    let Some((_, on)) = line
        .strip_prefix("Event '")
        .and_then(|rest| rest.split_once("' on "))
    else {
        return false;
    };
    let object = on.split_once(" #").map_or(on, |(object, _)| object);
    matches!(object, "sink" | "source" | "server")
}

/// How long to wait before starting the child again.
fn delay_after(last: Duration, lived: Duration) -> Duration {
    if lived >= HEALTHY {
        FIRST_DELAY
    } else {
        (last * 2).clamp(FIRST_DELAY, LAST_DELAY)
    }
}

pub fn subscribe_command() -> Command {
    let mut command = Command::new("pactl");
    // The event lines are translated otherwise.
    command.arg("subscribe").env("LC_ALL", "C");
    command
}

/// Run the child until `stop`, calling `changed` for every line that matters
/// and once after a restart, for what was missed. Gives up when there is no
/// such program.
pub fn watch(mut command: Command, slot: &Slot, stop: &AtomicBool, mut changed: impl FnMut()) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The child must not outlive pilo, however pilo ends. The signal follows
    // the spawning thread, which lives as long as it reads the child.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut delay = Duration::ZERO;
    let mut restarted = false;
    while !stop.load(Ordering::SeqCst) {
        let started = Instant::now();
        match command.spawn() {
            Ok(mut child) => {
                let out = child.stdout.take();
                if let Ok(mut s) = slot.lock() {
                    *s = Some(child);
                }
                // A stop that came before the child was in the slot.
                if stop.load(Ordering::SeqCst) {
                    end(slot);
                    return;
                }
                if restarted {
                    changed();
                }
                if let Some(out) = out {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if is_audio_change(&line) {
                            changed();
                        }
                    }
                }
                end(slot);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(_) => {}
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        delay = delay_after(delay, started.elapsed());
        restarted = true;
        std::thread::sleep(delay);
    }
}

/// Kill and reap the child, if there is one.
pub fn end(slot: &Slot) {
    let child = slot.lock().ok().and_then(|mut s| s.take());
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outputs_sources_and_the_server_are_changes() {
        for line in [
            "Event 'change' on sink #56",
            "Event 'new' on source #57",
            "Event 'remove' on sink #56",
            "Event 'change' on server #4294967295",
        ] {
            assert!(is_audio_change(line), "{line}");
        }
        for line in [
            "Event 'new' on client #81",
            "Event 'change' on sink-input #12",
            "Event 'change' on source-output #13",
            "Event 'change' on card #40",
            "Connection failure: Connection refused",
            "",
        ] {
            assert!(!is_audio_change(line), "{line}");
        }
    }

    #[test]
    fn restarts_back_off_and_start_over_after_a_good_run() {
        let short = Duration::ZERO;
        let first = delay_after(Duration::ZERO, short);
        assert_eq!(first, FIRST_DELAY);
        assert_eq!(delay_after(first, short), FIRST_DELAY * 2);
        assert_eq!(delay_after(LAST_DELAY, short), LAST_DELAY);
        assert_eq!(delay_after(LAST_DELAY, HEALTHY), FIRST_DELAY);
    }

    #[test]
    fn a_child_that_dies_is_started_again_and_what_was_missed_is_read() {
        let slot = Slot::default();
        let stop = AtomicBool::new(false);
        let mut command = Command::new("sh");
        command.args(["-c", "echo \"Event 'change' on sink #1\""]);
        let mut changes = 0;
        watch(command, &slot, &stop, || {
            changes += 1;
            if changes == 3 {
                stop.store(true, Ordering::SeqCst);
            }
        });
        // The first run's line, the restart, the second run's line.
        assert_eq!(changes, 3);
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    fn ending_the_child_ends_the_watch() {
        let slot = Slot::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (slot.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut command = Command::new("sleep");
            command.arg("60");
            watch(command, &s, &st, || {});
        });
        while slot.lock().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        stop.store(true, Ordering::SeqCst);
        end(&slot);
        thread.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_missing_program_gives_up() {
        let stop = AtomicBool::new(false);
        watch(
            Command::new("/nonexistent/pactl"),
            &Slot::default(),
            &stop,
            || panic!("nothing to report"),
        );
    }
}
