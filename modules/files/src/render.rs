//! Large images of files the raster helper does not decode, for the preview (Linux): a PDF's
//! first page, a video's frame, a HEIC, SVG or TIFF picture, drawn by the system's own tools
//! at the preview's size rather than taken from a small thumbnail.
//!
//! - A PDF is drawn by poppler's `pdftoppm`, a video by `ffmpegthumbnailer` (a frame, without
//!   the film strip its thumbnailer entry adds), when they are installed.
//! - Any type, those too, by a freedesktop thumbnailer that takes it
//!   (`<data dir>/thumbnailers/*.thumbnailer`: ffmpegthumbnailer, glycin, evince…), asked
//!   for the size the preview needs, not a thumbnail's.
//!
//! The tool reads the file from its standard input, opened by the module as the thumbnailer
//! opens files (never through a link, never a FIFO or a device), and is told the path
//! `/dev/stdin`. It runs in `bwrap` when that works: the whole disk read-only, only its own
//! output folder writable, no network. It runs in its own process group with [`CPU_LIMIT`] of
//! CPU; the tools tried for one file have [`TIME_LIMIT`] in all, then the one running is
//! killed (the module's searches wait meanwhile). A file no tool drew is not tried again
//! until it changes. What a tool writes is decoded again by the raster helper (see
//! `preview`), never by the daemon.

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long the tools may take for one file, in all; then the one running is killed.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(5);
/// The CPU time a tool may use, set before it starts.
const CPU_LIMIT: Duration = Duration::from_secs(10);
/// Files no tool drew are remembered up to this many; then the memory starts afresh.
const FAILED_CAP: usize = 10_000;
/// How often a running tool is looked at.
const POLL: Duration = Duration::from_millis(10);
/// The path a tool is given for its input: the file is its standard input.
const INPUT_PATH: &str = "/dev/stdin";
const INPUT_URI: &str = "file:///dev/stdin";

/// Draws a file as an image at most `size` pixels on a side (more is allowed: the raster
/// helper shrinks it).
pub(crate) trait Render: Send {
    /// Draws `file`, the file at `path` modified at `mtime`, of type `mime` (a subclass of
    /// each of `parents`), into the new file `out` (PNG or JPEG). An error when no tool takes
    /// the type, or the tools failed.
    #[allow(clippy::too_many_arguments)]
    fn render(
        &mut self,
        file: File,
        path: &Path,
        mtime: i64,
        mime: &str,
        parents: &[String],
        size: u32,
        out: &Path,
    ) -> anyhow::Result<()>;
}

/// A tool that draws files: its command line, with the freedesktop field codes `%i` and `%u`
/// (the input), `%o` (the output) and `%s` (the size) still in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tool {
    /// The types it takes.
    pub mimes: Vec<String>,
    pub exec: Vec<String>,
}

impl Tool {
    /// Poppler's `pdftoppm`, for PDFs: the first page, fitted in `size`, as PNG.
    fn pdftoppm(program: PathBuf) -> Tool {
        let program = program.to_string_lossy().into_owned();
        Tool {
            mimes: vec!["application/pdf".into()],
            // `-singlefile` writes `<prefix>.png`: the prefix is `%o` without `.png`.
            exec: [
                &program,
                "-png",
                "-singlefile",
                "-f",
                "1",
                "-l",
                "1",
                "-scale-to",
                "%s",
                "%i",
                "%p",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    /// `ffmpegthumbnailer`, for videos: a frame, fitted in `size`, as PNG.
    fn ffmpegthumbnailer(program: PathBuf) -> Tool {
        let program = program.to_string_lossy().into_owned();
        Tool {
            mimes: vec!["video/*".into()],
            exec: [&program, "-i", "%i", "-o", "%o", "-s", "%s", "-c", "png"]
                .map(String::from)
                .to_vec(),
        }
    }

    /// Whether it takes `mime`, or one of its `parents`; `video/*` takes every video.
    fn takes(&self, mime: &str, parents: &[String]) -> bool {
        let matches = |m: &str, t: &str| match m.strip_suffix('*') {
            Some(prefix) => t.starts_with(prefix),
            None => m == t,
        };
        self.mimes
            .iter()
            .any(|m| matches(m, mime) || parents.iter().any(|p| matches(m, p)))
    }

    /// Its arguments, the field codes filled in; `None` when it has one this module does
    /// not fill.
    fn args(&self, size: u32, out: &Path) -> Option<Vec<OsString>> {
        let prefix = out.with_extension("");
        self.exec
            .iter()
            .map(|arg| fill(arg, size, out, &prefix))
            .collect()
    }
}

/// `arg` with its field codes filled in: `%i`, `%u`, `%o`, `%s`, `%%` (and `%p`, the output
/// without its extension, for `pdftoppm`); `None` for another.
fn fill(arg: &str, size: u32, out: &Path, prefix: &Path) -> Option<OsString> {
    let mut filled = OsString::new();
    let mut chars = arg.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            filled.push(c.encode_utf8(&mut [0; 4]));
            continue;
        }
        match chars.next()? {
            'i' => filled.push(INPUT_PATH),
            'u' => filled.push(INPUT_URI),
            'o' => filled.push(out),
            'p' => filled.push(prefix),
            's' => filled.push(size.to_string()),
            '%' => filled.push("%"),
            _ => return None,
        }
    }
    Some(filled)
}

/// The tool of a `.thumbnailer` file's `[Thumbnailer Entry]`: its `Exec` and `MimeType`;
/// `None` when it has no command, or its `TryExec` is not installed.
fn parse_thumbnailer(text: &str, installed: impl Fn(&str) -> bool) -> Option<Tool> {
    let mut in_entry = false;
    let (mut exec, mut mimes, mut try_exec) = (None, Vec::new(), None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Thumbnailer Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Exec" => exec = split_exec(value.trim()),
            "TryExec" => try_exec = Some(value.trim().to_string()),
            "MimeType" => {
                mimes = value
                    .split(';')
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(String::from)
                    .collect();
            }
            _ => {}
        }
    }
    let exec = exec.filter(|e: &Vec<String>| !e.is_empty())?;
    let program = try_exec.as_deref().unwrap_or(&exec[0]);
    (!mimes.is_empty() && installed(program)).then_some(Tool { mimes, exec })
}

/// The arguments of an `Exec` line: split at spaces, a double-quoted argument kept whole
/// (`\"`, `\\`, `` \` `` and `\$` escaped in it); `None` when a quote is left open.
fn split_exec(line: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else {
            return Some(args);
        };
        let mut arg = String::new();
        if first == '"' {
            chars.next();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => arg.push(chars.next()?),
                    c => arg.push(c),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                arg.push(c);
            }
        }
        args.push(arg);
    }
}

/// The tools found in the `thumbnailers` folder of each of `data_dirs`, the first first; a
/// file of the same name in a later folder is hidden by the first, as the spec says.
fn thumbnailers(data_dirs: &[PathBuf], installed: impl Fn(&str) -> bool) -> Vec<Tool> {
    let mut seen = std::collections::HashSet::new();
    let mut tools = Vec::new();
    for dir in data_dirs {
        let Ok(entries) = std::fs::read_dir(dir.join("thumbnailers")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "thumbnailer"))
            .collect();
        files.sort();
        for file in files {
            let Some(name) = file.file_name().map(|n| n.to_os_string()) else {
                continue;
            };
            if !seen.insert(name) {
                continue;
            }
            if let Some(tool) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| parse_thumbnailer(&text, &installed))
            {
                tools.push(tool);
            }
        }
    }
    tools
}

/// The program called `name` (a path, or found in `$PATH`), if it is installed.
fn find_program(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        let path = PathBuf::from(name);
        return runnable(&path).then_some(path);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| runnable(p))
}

/// The system's tools, found on the first picture.
pub(crate) struct System {
    tools: Option<Vec<Tool>>,
    /// Whether `bwrap` sandboxes a tool here, tried on the first picture.
    sandbox: Option<bool>,
    /// The files, by path and modification time, no tool drew.
    failed: std::collections::HashSet<(PathBuf, i64)>,
}

impl System {
    pub(crate) fn new() -> System {
        System {
            tools: None,
            sandbox: None,
            failed: Default::default(),
        }
    }

    fn tools(&mut self) -> &[Tool] {
        self.tools.get_or_insert_with(|| {
            let installed = |name: &str| find_program(name).is_some();
            let mut tools: Vec<Tool> = find_program("pdftoppm")
                .map(Tool::pdftoppm)
                .into_iter()
                .chain(find_program("ffmpegthumbnailer").map(Tool::ffmpegthumbnailer))
                .collect();
            tools.extend(thumbnailers(&crate::mime::data_dirs(), installed));
            tracing::debug!(tools = tools.len(), "files: preview tools found");
            tools
        })
    }

    fn sandboxed(&mut self, work: &Path) -> bool {
        *self.sandbox.get_or_insert_with(|| {
            let works = find_program("bwrap").is_some() && {
                let mut probe = Command::new("bwrap");
                probe.args(bwrap_args(work)).arg("true");
                probe
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                run(probe, Duration::from_secs(5)).is_ok()
            };
            if !works {
                tracing::info!("files: no bwrap sandbox here; preview tools run without one");
            }
            works
        })
    }
}

impl Render for System {
    fn render(
        &mut self,
        file: File,
        path: &Path,
        mtime: i64,
        mime: &str,
        parents: &[String],
        size: u32,
        out: &Path,
    ) -> anyhow::Result<()> {
        let key = (path.to_path_buf(), mtime);
        anyhow::ensure!(!self.failed.contains(&key), "no tool drew it before");
        let drawn = self.draw(file, mime, parents, size, out);
        if drawn.is_err() {
            if self.failed.len() >= FAILED_CAP {
                self.failed.clear();
            }
            self.failed.insert(key);
        }
        drawn
    }
}

impl System {
    /// [`Render::render`]'s work: each tool that takes `mime` in turn, until one draws it.
    fn draw(
        &mut self,
        file: File,
        mime: &str,
        parents: &[String],
        size: u32,
        out: &Path,
    ) -> anyhow::Result<()> {
        let deadline = Instant::now() + TIME_LIMIT;
        let tools: Vec<Tool> = self
            .tools()
            .iter()
            .filter(|t| t.takes(mime, parents))
            .cloned()
            .collect();
        anyhow::ensure!(!tools.is_empty(), "no tool draws {mime}");
        let work = out
            .parent()
            .ok_or_else(|| anyhow::anyhow!("no folder for {}", out.display()))?;
        let sandboxed = self.sandboxed(work);
        let mut last = anyhow::anyhow!("no tool ran");
        for tool in tools {
            let Some(args) = tool.args(size, out) else {
                continue;
            };
            let input = file.try_clone()?;
            // The next tool reads from the start.
            {
                use std::io::Seek;
                (&input).seek(std::io::SeekFrom::Start(0))?;
            }
            let mut command = if sandboxed {
                let mut c = Command::new("bwrap");
                c.args(bwrap_args(work)).args(&args);
                c
            } else {
                let mut c = Command::new(&args[0]);
                c.args(&args[1..]);
                c
            };
            command
                .stdin(Stdio::from(input))
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match run(command, left) {
                Ok(()) if out.is_file() => return Ok(()),
                Ok(()) => last = anyhow::anyhow!("{} wrote nothing", tool.exec[0]),
                Err(err) => last = err.context(tool.exec[0].clone()),
            }
        }
        Err(last)
    }
}

/// `bwrap`'s arguments before the command: the disk read-only, `work` writable, a private
/// `/tmp`, `/dev` and `/proc`, no network and nothing else shared, dying with its parent.
fn bwrap_args(work: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--bind",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(work.into());
    args.push(work.into());
    args.extend(["--unshare-all", "--die-with-parent", "--new-session", "--"].map(OsString::from));
    args
}

/// Runs `command` in its own process group with [`CPU_LIMIT`]: `Ok` once it exits with
/// success; killed, with its group, after `limit`.
fn run(mut command: Command, limit: Duration) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    let cpu = CPU_LIMIT.as_secs() as libc::rlim_t;
    command.process_group(0);
    // SAFETY: only `setrlimit`, async-signal-safe, between fork and exec.
    unsafe {
        command.pre_exec(move || {
            let limit = libc::rlimit {
                rlim_cur: cpu,
                rlim_max: cpu,
            };
            if libc::setrlimit(libc::RLIMIT_CPU, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            anyhow::ensure!(status.success(), "exited with {status}");
            return Ok(());
        }
        if started.elapsed() > limit {
            // SAFETY: a signal to the child's own group.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
            anyhow::bail!("killed after {limit:?}");
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exec_lines_split_at_spaces_and_keep_quoted_arguments_whole() {
        assert_eq!(
            split_exec("ffmpegthumbnailer -i %i -o %o -s %s -f").unwrap(),
            [
                "ffmpegthumbnailer",
                "-i",
                "%i",
                "-o",
                "%o",
                "-s",
                "%s",
                "-f"
            ]
        );
        assert_eq!(
            split_exec(r#"/opt/my tool/bin "a \"b\" c"  %u"#).unwrap(),
            ["/opt/my", "tool/bin", r#"a "b" c"#, "%u"]
        );
        assert_eq!(split_exec(r#"x "open"#), None);
        assert_eq!(split_exec("  ").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn field_codes_are_filled_and_unknown_ones_refuse_the_tool() {
        let out = Path::new("/w/out.png");
        let tool = |exec: &[&str]| Tool {
            mimes: vec!["video/mp4".into()],
            exec: exec.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            tool(&["t", "%i", "%u", "-o", "%o", "--size=%s", "100%%"])
                .args(640, out)
                .unwrap(),
            [
                "t",
                "/dev/stdin",
                "file:///dev/stdin",
                "-o",
                "/w/out.png",
                "--size=640",
                "100%"
            ]
            .map(OsString::from)
        );
        assert_eq!(tool(&["t", "%f"]).args(640, out), None);
        let video = Tool::ffmpegthumbnailer("/usr/bin/ffmpegthumbnailer".into());
        assert!(video.takes("video/webm", &[]));
        assert!(!video.takes("audio/mpeg", &[]));
        assert!(!video.exec.iter().any(|a| a == "-f"), "no film strip");
        let pdf = Tool::pdftoppm("/usr/bin/pdftoppm".into());
        let args = pdf.args(1600, out).unwrap();
        assert_eq!(args.last().unwrap(), "/w/out");
        assert!(args.iter().any(|a| a == "1600"));
    }

    #[test]
    fn thumbnailer_files_are_read_and_the_first_folder_wins() {
        let tmp = crate::tempdir();
        let (home, system) = (tmp.path().join("home"), tmp.path().join("usr"));
        for (dir, name, text) in [
            (
                &home,
                "video.thumbnailer",
                "[Thumbnailer Entry]\nExec=mine -s %s %i %o\nMimeType=video/mp4;\n",
            ),
            (
                &system,
                "video.thumbnailer",
                "[Thumbnailer Entry]\nExec=theirs %i %o\nMimeType=video/mp4;\n",
            ),
            (
                &system,
                "glycin.thumbnailer",
                "# c\n[Thumbnailer Entry]\nTryExec=/usr/bin/glycin\nExec=glycin --input %u \
                 --output %o --size %s\nMimeType=image/heif;image/svg+xml;\n[Other]\nExec=no\n",
            ),
            (
                &system,
                "missing.thumbnailer",
                "[Thumbnailer Entry]\nTryExec=absent\nExec=absent %i %o\nMimeType=image/x;\n",
            ),
        ] {
            fs::create_dir_all(dir.join("thumbnailers")).unwrap();
            fs::write(dir.join("thumbnailers").join(name), text).unwrap();
        }
        let tools = thumbnailers(&[home, system], |p| p != "absent");
        let execs: Vec<&str> = tools.iter().map(|t| t.exec[0].as_str()).collect();
        assert_eq!(execs, ["mine", "glycin"]);
        assert!(tools[1].takes("image/svg+xml", &[]));
        assert!(tools[1].takes("image/x-heic", &["image/heif".to_string()]));
        assert!(!tools[1].takes("image/png", &[]));
    }

    /// A tool reads the file as its standard input, from its start, and writes the output;
    /// one that fails or writes nothing hands over to the next.
    #[test]
    fn tools_read_stdin_and_the_next_tries_when_one_fails() {
        let tmp = crate::tempdir();
        let input = tmp.path().join("in.bin");
        fs::write(&input, b"picture").unwrap();
        let out = tmp.path().join("work").join("out.png");
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        let sh = |script: &str| Tool {
            mimes: vec!["video/mp4".into()],
            exec: ["sh", "-c", script, "sh", "%i", "%o"]
                .map(String::from)
                .to_vec(),
        };
        let mut system = System {
            tools: Some(vec![
                sh("head -c 3 >/dev/null; exit 1"),
                sh("true"),
                sh("cat \"$1\" > \"$2\""),
            ]),
            sandbox: Some(false),
            failed: Default::default(),
        };
        let file = File::open(&input).unwrap();
        system
            .render(file, &input, 1, "video/mp4", &[], 640, &out)
            .unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"picture");

        let file = File::open(&input).unwrap();
        let err = system.render(file, &input, 1, "application/pdf", &[], 640, &out);
        assert!(err.is_err(), "no tool takes it");
    }

    /// A file the tools could not draw is not tried again until it changes.
    #[test]
    fn a_file_not_drawn_is_not_tried_again_until_it_changes() {
        let tmp = crate::tempdir();
        let input = tmp.path().join("in.bin");
        fs::write(&input, b"picture").unwrap();
        let out = tmp.path().join("work").join("out.png");
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        let count = tmp.path().join("count");
        let script = format!("echo x >> '{}'; exit 1", count.display());
        let tool = Tool {
            mimes: vec!["video/*".into()],
            exec: ["sh", "-c", &script].map(String::from).to_vec(),
        };
        let mut system = System {
            tools: Some(vec![tool.clone(), tool]),
            sandbox: Some(false),
            failed: Default::default(),
        };
        let mut render = |mtime| {
            let file = File::open(&input).unwrap();
            system.render(file, &input, mtime, "video/webm", &[], 640, &out)
        };
        assert!(render(1).is_err());
        assert!(render(1).is_err());
        let runs = || fs::read_to_string(&count).unwrap().lines().count();
        assert_eq!(runs(), 2, "both tools, once");
        assert!(render(2).is_err());
        assert_eq!(runs(), 4, "changed, it is tried again");
    }

    #[test]
    fn a_tool_that_hangs_is_killed() {
        let mut sleep = Command::new("sh");
        sleep.args(["-c", "sleep 30 & sleep 30"]);
        let started = Instant::now();
        let err = run(sleep, Duration::from_millis(200)).unwrap_err();
        assert!(err.to_string().contains("killed"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A one-page PDF of `width` x `height` points, filled grey.
    fn pdf(width: u32, height: u32) -> Vec<u8> {
        let content = format!("0.5 g 0 0 {width} {height} re f");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents 4 0 R >>"
            ),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (n, object) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{object}\nendobj\n", n + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        out
    }

    /// The system's own tools, where poppler is installed: a PDF's first page is drawn at
    /// the size asked, in the sandbox when `bwrap` works here.
    #[test]
    fn the_system_draws_a_pdf_at_the_size_asked() {
        if find_program("pdftoppm").is_none() {
            eprintln!("no pdftoppm here: skipped");
            return;
        }
        let tmp = crate::tempdir();
        let input = tmp.path().join("paper.pdf");
        fs::write(&input, pdf(300, 600)).unwrap();
        let out = tmp.path().join("work").join("out.png");
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        let mut system = System::new();
        let file = File::open(&input).unwrap();
        system
            .render(file, &input, 1, "application/pdf", &[], 1600, &out)
            .unwrap();
        assert_eq!(image::image_dimensions(&out).unwrap(), (800, 1600));
        eprintln!("sandboxed: {:?}", system.sandbox);
    }
}
