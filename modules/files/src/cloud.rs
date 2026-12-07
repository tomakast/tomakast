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

/// [`is_dataless`] of the file or folder at `path` itself (a link is not followed); false
/// when it cannot be looked at, and without looking on every OS but macOS.
pub(crate) fn is_dataless_at(path: &std::path::Path) -> bool {
    cfg!(target_os = "macos") && std::fs::symlink_metadata(path).is_ok_and(|m| is_dataless(&m))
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
}
