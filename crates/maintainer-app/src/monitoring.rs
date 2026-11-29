//! Monitoring service state: view models, sample ring buffers, and attention logic.
//!
//! All types here are pure data — no GTK objects. They drive the Overview and
//! System Monitor pages without requiring a display server for testing.

use std::collections::VecDeque;
use std::time::Duration;

use maintainer_core::capability::Capability;
use maintainer_core::metrics::{
    ConnectionDetails, CpuSnapshot, DiskSnapshot, MemorySnapshot, NetworkSnapshot, ProcessSnapshot,
    SystemSnapshot, TemperatureGroup, TemperatureReading, group_temperatures,
};

/// Maximum samples retained in ring buffers for sparkline rendering.
const MAX_SAMPLES: usize = 60;

/// Default sampling interval when the window is visible.
pub const VISIBLE_INTERVAL: Duration = Duration::from_secs(2);

/// Sampling interval when the window is hidden (power-saving).
pub const HIDDEN_INTERVAL: Duration = Duration::from_secs(10);

/// Sort order for the process table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessSort {
    #[default]
    Cpu,
    Memory,
    Name,
    Pid,
}

/// Severity level for overview attention items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AttentionSeverity {
    /// Informational — no action required.
    Info,
    /// Warning — user should be aware.
    Warning,
    /// Critical — action recommended.
    Critical,
}

/// A single attention item shown on the Overview page.
#[derive(Debug, Clone, PartialEq)]
pub struct AttentionItem {
    /// Severity classification.
    pub severity: AttentionSeverity,
    /// Human-readable evidence text.
    pub evidence: String,
    /// Which page to navigate to for details.
    pub destination: crate::state::Page,
}

/// Ring buffer of f64 samples for sparkline rendering.
#[derive(Debug, Clone)]
pub struct SampleRing {
    samples: VecDeque<f64>,
}

impl SampleRing {
    /// Create a new empty ring buffer.
    pub fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(MAX_SAMPLES),
        }
    }

    /// Push a new sample, evicting the oldest if at capacity.
    pub fn push(&mut self, value: f64) {
        if self.samples.len() >= MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
    }

    /// Get all samples as a slice (oldest first).
    pub fn samples(&self) -> &VecDeque<f64> {
        &self.samples
    }

    /// Number of samples currently stored.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether the buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Most recent sample, if any.
    pub fn latest(&self) -> Option<f64> {
        self.samples.back().copied()
    }

    /// Clear all samples.
    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

impl Default for SampleRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Detailed hardware and system specifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Laptop / Hardware model (e.g. "LENOVO ThinkPad T460p (20FXS06A2K)").
    pub model: String,
    /// Operating system distribution (e.g. "Linux Mint 22.3 (64-bit)").
    pub os: String,
    /// Linux kernel version (e.g. "Linux 6.8.0-52-generic").
    pub kernel: String,
    /// Processor model and core configuration (e.g. "Intel Core i5-6440HQ @ 2.60GHz x 4").
    pub cpu: String,
    /// Graphics card / GPU (e.g. "Intel Corporation HD Graphics 530").
    pub gpu: String,
    /// Total RAM installed (e.g. "7.9 GB").
    pub memory: String,
    /// Storage / Hard Drives (e.g. "120.3 GB (ext4)").
    pub storage: String,
    /// Desktop environment (e.g. "XFCE", "GNOME", "Cinnamon").
    pub desktop_env: String,
    /// Display server (e.g. "X11", "Wayland").
    pub display_server: String,
}

impl Default for DeviceInfo {
    fn default() -> Self {
        Self {
            model: "Detecting…".into(),
            os: "Detecting…".into(),
            kernel: "Detecting…".into(),
            cpu: "Detecting…".into(),
            gpu: "Detecting…".into(),
            memory: "Detecting…".into(),
            storage: "Detecting…".into(),
            desktop_env: "Detecting…".into(),
            display_server: "Detecting…".into(),
        }
    }
}

/// Presentation state for the Overview page.
#[derive(Debug, Clone)]
pub struct OverviewViewModel {
    /// CPU usage sparkline (percentage 0–100).
    pub cpu_ring: SampleRing,
    /// Memory usage sparkline (percentage 0–100).
    pub memory_ring: SampleRing,
    /// Current CPU percentage text (e.g., "23%").
    pub cpu_text: String,
    /// Current memory percentage text (e.g., "4.2 / 16.0 GB").
    pub memory_text: String,
    /// Current disk summary text.
    pub disk_text: String,
    /// Root filesystem type (e.g., "ext4", "btrfs").
    pub root_fs_type: Option<String>,
    /// Disk usage percentage (0.0–100.0) for capacity bar rendering.
    pub disk_used_percent: f64,
    /// Current network summary text.
    pub network_text: String,
    /// Network receive rate formatted (e.g. "1.2 MB/s").
    pub net_rx_text: String,
    /// Network transmit rate formatted (e.g. "340 KB/s").
    pub net_tx_text: String,
    /// Attention items derived from explicit evidence.
    pub attention_items: Vec<AttentionItem>,
    /// Hardware and system specifications.
    pub device_info: DeviceInfo,
    /// Whether CPU data is available.
    pub cpu_available: bool,
    /// Whether memory data is available.
    pub memory_available: bool,
    /// Reason CPU is unavailable, if applicable.
    pub cpu_unavailable_reason: Option<String>,
    /// Reason memory is unavailable, if applicable.
    pub memory_unavailable_reason: Option<String>,
}

impl Default for OverviewViewModel {
    fn default() -> Self {
        Self {
            cpu_ring: SampleRing::new(),
            memory_ring: SampleRing::new(),
            cpu_text: "—".into(),
            memory_text: "—".into(),
            disk_text: "—".into(),
            root_fs_type: None,
            disk_used_percent: 0.0,
            network_text: "—".into(),
            net_rx_text: "—".into(),
            net_tx_text: "—".into(),
            attention_items: Vec::new(),
            device_info: DeviceInfo::default(),
            cpu_available: false,
            memory_available: false,
            cpu_unavailable_reason: None,
            memory_unavailable_reason: None,
        }
    }
}

/// Presentation state for the System Monitor page.
#[derive(Debug, Clone, Default)]
pub struct SystemViewModel {
    /// CPU data (latest snapshot).
    pub cpu: Option<CpuSnapshot>,
    /// Memory data (latest snapshot).
    pub memory: Option<MemorySnapshot>,
    /// Per-core CPU sparklines.
    pub per_core_rings: Vec<SampleRing>,
    /// Overall CPU ring.
    pub cpu_ring: SampleRing,
    /// Memory usage ring.
    pub memory_ring: SampleRing,
    /// Disk snapshots.
    pub disks: Vec<DiskSnapshot>,
    /// Network snapshots.
    pub networks: Vec<NetworkSnapshot>,
    /// Temperature readings.
    pub temperatures: Vec<TemperatureReading>,
    /// Temperature groups (grouped by chip with representative).
    pub temperature_groups: Vec<TemperatureGroup>,
}

/// Presentation state for the Network detail page.
#[derive(Debug, Clone)]
pub struct NetworkViewModel {
    /// Per-interface snapshots.
    pub interfaces: Vec<NetworkSnapshot>,
    /// Per-interface receive rate rings (indexed by interface order).
    pub rx_rings: Vec<SampleRing>,
    /// Per-interface transmit rate rings (indexed by interface order).
    pub tx_rings: Vec<SampleRing>,
    /// Total receive rate across all interfaces (bytes/sec).
    pub total_rx_rate: f64,
    /// Total transmit rate across all interfaces (bytes/sec).
    pub total_tx_rate: f64,
    /// Whether network data is available.
    pub available: bool,
    /// Reason network is unavailable, if applicable.
    pub unavailable_reason: Option<String>,
    /// Connection details (IP, gateway, DNS, WiFi) from core collector.
    pub connection_details: ConnectionDetails,
    pub connection_unavailable_reason: Option<String>,
}

impl Default for NetworkViewModel {
    fn default() -> Self {
        Self {
            interfaces: Vec::new(),
            rx_rings: Vec::new(),
            tx_rings: Vec::new(),
            total_rx_rate: 0.0,
            total_tx_rate: 0.0,
            available: false,
            unavailable_reason: None,
            connection_details: ConnectionDetails::default(),
            connection_unavailable_reason: None,
        }
    }
}

/// Presentation state for the Processes detail page.
#[derive(Debug, Clone, Default)]
pub struct ProcessesViewModel {
    /// Process list (sorted by current sort mode).
    pub processes: Vec<ProcessSnapshot>,
    /// Current sort mode.
    pub sort: ProcessSort,
    /// Whether process data is available.
    pub available: bool,
    /// Reason processes are unavailable, if applicable.
    pub unavailable_reason: Option<String>,
    /// Total number of processes.
    pub total_count: usize,
}

/// Combined monitoring state managed by the monitoring service.
#[derive(Debug, Clone)]
pub struct MonitoringState {
    pub overview: OverviewViewModel,
    pub system: SystemViewModel,
    /// Dedicated network page view model.
    pub network_vm: NetworkViewModel,
    /// Dedicated processes page view model.
    pub processes_vm: ProcessesViewModel,
    /// Whether the window is currently visible (affects sampling interval).
    pub window_visible: bool,
    /// Current sampling interval.
    pub interval: Duration,
    visible_interval: Duration,
    hidden_interval: Duration,
    /// Whether an immediate sample is pending (e.g., after becoming visible).
    pub immediate_sample_pending: bool,
}

impl Default for MonitoringState {
    fn default() -> Self {
        Self {
            overview: OverviewViewModel::default(),
            system: SystemViewModel::default(),
            network_vm: NetworkViewModel::default(),
            processes_vm: ProcessesViewModel::default(),
            window_visible: true,
            interval: VISIBLE_INTERVAL,
            visible_interval: VISIBLE_INTERVAL,
            hidden_interval: HIDDEN_INTERVAL,
            immediate_sample_pending: false,
        }
    }
}

/// Typed messages sent from collectors to the main thread.
#[derive(Debug)]
pub enum MonitoringMessage {
    /// New system snapshot arrived.
    SnapshotReady(Box<SystemSnapshot>),
    /// Window visibility changed.
    VisibilityChanged(bool),
    /// User changed process sort order.
    SetProcessSort(ProcessSort),
}

impl MonitoringState {
    /// Apply a monitoring message and update state.
    /// Returns true if the overview changed, false otherwise.
    pub fn reduce(&mut self, msg: MonitoringMessage) -> bool {
        match msg {
            MonitoringMessage::SnapshotReady(snapshot) => {
                self.apply_snapshot(*snapshot);
                true
            }
            MonitoringMessage::VisibilityChanged(visible) => {
                self.window_visible = visible;
                if visible {
                    self.interval = self.visible_interval;
                    self.immediate_sample_pending = true;
                } else {
                    self.interval = self.hidden_interval;
                    self.immediate_sample_pending = false;
                }
                false
            }
            MonitoringMessage::SetProcessSort(sort) => {
                if self.processes_vm.sort != sort {
                    self.processes_vm.sort = sort;
                    self.sort_processes();
                }
                false
            }
        }
    }

    pub fn set_sampling_intervals(&mut self, visible_secs: u32, hidden_secs: u32) {
        self.visible_interval = Duration::from_secs(u64::from(visible_secs.max(1)));
        self.hidden_interval = Duration::from_secs(u64::from(hidden_secs.max(1)));
        self.interval = if self.window_visible {
            self.visible_interval
        } else {
            self.hidden_interval
        };
    }

    fn apply_snapshot(&mut self, snapshot: SystemSnapshot) {
        self.apply_cpu(&snapshot.cpu);
        self.apply_memory(&snapshot.memory);
        self.apply_disks(&snapshot.disks);
        self.apply_network(&snapshot.network);
        self.apply_temperatures(&snapshot.temperatures);
        self.derive_attention(&snapshot);
        if let Some(processes) = snapshot.processes {
            self.apply_processes(processes);
        }
    }

    fn apply_cpu(&mut self, cpu: &Capability<CpuSnapshot>) {
        match cpu {
            Capability::Available(snap) => {
                self.overview.cpu_available = true;
                self.overview.cpu_unavailable_reason = None;
                self.overview.cpu_ring.push(snap.total_percent);
                self.overview.cpu_text = format!("{:.0}%", snap.total_percent);
                self.system.cpu_ring.push(snap.total_percent);

                while self.system.per_core_rings.len() < snap.per_core_percent.len() {
                    self.system.per_core_rings.push(SampleRing::new());
                }
                for (i, pct) in snap.per_core_percent.iter().enumerate() {
                    if let Some(ring) = self.system.per_core_rings.get_mut(i) {
                        ring.push(*pct);
                    }
                }

                self.system.cpu = Some(snap.clone());
            }
            Capability::Unavailable(reason) => {
                self.overview.cpu_available = false;
                self.overview.cpu_unavailable_reason = Some(reason.message.clone());
                self.overview.cpu_text = "Unavailable".into();
            }
            Capability::PermissionRequired(_) => {
                self.overview.cpu_available = false;
                self.overview.cpu_text = "Permission required".into();
            }
        }
    }

    fn apply_memory(&mut self, memory: &Capability<MemorySnapshot>) {
        match memory {
            Capability::Available(snap) => {
                self.overview.memory_available = true;
                self.overview.memory_unavailable_reason = None;
                let pct = if snap.total_bytes > 0 {
                    (snap.used_bytes as f64 / snap.total_bytes as f64) * 100.0
                } else {
                    0.0
                };
                self.overview.memory_ring.push(pct);
                self.system.memory_ring.push(pct);

                let used_gb = snap.used_bytes as f64 / 1_000_000_000.0;
                let total_gb = snap.total_bytes as f64 / 1_000_000_000.0;
                self.overview.memory_text = format!("{used_gb:.1} / {total_gb:.1} GB");

                self.system.memory = Some(snap.clone());
            }
            Capability::Unavailable(reason) => {
                self.overview.memory_available = false;
                self.overview.memory_unavailable_reason = Some(reason.message.clone());
                self.overview.memory_text = "Unavailable".into();
            }
            Capability::PermissionRequired(_) => {
                self.overview.memory_available = false;
                self.overview.memory_text = "Permission required".into();
            }
        }
    }

    fn apply_disks(&mut self, disks: &Capability<Vec<DiskSnapshot>>) {
        if let Capability::Available(snaps) = disks {
            self.system.disks = snaps.clone();
            let (total, used, fs_type) =
                if let Some(root) = snaps.iter().find(|d| d.mount_point == "/") {
                    (
                        root.total_bytes,
                        root.used_bytes,
                        Some(root.fs_type.clone()),
                    )
                } else {
                    let total: u64 = snaps.iter().map(|d| d.total_bytes).sum();
                    let used: u64 = snaps.iter().map(|d| d.used_bytes).sum();
                    (total, used, snaps.first().map(|d| d.fs_type.clone()))
                };
            self.overview.root_fs_type = fs_type;
            if total > 0 {
                let used_gb = used as f64 / 1_000_000_000.0;
                let total_gb = total as f64 / 1_000_000_000.0;
                self.overview.disk_text = format!("{used_gb:.1} / {total_gb:.1} GB used");
                self.overview.disk_used_percent = (used as f64 / total as f64) * 100.0;
            } else {
                self.overview.disk_text = "No drives".into();
                self.overview.disk_used_percent = 0.0;
            }
        } else {
            self.overview.disk_text = "Unavailable".into();
            self.overview.root_fs_type = None;
            self.overview.disk_used_percent = 0.0;
            self.system.disks.clear();
        }
    }

    fn apply_network(&mut self, network: &Capability<Vec<NetworkSnapshot>>) {
        if let Capability::Available(snaps) = network {
            self.system.networks = snaps.clone();
            let total_rx: f64 = snaps
                .iter()
                .filter(|n| !n.is_loopback)
                .filter_map(|n| n.rx_bytes_per_sec)
                .sum();
            let total_tx: f64 = snaps
                .iter()
                .filter(|n| !n.is_loopback)
                .filter_map(|n| n.tx_bytes_per_sec)
                .sum();
            self.overview.network_text = format!(
                "Down {}/s · Up {}/s",
                format_bytes_rate(total_rx),
                format_bytes_rate(total_tx)
            );
            self.overview.net_rx_text = format!("{}/s", format_bytes_rate(total_rx));
            self.overview.net_tx_text = format!("{}/s", format_bytes_rate(total_tx));

            // Populate network view model.
            self.network_vm.available = true;
            self.network_vm.unavailable_reason = None;
            self.network_vm.total_rx_rate = total_rx;
            self.network_vm.total_tx_rate = total_tx;
            let mut previous: std::collections::HashMap<_, _> =
                std::mem::take(&mut self.network_vm.interfaces)
                    .into_iter()
                    .zip(std::mem::take(&mut self.network_vm.rx_rings))
                    .zip(std::mem::take(&mut self.network_vm.tx_rings))
                    .map(|((interface, rx), tx)| (interface.interface, (rx, tx)))
                    .collect();
            for interface in snaps {
                let (mut rx, mut tx) = previous
                    .remove(&interface.interface)
                    .unwrap_or_else(|| (SampleRing::new(), SampleRing::new()));
                rx.push(interface.rx_bytes_per_sec.unwrap_or(0.0));
                tx.push(interface.tx_bytes_per_sec.unwrap_or(0.0));
                self.network_vm.rx_rings.push(rx);
                self.network_vm.tx_rings.push(tx);
            }
            self.network_vm.interfaces = snaps.clone();
        } else {
            self.overview.network_text = "Unavailable".into();
            self.overview.net_rx_text = "—".into();
            self.overview.net_tx_text = "—".into();
            self.system.networks.clear();

            self.network_vm.available = false;
            self.network_vm.connection_details =
                maintainer_core::metrics::ConnectionDetails::default();
            if let Capability::Unavailable(reason) = network {
                self.network_vm.unavailable_reason = Some(reason.message.clone());
            }
            self.network_vm.interfaces.clear();
            self.network_vm.rx_rings.clear();
            self.network_vm.tx_rings.clear();
        }
    }

    fn apply_temperatures(&mut self, temps: &Capability<Vec<TemperatureReading>>) {
        if let Capability::Available(readings) = temps {
            self.system.temperatures = readings.clone();
            self.system.temperature_groups = group_temperatures(readings);
        } else {
            self.system.temperatures.clear();
            self.system.temperature_groups.clear();
        }
    }

    fn apply_processes(&mut self, processes: Capability<Vec<ProcessSnapshot>>) {
        match processes {
            Capability::Available(procs) => {
                self.processes_vm.available = true;
                self.processes_vm.unavailable_reason = None;
                self.processes_vm.total_count = procs.len();
                self.processes_vm.processes = procs;
                self.sort_processes();
            }
            Capability::Unavailable(reason) => {
                self.processes_vm.available = false;
                self.processes_vm.unavailable_reason = Some(reason.message);
                self.processes_vm.processes.clear();
                self.processes_vm.total_count = 0;
            }
            _ => {
                self.processes_vm.available = false;
                self.processes_vm.processes.clear();
                self.processes_vm.total_count = 0;
            }
        }
    }

    fn sort_processes(&mut self) {
        match self.processes_vm.sort {
            ProcessSort::Cpu => {
                self.processes_vm.processes.sort_by(|a, b| {
                    let a_pct = a.cpu_percent.unwrap_or(-1.0);
                    let b_pct = b.cpu_percent.unwrap_or(-1.0);
                    b_pct
                        .partial_cmp(&a_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| {
                            let a_ticks = a.utime_ticks + a.stime_ticks;
                            let b_ticks = b.utime_ticks + b.stime_ticks;
                            b_ticks.cmp(&a_ticks)
                        })
                });
            }
            ProcessSort::Memory => {
                self.processes_vm
                    .processes
                    .sort_by(|a, b| b.rss_bytes.cmp(&a.rss_bytes));
            }
            ProcessSort::Name => {
                self.processes_vm
                    .processes
                    .sort_by(|a, b| a.name.cmp(&b.name));
            }
            ProcessSort::Pid => {
                self.processes_vm.processes.sort_by_key(|p| p.identity.pid);
            }
        }
    }

    /// Derive attention items from explicit evidence.
    ///
    /// Rules:
    /// - Filesystem > 90% used → Critical
    /// - Filesystem > 80% used → Warning
    /// - Temperature critical (placeholder for SMART integration)
    fn derive_attention(&mut self, snapshot: &SystemSnapshot) {
        let mut items = Vec::new();

        if let Capability::Available(disks) = &snapshot.disks {
            for disk in disks {
                if disk.total_bytes == 0 {
                    continue;
                }
                let usage_pct = (disk.used_bytes as f64 / disk.total_bytes as f64) * 100.0;
                if usage_pct >= 90.0 {
                    items.push(AttentionItem {
                        severity: AttentionSeverity::Critical,
                        evidence: format!("{} is {:.0}% full", disk.mount_point, usage_pct),
                        destination: crate::state::Page::Storage,
                    });
                } else if usage_pct >= 80.0 {
                    items.push(AttentionItem {
                        severity: AttentionSeverity::Warning,
                        evidence: format!("{} is {:.0}% full", disk.mount_point, usage_pct),
                        destination: crate::state::Page::Storage,
                    });
                }
            }
        }

        if let Capability::Available(temps) = &snapshot.temperatures {
            for reading in temps {
                if let Capability::Available(celsius) = &reading.celsius
                    && *celsius >= 90.0
                {
                    items.push(AttentionItem {
                        severity: AttentionSeverity::Critical,
                        evidence: format!(
                            "{} is hot ({:.0}°C)",
                            humanize_sensor_name(&reading.hwmon_name, reading.label.as_deref()),
                            celsius
                        ),
                        destination: crate::state::Page::Activity,
                    });
                }
            }
        }

        items.sort_by(|a, b| b.severity.cmp(&a.severity));
        self.overview.attention_items = items;
    }
}

/// Format bytes as a consistent decimal human-readable string.
pub fn format_bytes_human(bytes: u64) -> String {
    let val = bytes as f64;
    if val >= 1_000_000_000_000.0 {
        format!("{:.1} TB", val / 1_000_000_000_000.0)
    } else if val >= 1_000_000_000.0 {
        format!("{:.1} GB", val / 1_000_000_000.0)
    } else if val >= 1_000_000.0 {
        format!("{:.1} MB", val / 1_000_000.0)
    } else if val >= 1_000.0 {
        format!("{:.0} KB", val / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

/// Format bytes per second as a human-readable decimal rate string.
pub fn format_bytes_rate(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= 1_000_000_000.0 {
        format!("{:.1} GB", bytes_per_sec / 1_000_000_000.0)
    } else if bytes_per_sec >= 1_000_000.0 {
        format!("{:.1} MB", bytes_per_sec / 1_000_000.0)
    } else if bytes_per_sec >= 1_000.0 {
        format!("{:.1} KB", bytes_per_sec / 1_000.0)
    } else {
        format!("{:.0} B", bytes_per_sec)
    }
}

/// Map the active page, Activity tab, and visibility to a minimal `SampleScope`.
pub fn sample_scope_for(
    page: crate::state::Page,
    activity_tab: crate::state::ActivityTab,
    visible: bool,
) -> maintainer_core::metrics::SampleScope {
    use crate::state::{ActivityTab, Page};
    use maintainer_core::metrics::SampleScope;

    if !visible {
        return SampleScope::DISKS | SampleScope::TEMPERATURES;
    }
    match page {
        Page::Home => SampleScope::OVERVIEW,
        Page::Activity => match activity_tab {
            ActivityTab::System => {
                SampleScope::CPU
                    | SampleScope::MEMORY
                    | SampleScope::DISKS
                    | SampleScope::NETWORK
                    | SampleScope::TEMPERATURES
            }
            ActivityTab::Processes => SampleScope::CPU | SampleScope::PROCESSES,
            ActivityTab::Network => SampleScope::NETWORK,
        },
        _ => SampleScope::DISKS | SampleScope::TEMPERATURES,
    }
}

/// Humanize raw Linux thermal sensor names for user-facing alerts.
pub fn humanize_sensor_name(hwmon_name: &str, label: Option<&str>) -> String {
    if let Some(lbl) = label
        && !lbl.trim().is_empty()
    {
        return lbl.to_string();
    }
    match hwmon_name {
        "coretemp" | "k10temp" | "zenpower" => "Processor".to_string(),
        "acpitz" => "System Thermal Zone".to_string(),
        "nvme" => "NVMe Drive".to_string(),
        "amdgpu" | "nouveau" | "nvidia" => "Graphics".to_string(),
        "iwlwifi_1" | "iwlwifi" => "Wi-Fi Adapter".to_string(),
        "thinkpad" => "Laptop Chassis".to_string(),
        other => other.to_string(),
    }
}

/// Collect hardware and system specifications.
pub fn collect_device_info() -> DeviceInfo {
    use std::fs;
    use std::path::Path;

    let vendor = fs::read_to_string("/sys/devices/virtual/dmi/id/sys_vendor")
        .or_else(|_| fs::read_to_string("/sys/class/dmi/id/sys_vendor"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let product_name = fs::read_to_string("/sys/devices/virtual/dmi/id/product_name")
        .or_else(|_| fs::read_to_string("/sys/class/dmi/id/product_name"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let product_version = fs::read_to_string("/sys/devices/virtual/dmi/id/product_version")
        .or_else(|_| fs::read_to_string("/sys/class/dmi/id/product_version"))
        .unwrap_or_default()
        .trim()
        .to_string();
    let arm_model = fs::read_to_string("/proc/device-tree/model")
        .unwrap_or_default()
        .trim_matches('\0')
        .trim()
        .to_string();

    let model = if !product_version.is_empty()
        && product_version != "None"
        && product_version != product_name
    {
        if !vendor.is_empty() && !product_name.is_empty() {
            format!("{vendor} {product_version} ({product_name})")
        } else if !vendor.is_empty() {
            format!("{vendor} {product_version}")
        } else {
            product_version
        }
    } else if !product_name.is_empty()
        && product_name != "System Product Name"
        && product_name != "To be filled by O.E.M."
    {
        if !vendor.is_empty()
            && !product_name
                .to_lowercase()
                .starts_with(&vendor.to_lowercase())
        {
            format!("{vendor} {product_name}")
        } else {
            product_name
        }
    } else if !arm_model.is_empty() {
        arm_model
    } else if !vendor.is_empty() && vendor != "System manufacturer" {
        format!("{vendor} PC")
    } else {
        "Linux Device".to_string()
    };

    let os_release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let pretty_name = os_release
        .lines()
        .find(|l| l.starts_with("PRETTY_NAME="))
        .map(|l| {
            l.trim_start_matches("PRETTY_NAME=")
                .trim_matches('"')
                .to_string()
        })
        .unwrap_or_else(|| "Linux".to_string());
    let arch = std::env::consts::ARCH;
    let arch_label = match arch {
        "x86_64" => "64-bit",
        "aarch64" => "ARM64",
        "x86" => "32-bit",
        other => other,
    };
    let os = format!("{pretty_name} ({arch_label})");

    let kernel_ver = fs::read_to_string("/proc/sys/kernel/osrelease")
        .unwrap_or_else(|_| {
            fs::read_to_string("/proc/version")
                .unwrap_or_default()
                .split_whitespace()
                .nth(2)
                .unwrap_or("unknown")
                .to_string()
        })
        .trim()
        .to_string();
    let kernel = format!("Linux {kernel_ver}");

    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let cpu_name = cpuinfo
        .lines()
        .find(|l| {
            l.starts_with("model name") || l.starts_with("Processor") || l.starts_with("Hardware")
        })
        .and_then(|l| l.split(':').nth(1))
        .map(|name| {
            name.replace("(R)", "")
                .replace("(TM)", "")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_else(|| "CPU".to_string());
    let thread_count = cpuinfo
        .lines()
        .filter(|l| l.starts_with("processor\t") || l.starts_with("processor :"))
        .count();
    let cpu = if thread_count > 0 {
        format!("{cpu_name} x {thread_count}")
    } else {
        cpu_name
    };

    let gpu = detect_gpu();

    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mem_total_kb = meminfo
        .lines()
        .find(|l| l.starts_with("MemTotal:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let memory = if mem_total_kb > 0 {
        let gb = mem_total_kb as f64 / 1_000_000.0;
        format!("{gb:.1} GB")
    } else {
        "—".to_string()
    };

    let storage =
        match maintainer_core::metrics::disk::read_mounts_with_capacity(Path::new("/proc")) {
            Ok(mounts) => {
                if let Some(root) = mounts.iter().find(|m| m.mount_point == "/") {
                    let total_gb = root.total_bytes as f64 / 1_000_000_000.0;
                    format!("{total_gb:.1} GB ({})", root.fs_type)
                } else {
                    let total: u64 = mounts.iter().map(|m| m.total_bytes).sum();
                    let total_gb = total as f64 / 1_000_000_000.0;
                    format!("{total_gb:.1} GB")
                }
            }
            Err(_) => "Storage available".to_string(),
        };

    let desktop_env = std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_else(|_| "Desktop".to_string());

    let display_server = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| {
        if std::env::var("WAYLAND_DISPLAY").is_ok() {
            "Wayland".to_string()
        } else if std::env::var("DISPLAY").is_ok() {
            "X11".to_string()
        } else {
            "Unknown".to_string()
        }
    });

    DeviceInfo {
        model,
        os,
        kernel,
        cpu,
        gpu,
        memory,
        storage,
        desktop_env,
        display_server,
    }
}

/// Detect graphics card model name via lspci or sysfs.
fn detect_gpu() -> String {
    let gpu = maintainer_core::hardware::read_gpu_info();
    if gpu.brand == "Unknown" || gpu.brand == "Unavailable" {
        "Integrated Graphics".to_string()
    } else {
        format!("{} {}", gpu.brand, gpu.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maintainer_core::capability::UnavailableReason;
    use maintainer_core::metrics::processes::ProcessIdentity;

    fn make_cpu_snapshot(total: f64, cores: &[f64]) -> CpuSnapshot {
        CpuSnapshot {
            total_percent: total,
            per_core_percent: cores.to_vec(),
        }
    }

    fn make_memory_snapshot(used: u64, total: u64) -> MemorySnapshot {
        MemorySnapshot {
            total_bytes: total,
            available_bytes: total - used,
            used_bytes: used,
            buffers_bytes: 0,
            cached_bytes: 0,
            swap_total_bytes: 0,
            swap_free_bytes: 0,
            swap_used_bytes: 0,
        }
    }

    fn make_minimal_snapshot() -> SystemSnapshot {
        SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(25.0, &[20.0, 30.0])),
            memory: Capability::Available(make_memory_snapshot(
                4 * 1024 * 1024 * 1024,
                16 * 1024 * 1024 * 1024,
            )),
            disks: Capability::Available(vec![]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(vec![])),
        }
    }

    #[test]
    fn omitted_process_updates_preserve_rows_without_cloning_and_fresh_errors_clear_them() {
        let mut state = MonitoringState::default();
        let mut initial = make_minimal_snapshot();
        let proc_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/proc");
        initial.processes = Some(Capability::Available(
            maintainer_core::metrics::read_processes(&proc_path).unwrap(),
        ));
        let incoming_rows = initial
            .processes
            .as_ref()
            .unwrap()
            .as_value()
            .unwrap()
            .as_ptr();
        state.reduce(MonitoringMessage::SnapshotReady(Box::new(initial)));
        assert_eq!(state.processes_vm.processes.as_ptr(), incoming_rows);
        assert!(!state.processes_vm.processes.is_empty());
        let page_rows = state.processes_vm.processes.as_ptr();
        let mut omitted = make_minimal_snapshot();
        omitted.processes = None;
        state.reduce(MonitoringMessage::SnapshotReady(Box::new(omitted)));
        assert_eq!(state.processes_vm.processes.as_ptr(), page_rows);
        assert!(state.processes_vm.available);
        let mut failed = make_minimal_snapshot();
        failed.processes = Some(Capability::Unavailable(
            maintainer_core::capability::UnavailableReason {
                code: "proc-read",
                message: "Process list cannot be read".into(),
                remediation: None,
            },
        ));
        state.reduce(MonitoringMessage::SnapshotReady(Box::new(failed)));
        assert!(state.processes_vm.processes.is_empty());
        assert!(!state.processes_vm.available);
        assert_eq!(
            state.processes_vm.unavailable_reason.as_deref(),
            Some("Process list cannot be read")
        );
    }

    #[test]
    fn cpu_update_changes_only_cpu_state() {
        let mut state = MonitoringState::default();
        let snapshot = make_minimal_snapshot();

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert_eq!(state.overview.cpu_text, "25%");
        assert!(state.overview.cpu_available);
        assert_eq!(state.overview.cpu_ring.len(), 1);
        assert_eq!(state.system.cpu_ring.len(), 1);
    }

    #[test]
    fn memory_update_produces_gib_text() {
        let mut state = MonitoringState::default();
        let snapshot = make_minimal_snapshot();

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert!(state.overview.memory_text.contains("GB"));
        assert!(state.overview.memory_available);
        assert_eq!(state.overview.memory_ring.len(), 1);
    }

    #[test]
    fn network_history_follows_interface_name_and_releases_removed_interfaces() {
        let interface = |name: &str, rate| NetworkSnapshot {
            interface: name.into(),
            is_loopback: false,
            rx_bytes: 0,
            tx_bytes: 0,
            rx_packets: 0,
            tx_packets: 0,
            rx_errors: 0,
            tx_errors: 0,
            rx_bytes_per_sec: Some(rate),
            tx_bytes_per_sec: Some(rate),
        };
        let mut state = MonitoringState::default();
        state.apply_network(&Capability::Available(vec![
            interface("eth0", 1.0),
            interface("wlan0", 10.0),
        ]));
        state.apply_network(&Capability::Available(vec![
            interface("wlan0", 20.0),
            interface("eth0", 2.0),
        ]));
        assert_eq!(
            state.network_vm.rx_rings[0]
                .samples()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![10.0, 20.0]
        );
        assert_eq!(
            state.network_vm.rx_rings[1]
                .samples()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![1.0, 2.0]
        );
        state.apply_network(&Capability::Available(vec![interface("eth0", 3.0)]));
        assert_eq!(state.network_vm.rx_rings.len(), 1);
        state.apply_network(&Capability::Available(vec![interface("wlan0", 30.0)]));
        assert_eq!(state.network_vm.rx_rings[0].len(), 1);
    }

    #[test]
    fn hidden_window_changes_interval_to_10s() {
        let mut state = MonitoringState::default();
        state.reduce(MonitoringMessage::VisibilityChanged(false));

        assert_eq!(state.interval, HIDDEN_INTERVAL);
        assert!(!state.window_visible);
        assert!(!state.immediate_sample_pending);
    }

    #[test]
    fn visible_window_triggers_immediate_sample() {
        let mut state = MonitoringState::default();
        state.reduce(MonitoringMessage::VisibilityChanged(false));
        state.reduce(MonitoringMessage::VisibilityChanged(true));

        assert_eq!(state.interval, VISIBLE_INTERVAL);
        assert!(state.window_visible);
        assert!(state.immediate_sample_pending);
    }

    #[test]
    fn saved_sampling_intervals_apply_to_visible_and_hidden_windows() {
        let mut state = MonitoringState::default();
        state.set_sampling_intervals(5, 30);
        assert_eq!(state.interval, Duration::from_secs(5));

        state.reduce(MonitoringMessage::VisibilityChanged(false));
        assert_eq!(state.interval, Duration::from_secs(30));

        state.reduce(MonitoringMessage::VisibilityChanged(true));
        assert_eq!(state.interval, Duration::from_secs(5));
    }

    #[test]
    fn process_sort_by_memory() {
        let mut state = MonitoringState::default();

        let processes = vec![
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 1,
                    start_time_ticks: 1,
                },
                name: "small".into(),
                state: 'S',
                ppid: 0,
                uid: 1000,
                rss_bytes: 1000,
                utime_ticks: 100,
                stime_ticks: 50,
                cpu_percent: None,
                num_threads: 1,
            },
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 2,
                    start_time_ticks: 2,
                },
                name: "big".into(),
                state: 'S',
                ppid: 0,
                uid: 1000,
                rss_bytes: 999_999,
                utime_ticks: 10,
                stime_ticks: 5,
                cpu_percent: None,
                num_threads: 1,
            },
        ];

        let snapshot = SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(10.0, &[10.0])),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(processes)),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));
        state.reduce(MonitoringMessage::SetProcessSort(ProcessSort::Memory));

        assert_eq!(state.processes_vm.processes[0].name, "big");
        assert_eq!(state.processes_vm.processes[1].name, "small");
        assert_eq!(state.processes_vm.sort, ProcessSort::Memory);
        assert_eq!(state.processes_vm.processes[0].name, "big");
    }

    #[test]
    fn process_sort_by_name() {
        let mut state = MonitoringState::default();

        let processes = vec![
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 1,
                    start_time_ticks: 1,
                },
                name: "zzz".into(),
                state: 'S',
                ppid: 0,
                uid: 1000,
                rss_bytes: 1000,
                utime_ticks: 100,
                stime_ticks: 50,
                cpu_percent: None,
                num_threads: 1,
            },
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 2,
                    start_time_ticks: 2,
                },
                name: "aaa".into(),
                state: 'S',
                ppid: 0,
                uid: 1000,
                rss_bytes: 500,
                utime_ticks: 10,
                stime_ticks: 5,
                cpu_percent: None,
                num_threads: 1,
            },
        ];

        let snapshot = SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(10.0, &[10.0])),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(processes)),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));
        state.reduce(MonitoringMessage::SetProcessSort(ProcessSort::Name));

        assert_eq!(state.processes_vm.processes[0].name, "aaa");
        assert_eq!(state.processes_vm.processes[1].name, "zzz");
    }

    #[test]
    fn ring_buffer_caps_at_60_samples() {
        let mut ring = SampleRing::new();
        for i in 0..100 {
            ring.push(i as f64);
        }
        assert_eq!(ring.len(), MAX_SAMPLES);
        assert_eq!(*ring.samples().front().unwrap(), 40.0);
        assert_eq!(ring.latest(), Some(99.0));
    }

    #[test]
    fn disk_over_90_percent_triggers_critical_attention() {
        let mut state = MonitoringState::default();

        let disk = DiskSnapshot {
            device: "sda1".into(),
            mount_point: "/".into(),
            fs_type: "ext4".into(),
            total_bytes: 100_000_000_000,
            used_bytes: 95_000_000_000,
            available_bytes: 5_000_000_000,
            read_bytes_per_sec: None,
            write_bytes_per_sec: None,
        };

        let snapshot = SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(10.0, &[10.0])),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![disk]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(vec![])),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert_eq!(state.overview.attention_items.len(), 1);
        assert_eq!(
            state.overview.attention_items[0].severity,
            AttentionSeverity::Critical
        );
        assert!(state.overview.attention_items[0].evidence.contains("/"));
    }

    #[test]
    fn disk_between_80_90_triggers_warning() {
        let mut state = MonitoringState::default();

        let disk = DiskSnapshot {
            device: "sda1".into(),
            mount_point: "/home".into(),
            fs_type: "ext4".into(),
            total_bytes: 100_000_000_000,
            used_bytes: 85_000_000_000,
            available_bytes: 15_000_000_000,
            read_bytes_per_sec: None,
            write_bytes_per_sec: None,
        };

        let snapshot = SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(10.0, &[10.0])),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![disk]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(vec![])),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert_eq!(state.overview.attention_items.len(), 1);
        assert_eq!(
            state.overview.attention_items[0].severity,
            AttentionSeverity::Warning
        );
    }

    #[test]
    fn cpu_load_does_not_trigger_attention() {
        let mut state = MonitoringState::default();

        let snapshot = SystemSnapshot {
            cpu: Capability::Available(make_cpu_snapshot(99.0, &[99.0, 99.0])),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(vec![])),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert!(
            state.overview.attention_items.is_empty(),
            "CPU load should NOT trigger attention"
        );
    }

    #[test]
    fn unavailable_cpu_renders_reason_not_zero() {
        let mut state = MonitoringState::default();

        let snapshot = SystemSnapshot {
            cpu: Capability::Unavailable(UnavailableReason {
                code: "no-proc",
                message: "Cannot read /proc/stat".into(),
                remediation: None,
            }),
            memory: Capability::Available(make_memory_snapshot(1024, 4096)),
            disks: Capability::Available(vec![]),
            network: Capability::Available(vec![]),
            temperatures: Capability::Available(vec![]),
            processes: Some(Capability::Available(vec![])),
        };

        state.reduce(MonitoringMessage::SnapshotReady(Box::new(snapshot)));

        assert!(!state.overview.cpu_available);
        assert_eq!(state.overview.cpu_text, "Unavailable");
        assert!(state.overview.cpu_ring.is_empty());
    }

    #[test]
    fn format_bytes_rate_scales() {
        assert_eq!(format_bytes_rate(500.0), "500 B");
        assert_eq!(format_bytes_rate(1500.0), "1.5 KB");
        assert_eq!(format_bytes_rate(1_500_000.0), "1.5 MB");
        assert_eq!(format_bytes_rate(1_500_000_000.0), "1.5 GB");
    }
}
