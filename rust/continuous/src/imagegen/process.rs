//! Accept a structured thread.started or a bounded, initial CLI banner.
//! In particular, an echoed prompt containing "session id:" is not a session.
use super::*;
use hakimi_continuous::image_request;
use nix::{
    fcntl::{fcntl, FcntlArg, OFlag},
    sys::signal::{killpg, Signal},
    unistd::Pid,
};
use std::{
    collections::HashSet,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = killpg(Pid::from_raw(self.0.id() as i32), Signal::SIGKILL);
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn output(
    home: &Path,
    session: &str,
    started: SystemTime,
) -> Result<Option<(PathBuf, u64, SystemTime)>> {
    let dir = home.join("generated_images").join(session);
    if !dir.exists() {
        return Ok(None);
    }
    if dir.canonicalize().ok().as_ref() != Some(&dir) {
        return Err("invalid_image_directory");
    }
    let mut rows = Vec::new();
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)
        .map_err(|_| "image_directory_failed")?
        .take(257)
    {
        let entry = entry.map_err(|_| "image_directory_failed")?;
        let meta = entry.metadata().map_err(|_| "image_metadata_failed")?;
        let modified = meta.modified().map_err(|_| "image_metadata_failed")?;
        if !meta.is_file() || modified < started {
            continue;
        }
        rows.push(json!({"name":entry.file_name().to_string_lossy(),"size":meta.len(),"mtimeMs":modified.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()*1000.0}));
        files.push((entry.path(), meta.len(), modified));
    }
    if files.len() > 256 {
        return Err("image_output_limit");
    }
    Ok(image_request::latest_png(&rows).map(|i| files.swap_remove(i)))
}

// Drain both pipes even after the initial metadata was captured. Keep no
// unbounded log and never scan user/model text for a session identifier.
fn drain(stream: &mut impl Read, capture: &mut Vec<u8>, limit: usize) -> Result<()> {
    let mut buffer = [0; 8192];
    for _ in 0..32 {
        let n = match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(_) => return Err("imagegen_pipe_failed"),
        };
        capture.extend_from_slice(&buffer[..n.min(limit.saturating_sub(capture.len()))]);
    }
    Ok(())
}

fn json_id(capture: &[u8]) -> Option<String> {
    let end = capture.iter().position(|&b| b == b'\n')?;
    let record = serde_json::from_slice::<Value>(&capture[..end]).ok()?;
    if record["type"] != "thread.started" {
        return None;
    }
    let sid = record["thread_id"].as_str()?;
    (image_request::session_id(&format!("session id: {sid}")) == Some(sid)).then(|| sid.to_owned())
}

fn banner_id(capture: &[u8]) -> Option<String> {
    let end = capture.iter().rposition(|&b| b == b'\n')?;
    // Decode one complete line at a time. Binary diagnostics after the banner
    // must never invalidate metadata that was already accepted.
    let mut lines = capture[..end].split(|&b| b == b'\n').map(|bytes| {
        std::str::from_utf8(bytes.strip_suffix(b"\r").unwrap_or(bytes)).unwrap_or_default()
    });
    let version = lines.next()?.strip_prefix("OpenAI Codex v")?;
    let version = version
        .strip_suffix(" (research preview)")
        .unwrap_or(version);
    if version.split('.').count() != 3
        || !version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    for line in lines.take(12) {
        if let Some(sid) = line.strip_prefix("session id: ") {
            return (sid.len() == 36
                && sid.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                }))
            .then(|| sid.to_owned());
        }
        if line != "--------"
            && ![
                "workdir: ",
                "model: ",
                "provider: ",
                "approval: ",
                "sandbox: ",
                "reasoning effort: ",
                "reasoning summaries: ",
            ]
            .iter()
            .any(|prefix| line.starts_with(*prefix))
        {
            break;
        }
    }
    None
}

// A shared Codex home may contain pre-existing sessions, or other invocations
// can be in flight. Only claim a fresh session once and only unlink new PNGs.
static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
struct Output {
    path: PathBuf,
    started: SystemTime,
}
impl Output {
    fn claim(
        path: PathBuf,
        existing: &HashSet<std::ffi::OsString>,
        started: SystemTime,
    ) -> Result<Self> {
        let mut active = ACTIVE.lock().map_err(|_| "imagegen_busy")?;
        if existing.contains(path.file_name().ok_or("invalid_imagegen_session")?)
            || active.contains(&path)
        {
            return Err("imagegen_session_conflict");
        }
        active.push(path.clone());
        Ok(Self { path, started })
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        if self.path.canonicalize().as_ref().ok() == Some(&self.path) {
            if let Ok(entries) = fs::read_dir(&self.path) {
                for entry in entries.flatten().take(257) {
                    let path = entry.path();
                    if !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                    {
                        continue;
                    }
                    if entry.metadata().is_ok_and(|m| {
                        m.is_file()
                            && m.nlink() == 1
                            && m.modified().is_ok_and(|t| t >= self.started)
                    }) {
                        let _ = fs::remove_file(path);
                    }
                }
                let _ = fs::remove_dir(&self.path);
            }
        }
        if let Ok(mut active) = ACTIVE.lock() {
            active.retain(|p| p != &self.path)
        }
    }
}

pub(super) fn run(
    root: &Path,
    binary: &Path,
    request: &Value,
    refs: &[Value],
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    let home = root.join("imagegen-codex");
    if !home.exists() {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&home)
            .map_err(|_| "imagegen_home_failed")?;
    }
    if home.canonicalize().ok().as_ref() != Some(&home) {
        return Err("imagegen_home_failed");
    }
    let dir = root.join(crate::http_console::random_hex::<16>()?);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| "imagegen_workspace_failed")?;
    let workspace = Workspace(dir);
    let dir = &workspace.0;
    let mut cmd = Command::new(binary);
    cmd.current_dir(dir)
        .env_clear()
        .process_group(0)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("CODEX_HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("TZ", "Asia/Shanghai")
        .args([
            "exec",
            "--skip-git-repo-check",
            "--json",
            "--ephemeral",
            "-s",
            "read-only",
        ]);
    let mut mimes = Vec::new();
    for (i, image) in refs.iter().enumerate() {
        check()?;
        let bytes = decode(image)?;
        let kind = mime(&bytes)?;
        let ext = match kind {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            _ => return Err("unsupported_reference"),
        };
        let name = format!("ref_{}.{ext}", i + 1);
        fs::write(dir.join(&name), bytes).map_err(|_| "image_reference_failed")?;
        cmd.arg("-i").arg(name);
        mimes.push(kind);
    }
    // An unlinked, rewound file avoids a blocking pipe writer on cancellation.
    let path = dir.join("input");
    fs::write(&path, image_request::envelope(request, &mimes)).map_err(|_| "image_input_failed")?;
    let input = fs::File::open(&path).map_err(|_| "image_input_failed")?;
    fs::remove_file(path).map_err(|_| "image_input_failed")?;
    cmd.arg("-")
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let generated = home.join("generated_images");
    let existing = if generated.exists() {
        if generated.canonicalize().ok().as_ref() != Some(&generated) {
            return Err("invalid_image_directory");
        }
        fs::read_dir(&generated)
            .map_err(|_| "image_directory_failed")?
            .map(|item| item.map(|e| e.file_name()))
            .collect::<std::io::Result<HashSet<_>>>()
            .map_err(|_| "image_directory_failed")?
    } else {
        HashSet::new()
    };
    check()?;
    let started = SystemTime::now();
    let mut session = None;
    let mut child = Worker(cmd.spawn().map_err(|_| "imagegen_spawn_failed")?);
    let mut stdout = child.0.stdout.take().ok_or("imagegen_pipe_failed")?;
    let mut stderr = child.0.stderr.take().ok_or("imagegen_pipe_failed")?;
    let nonblocking = FcntlArg::F_SETFL(OFlag::O_NONBLOCK);
    fcntl(&stdout, nonblocking).map_err(|_| "imagegen_pipe_failed")?;
    fcntl(&stderr, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).map_err(|_| "imagegen_pipe_failed")?;
    let mut json = Vec::new();
    let mut banner = Vec::new();
    let mut previous = None;
    let mut capture = || -> Result<Option<String>> {
        drain(&mut stdout, &mut json, 64_000)?;
        drain(&mut stderr, &mut banner, 8192)?;
        Ok(json_id(&json).or_else(|| banner_id(&banner)))
    };
    loop {
        let status = child.0.try_wait().map_err(|_| "imagegen_wait_failed")?;
        let mut sid = capture()?;
        if let Err(e) = check() {
            drop(child);
            if session.is_none() {
                sid = capture()?.or(sid);
                if let Some(id) = sid {
                    drop(Output::claim(generated.join(id), &existing, started));
                }
            }
            return Err(e);
        }
        if let Some(sid) = sid.as_deref() {
            if session.is_none() {
                session = Some(Output::claim(generated.join(sid), &existing, started)?);
            }
            if session
                .as_ref()
                .is_none_or(|o| o.path != generated.join(sid))
            {
                return Err("imagegen_session_conflict");
            }
            if let Some(current) = output(&home, sid, started)? {
                if current.1 > LIMIT {
                    return Err("image_output_too_large");
                }
                match &previous {
                    Some((old, since)) if old == &current => {
                        if Instant::now().duration_since(*since)
                            >= Duration::from_millis(image_request::STABILITY_MS)
                        {
                            let path = &current.0;
                            let bytes = assets::read(
                                &home,
                                path.strip_prefix(&home).map_err(|_| "image_path_denied")?,
                            )?;
                            if bytes.len() as u64 != current.1
                                || !image_request::valid_png(&bytes, LIMIT as usize)
                                || mime(&bytes) != Ok("image/png")
                            {
                                return Err("invalid_imagegen_png");
                            }
                            drop(child);
                            return Ok(bytes);
                        }
                    }
                    _ => previous = Some((current, Instant::now())),
                }
            } else {
                previous = None;
            }
        }
        if let Some(exit) = status {
            if previous.is_none() {
                return Err(if exit.success() {
                    "imagegen_no_output"
                } else {
                    "imagegen_failed"
                });
            }
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}
