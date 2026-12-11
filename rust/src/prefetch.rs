//! Opens and closes every file once, several at a time. With a real-time antivirus (Windows Defender) the first open of a
//! file that was just written blocks for ~3 ms while it is scanned: 3000 files cost 10 s one after the other, ~2.5 s in
//! parallel (measured). Later opens are free, so the sequential passes that follow (texture optimiser, .gma writer) run
//! at full speed. Without an antivirus this costs a fraction of a second.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn prefetch(files: &[PathBuf], concurrency: usize) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..concurrency.min(files.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(f) = files.get(i) else { break };
                let _ = std::fs::File::open(f); // the real pass reports an unreadable file
            });
        }
    });
}
