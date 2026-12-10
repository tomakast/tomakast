//! What an application bundle's `Info.plist` says about its iCloud containers (macOS).
//! Elsewhere there are none.

use std::path::Path;

/// An iCloud container an app declares under `NSUbiquitousContainers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// The container's identifier (`iCloud.md.obsidian`).
    pub id: String,
    /// `NSUbiquitousContainerName`: what Finder calls the container's folder.
    pub name: Option<String>,
    /// `NSUbiquitousContainerIsDocumentScopePublic`: whether its `Documents` folder shows in
    /// iCloud Drive.
    pub public: bool,
}

/// The iCloud containers the bundle at `bundle` declares in `Contents/Info.plist`, sorted by
/// id; none when the file is missing or unreadable, and on every OS but macOS. Binary plists
/// are read as well as XML ones.
pub fn ubiquitous_containers(bundle: &Path) -> Vec<Container> {
    #[cfg(target_os = "macos")]
    {
        macos::ubiquitous_containers(bundle)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::path::Path;

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

    use super::Container;

    pub(super) fn ubiquitous_containers(bundle: &Path) -> Vec<Container> {
        let Some(plist) = bundle
            .join("Contents/Info.plist")
            .to_str()
            .map(str::to_owned)
        else {
            return Vec::new();
        };
        autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&plist));
            // SAFETY: a property list's dictionaries have string keys and object values.
            let Ok(info) = (unsafe {
                NSDictionary::<NSString, AnyObject>::dictionaryWithContentsOfURL_error(&url)
            }) else {
                return Vec::new();
            };
            let Some(containers) = dictionary(&info, "NSUbiquitousContainers") else {
                return Vec::new();
            };
            let mut found: Vec<Container> = containers
                .keys()
                .filter_map(|id| {
                    let value = containers.objectForKey(&id)?;
                    let value = value.downcast_ref::<NSDictionary>()?;
                    // SAFETY: a property list's dictionaries have string keys.
                    let value: &NSDictionary<NSString, AnyObject> =
                        unsafe { &*std::ptr::from_ref(value).cast() };
                    Some(Container {
                        id: id.to_string(),
                        name: value
                            .objectForKey(&NSString::from_str("NSUbiquitousContainerName"))
                            .and_then(|n| n.downcast::<NSString>().ok())
                            .map(|n| n.to_string())
                            .filter(|n| !n.is_empty()),
                        public: value
                            .objectForKey(&NSString::from_str(
                                "NSUbiquitousContainerIsDocumentScopePublic",
                            ))
                            .and_then(|n| n.downcast::<NSNumber>().ok())
                            .is_some_and(|n| n.boolValue()),
                    })
                })
                .collect();
            found.sort_by(|a, b| a.id.cmp(&b.id));
            found
        })
    }

    fn dictionary(
        from: &NSDictionary<NSString, AnyObject>,
        key: &str,
    ) -> Option<Retained<NSDictionary<NSString, AnyObject>>> {
        from.objectForKey(&NSString::from_str(key))?
            .downcast::<NSDictionary>()
            .ok()
            // SAFETY: a property list's dictionaries have string keys.
            .map(|d| unsafe { Retained::cast_unchecked(d) })
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn bundle_with(plist: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("Some.app/Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(contents.join("Info.plist"), plist).unwrap();
        dir
    }

    #[test]
    fn containers_are_read_with_their_name_and_publicness() {
        let containers = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>NSUbiquitousContainers</key><dict>
<key>iCloud.b</key><dict>
<key>NSUbiquitousContainerName</key><string>Bee</string>
<key>NSUbiquitousContainerIsDocumentScopePublic</key><true/>
</dict>
<key>iCloud.a</key><dict/>
</dict></dict></plist>"#;
        let without_the_key = r#"<?xml version="1.0"?><plist version="1.0"><dict><key>A</key><string>b</string></dict></plist>"#;
        let cases = [
            (
                "each container of the key",
                containers,
                "Some.app",
                vec![
                    Container {
                        id: "iCloud.a".into(),
                        name: None,
                        public: false,
                    },
                    Container {
                        id: "iCloud.b".into(),
                        name: Some("Bee".into()),
                        public: true,
                    },
                ],
            ),
            (
                "a plist without the key",
                without_the_key,
                "Some.app",
                vec![],
            ),
            ("no plist", without_the_key, "Missing.app", vec![]),
        ];
        for (what, plist, bundle, want) in cases {
            let dir = bundle_with(plist);
            assert_eq!(
                ubiquitous_containers(&dir.path().join(bundle)),
                want,
                "{what}"
            );
        }
    }
}
