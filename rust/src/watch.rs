//! Polling file watcher: calls `on_change` once the watched files stopped changing (a compile writes the BSP several times).
//! Plain polling on a thread, no dependency: a file system notification would fire on every partial write anyway.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stamp {
    Missing,
    File(u64, Option<SystemTime>),
}

fn stamp(f: &Path) -> Stamp {
    match std::fs::metadata(f) {
        Ok(m) => Stamp::File(m.len(), m.modified().ok()),
        Err(_) => Stamp::Missing,
    }
}

pub struct WatchOptions {
    /// Polling period (default 1 s).
    pub interval: Duration,
    /// Quiet time required after the last change (default 3 s).
    pub settle: Duration,
    /// Called once per burst of changes, as soon as the first one is seen.
    pub on_detect: Option<Box<dyn Fn() + Send>>,
    pub on_error: Option<Box<dyn Fn(String) + Send>>,
}

impl Default for WatchOptions {
    fn default() -> Self {
        WatchOptions { interval: Duration::from_millis(1000), settle: Duration::from_millis(3000), on_detect: None, on_error: None }
    }
}

/// Dropping or stopping the watcher ends the thread (a running `on_change` finishes first).
pub struct Watcher {
    _stop: Sender<()>,
}

impl Watcher {
    pub fn stop(self) {}
}

pub fn watch_files(files: Vec<PathBuf>, mut on_change: impl FnMut() -> Result<(), String> + Send + 'static, o: WatchOptions) -> Watcher {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut last: Vec<Stamp> = files.iter().map(|f| stamp(f)).collect();
        let mut seen: Vec<bool> = last.iter().map(|s| *s != Stamp::Missing).collect();
        let mut dirty_since: Option<Instant> = None;
        let mut announced = false;
        // a sender that is dropped disconnects the channel: that is the stop signal
        while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(o.interval) {
            let now: Vec<Stamp> = files.iter().map(|f| stamp(f)).collect();
            for (i, s) in now.iter().enumerate() {
                if *s != Stamp::Missing {
                    seen[i] = true;
                }
            }
            if now != last {
                last = now.clone();
                dirty_since = Some(Instant::now());
                if !announced {
                    announced = true;
                    if let Some(d) = &o.on_detect {
                        d();
                    }
                }
            }
            let Some(since) = dirty_since else { continue };
            if since.elapsed() < o.settle {
                continue;
            }
            if now.iter().zip(&seen).any(|(s, &was)| *s == Stamp::Missing && was) {
                continue; // being rewritten by the compiler: wait until it is back
            }
            dirty_since = None;
            announced = false;
            if let Err(e) = on_change() {
                if let Some(h) = &o.on_error {
                    h(e);
                }
            }
        }
    });
    Watcher { _stop: tx }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn fires_once_the_file_stopped_changing_then_again_on_the_next_change() {
        let dir = std::env::temp_dir().join(format!("ms_watch_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("map.bsp");
        std::fs::write(&file, "v1").unwrap();
        let (hits, detected) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (h, d) = (hits.clone(), detected.clone());
        let w = watch_files(
            vec![file.clone(), dir.join("never-there.vmf")],
            move || {
                h.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            WatchOptions { interval: Duration::from_millis(40), settle: Duration::from_millis(200), on_detect: Some(Box::new(move || { d.fetch_add(1, Ordering::SeqCst); })), on_error: None },
        );
        let sleep = |ms| std::thread::sleep(Duration::from_millis(ms));
        let n = || hits.load(Ordering::SeqCst);
        sleep(150);
        assert_eq!(n(), 0);
        std::fs::write(&file, "v2-partial").unwrap();
        sleep(90);
        std::fs::write(&file, "v2-complete").unwrap(); // a compile writes several times
        sleep(120);
        assert_eq!(n(), 0, "still settling");
        sleep(400);
        assert_eq!(n(), 1);
        assert_eq!(detected.load(Ordering::SeqCst), 1);
        std::fs::write(&file, "v3-longer-content").unwrap();
        sleep(500);
        assert_eq!(n(), 2);
        w.stop();
        sleep(100); // let the thread see the disconnect
        std::fs::write(&file, "v4").unwrap();
        sleep(350);
        assert_eq!(n(), 2, "stopped");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
