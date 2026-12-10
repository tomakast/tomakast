//! The bundled icon set and the monogram drawn when an item has no icon.
//!
//! A theme icon name (`Icon::Named`) is a Lucide icon name (lucide.dev, the
//! catalog pinned by gpui-kit-assets), the same on every OS. A name outside
//! the bundle, an icon that cannot be drawn and no icon at all show a
//! monogram instead: a letter on a neutral rounded square.

use std::collections::HashSet;
use std::sync::OnceLock;

use gpui_kit::AssetSource;
use gpui_kit::assets::AllAssets;

/// The asset source the application registers: the whole Lucide catalog,
/// so a plugin may name any icon in it, and the window controls' own glyphs.
pub fn assets() -> impl AssetSource {
    Bundle
}

/// The glyphs of the settings window's KDE-style controls, drawn as Breeze draws them. They
/// are the window's own: a plugin cannot name them, so they are not listed.
const BREEZE_GLYPHS: [(&str, &str); 4] = [
    (
        "icons/breeze-close.svg",
        include_str!("../assets/breeze/breeze-close.svg"),
    ),
    (
        "icons/breeze-minimize.svg",
        include_str!("../assets/breeze/breeze-minimize.svg"),
    ),
    (
        "icons/breeze-maximize.svg",
        include_str!("../assets/breeze/breeze-maximize.svg"),
    ),
    (
        "icons/breeze-restore.svg",
        include_str!("../assets/breeze/breeze-restore.svg"),
    ),
];

struct Bundle;

impl AssetSource for Bundle {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match BREEZE_GLYPHS.iter().find(|(name, _)| *name == path) {
            Some((_, svg)) => Ok(Some(std::borrow::Cow::Borrowed(svg.as_bytes()))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        AllAssets.list(path)
    }
}

/// The asset path of the bundled icon `name`, if the bundle has it. Only
/// plain Lucide file names (`[a-z0-9-]`) are looked up, so a name never
/// reaches another path of the asset source.
pub(crate) fn bundled_path(name: &str) -> Option<String> {
    static NAMES: OnceLock<HashSet<String>> = OnceLock::new();
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !plain {
        return None;
    }
    let names = NAMES.get_or_init(|| {
        AllAssets
            .list("icons/")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| {
                let name = path.strip_prefix("icons/")?.strip_suffix(".svg")?;
                Some(name.to_string())
            })
            .collect()
    });
    names.contains(name).then(|| format!("icons/{name}.svg"))
}

/// An item's icon, and the text whose monogram is drawn when it has none
/// or it cannot be drawn.
#[derive(Clone, Copy)]
pub(crate) struct IconSpec<'a> {
    pub icon: Option<&'a tomakast_core::Icon>,
    pub monogram: &'a str,
}

/// A monogram's letter: the first letter or digit of `text`, uppercased;
/// nothing when `text` has none.
pub(crate) fn monogram_letter(text: &str) -> Option<String> {
    let c = text.chars().find(|c| c.is_alphanumeric())?;
    Some(c.to_uppercase().collect())
}

#[cfg(test)]
mod tests {
    use super::bundled_path;

    /// A plain Lucide name in the bundle resolves to its SVG, the built-in modules' icons
    /// among them (so they take the theme's text colour instead of the desktop's icon
    /// theme); any other name, or one that would reach another path, resolves to nothing.
    #[test]
    fn only_plain_bundled_names_resolve_to_their_svg() {
        let cases = [
            ("bell", Some("icons/bell.svg")),
            (
                "face-slightly-smiling",
                Some("icons/face-slightly-smiling.svg"),
            ),
            ("search", Some("icons/search.svg")),
            ("settings", Some("icons/settings.svg")),
            ("image", Some("icons/image.svg")),
            ("", None),
            ("no-such-icon", None),
            ("Bell", None),
            ("bell.svg", None),
            ("icons/bell", None),
            ("../icons/bell", None),
            ("..", None),
            ("bell\0", None),
            (" bell", None),
        ];
        for (name, path) in cases {
            assert_eq!(bundled_path(name).as_deref(), path, "{name:?}");
        }
    }
}
