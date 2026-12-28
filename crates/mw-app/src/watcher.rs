use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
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
    generation: u64,
}

struct WatcherState {
    enabled: bool,
    stopped: bool,
    next_generation: u64,
    tabs: HashMap<u64, WatchedTab>,
}

/// Zero-dependency background file watcher supporting atomic saves (write+rename)
/// with write-stability debouncing.
///
/// Uses a `Condvar` to park completely when disabled or when no tabs are watched,
/// and performs all `std::fs::metadata` syscalls outside the mutex so the UI thread
/// never stalls on filesystem I/O.
pub struct HotReloader {
    shared: Arc<(Mutex<WatcherState>, Condvar)>,
}

impl HotReloader {
    pub fn start(enabled: bool, on_change: impl Fn(u64) + Send + 'static) -> Self {
        let shared = Arc::new((
            Mutex::new(WatcherState {
                enabled,
                stopped: false,
                next_generation: 1,
                tabs: HashMap::new(),
            }),
            Condvar::new(),
        ));

        let thread_shared = Arc::clone(&shared);

        thread::Builder::new()
            .name("mw-hot-reload".to_string())
            .spawn(move || {
                let (lock, cvar) = &*thread_shared;
                let mut poll_batch: Vec<(u64, u64, Vec<PathBuf>)> = Vec::new();
                let mut stat_results: Vec<(u64, u64, Vec<Option<FileStamp>>)> = Vec::new();
                let mut triggered: Vec<u64> = Vec::new();

                loop {
                    // 1. Wait until enabled & non-empty (or stopped), then snapshot paths under lock.
                    poll_batch.clear();
                    {
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while !guard.stopped && (!guard.enabled || guard.tabs.is_empty()) {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.stopped {
                            break;
                        }
                        // Sleep for POLL_INTERVAL interruptibly so stop / toggle wakes immediately.
                        let (g, _) = match cvar.wait_timeout(guard, POLL_INTERVAL) {
                            Ok(pair) => pair,
                            Err(_) => return,
                        };
                        if g.stopped {
                            break;
                        }
                        if !g.enabled || g.tabs.is_empty() {
                            continue;
                        }
                        for (&tab_id, entry) in &g.tabs {
                            poll_batch.push((tab_id, entry.generation, entry.paths.clone()));
                        }
                    }

                    // 2. Run all filesystem stat() syscalls WITHOUT holding the mutex.
                    stat_results.clear();
                    for (tab_id, generation, paths) in poll_batch.drain(..) {
                        let stamps = snapshot_paths(&paths);
                        stat_results.push((tab_id, generation, stamps));
                    }

                    // 3. Re-acquire lock briefly to compare stamps and advance debounce timers.
                    triggered.clear();
                    {
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        if guard.stopped || !guard.enabled {
                            continue;
                        }
                        let now = Instant::now();
                        for (tab_id, generation, current) in stat_results.drain(..) {
                            let Some(entry) = guard.tabs.get_mut(&tab_id) else {
                                continue;
                            };
                            // Ignore stale poll results if tab was re-watched while stat() ran.
                            if entry.generation != generation
                                || entry.baseline.len() != current.len()
                            {
                                continue;
                            }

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

                    for tab_id in triggered.drain(..) {
                        on_change(tab_id);
                    }
                }
            })
            .expect("failed to spawn hot-reload watcher thread");

        Self { shared }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let (lock, cvar) = &*self.shared;
        // Collect paths under lock, stat outside lock when re-enabling.
        let rebaseline_targets: Option<Vec<(u64, u64, Vec<PathBuf>)>> = {
            let Ok(mut guard) = lock.lock() else {
                return;
            };
            if enabled && !guard.enabled {
                let list = guard
                    .tabs
                    .iter()
                    .map(|(&id, e)| (id, e.generation, e.paths.clone()))
                    .collect();
                Some(list)
            } else {
                if !enabled {
                    for entry in guard.tabs.values_mut() {
                        entry.pending_snapshot = None;
                    }
                }
                guard.enabled = enabled;
                cvar.notify_one();
                None
            }
        };

        if let Some(targets) = rebaseline_targets {
            let fresh: Vec<(u64, u64, Vec<Option<FileStamp>>)> = targets
                .into_iter()
                .map(|(id, generation, paths)| (id, generation, snapshot_paths(&paths)))
                .collect();
            if let Ok(mut guard) = lock.lock() {
                for (id, generation, stamps) in fresh {
                    if let Some(entry) = guard.tabs.get_mut(&id)
                        && entry.generation == generation
                    {
                        entry.baseline = stamps;
                        entry.pending_snapshot = None;
                    }
                }
                guard.enabled = true;
                cvar.notify_one();
            }
        }
    }

    pub fn watch_tab(&self, tab_id: u64, paths: Vec<PathBuf>) {
        // Snapshot baseline stamps BEFORE acquiring the mutex.
        let baseline = snapshot_paths(&paths);
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            let generation = guard.next_generation;
            guard.next_generation += 1;
            guard.tabs.insert(
                tab_id,
                WatchedTab {
                    paths,
                    baseline,
                    pending_snapshot: None,
                    generation,
                },
            );
            cvar.notify_one();
        }
    }

    pub fn unwatch_tab(&self, tab_id: u64) {
        let (lock, _) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.tabs.remove(&tab_id);
        }
    }

    pub fn clear_tabs(&self) {
        let (lock, _) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.tabs.clear();
        }
    }
}

impl Drop for HotReloader {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.stopped = true;
            cvar.notify_all();
        }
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
