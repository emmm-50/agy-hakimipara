//! Optional standard-stream driver. The owner thread alone touches sessions,
//! the database and stdout. Input is bounded to one queued frame.
use hakimi_continuous::Host;
use serde_json::Value;
use std::io::{self, BufRead, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn reader(tx: mpsc::SyncSender<io::Result<Vec<u8>>>) {
    let mut input = io::stdin().lock();
    loop {
        let mut line = Vec::new();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                if tx.send(Ok(line)).is_err() {
                    break;
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
                break;
            }
        }
    }
}

fn write(output: &mut impl Write, frame: &str) -> io::Result<()> {
    writeln!(output, "{frame}")?;
    output.flush()
}

pub(super) fn run(mut host: Host, db: Option<&rusqlite::Connection>) -> io::Result<()> {
    let start = Instant::now();
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let now = || (epoch + start.elapsed().as_millis()).min(i64::MAX as u128) as i64;
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::Builder::new()
        .name("host-stdin".into())
        .spawn(move || reader(tx))?;
    let mut output = io::stdout().lock();
    let failure = r#"{"ok":false,"error":"processing_failed"}"#;
    loop {
        let frame = match host.next_due_at() {
            Some(at) => {
                rx.recv_timeout(Duration::from_millis(at.saturating_sub(now()).max(0) as u64))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match frame {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => (),
            Ok(Err(error)) => return Err(error),
            Ok(Ok(line)) => {
                let reply = catch_unwind(AssertUnwindSafe(|| {
                    let Ok(Value::Object(mut value)) = serde_json::from_slice(&line) else {
                        return r#"{"ok":false,"error":"invalid_json"}"#.into();
                    };
                    if value.contains_key("now") {
                        return r#"{"ok":false,"error":"host_clock_owned"}"#.into();
                    }
                    value.insert("now".into(), now().into());
                    host.process(value.into(), db)
                        .unwrap_or_else(|_| failure.into())
                }))
                .unwrap_or_else(|_| failure.into());
                write(&mut output, &reply)?;
            }
        }
        // A stream of invalid frames or read-only console queries must not
        // starve timers. Ordinary commands already pump the clock themselves.
        let time = now();
        if host.next_due_at().is_some_and(|at| at <= time) {
            if let Some(reply) = catch_unwind(AssertUnwindSafe(|| host.advance_clock(time, db)))
                .unwrap_or_else(|_| Some(failure.into()))
            {
                write(&mut output, &reply)?;
            }
        }
    }
    reader.join().map_err(|_| io::Error::other("stdin_failed"))
}
