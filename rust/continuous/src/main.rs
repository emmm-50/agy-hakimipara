use std::io::{self, BufRead, Write};
use std::panic;

fn main() -> io::Result<()> {
    // A panic message may contain private text. Report only the per-line error.
    panic::set_hook(Box::new(|_| {}));
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let result = panic::catch_unwind(|| {
            let Ok(value) = serde_json::from_slice(&line) else {
                return r#"{"error":"invalid_json"}"#.to_owned();
            };
            hakimi_continuous::process_owned(value)
                .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned())
        })
        .unwrap_or_else(|_| r#"{"error":"processing_failed"}"#.to_owned());
        writeln!(output, "{result}")?;
        output.flush()?;
    }
}
