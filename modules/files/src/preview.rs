//! What the launcher's own preview of a file or folder shows (Linux, and macOS with
//! `[files] builtin_preview` on; otherwise macOS hands the file to Quick Look).
//!
//! An image is shown as a PNG rendition the `tomakast-raster` helper shrinks, under the
//! thumbnailer's bounds, into `<data_dir>/previews`; text (by MIME type) as its first
//! 200 KiB; a folder as its entries. A PDF, a video, or an image the helper does not decode
//! (HEIC, SVG, TIFF…) is drawn at the preview's size by a system tool on Linux
//! ([`render`](crate::render)), and that picture made a rendition the same way; failing
//! that, it is the freedesktop `xx-large`, `x-large` or `large` thumbnail the screen's tiles
//! or another app made. Anything else, or a file not downloaded, is its type icon (the
//! presenter adds the size and dates). Files are opened as the thumbnailer opens them
//! ([`open_regular`](crate::thumbs::open_regular)): never through a link, never a FIFO or a
//! device.

// The module answers previews on Linux and macOS only; the tests run everywhere.
#![cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]

use std::fs::Metadata;
use std::path::Path;

use tomakast_core::PreviewBody;

use crate::mime::MimeDb;
use crate::thumbs::{Decode, Thumbs};

/// At most this many bytes of a text file are shown.
pub(crate) const MAX_TEXT_BYTES: usize = 200 * 1024;
/// At most this many entries of a folder are shown.
pub(crate) const MAX_ENTRIES: usize = 500;
/// The longest side of an image's rendition, in pixels.
pub(crate) const MAX_SIDE: u32 = 1600;
/// A folder is read up to this many entries (those shown are sorted among them).
const MAX_LISTED: usize = 100_000;
/// The renditions are kept under this many bytes, the oldest deleted first.
const RENDITIONS_CAP: u64 = 100 * 1024 * 1024;

/// What a body is built from.
pub(crate) struct Sources<'a> {
    pub mime: &'a MimeDb,
    /// The freedesktop thumbnails, once the module started.
    pub thumbs: Option<&'a Thumbs>,
    /// Where image renditions are kept: `<data_dir>/previews`.
    pub renditions: &'a Path,
    /// Shrinks an image to [`MAX_SIDE`] (the raster helper; in unit tests, this process).
    pub decoder: &'a mut dyn Decode,
    /// Draws a PDF, a video or another picture the decoder does not read (the system's
    /// tools; in unit tests, a stand-in).
    #[cfg(target_os = "linux")]
    pub renderer: &'a mut dyn crate::render::Render,
    /// `[files] hidden`: a folder's dot entries are listed only when it is on, as the index
    /// holds them only then.
    pub hidden: bool,
}

/// The body of the preview of the entry at `path`, whose own metadata (a link not followed)
/// is `meta`. A `dataless` entry (not downloaded) is never read: it is [`PreviewBody::Info`].
pub(crate) fn body(
    path: &Path,
    meta: &Metadata,
    dataless: bool,
    sources: &mut Sources<'_>,
) -> PreviewBody {
    let is_dir = meta.is_dir();
    let kind = path.file_name().filter(|_| !is_dir).and_then(|name| {
        sources
            .mime
            .mime_of(name)
            .map(str::to_string)
            .or_else(|| by_kind(name).map(str::to_string))
    });
    let info = |mime: &MimeDb| PreviewBody::Info(mime.icon_of(kind.as_deref(), is_dir));
    if dataless {
        return info(sources.mime);
    }
    if is_dir {
        return entries(path, sources.hidden)
            .map_or_else(|| info(sources.mime), PreviewBody::Entries);
    }
    let Some(kind) = kind.as_deref().filter(|_| meta.is_file()) else {
        return info(sources.mime);
    };
    if is_text(sources.mime, kind) {
        return text(path).map_or_else(|| info(sources.mime), PreviewBody::Text);
    }
    let mtime = crate::index::mtime_secs(meta);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(png) = rendition(path, mtime, sources) {
        return PreviewBody::Image(png);
    }
    let thumbnailed =
        ["image/", "video/"].iter().any(|m| kind.starts_with(m)) || kind == "application/pdf";
    #[cfg(target_os = "linux")]
    if thumbnailed && let Some(png) = drawn(path, kind, mtime, sources) {
        return PreviewBody::Image(png);
    }
    if thumbnailed
        && let Some(thumb) = sources
            .thumbs
            .and_then(|thumbs| thumbs.cached_for_preview(path, mtime))
    {
        return PreviewBody::Image(thumb);
    }
    info(sources.mime)
}

/// The MIME type a file called `name` is shown as where the system has no MIME database
/// (macOS): text, PDF, image or video by the Kind filter's table of extensions; `None` for
/// the rest. Elsewhere `None`: the database knows these.
fn by_kind(name: &std::ffi::OsStr) -> Option<&'static str> {
    use crate::kinds::{FileKind, kind_of_name};
    if !cfg!(target_os = "macos") {
        return None;
    }
    match kind_of_name(name) {
        FileKind::TextCode => Some("text/plain"),
        FileKind::Pdf => Some("application/pdf"),
        FileKind::Image => Some("image/x-generic"),
        FileKind::Video => Some("video/x-generic"),
        _ => None,
    }
}

/// Whether files of type `mime` are shown as text: `text/*`, or a subclass of one.
fn is_text(db: &MimeDb, mime: &str) -> bool {
    mime.starts_with("text/") || db.parents_of(mime).iter().any(|p| p.starts_with("text/"))
}

/// The first [`MAX_TEXT_BYTES`] of the regular file at `path`, when they are UTF-8 (a
/// character the cap cuts is left out); `None` when it cannot be read or is not UTF-8.
fn text(path: &Path) -> Option<String> {
    use std::io::Read;

    let (file, _) = crate::thumbs::open_regular(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_TEXT_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    let capped = bytes.len() == MAX_TEXT_BYTES;
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        // Only a character the cap cut in two: what comes before it is the text.
        Err(err) if capped && err.utf8_error().error_len().is_none() => {
            let valid = err.utf8_error().valid_up_to();
            let mut bytes = err.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

/// The names in the folder at `path`: its folders, then the rest, each in name order (case
/// ignored), the first [`MAX_ENTRIES`]; names starting with a dot only when `hidden`. A link
/// in it is listed as what it is, not followed.
fn entries(path: &Path, hidden: bool) -> Option<Vec<String>> {
    let mut found: Vec<(bool, String, String)> = std::fs::read_dir(path)
        .ok()?
        .flatten()
        .filter(|entry| hidden || !entry.file_name().as_encoded_bytes().starts_with(b"."))
        .take(MAX_LISTED)
        .map(|entry| {
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            let name = crate::names::display_name(&entry.file_name());
            (!is_dir, name.to_lowercase(), name)
        })
        .collect();
    found.sort_unstable();
    Some(
        found
            .into_iter()
            .take(MAX_ENTRIES)
            .map(|(_, _, name)| name)
            .collect(),
    )
}

/// The rendition of the image at `path` (PNG, JPEG, WebP or GIF, as the grid's thumbnails),
/// at most [`MAX_SIDE`] on a side, made by the raster helper under the thumbnailer's bounds
/// (a regular file of at most 50 MB modified at `mtime`) and kept, by path and `mtime`, under
/// `sources.renditions`, pruned by last use; `None` when it cannot be made.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rendition(path: &Path, mtime: i64, sources: &mut Sources<'_>) -> Option<std::path::PathBuf> {
    if mtime == 0 || !crate::thumbs::decodable(path) {
        return None;
    }
    let out = sources
        .renditions
        .join(crate::thumbs::cache_name(path, mtime));
    if kept(&out) {
        return Some(out);
    }
    match crate::thumbs::render(path, mtime, &out, &mut *sources.decoder, MAX_SIDE) {
        Ok(()) => {
            crate::thumbs::prune(sources.renditions, RENDITIONS_CAP);
            Some(out)
        }
        Err(err) => {
            tracing::debug!(%err, path = %path.display(), "files: no preview image");
            None
        }
    }
}

/// Whether the rendition `out` was made before; it is marked used.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn kept(out: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(out) else {
        return false;
    };
    // Pruned by last use, as the grid's thumbnails.
    meta.is_file() && {
        crate::thumbs::mark_used(out, &meta);
        true
    }
}

/// The rendition of the file at `path`, of type `mime`, modified at `mtime`, drawn by
/// `sources.renderer` at [`MAX_SIDE`] and made a rendition by the decoder, as an image's is:
/// kept by path and `mtime` under `sources.renditions`. `None` when no tool draws it.
#[cfg(target_os = "linux")]
fn drawn(
    path: &Path,
    mime: &str,
    mtime: i64,
    sources: &mut Sources<'_>,
) -> Option<std::path::PathBuf> {
    if mtime == 0 {
        return None;
    }
    let out = sources
        .renditions
        .join(crate::thumbs::cache_name(path, mtime));
    if kept(&out) {
        return Some(out);
    }
    match draw(path, mime, mtime, &out, sources) {
        Ok(()) => {
            crate::thumbs::prune(sources.renditions, RENDITIONS_CAP);
            Some(out)
        }
        Err(err) => {
            tracing::debug!(%err, path = %path.display(), "files: not drawn for the preview");
            None
        }
    }
}

/// [`drawn`]'s work: the file opened as the thumbnailer opens it, drawn into a private
/// folder of its own under the renditions, removed after.
#[cfg(target_os = "linux")]
fn draw(
    path: &Path,
    mime: &str,
    mtime: i64,
    out: &Path,
    sources: &mut Sources<'_>,
) -> anyhow::Result<()> {
    use std::io::Read;
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static WORK: AtomicU64 = AtomicU64::new(0);

    /// Removes the folder as it goes.
    struct Work(std::path::PathBuf);
    impl Drop for Work {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let (file, meta) = crate::thumbs::open_regular(path)?;
    anyhow::ensure!(
        crate::index::mtime_secs(&meta) == mtime,
        "changed since it was indexed"
    );
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(sources.renditions)?;
    let work = Work(sources.renditions.join(format!(
        ".draw.tomakast-{}-{}",
        std::process::id(),
        WORK.fetch_add(1, Ordering::Relaxed)
    )));
    std::fs::DirBuilder::new().mode(0o700).create(&work.0)?;
    let picture = work.0.join("out.png");
    let parents = sources.mime.parents_of(mime);
    sources
        .renderer
        .render(file, path, mtime, mime, &parents, MAX_SIDE, &picture)?;
    let (file, _) = crate::thumbs::open_regular(&picture)?;
    let mut bytes = Vec::new();
    file.take(crate::thumbs::MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= crate::thumbs::MAX_BYTES,
        "the tool's picture is over 50 MB"
    );
    crate::thumbs::render_bytes(bytes, path, mtime, out, &mut *sources.decoder, MAX_SIDE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use tomakast_core::Icon;

    use crate::thumbs::InProcess;

    struct Env {
        tmp: tempfile::TempDir,
        mime: MimeDb,
        #[cfg(target_os = "linux")]
        renderer: std::cell::RefCell<Drawer>,
    }

    /// Stands in for the system's tools: draws a `width` x `height` picture of any PDF or
    /// video (or fails, with `width` 0), and counts the files it was asked for.
    #[cfg(target_os = "linux")]
    #[derive(Default)]
    struct Drawer {
        width: u32,
        height: u32,
        asked: Vec<String>,
    }

    #[cfg(target_os = "linux")]
    impl crate::render::Render for Drawer {
        fn render(
            &mut self,
            mut file: fs::File,
            _path: &Path,
            _mtime: i64,
            mime: &str,
            _parents: &[String],
            size: u32,
            out: &Path,
        ) -> anyhow::Result<()> {
            use std::io::Read;
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            self.asked.push(format!("{mime} {text} {size}"));
            anyhow::ensure!(self.width > 0, "no tool");
            image::RgbaImage::new(self.width, self.height).save(out)?;
            Ok(())
        }
    }

    impl Env {
        fn new() -> Env {
            let tmp = crate::tempdir();
            let dir = tmp.path().join("mime");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("globs2"),
                "50:image/png:*.png\n50:text/plain:*.txt\n50:application/x-shellscript:*.sh\n\
                 50:application/pdf:*.pdf\n50:video/mp4:*.mp4\n50:audio/mpeg:*.mp3\n",
            )
            .unwrap();
            fs::write(
                dir.join("subclasses"),
                "application/x-shellscript text/plain\n",
            )
            .unwrap();
            let mime = MimeDb::from_mime_dirs(&[dir])
                .with_icon_lookup(|name| Some(PathBuf::from(format!("/icons/{name}.svg"))));
            Env {
                tmp,
                mime,
                #[cfg(target_os = "linux")]
                renderer: Default::default(),
            }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.tmp.path().join("files").join(rel)
        }

        fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn body(&self, path: &Path, dataless: bool) -> PreviewBody {
            self.body_with(path, dataless, false)
        }

        /// `body` with `[files] hidden` given.
        fn body_with(&self, path: &Path, dataless: bool, hidden: bool) -> PreviewBody {
            let meta = fs::symlink_metadata(path).unwrap();
            let renditions = self.tmp.path().join("previews");
            body(
                path,
                &meta,
                dataless,
                &mut Sources {
                    mime: &self.mime,
                    thumbs: None,
                    renditions: &renditions,
                    decoder: &mut InProcess,
                    #[cfg(target_os = "linux")]
                    renderer: &mut *self.renderer.borrow_mut(),
                    hidden,
                },
            )
        }
    }

    fn info(name: &str) -> PreviewBody {
        PreviewBody::Info(Icon::File(format!("/icons/{name}.svg").into()))
    }

    #[test]
    fn preview_of_text_is_capped_at_200_kib() {
        let env = Env::new();
        // Three bytes a character: the cut falls inside one, which is left out.
        let long = "€".repeat(MAX_TEXT_BYTES / 3 + 10);
        let file = env.write("long.txt", long.as_bytes());
        let PreviewBody::Text(text) = env.body(&file, false) else {
            panic!("not text");
        };
        assert_eq!(text.len(), MAX_TEXT_BYTES / 3 * 3);
        assert!(text.chars().all(|c| c == '€'));

        let short = env.write("short.txt", "héllo\n".as_bytes());
        assert_eq!(env.body(&short, false), PreviewBody::Text("héllo\n".into()));
        // A subclass of text/plain is text too.
        let script = env.write("run.sh", b"echo hi\n");
        assert_eq!(
            env.body(&script, false),
            PreviewBody::Text("echo hi\n".into())
        );
    }

    #[test]
    fn preview_of_non_utf8_text_is_info() {
        let env = Env::new();
        let bad = env.write("bad.txt", b"ok \xff\xfe ok");
        assert_eq!(env.body(&bad, false), info("text-plain"));
        // A file that ends inside a character, short of the cap, is not cut text.
        let cut = env.write("cut.txt", &"€".as_bytes()[..2]);
        assert_eq!(env.body(&cut, false), info("text-plain"));
    }

    #[test]
    fn preview_of_folder_lists_folders_first_capped_at_500() {
        let env = Env::new();
        let dir = env.path("many");
        for n in 0..300 {
            fs::create_dir_all(dir.join(format!("dir{n:03}"))).unwrap();
            fs::write(dir.join(format!("file{n:03}.txt")), b"x").unwrap();
        }
        fs::write(dir.join("Zed.txt"), b"x").unwrap();
        fs::create_dir_all(dir.join("Alpha")).unwrap();
        let PreviewBody::Entries(entries) = env.body(&dir, false) else {
            panic!("not entries");
        };
        assert_eq!(entries.len(), MAX_ENTRIES);
        let mut expected = vec!["Alpha".to_string()];
        expected.extend((0..300).map(|n| format!("dir{n:03}")));
        expected.extend((0..199).map(|n| format!("file{n:03}.txt")));
        assert_eq!(entries, expected);

        let empty = env.path("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(env.body(&empty, false), PreviewBody::Entries(Vec::new()));
    }

    /// Dot entries are left out as the index leaves them out: unless `[files] hidden` is on.
    #[test]
    fn preview_of_folder_hides_dot_entries_unless_hidden_is_on() {
        let env = Env::new();
        let dir = env.path("dots");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join(".env"), b"x").unwrap();
        fs::write(dir.join("readme.txt"), b"x").unwrap();
        let names =
            |list: &[&str]| PreviewBody::Entries(list.iter().map(|n| n.to_string()).collect());
        assert_eq!(env.body(&dir, false), names(&["src", "readme.txt"]));
        assert_eq!(
            env.body_with(&dir, false, true),
            names(&[".git", "src", ".env", "readme.txt"])
        );
    }

    /// A file not downloaded is never read, whatever its type.
    #[test]
    fn dataless_is_info_unread() {
        let env = Env::new();
        let text = env.write("cloud.txt", b"here");
        assert_eq!(env.body(&text, true), info("text-plain"));
        let dir = env.path("cloud");
        fs::create_dir_all(dir.join("inner")).unwrap();
        assert!(matches!(env.body(&dir, true), PreviewBody::Info(_)));
    }

    /// Nothing but a regular file is read: a link is not followed, a FIFO not opened.
    #[test]
    fn links_and_fifos_are_info() {
        let env = Env::new();
        let target = env.write("target.txt", b"secret");
        let link = env.path("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(env.body(&link, false), info("text-plain"));
        let fifo = env.path("pipe.txt");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(env.body(&fifo, false), info("text-plain"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn preview_of_an_image_is_a_bounded_rendition() {
        let env = Env::new();
        let pic = env.path("big.png");
        fs::create_dir_all(pic.parent().unwrap()).unwrap();
        image::RgbaImage::new(3200, 800).save(&pic).unwrap();
        let PreviewBody::Image(png) = env.body(&pic, false) else {
            panic!("not an image");
        };
        assert!(png.starts_with(env.tmp.path().join("previews")));
        assert_eq!(image::image_dimensions(&png).unwrap(), (MAX_SIDE, 400));
        // Asked again, the rendition is reused.
        let modified = fs::metadata(&png).unwrap().modified().unwrap();
        assert_eq!(env.body(&pic, false), PreviewBody::Image(png.clone()));
        assert_eq!(fs::metadata(&png).unwrap().modified().unwrap(), modified);
    }

    /// A PDF or video is drawn at the preview's size by a system tool, from its bytes, and
    /// made a bounded rendition; drawn once, it is kept.
    #[cfg(target_os = "linux")]
    #[test]
    fn preview_of_a_pdf_is_drawn_large() {
        let env = Env::new();
        *env.renderer.borrow_mut() = Drawer {
            width: 2000,
            height: 4000,
            asked: Vec::new(),
        };
        let pdf = env.write("paper.pdf", b"%PDF");
        let PreviewBody::Image(png) = env.body(&pdf, false) else {
            panic!("not an image");
        };
        assert!(png.starts_with(env.tmp.path().join("previews")));
        assert_eq!(image::image_dimensions(&png).unwrap(), (800, MAX_SIDE));
        assert_eq!(
            env.body(&pdf, false),
            PreviewBody::Image(png.clone()),
            "kept"
        );
        let movie = env.write("movie.mp4", b"frames");
        assert!(matches!(env.body(&movie, false), PreviewBody::Image(_)));
        assert_eq!(
            env.renderer.borrow().asked,
            [
                format!("application/pdf %PDF {MAX_SIDE}"),
                format!("video/mp4 frames {MAX_SIDE}"),
            ]
        );
        // Its work folder is gone.
        let left: Vec<_> = fs::read_dir(env.tmp.path().join("previews"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_type().unwrap().is_dir())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// No tool, a file not downloaded, or a type that is not a picture: nothing is drawn.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_pictures_on_disk_are_drawn() {
        let env = Env::new();
        let pdf = env.write("paper.pdf", b"%PDF");
        assert_eq!(env.body(&pdf, false), info("application-pdf"));
        assert_eq!(env.renderer.borrow().asked.len(), 1, "asked, and failed");
        env.renderer.borrow_mut().width = 10;
        env.renderer.borrow_mut().height = 10;
        assert!(matches!(env.body(&pdf, true), PreviewBody::Info(_)));
        let song = env.write("song.mp3", b"id3");
        assert!(matches!(env.body(&song, false), PreviewBody::Info(_)));
        assert_eq!(env.renderer.borrow().asked.len(), 1);
    }
}
