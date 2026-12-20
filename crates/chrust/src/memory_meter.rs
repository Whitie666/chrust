//! Measures how much memory Chrust uses, counting the Chromium processes it
//! starts as well as itself, the way a task manager would group them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const INTERVAL: Duration = Duration::from_secs(5);

/// What a Chromium helper process does, read from its `--type` switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Shell,
    Pages,
    Gpu,
    Network,
    Audio,
    Storage,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Shell => "Chrust window",
            Kind::Pages => "Web pages",
            Kind::Gpu => "GPU",
            Kind::Network => "Network",
            Kind::Audio => "Audio",
            Kind::Storage => "Storage",
            Kind::Other => "Other helpers",
        }
    }

    /// Classifies a process from its command line.
    pub fn from_args<S: AsRef<str>>(args: &[S]) -> Kind {
        let value = |name: &str| {
            args.iter()
                .find_map(|a| a.as_ref().strip_prefix(name).map(str::to_ascii_lowercase))
        };
        match value("--type=").as_deref() {
            None => Kind::Shell,
            Some("renderer") => Kind::Pages,
            Some("gpu-process") => Kind::Gpu,
            Some("utility") => match value("--utility-sub-type=") {
                Some(t) if t.contains("network") => Kind::Network,
                Some(t) if t.contains("audio") => Kind::Audio,
                Some(t) if t.contains("storage") => Kind::Storage,
                _ => Kind::Other,
            },
            Some(_) => Kind::Other,
        }
    }
}

/// Memory used by one kind of process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub kind: Kind,
    pub bytes: u64,
    pub processes: usize,
}

/// Memory used by Chrust and its helper processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// Resident memory (working set on Windows), in bytes. Memory that
    /// processes share is counted once per process, so this runs a little
    /// above what the system really spends.
    pub bytes: u64,
    /// Chrust itself plus every helper process.
    pub processes: usize,
    /// Per kind, largest first.
    pub groups: Vec<Group>,
}

/// "412 MB" or "1.3 GB".
pub fn format_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

impl Usage {
    pub fn short(&self) -> String {
        format_bytes(self.bytes)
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
                        ProcessRefreshKind::nothing()
                            .with_memory()
                            .with_cmd(UpdateKind::OnlyIfNotSet),
                    );
                    let parents = system
                        .processes()
                        .iter()
                        // Linux lists each thread too, with its process's memory.
                        .filter(|(_, p)| p.thread_kind().is_none())
                        .map(|(pid, p)| {
                            let args: Vec<_> =
                                p.cmd().iter().map(|a| a.to_string_lossy()).collect();
                            (*pid, (p.parent(), p.memory(), Kind::from_args(&args)))
                        });
                    let usage = measure(me, parents);
                    let changed = {
                        let mut slot = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let changed = slot.as_ref().is_none_or(|old: &Usage| {
                            old.processes != usage.processes
                                || old.bytes.abs_diff(usage.bytes) >= 1024 * 1024
                        });
                        *slot = Some(usage.clone());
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
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Adds up `root` and every process descended from it. `processes` gives
/// each process's parent, memory and kind.
fn measure<P>(root: P, processes: impl IntoIterator<Item = (P, (Option<P>, u64, Kind))>) -> Usage
where
    P: Copy + Eq + std::hash::Hash,
{
    let processes: HashMap<P, (Option<P>, u64, Kind)> = processes.into_iter().collect();
    let mut children: HashMap<P, Vec<P>> = HashMap::new();
    for (pid, (parent, _, _)) in &processes {
        if let Some(parent) = parent {
            children.entry(*parent).or_default().push(*pid);
        }
    }
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut groups: HashMap<Kind, Group> = HashMap::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue; // Windows reuses process ids, so cycles can happen
        }
        if let Some(&(_, bytes, kind)) = processes.get(&pid) {
            // Only the root is the shell; a child without --type is a helper.
            let kind = if pid != root && kind == Kind::Shell {
                Kind::Other
            } else {
                kind
            };
            let group = groups.entry(kind).or_insert(Group {
                kind,
                bytes: 0,
                processes: 0,
            });
            group.bytes += bytes;
            group.processes += 1;
        }
        stack.extend(children.get(&pid).into_iter().flatten().copied());
    }
    let mut groups: Vec<Group> = groups.into_values().collect();
    groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.kind.cmp(&b.kind)));
    Usage {
        bytes: groups.iter().map(|g| g.bytes).sum(),
        processes: groups.iter().map(|g| g.processes).sum(),
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_whole_tree_and_nothing_else() {
        let mb = 1024 * 1024;
        let table = [
            (1, (None, 100 * mb, Kind::Shell)),    // Chrust
            (2, (Some(1), 50 * mb, Kind::Gpu)),    // GPU process
            (3, (Some(1), 80 * mb, Kind::Pages)),  // page process
            (4, (Some(1), 10 * mb, Kind::Pages)),  // another
            (7, (Some(3), 5 * mb, Kind::Shell)),   // a child with no --type
            (5, (None, 999 * mb, Kind::Shell)),    // another program
            (6, (Some(5), 999 * mb, Kind::Pages)), // its child
        ];
        let usage = measure(1, table);
        assert_eq!(usage.processes, 5);
        assert_eq!(usage.bytes, 245 * mb);
        assert_eq!(usage.short(), "245 MB");
        let kinds: Vec<_> = usage.groups.iter().map(|g| (g.kind, g.processes)).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Shell, 1),
                (Kind::Pages, 2),
                (Kind::Gpu, 1),
                (Kind::Other, 1)
            ]
        );
    }

    #[test]
    fn survives_a_parent_cycle() {
        let usage = measure(
            1,
            [
                (1, (Some(2), 1, Kind::Shell)),
                (2, (Some(1), 1, Kind::Pages)),
            ],
        );
        assert_eq!(usage.processes, 2);
    }

    #[test]
    fn shows_gigabytes() {
        assert_eq!(format_bytes(1395 * 1024 * 1024), "1.4 GB");
    }

    #[test]
    fn reads_chromium_process_types() {
        let k = |args: &[&str]| Kind::from_args(args);
        assert_eq!(k(&["chrust.exe"]), Kind::Shell);
        assert_eq!(k(&["chrust.exe", "--type=renderer", "--foo"]), Kind::Pages);
        assert_eq!(k(&["chrust.exe", "--type=gpu-process"]), Kind::Gpu);
        assert_eq!(
            k(&[
                "x",
                "--type=utility",
                "--utility-sub-type=network.mojom.NetworkService"
            ]),
            Kind::Network
        );
        assert_eq!(
            k(&[
                "x",
                "--type=utility",
                "--utility-sub-type=audio.mojom.AudioService"
            ]),
            Kind::Audio
        );
        assert_eq!(k(&["x", "--type=crashpad-handler"]), Kind::Other);
    }
}
