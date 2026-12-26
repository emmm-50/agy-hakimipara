//! A private socket controls only this copy. No PID files, process discovery,
//! global service manager, shell evaluation or inherited model credentials.
use super::*;
use std::{
    os::unix::{
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
fn socket() -> PathBuf {
    data_root().join("control.sock")
}
pub(super) fn lock() -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(data_root().join("owner.lock"))?;
    f.try_lock().map_err(|_| fail("instance_busy"))?;
    Ok(f)
}
pub(crate) fn request(op: &str) -> Result<Value> {
    let mut conn = mcp::socket_at(&socket(), |p| UnixStream::connect(p))
        .map_err(|_| fail("instance_not_running"))?;
    conn.set_read_timeout(Some(Duration::from_secs(25)))?;
    writeln!(conn, "{op}")?;
    let mut raw = String::new();
    io::BufReader::new(conn).take(16384).read_line(&mut raw)?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| fail("control_response_failed"))?;
    if v["ok"] != true {
        return Err(fail("control_request_failed"));
    }
    Ok(v)
}
fn command() -> Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env_clear()
        .current_dir(data_root())
        .env("HOME", data_root())
        .env("TMPDIR", data_root().join("tmp"))
        .env("LANG", "C.UTF-8")
        .env("TZ", "Asia/Shanghai")
        .env("PATH", "/usr/bin:/bin");
    crate::runtime::local_proxy(&mut cmd);
    Ok(cmd)
}
pub(super) fn start() -> Result<Value> {
    init()?;
    if let Ok(status) = request("status") {
        return Ok(status);
    }
    let mut cmd = command()?;
    cmd.arg("--serve")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Separate the explicitly requested local supervisor from its terminal.
    unsafe {
        cmd.pre_exec(|| {
            nix::unistd::setsid().map_err(io::Error::from)?;
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(status) = request("status") {
            return Ok(status);
        }
        if child.try_wait()?.is_some() {
            return Err(fail("start_failed_run_serve_for_diagnostics"));
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(fail("start_timeout"));
        }
        thread::sleep(Duration::from_millis(50));
    }
}
struct Worker {
    child: Child,
    ready: Value,
    gateway: Arc<Mutex<Option<Value>>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.child.stdin.take();
        let until = Instant::now() + Duration::from_secs(6);
        while Instant::now() < until {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(20))
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn spawn(id: &str) -> Result<Self> {
        let mut cfg = resolved(id)?;
        check_snapshot(id, &cfg)?;
        let mut cmd = command()?;
        cmd.args([
            "--runtime",
            "--managed",
            "--persist-sessions",
            "--history-db",
            &database(id),
        ]);
        if let Some(binary) = cfg.get("modelBin").and_then(Value::as_str) {
            if cfg["runtime"]["model"].is_object() {
                cmd.args(["--model-bin", binary]);
            }
        }
        if cfg["runtime"]["onebot"].is_object() && cfg["useAuthFile"] == true {
            cmd.arg("--onebot-auth-file")
                .arg(data_root().join("tmp").join(format!("{id}.auth")));
        }
        let mut packet =
            json!({"op":"init","config":cfg["config"].take(),"runtime":cfg["runtime"].take()});
        packet["config"]
            .as_object_mut()
            .ok_or_else(|| fail("invalid_profile"))?
            .remove("legacyImport");
        let gateway = Arc::new(Mutex::new(None));
        let latest = gateway.clone();
        let mut worker = Self {
            gateway,
            child: cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
            ready: Value::Null,
        };
        let mut stdout = io::BufReader::new(worker.child.stdout.take().unwrap());
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut line = String::new();
            let _ = stdout.by_ref().take(65536).read_line(&mut line);
            let _ = tx.send(line);
            // Discard ordinary turn output without retaining potentially large
            // payloads. Only small, top-level transport notifications matter.
            loop {
                let mut row = Vec::new();
                match stdout.by_ref().take(8192).read_until(b'\n', &mut row) {
                    Ok(0) | Err(_) => break,
                    _ if !row.ends_with(b"\n") => {
                        if stdout.skip_until(b'\n').is_err() {
                            break;
                        }
                    }
                    _ if row.starts_with(b"{\"event\":\"gateway_changed\"") => {
                        if let Ok(mut v) = serde_json::from_slice::<Value>(&row) {
                            if let Ok(mut value) = latest.lock() {
                                *value = Some(v["onebot"].take());
                            }
                        }
                    }
                    _ => (),
                }
            }
        });
        writeln!(worker.child.stdin.as_mut().unwrap(), "{packet}")?;
        let raw = rx
            .recv_timeout(Duration::from_secs(12))
            .map_err(|_| fail("runtime_start_timeout"))?;
        let ready: Value = serde_json::from_str(&raw).map_err(|_| fail("runtime_start_failed"))?;
        if ready["event"] != "runtime_ready" {
            return Err(fail(
                ready["error"].as_str().unwrap_or("runtime_start_failed"),
            ));
        }
        worker.ready = ready;
        Ok(worker)
    }
    fn status(&mut self, id: &str) -> Value {
        if let Ok(mut latest) = self.gateway.lock() {
            if let Some(value) = latest.take() {
                self.ready["onebot"] = value;
            }
        }
        if let Some(ob) = self.ready["onebot"].as_object_mut() {
            ob.remove("connections");
        }
        json!({"ok":true,"running":true,"profile":id,"consolePort":self.ready["console"]["port"],"platform":self.ready["onebot"],"modelConfigured":self.ready["model"].is_object(),"adminMcp":self.ready["adminMcp"].is_object()})
    }
}
struct Cleanup;
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(socket());
    }
}
pub(super) fn serve() -> Result<()> {
    init()?;
    let _owner = lock()?;
    let id = active()?;
    let mut worker = Worker::spawn(&id)?;
    if let Ok(m) = fs::symlink_metadata(socket()) {
        use std::os::unix::fs::FileTypeExt;
        if !m.file_type().is_socket() {
            return Err(fail("invalid_control_socket"));
        }
        fs::remove_file(socket())?;
    }
    let listener = mcp::socket_at(&socket(), |p| UnixListener::bind(p))?;
    let _cleanup = Cleanup;
    listener.set_nonblocking(true)?;
    println!("{}", worker.status(&id));
    let mut failures = 0;
    let mut since = Instant::now();
    loop {
        if worker.child.try_wait()?.is_some() {
            if since.elapsed() > Duration::from_secs(60) {
                failures = 0
            }
            failures += 1;
            if failures > 3 {
                return Err(fail("runtime_repeated_failure"));
            }
            thread::sleep(Duration::from_millis(300 * failures));
            worker = Worker::spawn(&id)?;
            since = Instant::now()
        }
        let mut conn = match listener.accept() {
            Ok((c, _)) => c,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(80));
                continue;
            }
            Err(e) => return Err(e),
        };
        conn.set_read_timeout(Some(Duration::from_secs(2)))?;
        conn.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut raw = String::new();
        if io::BufReader::new(&conn)
            .take(80)
            .read_line(&mut raw)
            .is_err()
        {
            continue;
        }
        let result = match raw.trim() {
            "status" => worker.status(&id),
            "console" if worker.ready["console"]["url"].is_string() => {
                json!({"ok":true,"url":worker.ready["console"]["url"]})
            }
            "admin" if worker.ready["adminMcp"]["path"].is_string() => {
                json!({"ok":true,"profile":id,"socket":worker.ready["adminMcp"]["path"]})
            }
            "stop" => {
                drop(worker);
                let _ = writeln!(conn, "{}", json!({"ok":true,"running":false}));
                break;
            }
            "restart" => {
                drop(worker);
                worker = Worker::spawn(&id)?;
                worker.status(&id)
            }
            _ => json!({"ok":false,"error":"control_unavailable"}),
        };
        let _ = writeln!(conn, "{result}");
    }
    Ok(())
}
