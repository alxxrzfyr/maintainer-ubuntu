//! Confirmed duplicate file detection using staged hashing.
//!
//! Pipeline:
//! 1. Group files by size (different sizes cannot be duplicates).
//! 2. Within each size group, compute partial BLAKE3 (prefix + suffix).
//! 3. Files with matching partial hashes get a full BLAKE3 confirmation.
//! 4. Re-stat before and after full hashing to reject files that changed.
//!
//! The scanner never chooses a file to remove. It produces `DuplicateGroup`
//! values representing confirmed identical content.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime};

use crate::error::MaintainerError;
use crate::jobs::{Cancellation, JobProgress, ProgressSink};
use crate::storage::hash::{
    ContentDigest, HASH_BUFFER_BYTES, PARTIAL_MAX_BYTES, full_hash_expected_with_buf,
    partial_hash_expected_with_buf,
};
use crate::storage::mounts::DeviceInode;

/// Minimum file size to consider for duplicate scanning.
/// Files of zero bytes are trivially identical but not useful duplicates.
const MIN_DUPLICATE_SIZE_BYTES: u64 = 1;

/// Maximum worker threads for full-file confirmation hashing.
const MAX_HASH_WORKERS: usize = 4;

/// Cap retained duplicate group result payload safely under `JobExecutor`'s 16 MiB limit.
const MAX_RETAINED_GROUPS_BYTES: usize = 8 * 1024 * 1024;

/// Throttle progress reports to at most once every 50 ms or 64 size groups.
const PROGRESS_THROTTLE_MS: u128 = 50;
const PROGRESS_GROUP_INTERVAL: usize = 64;

/// A confirmed duplicate file within a group.
#[derive(Debug, Clone)]
pub struct DuplicateFile {
    /// Absolute path to the file.
    pub path: PathBuf,
    /// Device and inode identity.
    pub identity: DeviceInode,
    /// Last modification time at confirmation.
    pub modified: SystemTime,
}

/// A group of files confirmed to have identical content.
#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    /// BLAKE3 digest of the shared content.
    pub digest: ContentDigest,
    /// Size in bytes (all files in the group share this size).
    pub size_bytes: u64,
    /// The files in this group (always >= 2).
    pub files: Vec<DuplicateFile>,
}

/// A recoverable issue encountered during duplicate scanning.
#[derive(Debug, Clone)]
pub struct DuplicateIssue {
    /// Path where the issue occurred.
    pub path: PathBuf,
    /// Description of the issue.
    pub message: String,
}

/// Result of a duplicate scan.
#[derive(Debug)]
pub struct DuplicateScanResult {
    /// Confirmed duplicate groups.
    pub groups: Vec<DuplicateGroup>,
    /// Recoverable issues encountered.
    pub issues: Vec<DuplicateIssue>,
    pub omitted_issues: u64,
    /// Whether the scan was cancelled.
    pub was_cancelled: bool,
    /// Total bytes hashed during the scan.
    pub bytes_hashed: u64,
    /// Total files considered as candidates.
    pub files_considered: u64,
}

impl DuplicateScanResult {
    fn record_issue(&mut self, issue: DuplicateIssue) {
        if self.issues.len() < 1_000 {
            self.issues.push(issue);
        } else {
            self.omitted_issues = self.omitted_issues.saturating_add(1);
        }
    }
}

/// Input candidate for duplicate scanning: a file with its metadata.
#[derive(Debug, Clone)]
pub struct DuplicateCandidate {
    /// Absolute path to the file.
    pub path: PathBuf,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Device and inode identity.
    pub identity: DeviceInode,
    /// Last modification time.
    pub modified: SystemTime,
}

/// A unique inode representative paired with any sibling hardlink candidates.
struct RepGroup {
    rep: DuplicateCandidate,
    siblings: Vec<DuplicateCandidate>,
}

impl RepGroup {
    fn into_duplicate_files(self, out: &mut Vec<DuplicateFile>) {
        out.push(DuplicateFile {
            path: self.rep.path,
            identity: self.rep.identity,
            modified: self.rep.modified,
        });
        for sibling in self.siblings {
            out.push(DuplicateFile {
                path: sibling.path,
                identity: sibling.identity,
                modified: sibling.modified,
            });
        }
    }
}

struct PendingFullItem {
    size: u64,
    bucket_id: usize,
    rep_group: RepGroup,
}

/// Deduplicate candidates by `DeviceInode` within a size group without `HashSet`
/// allocations. Returns `None` if fewer than 2 distinct inodes exist.
fn deduplicate_inodes(mut files: Vec<DuplicateCandidate>) -> Option<Vec<RepGroup>> {
    if files.len() < 2 {
        return None;
    }
    if files.len() == 2 {
        let second = files.pop().expect("len == 2");
        let first = files.pop().expect("len == 2");
        if first.identity == second.identity {
            return None;
        }
        return Some(vec![
            RepGroup {
                rep: first,
                siblings: Vec::new(),
            },
            RepGroup {
                rep: second,
                siblings: Vec::new(),
            },
        ]);
    }

    files.sort_unstable_by_key(|f| (f.identity.device, f.identity.inode));
    let mut reps: Vec<RepGroup> = Vec::with_capacity(files.len());
    for candidate in files {
        if let Some(last) = reps.last_mut()
            && last.rep.identity == candidate.identity
        {
            last.siblings.push(candidate);
            continue;
        }
        reps.push(RepGroup {
            rep: candidate,
            siblings: Vec::new(),
        });
    }
    if reps.len() < 2 { None } else { Some(reps) }
}

/// Scanner that detects duplicate files through staged hashing.
///
/// Processes one size group at a time to bound memory usage.
/// Does not choose files for deletion.
pub struct DuplicateScanner<'a> {
    cancel: &'a dyn Cancellation,
    progress: &'a dyn ProgressSink,
}

impl<'a> DuplicateScanner<'a> {
    /// Create a new scanner with the given cancellation and progress handles.
    pub fn new(cancel: &'a dyn Cancellation, progress: &'a dyn ProgressSink) -> Self {
        Self { cancel, progress }
    }

    /// Run the duplicate detection pipeline on the given candidates.
    ///
    /// # Errors
    ///
    /// Returns `MaintainerError::Cancelled` if cancellation is requested.
    /// Other I/O errors on individual files are recorded as issues.
    pub fn scan(
        &self,
        candidates: Vec<DuplicateCandidate>,
    ) -> crate::error::Result<DuplicateScanResult> {
        let files_considered = candidates.len() as u64;
        let mut result = DuplicateScanResult {
            groups: Vec::new(),
            issues: Vec::new(),
            omitted_issues: 0,
            was_cancelled: false,
            bytes_hashed: 0,
            files_considered,
        };

        if self.cancel.is_cancelled() {
            result.was_cancelled = true;
            return Ok(result);
        }

        // Group by size first so unique-sized files (typically 85-95% of a
        // filesystem) are discarded before checking the working-set budget.
        let size_groups = self.group_by_size(candidates);

        let retained = size_groups
            .iter()
            .flat_map(|(_, files)| files.iter())
            .map(|candidate| {
                std::mem::size_of::<DuplicateCandidate>()
                    .saturating_add(candidate.path.capacity())
                    .saturating_add(64)
            })
            .fold(0usize, usize::saturating_add);
        if retained > 64 * 1024 * 1024 {
            return Err(MaintainerError::invalid_data(
                "duplicate scan",
                "64 MiB working-set budget reached before hashing; results are incomplete",
            ));
        }

        self.progress.report(&JobProgress {
            completed: 0,
            total: Some(size_groups.len() as u64),
            message: "Grouping files by size".into(),
        });

        let total_groups = size_groups.len() as u64;
        let mut partial_scratch = vec![0u8; PARTIAL_MAX_BYTES as usize];
        let mut pending_full: Vec<PendingFullItem> = Vec::new();
        let mut next_bucket_id: usize = 0;
        let mut last_progress = Instant::now();

        for (group_idx, (size, files)) in size_groups.into_iter().enumerate() {
            if self.cancel.is_cancelled() {
                result.was_cancelled = true;
                return Ok(result);
            }

            if group_idx % PROGRESS_GROUP_INTERVAL == 0
                || last_progress.elapsed().as_millis() >= PROGRESS_THROTTLE_MS
            {
                last_progress = Instant::now();
                self.progress.report(&JobProgress {
                    completed: group_idx as u64,
                    total: Some(total_groups),
                    message: format!("Processing size group {size} bytes"),
                });
            }

            let Some(reps) = deduplicate_inodes(files) else {
                continue;
            };

            let mut partial_groups: HashMap<ContentDigest, Vec<RepGroup>> = HashMap::new();
            for rep_group in reps {
                if self.cancel.is_cancelled() {
                    result.was_cancelled = true;
                    return Ok(result);
                }
                match partial_hash_expected_with_buf(
                    &rep_group.rep.path,
                    size,
                    rep_group.rep.identity,
                    self.cancel,
                    &mut partial_scratch,
                ) {
                    Ok(digest) => {
                        partial_groups.entry(digest).or_default().push(rep_group);
                    }
                    Err(MaintainerError::Cancelled) => {
                        result.was_cancelled = true;
                        return Ok(result);
                    }
                    Err(e) => {
                        result.record_issue(DuplicateIssue {
                            path: rep_group.rep.path,
                            message: format!("partial hash failed: {e}"),
                        });
                    }
                }
            }

            for (partial_digest, mut rep_groups) in partial_groups {
                if rep_groups.len() < 2 {
                    continue;
                }
                if size <= PARTIAL_MAX_BYTES {
                    // Partial hash already read the entire file; promote directly.
                    result.bytes_hashed += size.saturating_mul(rep_groups.len() as u64);
                    let mut dup_files = Vec::new();
                    for rg in rep_groups {
                        rg.into_duplicate_files(&mut dup_files);
                    }
                    result.groups.push(DuplicateGroup {
                        digest: partial_digest,
                        size_bytes: size,
                        files: dup_files,
                    });
                } else {
                    let bucket_id = next_bucket_id;
                    next_bucket_id += 1;
                    for rg in rep_groups.drain(..) {
                        pending_full.push(PendingFullItem {
                            size,
                            bucket_id,
                            rep_group: rg,
                        });
                    }
                }
            }
        }

        if !pending_full.is_empty() && !self.cancel.is_cancelled() {
            self.progress.report(&JobProgress {
                completed: 0,
                total: Some(pending_full.len() as u64),
                message: format!(
                    "Confirming {} candidate files with full checksums",
                    pending_full.len()
                ),
            });
            self.full_hash_pending(pending_full, &mut result);
        }

        if self.cancel.is_cancelled() {
            result.was_cancelled = true;
        }

        // Order groups with the highest reclaimable space first.
        result.groups.sort_by(|a, b| {
            let rec_a = group_reclaimable_bytes(a);
            let rec_b = group_reclaimable_bytes(b);
            rec_b
                .cmp(&rec_a)
                .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                .then_with(|| {
                    a.files
                        .first()
                        .map(|f| &f.path)
                        .cmp(&b.files.first().map(|f| &f.path))
                })
        });

        // Cap retained group payload safely below JobExecutor's 16 MiB limit.
        let mut retained_group_bytes = 0usize;
        let mut keep_count = 0usize;
        for group in &result.groups {
            let group_cost = std::mem::size_of::<DuplicateGroup>()
                + group
                    .files
                    .iter()
                    .map(|f| std::mem::size_of::<DuplicateFile>() + f.path.capacity())
                    .sum::<usize>();
            if keep_count > 0
                && retained_group_bytes.saturating_add(group_cost) > MAX_RETAINED_GROUPS_BYTES
            {
                break;
            }
            retained_group_bytes = retained_group_bytes.saturating_add(group_cost);
            keep_count += 1;
        }
        if keep_count < result.groups.len() {
            let omitted = result.groups.len() - keep_count;
            result.groups.truncate(keep_count);
            result.record_issue(DuplicateIssue {
                path: PathBuf::new(),
                message: format!(
                    "Showing top {keep_count} largest duplicate groups; {omitted} smaller groups omitted to stay within memory limits"
                ),
            });
        }

        self.progress.report(&JobProgress {
            completed: total_groups,
            total: Some(total_groups),
            message: "Duplicate scan complete".into(),
        });

        Ok(result)
    }

    /// Group candidates by file size, filtering out sizes with no potential duplicates.
    fn group_by_size(
        &self,
        candidates: Vec<DuplicateCandidate>,
    ) -> Vec<(u64, Vec<DuplicateCandidate>)> {
        let mut groups: HashMap<u64, Vec<DuplicateCandidate>> = HashMap::new();
        for candidate in candidates {
            if candidate.size_bytes < MIN_DUPLICATE_SIZE_BYTES {
                continue;
            }
            groups
                .entry(candidate.size_bytes)
                .or_default()
                .push(candidate);
        }

        groups
            .into_iter()
            .filter(|(_, files)| files.len() >= 2)
            .collect()
    }

    /// Sort pending full-hash work by `(device, inode)` and execute in a bounded
    /// worker pool reusing per-worker scratch buffers.
    fn full_hash_pending(
        &self,
        mut pending: Vec<PendingFullItem>,
        result: &mut DuplicateScanResult,
    ) {
        pending.sort_unstable_by_key(|item| {
            (
                item.rep_group.rep.identity.device,
                item.rep_group.rep.identity.inode,
            )
        });

        let total = pending.len();
        let num_workers = total.clamp(1, MAX_HASH_WORKERS);
        let next_idx = AtomicUsize::new(0);

        type FullHashOutcome = (usize, crate::error::Result<(ContentDigest, u64)>);
        let worker_outputs: Vec<Vec<FullHashOutcome>> = if num_workers == 1 {
            let mut scratch = vec![0u8; HASH_BUFFER_BYTES];
            let mut out = Vec::with_capacity(total);
            for (idx, item) in pending.iter().enumerate() {
                if self.cancel.is_cancelled() {
                    result.was_cancelled = true;
                    break;
                }
                let res = full_hash_expected_with_buf(
                    &item.rep_group.rep.path,
                    item.rep_group.rep.identity,
                    item.size,
                    self.cancel,
                    &mut scratch,
                );
                out.push((idx, res));
            }
            vec![out]
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..num_workers)
                    .map(|_| {
                        scope.spawn(|| {
                            let mut scratch = vec![0u8; HASH_BUFFER_BYTES];
                            let mut local = Vec::new();
                            loop {
                                if self.cancel.is_cancelled() {
                                    break;
                                }
                                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                                if idx >= total {
                                    break;
                                }
                                let item = &pending[idx];
                                let res = full_hash_expected_with_buf(
                                    &item.rep_group.rep.path,
                                    item.rep_group.rep.identity,
                                    item.size,
                                    self.cancel,
                                    &mut scratch,
                                );
                                local.push((idx, res));
                            }
                            local
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_default())
                    .collect()
            })
        };

        let mut outcomes: Vec<Option<crate::error::Result<(ContentDigest, u64)>>> =
            (0..total).map(|_| None).collect();
        for chunk in worker_outputs {
            for (idx, res) in chunk {
                outcomes[idx] = Some(res);
            }
        }

        let mut confirmed: HashMap<(usize, ContentDigest), (u64, Vec<RepGroup>)> = HashMap::new();
        for (item, outcome) in pending.into_iter().zip(outcomes) {
            let Some(outcome) = outcome else {
                continue;
            };
            match outcome {
                Ok((digest, bytes_read)) => {
                    result.bytes_hashed += bytes_read;
                    let entry = confirmed
                        .entry((item.bucket_id, digest))
                        .or_insert_with(|| (item.size, Vec::new()));
                    entry.1.push(item.rep_group);
                }
                Err(MaintainerError::Cancelled) => {
                    result.was_cancelled = true;
                }
                Err(e) => {
                    result.record_issue(DuplicateIssue {
                        path: item.rep_group.rep.path,
                        message: format!("full hash failed: {e}"),
                    });
                }
            }
        }

        for ((_, digest), (size, rep_groups)) in confirmed {
            if rep_groups.len() >= 2 {
                let mut dup_files = Vec::new();
                for rg in rep_groups {
                    rg.into_duplicate_files(&mut dup_files);
                }
                result.groups.push(DuplicateGroup {
                    digest,
                    size_bytes: size,
                    files: dup_files,
                });
            }
        }
    }
}

/// Compute true reclaimable bytes for a duplicate group, counting hardlinks
/// sharing a `(device, inode)` as a single copy.
fn group_reclaimable_bytes(group: &DuplicateGroup) -> u64 {
    let mut inodes: Vec<(u64, u64)> = group
        .files
        .iter()
        .map(|f| (f.identity.device, f.identity.inode))
        .collect();
    inodes.sort_unstable();
    inodes.dedup();
    group
        .size_bytes
        .saturating_mul(inodes.len().saturating_sub(1) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{CancellationToken, NullProgress};
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use tempfile::TempDir;

    #[test]
    fn duplicate_issue_samples_are_bounded_with_omitted_count() {
        let cancel = CancellationToken::new();
        let mut result = DuplicateScanner::new(&cancel, &NullProgress)
            .scan(Vec::new())
            .unwrap();
        for _ in 0..1_003 {
            result.record_issue(DuplicateIssue {
                path: PathBuf::new(),
                message: "unreadable file".into(),
            });
        }
        assert_eq!(result.issues.len(), 1_000);
        assert_eq!(result.omitted_issues, 3);
    }

    fn make_candidate(path: &Path) -> DuplicateCandidate {
        let meta = path.symlink_metadata().unwrap();
        DuplicateCandidate {
            path: path.to_path_buf(),
            size_bytes: meta.size(),
            identity: DeviceInode::from_metadata(&meta),
            modified: meta.modified().unwrap(),
        }
    }

    fn no_cancel() -> CancellationToken {
        CancellationToken::new()
    }

    #[test]
    fn different_sizes_never_hash() {
        let tmp = TempDir::new().unwrap();
        let p1 = tmp.path().join("a.bin");
        let p2 = tmp.path().join("b.bin");
        std::fs::write(&p1, b"short").unwrap();
        std::fs::write(&p2, b"much longer content").unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
        assert_eq!(result.bytes_hashed, 0);
    }

    #[test]
    fn same_size_different_prefix_stops_before_full_hash() {
        let tmp = TempDir::new().unwrap();
        let p1 = tmp.path().join("a.bin");
        let p2 = tmp.path().join("b.bin");
        std::fs::write(&p1, b"aaaa1234").unwrap();
        std::fs::write(&p2, b"bbbb1234").unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
        assert_eq!(result.bytes_hashed, 0);
    }

    #[test]
    fn same_partial_hash_different_full_content_no_group() {
        let tmp = TempDir::new().unwrap();
        let size = 16384usize; // larger than 2 * PARTIAL_CHUNK_BYTES (8192)

        let mut content1 = vec![0xAAu8; size];
        let mut content2 = vec![0xAAu8; size];
        content1[5000] = 0x01;
        content2[5000] = 0x02;

        let p1 = tmp.path().join("a.bin");
        let p2 = tmp.path().join("b.bin");
        std::fs::write(&p1, &content1).unwrap();
        std::fs::write(&p2, &content2).unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
        assert!(result.bytes_hashed > 0);
    }

    #[test]
    fn identical_content_forms_group() {
        let tmp = TempDir::new().unwrap();
        let content = b"identical duplicate content here";
        let p1 = tmp.path().join("copy1.dat");
        let p2 = tmp.path().join("copy2.dat");
        let p3 = tmp.path().join("copy3.dat");
        std::fs::write(&p1, content).unwrap();
        std::fs::write(&p2, content).unwrap();
        std::fs::write(&p3, content).unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![
            make_candidate(&p1),
            make_candidate(&p2),
            make_candidate(&p3),
        ];
        let result = scanner.scan(candidates).unwrap();

        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].files.len(), 3);
        assert_eq!(result.groups[0].size_bytes, content.len() as u64);
    }

    #[test]
    fn same_inode_not_presented_as_reclaimable_duplicate() {
        let tmp = TempDir::new().unwrap();
        let original = tmp.path().join("original.dat");
        let hardlink = tmp.path().join("hardlink.dat");
        std::fs::write(&original, b"hardlink content").unwrap();
        std::fs::hard_link(&original, &hardlink).unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&original), make_candidate(&hardlink)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
    }

    #[test]
    fn hardlink_with_separate_duplicate_forms_correct_group() {
        let tmp = TempDir::new().unwrap();
        let content = b"content for hardlink test";
        let original = tmp.path().join("original.dat");
        let hardlink = tmp.path().join("hardlink.dat");
        let separate = tmp.path().join("separate.dat");
        std::fs::write(&original, content).unwrap();
        std::fs::hard_link(&original, &hardlink).unwrap();
        std::fs::write(&separate, content).unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![
            make_candidate(&original),
            make_candidate(&hardlink),
            make_candidate(&separate),
        ];
        let result = scanner.scan(candidates).unwrap();

        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].files.len(), 3);
    }

    #[test]
    fn cancellation_stops_scan_promptly() {
        let tmp = TempDir::new().unwrap();
        let content = b"cancel test content";
        let p1 = tmp.path().join("a.dat");
        let p2 = tmp.path().join("b.dat");
        std::fs::write(&p1, content).unwrap();
        std::fs::write(&p2, content).unwrap();

        let cancel = CancellationToken::new();
        cancel.cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.was_cancelled);
        assert!(result.groups.is_empty());
    }

    #[test]
    fn file_changed_while_hashing_is_rejected() {
        let tmp = TempDir::new().unwrap();
        let content = b"stable content here";
        let p1 = tmp.path().join("stable.dat");
        let p2 = tmp.path().join("changed.dat");
        std::fs::write(&p1, content).unwrap();
        std::fs::write(&p2, content).unwrap();

        let meta2 = p2.symlink_metadata().unwrap();
        let fake_candidate = DuplicateCandidate {
            path: p2.clone(),
            size_bytes: meta2.size(), // Same size so it groups.
            identity: DeviceInode {
                device: meta2.dev(),
                inode: meta2.ino() + 99999, // Wrong inode simulates replacement.
            },
            modified: meta2.modified().unwrap(),
        };

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), fake_candidate];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
        assert!(result.issues.iter().any(|i| i.path == p2));
    }

    #[test]
    fn zero_byte_files_ignored() {
        let tmp = TempDir::new().unwrap();
        let p1 = tmp.path().join("empty1");
        let p2 = tmp.path().join("empty2");
        std::fs::write(&p1, b"").unwrap();
        std::fs::write(&p2, b"").unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.groups.is_empty());
    }

    #[test]
    fn multiple_size_groups_processed_independently() {
        let tmp = TempDir::new().unwrap();
        let a1 = tmp.path().join("a1.bin");
        let a2 = tmp.path().join("a2.bin");
        std::fs::write(&a1, b"0123456789").unwrap();
        std::fs::write(&a2, b"0123456789").unwrap();

        let b1 = tmp.path().join("b1.bin");
        let b2 = tmp.path().join("b2.bin");
        std::fs::write(&b1, b"abcde").unwrap();
        std::fs::write(&b2, b"abcde").unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![
            make_candidate(&a1),
            make_candidate(&a2),
            make_candidate(&b1),
            make_candidate(&b2),
        ];
        let result = scanner.scan(candidates).unwrap();

        assert_eq!(result.groups.len(), 2);
    }

    #[test]
    fn progress_reports_emitted() {
        use std::sync::{Arc, Mutex};

        struct RecordingProgress {
            messages: Arc<Mutex<Vec<String>>>,
        }

        impl ProgressSink for RecordingProgress {
            fn report(&self, progress: &JobProgress) {
                self.messages.lock().unwrap().push(progress.message.clone());
            }
        }

        let tmp = TempDir::new().unwrap();
        let content = b"progress test";
        let p1 = tmp.path().join("a.dat");
        let p2 = tmp.path().join("b.dat");
        std::fs::write(&p1, content).unwrap();
        std::fs::write(&p2, content).unwrap();

        let cancel = no_cancel();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let progress = RecordingProgress {
            messages: Arc::clone(&messages),
        };
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&p1), make_candidate(&p2)];
        let _result = scanner.scan(candidates).unwrap();

        let msgs = messages.lock().unwrap();
        assert!(!msgs.is_empty());
        assert!(msgs.iter().any(|m| m.contains("Grouping")));
        assert!(msgs.iter().any(|m| m.contains("complete")));
    }

    #[test]
    fn empty_candidates_produces_empty_result() {
        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let result = scanner.scan(Vec::new()).unwrap();
        assert!(result.groups.is_empty());
        assert!(result.issues.is_empty());
        assert!(!result.was_cancelled);
        assert_eq!(result.files_considered, 0);
    }

    #[test]
    fn nonexistent_file_recorded_as_issue() {
        let tmp = TempDir::new().unwrap();
        let existing = tmp.path().join("real.dat");
        std::fs::write(&existing, b"real content").unwrap();

        let vanished = tmp.path().join("vanished.dat");
        std::fs::write(&vanished, b"real content").unwrap();
        let candidate_vanished = make_candidate(&vanished);
        std::fs::remove_file(&vanished).unwrap();

        let cancel = no_cancel();
        let progress = NullProgress;
        let scanner = DuplicateScanner::new(&cancel, &progress);

        let candidates = vec![make_candidate(&existing), candidate_vanished];
        let result = scanner.scan(candidates).unwrap();

        assert!(result.issues.iter().any(|i| i.path == vanished));
        assert!(result.groups.is_empty());
    }

    #[test]
    fn small_duplicates_up_to_8kib_hashed_once() {
        let tmp = TempDir::new().unwrap();
        let data = vec![0x42u8; 8192];
        let p1 = tmp.path().join("a.bin");
        let p2 = tmp.path().join("b.bin");
        std::fs::write(&p1, &data).unwrap();
        std::fs::write(&p2, &data).unwrap();

        let cancel = no_cancel();
        let result = DuplicateScanner::new(&cancel, &NullProgress)
            .scan(vec![make_candidate(&p1), make_candidate(&p2)])
            .unwrap();

        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].files.len(), 2);
        // Promoted directly from partial hash without re-hashing in Phase 2.
        assert_eq!(result.bytes_hashed, 8192 * 2);
    }

    #[test]
    fn hardlinks_deduplicated_before_hashing() {
        let tmp = TempDir::new().unwrap();
        let data = vec![0x77u8; 16384];
        let a1 = tmp.path().join("a1.bin");
        let a2 = tmp.path().join("a2.bin");
        let b1 = tmp.path().join("b1.bin");
        let b2 = tmp.path().join("b2.bin");
        std::fs::write(&a1, &data).unwrap();
        std::fs::hard_link(&a1, &a2).unwrap();
        std::fs::write(&b1, &data).unwrap();
        std::fs::hard_link(&b1, &b2).unwrap();

        let cancel = no_cancel();
        let result = DuplicateScanner::new(&cancel, &NullProgress)
            .scan(vec![
                make_candidate(&a1),
                make_candidate(&a2),
                make_candidate(&b1),
                make_candidate(&b2),
            ])
            .unwrap();

        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].files.len(), 4);
        // Only 2 unique inodes were full-hashed, not all 4 candidates.
        assert_eq!(result.bytes_hashed, 16384 * 2);
    }

    #[test]
    fn sixty_thousand_unique_files_with_real_duplicates_does_not_hit_budget() {
        let tmp = TempDir::new().unwrap();
        let d1 = tmp.path().join("dup1.bin");
        let d2 = tmp.path().join("dup2.bin");
        std::fs::write(&d1, b"duplicate payload").unwrap();
        std::fs::write(&d2, b"duplicate payload").unwrap();

        let mut candidates = Vec::with_capacity(60_002);
        candidates.push(make_candidate(&d1));
        candidates.push(make_candidate(&d2));
        for idx in 0..60_000u64 {
            candidates.push(DuplicateCandidate {
                path: PathBuf::from(format!("/virtual/unique/file_{idx:05}.dat")),
                size_bytes: 1_000_000 + idx,
                identity: DeviceInode {
                    device: 1,
                    inode: 100_000 + idx,
                },
                modified: SystemTime::UNIX_EPOCH,
            });
        }

        let cancel = no_cancel();
        let result = DuplicateScanner::new(&cancel, &NullProgress)
            .scan(candidates)
            .unwrap();
        assert_eq!(result.groups.len(), 1);
        assert_eq!(result.groups[0].files.len(), 2);
    }

    #[test]
    fn groups_sorted_by_reclaimable_bytes_descending() {
        let tmp = TempDir::new().unwrap();
        let s1 = tmp.path().join("small1.bin");
        let s2 = tmp.path().join("small2.bin");
        std::fs::write(&s1, b"small").unwrap();
        std::fs::write(&s2, b"small").unwrap();

        let l1 = tmp.path().join("large1.bin");
        let l2 = tmp.path().join("large2.bin");
        let l3 = tmp.path().join("large3.bin");
        let large_data = vec![0x99u8; 4096];
        std::fs::write(&l1, &large_data).unwrap();
        std::fs::write(&l2, &large_data).unwrap();
        std::fs::write(&l3, &large_data).unwrap();

        let cancel = no_cancel();
        let result = DuplicateScanner::new(&cancel, &NullProgress)
            .scan(vec![
                make_candidate(&s1),
                make_candidate(&s2),
                make_candidate(&l1),
                make_candidate(&l2),
                make_candidate(&l3),
            ])
            .unwrap();

        assert_eq!(result.groups.len(), 2);
        assert_eq!(result.groups[0].size_bytes, 4096);
        assert_eq!(result.groups[1].size_bytes, 5);
    }
}
