//! Repository-only audit tool. No dependency on the bridge or its data directories.
mod files;
mod rules;

use serde::Serialize;
use std::{env, error::Error, fs, io, path::Path, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    rules_from_file: bool,
    source: String,
    scanned: usize,
    history_scanned: bool,
    findings: Vec<Finding>,
}

#[derive(Serialize)]
struct Finding {
    kind: &'static str,
    rule: String,
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    masked: String,
}

impl Finding {
    fn new(kind: &'static str, rule: &str, file: &str) -> Self {
        Self {
            kind,
            rule: rule.into(),
            file: file.into(),
            line: None,
            masked: String::new(),
        }
    }
}

impl Report {
    fn print(&self, json: bool) -> Result<()> {
        if json {
            serde_json::to_writer_pretty(io::stdout().lock(), self)?;
            println!();
            return Ok(());
        }
        let source = if self.rules_from_file {
            "scripts/privacy-rules.json + 内置默认"
        } else {
            "内置默认规则"
        };
        let history = if self.history_scanned {
            "；含 git 历史"
        } else {
            ""
        };
        println!("[privacy-scan] 规则来源：{source}");
        println!(
            "[privacy-scan] 扫描文件数：{}（来源：{}{history}）",
            self.scanned, self.source
        );
        if self.findings.is_empty() {
            println!("[privacy-scan] ✅ 未发现敏感信息。");
        } else {
            println!("[privacy-scan] ❌ 发现 {} 处问题：", self.findings.len());
            for f in &self.findings {
                let line = f.line.map(|n| format!(":{n}")).unwrap_or_default();
                let masked = if f.masked.is_empty() {
                    String::new()
                } else {
                    format!("  （命中片段：{}）", f.masked)
                };
                println!("   - [{}] {} → {}{line}{masked}", f.kind, f.rule, f.file);
            }
        }
        Ok(())
    }
}

fn run() -> Result<bool> {
    let (mut tracked, mut history, mut json) = (false, false, false);
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--tracked-only" => tracked = true,
            "--history" => history = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("privacy-scan [--tracked-only] [--history] [--json]");
                return Ok(false);
            }
            _ => return Err("未知参数，请使用 --help 查看用法".into()),
        }
    }
    let cwd = env::current_dir()?;
    let root = cwd
        .ancestors()
        .find(|p| p.join("rust/privacy-scan/Cargo.toml").is_file())
        .unwrap_or(&cwd);
    env::set_current_dir(root)?;
    let (rules, rules_from_file) = rules::Rules::load()?;
    let (paths, source) = files::list(tracked)?;
    if paths.is_empty() {
        return Err("没有拿到任何文件".into());
    }
    let mut report = Report {
        rules_from_file,
        source,
        scanned: paths.len(),
        history_scanned: false,
        findings: Vec::new(),
    };
    for file in paths {
        rules.check_name(&file, &mut report.findings)?;
        if rules.skip(&file)? {
            continue;
        }
        let path = Path::new(&file);
        let real = match path.canonicalize() {
            Ok(p) => p,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // deleted from the working tree
            Err(e) => return Err(e.into()),
        };
        if real != root.join(path) || !real.is_file() {
            continue;
        }
        let bytes = fs::read(&real).map_err(|e| format!("无法读取 {file}：{e}"))?;
        rules.scan(&file, &bytes, false, &mut report.findings)?;
    }
    if history {
        files::history(&rules, &mut report.findings)?;
        report.history_scanned = true;
    }
    report.print(json)?;
    Ok(!report.findings.is_empty())
}

fn main() -> ExitCode {
    match run() {
        Ok(found) => ExitCode::from(u8::from(found)),
        Err(e) => {
            eprintln!("[privacy-scan] {e}");
            ExitCode::from(2)
        }
    }
}
