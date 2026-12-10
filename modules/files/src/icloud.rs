//! The iCloud folders the index walks, chosen by Finder's rule: iCloud Drive itself, and the
//! `Documents` folder of each iCloud container an installed app declares public (Finder
//! shows those inside iCloud Drive under the app's name). Only folders that exist count.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use tomakast_platform::bundle_info::ubiquitous_containers;
use tomakast_platform::file_icons::display_name;

/// What iCloud Drive is shown as, and the prefix of its app folders.
const DRIVE: &str = "iCloud Drive";

/// One iCloud folder to walk, and how its paths are shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudRoot {
    pub path: PathBuf,
    /// `iCloud Drive` or `iCloud Drive › <app folder>`.
    pub shown: String,
}

/// The iCloud roots under `home`: iCloud Drive first, then the public containers of
/// `bundles`, each container taken once (the first bundle that lists it names it).
pub fn cloud_roots(home: &Path, bundles: &[PathBuf]) -> Vec<CloudRoot> {
    let mobile = home.join("Library/Mobile Documents");
    let mut roots = Vec::new();
    let drive = mobile.join("com~apple~CloudDocs");
    if drive.is_dir() {
        roots.push(CloudRoot {
            path: drive,
            shown: DRIVE.to_string(),
        });
    }
    let mut seen = HashSet::new();
    for bundle in bundles {
        for container in ubiquitous_containers(bundle) {
            if !container.public || !seen.insert(container.id.clone()) {
                continue;
            }
            let documents = mobile
                .join(container.id.replace('.', "~"))
                .join("Documents");
            if !documents.is_dir() {
                continue;
            }
            let name = container
                .name
                .or_else(|| display_name(bundle))
                .unwrap_or_else(|| last_part(&container.id));
            roots.push(CloudRoot {
                path: documents,
                shown: format!("{DRIVE} › {name}"),
            });
        }
    }
    roots
}

/// The last `~`- or `.`-separated part of a container id (`iCloud~md~obsidian`: `obsidian`).
fn last_part(id: &str) -> String {
    id.rsplit(['~', '.']).next().unwrap_or(id).to_string()
}

/// The iCloud roots of this Mac's installed apps; none on every OS but macOS. The apps are
/// not looked at when `home` has no iCloud folder at all.
pub fn cloud_roots_on_this_mac(home: &Path) -> Vec<CloudRoot> {
    #[cfg(target_os = "macos")]
    {
        use tomakast_module_apps::bundles::{EXTRA_BUNDLES, application_dirs, find_bundles};
        if !home.join("Library/Mobile Documents").is_dir() {
            return Vec::new();
        }
        cloud_roots(
            home,
            &find_bundles(&application_dirs(Some(home)), EXTRA_BUNDLES),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = home;
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mobile(home: &Path) -> PathBuf {
        home.join("Library/Mobile Documents")
    }

    fn make_drive(home: &Path) {
        std::fs::create_dir_all(mobile(home).join("com~apple~CloudDocs")).unwrap();
    }

    #[cfg(target_os = "macos")]
    fn make_documents(home: &Path, folder: &str) -> PathBuf {
        let dir = mobile(home).join(folder).join("Documents");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A bundle `<dir>/<name>.app` whose Info.plist declares `containers`: (id, name, public).
    #[cfg(target_os = "macos")]
    fn app(dir: &Path, name: &str, containers: &[(&str, Option<&str>, bool)]) -> PathBuf {
        let mut entries = String::new();
        for (id, container_name, public) in containers {
            entries += &format!("<key>{id}</key><dict>");
            if let Some(n) = container_name {
                entries += &format!("<key>NSUbiquitousContainerName</key><string>{n}</string>");
            }
            entries +=
                &format!("<key>NSUbiquitousContainerIsDocumentScopePublic</key><{public}/></dict>");
        }
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>NSUbiquitousContainers</key><dict>{entries}</dict></dict></plist>"#
        );
        let bundle = dir.join(format!("{name}.app"));
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        bundle
    }

    #[test]
    fn cloud_drive_comes_first_as_icloud_drive() {
        let home = tempfile::tempdir().unwrap();
        make_drive(home.path());
        let roots = cloud_roots(home.path(), &[]);
        assert_eq!(
            roots,
            vec![CloudRoot {
                path: mobile(home.path()).join("com~apple~CloudDocs"),
                shown: "iCloud Drive".into(),
            }]
        );
    }

    /// No root comes from a home without iCloud Drive, a bundle without an Info.plist, a
    /// private container, a container whose app is not installed, or one without Documents.
    #[test]
    fn what_is_no_cloud_root_is_skipped() {
        // (case, what the home holds and the bundles it returns, roots expected)
        let check = |case: &str, setup: &dyn Fn(&Path) -> Vec<PathBuf>, want: usize| {
            let home = tempfile::tempdir().unwrap();
            let bundles = setup(home.path());
            assert_eq!(cloud_roots(home.path(), &bundles).len(), want, "{case}");
        };
        check("no iCloud Drive folder", &|_| Vec::new(), 0);
        check(
            "a bundle without an Info.plist adds nothing to iCloud Drive",
            &|home| {
                make_drive(home);
                let bundle = home.join("Apps/Bare.app");
                std::fs::create_dir_all(&bundle).unwrap();
                vec![bundle]
            },
            1,
        );
        #[cfg(target_os = "macos")]
        {
            check(
                "a private container and a container without an app",
                &|home| {
                    make_documents(home, "iCloud~private");
                    make_documents(home, "iCloud~orphan");
                    vec![app(home, "Owner", &[("iCloud.private", Some("P"), false)])]
                },
                0,
            );
            check(
                "a container without Documents",
                &|home| {
                    std::fs::create_dir_all(mobile(home).join("iCloud~a")).unwrap();
                    vec![app(home, "A", &[("iCloud.a", Some("A"), true)])]
                },
                0,
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn public_container_of_installed_app_is_a_root_named_by_container_name() {
        let home = tempfile::tempdir().unwrap();
        make_drive(home.path());
        let documents = make_documents(home.path(), "iCloud~md~obsidian");
        let obsidian = app(
            home.path(),
            "Obsidian",
            &[("iCloud.md.obsidian", Some("Obsidian"), true)],
        );
        let roots = cloud_roots(home.path(), &[obsidian]);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].shown, "iCloud Drive");
        assert_eq!(
            roots[1],
            CloudRoot {
                path: documents,
                shown: "iCloud Drive › Obsidian".into(),
            }
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn name_falls_back_to_bundle_name_then_id() {
        let home = tempfile::tempdir().unwrap();
        make_documents(home.path(), "iCloud~com~acme~notes");
        make_documents(home.path(), "iCloud~com~acme~bare");
        // Without a container name the app's own name stands in.
        let notes = app(
            home.path(),
            "Notes Pro",
            &[("iCloud.com.acme.notes", None, true)],
        );
        let roots = cloud_roots(home.path(), &[notes]);
        assert_eq!(roots[0].shown, "iCloud Drive › Notes Pro");
        // With no usable bundle name either, the id's last part.
        assert_eq!(last_part("iCloud.com.acme.bare"), "bare");
        assert_eq!(last_part("iCloud~md~obsidian"), "obsidian");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_container_listed_by_two_bundles_is_taken_once() {
        let home = tempfile::tempdir().unwrap();
        make_documents(home.path(), "iCloud~shared");
        let one = app(
            home.path(),
            "One",
            &[("iCloud.shared", Some("Shared"), true)],
        );
        let two = app(
            home.path(),
            "Two",
            &[("iCloud.shared", Some("Other"), true)],
        );
        let roots = cloud_roots(home.path(), &[one, two]);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].shown, "iCloud Drive › Shared");
    }
}
