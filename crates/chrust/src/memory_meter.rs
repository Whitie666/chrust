//! Measures how much memory Chrust uses, counting the Chromium processes it
//! starts as well as itself, the way a task manager would group them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

const INTERVAL: Duration = Duration::from_secs(5);

/// Memory used by Chrust and its helper processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Resident memory (working set on Windows), in bytes. Memory that
    /// processes share is counted once per process, so this runs a little
    /// above what the system really spends.
    pub bytes: u64,
    /// Chrust itself plus every helper process.
    pub processes: usize,
}

impl Usage {
    /// "412 MB" or "1.3 GB".
    pub fn short(self) -> String {
        let mb = self.bytes as f64 / (1024.0 * 1024.0);
        if mb >= 1024.0 {
            format!("{:.1} GB", mb / 1024.0)
        } else {
            format!("{mb:.0} MB")
        }
    }
}

/// Measures in a background thread every few seconds, and asks for a
/// repaint when the number changes.
#[derive(Debug, Clone)]
pub struct MemoryMeter {
    latest: Arc<Mutex<Option<Usage>>>,
}

impl MemoryMeter {
    pub fn start(ctx: egui::Context) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let shared = latest.clone();
        let spawned = std::thread::Builder::new()
            .name("chrust-memory-meter".into())
            .spawn(move || {
                let Ok(me) = sysinfo::get_current_pid() else {
                    return;
                };
                let Ok(mut system) = System::new() else {
                    return;
                };
                loop {
                    system.refresh_processes_specifics(
                        ProcessesToUpdate::All,
                        true,
                        ProcessRefreshKind::nothing().with_memory(),
                    );
                    let parents = system
                        .processes()
                        .iter()
                        // Linux lists each thread too, with its process's memory.
                        .filter(|(_, p)| p.thread_kind().is_none())
                        .map(|(pid, p)| (*pid, (p.parent(), p.memory())));
                    let usage = measure(me, parents);
                    let changed = {
                        let mut slot = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let changed = slot.is_none_or(|old: Usage| {
                            old.processes != usage.processes
                                || old.bytes.abs_diff(usage.bytes) >= 1024 * 1024
                        });
                        *slot = Some(usage);
                        changed
                    };
                    if changed {
                        ctx.request_repaint();
                    }
                    std::thread::sleep(INTERVAL);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("memory meter not started: {e}");
        }
        Self { latest }
    }

    pub fn latest(&self) -> Option<Usage> {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Adds up `root` and every process descended from it. `processes` gives
/// each process's parent and memory.
fn measure<P>(root: P, processes: impl IntoIterator<Item = (P, (Option<P>, u64))>) -> Usage
where
    P: Copy + Eq + std::hash::Hash,
{
    let processes: HashMap<P, (Option<P>, u64)> = processes.into_iter().collect();
    let mut children: HashMap<P, Vec<P>> = HashMap::new();
    for (pid, (parent, _)) in &processes {
        if let Some(parent) = parent {
            children.entry(*parent).or_default().push(*pid);
        }
    }
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut usage = Usage {
        bytes: 0,
        processes: 0,
    };
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue; // Windows reuses process ids, so cycles can happen
        }
        if let Some((_, bytes)) = processes.get(&pid) {
            usage.bytes += bytes;
            usage.processes += 1;
        }
        stack.extend(children.get(&pid).into_iter().flatten().copied());
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_whole_tree_and_nothing_else() {
        let mb = 1024 * 1024;
        let table = [
            (1, (None, 100 * mb)),    // Chrust
            (2, (Some(1), 50 * mb)),  // GPU process
            (3, (Some(1), 80 * mb)),  // page process
            (4, (Some(3), 10 * mb)),  // grandchild
            (5, (None, 999 * mb)),    // another program
            (6, (Some(5), 999 * mb)), // its child
        ];
        let usage = measure(1, table);
        assert_eq!(usage.processes, 4);
        assert_eq!(usage.bytes, 240 * mb);
        assert_eq!(usage.short(), "240 MB");
    }

    #[test]
    fn survives_a_parent_cycle() {
        let usage = measure(1, [(1, (Some(2), 1)), (2, (Some(1), 1))]);
        assert_eq!(usage.processes, 2);
    }

    #[test]
    fn shows_gigabytes() {
        let usage = Usage {
            bytes: 1395 * 1024 * 1024,
            processes: 9,
        };
        assert_eq!(usage.short(), "1.4 GB");
    }
}
