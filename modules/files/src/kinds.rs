//! The kind of a file, from its extension: the table behind the Kind filter.

use std::ffi::OsStr;
use std::path::Path;

/// What a file is, for filtering. Stored as one byte in the index and its snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FileKind {
    Folder,
    Document,
    Pdf,
    Image,
    Video,
    Audio,
    Archive,
    Spreadsheet,
    Presentation,
    TextCode,
    Other,
}

impl FileKind {
    /// The kind stored by `as u8`; `None` for a byte that is no kind.
    pub fn from_u8(byte: u8) -> Option<FileKind> {
        const ALL: [FileKind; 11] = [
            FileKind::Folder,
            FileKind::Document,
            FileKind::Pdf,
            FileKind::Image,
            FileKind::Video,
            FileKind::Audio,
            FileKind::Archive,
            FileKind::Spreadsheet,
            FileKind::Presentation,
            FileKind::TextCode,
            FileKind::Other,
        ];
        ALL.get(byte as usize).copied()
    }
}

/// The kind of a file name, from its last extension, in any case; none or unknown is `Other`.
pub fn kind_of_name(name: &OsStr) -> FileKind {
    let Some(ext) = Path::new(name).extension().and_then(OsStr::to_str) else {
        return FileKind::Other;
    };
    let is = |list: &[&str]| list.iter().any(|known| known.eq_ignore_ascii_case(ext));
    if is(&["pdf"]) {
        FileKind::Pdf
    } else if is(&[
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "tif", "tiff", "bmp", "svg", "ico",
        "raw", "cr2", "nef", "arw", "dng", "psd", "avif",
    ]) {
        FileKind::Image
    } else if is(&[
        "mp4", "mov", "m4v", "avi", "mkv", "webm", "wmv", "flv", "mpg", "mpeg", "3gp",
    ]) {
        FileKind::Video
    } else if is(&[
        "mp3", "m4a", "wav", "flac", "aac", "ogg", "oga", "opus", "aif", "aiff", "wma", "mid",
        "midi",
    ]) {
        FileKind::Audio
    } else if is(&[
        "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "zst", "dmg", "iso", "cab", "lz",
    ]) {
        FileKind::Archive
    } else if is(&["xls", "xlsx", "xlsm", "csv", "tsv", "numbers", "ods"]) {
        FileKind::Spreadsheet
    } else if is(&["ppt", "pptx", "pps", "ppsx", "key", "odp"]) {
        FileKind::Presentation
    } else if is(&["doc", "docx", "rtf", "odt", "pages", "epub", "wpd"]) {
        FileKind::Document
    } else if is(&[
        "txt", "md", "tex", "rs", "go", "py", "js", "mjs", "ts", "tsx", "jsx", "c", "h", "cc",
        "cpp", "hpp", "m", "mm", "swift", "java", "kt", "rb", "php", "cs", "lua", "sh", "zsh",
        "fish", "bash", "pl", "sql", "html", "htm", "css", "scss", "json", "yaml", "yml", "toml",
        "xml", "ini", "cfg", "conf", "log", "lock", "wit", "zig", "dart", "scala", "ex", "exs",
        "hs", "vue", "svelte",
    ]) {
        FileKind::TextCode
    } else {
        FileKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn kind_table() {
        let k = |n: &str| kind_of_name(OsStr::new(n));
        assert_eq!(k("report.PDF"), FileKind::Pdf);
        assert_eq!(k("a.tar.gz"), FileKind::Archive);
        assert_eq!(k("x.heic"), FileKind::Image);
        assert_eq!(k("main.rs"), FileKind::TextCode);
        assert_eq!(k("deck.key"), FileKind::Presentation);
        assert_eq!(k("sheet.numbers"), FileKind::Spreadsheet);
        assert_eq!(k("notes.pages"), FileKind::Document);
        assert_eq!(k("noext"), FileKind::Other);
        // A leading dot is part of the name, not an extension.
        assert_eq!(k(".gitignore"), FileKind::Other);
        assert_eq!(k(".zip"), FileKind::Other);
        assert_eq!(k("A.TAR.GZ"), FileKind::Archive);
        assert_eq!(k("a."), FileKind::Other);
    }
}
