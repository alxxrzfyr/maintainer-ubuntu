//! Stateful metric sampling, owned by a bounded application worker.

use std::collections::HashMap;
use std::ops::{BitAnd, BitOr, BitOrAssign};
use std::path::Path;
use std::time::Instant;

use crate::capability::{Capability, UnavailableReason};
use crate::metrics::cpu::read_cpu_sample_from_content;
use crate::metrics::disk::read_mounts_with_capacity_from_content;
use crate::metrics::memory::parse_meminfo;
use crate::metrics::network::parse_net_dev;
use crate::metrics::{
    CpuSample, NetCounters, NetworkSnapshot, ProcessIdentity, ProcessSnapshot, SystemSnapshot,
    TemperatureCollector, compute_cpu_snapshot, read_proc_text_into, read_processes,
};

const MAX_PROCESS_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// Bitmask of metric subsystems to sample in a collection pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleScope(u8);

impl SampleScope {
    pub const CPU: Self = Self(1 << 0);
    pub const MEMORY: Self = Self(1 << 1);
    pub const DISKS: Self = Self(1 << 2);
    pub const NETWORK: Self = Self(1 << 3);
    pub const TEMPERATURES: Self = Self(1 << 4);
    pub const PROCESSES: Self = Self(1 << 5);
    /// All overview metrics (everything except the process table).
    pub const OVERVIEW: Self =
        Self(Self::CPU.0 | Self::MEMORY.0 | Self::DISKS.0 | Self::NETWORK.0 | Self::TEMPERATURES.0);
    /// Every metric subsystem including the process table.
    pub const ALL: Self = Self(Self::OVERVIEW.0 | Self::PROCESSES.0);

    /// Returns `true` if all bits in `other` are set in `self`.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns the union of `self` and `other`.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the raw bitmask.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Construct from raw bits, masking off unknown flags.
    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }
}

impl Default for SampleScope {
    fn default() -> Self {
        Self::OVERVIEW
    }
}

impl BitOr for SampleScope {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for SampleScope {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for SampleScope {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

fn scope_omitted<T>() -> Capability<T> {
    Capability::Unavailable(UnavailableReason {
        code: "scope-omitted",
        message: "Metric not requested in sample scope".into(),
        remediation: None,
    })
}

/// Keeps metric delta baselines and reusable `/proc` read buffers between samples.
#[derive(Default)]
pub struct SystemCollector {
    prev_cpu: Option<CpuSample>,
    prev_net: Option<(HashMap<String, NetCounters>, Instant)>,
    prev_process_ticks: HashMap<ProcessIdentity, u64>,
    temperatures: TemperatureCollector,
    stat_buf: String,
    meminfo_buf: String,
    mounts_buf: String,
    net_dev_buf: String,
}

impl SystemCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Blocking Linux reads: call only from a background worker.
    pub fn collect(&mut self, needs_processes: bool) -> SystemSnapshot {
        let scope = if needs_processes {
            SampleScope::ALL
        } else {
            SampleScope::OVERVIEW
        };
        self.collect_scoped(scope)
    }

    /// Collect only the subsystems selected by `scope`.
    ///
    /// Blocking Linux reads: call only from a background worker.
    pub fn collect_scoped(&mut self, scope: SampleScope) -> SystemSnapshot {
        self.collect_at(Path::new("/proc"), Path::new("/sys"), Instant::now(), scope)
    }

    fn collect_at(
        &mut self,
        proc_path: &Path,
        sys_path: &Path,
        now: Instant,
        scope: SampleScope,
    ) -> SystemSnapshot {
        let mut cpu_total_delta: Option<u64> = None;
        let cpu = if scope.contains(SampleScope::CPU) {
            let result = read_proc_text_into(&proc_path.join("stat"), &mut self.stat_buf)
                .and_then(|()| read_cpu_sample_from_content(&self.stat_buf, now));
            match result {
                Ok(sample) => {
                    let snapshot = match &self.prev_cpu {
                        Some(prev) => {
                            cpu_total_delta =
                                Some(sample.total.total().saturating_sub(prev.total.total()));
                            compute_cpu_snapshot(prev, &sample)
                        }
                        None => crate::metrics::CpuSnapshot {
                            total_percent: 0.0,
                            per_core_percent: vec![0.0; sample.cores.len()],
                        },
                    };
                    self.prev_cpu = Some(sample);
                    Capability::Available(snapshot)
                }
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "proc-stat-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            }
        } else {
            scope_omitted()
        };

        let memory = if scope.contains(SampleScope::MEMORY) {
            let result = read_proc_text_into(&proc_path.join("meminfo"), &mut self.meminfo_buf)
                .and_then(|()| parse_meminfo(&self.meminfo_buf));
            match result {
                Ok(m) => Capability::Available(m),
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "meminfo-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            }
        } else {
            scope_omitted()
        };

        let disks = if scope.contains(SampleScope::DISKS) {
            let result = read_proc_text_into(&proc_path.join("mounts"), &mut self.mounts_buf)
                .and_then(|()| read_mounts_with_capacity_from_content(&self.mounts_buf));
            match result {
                Ok(d) => Capability::Available(d),
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "mounts-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            }
        } else {
            scope_omitted()
        };

        let network = if scope.contains(SampleScope::NETWORK) {
            let result = read_proc_text_into(&proc_path.join("net/dev"), &mut self.net_dev_buf)
                .and_then(|()| parse_net_dev(&self.net_dev_buf));
            match result {
                Ok(counters) => {
                    let prev = self.prev_net.take();
                    let snapshots: Vec<NetworkSnapshot> = counters
                        .iter()
                        .map(|(iface, c)| {
                            let (rx_rate, tx_rate) = match &prev {
                                Some((prev_counters, prev_time)) => {
                                    let elapsed = now.duration_since(*prev_time).as_secs_f64();
                                    if elapsed > 0.0 {
                                        if let Some(pc) = prev_counters.get(iface) {
                                            let rx = (c.rx_bytes.saturating_sub(pc.rx_bytes))
                                                as f64
                                                / elapsed;
                                            let tx = (c.tx_bytes.saturating_sub(pc.tx_bytes))
                                                as f64
                                                / elapsed;
                                            (Some(rx), Some(tx))
                                        } else {
                                            (None, None)
                                        }
                                    } else {
                                        (None, None)
                                    }
                                }
                                None => (None, None),
                            };
                            NetworkSnapshot {
                                interface: iface.clone(),
                                is_loopback: iface == "lo",
                                rx_bytes: c.rx_bytes,
                                tx_bytes: c.tx_bytes,
                                rx_packets: c.rx_packets,
                                tx_packets: c.tx_packets,
                                rx_errors: c.rx_errors,
                                tx_errors: c.tx_errors,
                                rx_bytes_per_sec: rx_rate,
                                tx_bytes_per_sec: tx_rate,
                            }
                        })
                        .collect();
                    self.prev_net = Some((counters, now));
                    Capability::Available(snapshots)
                }
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "net-dev-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            }
        } else {
            scope_omitted()
        };

        let temperatures = if scope.contains(SampleScope::TEMPERATURES) {
            match self.temperatures.read(sys_path) {
                Ok(t) => Capability::Available(t),
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "hwmon-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            }
        } else {
            scope_omitted()
        };

        let processes = if scope.contains(SampleScope::PROCESSES) {
            let result = match read_processes(proc_path) {
                Ok(mut p) => {
                    let bytes = p
                        .capacity()
                        .saturating_mul(std::mem::size_of::<ProcessSnapshot>())
                        .saturating_add(
                            p.iter()
                                .map(|process| process.name.capacity())
                                .fold(0usize, usize::saturating_add),
                        );
                    if bytes <= MAX_PROCESS_CACHE_BYTES {
                        let mut next_ticks = HashMap::with_capacity(p.len());
                        let valid_cpu_delta = cpu_total_delta.filter(|&delta| delta > 0);
                        for proc_snap in &mut p {
                            let proc_ticks =
                                proc_snap.utime_ticks.saturating_add(proc_snap.stime_ticks);
                            if let Some(cpu_delta) = valid_cpu_delta
                                && let Some(&prev_ticks) =
                                    self.prev_process_ticks.get(&proc_snap.identity)
                            {
                                let proc_delta = proc_ticks.saturating_sub(prev_ticks);
                                proc_snap.cpu_percent =
                                    Some((proc_delta as f64 / cpu_delta as f64) * 100.0);
                            }
                            next_ticks.insert(proc_snap.identity.clone(), proc_ticks);
                        }
                        self.prev_process_ticks = next_ticks;
                        Capability::Available(p)
                    } else {
                        self.prev_process_ticks.clear();
                        Capability::Unavailable(UnavailableReason {
                            code: "proc-cache-limit",
                            message: "Process list exceeds the 4 MiB monitoring cache budget"
                                .into(),
                            remediation: None,
                        })
                    }
                }
                Err(e) => Capability::Unavailable(UnavailableReason {
                    code: "proc-read",
                    message: e.to_string(),
                    remediation: None,
                }),
            };
            Some(result)
        } else {
            if !self.prev_process_ticks.is_empty() {
                self.prev_process_ticks.clear();
                self.prev_process_ticks.shrink_to_fit();
            }
            None
        };

        SystemSnapshot {
            cpu,
            memory,
            disks,
            network,
            temperatures,
            processes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
    }

    fn net_sample(rx: u64, tx: u64, added: bool) -> String {
        format!(
            "header\nheader\neth0: {rx} 1 0 0 0 0 0 0 {tx} 1 0 0 0 0 0 0\n{}",
            if added {
                "wlan0: 9000 1 0 0 0 0 0 0 8000 1 0 0 0 0 0 0\n"
            } else {
                ""
            }
        )
    }

    #[test]
    fn consecutive_samples_keep_cpu_deltas_and_interface_rate_baselines() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("net")).unwrap();
        fs::copy(fixtures().join("proc/stat"), temp.path().join("stat")).unwrap();
        fs::write(temp.path().join("net/dev"), net_sample(100, 200, false)).unwrap();
        let mut collector = SystemCollector::new();
        let start = Instant::now();
        let first = collector.collect_at(
            temp.path(),
            &fixtures().join("sys"),
            start,
            SampleScope::OVERVIEW,
        );
        assert_eq!(first.cpu.as_value().unwrap().total_percent, 0.0);
        assert!(
            first.network.as_value().unwrap()[0]
                .rx_bytes_per_sec
                .is_none()
        );
        fs::copy(
            fixtures().join("proc/stat_sample2"),
            temp.path().join("stat"),
        )
        .unwrap();
        fs::write(temp.path().join("net/dev"), net_sample(300, 300, true)).unwrap();
        let second = collector.collect_at(
            temp.path(),
            &fixtures().join("sys"),
            start + Duration::from_secs(2),
            SampleScope::OVERVIEW,
        );
        assert!(second.cpu.as_value().unwrap().total_percent > 0.0);
        let network = second.network.as_value().unwrap();
        let existing = network
            .iter()
            .find(|sample| sample.interface == "eth0")
            .unwrap();
        assert_eq!(existing.rx_bytes_per_sec, Some(100.0));
        assert_eq!(existing.tx_bytes_per_sec, Some(50.0));
        assert!(
            network
                .iter()
                .find(|sample| sample.interface == "wlan0")
                .unwrap()
                .rx_bytes_per_sec
                .is_none()
        );
    }

    #[test]
    fn unrequested_process_samples_omit_data_instead_of_cloning_cached_results() {
        let mut collector = SystemCollector::new();
        let start = Instant::now();
        let absent = Path::new("/nonexistent-maintainer-collector-fixture");
        assert!(
            collector
                .collect_at(absent, absent, start, SampleScope::OVERVIEW)
                .processes
                .is_none()
        );
        let requested = collector.collect_at(
            &fixtures().join("proc"),
            &fixtures().join("sys"),
            start,
            SampleScope::ALL,
        );
        assert!(
            !requested
                .processes
                .as_ref()
                .unwrap()
                .as_value()
                .unwrap()
                .is_empty()
        );
        assert!(
            collector
                .collect_at(
                    absent,
                    absent,
                    start + Duration::from_secs(2),
                    SampleScope::OVERVIEW
                )
                .processes
                .is_none()
        );
        let failed = collector.collect_at(
            absent,
            absent,
            start + Duration::from_secs(4),
            SampleScope::ALL,
        );
        assert!(
            matches!(failed.processes, Some(Capability::Unavailable(ref reason)) if reason.code == "proc-read")
        );
        assert!(
            collector
                .collect_at(
                    absent,
                    absent,
                    start + Duration::from_secs(6),
                    SampleScope::OVERVIEW
                )
                .processes
                .is_none()
        );
    }

    #[test]
    fn oversized_process_names_are_not_retained_in_the_monitoring_cache() {
        let temp = tempfile::tempdir().unwrap();
        let process = temp.path().join("1234");
        fs::create_dir(&process).unwrap();
        let stat = fs::read_to_string(fixtures().join("proc/1234/stat")).unwrap();
        fs::write(
            process.join("stat"),
            stat.replace("firefox", &"x".repeat(MAX_PROCESS_CACHE_BYTES)),
        )
        .unwrap();
        let mut collector = SystemCollector::new();
        let sample =
            collector.collect_at(temp.path(), temp.path(), Instant::now(), SampleScope::ALL);
        assert!(
            matches!(sample.processes, Some(Capability::Unavailable(ref reason)) if reason.code == "proc-cache-limit")
        );
        assert!(
            collector
                .collect_at(
                    temp.path(),
                    temp.path(),
                    Instant::now(),
                    SampleScope::OVERVIEW
                )
                .processes
                .is_none()
        );
    }

    #[test]
    fn scoped_collection_omits_unrequested_subsystems() {
        let mut collector = SystemCollector::new();
        let snapshot = collector.collect_at(
            &fixtures().join("proc"),
            &fixtures().join("sys"),
            Instant::now(),
            SampleScope::CPU | SampleScope::MEMORY,
        );
        assert!(snapshot.cpu.as_value().is_some());
        assert!(snapshot.memory.as_value().is_some());
        assert!(matches!(
            snapshot.disks,
            Capability::Unavailable(ref reason) if reason.code == "scope-omitted"
        ));
        assert!(matches!(
            snapshot.network,
            Capability::Unavailable(ref reason) if reason.code == "scope-omitted"
        ));
        assert!(matches!(
            snapshot.temperatures,
            Capability::Unavailable(ref reason) if reason.code == "scope-omitted"
        ));
        assert!(snapshot.processes.is_none());
    }

    #[test]
    fn process_cpu_percent_computed_from_deltas_and_prunes_vanished_pids() {
        let temp = tempfile::tempdir().unwrap();
        let p1 = temp.path().join("100");
        let p2 = temp.path().join("200");
        fs::create_dir_all(&p1).unwrap();
        fs::create_dir_all(&p2).unwrap();

        // Total CPU ticks = 100+0+0+900+0+0+0 = 1000
        fs::write(temp.path().join("stat"), "cpu  100 0 0 900 0 0 0 0 0 0\n").unwrap();
        // Process 100: utime=10, stime=5 (total 15), start_time=500
        fs::write(
            p1.join("stat"),
            "100 (alpha) S 1 100 100 0 -1 0 0 0 0 0 10 5 0 0 20 0 1 0 500 0 10\n",
        )
        .unwrap();
        // Process 200: utime=20, stime=0 (total 20), start_time=600
        fs::write(
            p2.join("stat"),
            "200 (beta) S 1 200 200 0 -1 0 0 0 0 0 20 0 0 0 20 0 1 0 600 0 10\n",
        )
        .unwrap();

        let mut collector = SystemCollector::new();
        let t0 = Instant::now();
        let first = collector.collect_at(temp.path(), temp.path(), t0, SampleScope::ALL);
        let first_procs = first.processes.unwrap().as_value().unwrap().clone();
        assert_eq!(first_procs.len(), 2);
        assert!(first_procs.iter().all(|p| p.cpu_percent.is_none()));
        assert_eq!(collector.prev_process_ticks.len(), 2);

        // Second sample: total CPU ticks += 200 (1200 total).
        // Process 100: utime=40, stime=25 (total 65, delta=50 -> 50/200 * 100 = 25.0%).
        // Process 200 vanished.
        fs::write(temp.path().join("stat"), "cpu  150 0 0 1050 0 0 0 0 0 0\n").unwrap();
        fs::write(
            p1.join("stat"),
            "100 (alpha) S 1 100 100 0 -1 0 0 0 0 0 40 25 0 0 20 0 1 0 500 0 10\n",
        )
        .unwrap();
        fs::remove_dir_all(&p2).unwrap();

        let second = collector.collect_at(
            temp.path(),
            temp.path(),
            t0 + Duration::from_secs(2),
            SampleScope::ALL,
        );
        let second_procs = second.processes.unwrap().as_value().unwrap().clone();
        assert_eq!(second_procs.len(), 1);
        assert_eq!(second_procs[0].identity.pid, 100);
        assert_eq!(second_procs[0].cpu_percent, Some(25.0));
        // Vanished PID 200 must be pruned from prev_process_ticks.
        assert_eq!(collector.prev_process_ticks.len(), 1);
        assert!(
            !collector.prev_process_ticks.contains_key(&ProcessIdentity {
                pid: 200,
                start_time_ticks: 600,
            })
        );
    }
}
