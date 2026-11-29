//! Category-based cleanup target analyzers.
//!
//! Each analyzer scans a known location and returns stable target identity,
//! category, display path, bytes, privilege requirement, reversibility, and
//! evidence timestamp. Analyzers never delete anything.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::MaintainerError;
use crate::jobs::{Cancellation, JobProgress, ProgressSink};

/// Category of cleanup target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupCategory {
    /// APT package cache (`/var/cache/apt/archives`).
    PackageCache,
    /// Freedesktop thumbnail cache (`~/.cache/thumbnails`).
    ThumbnailCache,
    /// Items already in the Trash (`~/.local/share/Trash`).
    Trash,
    /// Explicitly supported user cache roots.
    UserCache,
    /// System and user log files.
    Logs,
}

impl CleanupCategory {
    /// Human-readable display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::PackageCache => "Package Cache",
            Self::ThumbnailCache => "Thumbnail Cache",
            Self::Trash => "Trash",
            Self::UserCache => "Application Cache",
            Self::Logs => "Log Files",
        }
    }
}

/// Whether a target requires elevated privileges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivilegeRequirement {
    /// User can remove this directly.
    None,
    /// Needs polkit-authorized helper.
    Elevated,
}

/// Whether a removal is reversible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reversibility {
    /// Can be moved to Trash and recovered.
    TrashRecoverable,
    /// Permanent removal only (e.g., already in Trash, or system paths).
    PermanentOnly,
}

/// A single cleanup target identified by an analyzer.
#[derive(Debug, Clone)]
pub struct CleanupTarget {
    /// Canonical absolute path to the file or directory.
    pub path: PathBuf,
    /// Category from which this target was discovered.
    pub category: CleanupCategory,
    /// Display-friendly path (may elide home directory).
    pub display_path: String,
    /// Size in bytes (file size or directory tree total).
    pub size_bytes: u64,
    /// Whether elevated privilege is needed.
    pub privilege: PrivilegeRequirement,
    /// Whether the target can go to Trash.
    pub reversibility: Reversibility,
    /// Inode at discovery time for path-race detection.
    pub inode: u64,
    /// Device at discovery time.
    pub device: u64,
    /// Timestamp when this target was observed.
    pub evidence_timestamp: SystemTime,
}

/// Analyzer configuration specifying which categories to scan.
#[derive(Debug, Clone)]
pub struct CleanupAnalyzer {
    /// Explicitly supported user cache roots. Not all of ~/.cache.
    user_cache_roots: Vec<PathBuf>,
    /// Home directory for the current user.
    home_dir: PathBuf,
    data_home: PathBuf,
    /// Whether to include elevated categories (e.g. APT package cache).
    include_elevated: bool,
}

impl CleanupAnalyzer {
    /// Create an analyzer with the given home directory.
    ///
    /// Elevated categories are excluded by default so unprivileged scans do not
    /// exhaust item budgets on system package caches.
    pub fn new(home_dir: PathBuf) -> Self {
        Self {
            user_cache_roots: vec![
                PathBuf::from("mesa_shader_cache"),
                PathBuf::from("fontconfig"),
                PathBuf::from("event-sound-cache"),
            ],
            data_home: crate::cleanup::trash::data_home(
                &home_dir,
                std::env::var_os("XDG_DATA_HOME").as_deref(),
            ),
            home_dir,
            include_elevated: false,
        }
    }

    /// Include or exclude elevated privilege categories in `scan_all`.
    pub fn with_elevated(mut self, include: bool) -> Self {
        self.include_elevated = include;
        self
    }

    /// Override the supported user cache roots (for testing).
    pub fn with_user_cache_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.user_cache_roots = roots;
        self
    }

    /// Scan all categories in the configured privilege scope and return discovered targets.
    ///
    /// Respects cancellation between categories. Reports progress and partial
    /// coverage when the aggregate 1,000-target cap is reached.
    pub fn scan_all(
        &self,
        cancel: &dyn Cancellation,
        progress: &dyn ProgressSink,
    ) -> Result<Vec<CleanupTarget>, MaintainerError> {
        const MAX_AGGREGATE_TARGETS: usize = 1_000;
        let mut categories = Vec::with_capacity(5);
        if self.include_elevated {
            categories.push(CleanupCategory::PackageCache);
        }
        categories.extend_from_slice(&[
            CleanupCategory::ThumbnailCache,
            CleanupCategory::Trash,
            CleanupCategory::UserCache,
            CleanupCategory::Logs,
        ]);
        let total = categories.len() as u64;
        let mut targets = Vec::new();
        let mut partial = false;

        for (idx, cat) in categories.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(MaintainerError::Cancelled);
            }
            if targets.len() >= MAX_AGGREGATE_TARGETS {
                partial = true;
                break;
            }
            progress.report(&JobProgress {
                completed: idx as u64,
                total: Some(total),
                message: format!("Scanning {}", cat.label()),
            });

            let remaining = MAX_AGGREGATE_TARGETS.saturating_sub(targets.len());
            match self.scan_category_cancellable(*cat, cancel, remaining) {
                Ok((mut found, cat_partial)) => {
                    if cat_partial || found.len() >= remaining {
                        partial = true;
                    }
                    found.truncate(remaining);
                    targets.append(&mut found);
                }
                Err(MaintainerError::Io { ref source, .. })
                    if matches!(
                        source.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) => {}
                Err(e) => return Err(e),
            }
        }

        progress.report(&JobProgress {
            completed: total,
            total: Some(total),
            message: if partial {
                "Scan complete (partial: target limit reached)".into()
            } else {
                "Scan complete".into()
            },
        });

        Ok(targets)
    }

    /// Scan a single category.
    pub fn scan_category(
        &self,
        category: CleanupCategory,
    ) -> Result<Vec<CleanupTarget>, MaintainerError> {
        let (targets, _) = self.scan_category_cancellable(
            category,
            &crate::jobs::CancellationToken::new(),
            1_000,
        )?;
        Ok(targets)
    }

    fn scan_category_cancellable(
        &self,
        category: CleanupCategory,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        match category {
            CleanupCategory::PackageCache => self.scan_package_cache(cancel, limit),
            CleanupCategory::ThumbnailCache => self.scan_thumbnail_cache(cancel, limit),
            CleanupCategory::Trash => self.scan_trash(cancel, limit),
            CleanupCategory::UserCache => self.scan_user_cache(cancel, limit),
            CleanupCategory::Logs => self.scan_logs(cancel, limit),
        }
    }

    fn scan_package_cache(
        &self,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let cache_dir = PathBuf::from("/var/cache/apt/archives");
        self.scan_directory_files(
            &cache_dir,
            CleanupCategory::PackageCache,
            PrivilegeRequirement::Elevated,
            cancel,
            Reversibility::PermanentOnly,
            limit,
        )
    }

    fn scan_thumbnail_cache(
        &self,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let thumb_dir = self.home_dir.join(".cache/thumbnails");
        self.scan_directory_files(
            &thumb_dir,
            CleanupCategory::ThumbnailCache,
            PrivilegeRequirement::None,
            cancel,
            Reversibility::PermanentOnly, // Thumbnails regenerate; no Trash needed.
            limit,
        )
    }

    fn scan_trash(
        &self,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let trash_dir = self.data_home.join("Trash/files");
        let (mut targets, mut partial) = self.scan_directory_files(
            &trash_dir,
            CleanupCategory::Trash,
            PrivilegeRequirement::None,
            cancel,
            Reversibility::PermanentOnly, // Already in Trash.
            limit,
        )?;

        let info_dir = self.data_home.join("Trash/info");
        if info_dir.is_dir() && targets.len() < limit {
            let mut info_targets = Vec::new();
            let now = SystemTime::now();
            for target in &targets {
                if targets.len() + info_targets.len() >= limit {
                    partial = true;
                    break;
                }
                let Some(name) = target.path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let info_path = info_dir.join(format!("{name}.trashinfo"));
                let Ok(meta) = fs::symlink_metadata(&info_path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
                    continue;
                }
                info_targets.push(CleanupTarget {
                    display_path: self.make_display_path(&info_path),
                    path: info_path,
                    category: CleanupCategory::Trash,
                    size_bytes: meta.len(),
                    privilege: PrivilegeRequirement::None,
                    reversibility: Reversibility::PermanentOnly,
                    inode: meta.ino(),
                    device: meta.dev(),
                    evidence_timestamp: now,
                });
            }
            targets.extend(info_targets);
        }

        Ok((targets, partial))
    }

    fn scan_user_cache(
        &self,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let cache_base = self.home_dir.join(".cache");
        let mut targets = Vec::new();
        let mut partial = false;
        for root_name in &self.user_cache_roots {
            if targets.len() >= limit {
                partial = true;
                break;
            }
            let remaining = limit.saturating_sub(targets.len());
            let dir = cache_base.join(root_name);
            match self.scan_directory_files(
                &dir,
                CleanupCategory::UserCache,
                PrivilegeRequirement::None,
                cancel,
                Reversibility::PermanentOnly, // Cache data regenerates.
                remaining,
            ) {
                Ok((mut found, dir_partial)) => {
                    if dir_partial {
                        partial = true;
                    }
                    found.truncate(remaining);
                    targets.append(&mut found);
                }
                Err(MaintainerError::Io { ref source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound => {} // Missing dirs are normal.
                Err(e) => return Err(e),
            }
        }
        Ok((targets, partial))
    }

    fn scan_logs(
        &self,
        cancel: &dyn Cancellation,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let user_log_dir = self.home_dir.join(".local/share/systemd");
        match self.scan_directory_files(
            &user_log_dir,
            CleanupCategory::Logs,
            PrivilegeRequirement::None,
            cancel,
            Reversibility::PermanentOnly,
            limit,
        ) {
            Ok((targets, partial)) => Ok((targets, partial)),
            Err(MaintainerError::Io { ref source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok((Vec::new(), false))
            }
            Err(e) => Err(e),
        }
    }

    /// Scan a directory for files/subdirectories, returning bounded targets.
    fn scan_directory_files(
        &self,
        dir: &Path,
        category: CleanupCategory,
        privilege: PrivilegeRequirement,
        cancel: &dyn Cancellation,
        reversibility: Reversibility,
        limit: usize,
    ) -> Result<(Vec<CleanupTarget>, bool), MaintainerError> {
        let directory = crate::storage::policy::open_anchored(dir, true)
            .map_err(|e| MaintainerError::io(format!("opening {}", dir.display()), e))?;
        let entries = fs::read_dir(crate::storage::policy::descriptor_path(&directory))
            .map_err(|e| MaintainerError::io(format!("reading {}", dir.display()), e))?;

        let mut targets = Vec::new();
        let mut partial = false;
        let now = SystemTime::now();

        for entry_result in entries {
            if cancel.is_cancelled() {
                return Err(MaintainerError::Cancelled);
            }
            if targets.len() >= limit {
                partial = true;
                break;
            }
            let entry = match entry_result {
                Ok(e) => e,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(MaintainerError::io("reading cleanup target", e)),
            };
            let path = dir.join(entry.file_name());
            let metadata = match fs::symlink_metadata(entry.path()) {
                Ok(m) => m,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(MaintainerError::io("reading cleanup target metadata", e)),
            };

            if metadata.is_symlink() {
                continue;
            }

            let is_dir = metadata.is_dir();
            let size_bytes = if is_dir {
                // CleanupPlan performs bounded directory expansion; avoid a wasted pre-walk.
                metadata.len()
            } else {
                metadata.len()
            };

            if !is_dir && size_bytes == 0 {
                continue; // Skip empty files.
            }

            let display_path = self.make_display_path(&path);

            targets.push(CleanupTarget {
                path,
                category,
                display_path,
                size_bytes,
                privilege,
                reversibility,
                inode: metadata.ino(),
                device: metadata.dev(),
                evidence_timestamp: now,
            });
        }

        Ok((targets, partial))
    }

    /// Produce a display path that elides the home directory.
    fn make_display_path(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home_dir) {
            Ok(relative) => format!("~/{}", relative.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{CancellationToken, NullProgress};
    use std::fs::File;
    use std::io::Write;
    use tempfile::TempDir;

    fn setup_temp_home() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn trash_scan_uses_the_same_custom_data_home_as_mutation() {
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let files = data.path().join("Trash/files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("desktop-visible"), b"trash data").unwrap();
        let mut analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        analyzer.data_home =
            crate::cleanup::trash::data_home(home.path(), Some(data.path().as_os_str()));
        let (targets, _) = analyzer
            .scan_trash(&crate::jobs::CancellationToken::new(), 1_000)
            .unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].path, files.join("desktop-visible"));
    }

    #[test]
    fn scan_thumbnail_cache_finds_files() {
        let home = setup_temp_home();
        let thumb_dir = home.path().join(".cache/thumbnails");
        fs::create_dir_all(&thumb_dir).unwrap();

        let mut f = File::create(thumb_dir.join("abc.png")).unwrap();
        f.write_all(&[0u8; 1024]).unwrap();

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let targets = analyzer
            .scan_category(CleanupCategory::ThumbnailCache)
            .unwrap();

        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].category, CleanupCategory::ThumbnailCache);
        assert_eq!(targets[0].size_bytes, 1024);
        assert_eq!(targets[0].privilege, PrivilegeRequirement::None);
        assert_eq!(targets[0].reversibility, Reversibility::PermanentOnly);
    }

    #[test]
    fn scan_user_cache_only_supported_roots() {
        let home = setup_temp_home();
        let cache_base = home.path().join(".cache");

        let supported = cache_base.join("fontconfig");
        fs::create_dir_all(&supported).unwrap();
        let mut f = File::create(supported.join("cache.dat")).unwrap();
        f.write_all(&[0u8; 512]).unwrap();

        let unsupported = cache_base.join("chromium");
        fs::create_dir_all(&unsupported).unwrap();
        let mut f2 = File::create(unsupported.join("data.bin")).unwrap();
        f2.write_all(&[0u8; 2048]).unwrap();

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let targets = analyzer.scan_category(CleanupCategory::UserCache).unwrap();

        assert_eq!(targets.len(), 1);
        assert!(targets[0].path.starts_with(&supported));
    }

    #[test]
    fn scan_trash_finds_trashed_items() {
        let home = setup_temp_home();
        let trash_files = home.path().join(".local/share/Trash/files");
        fs::create_dir_all(&trash_files).unwrap();

        let mut f = File::create(trash_files.join("old_doc.txt")).unwrap();
        f.write_all(&[0u8; 256]).unwrap();

        let mut analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        analyzer.data_home = home.path().join(".local/share");
        let targets = analyzer.scan_category(CleanupCategory::Trash).unwrap();

        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].category, CleanupCategory::Trash);
        assert_eq!(targets[0].reversibility, Reversibility::PermanentOnly);
    }

    #[test]
    fn scan_skips_symlinks() {
        let home = setup_temp_home();
        let thumb_dir = home.path().join(".cache/thumbnails");
        fs::create_dir_all(&thumb_dir).unwrap();

        let real_file = thumb_dir.join("real.png");
        let mut f = File::create(&real_file).unwrap();
        f.write_all(&[0u8; 100]).unwrap();

        std::os::unix::fs::symlink(&real_file, thumb_dir.join("link.png")).unwrap();

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let targets = analyzer
            .scan_category(CleanupCategory::ThumbnailCache)
            .unwrap();

        assert_eq!(targets.len(), 1);
        assert!(targets[0].path.ends_with("real.png"));
    }

    #[test]
    fn scan_skips_empty_files() {
        let home = setup_temp_home();
        let thumb_dir = home.path().join(".cache/thumbnails");
        fs::create_dir_all(&thumb_dir).unwrap();

        File::create(thumb_dir.join("empty.png")).unwrap();

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let targets = analyzer
            .scan_category(CleanupCategory::ThumbnailCache)
            .unwrap();

        assert!(targets.is_empty());
    }

    #[test]
    fn scan_all_respects_cancellation() {
        let home = setup_temp_home();
        let thumb_dir = home.path().join(".cache/thumbnails");
        fs::create_dir_all(&thumb_dir).unwrap();
        let mut f = File::create(thumb_dir.join("t.png")).unwrap();
        f.write_all(&[0u8; 100]).unwrap();

        let token = CancellationToken::new();
        token.cancel();

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let result = analyzer.scan_all(&token, &NullProgress);

        assert!(matches!(result, Err(MaintainerError::Cancelled)));
    }

    #[test]
    fn missing_directory_returns_io_error() {
        let home = setup_temp_home();
        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let result = analyzer.scan_category(CleanupCategory::ThumbnailCache);
        assert!(matches!(result, Err(MaintainerError::Io { .. })));
    }

    #[test]
    fn display_path_elides_home() {
        let home = setup_temp_home();
        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let path = home.path().join(".cache/thumbnails/foo.png");
        let display = analyzer.make_display_path(&path);
        assert!(display.starts_with("~/"));
        assert!(display.contains("thumbnails/foo.png"));
    }

    #[test]
    fn display_path_non_home_shows_full() {
        let home = setup_temp_home();
        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let path = PathBuf::from("/var/cache/apt/archives/pkg.deb");
        let display = analyzer.make_display_path(&path);
        assert_eq!(display, "/var/cache/apt/archives/pkg.deb");
    }

    #[test]
    fn scan_over_1000_entries_reports_partial_without_error() {
        let home = setup_temp_home();
        let thumb_dir = home.path().join(".cache/thumbnails");
        fs::create_dir_all(&thumb_dir).unwrap();
        for i in 0..1_050 {
            fs::write(thumb_dir.join(format!("t-{i:04}.png")), b"x").unwrap();
        }

        let analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        let targets = analyzer
            .scan_all(&CancellationToken::new(), &NullProgress)
            .unwrap();
        assert_eq!(targets.len(), 1_000);
    }

    #[test]
    fn scan_trash_tracks_matching_trashinfo_files() {
        let home = setup_temp_home();
        let trash_files = home.path().join(".local/share/Trash/files");
        let trash_info = home.path().join(".local/share/Trash/info");
        fs::create_dir_all(&trash_files).unwrap();
        fs::create_dir_all(&trash_info).unwrap();

        fs::write(trash_files.join("old_doc.txt"), b"payload").unwrap();
        fs::write(
            trash_info.join("old_doc.txt.trashinfo"),
            b"[Trash Info]\nPath=/tmp/old_doc.txt\nDeletionDate=2026-01-01T00:00:00\n",
        )
        .unwrap();

        let mut analyzer = CleanupAnalyzer::new(home.path().to_path_buf());
        analyzer.data_home = home.path().join(".local/share");
        let targets = analyzer.scan_category(CleanupCategory::Trash).unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets.iter().any(|t| t.path.ends_with("old_doc.txt")));
        assert!(
            targets
                .iter()
                .any(|t| t.path.ends_with("old_doc.txt.trashinfo"))
        );
    }
}
