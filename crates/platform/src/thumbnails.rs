//! A file's thumbnail as the system makes it, written to a PNG file: QuickLook Thumbnailing
//! (`QLThumbnailGenerator`) on macOS, which covers every type Finder shows a thumbnail of.
//! Elsewhere there is none.
//!
//! The system's thumbnailer reads the file, never this process. For a file whose contents are
//! not on this Mac (iCloud) it answers with iCloud's own thumbnail, or with none, and does not
//! download the file (measured in `docs/experiments/2026-12-icloud-quicklook-spike.md`,
//! Step 2).

use std::path::Path;
use std::time::Duration;

/// How long [`make`] waits for the system's thumbnail.
pub const JOB_LIMIT: Duration = Duration::from_secs(5);

/// Has the system make the thumbnail of the file at `path`, at most `pixels` on a side, and
/// writes it to `out` as a PNG, through a temp file in its folder (created when missing)
/// renamed over it. Blocks for at most [`JOB_LIMIT`]; never call it on the UI thread.
///
/// An error when the system has no thumbnail of it (a type it cannot thumbnail, a file iCloud
/// keeps none of), answers nothing in time, or `out` cannot be written; `"unsupported"` on
/// every OS but macOS.
pub fn make(path: &Path, pixels: u32, out: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let png = generate(path, pixels)?;
        write(out, &png).map_err(|err| format!("cannot write {}: {err}", out.display()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, pixels, out);
        Err("unsupported".into())
    }
}

/// The PNG bytes of the `.thumbnail` representation of `path` at `pixels`, from the shared
/// generator, waited for at most [`JOB_LIMIT`] (the request is cancelled after that).
#[cfg(target_os = "macos")]
fn generate(path: &Path, pixels: u32) -> Result<Vec<u8>, String> {
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2::AllocAnyThread as _;
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSError, NSString, NSURL};
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
        QLThumbnailGenerator, QLThumbnailRepresentation, QLThumbnailRepresentationType,
    };

    let path = path.to_str().ok_or("the path is not UTF-8")?;
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let side = f64::from(pixels);
        // SAFETY: a freshly allocated request, a file URL and a size; one representation
        // type. Only the full thumbnail: the spike measured this request (no download).
        let request = unsafe {
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                CGSize::new(side, side),
                1.0,
                QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
            )
        };
        let (tx, rx) = mpsc::channel::<Result<Vec<u8>, String>>();
        // Runs on one of the generator's queues; it only encodes the image and sends it.
        let handler = RcBlock::new(
            move |rep: *mut QLThumbnailRepresentation,
                  kind: QLThumbnailRepresentationType,
                  error: *mut NSError| {
                let reply = objc2::rc::autoreleasepool(|_| {
                    // SAFETY: the generator passes a valid representation or null.
                    match unsafe { rep.as_ref() } {
                        // A type icon is not a thumbnail; the launcher draws its own.
                        Some(rep) if kind != QLThumbnailRepresentationType::Icon => {
                            png_of(rep).ok_or_else(|| "cannot encode the thumbnail".into())
                        }
                        // SAFETY: the generator passes a valid error or null.
                        _ => Err(match unsafe { error.as_ref() } {
                            Some(e) => {
                                format!("{} {}: {}", e.domain(), e.code(), e.localizedDescription())
                            }
                            None => "no thumbnail".into(),
                        }),
                    }
                });
                // The receiver is gone once the wait ran out.
                let _ = tx.send(reply);
            },
        );
        // SAFETY: the shared generator; `request` and `handler` are retained by the call.
        let generator = unsafe { QLThumbnailGenerator::sharedGenerator() };
        unsafe {
            generator.generateRepresentationsForRequest_updateHandler(&request, Some(&handler))
        };
        match rx.recv_timeout(JOB_LIMIT) {
            Ok(reply) => reply,
            Err(_) => {
                // SAFETY: the request handed to this generator above.
                unsafe { generator.cancelRequest(&request) };
                Err(format!("no thumbnail within {JOB_LIMIT:?}"))
            }
        }
    })
}

/// The PNG bytes of `rep`'s image.
#[cfg(target_os = "macos")]
fn png_of(rep: &objc2_quick_look_thumbnailing::QLThumbnailRepresentation) -> Option<Vec<u8>> {
    use objc2::AllocAnyThread as _;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::NSDictionary;

    // SAFETY: a representation the generator handed over has an image.
    let cg_image = unsafe { rep.CGImage() };
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg_image);
    // SAFETY: an empty dictionary is a valid property list.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

/// Writes `bytes` to `out` through a temp file in the same folder, renamed over it.
#[cfg(target_os = "macos")]
fn write(out: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = out.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.tomakast-{}", std::process::id()));
    let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, out));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unsupported_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a.png");
        assert_eq!(
            make(Path::new("/tmp/a.pdf"), 256, &out),
            Err("unsupported".into())
        );
        assert!(!out.exists());
    }

    /// A one-page PDF (200 x 300 pt, a red rectangle), with a correct cross-reference table.
    #[cfg(target_os = "macos")]
    fn pdf() -> Vec<u8> {
        let content = b"1 0 0 rg 20 20 160 260 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                content.len(),
                String::from_utf8_lossy(content)
            ),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (n, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", n + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    /// Asks the real system thumbnailer; run by hand (`-- --ignored`).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "asks the system's QuickLook service"]
    fn quicklook_makes_png_for_a_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("page.pdf");
        std::fs::write(&file, pdf()).unwrap();
        let out = dir.path().join("thumbs/page.png");
        make(&file, 256, &out).unwrap();

        let png = std::fs::read(&out).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        let (width, height) = (side(16), side(20));
        eprintln!("thumbnail: {width}x{height} px at {}", out.display());
        // The page's shape, the long side at the size asked.
        assert_eq!(height, 256, "{width}x{height}");
        assert!((150..=190).contains(&width), "{width}x{height}");
        // Only the thumbnail is left: the temp file was renamed.
        let names: Vec<_> = std::fs::read_dir(out.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["page.png"]);

        // A file that is not there has none, and nothing is written.
        let none = dir.path().join("thumbs/none.png");
        assert!(make(&dir.path().join("gone.pdf"), 256, &none).is_err());
        assert!(!none.exists());
    }
}
