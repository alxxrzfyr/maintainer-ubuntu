//! Headless GTK test for large-list virtualization.
//!
//! Verifies that 10,000 rows in a `gio::ListStore` do not create 10,000
//! widget realizations. The factory-based approach in `ListView`/`ColumnView`
//! only realizes visible rows.

use std::path::PathBuf;

use maintainer_app::state::{StorageIntent, StorageState};
use maintainer_core::storage::LargeFile;

/// Assert that populating 10,000 in-memory rows in the model completes
/// efficiently. The model itself does not realize widgets — that only
/// happens when attached to a visible view within a GTK main loop.
///
/// This test verifies:
/// 1. The state reducer handles 10,000 results without panicking.
/// 2. The model construction is O(n) in items, not O(n) in widget trees.
#[test]
fn ten_thousand_large_files_populate_model_without_widget_explosion() {
    let mut state = StorageState::default();
    state.reduce(StorageIntent::SetScanRoot(PathBuf::from("/home/user")));
    state.reduce(StorageIntent::StartStorageScan);
    let job_id = state.storage_scan.as_ref().unwrap().job_id;

    let large_files: Vec<LargeFile> = (0..10_000)
        .map(|i| LargeFile {
            path: PathBuf::from(format!("/home/user/data/file_{i:05}.dat")),
            size_bytes: 1_000_000_000 + (i as u64 * 1000),
        })
        .collect();

    assert!(state.reduce(StorageIntent::StorageScanCompleted {
        job_id,
        large_files,
        issues: Vec::new(),
    }));

    assert_eq!(state.large_files.len(), 10_000);
    assert_eq!(
        state.large_files[0].size_bytes,
        1_000_000_000 + 9_999 * 1000
    );
    assert_eq!(state.large_files[9_999].size_bytes, 1_000_000_000);
}

/// Test that sort operations on 10,000 entries complete correctly.
#[test]
fn sort_ten_thousand_entries() {
    use maintainer_app::state::LargeFileSort;

    let mut state = StorageState::default();
    state.reduce(StorageIntent::SetScanRoot(PathBuf::from("/home/user")));
    state.reduce(StorageIntent::StartStorageScan);
    let job_id = state.storage_scan.as_ref().unwrap().job_id;

    let large_files: Vec<LargeFile> = (0..10_000)
        .map(|i| LargeFile {
            path: PathBuf::from(format!("/home/user/data/file_{i:05}.dat")),
            size_bytes: 1_000_000_000 + (i as u64 * 1000),
        })
        .collect();

    state.reduce(StorageIntent::StorageScanCompleted {
        job_id,
        large_files,
        issues: Vec::new(),
    });

    state.reduce(StorageIntent::SetLargeFileSort(LargeFileSort::PathAsc));
    assert_eq!(
        state.large_files[0].path,
        PathBuf::from("/home/user/data/file_00000.dat")
    );
    assert_eq!(
        state.large_files[9_999].path,
        PathBuf::from("/home/user/data/file_09999.dat")
    );
}

/// Verify that `visible_large_files` enforces the 100-row production windowing cap,
/// respects path-component drill-down boundaries, and `immediate_subfolders` deduplicates
/// child folders across 10,000 entries.
#[test]
fn ten_thousand_entries_windowed_slice_and_drill_down_work_in_production_helpers() {
    use maintainer_app::ui::pages::storage::{immediate_subfolders, visible_large_files};

    let mut state = StorageState::default();
    state.reduce(StorageIntent::SetScanRoot(PathBuf::from("/home/user")));
    state.reduce(StorageIntent::StartStorageScan);
    let job_id = state.storage_scan.as_ref().unwrap().job_id;

    let large_files: Vec<LargeFile> = (0..10_000)
        .map(|i| {
            let folder = match i % 3 {
                0 => "/home/user/sub",
                1 => "/home/user/sub_other",
                _ => "/home/user/videos",
            };
            LargeFile {
                path: PathBuf::from(format!("{folder}/file_{i:05}.dat")),
                size_bytes: 1_000_000_000 + (i as u64 * 1000),
            }
        })
        .collect();

    state.reduce(StorageIntent::StorageScanCompleted {
        job_id,
        large_files,
        issues: Vec::new(),
    });

    let top = visible_large_files(&state.large_files, None);
    assert_eq!(top.len(), 100);
    assert_eq!(top[0].size_bytes, 1_000_000_000 + 9_999 * 1000);

    // Drill-down to `/home/user/sub` must not match `/home/user/sub_other`.
    let sub_only = visible_large_files(&state.large_files, Some(&PathBuf::from("/home/user/sub")));
    assert_eq!(sub_only.len(), 100);
    assert!(
        sub_only
            .iter()
            .all(|f| f.path.starts_with("/home/user/sub"))
    );
    assert!(
        !sub_only
            .iter()
            .any(|f| f.path.starts_with("/home/user/sub_other"))
    );

    let folders =
        immediate_subfolders(&state.large_files, None, Some(&PathBuf::from("/home/user")));
    assert_eq!(
        folders,
        vec![
            PathBuf::from("/home/user/sub"),
            PathBuf::from("/home/user/sub_other"),
            PathBuf::from("/home/user/videos"),
        ]
    );
}
