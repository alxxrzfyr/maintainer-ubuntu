//! `iced` application shell, state, message loop, and Apple-style sidebar layout.

pub mod components;
pub mod pages;
pub mod theme;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use iced::widget::{
    button, column, container, horizontal_space, progress_bar, row, scrollable, text,
    vertical_space,
};
use iced::{Alignment, Element, Length, Size, Subscription, Task};

use maintainer_core::cleanup::quarantine::Recovery;
use maintainer_core::cleanup::{CleanupPlan, CleanupResult};
use maintainer_core::diagnostics::{DiagnosticFinding, SmartDrive};
use maintainer_core::hardware::HardwareSnapshot;
use maintainer_core::jobs::CancellationToken;
use maintainer_core::kernel::KernelInfo;
use maintainer_core::metrics::{
    ProcessIdentity, SampleScope, SpeedTestProgress, SpeedTestResult, SpeedTestStage,
    SystemCollector, SystemSnapshot, read_connection_details,
};
use maintainer_core::persistence::history::{
    HistoryEntry, HistoryRepository, SqliteHistoryRepository,
};
use maintainer_core::settings::Settings;
use maintainer_core::storage::ScanPolicy;
use maintainer_core::updates::UpdatePlan;

use crate::dispatch::{
    CleanupExecutionOutcome, CleanupRecoveryOutcome, CleanupScanOutcome, DiagnosticsScanOutcome,
    DuplicateScanJobResult, DuplicateTrashOutcome, ReportOutcome, SmartRefreshOutcome,
    StorageScanResult, UpdatesCheckOutcome,
};
use crate::monitoring::{
    DeviceInfo, MonitoringMessage, ProcessSort, collect_device_info, format_bytes_human,
};
use crate::package_workflow::{
    PackageControl, PackageWorkflowEvent, PackageWorkflowState, spawn_package_transaction,
};
use crate::progress::SharedProgress;
use crate::runtime::Runtime;
use crate::state::{
    ActivityTab, AppIntent, AppState, CleanupIntent, CleanupState, FOOTER_PAGES, HealthTab,
    LargeFileSort, NAVIGATION_GROUPS, Page, SelectionMode, SettingsIntent, SettingsState,
    StorageIntent, StorageState, StorageSubPage, selected_candidates_from_plan,
};
use crate::ui::components::icons::{Icon, app_icon, icon, page_icon, status_dot};
use crate::ui::components::modal::{confirm_dialog, with_modal};
use crate::ui::components::pill::PillTone;
use crate::ui::components::sparkline::SparklineState;
use crate::ui::components::status::inline_banner;
use crate::ui::theme::{AppPalette, iced_theme, palette_for};

const SIDEBAR_WIDTH: u16 = 256;
const SIDEBAR_MIN_WIDTH: f32 = 184.0;
const PAGE_PADDING: u16 = 24;
const PAGE_PADDING_MIN: f32 = 12.0;
pub const INITIAL_WINDOW_SIZE: Size = Size::new(1100.0, 720.0);

#[derive(Debug, Clone)]
pub struct Toast {
    pub tone: PillTone,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedTestPhase {
    Idle,
    Confirming,
    Running,
}

#[derive(Debug, Clone)]
pub enum ModalDialog {
    CloseProcess {
        identity: ProcessIdentity,
        name: String,
    },
    ConfirmQuickClean {
        selected_indices: Vec<usize>,
        count: usize,
        total_bytes: u64,
        has_permanent: bool,
    },
    ConfirmLargeFileTrash {
        path: PathBuf,
        size_bytes: u64,
    },
    ConfirmDuplicateTrash {
        targets: Vec<(PathBuf, maintainer_core::storage::mounts::DeviceInode, u64)>,
        total_bytes: u64,
    },
    ReviewUpdates {
        fingerprint: String,
        summary_lines: String,
        download_bytes: u64,
        has_destructive: bool,
    },
    RecoveryManager,
    ReportPreview,
    ConfirmClearHistory,
    ConfirmResetAllData,
}

#[derive(Debug, Clone)]
pub enum Message {
    Noop,
    Navigate(Page),
    SelectActivityTab(ActivityTab),
    SelectHealthTab(HealthTab),
    OpenHardwareDetails,
    SelectStorageTab(StorageSubPage),

    // Background startup & monitoring
    DeviceInfoLoaded(DeviceInfo),
    SystemDarkDetected(Option<bool>),
    MonitorTick,
    MonitorSnapshotReady(Arc<SystemSnapshot>),
    WindowEvent(iced::window::Event),
    ConnectionDetailsLoaded(Result<maintainer_core::metrics::ConnectionDetails, String>),

    // Processes
    ProcessSearchChanged(String),
    ProcessSortChanged(ProcessSort),
    ProcessPagePrev,
    ProcessPageNext,
    RequestCloseProcess(ProcessIdentity, String),
    ConfirmCloseProcess(ProcessIdentity),
    ProcessTerminated(Result<String, String>),

    // Network speed test
    SpeedTestClicked,
    SpeedTestCancelled,
    SpeedTestTick,
    SpeedTestCompleted(u64, Result<SpeedTestResult, String>),
    CopyToClipboard(String),

    // Quick Clean (Cleanup)
    StartQuickCleanScan,
    QuickCleanScanFinished(CleanupScanOutcome),
    ToggleQuickCleanItem(usize),
    SelectAllQuickClean(bool),
    RequestConfirmQuickClean,
    ExecuteQuickClean(Vec<usize>),
    QuickCleanExecutionFinished(CleanupExecutionOutcome),
    CleanPackageCache,
    VacuumSystemLogs,
    HelperActionFinished(String, Result<String, String>),
    OpenRecoveryModal,
    RecoveryOutcomeLoaded(CleanupRecoveryOutcome),
    RestoreRecoveryItem(Recovery),

    // Large Files & Duplicates
    StorageRootChanged(String),
    PickStorageFolder,
    FolderPicked(Option<PathBuf>),
    StartLargeFileScan,
    CancelLargeFileScan,
    LargeFileScanFinished(StorageScanResult),
    LargeFileSortChanged(LargeFileSort),
    DrillDownFolder(PathBuf),
    DrillUpFolder,
    RequestTrashLargeFile(PathBuf, u64),
    ConfirmTrashLargeFile(PathBuf),
    StartDuplicateScan,
    CancelDuplicateScan,
    ScanProgressTick,
    ShowMoreDuplicateGroups,
    DuplicateScanFinished(DuplicateScanJobResult),
    ToggleDuplicateSelection(usize, usize),
    SelectNewerDuplicates,
    ClearDuplicateSelections,
    RequestConfirmDuplicateTrash,
    ExecuteDuplicateTrash(Vec<(PathBuf, maintainer_core::storage::mounts::DeviceInode, u64)>),
    DuplicateTrashFinished(DuplicateTrashOutcome),

    // Updates & Kernels
    CheckUpdates,
    UpdatesCheckFinished(UpdatesCheckOutcome),
    UpdatesFilterChanged(SelectionMode),
    ToggleUpdateCandidate(String),
    SelectAllUpdates(bool),
    ReviewAndInstallUpdates,
    UpdatesReplanFinished(UpdatesCheckOutcome),
    PackageWorkflowTick,
    PackageWorkflowEventReceived(PackageWorkflowEvent),
    ToggleDestructiveUpdateAck(bool),
    ApprovePendingPackageReview(String),
    CancelActivePackageOperation,
    ResumePackageOperation,
    RecheckPackageRecovery,
    ToggleKernelsExpanded,
    RefreshKernels,
    KernelsLoaded(Result<Vec<KernelInfo>, String>),
    RemoveKernel(String),

    // Health, Hardware & Reports
    RunHealthCheck,
    HealthCheckFinished(DiagnosticsScanOutcome),
    ToggleFindingDetails(usize),
    RefreshDriveHealth,
    DriveHealthFinished(SmartRefreshOutcome),
    LoadHardwareInfo,
    HardwareInfoLoaded(Result<HardwareSnapshot, String>),
    OpenExportReport,
    ReportGenerated(ReportOutcome),
    ReportSavePathChanged(String),
    SaveReportToPortalOrPath,
    SaveReportPicked(Option<PathBuf>),
    ReportSaved(Result<String, String>),

    // Settings & History
    SetTheme(crate::state::Theme),
    SetRefreshInterval(u32),
    SetHiddenInterval(u32),
    SetLargeFileThreshold(u64),
    ExclusionInputChanged(String),
    AddExclusion,
    RemoveExclusion(usize),
    ToggleHistoryExpanded,
    HistoryLoaded(Vec<HistoryEntry>),
    RequestClearHistory,
    ConfirmClearHistory,
    HistoryCleared(Result<(), String>),
    RequestResetAllData,
    ConfirmResetAllData,

    // Modal & Toast
    DismissModal,
    DismissToast,
}

pub struct MaintainerApp {
    pub runtime: Runtime,
    pub shell: AppState,
    pub storage: StorageState,
    pub cleanup: CleanupState,
    pub settings: SettingsState,

    pub system_dark: bool,
    window_size: Size,
    pub toast: Option<Toast>,
    pub modal: Option<ModalDialog>,

    // Shared collector kept in a worker mutex so each tick runs off the UI thread.
    pub collector: Arc<Mutex<SystemCollector>>,
    pub monitor_scope_bits: Arc<AtomicU8>,
    pub monitor_in_flight: bool,
    startup_trim_stage: u8,
    monitor_sample_count: u8,
    device_info_loaded: bool,

    // Cached GPU sparklines
    pub cpu_sparkline: SparklineState,
    pub overview_sparkline: SparklineState,
    pub mem_sparkline: SparklineState,
    pub capacity_gauge: pages::home::CapacityGaugeState,
    pub net_rx_sparklines: BTreeMap<String, SparklineState>,
    pub net_tx_sparklines: BTreeMap<String, SparklineState>,

    // Processes UI state
    pub process_search: String,
    pub process_page: usize,
    pub connection_loading: bool,
    pub speed_test_phase: SpeedTestPhase,
    pub speed_test_result: Option<String>,
    pub speed_test_result_data: Option<SpeedTestResult>,
    pub speed_test_error: Option<String>,
    pub speed_test_cancel: Option<Arc<AtomicBool>>,
    pub speed_test_live: Option<Arc<Mutex<SpeedTestProgress>>>,
    pub speed_test_run_id: u64,
    pub speed_test_sparkline: SparklineState,
    pub speed_test_samples: VecDeque<f64>,

    // Storage / Quick Clean UI state
    pub home_dir: String,
    pub storage_root_input: String,
    pub storage_error: Option<String>,
    pub duplicate_error: Option<String>,
    pub duplicate_visible_groups: usize,
    pub large_file_cancel: Option<CancellationToken>,
    pub duplicate_cancel: Option<CancellationToken>,
    pub storage_progress: Option<SharedProgress>,
    pub duplicate_progress: Option<SharedProgress>,

    pub cleanup_plan: Option<CleanupPlan>,
    pub cleanup_selected: HashSet<usize>,
    pub cleanup_last_result: Option<CleanupResult>,
    pub cleanup_cancel: Option<CancellationToken>,
    pub recovery_items: Vec<Recovery>,
    pub recovery_loading: bool,
    pub recovery_error: Option<String>,

    // Updates UI state
    pub updates_checking: bool,
    pub updates_error: Option<String>,
    pub updates_summary: Option<String>,
    pub updates_plan: Option<UpdatePlan>,
    pub updates_selected: HashSet<String>,
    pub updates_mode: SelectionMode,
    pub updates_replanned: bool,
    pub updates_up_to_date: bool,
    pub package_workflow: PackageWorkflowState,
    pub package_control: Option<mpsc::SyncSender<PackageControl>>,
    pub package_events:
        Option<Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<PackageWorkflowEvent>>>>,
    pub kernels_expanded: bool,
    pub kernels_loading: bool,
    pub kernels: Vec<KernelInfo>,
    pub kernels_error: Option<String>,

    // Health & Reports UI state
    pub health_scanned: bool,
    pub health_scanning: bool,
    pub health_findings: Vec<DiagnosticFinding>,
    pub health_error: Option<String>,
    pub expanded_findings: HashSet<usize>,
    pub smart_loading: bool,
    pub smart_drives: Vec<SmartDrive>,
    pub smart_error: Option<String>,
    pub hardware_loading: bool,
    pub hardware_snapshot: Option<HardwareSnapshot>,
    pub hardware_error: Option<String>,
    pub report_loading: bool,
    pub report_text: Option<String>,
    pub report_error: Option<String>,
    pub report_save_path: String,
    pub report_status: Option<String>,

    // Settings & History UI state
    pub exclusion_input: String,
    pub history_expanded: bool,
    pub history_entries: Vec<HistoryEntry>,
}

impl MaintainerApp {
    pub fn new() -> (Self, Task<Message>) {
        let runtime = Runtime::init();
        let default_home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
        let mut storage = StorageState::default();
        storage.reduce(StorageIntent::SetScanRoot(PathBuf::from(&default_home)));

        let mut shell = AppState::default();
        let initial_scope = match crate::probe::requested_page() {
            "Activity" => {
                shell.reduce(AppIntent::Navigate(Page::Activity));
                shell.activity_tab = ActivityTab::System;
                SampleScope::OVERVIEW
            }
            "Processes" => {
                shell.reduce(AppIntent::Navigate(Page::Activity));
                shell.activity_tab = ActivityTab::Processes;
                SampleScope::OVERVIEW | SampleScope::PROCESSES
            }
            "Network" => {
                shell.reduce(AppIntent::Navigate(Page::Activity));
                shell.activity_tab = ActivityTab::Network;
                SampleScope::OVERVIEW | SampleScope::NETWORK
            }
            _ => SampleScope::OVERVIEW,
        };

        let app = Self {
            runtime,
            shell,
            storage,
            cleanup: CleanupState::default(),
            settings: SettingsState::default(),
            system_dark: false,
            window_size: INITIAL_WINDOW_SIZE,
            toast: None,
            modal: None,
            collector: Arc::new(Mutex::new(SystemCollector::new())),
            monitor_scope_bits: Arc::new(AtomicU8::new(initial_scope.bits())),
            monitor_in_flight: true,
            startup_trim_stage: 0,
            monitor_sample_count: 0,
            device_info_loaded: false,
            cpu_sparkline: SparklineState::new(0.0, 100.0),
            overview_sparkline: SparklineState::new(0.0, 100.0),
            mem_sparkline: SparklineState::new(0.0, 100.0),
            capacity_gauge: pages::home::CapacityGaugeState::new(),
            net_rx_sparklines: BTreeMap::new(),
            net_tx_sparklines: BTreeMap::new(),
            process_search: String::new(),
            process_page: 0,
            connection_loading: false,
            speed_test_phase: SpeedTestPhase::Idle,
            speed_test_result: None,
            speed_test_result_data: None,
            speed_test_error: None,
            speed_test_cancel: None,
            speed_test_live: None,
            speed_test_run_id: 0,
            speed_test_sparkline: SparklineState::new(0.0, 100.0),
            speed_test_samples: VecDeque::with_capacity(40),
            home_dir: default_home.clone(),
            storage_root_input: default_home.clone(),
            storage_error: None,
            duplicate_error: None,
            duplicate_visible_groups: 50,
            large_file_cancel: None,
            duplicate_cancel: None,
            storage_progress: None,
            duplicate_progress: None,
            cleanup_plan: None,
            cleanup_selected: HashSet::new(),
            cleanup_last_result: None,
            cleanup_cancel: None,
            recovery_items: Vec::new(),
            recovery_loading: false,
            recovery_error: None,
            updates_checking: false,
            updates_error: None,
            updates_summary: None,
            updates_plan: None,
            updates_selected: HashSet::new(),
            updates_mode: SelectionMode::Everything,
            updates_replanned: false,
            updates_up_to_date: false,
            package_workflow: PackageWorkflowState::default(),
            package_control: None,
            package_events: None,
            kernels_expanded: false,
            kernels_loading: false,
            kernels: Vec::new(),
            kernels_error: None,
            health_scanned: false,
            health_scanning: false,
            health_findings: Vec::new(),
            health_error: None,
            expanded_findings: HashSet::new(),
            smart_loading: false,
            smart_drives: Vec::new(),
            smart_error: None,
            hardware_loading: false,
            hardware_snapshot: None,
            hardware_error: None,
            report_loading: false,
            report_text: None,
            report_error: None,
            report_save_path: format!("{default_home}/maintainer-report.txt"),
            report_status: None,
            exclusion_input: String::new(),
            history_expanded: false,
            history_entries: Vec::new(),
        };

        let collector = app.collector.clone();
        let initial_sample = Task::perform(
            tokio::task::spawn_blocking(move || {
                let mut guard = collector
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                guard.collect_scoped(initial_scope)
            }),
            |res| match res {
                Ok(snap) => Message::MonitorSnapshotReady(Arc::new(snap)),
                Err(_) => Message::Noop,
            },
        );

        let device_task =
            Task::perform(
                tokio::task::spawn_blocking(collect_device_info),
                |res| match res {
                    Ok(info) => Message::DeviceInfoLoaded(info),
                    Err(_) => Message::Noop,
                },
            );

        let portal_theme_task = Task::perform(
            tokio::task::spawn_blocking(crate::portal::detect_system_dark_mode),
            |res| Message::SystemDarkDetected(res.unwrap_or(None)),
        );

        (
            app,
            Task::batch([initial_sample, device_task, portal_theme_task]),
        )
    }

    pub fn is_dark(&self) -> bool {
        match self.settings.snapshot.theme {
            crate::state::Theme::Dark => true,
            crate::state::Theme::Light => false,
            crate::state::Theme::System => self.system_dark,
        }
    }

    pub fn palette(&self) -> AppPalette {
        palette_for(self.is_dark())
    }

    pub fn theme(&self) -> iced::Theme {
        iced_theme(self.is_dark())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            iced::Subscription::run_with_id(
                self.runtime.monitoring.interval,
                monitor_stream(
                    self.runtime.monitoring.interval,
                    Arc::clone(&self.collector),
                    Arc::clone(&self.monitor_scope_bits),
                ),
            ),
            iced::event::listen_with(|event, _status, _id| match event {
                iced::Event::Window(
                    window_event @ (iced::window::Event::Focused
                    | iced::window::Event::Unfocused
                    | iced::window::Event::Opened { .. }
                    | iced::window::Event::Resized(_)
                    | iced::window::Event::CloseRequested),
                ) => Some(Message::WindowEvent(window_event)),
                _ => None,
            }),
        ];
        if self.package_workflow.active {
            subs.push(
                iced::time::every(Duration::from_millis(200)).map(|_| Message::PackageWorkflowTick),
            );
        }
        if self.speed_test_phase == SpeedTestPhase::Running {
            subs.push(
                iced::time::every(Duration::from_millis(200)).map(|_| Message::SpeedTestTick),
            );
        }
        if self.large_file_cancel.is_some() || self.duplicate_cancel.is_some() {
            subs.push(
                iced::time::every(Duration::from_millis(250)).map(|_| Message::ScanProgressTick),
            );
        }
        Subscription::batch(subs)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        self.poll_background_runtime();

        match message {
            Message::Noop => Task::none(),
            Message::Navigate(page) => {
                self.shell.reduce(AppIntent::Navigate(page));
                self.update_monitor_scope();
                self.sync_sparkline_caches();
                let mut tasks = Vec::new();
                if page == Page::Activity && self.shell.activity_tab == ActivityTab::Network {
                    tasks.push(self.trigger_connection_refresh());
                }
                if page == Page::Health
                    && self.shell.health_tab == HealthTab::Hardware
                    && self.hardware_snapshot.is_none()
                    && !self.hardware_loading
                {
                    tasks.push(self.trigger_hardware_load());
                }
                tasks.push(self.trigger_monitor_sample());
                Task::batch(tasks)
            }
            Message::SelectActivityTab(tab) => {
                self.shell.activity_tab = tab;
                self.update_monitor_scope();
                self.sync_sparkline_caches();
                let mut tasks = vec![self.trigger_monitor_sample()];
                if tab == ActivityTab::Network {
                    tasks.push(self.trigger_connection_refresh());
                }
                Task::batch(tasks)
            }
            Message::OpenHardwareDetails => {
                self.shell.health_tab = HealthTab::Hardware;
                self.update(Message::Navigate(Page::Health))
            }
            Message::SelectHealthTab(tab) => {
                self.shell.health_tab = tab;
                if tab == HealthTab::Hardware
                    && self.hardware_snapshot.is_none()
                    && !self.hardware_loading
                {
                    return self.trigger_hardware_load();
                }
                Task::none()
            }
            Message::SelectStorageTab(sub) => {
                self.storage.reduce(StorageIntent::NavigateSubPage(sub));
                Task::none()
            }
            Message::DeviceInfoLoaded(info) => {
                self.runtime.monitoring.overview.device_info = info;
                self.device_info_loaded = true;
                self.maybe_trim_startup_heap();
                Task::none()
            }
            Message::SystemDarkDetected(Some(dark)) => {
                self.system_dark = dark;
                Task::none()
            }
            Message::SystemDarkDetected(None) => Task::none(),
            Message::WindowEvent(event) => {
                match event {
                    iced::window::Event::Opened { size, .. }
                    | iced::window::Event::Resized(size) => self.window_size = size,
                    iced::window::Event::Focused => {
                        self.shell.reduce(AppIntent::WindowVisibilityChanged(true));
                        self.runtime
                            .monitoring
                            .reduce(MonitoringMessage::VisibilityChanged(true));
                        self.update_monitor_scope();
                        if self.runtime.monitoring.immediate_sample_pending {
                            self.runtime.monitoring.immediate_sample_pending = false;
                            return self.trigger_monitor_sample();
                        }
                    }
                    iced::window::Event::Unfocused => {
                        self.shell.reduce(AppIntent::WindowVisibilityChanged(false));
                        self.runtime
                            .monitoring
                            .reduce(MonitoringMessage::VisibilityChanged(false));
                        self.update_monitor_scope();
                    }
                    iced::window::Event::CloseRequested => {
                        crate::probe::mark("close-requested");
                        crate::probe::mark("application-shutdown");
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::MonitorTick => self.trigger_monitor_sample(),
            Message::MonitorSnapshotReady(snapshot) => {
                self.monitor_in_flight = false;
                self.monitor_sample_count = self.monitor_sample_count.saturating_add(1);
                crate::probe::mark_once("first-data");
                if let Some(owned) = Arc::into_inner(snapshot) {
                    self.runtime
                        .monitoring
                        .reduce(MonitoringMessage::SnapshotReady(Box::new(owned)));
                    self.sync_sparkline_caches();
                }
                self.maybe_trim_startup_heap();
                Task::none()
            }
            Message::ConnectionDetailsLoaded(res) => {
                self.connection_loading = false;
                match res {
                    Ok(details) => {
                        self.runtime.monitoring.network_vm.connection_details = details;
                        self.runtime
                            .monitoring
                            .network_vm
                            .connection_unavailable_reason = None;
                    }
                    Err(err) => {
                        self.runtime
                            .monitoring
                            .network_vm
                            .connection_unavailable_reason = Some(err);
                    }
                }
                Task::none()
            }

            // Processes
            Message::ProcessSearchChanged(q) => {
                self.process_search = q;
                self.process_page = 0;
                Task::none()
            }
            Message::ProcessSortChanged(sort) => {
                self.process_page = 0;
                self.runtime
                    .monitoring
                    .reduce(MonitoringMessage::SetProcessSort(sort));
                Task::none()
            }
            Message::ProcessPagePrev => {
                self.process_page = self.process_page.saturating_sub(1);
                Task::none()
            }
            Message::ProcessPageNext => {
                self.process_page = self.process_page.saturating_add(1);
                Task::none()
            }
            Message::RequestCloseProcess(identity, name) => {
                self.modal = Some(ModalDialog::CloseProcess { identity, name });
                Task::none()
            }
            Message::ConfirmCloseProcess(identity) => {
                self.modal = None;
                let helper = self.runtime.helper.clone();
                let (_tok, fut) =
                    crate::dispatch::dispatch_local_action(&self.runtime.executor, move || {
                        let handle = maintainer_core::metrics::ProcessHandle::acquire(identity)
                            .map_err(|e| format!("Could not verify process: {e}"))?;
                        match helper.terminate_process(handle) {
                            maintainer_core::capability::Capability::Available(resp) => {
                                Ok(resp.message)
                            }
                            maintainer_core::capability::Capability::Unavailable(r) => {
                                Err(r.message)
                            }
                            maintainer_core::capability::Capability::PermissionRequired(r) => {
                                Err(r.explanation)
                            }
                        }
                    });
                Task::perform(fut, Message::ProcessTerminated)
            }
            Message::ProcessTerminated(res) => {
                self.toast = Some(match res {
                    Ok(msg) => Toast {
                        tone: PillTone::Success,
                        message: msg,
                    },
                    Err(err) => Toast {
                        tone: PillTone::Danger,
                        message: err,
                    },
                });
                self.trigger_monitor_sample()
            }

            // Network speed test & clipboard
            Message::SpeedTestClicked => match self.speed_test_phase {
                SpeedTestPhase::Idle => {
                    self.speed_test_phase = SpeedTestPhase::Confirming;
                    Task::none()
                }
                SpeedTestPhase::Confirming => {
                    self.speed_test_phase = SpeedTestPhase::Running;
                    self.speed_test_result = None;
                    self.speed_test_result_data = None;
                    self.speed_test_error = None;
                    self.speed_test_samples.clear();
                    self.speed_test_sparkline = SparklineState::new(0.0, 100.0);
                    self.speed_test_run_id = self.speed_test_run_id.wrapping_add(1);
                    let run_id = self.speed_test_run_id;
                    let live = Arc::new(Mutex::new(SpeedTestProgress {
                        stage: SpeedTestStage::Latency,
                        fraction: 0.0,
                        latency_ms: None,
                        jitter_ms: None,
                        download_mbps: None,
                        upload_mbps: None,
                        live_mbps: None,
                    }));
                    self.speed_test_live = Some(Arc::clone(&live));
                    let (cancel, fut) =
                        crate::dispatch::dispatch_speed_test(&self.runtime.executor, live);
                    self.speed_test_cancel = Some(cancel);
                    Task::perform(fut, move |res| Message::SpeedTestCompleted(run_id, res))
                }
                SpeedTestPhase::Running => Task::none(),
            },
            Message::SpeedTestCancelled => {
                if let Some(cancel) = self.speed_test_cancel.take() {
                    cancel.store(true, Ordering::SeqCst);
                }
                self.speed_test_live = None;
                self.speed_test_run_id = self.speed_test_run_id.wrapping_add(1);
                self.speed_test_phase = SpeedTestPhase::Idle;
                Task::none()
            }
            Message::SpeedTestTick => {
                if self.speed_test_phase != SpeedTestPhase::Running {
                    return Task::none();
                }
                if let Some(live) = self.speed_test_live.as_ref().and_then(|m| m.lock().ok())
                    && let Some(mbps) = live.live_mbps
                {
                    if self.speed_test_samples.len() >= 40 {
                        self.speed_test_samples.pop_front();
                    }
                    self.speed_test_samples.push_back(mbps);
                    let peak = self
                        .speed_test_samples
                        .iter()
                        .copied()
                        .fold(25.0_f64, f64::max)
                        * 1.15;
                    self.speed_test_sparkline.set_max_value(peak);
                    self.speed_test_sparkline.sync(&self.speed_test_samples);
                }
                Task::none()
            }
            Message::SpeedTestCompleted(run_id, res) => {
                if run_id != self.speed_test_run_id {
                    return Task::none();
                }
                self.speed_test_cancel = None;
                self.speed_test_live = None;
                self.speed_test_phase = SpeedTestPhase::Idle;
                match res {
                    Ok(result) => {
                        self.speed_test_error = None;
                        self.speed_test_result = Some(format!(
                            "Download: {:.1} Mbps | Upload: {:.1} Mbps | Ping: {:.0} ms",
                            result.download_mbps, result.upload_mbps, result.latency_ms
                        ));
                        self.speed_test_result_data = Some(result);
                    }
                    Err(err) => {
                        self.speed_test_error = Some(err.clone());
                        self.speed_test_result = Some(format!("Speed test failed: {err}"));
                    }
                }
                Task::none()
            }
            Message::CopyToClipboard(text) => {
                self.toast = Some(Toast {
                    tone: PillTone::Success,
                    message: "Copied to clipboard.".into(),
                });
                iced::clipboard::write(text)
            }

            // Quick Clean
            Message::StartQuickCleanScan => {
                self.cleanup.reduce(CleanupIntent::StartScan);
                self.cleanup_plan = None;
                self.cleanup_selected.clear();
                self.cleanup_last_result = None;
                let (tok, _prog, fut) =
                    crate::dispatch::dispatch_cleanup_scan(&self.runtime.executor);
                self.cleanup_cancel = Some(tok);
                Task::perform(fut, Message::QuickCleanScanFinished)
            }
            Message::QuickCleanScanFinished(outcome) => {
                self.cleanup_cancel = None;
                match outcome {
                    CleanupScanOutcome::Completed { plan } => {
                        let count = plan.items.len();
                        let total = plan.estimated_reclaimable_bytes;
                        self.cleanup_plan = Some(plan);
                        self.cleanup.reduce(CleanupIntent::ScanCompleted {
                            item_count: count,
                            total_bytes: total,
                        });
                    }
                    CleanupScanOutcome::Cancelled => {
                        self.cleanup.reduce(CleanupIntent::Reset);
                    }
                    CleanupScanOutcome::Failed { message } => {
                        self.cleanup.reduce(CleanupIntent::ScanFailed { message });
                    }
                }
                Task::none()
            }
            Message::ToggleQuickCleanItem(idx) => {
                if !self.cleanup_selected.remove(&idx) {
                    self.cleanup_selected.insert(idx);
                }
                self.recompute_cleanup_selection();
                Task::none()
            }
            Message::SelectAllQuickClean(select) => {
                self.cleanup_selected.clear();
                if select && let Some(plan) = &self.cleanup_plan {
                    for (idx, item) in plan.items.iter().enumerate() {
                        if item.reviewed.is_some() {
                            self.cleanup_selected.insert(idx);
                        }
                    }
                }
                self.recompute_cleanup_selection();
                Task::none()
            }
            Message::RequestConfirmQuickClean => {
                if self.cleanup.selected_count == 0 {
                    return Task::none();
                }
                let mut indices: Vec<usize> = self.cleanup_selected.iter().copied().collect();
                indices.sort_unstable();
                self.modal = Some(ModalDialog::ConfirmQuickClean {
                    selected_indices: indices,
                    count: self.cleanup.selected_count,
                    total_bytes: self.cleanup.selected_bytes,
                    has_permanent: self.cleanup.has_permanent_items,
                });
                Task::none()
            }
            Message::ExecuteQuickClean(indices) => {
                self.modal = None;
                let Some(plan) = self.cleanup_plan.clone() else {
                    return Task::none();
                };
                let Some(db) = self.runtime.db.clone() else {
                    self.toast = Some(Toast {
                        tone: PillTone::Danger,
                        message: "Local history database is unavailable.".into(),
                    });
                    return Task::none();
                };
                self.cleanup.reduce(CleanupIntent::StartExecution);
                let (tok, _prog, fut) = crate::dispatch::dispatch_cleanup_execution(
                    &self.runtime.executor,
                    plan,
                    indices,
                    db,
                );
                self.cleanup_cancel = Some(tok);
                Task::perform(fut, Message::QuickCleanExecutionFinished)
            }
            Message::QuickCleanExecutionFinished(outcome) => {
                self.cleanup_cancel = None;
                match outcome {
                    CleanupExecutionOutcome::Completed(result) => {
                        let summary = format!(
                            "Cleaned {} item(s) ({} freed).",
                            result.outcome.succeeded,
                            format_bytes_human(result.actual_recovered_bytes)
                        );
                        self.cleanup_last_result = Some(result);
                        self.cleanup_selected.clear();
                        self.cleanup
                            .reduce(CleanupIntent::ExecutionCompleted { summary });
                    }
                    CleanupExecutionOutcome::Failed { message } => {
                        self.cleanup.reduce(CleanupIntent::ExecutionCompleted {
                            summary: format!("Cleanup could not finish: {message}"),
                        });
                    }
                }
                Task::none()
            }
            Message::CleanPackageCache => {
                let helper = self.runtime.helper.clone();
                let (_tok, fut) =
                    crate::dispatch::dispatch_helper_call(&self.runtime.executor, move || {
                        helper.clean_package_cache("quick-clean")
                    });
                Task::perform(fut, |cap| {
                    Message::HelperActionFinished("Package cache".into(), capability_to_result(cap))
                })
            }
            Message::VacuumSystemLogs => {
                let helper = self.runtime.helper.clone();
                let (_tok, fut) =
                    crate::dispatch::dispatch_helper_call(&self.runtime.executor, move || {
                        helper.vacuum_journal(500, 30)
                    });
                Task::perform(fut, |cap| {
                    Message::HelperActionFinished("System logs".into(), capability_to_result(cap))
                })
            }
            Message::HelperActionFinished(label, res) => {
                self.toast = Some(match res {
                    Ok(msg) => Toast {
                        tone: PillTone::Success,
                        message: format!("{label}: {msg}"),
                    },
                    Err(err) => Toast {
                        tone: PillTone::Danger,
                        message: format!("{label}: {err}"),
                    },
                });
                Task::none()
            }
            Message::OpenRecoveryModal => {
                self.recovery_loading = true;
                self.recovery_error = None;
                self.modal = Some(ModalDialog::RecoveryManager);
                let fut = crate::dispatch::dispatch_cleanup_recovery(&self.runtime.executor, None);
                Task::perform(fut, Message::RecoveryOutcomeLoaded)
            }
            Message::RecoveryOutcomeLoaded(outcome) => {
                self.recovery_loading = false;
                match outcome {
                    CleanupRecoveryOutcome::Listed(items) => {
                        self.recovery_items = items;
                    }
                    CleanupRecoveryOutcome::Restored { notice } => {
                        self.toast = Some(Toast {
                            tone: PillTone::Success,
                            message: notice.unwrap_or_else(|| "File restored.".into()),
                        });
                        let fut = crate::dispatch::dispatch_cleanup_recovery(
                            &self.runtime.executor,
                            None,
                        );
                        return Task::perform(fut, Message::RecoveryOutcomeLoaded);
                    }
                    CleanupRecoveryOutcome::Failed(err) => {
                        self.recovery_error = Some(err);
                    }
                }
                Task::none()
            }
            Message::RestoreRecoveryItem(item) => {
                self.recovery_loading = true;
                let fut = crate::dispatch::dispatch_cleanup_recovery(
                    &self.runtime.executor,
                    Some((item, None)),
                );
                Task::perform(fut, Message::RecoveryOutcomeLoaded)
            }

            // Large Files & Duplicates
            Message::StorageRootChanged(path) => {
                self.storage_root_input = path.clone();
                let trimmed = path.trim();
                if !trimmed.is_empty() {
                    self.storage
                        .reduce(StorageIntent::SetScanRoot(PathBuf::from(trimmed)));
                }
                Task::none()
            }
            Message::PickStorageFolder => Task::perform(
                tokio::task::spawn_blocking(|| crate::portal::pick_folder("Choose Folder to Scan")),
                |res| Message::FolderPicked(res.unwrap_or(None)),
            ),
            Message::FolderPicked(Some(path)) => {
                self.storage_root_input = path.display().to_string();
                self.storage.reduce(StorageIntent::SetScanRoot(path));
                Task::none()
            }
            Message::FolderPicked(None) => Task::none(),
            Message::StartLargeFileScan => {
                let root = self.storage_root_input.trim();
                let root_path = PathBuf::from(root);
                if root.is_empty()
                    || !std::fs::symlink_metadata(&root_path)
                        .is_ok_and(|meta| meta.file_type().is_dir())
                {
                    self.storage_error = Some(
                        "Selected folder does not exist or is a symbolic link rather than a readable directory."
                            .into(),
                    );
                    return Task::none();
                }
                self.storage.reduce(StorageIntent::SetScanRoot(root_path));
                if !self.storage.reduce(StorageIntent::StartStorageScan) {
                    return Task::none();
                }
                self.storage_error = None;
                let Some(scan) = self.storage.storage_scan.as_ref() else {
                    return Task::none();
                };
                let mut policy = ScanPolicy::with_roots(scan.policy.roots.clone());
                policy.large_file_threshold_bytes =
                    self.settings.snapshot.large_file_threshold_bytes;
                policy.exclusions = self
                    .settings
                    .snapshot
                    .scan_exclusions
                    .iter()
                    .map(PathBuf::from)
                    .collect();
                let (tok, prog, fut) = crate::dispatch::dispatch_storage_scan(
                    &self.runtime.executor,
                    scan.job_id,
                    policy,
                );
                self.large_file_cancel = Some(tok);
                self.storage_progress = Some(prog);
                Task::perform(fut, Message::LargeFileScanFinished)
            }
            Message::CancelLargeFileScan => {
                if let Some(tok) = self.large_file_cancel.take() {
                    tok.cancel();
                }
                if let Some(scan) = &self.storage.storage_scan {
                    let id = scan.job_id;
                    self.storage
                        .reduce(StorageIntent::CancelStorageScan { job_id: id });
                }
                Task::none()
            }
            Message::LargeFileScanFinished(result) => {
                self.large_file_cancel = None;
                self.storage_progress = None;
                match result {
                    StorageScanResult::Completed {
                        job_id,
                        large_files,
                        issues,
                    } => {
                        self.storage.reduce(StorageIntent::StorageScanCompleted {
                            job_id,
                            large_files,
                            issues,
                        });
                    }
                    StorageScanResult::Cancelled { job_id } => {
                        self.storage
                            .reduce(StorageIntent::CancelStorageScan { job_id });
                    }
                    StorageScanResult::Failed { job_id, message } => {
                        self.storage_error = Some(message);
                        self.storage
                            .reduce(StorageIntent::CancelStorageScan { job_id });
                    }
                }
                Task::none()
            }
            Message::LargeFileSortChanged(sort) => {
                self.storage.reduce(StorageIntent::SetLargeFileSort(sort));
                Task::none()
            }
            Message::DrillDownFolder(path) => {
                self.storage.reduce(StorageIntent::DrillDown(path));
                Task::none()
            }
            Message::DrillUpFolder => {
                self.storage.reduce(StorageIntent::DrillUp);
                Task::none()
            }
            Message::RequestTrashLargeFile(path, size_bytes) => {
                self.modal = Some(ModalDialog::ConfirmLargeFileTrash { path, size_bytes });
                Task::none()
            }
            Message::ConfirmTrashLargeFile(path) => {
                self.modal = None;
                let size_bytes = self
                    .storage
                    .large_files
                    .iter()
                    .find(|f| f.path == path)
                    .map_or(0, |f| f.size_bytes);
                let fut = tokio::task::spawn_blocking(move || -> Result<_, String> {
                    use std::os::unix::fs::MetadataExt;
                    let meta = std::fs::symlink_metadata(&path)
                        .map_err(|e| format!("Cannot inspect file: {e}"))?;
                    let identity = maintainer_core::storage::mounts::DeviceInode {
                        device: meta.dev(),
                        inode: meta.ino(),
                    };
                    Ok((path, identity, size_bytes))
                });
                let exec = self.runtime.executor.clone();
                Task::perform(
                    async move {
                        match fut.await {
                            Ok(Ok((p, id, sz))) => {
                                crate::dispatch::dispatch_duplicate_trash(&exec, vec![(p, id, sz)])
                                    .await
                            }
                            _ => DuplicateTrashOutcome {
                                trashed_paths: Vec::new(),
                                freed_bytes: 0,
                                failures: vec!["Could not inspect file.".into()],
                            },
                        }
                    },
                    Message::DuplicateTrashFinished,
                )
            }
            Message::StartDuplicateScan => {
                let root = self.storage_root_input.trim();
                let root_path = PathBuf::from(root);
                if root.is_empty()
                    || !std::fs::symlink_metadata(&root_path)
                        .is_ok_and(|meta| meta.file_type().is_dir())
                {
                    self.duplicate_error = Some(
                        "Selected folder does not exist or is a symbolic link rather than a readable directory."
                            .into(),
                    );
                    return Task::none();
                }
                self.storage.reduce(StorageIntent::SetScanRoot(root_path));
                if !self.storage.reduce(StorageIntent::StartDuplicateScan) {
                    return Task::none();
                }
                self.duplicate_error = None;
                self.duplicate_visible_groups = 50;
                let Some(scan) = self.storage.duplicate_scan.as_ref() else {
                    return Task::none();
                };
                let mut policy = ScanPolicy::with_roots(scan.policy.roots.clone());
                policy.exclusions = self
                    .settings
                    .snapshot
                    .scan_exclusions
                    .iter()
                    .map(PathBuf::from)
                    .collect();
                let (tok, prog, fut) = crate::dispatch::dispatch_duplicate_scan(
                    &self.runtime.executor,
                    scan.job_id,
                    policy,
                );
                self.duplicate_cancel = Some(tok);
                self.duplicate_progress = Some(prog);
                Task::perform(fut, Message::DuplicateScanFinished)
            }
            Message::CancelDuplicateScan => {
                if let Some(tok) = self.duplicate_cancel.take() {
                    tok.cancel();
                }
                if let Some(scan) = &self.storage.duplicate_scan {
                    let id = scan.job_id;
                    self.storage
                        .reduce(StorageIntent::CancelDuplicateScan { job_id: id });
                }
                Task::none()
            }
            Message::ScanProgressTick => Task::none(),
            Message::ShowMoreDuplicateGroups => {
                self.duplicate_visible_groups = self.duplicate_visible_groups.saturating_add(50);
                Task::none()
            }
            Message::DuplicateScanFinished(result) => {
                self.duplicate_cancel = None;
                self.duplicate_progress = None;
                match result {
                    DuplicateScanJobResult::Completed {
                        job_id,
                        groups,
                        issues,
                    } => {
                        self.storage.reduce(StorageIntent::DuplicateScanCompleted {
                            job_id,
                            groups,
                            issues,
                        });
                    }
                    DuplicateScanJobResult::Cancelled { job_id } => {
                        self.storage
                            .reduce(StorageIntent::CancelDuplicateScan { job_id });
                    }
                    DuplicateScanJobResult::Failed { job_id, message } => {
                        self.duplicate_error = Some(message);
                        self.storage
                            .reduce(StorageIntent::CancelDuplicateScan { job_id });
                    }
                }
                Task::none()
            }
            Message::ToggleDuplicateSelection(group_idx, file_idx) => {
                self.storage
                    .reduce(StorageIntent::ToggleDuplicateSelection {
                        group_idx,
                        file_idx,
                    });
                Task::none()
            }
            Message::SelectNewerDuplicates => {
                self.storage.duplicate_selections = self
                    .storage
                    .duplicate_groups
                    .iter()
                    .enumerate()
                    .flat_map(|(g_idx, group)| {
                        let oldest_idx = group
                            .files
                            .iter()
                            .enumerate()
                            .min_by(|(_, a), (_, b)| {
                                a.modified
                                    .cmp(&b.modified)
                                    .then_with(|| a.path.cmp(&b.path))
                            })
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        let kept_identity = group.files.get(oldest_idx).map(|f| f.identity);
                        (0..group.files.len())
                            .filter(move |&f_idx| {
                                f_idx != oldest_idx
                                    && kept_identity
                                        .is_none_or(|id| group.files[f_idx].identity != id)
                            })
                            .map(move |f_idx| (g_idx, f_idx))
                    })
                    .collect();
                Task::none()
            }
            Message::ClearDuplicateSelections => {
                self.storage.reduce(StorageIntent::ClearDuplicateSelections);
                Task::none()
            }
            Message::RequestConfirmDuplicateTrash => {
                let mut targets = Vec::new();
                let mut total_bytes = 0u64;
                for &(g_idx, f_idx) in &self.storage.duplicate_selections {
                    if let Some(group) = self.storage.duplicate_groups.get(g_idx)
                        && let Some(file) = group.files.get(f_idx)
                    {
                        total_bytes = total_bytes.saturating_add(group.size_bytes);
                        targets.push((file.path.clone(), file.identity, group.size_bytes));
                    }
                }
                if targets.is_empty() {
                    return Task::none();
                }
                self.modal = Some(ModalDialog::ConfirmDuplicateTrash {
                    targets,
                    total_bytes,
                });
                Task::none()
            }
            Message::ExecuteDuplicateTrash(targets) => {
                self.modal = None;
                let fut =
                    crate::dispatch::dispatch_duplicate_trash(&self.runtime.executor, targets);
                Task::perform(fut, Message::DuplicateTrashFinished)
            }
            Message::DuplicateTrashFinished(outcome) => {
                if !outcome.trashed_paths.is_empty() {
                    let removed: HashSet<PathBuf> = outcome.trashed_paths.iter().cloned().collect();
                    self.storage
                        .large_files
                        .retain(|f| !removed.contains(&f.path));
                    for group in &mut self.storage.duplicate_groups {
                        group.files.retain(|f| !removed.contains(&f.path));
                    }
                    self.storage.duplicate_groups.retain(|g| g.files.len() >= 2);
                    self.storage.duplicate_selections.clear();
                }
                self.toast = Some(if outcome.failures.is_empty() {
                    Toast {
                        tone: PillTone::Success,
                        message: format!(
                            "Moved {} file(s) to Trash ({} freed).",
                            outcome.trashed_paths.len(),
                            format_bytes_human(outcome.freed_bytes)
                        ),
                    }
                } else if outcome.trashed_paths.is_empty() {
                    Toast {
                        tone: PillTone::Danger,
                        message: format!("Could not move file to Trash: {}", outcome.failures[0]),
                    }
                } else {
                    Toast {
                        tone: PillTone::Warning,
                        message: format!(
                            "Moved {} file(s) to Trash; {} failed ({}).",
                            outcome.trashed_paths.len(),
                            outcome.failures.len(),
                            outcome.failures[0]
                        ),
                    }
                });
                Task::none()
            }

            // Updates & Kernels
            Message::CheckUpdates => {
                self.updates_checking = true;
                self.updates_error = None;
                self.updates_up_to_date = false;
                let (_tok, fut) = crate::dispatch::dispatch_updates_check(&self.runtime.executor);
                Task::perform(fut, Message::UpdatesCheckFinished)
            }
            Message::UpdatesCheckFinished(outcome) => {
                self.updates_checking = false;
                match outcome {
                    UpdatesCheckOutcome::Available { summary, plan, .. } => {
                        self.updates_selected =
                            plan.candidates.iter().map(|c| c.selection_key()).collect();
                        self.updates_summary = Some(summary);
                        self.updates_plan = Some(plan);
                        self.updates_mode = SelectionMode::Everything;
                        self.updates_replanned = true;
                        self.updates_up_to_date = false;
                    }
                    UpdatesCheckOutcome::UpToDate => {
                        self.updates_plan = None;
                        self.updates_summary = Some("Your system is up to date.".into());
                        self.updates_selected.clear();
                        self.updates_up_to_date = true;
                    }
                    UpdatesCheckOutcome::Failed { message } => {
                        self.updates_error = Some(message);
                    }
                }
                Task::none()
            }
            Message::UpdatesFilterChanged(mode) => {
                self.updates_mode = mode;
                if let Some(plan) = &self.updates_plan {
                    match mode {
                        SelectionMode::Everything => {
                            self.updates_selected =
                                plan.candidates.iter().map(|c| c.selection_key()).collect();
                            self.updates_replanned = true;
                        }
                        SelectionMode::SecurityOnly => {
                            self.updates_selected = plan
                                .candidates
                                .iter()
                                .filter(|c| {
                                    c.classification
                                        == maintainer_core::updates::UpdateClassification::Security
                                })
                                .map(|c| c.selection_key())
                                .collect();
                            self.updates_replanned = false;
                        }
                        SelectionMode::Custom => {
                            self.updates_replanned = false;
                        }
                    }
                }
                Task::none()
            }
            Message::ToggleUpdateCandidate(key) => {
                if !self.updates_selected.remove(&key) {
                    self.updates_selected.insert(key);
                }
                self.updates_mode = SelectionMode::Custom;
                self.updates_replanned = false;
                Task::none()
            }
            Message::SelectAllUpdates(select) => {
                self.updates_selected.clear();
                if select {
                    if let Some(plan) = &self.updates_plan {
                        self.updates_selected =
                            plan.candidates.iter().map(|c| c.selection_key()).collect();
                    }
                    self.updates_mode = SelectionMode::Everything;
                } else {
                    self.updates_mode = SelectionMode::Custom;
                }
                self.updates_replanned = false;
                Task::none()
            }
            Message::ReviewAndInstallUpdates => {
                let Some(plan) = &self.updates_plan else {
                    return Task::none();
                };
                if self.updates_selected.is_empty() {
                    return Task::none();
                }
                if self.updates_mode == SelectionMode::Everything && self.updates_replanned {
                    self.start_package_tx(Some(("full".into(), Vec::new())), None);
                    return Task::none();
                }
                // Re-plan custom/security selection through apt first.
                let selected = selected_candidates_from_plan(plan, &self.updates_selected);
                self.updates_checking = true;
                let (_tok, fut) =
                    crate::dispatch::dispatch_replan_selection(&self.runtime.executor, selected);
                Task::perform(fut, Message::UpdatesReplanFinished)
            }
            Message::UpdatesReplanFinished(outcome) => {
                self.updates_checking = false;
                match outcome {
                    UpdatesCheckOutcome::Available { summary, plan, .. } => {
                        let requests: Vec<String> = plan
                            .candidates
                            .iter()
                            .map(|c| format!("{}={}", c.selection_key(), c.available_version))
                            .collect();
                        self.updates_summary = Some(summary);
                        self.updates_selected =
                            plan.candidates.iter().map(|c| c.selection_key()).collect();
                        self.updates_plan = Some(plan);
                        self.updates_replanned = true;
                        self.start_package_tx(Some(("selected".into(), requests)), None);
                    }
                    UpdatesCheckOutcome::UpToDate => {
                        self.updates_up_to_date = true;
                    }
                    UpdatesCheckOutcome::Failed { message } => {
                        self.updates_error = Some(message);
                    }
                }
                Task::none()
            }
            Message::PackageWorkflowTick => {
                if let Some(rx) = &self.package_events {
                    let rx = rx.clone();
                    return Task::perform(
                        async move {
                            let mut guard = rx.lock().await;
                            guard.try_recv().ok()
                        },
                        |opt| match opt {
                            Some(ev) => Message::PackageWorkflowEventReceived(ev),
                            None => Message::Noop,
                        },
                    );
                }
                Task::none()
            }
            Message::PackageWorkflowEventReceived(ev) => {
                let was_review = self.package_workflow.pending_review.is_some();
                let is_finished = matches!(ev, PackageWorkflowEvent::Finished);
                self.package_workflow.apply_event(ev);
                if is_finished {
                    self.package_control = None;
                    self.package_events = None;
                    if matches!(self.modal, Some(ModalDialog::ReviewUpdates { .. })) {
                        self.modal = None;
                    }
                } else if !was_review
                    && let Some(receipt) = &self.package_workflow.pending_review
                    && let Some(fp) = &receipt.fingerprint
                {
                    self.modal = Some(ModalDialog::ReviewUpdates {
                        fingerprint: fp.clone(),
                        summary_lines: crate::package_workflow::review_text(receipt),
                        download_bytes: receipt.download_bytes,
                        has_destructive: crate::package_workflow::stronger_confirmation(receipt),
                    });
                }
                Task::none()
            }
            Message::ToggleDestructiveUpdateAck(checked) => {
                self.package_workflow.destructive_acknowledged = checked;
                Task::none()
            }
            Message::ApprovePendingPackageReview(fingerprint) => {
                self.modal = None;
                if let Some(tx) = &self.package_control {
                    let _ = tx.try_send(PackageControl::Approve(fingerprint));
                }
                Task::none()
            }
            Message::CancelActivePackageOperation => {
                self.modal = None;
                if let Some(tx) = &self.package_control {
                    let _ = tx.try_send(PackageControl::Cancel);
                }
                Task::none()
            }
            Message::ResumePackageOperation => {
                self.start_package_tx(None, None);
                Task::none()
            }
            Message::RecheckPackageRecovery => {
                if let Some(id) = self.package_workflow.recovery_id.clone() {
                    self.start_package_tx(None, Some(id));
                }
                Task::none()
            }
            Message::ToggleKernelsExpanded => {
                self.kernels_expanded = !self.kernels_expanded;
                if self.kernels_expanded && self.kernels.is_empty() && !self.kernels_loading {
                    return self.update(Message::RefreshKernels);
                }
                Task::none()
            }
            Message::RefreshKernels => {
                self.kernels_loading = true;
                self.kernels_error = None;
                let (_tok, fut) =
                    crate::dispatch::dispatch_local_action(&self.runtime.executor, || {
                        let token = CancellationToken::new();
                        maintainer_core::kernel::list_kernels(
                            &maintainer_core::command::SystemCommandRunner,
                            &token,
                        )
                        .map_err(|e| format!("{e:?}"))
                    });
                Task::perform(fut, Message::KernelsLoaded)
            }
            Message::KernelsLoaded(res) => {
                self.kernels_loading = false;
                match res {
                    Ok(list) => self.kernels = list,
                    Err(err) => self.kernels_error = Some(err),
                }
                Task::none()
            }
            Message::RemoveKernel(pkg) => {
                self.start_package_tx(Some(("kernel".into(), vec![pkg])), None);
                Task::none()
            }

            // Health, Hardware & Reports
            Message::RunHealthCheck => {
                self.health_scanning = true;
                self.health_error = None;
                let (_tok, _prog, fut) =
                    crate::dispatch::dispatch_diagnostics_scan(&self.runtime.executor);
                Task::perform(fut, Message::HealthCheckFinished)
            }
            Message::HealthCheckFinished(outcome) => {
                self.health_scanning = false;
                self.health_scanned = true;
                match outcome {
                    DiagnosticsScanOutcome::Completed { findings } => {
                        self.health_findings = findings;
                    }
                    DiagnosticsScanOutcome::Failed { message } => {
                        self.health_error = Some(message);
                    }
                }
                Task::none()
            }
            Message::ToggleFindingDetails(idx) => {
                if !self.expanded_findings.remove(&idx) {
                    self.expanded_findings.insert(idx);
                }
                Task::none()
            }
            Message::RefreshDriveHealth => {
                self.smart_loading = true;
                self.smart_error = None;
                let (_tok, fut) = crate::dispatch::dispatch_smart_refresh(
                    &self.runtime.executor,
                    self.runtime.helper.clone(),
                );
                Task::perform(fut, Message::DriveHealthFinished)
            }
            Message::DriveHealthFinished(outcome) => {
                self.smart_loading = false;
                match outcome {
                    SmartRefreshOutcome::Loaded(drives) => {
                        self.smart_drives = drives;
                    }
                    SmartRefreshOutcome::PermissionRequired => {
                        self.smart_error = Some(
                            "Administrator permission is needed to refresh drive health.".into(),
                        );
                    }
                    SmartRefreshOutcome::Unavailable(msg) => {
                        self.smart_error = Some(msg);
                    }
                }
                Task::none()
            }
            Message::LoadHardwareInfo => self.trigger_hardware_load(),
            Message::HardwareInfoLoaded(res) => {
                self.hardware_loading = false;
                match res {
                    Ok(snap) => self.hardware_snapshot = Some(snap),
                    Err(err) => self.hardware_error = Some(err),
                }
                Task::none()
            }
            Message::OpenExportReport => {
                self.report_loading = true;
                self.report_error = None;
                self.report_status = None;
                self.modal = Some(ModalDialog::ReportPreview);
                let live_cpu = self.runtime.monitoring.system.cpu.clone();
                let (_tok, fut) = crate::dispatch::dispatch_report_generation(
                    &self.runtime.executor,
                    self.runtime.db.clone(),
                    live_cpu,
                );
                Task::perform(fut, Message::ReportGenerated)
            }
            Message::ReportGenerated(outcome) => {
                self.report_loading = false;
                match outcome {
                    ReportOutcome::Completed { text } => self.report_text = Some(text),
                    ReportOutcome::Failed { message } => self.report_error = Some(message),
                }
                Task::none()
            }
            Message::ReportSavePathChanged(path) => {
                self.report_save_path = path;
                Task::none()
            }
            Message::SaveReportToPortalOrPath => Task::perform(
                tokio::task::spawn_blocking(|| {
                    crate::portal::save_file("Save Diagnostic Report", "maintainer-report.txt")
                }),
                |res| Message::SaveReportPicked(res.unwrap_or(None)),
            ),
            Message::SaveReportPicked(maybe_path) => {
                let target =
                    maybe_path.unwrap_or_else(|| PathBuf::from(self.report_save_path.trim()));
                let Some(text) = self.report_text.clone() else {
                    return Task::none();
                };
                self.report_save_path = target.display().to_string();
                let (_tok, fut) = crate::dispatch::dispatch_local_action(
                    &self.runtime.executor,
                    move || -> Result<String, String> {
                        use std::io::Write;
                        let mut file = std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&target)
                            .map_err(|e| format!("Could not save file: {e}"))?;
                        file.write_all(text.as_bytes())
                            .map_err(|e| format!("Could not write file: {e}"))?;
                        Ok(format!("Saved to {}", target.display()))
                    },
                );
                Task::perform(fut, Message::ReportSaved)
            }
            Message::ReportSaved(res) => {
                match res {
                    Ok(msg) => self.report_status = Some(msg),
                    Err(err) => self.report_error = Some(err),
                }
                Task::none()
            }

            // Settings & History
            Message::SetTheme(theme) => {
                if self.settings.reduce(SettingsIntent::SetTheme(theme)) {
                    self.persist_settings();
                }
                Task::none()
            }
            Message::SetRefreshInterval(secs) => {
                if self
                    .settings
                    .reduce(SettingsIntent::SetRefreshInterval(secs))
                {
                    self.runtime.monitoring.set_sampling_intervals(
                        self.settings.snapshot.refresh_interval_secs,
                        self.settings.snapshot.hidden_interval_secs,
                    );
                    self.persist_settings();
                }
                Task::none()
            }
            Message::SetHiddenInterval(secs) => {
                if self
                    .settings
                    .reduce(SettingsIntent::SetHiddenInterval(secs))
                {
                    self.runtime.monitoring.set_sampling_intervals(
                        self.settings.snapshot.refresh_interval_secs,
                        self.settings.snapshot.hidden_interval_secs,
                    );
                    self.persist_settings();
                }
                Task::none()
            }
            Message::SetLargeFileThreshold(bytes) => {
                if self
                    .settings
                    .reduce(SettingsIntent::SetLargeFileThreshold(bytes))
                {
                    self.persist_settings();
                }
                Task::none()
            }
            Message::ExclusionInputChanged(val) => {
                self.exclusion_input = val;
                Task::none()
            }
            Message::AddExclusion => {
                let path = std::mem::take(&mut self.exclusion_input);
                if self.settings.reduce(SettingsIntent::AddExclusion(path)) {
                    self.persist_settings();
                }
                Task::none()
            }
            Message::RemoveExclusion(idx) => {
                if self.settings.reduce(SettingsIntent::RemoveExclusion(idx)) {
                    self.persist_settings();
                }
                Task::none()
            }
            Message::ToggleHistoryExpanded => {
                self.history_expanded = !self.history_expanded;
                if self.history_expanded {
                    return self.load_history_task();
                }
                Task::none()
            }
            Message::HistoryLoaded(entries) => {
                self.history_entries = entries;
                Task::none()
            }
            Message::RequestClearHistory => {
                self.modal = Some(ModalDialog::ConfirmClearHistory);
                Task::none()
            }
            Message::ConfirmClearHistory => {
                self.modal = None;
                let Some(db) = self.runtime.db.clone() else {
                    return Task::none();
                };
                let (_tok, fut) =
                    crate::dispatch::dispatch_local_action(&self.runtime.executor, move || {
                        SqliteHistoryRepository::new(&db)
                            .delete_all()
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    });
                Task::perform(fut, Message::HistoryCleared)
            }
            Message::HistoryCleared(res) => {
                self.history_entries.clear();
                self.toast = Some(match res {
                    Ok(()) => Toast {
                        tone: PillTone::Success,
                        message: "Maintenance history cleared.".into(),
                    },
                    Err(err) => Toast {
                        tone: PillTone::Danger,
                        message: err,
                    },
                });
                Task::none()
            }
            Message::RequestResetAllData => {
                self.modal = Some(ModalDialog::ConfirmResetAllData);
                Task::none()
            }
            Message::ConfirmResetAllData => {
                self.modal = None;
                match self.runtime.clear_settings_data() {
                    Ok(()) => {
                        self.settings = SettingsState::default();
                        self.history_entries.clear();
                        self.toast = Some(Toast {
                            tone: PillTone::Success,
                            message: "All saved history and preferences have been reset.".into(),
                        });
                    }
                    Err(err) => {
                        self.toast = Some(Toast {
                            tone: PillTone::Danger,
                            message: err,
                        });
                    }
                }
                Task::none()
            }

            Message::DismissModal => {
                self.modal = None;
                Task::none()
            }
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }
        }
    }

    fn home_content_width(&self) -> f32 {
        self.window_size.width
            - f32::from(self.sidebar_width())
            - f32::from(self.page_padding()) * 2.0
    }

    fn page_padding(&self) -> u16 {
        (self.window_size.width * 0.018)
            .clamp(PAGE_PADDING_MIN, f32::from(PAGE_PADDING))
            .round() as u16
    }

    fn sidebar_width(&self) -> u16 {
        (self.window_size.width * 0.19)
            .clamp(SIDEBAR_MIN_WIDTH, f32::from(SIDEBAR_WIDTH))
            .round() as u16
    }

    pub fn view(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let sidebar = self.view_sidebar(palette);

        let page_view: Element<'_, Message> = match self.shell.active_page {
            Page::Home => pages::home::view(self, palette),
            Page::Activity => pages::activity::view(self, palette),
            Page::Storage => pages::storage::view(self, palette),
            Page::Updates => pages::updates::view(self, palette),
            Page::Health => pages::health::view(self, palette),
            Page::Settings => pages::settings::view(self, palette),
        };

        let mut main_col = column![]
            .spacing(16)
            .padding(self.page_padding())
            .width(Length::Fill);
        if let Some(toast) = &self.toast {
            main_col = main_col.push(inline_banner(
                palette,
                toast.tone,
                &toast.message,
                Some(Message::DismissToast),
            ));
        }
        main_col = main_col.push(page_view);

        let bounded_content = container(main_col).width(Length::Fill);

        let content_area = container(scrollable(bounded_content).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| theme::canvas_style(palette));

        let shell_row = row![sidebar, content_area]
            .width(Length::Fill)
            .height(Length::Fill);

        with_modal(shell_row, self.view_modal(palette), Message::DismissModal)
    }

    fn view_sidebar(&self, palette: AppPalette) -> Element<'_, Message> {
        let compact = self.window_size.height < 640.0;
        let tight_with_readings = !compact && self.window_size.height < 704.0;
        let brand = row![
            app_icon(),
            text(crate::application::APP_NAME)
                .size(20)
                .font(theme::HEADING)
                .color(palette.text),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let brand_header = container(brand)
            .center_x(Length::Fill)
            .padding(iced::Padding {
                top: if compact { 4.0 } else { 12.0 },
                bottom: if self.window_size.height >= 704.0 {
                    36.0
                } else {
                    20.0
                },
                ..iced::Padding::ZERO
            });
        let mut navigation = column![].spacing(if tight_with_readings {
            4
        } else if compact {
            12
        } else {
            20
        });

        for group in NAVIGATION_GROUPS {
            let mut group_col = column![
                container(
                    text(group.label)
                        .size(12)
                        .font(theme::HEADING)
                        .color(palette.text_muted)
                )
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: if tight_with_readings { 2.0 } else { 4.0 },
                    left: 12.0
                }),
            ]
            .spacing(if tight_with_readings { 2 } else { 4 });
            for &page in group.pages {
                group_col = group_col.push(self.sidebar_item(page, palette));
            }
            navigation = navigation.push(group_col);
        }

        let mut footer = column![].spacing(8);
        if !compact {
            footer = footer.push(self.sidebar_instruments(palette));
        }
        footer = footer.push(self.sidebar_status(palette));
        for &page in FOOTER_PAGES {
            footer = footer.push(self.sidebar_footer_item(page, palette));
        }

        container(column![
            brand_header,
            iced::widget::Space::new(0, if compact { 12 } else { 20 }),
            navigation,
            vertical_space(),
            footer,
        ])
        .width(self.sidebar_width())
        .height(Length::Fill)
        .padding([16, 12])
        .style(move |_| theme::sidebar_style(palette))
        .into()
    }

    fn sidebar_row_metrics(&self) -> (u16, u16) {
        if self.window_size.height < 640.0 {
            (32, 12)
        } else {
            (37, 14)
        }
    }

    fn sidebar_item(&self, page: Page, palette: AppPalette) -> Element<'_, Message> {
        let active = self.shell.active_page == page;
        let (row_height, label_size) = self.sidebar_row_metrics();
        let ink = if active {
            palette.on_sidebar_selection
        } else {
            palette.text_secondary
        };
        button(
            container(
                row![
                    page_icon(page, ink),
                    text(page.label()).size(label_size).font(theme::HEADING),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(row_height)
        .padding([4, 12])
        .style(theme::sidebar_nav_button(palette, active))
        .on_press(Message::Navigate(page))
        .into()
    }

    fn sidebar_footer_item(&self, page: Page, palette: AppPalette) -> Element<'_, Message> {
        let active = self.shell.active_page == page;
        let compact = self.window_size.height < 640.0;
        let (row_height, label_size) = self.sidebar_row_metrics();
        let color = if active {
            palette.on_sidebar_selection
        } else {
            palette.text_secondary
        };
        let tile_size = if compact { 20 } else { 24 };
        let tile_fill = if active {
            iced::Color {
                a: 0.12,
                ..palette.on_sidebar_selection
            }
        } else {
            palette.well
        };
        button(
            container(
                row![
                    iced::widget::Space::new(3, 0),
                    container(page_icon(page, color))
                        .center_x(tile_size)
                        .center_y(tile_size)
                        .style(move |_| theme::icon_well(tile_fill)),
                    text(page.label()).size(label_size).font(theme::HEADING),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(row_height)
        .padding([4, 8])
        .style(theme::sidebar_nav_button(palette, active))
        .on_press(Message::Navigate(page))
        .into()
    }

    fn sidebar_status(&self, palette: AppPalette) -> Element<'_, Message> {
        let overview = &self.runtime.monitoring.overview;
        let alert_count = overview.attention_items.len();
        let alert_label = if alert_count == 1 {
            "1 alert".to_string()
        } else {
            format!("{alert_count} alerts")
        };
        let (dot_color, status_label) = if overview.disk_text == "—" {
            (palette.text_muted, "Reading system data".to_string())
        } else if alert_count == 0 {
            (palette.success, "No alerts".to_string())
        } else if overview
            .attention_items
            .iter()
            .any(|i| i.severity == crate::monitoring::AttentionSeverity::Critical)
        {
            (palette.danger, alert_label)
        } else {
            (palette.warning, alert_label)
        };

        container(
            row![
                status_dot(dot_color),
                text(status_label).size(12).color(palette.text_secondary)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 12])
        .into()
    }

    fn sidebar_instruments(&self, palette: AppPalette) -> Element<'_, Message> {
        let overview = &self.runtime.monitoring.overview;
        let scope = crate::monitoring::sample_scope_for(
            self.shell.active_page,
            self.shell.activity_tab,
            self.shell.window_visible,
        );
        let cpu_live = scope.contains(SampleScope::CPU);
        let memory_live = scope.contains(SampleScope::MEMORY);
        let cpu = overview
            .cpu_ring
            .latest()
            .filter(|_| !cpu_live || overview.cpu_available);
        let memory = overview
            .memory_ring
            .latest()
            .filter(|_| !memory_live || overview.memory_available);
        let root = pages::home::root_drive(&self.runtime.monitoring.system)
            .map(|drive| 100.0 * drive.used_bytes as f64 / drive.total_bytes as f64);

        container(
            column![
                row![
                    text(if cpu_live && memory_live {
                        "Live readings"
                    } else {
                        "System readings"
                    })
                    .size(14)
                    .font(theme::HEADING)
                    .color(palette.text),
                    horizontal_space(),
                    icon(Icon::Activity, palette.accent),
                ]
                .align_y(Alignment::Center),
                instrument_meter(
                    palette,
                    if !cpu_live && cpu.is_some() {
                        "CPU · last"
                    } else {
                        "CPU"
                    },
                    Icon::Cpu,
                    cpu,
                    palette.cpu
                ),
                instrument_meter(
                    palette,
                    if !memory_live && memory.is_some() {
                        "Memory · last"
                    } else {
                        "Memory"
                    },
                    Icon::Memory,
                    memory,
                    palette.memory
                ),
                instrument_meter(
                    palette,
                    "Root drive",
                    Icon::Drive,
                    root,
                    root.map_or(palette.accent, |pct| pages::home::drive_color(
                        palette, pct as f32
                    ))
                ),
            ]
            .spacing(12),
        )
        .width(Length::Fill)
        .padding(12)
        .style(move |_| theme::plot_style(palette))
        .into()
    }

    fn view_modal(&self, palette: AppPalette) -> Option<Element<'_, Message>> {
        match &self.modal {
            None => None,
            Some(ModalDialog::CloseProcess { identity, name }) => Some(confirm_dialog(
                palette,
                format!("Close {name}?"),
                "Any unsaved work in this app may be lost. You will be asked for administrator permission if required.",
                "Close App",
                true,
                Message::ConfirmCloseProcess(identity.clone()),
                Message::DismissModal,
            )),
            Some(ModalDialog::ConfirmQuickClean {
                selected_indices,
                count,
                total_bytes,
                has_permanent,
            }) => {
                let body = if *has_permanent {
                    format!(
                        "Remove {count} selected item(s) ({})? Some items will be permanently deleted and cannot be recovered.",
                        format_bytes_human(*total_bytes)
                    )
                } else {
                    format!(
                        "Move {count} selected item(s) ({}) to Trash?",
                        format_bytes_human(*total_bytes)
                    )
                };
                Some(confirm_dialog(
                    palette,
                    "Confirm Cleanup",
                    body,
                    if *has_permanent {
                        "Delete Selected"
                    } else {
                        "Move to Trash"
                    },
                    *has_permanent,
                    Message::ExecuteQuickClean(selected_indices.clone()),
                    Message::DismissModal,
                ))
            }
            Some(ModalDialog::ConfirmLargeFileTrash { path, size_bytes }) => Some(confirm_dialog(
                palette,
                "Move File to Trash?",
                format!(
                    "{} ({}) will be moved to your Trash.",
                    path.display(),
                    format_bytes_human(*size_bytes)
                ),
                "Move to Trash",
                true,
                Message::ConfirmTrashLargeFile(path.clone()),
                Message::DismissModal,
            )),
            Some(ModalDialog::ConfirmDuplicateTrash {
                targets,
                total_bytes,
            }) => Some(confirm_dialog(
                palette,
                format!("Move {} Duplicate(s) to Trash?", targets.len()),
                format!(
                    "This will move {} selected file(s) to your Trash and free {}.",
                    targets.len(),
                    format_bytes_human(*total_bytes)
                ),
                "Move to Trash",
                true,
                Message::ExecuteDuplicateTrash(targets.clone()),
                Message::DismissModal,
            )),
            Some(ModalDialog::ReviewUpdates {
                fingerprint,
                summary_lines,
                download_bytes,
                has_destructive,
            }) => {
                let mut content = column![
                    text("Review Update Plan").size(18).color(palette.text),
                    text(format!(
                        "Download size: {}. Existing configuration files are kept.",
                        format_bytes_human(*download_bytes)
                    ))
                    .size(13)
                    .color(palette.text_secondary),
                    container(
                        scrollable(text(summary_lines).size(12).color(palette.text))
                            .height(Length::Fixed(220.0))
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(move |_| theme::well_style(palette)),
                ]
                .spacing(12);

                if *has_destructive {
                    content = content.push(
                        iced::widget::checkbox(
                            "I understand this plan removes or downgrades packages",
                            self.package_workflow.destructive_acknowledged,
                        )
                        .on_toggle(Message::ToggleDestructiveUpdateAck)
                        .style(theme::checkbox_style(palette)),
                    );
                }

                let mut apply_btn = button(text("Install Updates").size(13))
                    .padding([9, 16])
                    .style(theme::primary_button(palette));
                if self.package_workflow.can_apply_pending_review() {
                    apply_btn = apply_btn
                        .on_press(Message::ApprovePendingPackageReview(fingerprint.clone()));
                }

                content = content.push(
                    row![
                        button(text("Cancel").size(13))
                            .padding([9, 16])
                            .style(theme::secondary_button(palette))
                            .on_press(Message::CancelActivePackageOperation),
                        apply_btn,
                    ]
                    .spacing(10),
                );

                Some(
                    container(content)
                        .padding(22)
                        .width(Length::Fixed(540.0))
                        .style(move |_| theme::card_style(palette))
                        .into(),
                )
            }
            Some(ModalDialog::RecoveryManager) => {
                let mut content = column![
                    text("Recover Cleaned Files").size(18).color(palette.text),
                    text("Restore recently quarantined files back to their original folder.")
                        .size(13)
                        .color(palette.text_secondary),
                ]
                .spacing(12);
                if self.recovery_loading {
                    content = content.push(
                        text("Loading recoverable files...")
                            .size(13)
                            .color(palette.text_secondary),
                    );
                } else if let Some(err) = &self.recovery_error {
                    content = content.push(text(err).size(13).color(palette.danger));
                } else if self.recovery_items.is_empty() {
                    content = content.push(
                        text("No quarantined files are waiting to be restored.")
                            .size(13)
                            .color(palette.text_secondary),
                    );
                } else {
                    let mut list = column![].spacing(8);
                    for item in &self.recovery_items {
                        list = list.push(
                            row![
                                column![
                                    text(&item.basename).size(13).color(palette.text),
                                    text(&item.parent_path)
                                        .size(11)
                                        .color(palette.text_secondary),
                                ]
                                .width(Length::Fill),
                                button(text("Restore").size(12))
                                    .padding([6, 12])
                                    .style(theme::secondary_button(palette))
                                    .on_press(Message::RestoreRecoveryItem(item.clone())),
                            ]
                            .align_y(Alignment::Center)
                            .spacing(10),
                        );
                    }
                    content = content.push(scrollable(list).height(Length::Fixed(220.0)));
                }
                content = content.push(
                    button(text("Close").size(13))
                        .padding([8, 16])
                        .style(theme::secondary_button(palette))
                        .on_press(Message::DismissModal),
                );
                Some(
                    container(content)
                        .padding(22)
                        .width(Length::Fixed(500.0))
                        .style(move |_| theme::card_style(palette))
                        .into(),
                )
            }
            Some(ModalDialog::ReportPreview) => {
                let mut content = column![
                    text("Diagnostic Report").size(18).color(palette.text),
                    text("Sensitive usernames, hostnames, and IP addresses are hidden automatically. Review before sharing.")
                        .size(13)
                        .color(palette.text_secondary),
                ]
                .spacing(12);

                if self.report_loading {
                    content = content.push(
                        text("Preparing redacted report...")
                            .size(13)
                            .color(palette.text_secondary),
                    );
                } else if let Some(err) = &self.report_error {
                    content = content.push(text(err).size(13).color(palette.danger));
                } else if let Some(report) = &self.report_text {
                    content = content.push(
                        container(
                            scrollable(text(report).size(12).color(palette.text))
                                .height(Length::Fixed(240.0)),
                        )
                        .padding(12)
                        .width(Length::Fill)
                        .style(move |_| theme::well_style(palette)),
                    );
                    content = content.push(
                        iced::widget::text_input("Save path...", &self.report_save_path)
                            .on_input(Message::ReportSavePathChanged)
                            .padding([8, 12])
                            .style(theme::input_style(palette)),
                    );
                    if let Some(status) = &self.report_status {
                        content = content.push(text(status).size(12).color(palette.success));
                    }
                    content = content.push(
                        row![
                            button(text("Copy Report").size(13))
                                .padding([8, 14])
                                .style(theme::secondary_button(palette))
                                .on_press(Message::CopyToClipboard(report.clone())),
                            button(text("Save to File").size(13))
                                .padding([8, 14])
                                .style(theme::primary_button(palette))
                                .on_press(Message::SaveReportToPortalOrPath),
                        ]
                        .spacing(10),
                    );
                }
                content = content.push(
                    button(text("Close").size(13))
                        .padding([8, 14])
                        .style(theme::ghost_button(palette))
                        .on_press(Message::DismissModal),
                );
                Some(
                    container(content)
                        .padding(22)
                        .width(Length::Fixed(560.0))
                        .style(move |_| theme::card_style(palette))
                        .into(),
                )
            }
            Some(ModalDialog::ConfirmClearHistory) => Some(confirm_dialog(
                palette,
                "Clear Maintenance History?",
                "This removes all saved cleanup and update logs. Your preferences stay unchanged.",
                "Clear History",
                true,
                Message::ConfirmClearHistory,
                Message::DismissModal,
            )),
            Some(ModalDialog::ConfirmResetAllData) => Some(confirm_dialog(
                palette,
                "Reset All Preferences & History?",
                "This clears your saved history and resets all Maintainer preferences to their defaults.",
                "Reset Everything",
                true,
                Message::ConfirmResetAllData,
                Message::DismissModal,
            )),
        }
    }

    fn poll_background_runtime(&mut self) {
        if self.runtime.db_loading
            && let Some(theme) = self.runtime.poll_database_initialization()
        {
            self.settings = SettingsState::from_snapshot(self.runtime.settings.clone());
            self.settings.snapshot.theme = theme;
        }
        if let Some(write) = self.runtime.poll_settings_writes()
            && let Err(err) = write.result
        {
            self.toast = Some(Toast {
                tone: PillTone::Danger,
                message: err,
            });
        }
    }

    fn trigger_monitor_sample(&mut self) -> Task<Message> {
        if self.monitor_in_flight {
            return Task::none();
        }
        self.monitor_in_flight = true;
        let scope = crate::monitoring::sample_scope_for(
            self.shell.active_page,
            self.shell.activity_tab,
            self.shell.window_visible,
        );
        let collector = self.collector.clone();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let mut guard = collector
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                guard.collect_scoped(scope)
            }),
            |res| match res {
                Ok(snap) => Message::MonitorSnapshotReady(Arc::new(snap)),
                Err(_) => Message::Noop,
            },
        )
    }

    fn update_monitor_scope(&self) {
        let scope = crate::monitoring::sample_scope_for(
            self.shell.active_page,
            self.shell.activity_tab,
            self.shell.window_visible,
        );
        self.monitor_scope_bits
            .store(scope.bits(), Ordering::Relaxed);
    }

    fn maybe_trim_startup_heap(&mut self) {
        if self.startup_trim_stage == 0 && self.device_info_loaded && !self.monitor_in_flight {
            self.startup_trim_stage = 1;
            trim_glibc_heap();
        } else if self.startup_trim_stage == 1 && self.monitor_sample_count >= 4 {
            self.startup_trim_stage = 2;
            trim_glibc_heap();
        }
    }

    fn sync_sparkline_caches(&mut self) {
        let overview = &self.runtime.monitoring.overview;
        if self.shell.active_page == Page::Home {
            self.overview_sparkline.sync_series(
                overview.cpu_available.then(|| overview.cpu_ring.samples()),
                overview
                    .memory_available
                    .then(|| overview.memory_ring.samples()),
            );
        }
        if self.shell.active_page == Page::Activity
            && self.shell.activity_tab == ActivityTab::System
        {
            self.cpu_sparkline.sync(overview.cpu_ring.samples());
            self.mem_sparkline.sync(overview.memory_ring.samples());
        }

        if self.shell.active_page != Page::Activity
            || self.shell.activity_tab != ActivityTab::Network
        {
            return;
        }

        let active_names: HashSet<String> = self
            .runtime
            .monitoring
            .network_vm
            .interfaces
            .iter()
            .map(|i| i.interface.clone())
            .collect();
        self.net_rx_sparklines
            .retain(|name, _| active_names.contains(name));
        self.net_tx_sparklines
            .retain(|name, _| active_names.contains(name));

        for (idx, iface) in self
            .runtime
            .monitoring
            .network_vm
            .interfaces
            .iter()
            .enumerate()
        {
            if let Some(rx_ring) = self.runtime.monitoring.network_vm.rx_rings.get(idx) {
                let peak = rx_ring.samples().iter().copied().fold(1024.0_f64, f64::max);
                let state = self
                    .net_rx_sparklines
                    .entry(iface.interface.clone())
                    .or_insert_with(|| SparklineState::new(0.0, peak));
                state.set_max_value(peak);
                state.sync(rx_ring.samples());
            }
            if let Some(tx_ring) = self.runtime.monitoring.network_vm.tx_rings.get(idx) {
                let peak = tx_ring.samples().iter().copied().fold(1024.0_f64, f64::max);
                let state = self
                    .net_tx_sparklines
                    .entry(iface.interface.clone())
                    .or_insert_with(|| SparklineState::new(0.0, peak));
                state.set_max_value(peak);
                state.sync(tx_ring.samples());
            }
        }
    }

    fn trigger_connection_refresh(&mut self) -> Task<Message> {
        if self.connection_loading {
            return Task::none();
        }
        self.connection_loading = true;
        let (_tok, fut) = crate::dispatch::dispatch_local_action(&self.runtime.executor, || {
            Ok(read_connection_details())
        });
        Task::perform(fut, Message::ConnectionDetailsLoaded)
    }

    fn trigger_hardware_load(&mut self) -> Task<Message> {
        self.hardware_loading = true;
        self.hardware_error = None;
        let fut = crate::dispatch::dispatch_hardware_collection(&self.runtime.executor, || {
            Ok(maintainer_core::hardware::read_hardware_snapshot())
        });
        Task::perform(fut, Message::HardwareInfoLoaded)
    }

    fn recompute_cleanup_selection(&mut self) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        let mut has_permanent = false;
        if let Some(plan) = &self.cleanup_plan {
            for &idx in &self.cleanup_selected {
                if let Some(item) = plan.items.get(idx) {
                    count += 1;
                    bytes = bytes.saturating_add(item.size_bytes);
                    if item.reversibility == maintainer_core::cleanup::Reversibility::PermanentOnly
                    {
                        has_permanent = true;
                    }
                }
            }
        }
        self.cleanup.reduce(CleanupIntent::SelectionChanged {
            selected_count: count,
            selected_bytes: bytes,
            has_permanent,
        });
    }

    fn start_package_tx(
        &mut self,
        request: Option<(String, Vec<String>)>,
        reconcile: Option<String>,
    ) {
        if self.package_workflow.active {
            return;
        }
        self.package_workflow.start_pending();
        let (ctrl_tx, evt_rx) = spawn_package_transaction(request, reconcile);
        self.package_control = Some(ctrl_tx);
        self.package_events = Some(Arc::new(tokio::sync::Mutex::new(evt_rx)));
    }

    fn persist_settings(&mut self) {
        let s = &self.settings.snapshot;
        let core_settings = Settings {
            theme: match s.theme {
                crate::state::Theme::System => maintainer_core::settings::ThemePreference::System,
                crate::state::Theme::Light => maintainer_core::settings::ThemePreference::Light,
                crate::state::Theme::Dark => maintainer_core::settings::ThemePreference::Dark,
            },
            refresh_interval_secs: s.refresh_interval_secs,
            hidden_interval_secs: s.hidden_interval_secs,
            large_file_threshold_bytes: s.large_file_threshold_bytes,
            scan_exclusions: s.scan_exclusions.clone(),
        };
        if let Err(err) = self.runtime.save_settings(core_settings) {
            self.toast = Some(Toast {
                tone: PillTone::Warning,
                message: err,
            });
        }
        self.settings.dirty = false;
    }

    fn load_history_task(&self) -> Task<Message> {
        let Some(db) = self.runtime.db.clone() else {
            return Task::none();
        };
        let (_tok, fut) =
            crate::dispatch::dispatch_local_action(&self.runtime.executor, move || {
                SqliteHistoryRepository::new(&db)
                    .recent(30)
                    .map_err(|e| e.to_string())
            });
        Task::perform(fut, |res| Message::HistoryLoaded(res.unwrap_or_default()))
    }
}

fn instrument_meter(
    palette: AppPalette,
    name: &'static str,
    glyph: Icon,
    value: Option<f64>,
    color: iced::Color,
) -> Element<'static, Message> {
    let percent = value
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 100.0));
    let label = percent.map_or_else(|| "Unavailable".into(), |value| format!("{value:.0}%"));
    let mut meter = column![
        row![
            icon(glyph, color),
            text(name).size(12).color(palette.text_secondary),
            horizontal_space(),
            text(label)
                .size(12)
                .font(theme::HEADING)
                .color(palette.text),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    ]
    .spacing(6);
    if let Some(percent) = percent {
        let mut segments = row![].spacing(3).width(Length::Fill);
        for idx in 0..10 {
            let fill = (percent as f32 / 10.0 - idx as f32).clamp(0.0, 1.0);
            segments = segments.push(
                progress_bar(0.0..=1.0, fill)
                    .width(Length::FillPortion(1))
                    .height(5)
                    .style(theme::progress_style(palette, color)),
            );
        }
        meter = meter.push(segments);
    }
    meter.into()
}

fn monitor_stream(
    interval: Duration,
    collector: Arc<Mutex<SystemCollector>>,
    scope_bits: Arc<AtomicU8>,
) -> impl iced::futures::Stream<Item = Message> {
    iced::futures::stream::unfold(
        (interval, collector, scope_bits),
        |(interval, collector, scope_bits)| async move {
            tokio::time::sleep(interval).await;
            let scope = SampleScope::from_bits_truncate(scope_bits.load(Ordering::Relaxed));
            let c = Arc::clone(&collector);
            let msg = match tokio::task::spawn_blocking(move || {
                let mut guard = c.lock().unwrap_or_else(|poison| poison.into_inner());
                guard.collect_scoped(scope)
            })
            .await
            {
                Ok(snap) => Message::MonitorSnapshotReady(Arc::new(snap)),
                Err(_) => Message::Noop,
            };
            Some((msg, (interval, collector, scope_bits)))
        },
    )
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_glibc_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: libc::size_t) -> libc::c_int;
    }
    // SAFETY: malloc_trim(0) returns freed heap pages to the kernel with no pointers.
    unsafe {
        let _ = malloc_trim(0);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn trim_glibc_heap() {}

fn capability_to_result(cap: crate::helper_client::HelperResult) -> Result<String, String> {
    match cap {
        maintainer_core::capability::Capability::Available(resp) => Ok(resp.message),
        maintainer_core::capability::Capability::Unavailable(r) => Err(r.message),
        maintainer_core::capability::Capability::PermissionRequired(r) => Err(r.explanation),
    }
}
