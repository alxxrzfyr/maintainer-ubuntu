//! Public Trash mutation gate. No name-based move is safe against arbitrary writers.

use std::ffi::{CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use crate::cleanup::execute::CLEANUP_UNAVAILABLE_REASON;
use crate::error::MaintainerError;
use crate::storage::mounts::DeviceInode;

/// Result of a Trash request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashOutcome {
    /// Reserved for an implementation with reviewed source-identity binding.
    Trashed { trash_path: PathBuf },
    /// The operation is unavailable. This does not authorize permanent deletion.
    TrashUnavailable { reason: String },
}

/// Refuse before resolving any source or Trash path, creating metadata, or
/// moving a named entry. No fallback to permanent deletion is authorized.
pub fn trash_file(_path: &Path, _home_dir: &Path) -> Result<TrashOutcome, MaintainerError> {
    Ok(TrashOutcome::TrashUnavailable {
        reason: CLEANUP_UNAVAILABLE_REASON.to_string(),
    })
}

/// Move a user-owned regular file to the user's Freedesktop Trash using a
/// same-filesystem atomic rename (`RENAME_NOREPLACE`) and a valid `.trashinfo`
/// sidecar. Validates `expected_identity` (`DeviceInode`) on an `O_NOFOLLOW`
/// anchored descriptor, never overwrites existing Trash entries, and never
/// falls back to permanent deletion.
pub fn move_to_user_trash(
    path: &Path,
    expected_identity: DeviceInode,
    home_dir: &Path,
) -> Result<TrashOutcome, MaintainerError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source path must be absolute without parent traversal".into(),
        });
    }
    let Some(parent_path) = path.parent() else {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source path has no parent directory".into(),
        });
    };
    let Some(basename) = path.file_name().and_then(|s| s.to_str()) else {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source filename is missing or non-UTF-8".into(),
        });
    };
    if basename.is_empty() || basename == "." || basename == ".." || basename.contains('/') {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "invalid source filename".into(),
        });
    }

    let home_fd = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(home_dir)
    {
        Ok(f) => f,
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot open home directory: {e}"),
            });
        }
    };
    let uid = match home_fd.metadata() {
        Ok(m) => m.uid(),
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot stat home directory: {e}"),
            });
        }
    };

    let parent_fd = match open_anchored_dir(parent_path) {
        Ok(f) => f,
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot open source parent directory: {e}"),
            });
        }
    };
    let Ok(src_name) = CString::new(basename.as_bytes()) else {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source filename contains NUL byte".into(),
        });
    };
    // SAFETY: parent_fd is a live anchored directory descriptor; src_name is NUL-terminated.
    // O_PATH | O_NOFOLLOW pins the entry without following symlinks or blocking on FIFOs.
    let leaf_fd = unsafe {
        libc::openat(
            parent_fd.as_raw_fd(),
            src_name.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if leaf_fd < 0 {
        let err = std::io::Error::last_os_error();
        return Ok(TrashOutcome::TrashUnavailable {
            reason: format!("cannot open source entry: {err}"),
        });
    }
    // SAFETY: openat returned an owned descriptor.
    let leaf = unsafe { File::from_raw_fd(leaf_fd) };
    let meta = match leaf.metadata() {
        Ok(m) => m,
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot stat source entry: {e}"),
            });
        }
    };
    if !meta.is_file() {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "only regular files can be moved to user Trash".into(),
        });
    }
    if meta.uid() != uid {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source file is not owned by the current user".into(),
        });
    }
    if meta.dev() != expected_identity.device || meta.ino() != expected_identity.inode {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "source file identity changed before trashing".into(),
        });
    }

    let data_root = data_home(home_dir, std::env::var_os("XDG_DATA_HOME").as_deref());
    let (files_dir, info_dir) = match open_trash_root(home_dir, &data_root) {
        Ok(pair) => pair,
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("Trash unavailable: {e}"),
            });
        }
    };
    let files_dev = match files_dir.metadata() {
        Ok(m) => m.dev(),
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot stat Trash directory: {e}"),
            });
        }
    };
    if files_dev != meta.dev() {
        return Ok(TrashOutcome::TrashUnavailable {
            reason: "cross-filesystem trash move is unsupported".into(),
        });
    }

    let encoded_path = percent_encode_trash_path(path.as_os_str());
    let deletion_date = match format_deletion_date() {
        Ok(d) => d,
        Err(e) => {
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot format deletion date: {e}"),
            });
        }
    };
    let trashinfo_body =
        format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");

    for attempt in 0..=101u32 {
        let candidate = if attempt == 0 {
            basename.to_string()
        } else if attempt <= 100 {
            format!("{basename}.{attempt}")
        } else {
            format!("{basename}.{}", uuid::Uuid::new_v4().simple())
        };
        let Ok(info_name) = CString::new(format!("{candidate}.trashinfo")) else {
            continue;
        };
        let Ok(dst_name) = CString::new(candidate.as_bytes()) else {
            continue;
        };

        // SAFETY: info_dir is an anchored directory FD; O_CREAT | O_EXCL prevents clobbering.
        let sidecar_fd = unsafe {
            libc::openat(
                info_dir.as_raw_fd(),
                info_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
                0o600,
            )
        };
        if sidecar_fd < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                continue;
            }
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot create .trashinfo: {err}"),
            });
        }
        // SAFETY: openat returned an owned descriptor.
        let mut sidecar = unsafe { File::from_raw_fd(sidecar_fd) };
        if let Err(e) = sidecar.write_all(trashinfo_body.as_bytes()) {
            // SAFETY: unlinking the just-created sidecar on write failure.
            unsafe { libc::unlinkat(info_dir.as_raw_fd(), info_name.as_ptr(), 0) };
            return Ok(TrashOutcome::TrashUnavailable {
                reason: format!("cannot write .trashinfo: {e}"),
            });
        }

        // SAFETY: parent_fd and files_dir are live directory FDs; RENAME_NOREPLACE forbids overwrite.
        let rc = unsafe {
            libc::renameat2(
                parent_fd.as_raw_fd(),
                src_name.as_ptr(),
                files_dir.as_raw_fd(),
                dst_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(TrashOutcome::Trashed {
                trash_path: data_root.join("Trash/files").join(candidate),
            });
        }

        let err = std::io::Error::last_os_error();
        // SAFETY: rename failed, so remove the reserved .trashinfo sidecar.
        unsafe { libc::unlinkat(info_dir.as_raw_fd(), info_name.as_ptr(), 0) };
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            continue;
        }
        return Ok(TrashOutcome::TrashUnavailable {
            reason: format!("cannot move file to Trash: {err}"),
        });
    }

    Ok(TrashOutcome::TrashUnavailable {
        reason: "could not allocate unique Trash entry".into(),
    })
}

fn open_anchored_dir(path: &Path) -> std::io::Result<File> {
    let mut current = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")?;
    for part in path.components() {
        let Component::Normal(name) = part else {
            continue;
        };
        let c_name = CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
        // SAFETY: current is a live directory descriptor; c_name is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: openat returned an owned directory descriptor.
        current = unsafe { File::from_raw_fd(fd) };
    }
    Ok(current)
}

fn percent_encode_trash_path(path: &OsStr) -> String {
    path.as_bytes()
        .iter()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
                char::from(*byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn format_deletion_date() -> std::io::Result<String> {
    let mut now: libc::time_t = 0;
    let mut calendar = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: time and localtime_r receive valid writable pointers.
    unsafe {
        libc::time(&mut now);
    }
    if unsafe { libc::localtime_r(&now, calendar.as_mut_ptr()) }.is_null() {
        return Err(std::io::Error::other("cannot determine Trash timestamp"));
    }
    let mut buffer = [0u8; 32];
    // SAFETY: localtime_r initialized calendar and strftime receives a bounded buffer.
    let count = unsafe {
        libc::strftime(
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            c"%Y-%m-%dT%H:%M:%S".as_ptr(),
            calendar.as_ptr(),
        )
    };
    if count == 0 {
        return Err(std::io::Error::other("cannot format Trash timestamp"));
    }
    String::from_utf8(buffer[..count].to_vec()).map_err(std::io::Error::other)
}

/// XDG Base Directory semantics: unset, empty and relative values use the default.
pub(crate) fn data_home(home: &Path, xdg: Option<&std::ffi::OsStr>) -> PathBuf {
    xdg.map(Path::new)
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".local/share"))
}

/// Prepare user-owned Trash directories without following symlink substitutions.
/// This creates directories only; mutation remains exclusively helper-mediated.
pub(crate) fn open_trash(home: &Path) -> std::io::Result<(std::fs::File, std::fs::File)> {
    let root = data_home(home, std::env::var_os("XDG_DATA_HOME").as_deref());
    open_trash_root(home, &root)
}

fn open_trash_root(home: &Path, root: &Path) -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::fs::{File, OpenOptions};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let home = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(home)?;
    let uid = home.metadata()?.uid();
    if !root.is_absolute()
        || root
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(std::io::Error::other(
            "Trash data directory must be an absolute path without parent substitutions",
        ));
    }
    let mut directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")?;
    for part in root.components() {
        if let std::path::Component::Normal(name) = part {
            directory = child_directory(&directory, name, None)?;
        }
    }
    if directory.metadata()?.uid() != uid {
        return Err(std::io::Error::other(
            "Trash data directory is not owned by the user",
        ));
    }
    directory = child_directory(&directory, std::ffi::OsStr::new("Trash"), Some(uid))?;
    fn child_directory(
        parent: &File,
        name: &std::ffi::OsStr,
        uid: Option<u32>,
    ) -> std::io::Result<File> {
        let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
        // SAFETY: fixed name relative to an anchored directory; existing entries are opened without following links.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        // SAFETY: the CString and parent descriptor are retained across the syscall.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: openat returned an owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if uid.is_some_and(|uid| metadata.uid() != uid) {
            return Err(std::io::Error::other(
                "Trash directory is not owned by the user",
            ));
        }
        Ok(file)
    }
    Ok((
        child_directory(&directory, std::ffi::OsStr::new("files"), Some(uid))?,
        child_directory(&directory, std::ffi::OsStr::new("info"), Some(uid))?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn assert_unavailable(path: &Path, home: &Path) {
        assert!(matches!(
            trash_file(path, home).unwrap(),
            TrashOutcome::TrashUnavailable { .. }
        ));
    }

    #[test]
    fn xdg_data_home_uses_absolute_override_and_defaults_invalid_values() {
        let home = Path::new("/home/test-user");
        assert_eq!(
            data_home(home, Some(std::ffi::OsStr::new("/custom/data"))),
            Path::new("/custom/data")
        );
        for value in [
            None,
            Some(std::ffi::OsStr::new("")),
            Some(std::ffi::OsStr::new("relative/data")),
        ] {
            assert_eq!(data_home(home, value), home.join(".local/share"));
        }
    }

    #[test]
    fn custom_xdg_trash_is_created_at_selected_data_home_and_symlinks_are_refused() {
        let home = tempfile::tempdir().unwrap();
        let custom = tempfile::tempdir().unwrap();
        let root = custom.path().join("data");
        let (files, info) = open_trash_root(home.path(), &root).unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            files.metadata().unwrap().ino(),
            fs::metadata(root.join("Trash/files")).unwrap().ino()
        );
        assert_eq!(
            info.metadata().unwrap().ino(),
            fs::metadata(root.join("Trash/info")).unwrap().ino()
        );
        assert!(!home.path().join(".local").exists());
        let alias = custom.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert!(open_trash_root(home.path(), &alias).is_err());
    }

    #[test]
    fn trash_file_stays_in_place_without_creating_metadata() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("test_file.txt");
        fs::write(&path, b"hello").unwrap();
        assert_unavailable(&path, home.path());
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        assert!(!home.path().join(".local").exists());
    }

    #[test]
    fn trash_collision_preserves_source_destination_and_metadata() {
        let home = tempfile::tempdir().unwrap();
        let files = home.path().join(".local/share/Trash/files");
        let info = home.path().join(".local/share/Trash/info");
        fs::create_dir_all(&files).unwrap();
        fs::create_dir_all(&info).unwrap();
        let path = home.path().join("collide.txt");
        let destination = files.join("collide.txt");
        let metadata = info.join("collide.txt.trashinfo");
        fs::write(&path, b"source").unwrap();
        fs::write(&destination, b"existing destination").unwrap();
        fs::write(&metadata, b"existing metadata").unwrap();
        assert_unavailable(&path, home.path());
        assert_eq!(fs::read(&path).unwrap(), b"source");
        assert_eq!(fs::read(&destination).unwrap(), b"existing destination");
        assert_eq!(fs::read(&metadata).unwrap(), b"existing metadata");
        assert_eq!(fs::read_dir(files).unwrap().count(), 1);
        assert_eq!(fs::read_dir(info).unwrap().count(), 1);
    }

    #[test]
    fn nonexistent_source_is_unavailable_without_creating_trash() {
        let home = tempfile::tempdir().unwrap();
        assert_unavailable(&home.path().join("absent"), home.path());
        assert!(!home.path().join(".local").exists());
    }

    #[test]
    fn trash_directory_preserves_descendants() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("subdir");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("inner.txt"), b"content").unwrap();
        assert_unavailable(&directory, home.path());
        assert_eq!(fs::read(directory.join("inner.txt")).unwrap(), b"content");
        assert!(!home.path().join(".local").exists());
    }

    #[test]
    fn symlinked_trash_root_is_never_followed() {
        let home = tempfile::tempdir().unwrap();
        let victim = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(victim.path(), home.path().join(".local")).unwrap();
        let source = home.path().join("source");
        fs::write(&source, b"source").unwrap();
        assert_unavailable(&source, home.path());
        assert_eq!(fs::read(&source).unwrap(), b"source");
        assert_eq!(fs::read_dir(victim.path()).unwrap().count(), 0);
    }

    #[test]
    fn move_to_user_trash_creates_valid_trashinfo_without_clobbering() {
        let home = tempfile::tempdir().unwrap();
        let src1 = home.path().join("doc.txt");
        fs::write(&src1, b"first version").unwrap();
        let meta1 = fs::symlink_metadata(&src1).unwrap();
        let id1 = DeviceInode::from_metadata(&meta1);

        let outcome1 = move_to_user_trash(&src1, id1, home.path()).unwrap();
        let trash_path1 = match outcome1 {
            TrashOutcome::Trashed { trash_path } => trash_path,
            TrashOutcome::TrashUnavailable { reason } => panic!("unexpected unavailable: {reason}"),
        };
        assert!(!src1.exists());
        assert_eq!(fs::read(&trash_path1).unwrap(), b"first version");

        let info_path1 = home.path().join(".local/share/Trash/info").join(format!(
            "{}.trashinfo",
            trash_path1.file_name().unwrap().to_str().unwrap()
        ));
        let info_text = fs::read_to_string(&info_path1).unwrap();
        assert!(info_text.starts_with("[Trash Info]\nPath="));
        assert!(info_text.contains("DeletionDate="));

        // Create a second file with the same name and trash it; must not clobber the first.
        let src2 = home.path().join("doc.txt");
        fs::write(&src2, b"second version").unwrap();
        let meta2 = fs::symlink_metadata(&src2).unwrap();
        let id2 = DeviceInode::from_metadata(&meta2);

        let outcome2 = move_to_user_trash(&src2, id2, home.path()).unwrap();
        let trash_path2 = match outcome2 {
            TrashOutcome::Trashed { trash_path } => trash_path,
            TrashOutcome::TrashUnavailable { reason } => panic!("unexpected unavailable: {reason}"),
        };
        assert_ne!(trash_path1, trash_path2);
        assert_eq!(fs::read(&trash_path1).unwrap(), b"first version");
        assert_eq!(fs::read(&trash_path2).unwrap(), b"second version");
    }

    #[test]
    fn move_to_user_trash_rejects_mismatched_identity() {
        let home = tempfile::tempdir().unwrap();
        let src = home.path().join("file.txt");
        fs::write(&src, b"keep me").unwrap();
        let meta = fs::symlink_metadata(&src).unwrap();
        let wrong_id = DeviceInode {
            device: meta.dev(),
            inode: meta.ino().saturating_add(99999),
        };
        let outcome = move_to_user_trash(&src, wrong_id, home.path()).unwrap();
        assert!(matches!(outcome, TrashOutcome::TrashUnavailable { .. }));
        assert_eq!(fs::read(&src).unwrap(), b"keep me");
    }
}
