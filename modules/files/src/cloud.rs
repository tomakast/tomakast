//! Dataless files (iCloud Drive placeholders) and per-thread download control.
//!
//! macOS keeps an iCloud file's name and metadata on disk but not its bytes until something
//! reads it. Searching must never trigger that download.

/// Whether the file's bytes live only in the cloud (`SF_DATALESS`). Reading it would download it.
#[cfg(target_os = "macos")]
pub(crate) fn is_dataless(meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & SF_DATALESS != 0
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn is_dataless(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Whether the file or folder at `path` is not downloaded, as the disk says now:
/// [`is_dataless`] of the entry itself, and for a symbolic link of what it points to too (a
/// link's icon and preview reach its target; looking at the target downloads nothing).
/// `None` when it cannot be looked at, and without looking on every OS but macOS.
pub(crate) fn is_dataless_at(path: &std::path::Path) -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    dataless_with(path, is_dataless)
}

/// [`is_dataless_at`], `flagged` telling whether metadata reads as not downloaded.
fn dataless_with(
    path: &std::path::Path,
    flagged: impl Fn(&std::fs::Metadata) -> bool,
) -> Option<bool> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let target = || std::fs::metadata(path).is_ok_and(|m| flagged(&m));
    Some(flagged(&meta) || (meta.file_type().is_symlink() && target()))
}

/// Makes reads on this thread fail instead of downloading a dataless file. The policy is per
/// thread, so each walker and worker thread calls it once. Logs once if the call fails.
#[cfg(target_os = "macos")]
pub(crate) fn forbid_downloads_on_this_thread() {
    use std::sync::Once;
    const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
    const IOPOL_SCOPE_THREAD: libc::c_int = 1;
    const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: libc::c_int = 1;
    static WARNED: Once = Once::new();

    unsafe extern "C" {
        // Not in the `libc` crate.
        fn setiopolicy_np(
            iotype: libc::c_int,
            scope: libc::c_int,
            policy: libc::c_int,
        ) -> libc::c_int;
    }

    // SAFETY: plain integer arguments; the call only changes this thread's I/O policy.
    let rc = unsafe {
        setiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_THREAD,
            IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
        )
    };
    if rc != 0 {
        WARNED.call_once(|| {
            tracing::warn!(
                err = %std::io::Error::last_os_error(),
                "files: could not forbid iCloud downloads on this thread"
            );
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn forbid_downloads_on_this_thread() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_file_is_not_dataless() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(!is_dataless(&std::fs::metadata(&path).unwrap()));
    }

    #[test]
    fn policy_calls_do_not_fail() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        forbid_downloads_on_this_thread();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A link is not downloaded when what it points to is not: its icon and its preview
    /// reach the target. Here a 7-byte file stands in for one not downloaded.
    #[cfg(unix)]
    #[test]
    fn a_link_is_dataless_when_its_target_is() {
        let dir = tempfile::tempdir().unwrap();
        let flagged = |m: &std::fs::Metadata| m.is_file() && m.len() == 7;
        let cloud = dir.path().join("cloud");
        let local = dir.path().join("local");
        std::fs::write(&cloud, "7 bytes").unwrap();
        std::fs::write(&local, "x").unwrap();
        let to_cloud = dir.path().join("to-cloud");
        let to_local = dir.path().join("to-local");
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(&cloud, &to_cloud).unwrap();
        std::os::unix::fs::symlink(&local, &to_local).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone"), &dangling).unwrap();
        assert_eq!(dataless_with(&cloud, flagged), Some(true));
        assert_eq!(dataless_with(&local, flagged), Some(false));
        assert_eq!(dataless_with(&to_cloud, flagged), Some(true));
        assert_eq!(dataless_with(&to_local, flagged), Some(false));
        assert_eq!(dataless_with(&dangling, flagged), Some(false));
        // Not there: the disk cannot say.
        assert_eq!(dataless_with(&dir.path().join("gone"), flagged), None);
    }
}
