mod guard;
mod http_console;
mod imagegen;
mod legacy_config;
mod mcp;
mod platform;
mod realtime;
mod runtime;
mod service_http;
mod service_tools;
mod standalone;
mod voice;
mod web;
use std::io::{self, BufRead, Write};
use std::panic;

fn main() -> io::Result<()> {
    // A panic message may contain private text. Report only the per-line error.
    panic::set_hook(Box::new(|_| {}));
    if let Some(result) = standalone::command() {
        return result;
    }
    let mut args = std::env::args_os().skip(1);
    let mut sessions = None;
    let mut runtime_mode = false;
    let mut opts = runtime::Options::default();
    let mut host_mode = false;
    let mut path = None;
    let mut persist = false;
    let mut realtime = false;
    let invalid = || io::Error::other("invalid arguments");
    while let Some(arg) = args.next() {
        if arg == "--managed" && !opts.managed {
            opts.managed = true;
            continue;
        }
        if arg == "--voice-system" && std::env::args_os().len() == 2 {
            return voice::system_worker();
        }
        if arg == "--guard" && std::env::args_os().len() == 3 {
            return guard::run(std::path::Path::new(&args.next().ok_or_else(invalid)?));
        }
        if (arg == "--mcp" || arg == "--mcp-console") && std::env::args_os().len() == 3 {
            let path = std::path::PathBuf::from(args.next().ok_or_else(invalid)?);
            return if arg == "--mcp" {
                mcp::run(&path)
            } else {
                mcp::run_admin(&path)
            };
        } else if arg == "--model-bin" && opts.binary.is_none() {
            opts.binary = Some(args.next().ok_or_else(invalid)?.into());
        } else if arg == "--model-script"
            && cfg!(feature = "node-fixtures")
            && opts.script.is_none()
        {
            opts.script = Some(args.next().ok_or_else(invalid)?.into());
        } else if arg == "--onebot-auth-file" && opts.auth.is_none() {
            opts.auth = Some(args.next().ok_or_else(invalid)?.into());
        } else if (arg == "--runtime" || arg == "--host" || arg == "--sessions")
            && sessions.is_none()
        {
            runtime_mode = arg == "--runtime";
            host_mode = runtime_mode || arg == "--host";
            sessions = Some(hakimi_continuous::Sessions::default());
        } else if arg == "--realtime" && !realtime {
            realtime = true;
        } else if arg == "--persist-sessions" && !persist {
            persist = true;
        } else if arg == "--history-db" && path.is_none() {
            path = Some(
                args.next()
                    .filter(|p| !p.to_string_lossy().starts_with("--"))
                    .ok_or_else(invalid)?,
            );
        } else {
            return Err(invalid());
        }
    }
    if (!runtime_mode && !opts.empty())
        || realtime && (!host_mode || runtime_mode)
        || persist && (sessions.is_none() || path.is_none())
    {
        return Err(invalid());
    }
    let mut db = path
        .map(|p| hakimi_continuous::open_history(std::path::Path::new(&p)))
        .transpose()
        .map_err(|_| io::Error::other("history_open_failed"))?;
    if persist {
        sessions = Some(
            hakimi_continuous::Sessions::persistent(db.take().ok_or_else(invalid)?)
                .map_err(|_| io::Error::other("session_store_unavailable"))?,
        );
    }
    let mut host = if host_mode {
        Some(hakimi_continuous::Host::new(sessions.take().unwrap()))
    } else {
        None
    };
    if runtime_mode {
        return runtime::run(host.unwrap(), db.as_ref(), opts);
    }
    if realtime {
        return realtime::run(host.unwrap(), db.as_ref());
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let result = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            let Ok(value) = serde_json::from_slice(&line) else {
                return r#"{"error":"invalid_json"}"#.to_owned();
            };
            match (&mut host, &mut sessions) {
                (Some(h), _) => h.process(value, db.as_ref()),
                (_, Some(s)) => s.process(value, db.as_ref()),
                _ => hakimi_continuous::process_with_history(value, db.as_ref()),
            }
            .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned())
        }))
        .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned());
        writeln!(output, "{result}")?;
        output.flush()?;
    }
}
