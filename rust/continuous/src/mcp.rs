//! Newline JSON-RPC on stdio. The private listener, not request parameters,
//! selects either the operator application or a single conversation's tools.
mod admin;
mod rpc;
mod tools;
use crate::{
    http_console::random_hex,
    runtime::{root, Handle},
};
use serde_json::Value;
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
    thread,
};

pub(crate) fn model_tools(permissions: &Value) -> Value {
    tools::list(permissions)
}

#[derive(Clone)]
struct Turn {
    key: String,
    id: String,
    permissions: Value,
}
type Binding = Arc<RwLock<Option<Turn>>>;
struct Endpoint {
    handle: Handle,
    model: Option<Binding>,
    closed: AtomicBool,
    peers: Mutex<Vec<Arc<UnixStream>>>,
}
struct Listener {
    path: PathBuf,
    ep: Arc<Endpoint>,
    worker: Option<thread::JoinHandle<()>>,
}
pub(crate) struct Bridge {
    socket: Listener,
    binding: Binding,
}
pub(crate) struct Admin(Listener);

// Linux Unix socket names are capped at 107 bytes. Address the same inode
// via an open directory so a relocated release can have a long path.
pub(crate) fn socket_at<T>(path: &Path, f: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    use std::os::fd::AsRawFd;
    let dir = fs::File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let alias = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
        .join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    f(&alias)
}
fn valid_dir(dir: &Path) -> bool {
    dir.starts_with(root())
        && dir.canonicalize().ok().as_deref() == Some(dir)
        && dir
            .metadata()
            .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0)
}
impl Bridge {
    pub(crate) fn start(dir: &Path, handle: Handle) -> Result<Self, &'static str> {
        let binding = Binding::default();
        let socket = Listener::start(dir, handle, Some(binding.clone()))?;
        Ok(Self { socket, binding })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.socket.path
    }
    pub(crate) fn bind(&self, key: &str, turn_id: &str, permissions: &Value) {
        if let Ok(mut slot) = self.binding.write() {
            *slot = Some(Turn {
                key: key.into(),
                id: turn_id.to_owned(),
                permissions: permissions.clone(),
            });
        }
    }
    pub(crate) fn clear(&self) {
        if let Ok(mut slot) = self.binding.write() {
            *slot = None;
        }
    }
}
impl Admin {
    pub(crate) fn start(dir: &Path, handle: Handle) -> Result<Self, &'static str> {
        Listener::start(dir, handle, None).map(Self)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }
}
impl Listener {
    fn start(dir: &Path, handle: Handle, model: Option<Binding>) -> Result<Self, &'static str> {
        if !valid_dir(dir) {
            return Err("invalid_mcp_directory");
        }
        let path = if model.is_some() {
            dir.join("m")
        } else {
            dir.join(format!("a{}", random_hex::<8>()?))
        };
        let listener =
            socket_at(&path, |p| UnixListener::bind(p)).map_err(|_| "mcp_bind_failed")?;
        let ep = Arc::new(Endpoint {
            handle,
            model,
            closed: AtomicBool::new(false),
            peers: Mutex::new(Vec::new()),
        });
        let endpoint = ep.clone();
        let worker = thread::Builder::new()
            .name("mcp-local".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    if endpoint.closed.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut peers) = endpoint.peers.lock() else {
                        break;
                    };
                    if peers.len() >= 8 {
                        continue;
                    }
                    let s = Arc::new(stream);
                    peers.push(s.clone());
                    let service = endpoint.clone();
                    if thread::Builder::new()
                        .name("mcp-client".into())
                        .spawn(move || {
                            let _ = service.serve(&s);
                            if let Ok(mut peers) = service.peers.lock() {
                                peers.retain(|p| !Arc::ptr_eq(p, &s));
                            }
                        })
                        .is_err()
                    {
                        peers.pop();
                    }
                }
            })
            .map_err(|_| {
                let _ = fs::remove_file(&path);
                "mcp_thread_failed"
            })?;
        Ok(Self {
            path,
            ep,
            worker: Some(worker),
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.ep.closed.store(true, Ordering::Release);
        if socket_at(&self.path, |p| UnixStream::connect(p)).is_ok() {
            if let Some(w) = self.worker.take() {
                let _ = w.join();
            }
        }
        if let Ok(peers) = self.ep.peers.lock() {
            for s in peers.iter() {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
        let _ = fs::remove_file(&self.path);
    }
}
fn frame(input: &mut impl BufRead, limit: u64) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut line = Vec::new();
    if input.take(limit + 1).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.len() as u64 > limit || line.last() != Some(&b'\n') {
        return Err(io::Error::other("invalid_mcp_frame"));
    }
    Ok(Some(line))
}
impl Endpoint {
    fn serve(&self, mut stream: &UnixStream) -> io::Result<()> {
        let mut input = BufReader::new(stream);
        let mut state = rpc::State::default();
        while let Some(line) = frame(&mut input, 1 << 20)? {
            if self.closed.load(Ordering::Acquire) {
                break;
            }
            if let Some(query) = line.strip_prefix(b"guard ") {
                // A hook receives one bit only. The tool still has to pass
                // the ordinary MCP dispatcher and the frozen host policy.
                let ok = serde_json::from_slice::<Value>(query)
                    .ok()
                    .is_some_and(|q| {
                        let Some(tool) = q["tool"].as_str() else {
                            return false;
                        };
                        self.model
                            .as_ref()
                            .and_then(|m| m.read().ok())
                            .is_some_and(|slot| {
                                slot.as_ref().is_some_and(|turn| {
                                    (q["key"].is_null() || q["key"] == turn.key)
                                        && (tool.is_empty()
                                            || tools::allowed(tool, &turn.permissions))
                                })
                            })
                    });
                stream.write_all(if ok { b"1\n" } else { b"0\n" })?;
                break;
            }
            if let Some(reply) = state.process(self, &line) {
                serde_json::to_writer(&mut stream, &reply)?;
            }
            stream.write_all(b"\n")?;
        }
        Ok(())
    }
}
pub(crate) fn guard_allowed(path: &Path, tool: &str, key: Option<&str>) -> bool {
    fn check(path: &Path, tool: &str, key: Option<&str>) -> io::Result<bool> {
        let mut stream = connect(path, false)?;
        let timeout = Some(std::time::Duration::from_secs(2));
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(timeout)?;
        writeln!(
            stream,
            "guard {}",
            serde_json::json!({"tool":tool,"key":key})
        )?;
        Ok(frame(&mut BufReader::new(stream), 4)?.is_some_and(|data| data == b"1\n"))
    }
    check(path, tool, key).unwrap_or(false)
}
fn connect(path: &Path, admin: bool) -> io::Result<UnixStream> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let valid = if admin {
        name.len() == 17
            && name.starts_with('a')
            && name[1..].bytes().all(|c| c.is_ascii_hexdigit())
    } else {
        name == "m"
    };
    if !valid
        || !path.parent().is_some_and(valid_dir)
        || !path.symlink_metadata()?.file_type().is_socket()
    {
        return Err(io::Error::other("invalid_mcp_socket"));
    }
    socket_at(path, |p| UnixStream::connect(p))
}
fn transport(path: &Path, admin: bool) -> io::Result<()> {
    let mut channel = connect(path, admin)?;
    let mut reader = BufReader::new(channel.try_clone()?);
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(line) = frame(&mut input, 1 << 20)? {
        channel.write_all(&line)?;
        let Some(reply) = frame(&mut reader, 16 << 20)? else {
            break;
        };
        if reply != b"\n" {
            output.write_all(&reply)?;
            output.flush()?;
        }
    }
    Ok(())
}
pub(crate) fn run(path: &Path) -> io::Result<()> {
    transport(path, false)
}
pub(crate) fn run_admin(path: &Path) -> io::Result<()> {
    transport(path, true)
}

/// A desktop app can outlive a supervised worker. Only negotiate the protocol
/// again. Never repeat an application request, even after an ambiguous EOF.
pub(crate) fn desktop(resolve: impl Fn() -> io::Result<PathBuf>) -> io::Result<()> {
    let mut path = resolve()?;
    let mut channel = BufReader::new(connect(&path, true)?);
    let mut hello = None::<Vec<u8>>;
    let mut initialized = false;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(line) = frame(&mut input, 1 << 20)? {
        if !path.exists() {
            path = resolve()?;
            channel = BufReader::new(connect(&path, true)?);
            if let Some(init) = &hello {
                channel.get_mut().write_all(init)?;
                let answer = frame(&mut channel, 65536)?.ok_or(io::ErrorKind::UnexpectedEof)?;
                if !serde_json::from_slice::<Value>(&answer)?["result"].is_object() {
                    return Err(io::Error::other("desktop_negotiation_failed"));
                }
                if initialized {
                    channel.get_mut().write_all(
                        b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
                    )?;
                    if frame(&mut channel, 4)?.as_deref() != Some(b"\n") {
                        return Err(io::Error::other("desktop_init_failed"));
                    }
                }
            }
        }
        channel.get_mut().write_all(&line)?;
        let reply = frame(&mut channel, 16 << 20)?.ok_or(io::ErrorKind::UnexpectedEof)?;
        if !initialized {
            if let Ok(req) = serde_json::from_slice::<Value>(&line) {
                if req["method"] == "initialize"
                    && serde_json::from_slice::<Value>(&reply)
                        .is_ok_and(|v| v["result"].is_object())
                {
                    hello = Some(line)
                } else if hello.is_some()
                    && req["method"] == "notifications/initialized"
                    && req["jsonrpc"] == "2.0"
                    && req.get("id").is_none()
                {
                    initialized = true
                }
            }
        }
        if reply != b"\n" {
            output.write_all(&reply)?;
            output.flush()?;
        }
    }
    Ok(())
}
