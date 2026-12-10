//! Packages: folders the system shows as one file (an app, a bundle, an `.rtfd` or `.pages`
//! document). Only macOS has them.

use std::path::Path;

/// Whether the folder at `path` is a package, by the system's own test (NSWorkspace's). False
/// for anything that is not a folder, and on every OS but macOS. The test reads the folder's
/// own metadata only, never its contents, so it downloads nothing from iCloud.
pub fn is_package(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        // The system logs an error for a missing path; a folder is checked for first.
        if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
            return false;
        }
        let Some(path) = path.to_str() else {
            return false;
        };
        objc2::rc::autoreleasepool(|_| {
            objc2_app_kit::NSWorkspace::sharedWorkspace()
                .isFilePackageAtPath(&objc2_foundation::NSString::from_str(path))
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_and_document_packages_are_packages_on_macos_only() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Foo.app/Contents", "Notes.RTFD", "plain", "v1.2"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("file.app"), "x").unwrap();
        let macos = cfg!(target_os = "macos");
        assert_eq!(is_package(&dir.path().join("Foo.app")), macos);
        assert_eq!(is_package(&dir.path().join("Notes.RTFD")), macos);
        assert!(!is_package(&dir.path().join("Foo.app/Contents")));
        assert!(!is_package(&dir.path().join("plain")));
        assert!(!is_package(&dir.path().join("v1.2")));
        assert!(!is_package(&dir.path().join("file.app")));
        assert!(!is_package(&dir.path().join("Missing.app")));
    }
}
