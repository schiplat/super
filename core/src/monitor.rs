use crate::manager::Command;
use common::{DiskPartitionStats, SystemStats};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;
use sysinfo::{
    CpuRefreshKind, Disks, MemoryRefreshKind, Pid as SysPid, ProcessRefreshKind, ProcessesToUpdate,
    RefreshKind, System,
};
use tokio::sync::mpsc;
use uuid::Uuid;

/// Resource monitor: collects CPU/mem in a background thread and sends to Manager.
pub struct ResourceMonitor {
    /// Every watched instance: program id → set of PIDs. Scheduled tasks with
    /// `max_concurrent > 1` can have several live PIDs under one program id.
    pid_mapping: Arc<RwLock<HashMap<Uuid, HashSet<u32>>>>,
    system_stats: Arc<RwLock<SystemStats>>,
}

impl ResourceMonitor {
    pub fn new(tx_manager: mpsc::Sender<Command>) -> std::io::Result<Self> {
        let pid_mapping = Arc::new(RwLock::new(HashMap::new()));
        let system_stats = Arc::new(RwLock::new(SystemStats::default()));

        let mapping_clone = pid_mapping.clone();
        let stats_clone = system_stats.clone();

        thread::Builder::new()
            .name("super-monitor".to_string())
            .spawn(move || {
                Self::run_loop(mapping_clone, stats_clone, tx_manager);
            })?;

        Ok(Self {
            pid_mapping,
            system_stats,
        })
    }

    pub fn watch(&self, id: Uuid, pid: u32) {
        if let Ok(mut map) = self.pid_mapping.write() {
            map.entry(id).or_default().insert(pid);
        }
    }

    /// Stop tracking one exited instance; drops the program entry when no
    /// instances remain.
    pub fn unwatch_pid(&self, id: &Uuid, pid: u32) {
        if let Ok(mut map) = self.pid_mapping.write()
            && let Some(pids) = map.get_mut(id)
        {
            pids.remove(&pid);
            if pids.is_empty() {
                map.remove(id);
            }
        }
    }

    /// Stop tracking every instance of a program.
    pub fn unwatch(&self, id: &Uuid) {
        if let Ok(mut map) = self.pid_mapping.write() {
            map.remove(id);
        }
    }

    pub fn system_stats(&self) -> SystemStats {
        self.system_stats
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn collect_disks(disks: &mut Disks) -> Vec<DiskPartitionStats> {
        disks.refresh(true);
        let mut out: Vec<DiskPartitionStats> = disks
            .iter()
            .filter_map(|d| {
                let total = d.total_space();
                // Skip tiny / pseudo volumes (macOS system slices, empty mounts).
                if total < 1_073_741_824 {
                    return None;
                }
                let fs = d.file_system().to_string_lossy().to_ascii_lowercase();
                if matches!(
                    fs.as_str(),
                    "autofs"
                        | "devfs"
                        | "devtmpfs"
                        | "proc"
                        | "sysfs"
                        | "cgroup"
                        | "cgroup2"
                        | "squashfs"
                        | "overlay"
                ) {
                    return None;
                }
                let mount = d.mount_point().to_string_lossy().to_string();
                if mount.is_empty() {
                    return None;
                }
                Some(DiskPartitionStats {
                    mount_point: mount,
                    available_bytes: d.available_space(),
                    total_bytes: total,
                    name: {
                        let n = d.name().to_string_lossy();
                        if n.is_empty() {
                            None
                        } else {
                            Some(n.into_owned())
                        }
                    },
                })
            })
            .collect();
        out.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
        out.truncate(12);
        out
    }

    fn run_loop(
        mapping: Arc<RwLock<HashMap<Uuid, HashSet<u32>>>>,
        system_stats: Arc<RwLock<SystemStats>>,
        tx: mpsc::Sender<Command>,
    ) {
        // sysinfo 0.40 made the constructors fallible; a monitor that cannot
        // init is retried on the same 3s cadence as the collection loop
        // rather than silently killing the thread.
        let mut sys = loop {
            match System::new_with_specifics(
                RefreshKind::nothing()
                    .with_cpu(CpuRefreshKind::everything())
                    .with_memory(MemoryRefreshKind::everything())
                    .with_processes(ProcessRefreshKind::nothing().with_cpu().with_memory()),
            ) {
                Ok(sys) => break sys,
                Err(e) => {
                    tracing::error!("super-monitor: system init failed: {e}; retrying in 3s");
                    thread::sleep(Duration::from_secs(3));
                }
            }
        };
        let mut disks = loop {
            match Disks::new() {
                Ok(disks) => break disks,
                Err(e) => {
                    tracing::error!("super-monitor: disks init failed: {e}; retrying in 3s");
                    thread::sleep(Duration::from_secs(3));
                }
            }
        };

        loop {
            thread::sleep(Duration::from_secs(3));

            sys.refresh_cpu_all();
            sys.refresh_memory();
            let disk_stats = Self::collect_disks(&mut disks);

            if let Ok(mut stats) = system_stats.write() {
                *stats = SystemStats {
                    cpu_percent: sys.global_cpu_usage(),
                    memory_used_bytes: sys.used_memory(),
                    memory_total_bytes: sys.total_memory(),
                    timestamp: chrono::Utc::now().timestamp() as u64,
                    disks: disk_stats,
                };
            }

            let targets: Vec<(Uuid, u32)> = {
                if let Ok(map) = mapping.read() {
                    map.iter()
                        .flat_map(|(id, pids)| pids.iter().map(move |pid| (*id, *pid)))
                        .collect()
                } else {
                    vec![]
                }
            };

            if targets.is_empty() {
                continue;
            }

            let mut updates = HashMap::new();

            let sys_pids: Vec<SysPid> = targets
                .iter()
                .map(|(_, raw)| SysPid::from(*raw as usize))
                .collect();

            sys.refresh_processes(ProcessesToUpdate::Some(&sys_pids), true);

            for (id, raw_pid) in targets {
                let pid = SysPid::from(raw_pid as usize);
                if let Some(proc) = sys.process(pid) {
                    updates.insert((id, raw_pid), (proc.cpu_usage(), proc.memory()));
                }
            }

            if !updates.is_empty() {
                match tx.try_send(Command::InternalMetricsUpdate { metrics: updates }) {
                    Ok(_) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                }
            }
        }
    }
}
