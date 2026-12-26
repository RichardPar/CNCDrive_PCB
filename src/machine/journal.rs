//! Remembers where the head is in work coordinates, so that work zero can be
//! put back after the controller restarts (which it does whenever the USB port
//! is reopened, and then counts from wherever the head happens to be).

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub wpos: [f64; 3],
    /// The head was still moving, so it may have travelled on from `wpos`.
    pub moving: bool,
    /// An alarm has thrown the controller's position into doubt.
    pub lost: bool,
    /// The connection was closed on purpose with all well: nothing to offer.
    #[serde(default)]
    pub clean: bool,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

pub struct Journal {
    latest: Mutex<Option<Saved>>,
    /// Writes happen on their own thread: a slow SD card must not stall a job.
    writer: Option<Sender<Saved>>,
}

impl Journal {
    /// `path` of `None` remembers only for as long as the program runs.
    pub fn open(path: Option<PathBuf>) -> Arc<Journal> {
        let latest = path.as_ref().and_then(|p| serde_json::from_slice(&fs::read(p).ok()?).ok());
        let writer = path.map(|path| {
            let (tx, rx) = channel::<Saved>();
            thread::spawn(move || {
                while let Ok(mut saved) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        saved = newer;
                    }
                    if let Err(e) = write(&path, &saved) {
                        eprintln!("cannot save the machine position to {}: {e}", path.display());
                    }
                }
            });
            tx
        });
        Arc::new(Journal { latest: Mutex::new(latest), writer })
    }

    pub fn load(&self) -> Option<Saved> {
        *self.latest.lock().unwrap()
    }

    pub fn save(&self, saved: Saved) {
        *self.latest.lock().unwrap() = Some(saved);
        if let Some(w) = &self.writer {
            let _ = w.send(saved);
        }
    }
}

/// Replace the file in one step, so that a power cut leaves old or new.
fn write(path: &Path, saved: &Saved) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut f = File::create(&tmp)?;
    f.write_all(&serde_json::to_vec(saved)?)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("cncdrive-journal-{}", std::process::id()));
        let path = dir.join("position.json");
        let saved = Saved { wpos: [1.0, 2.0, 3.0], moving: true, lost: false, clean: false, at: 7 };
        Journal::open(Some(path.clone())).save(saved);
        let start = Instant::now();
        while Journal::open(Some(path.clone())).load() != Some(saved) {
            assert!(start.elapsed() < Duration::from_secs(10), "never written");
            thread::sleep(Duration::from_millis(10));
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
