use std::io::{self, BufRead, Write};
use std::panic;

fn main() -> io::Result<()> {
    // A panic message may contain private text. Report only the per-line error.
    panic::set_hook(Box::new(|_| {}));
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let db = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--history-db" => Some(
            hakimi_continuous::open_history(std::path::Path::new(path))
                .map_err(|_| io::Error::other("history_open_failed"))?,
        ),
        _ => return Err(io::Error::other("invalid arguments")),
    };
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
            hakimi_continuous::process_with_history(value, db.as_ref())
                .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned())
        }))
        .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned());
        writeln!(output, "{result}")?;
        output.flush()?;
    }
}
