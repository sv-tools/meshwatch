use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const POLL_INTERVAL: Duration = Duration::from_millis(180);
const STABILITY_DEBOUNCE: Duration = Duration::from_millis(140);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn read_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn snapshot_paths(paths: &[PathBuf]) -> Vec<Option<FileStamp>> {
    paths.iter().map(|p| read_stamp(p)).collect()
}

struct WatchedTab {
    paths: Vec<PathBuf>,
    baseline: Vec<Option<FileStamp>>,
    pending_snapshot: Option<(Vec<Option<FileStamp>>, Instant)>,
}

struct WatcherState {
    enabled: bool,
    tabs: HashMap<u64, WatchedTab>,
}

/// Zero-dependency background file watcher supporting atomic saves (write+rename)
/// with write-stability debouncing so half-written exports never trigger reload errors.
pub struct HotReloader {
    state: Arc<Mutex<WatcherState>>,
    stop: Arc<AtomicBool>,
}

impl HotReloader {
    pub fn start(enabled: bool, on_change: impl Fn(u64) + Send + 'static) -> Self {
        let state = Arc::new(Mutex::new(WatcherState {
            enabled,
            tabs: HashMap::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let thread_state = Arc::clone(&state);
        let thread_stop = Arc::clone(&stop);

        thread::Builder::new()
            .name("mw-hot-reload".to_string())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    thread::sleep(POLL_INTERVAL);
                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }

                    let mut triggered = Vec::new();
                    if let Ok(mut guard) = thread_state.lock()
                        && guard.enabled
                    {
                        let now = Instant::now();
                        for (&tab_id, entry) in &mut guard.tabs {
                            let current = snapshot_paths(&entry.paths);

                            // If any previously-existing file is momentarily absent (mid-atomic-rename),
                            // wait until it reappears instead of firing a spurious error.
                            let missing_during_write = entry
                                .baseline
                                .iter()
                                .zip(current.iter())
                                .any(|(base, cur)| base.is_some() && cur.is_none());
                            if missing_during_write {
                                entry.pending_snapshot = None;
                                continue;
                            }

                            if current == entry.baseline {
                                entry.pending_snapshot = None;
                                continue;
                            }

                            match &mut entry.pending_snapshot {
                                Some((pending, since)) if *pending == current => {
                                    if now.duration_since(*since) >= STABILITY_DEBOUNCE {
                                        entry.baseline = current;
                                        entry.pending_snapshot = None;
                                        triggered.push(tab_id);
                                    }
                                }
                                slot => {
                                    *slot = Some((current, now));
                                }
                            }
                        }
                    }

                    for tab_id in triggered {
                        on_change(tab_id);
                    }
                }
            })
            .expect("failed to spawn hot-reload watcher thread");

        Self { state, stop }
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.state.lock() {
            if enabled && !guard.enabled {
                // Re-baseline all watched tabs when re-enabling so edits made
                // while paused don't immediately fire a stale reload.
                for entry in guard.tabs.values_mut() {
                    entry.baseline = snapshot_paths(&entry.paths);
                    entry.pending_snapshot = None;
                }
            } else if !enabled {
                for entry in guard.tabs.values_mut() {
                    entry.pending_snapshot = None;
                }
            }
            guard.enabled = enabled;
        }
    }

    pub fn watch_tab(&self, tab_id: u64, paths: Vec<PathBuf>) {
        let baseline = snapshot_paths(&paths);
        if let Ok(mut guard) = self.state.lock() {
            guard.tabs.insert(
                tab_id,
                WatchedTab {
                    paths,
                    baseline,
                    pending_snapshot: None,
                },
            );
        }
    }

    pub fn unwatch_tab(&self, tab_id: u64) {
        if let Ok(mut guard) = self.state.lock() {
            guard.tabs.remove(&tab_id);
        }
    }

    pub fn clear_tabs(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.tabs.clear();
        }
    }
}

impl Drop for HotReloader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn hot_reloader_triggers_on_modification_and_respects_disable() {
        let dir = std::env::temp_dir().join(format!("mw_watch_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("asset.glb");
        std::fs::write(&file, b"v1").unwrap();

        let (tx, rx) = mpsc::channel();
        let watcher = HotReloader::start(true, move |tab_id| {
            let _ = tx.send(tab_id);
        });
        watcher.watch_tab(7, vec![file.clone()]);

        // Modify file -> should fire reload for tab 7
        std::fs::write(&file, b"version-2-longer").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(2));
        assert_eq!(got, Ok(7));

        // Disable watcher -> modify file -> should NOT fire
        watcher.set_enabled(false);
        std::fs::write(&file, b"version-3-while-disabled").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(550)).is_err());

        // Re-enable watcher -> baseline refreshes, no spurious reload
        watcher.set_enabled(true);
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());

        // Modify again while enabled -> fires cleanly
        std::fs::write(&file, b"version-4-reenabled-and-longer").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(7));

        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hot_reloader_handles_atomic_rename_replacement() {
        let dir = std::env::temp_dir().join(format!("mw_watch_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("model.glb");
        let tmp = dir.join("model.glb.tmp");
        std::fs::write(&file, b"initial").unwrap();

        let (tx, rx) = mpsc::channel();
        let watcher = HotReloader::start(true, move |tab_id| {
            let _ = tx.send(tab_id);
        });
        watcher.watch_tab(42, vec![file.clone()]);

        std::fs::write(&tmp, b"atomically-replaced-payload").unwrap();
        std::fs::rename(&tmp, &file).unwrap();

        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(42));

        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
