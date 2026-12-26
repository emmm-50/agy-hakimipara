use crate::{Finding, Result};
use fancy_regex::{escape, Regex, RegexBuilder};
use serde::Deserialize;
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

const USER_DIR: &str = "本机绝对路径（Windows 用户目录）";
const DRIVE: &str = "本机绝对路径（非系统盘的顶层目录）";
const QQ: &str = "QQ 号/群号（9-10 位连续数字）";
const TOKEN: &str = "疑似令牌/密钥（高熵串）";
const ASSIGN: &str = "疑似凭据赋值（有实际值）";
const PRIVATE: &str = "私钥头";
const URL: &str = "带凭据的 URL";
const KEY: &str = "已知密钥前缀";
const PRIVATE_PATTERN: &str = r"-----BEGIN [A-Z ]*PRIVATE KEY-----";
const URL_PATTERN: &str = r"https?://[^/\s:@]+:[^/\s:@]+@";

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Config {
    deny: Vec<Custom>,
    deny_files: Vec<String>,
    allow_paths: Vec<String>,
    allow_file_rules: Vec<Exception>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Custom {
    name: String,
    pattern: String,
    #[serde(default)]
    flags: String,
    #[serde(default)]
    require_non_hex: bool,
}

#[derive(Deserialize)]
struct Exception {
    path: String,
    rules: Vec<String>,
}

#[derive(Clone, Copy)]
enum Boundary {
    None,
    Account,
    Drive,
    HistoricalDrive,
}

impl Boundary {
    // Keep the built-in patterns on the linear regex engine, even on large historical blobs.
    fn accepts(self, text: &str, start: usize, end: usize) -> bool {
        let prev = text.as_bytes()[..start].last();
        match self {
            Self::None => true,
            Self::Drive => !prev.is_some_and(u8::is_ascii_alphanumeric),
            Self::HistoricalDrive => !prev.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_'),
            Self::Account => {
                !prev.is_some_and(u8::is_ascii_alphanumeric)
                    && !text
                        .as_bytes()
                        .get(end)
                        .is_some_and(u8::is_ascii_alphanumeric)
            }
        }
    }
}

struct Rule {
    boundary: Boundary,
    name: String,
    pattern: Regex,
    reject: Option<Regex>,
    entropy: bool,
}

impl Rule {
    fn new(name: &str, pattern: &str, reject: Option<&Regex>) -> Result<Self> {
        Ok(Self {
            boundary: Boundary::None,
            name: name.into(),
            pattern: Regex::new(pattern)?,
            reject: reject.cloned(),
            entropy: name == TOKEN,
        })
    }

    fn bounded(mut self, boundary: Boundary) -> Self {
        self.boundary = boundary;
        self
    }

    fn custom(rule: Custom) -> Result<Self> {
        let mut flags = String::new();
        for flag in rule.flags.chars() {
            match flag {
                'g' | 'u' => continue,
                'i' | 'm' | 's' => {
                    if !flags.contains(flag) {
                        flags.push(flag);
                    }
                }
                _ => return Err("本地规则含不支持的正则标志".into()),
            }
        }
        let pattern = if flags.is_empty() {
            rule.pattern
        } else {
            format!("(?{flags}:{})", rule.pattern)
        };
        // A local pattern can contain the user's literal account number. Never echo it.
        // Lookbehind in the shipped local rule template backtracks across the bundled SDK.
        let pattern = RegexBuilder::new(&pattern)
            .backtrack_limit(8_000_000)
            .build()
            .map_err(|_| "本地规则的正则表达式无效")?;
        Ok(Self {
            boundary: Boundary::None,
            name: rule.name,
            pattern,
            reject: None,
            entropy: rule.require_non_hex,
        })
    }
}

pub struct Rules {
    current: Vec<Rule>,
    history: Vec<Rule>,
    denied: Vec<(String, Regex)>,
    allowed: Vec<Regex>,
    exceptions: Vec<Exception>,
}

fn glob(s: &str, prefix: bool) -> Result<Regex> {
    if s.is_empty() {
        return Err("空路径规则".into());
    }
    let mut pattern = String::from(r"\A");
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                pattern.push_str("(?s:.*)");
            }
            '*' => pattern.push_str("[^/]*"),
            _ => pattern.push_str(&escape(&c.to_string())),
        }
    }
    if !s.ends_with('/') && !(prefix && !s.contains('*')) {
        pattern.push_str(r"\z");
    }
    Ok(Regex::new(&pattern)?)
}

impl Rules {
    pub fn load() -> Result<(Self, bool)> {
        let local = Path::new("scripts/privacy-rules.json");
        if local.parent().unwrap().is_symlink() || local.is_symlink() {
            return Err("本地隐私规则路径不能包含符号链接".into());
        }
        let (config, from_file) = match fs::read_to_string(local) {
            Ok(text) => (
                serde_json::from_str::<Config>(text.trim_start_matches('\u{feff}'))
                    .map_err(|_| "无法解析 scripts/privacy-rules.json")?,
                true,
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Config::default(), false),
            Err(e) => return Err(e.into()),
        };
        let placeholders = r"(?i)[<>…*?|]|\.\.\.|^[a-z]:\\/|[\\/](?:path|xxx|example|custom)[\\/]|^[dsw]:\\\+|\\[sdwnt][(\[*+?\\/]|\\[nrt]\s";
        let drive = Regex::new(placeholders)?;
        let user = Regex::new(&format!(
            r"{placeholders}|[\\/](?:someone|x|user|username|example|名字|用户名)(?:[\\/]|$)"
        ))?;
        let examples = Regex::new(
            r"^(?:1000000[0-9]{2}|1234567890?|9876543210?|10{8,9}|2147483(?:647|648)|4294967(?:294|295)|3600000000)$",
        )?;
        let mut current = config
            .deny
            .into_iter()
            .map(Rule::custom)
            .collect::<Result<Vec<_>>>()?;
        current.extend([
            // Windows placeholders and examples are excluded only for their own rules.
            Rule::new(USER_DIR,r#"(?i)[a-z]:\\Users\\[^\\"'`<>]{2,}"#,Some(&user))?,
            Rule::new(DRIVE,r#"(?i)[a-bd-z]:\\[^\\"'`|<>]{2,}\\"#,Some(&drive))?.bounded(Boundary::Drive),
            Rule::new(QQ,r"[1-9][0-9]{8,9}",Some(&examples))?.bounded(Boundary::Account),
            Rule::new(TOKEN,r"[0-9a-zA-Z_-]{32,}",None)?,
            Rule::new(ASSIGN,
                r#"(?i)(?:access[_-]?token|api[_-]?key|password|passwd|secret)["']?\s*[:=]\s*["']?[a-z0-9_./+=-]{12,}"#,
                None,
            )?,
            Rule::new(PRIVATE,PRIVATE_PATTERN,None)?,
            Rule::new(URL,&format!("(?i){URL_PATTERN}"),None)?,
        ]);
        let history = vec![
            Rule::new(
                USER_DIR,
                r#"[a-zA-Z]:\\Users\\[^\\"'`<>\n]{2,}"#,
                Some(&user),
            )?
            .bounded(Boundary::HistoricalDrive),
            Rule::new(
                "本机绝对路径（非系统盘）",
                r#"[a-bd-zA-BD-Z]:\\[^\\"<>\n]+\\[^\\"<>\n]+\\"#,
                Some(&drive),
            )?
            .bounded(Boundary::HistoricalDrive),
            Rule::new(PRIVATE, PRIVATE_PATTERN, None)?,
            Rule::new(
                URL,
                URL_PATTERN,
                Some(&Regex::new(
                    r"(?i)[<>…]|:(?:pass|password|placeholder|test|demo)@",
                )?),
            )?,
            Rule::new(
                KEY,
                r"(?:sk-|ghp_|gho_|ghs_|xox[baprs]-|AKIA)[A-Za-z0-9_-]{16,}",
                Some(&Regex::new(
                    r"(?i:test|fake|dummy|example|fixture|sample)|^[a-z0-9_-]+$",
                )?),
            )?,
        ];
        let mut denied = Vec::new();
        for s in config.deny_files.into_iter().chain(
            [
                "config.json",
                "state/",
                "audio/",
                "*.log",
                "*.bak",
                "*.bak-*",
                "roles/*.md.bak*",
                "*credentials*.json",
                "hakimi-data/",
                ".local-rust/",
                "scripts/privacy-rules.json",
                "*.sqlite",
                "*.sqlite-*",
            ]
            .map(String::from),
        ) {
            denied.push((s.clone(), glob(&s, false)?));
        }
        // Only user-defined non-glob entries use prefix matching.
        let allowed = config
            .allow_paths
            .iter()
            .map(String::as_str)
            .map(|s| glob(s, true))
            .chain(
                [
                    "scripts/privacy-rules.json",
                    "scripts/privacy-rules.example.json",
                    "scripts/privacy-scan.mjs",
                    "config.example.json",
                    "package-lock.json",
                    "src/sensitive.js",
                    "docs/guides/PRIVACY.md",
                    "assets/logo.svg",
                ]
                .into_iter()
                .map(|s| glob(s, false)),
            )
            .collect::<Result<_>>()?;
        let mut exceptions = config.allow_file_rules;
        for path in [
            "src/bridge.js",
            "src/onebot-client.js",
            "src/agy-client.js",
            "src/web-search.js",
            "src/bili-client.js",
            "public/console.html",
            "public/views/onboarding.js",
            "scripts/test-onebot-client.mjs",
            "scripts/test-agy-client.mjs",
            "scripts/test-qq-model-view.mjs",
            "scripts/test-bili-client.mjs",
            "scripts/test-shared-memory.mjs",
        ] {
            exceptions.push(Exception {
                path: path.into(),
                rules: vec![ASSIGN.into()],
            });
        }
        Ok((
            Self {
                current,
                history,
                denied,
                allowed,
                exceptions,
            },
            from_file,
        ))
    }

    pub fn check_name(&self, file: &str, out: &mut Vec<Finding>) -> Result<()> {
        if file.starts_with("roles/")
            && !matches!(
                file,
                "roles/README.md"
                    | "roles/傲娇助手.md"
                    | "roles/宝宝.md"
                    | "roles/小猫.md"
                    | "roles/星空猫娘.md"
                    | "roles/正常群友.md"
                    | "roles/贴吧老哥.md"
            )
        {
            out.push(Finding::new(
                "file",
                "非公开内置角色卡禁止入库（私人人格卡保护）",
                file,
            ));
        }
        for (pattern, re) in &self.denied {
            if re.is_match(file)? {
                out.push(Finding::new(
                    "file",
                    &format!("不应入库的文件（{pattern}）"),
                    file,
                ));
            }
        }
        Ok(())
    }

    pub fn skip(&self, file: &str) -> Result<bool> {
        let ext = Path::new(file)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "mp4"
                | "webm"
                | "wav"
                | "mp3"
                | "ico"
                | "zip"
                | "tgz"
                | "exe"
                | "dll"
                | "node"
                | "woff"
                | "woff2"
                | "ttf"
                | "zstd"
        ) {
            return Ok(true);
        }
        for re in &self.allowed {
            if re.is_match(file)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn scan(
        &self,
        file: &str,
        bytes: &[u8],
        history: bool,
        out: &mut Vec<Finding>,
    ) -> Result<()> {
        if bytes[..bytes.len().min(4096)].contains(&0) {
            return Ok(());
        }
        let text = String::from_utf8_lossy(bytes);
        let rules = if history {
            &self.history
        } else {
            &self.current
        };
        for rule in rules {
            if !history
                && self.exceptions.iter().any(|e| {
                    (file == e.path
                        || file
                            .strip_prefix(&e.path)
                            .is_some_and(|s| s.starts_with('/')))
                        && e.rules.contains(&rule.name)
                })
            {
                continue;
            }
            let start = Instant::now();
            let (mut hits, mut line, mut pos) = (0, 1, 0);
            for (attempt, m) in rule.pattern.find_iter(&text).enumerate() {
                let m = m.map_err(|_| format!("{file} 正则匹配失败，扫描未完成"))?;
                if attempt >= 10_000 || start.elapsed() >= Duration::from_secs(5) {
                    out.push(Finding::new(
                        "scan",
                        &format!("扫描未完成（{}）", rule.name),
                        file,
                    ));
                    break;
                }
                if !rule.boundary.accepts(&text, m.start(), m.end()) {
                    continue;
                }
                let value = m.as_str();
                if let Some(re) = &rule.reject {
                    if re.is_match(value)? {
                        continue;
                    }
                }
                if value.is_empty() || (rule.entropy && noise(value)) {
                    continue;
                }
                line += text.as_bytes()[pos..m.start()]
                    .iter()
                    .filter(|b| **b == b'\n')
                    .count();
                pos = m.start();
                let mut finding = Finding::new(
                    if history { "history" } else { "content" },
                    &rule.name,
                    file,
                );
                finding.line = Some(line);
                finding.masked = if rule.name == URL {
                    "***".into()
                } else {
                    mask(value)
                };
                out.push(finding);
                hits += 1;
                if !history && hits == 3 {
                    break;
                }
            }
        }
        Ok(())
    }
}

fn noise(s: &str) -> bool {
    // Identifier and hash exclusions must not suppress numeric QQ or custom rules.
    let b = s.as_bytes();
    b.iter().all(u8::is_ascii_hexdigit)
        || b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || b"_-".contains(c))
        || b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(c))
        || b.iter().all(|c| c.is_ascii_alphabetic() || *c == b'_')
        || (b.iter().all(u8::is_ascii_alphanumeric) && !b.iter().any(u8::is_ascii_digit))
}

fn mask(value: &str) -> String {
    let text = value.trim().replace(['\r', '\n'], " ");
    let n = text.chars().count();
    if n <= 12 {
        return "*".repeat(n);
    }
    format!(
        "{}…{}",
        text.chars().take(6).collect::<String>(),
        text.chars().skip(n - 4).collect::<String>()
    )
}
