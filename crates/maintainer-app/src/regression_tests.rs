//! Behavioral regression tests for the `iced` application layer.
//!
//! Every test exercises real state transitions, filesystem operations, caching
//! invariants, or UI rendering rather than tautological assertions.

use std::collections::VecDeque;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use maintainer_core::capability::Capability;
use maintainer_core::jobs::{CancellationToken, NullProgress};
use maintainer_core::metrics::{
    CpuSnapshot, DiskSnapshot, MemorySnapshot, NetworkSnapshot, ProcessIdentity, ProcessSnapshot,
    SampleScope, SystemSnapshot,
};
use maintainer_core::storage::{DuplicateScanner, ScanPolicy, StorageScanner};
use maintainer_core::updates::{
    HoldState, UpdateBackend, UpdateCandidate, UpdateClassification, UpdateIntent, UpdatePlan,
};

use crate::dispatch::{
    DuplicateScanJobResult, DuplicateTrashOutcome, SmartRefreshOutcome, StorageScanResult,
    UpdatesCheckOutcome, update_selection_reviewed,
};
use crate::monitoring::{MonitoringMessage, MonitoringState, ProcessSort, sample_scope_for};
use crate::state::{ActivityTab, HealthTab, Page, ScanJobId, SelectionMode, StorageSubPage, Theme};
use crate::ui::components::sparkline::SparklineState;
use crate::ui::pages::health::truncate_chars;
use crate::ui::theme::{DARK_PALETTE, LIGHT_PALETTE, contrast_ratio};
use crate::ui::{MaintainerApp, Message, ModalDialog};

fn make_snapshot(
    cpu_pct: f64,
    disks: Vec<DiskSnapshot>,
    network: Vec<NetworkSnapshot>,
    processes: Vec<ProcessSnapshot>,
) -> SystemSnapshot {
    SystemSnapshot {
        cpu: Capability::Available(CpuSnapshot {
            total_percent: cpu_pct,
            per_core_percent: vec![cpu_pct],
        }),
        memory: Capability::Available(MemorySnapshot {
            total_bytes: 16_000_000_000,
            available_bytes: 8_000_000_000,
            used_bytes: 8_000_000_000,
            buffers_bytes: 0,
            cached_bytes: 0,
            swap_total_bytes: 0,
            swap_free_bytes: 0,
            swap_used_bytes: 0,
        }),
        disks: Capability::Available(disks),
        network: Capability::Available(network),
        temperatures: Capability::Available(vec![]),
        processes: Some(Capability::Available(processes)),
    }
}

#[test]
fn theme_palettes_meet_wcag_aa_contrast() {
    for p in [LIGHT_PALETTE, DARK_PALETTE] {
        assert!(contrast_ratio(p.text, p.card) >= 4.5);
        assert!(contrast_ratio(p.text, p.canvas) >= 4.5);
        assert!(contrast_ratio(p.text_secondary, p.card) >= 4.5);
        assert!(contrast_ratio(p.accent, p.card) >= 4.5);
        assert!(contrast_ratio(p.on_accent, p.accent) >= 4.5);
        assert!(contrast_ratio(p.success, p.card) >= 4.5);
        assert!(contrast_ratio(p.warning, p.card) >= 4.5);
        assert!(contrast_ratio(p.danger, p.card) >= 4.5);
    }
}

#[test]
fn sparkline_quantization_skips_redundant_cache_invalidation() {
    let mut state = SparklineState::new(0.0, 100.0);
    let mut ring = VecDeque::new();
    ring.push_back(25.001);
    ring.push_back(50.002);
    assert!(state.sync(&ring));
    assert_eq!(state.invalidation_count(), 1);
    assert_eq!(state.cached_len(), 2);

    // Sub-pixel jitter must quantize identically and NOT clear the GPU geometry cache.
    let mut ring2 = VecDeque::new();
    ring2.push_back(25.004);
    ring2.push_back(50.003);
    assert!(!state.sync(&ring2));
    assert_eq!(state.invalidation_count(), 1);

    // Real data change must invalidate the cache.
    let mut ring3 = VecDeque::new();
    ring3.push_back(25.0);
    ring3.push_back(60.0);
    assert!(state.sync(&ring3));
    assert_eq!(state.invalidation_count(), 2);
}

#[test]
fn sample_scope_omits_processes_and_idle_metrics_when_not_needed() {
    let home = sample_scope_for(Page::Home, ActivityTab::System, true);
    assert!(!home.contains(SampleScope::PROCESSES));
    assert!(home.contains(SampleScope::CPU));

    let procs = sample_scope_for(Page::Activity, ActivityTab::Processes, true);
    assert!(procs.contains(SampleScope::PROCESSES));
    assert!(!procs.contains(SampleScope::NETWORK));

    let hidden = sample_scope_for(Page::Activity, ActivityTab::Processes, false);
    assert!(!hidden.contains(SampleScope::PROCESSES));
    assert!(!hidden.contains(SampleScope::CPU));
    assert!(hidden.contains(SampleScope::DISKS));
    assert!(hidden.contains(SampleScope::TEMPERATURES));
}

#[test]
fn monitoring_uses_real_fs_type_excludes_loopback_and_sorts_live_cpu() {
    let mut state = MonitoringState::default();
    let snap = make_snapshot(
        35.0,
        vec![DiskSnapshot {
            device: "nvme0n1p2".into(),
            mount_point: "/".into(),
            fs_type: "btrfs".into(),
            total_bytes: 500_000_000_000,
            used_bytes: 100_000_000_000,
            available_bytes: 400_000_000_000,
            read_bytes_per_sec: None,
            write_bytes_per_sec: None,
        }],
        vec![
            NetworkSnapshot {
                interface: "lo".into(),
                is_loopback: true,
                rx_bytes: 1000,
                tx_bytes: 1000,
                rx_packets: 10,
                tx_packets: 10,
                rx_errors: 0,
                tx_errors: 0,
                rx_bytes_per_sec: Some(9_000_000.0),
                tx_bytes_per_sec: Some(9_000_000.0),
            },
            NetworkSnapshot {
                interface: "wlan0".into(),
                is_loopback: false,
                rx_bytes: 500,
                tx_bytes: 200,
                rx_packets: 5,
                tx_packets: 2,
                rx_errors: 0,
                tx_errors: 0,
                rx_bytes_per_sec: Some(2_000.0),
                tx_bytes_per_sec: Some(1_000.0),
            },
        ],
        vec![
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 10,
                    start_time_ticks: 1,
                },
                name: "old-idle".into(),
                state: 'S',
                ppid: 1,
                uid: 1000,
                rss_bytes: 1_000_000,
                utime_ticks: 50_000,
                stime_ticks: 10_000,
                cpu_percent: Some(0.2),
                num_threads: 1,
            },
            ProcessSnapshot {
                identity: ProcessIdentity {
                    pid: 20,
                    start_time_ticks: 9,
                },
                name: "active-worker".into(),
                state: 'R',
                ppid: 1,
                uid: 1000,
                rss_bytes: 1_000_000,
                utime_ticks: 100,
                stime_ticks: 50,
                cpu_percent: Some(48.5),
                num_threads: 2,
            },
        ],
    );

    state.reduce(MonitoringMessage::SnapshotReady(Box::new(snap)));
    assert_eq!(state.overview.root_fs_type.as_deref(), Some("btrfs"));
    assert_eq!(state.network_vm.total_rx_rate, 2_000.0);
    assert_eq!(state.network_vm.total_tx_rate, 1_000.0);
    assert_eq!(state.processes_vm.sort, ProcessSort::Cpu);
    assert_eq!(state.processes_vm.processes[0].name, "active-worker");
}

#[tokio::test]
async fn duplicate_scan_to_user_trash_and_ui_reconciliation_end_to_end() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("maintainer-e2e-dup-{nonce}"));
    let home_dir = base.join("home");
    let scan_dir = home_dir.join("files");
    fs::create_dir_all(&scan_dir).unwrap();

    let older = scan_dir.join("older_copy.bin");
    let newer = scan_dir.join("newer_copy.bin");
    let payload = vec![0x5Au8; 16_384];
    fs::write(&older, &payload).unwrap();
    // Sleep briefly so mtime ordering between older and newer is deterministic.
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&newer, &payload).unwrap();

    let mut policy = ScanPolicy::with_roots(vec![scan_dir.clone()]);
    policy.large_file_threshold_bytes = u64::MAX;
    let token = CancellationToken::new();
    let scan = StorageScanner::new(&policy, &token, &NullProgress)
        .with_duplicate_candidates()
        .run()
        .unwrap();
    let dup = DuplicateScanner::new(&token, &NullProgress)
        .scan(scan.duplicate_candidates)
        .unwrap();
    assert_eq!(dup.groups.len(), 1);
    assert_eq!(dup.groups[0].files.len(), 2);

    let (mut app, _task) = MaintainerApp::new();
    let _ = app.update(Message::StorageRootChanged(scan_dir.display().to_string()));
    let _ = app.update(Message::StartDuplicateScan);
    let job_id = app.storage.duplicate_scan.as_ref().unwrap().job_id;
    let _ = app.update(Message::DuplicateScanFinished(
        DuplicateScanJobResult::Completed {
            job_id,
            groups: dup.groups,
            issues: Vec::new(),
        },
    ));
    assert_eq!(app.storage.duplicate_groups.len(), 1);

    let _ = app.update(Message::SelectNewerDuplicates);
    let _ = app.update(Message::RequestConfirmDuplicateTrash);
    let Some(ModalDialog::ConfirmDuplicateTrash { targets, .. }) = app.modal.clone() else {
        panic!("expected ConfirmDuplicateTrash modal");
    };
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].0, newer);

    // Execute real Trash move into isolated temp home Trash.
    let (path, identity, size_bytes) = targets.into_iter().next().unwrap();
    maintainer_core::cleanup::move_to_user_trash(&path, identity, &home_dir).unwrap();
    assert!(older.exists(), "oldest copy must remain untouched");
    assert!(!newer.exists(), "newer copy must be moved to Trash");
    assert!(
        home_dir
            .join(".local/share/Trash/info/newer_copy.bin.trashinfo")
            .is_file()
    );

    let _ = app.update(Message::DuplicateTrashFinished(DuplicateTrashOutcome {
        trashed_paths: vec![path],
        freed_bytes: size_bytes,
        failures: Vec::new(),
    }));
    assert!(app.storage.duplicate_groups.is_empty());
    assert!(app.storage.duplicate_selections.is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn updates_security_filter_requires_replan_before_install() {
    let (mut app, _task) = MaintainerApp::new();
    let plan = UpdatePlan {
        intent: UpdateIntent::FullUpgrade,
        plan_id: "p1".into(),
        created_at: UNIX_EPOCH,
        candidates: vec![
            UpdateCandidate {
                architecture: Some("amd64".into()),
                name: "openssl".into(),
                installed_version: Some("3.0.1".into()),
                available_version: "3.0.2".into(),
                classification: UpdateClassification::Security,
                download_bytes: Some(1_000_000),
                hold_state: HoldState::None,
                backend: UpdateBackend::Apt,
                is_new: false,
                is_kernel: false,
                is_application: false,
            },
            UpdateCandidate {
                architecture: Some("amd64".into()),
                name: "vim".into(),
                installed_version: Some("9.0".into()),
                available_version: "9.1".into(),
                classification: UpdateClassification::Standard,
                download_bytes: Some(2_000_000),
                hold_state: HoldState::None,
                backend: UpdateBackend::Apt,
                is_new: false,
                is_kernel: false,
                is_application: false,
            },
        ],
        removals: Vec::new(),
        held: Vec::new(),
        total_download_bytes: Some(3_000_000),
        content_hash: "h".into(),
        reboot_required: false,
    };

    let _ = app.update(Message::UpdatesCheckFinished(
        UpdatesCheckOutcome::Available {
            summary: "2 updates".into(),
            security_count: 1,
            total_count: 2,
            plan,
        },
    ));
    assert!(app.updates_replanned);
    assert!(update_selection_reviewed(
        app.updates_mode,
        app.updates_replanned,
        &app.updates_selected,
        app.updates_plan.as_ref().unwrap(),
    ));

    let _ = app.update(Message::UpdatesFilterChanged(SelectionMode::SecurityOnly));
    assert_eq!(app.updates_selected.len(), 1);
    assert!(app.updates_selected.contains("openssl:amd64"));
    assert!(!app.updates_replanned);
    assert!(!update_selection_reviewed(
        app.updates_mode,
        app.updates_replanned,
        &app.updates_selected,
        app.updates_plan.as_ref().unwrap(),
    ));
}

#[tokio::test]
async fn health_stays_unscanned_on_smart_refresh_and_truncates_utf8_safely() {
    let (mut app, _task) = MaintainerApp::new();
    assert!(!app.health_scanned);

    let _ = app.update(Message::DriveHealthFinished(SmartRefreshOutcome::Loaded(
        Vec::new(),
    )));
    assert!(
        !app.health_scanned,
        "Refreshing drives must never mark System Health as scanned"
    );

    let multi_byte = "é".repeat(200);
    let truncated = truncate_chars(&multi_byte, 180);
    assert!(truncated.ends_with("..."));
    assert_eq!(truncated.chars().count(), 183);
}

#[tokio::test]
async fn storage_failure_error_persists_and_theme_sync_respects_preference() {
    let (mut app, _task) = MaintainerApp::new();

    // Scan failure must persist on storage_error rather than being cleared.
    let _ = app.update(Message::LargeFileScanFinished(StorageScanResult::Failed {
        job_id: ScanJobId(1),
        message: "Permission denied on root".into(),
    }));
    assert_eq!(
        app.storage_error.as_deref(),
        Some("Permission denied on root")
    );

    // Theme::System follows portal dark-mode updates; explicit Light/Dark do not.
    let _ = app.update(Message::SetTheme(Theme::System));
    let _ = app.update(Message::SystemDarkDetected(Some(true)));
    assert!(app.is_dark());
    let _ = app.update(Message::SystemDarkDetected(Some(false)));
    assert!(!app.is_dark());

    let _ = app.update(Message::SetTheme(Theme::Dark));
    let _ = app.update(Message::SystemDarkDetected(Some(false)));
    assert!(app.is_dark());
}

#[tokio::test]
async fn all_pages_subtabs_and_modals_render_without_panicking() {
    let (mut app, _task) = MaintainerApp::new();

    for &page in Page::ALL {
        let _ = app.update(Message::Navigate(page));
        let _ = app.view();
    }
    for &tab in ActivityTab::ALL {
        let _ = app.update(Message::Navigate(Page::Activity));
        let _ = app.update(Message::SelectActivityTab(tab));
        let _ = app.view();
    }
    for sub in [
        StorageSubPage::Overview,
        StorageSubPage::LargeFiles,
        StorageSubPage::Duplicates,
    ] {
        let _ = app.update(Message::Navigate(Page::Storage));
        let _ = app.update(Message::SelectStorageTab(sub));
        let _ = app.view();
    }
    for &tab in HealthTab::ALL {
        let _ = app.update(Message::Navigate(Page::Health));
        let _ = app.update(Message::SelectHealthTab(tab));
        let _ = app.view();
    }

    let _ = app.update(Message::RequestClearHistory);
    let _ = app.view();
    let _ = app.update(Message::DismissModal);
}

#[tokio::test]
async fn duplicate_trash_surfaces_trash_unavailable_as_failure_and_preserves_ui_state() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("maintainer-dup-fail-{nonce}"));
    fs::create_dir_all(&base).unwrap();
    let target = base.join("keep_me.bin");
    fs::write(&target, b"important").unwrap();

    let executor = std::sync::Arc::new(maintainer_core::jobs::JobExecutor::new(1).unwrap());
    let wrong_id = maintainer_core::storage::mounts::DeviceInode {
        device: 0,
        inode: 0,
    };
    let outcome =
        crate::dispatch::dispatch_duplicate_trash(&executor, vec![(target.clone(), wrong_id, 9)])
            .await;
    assert!(outcome.trashed_paths.is_empty());
    assert_eq!(outcome.freed_bytes, 0);
    assert_eq!(outcome.failures.len(), 1);
    assert!(target.exists());

    let (mut app, _task) = MaintainerApp::new();
    let _ = app.update(Message::DuplicateTrashFinished(outcome));
    assert!(app.toast.as_ref().is_some_and(|t| {
        t.tone == crate::ui::components::pill::PillTone::Danger
            && t.message.contains("Could not move file to Trash")
    }));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn storage_scan_resets_drill_down_and_drill_up_stays_within_scan_root() {
    let mut storage = crate::state::StorageState::default();
    let root = std::path::PathBuf::from("/tmp/scan-root");
    let sub = root.join("nested/deep");
    storage.reduce(crate::state::StorageIntent::SetScanRoot(root.clone()));
    storage.reduce(crate::state::StorageIntent::DrillDown(sub));
    assert!(storage.reduce(crate::state::StorageIntent::DrillUp));
    assert_eq!(storage.drill_down_path, Some(root.join("nested")));
    assert!(storage.reduce(crate::state::StorageIntent::DrillUp));
    assert_eq!(storage.drill_down_path, Some(root.clone()));
    // Drilling up from scan_root clears drill_down_path to None rather than escaping above root.
    assert!(storage.reduce(crate::state::StorageIntent::DrillUp));
    assert_eq!(storage.drill_down_path, None);

    storage.reduce(crate::state::StorageIntent::DrillDown(root.join("nested")));
    assert!(storage.reduce(crate::state::StorageIntent::StartStorageScan));
    assert_eq!(storage.drill_down_path, None);
}
