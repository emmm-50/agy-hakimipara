use crate::{rules::Rules, Finding, Result};
use ignore::WalkBuilder;
use std::{
    collections::HashSet,
    io::{self, BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
};

fn git() -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd
}

pub fn list(tracked: bool) -> Result<(Vec<String>, String)> {
    let mut cmd = git();
    cmd.args(["ls-files", "-z", "--cached", "--deduplicate"]);
    if !tracked {
        cmd.args(["--others", "--exclude-standard"]);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => {
            let paths = String::from_utf8(out.stdout)?;
            return Ok((
                paths.split_terminator('\0').map(str::to_owned).collect(),
                "git ls-files".into(),
            ));
        }
        Err(e) if !tracked && e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
        _ if tracked || std::path::Path::new(".git").exists() => {
            return Err("无法列出 Git 跟踪文件".into())
        }
        _ => {}
    }

    let mut files = Vec::new();
    let walk = WalkBuilder::new(".")
        .hidden(false)
        .parents(false)
        .git_global(false)
        .git_exclude(false)
        .ignore(false)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str(),
                Some(
                    ".git"
                        | ".local-rust"
                        | "target"
                        | "node_modules"
                        | ".npm-cache"
                        | ".cache"
                        | "dist"
                        | "build"
                        | "coverage"
                        | "hakimi-data"
                        | "state"
                        | "audio"
                )
            ) && e.path() != std::path::Path::new("./assets/vendor")
        })
        .build();
    for entry in walk {
        let entry = entry?;
        if entry.file_type().is_some_and(|ft| ft.is_file()) {
            files.push(
                entry
                    .path()
                    .strip_prefix(".")?
                    .to_str()
                    .ok_or("文件名不是 UTF-8")?
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
    }
    files.sort();
    Ok((files, "目录遍历".into()))
}

fn objects(rules: &Rules) -> Result<Vec<(String, String)>> {
    let shallow = git()
        .args(["rev-parse", "--is-shallow-repository"])
        .output()?;
    if !shallow.status.success() || shallow.stdout != b"false\n" {
        return Err("历史扫描需要完整 Git 仓库".into());
    }
    let mut revs = git()
        .args([
            "-c",
            "core.quotepath=false",
            "rev-list",
            "--objects",
            "--all",
        ])
        .stdout(Stdio::piped())
        .spawn()?;
    let typed = git()
        .args([
            "cat-file",
            "--batch-check=%(objectname) %(objecttype) %(rest)",
        ])
        .stdin(revs.stdout.take().unwrap())
        .output()?;
    if !revs.wait()?.success() || !typed.status.success() || typed.stdout.is_empty() {
        return Err("无法读取完整 Git 对象列表".into());
    }
    let mut blobs = Vec::new();
    let mut seen = HashSet::new();
    for line in std::str::from_utf8(&typed.stdout)?.lines() {
        let mut fields = line.splitn(3, ' ');
        let oid = fields.next().ok_or("缺少对象 ID")?;
        match fields.next() {
            Some("commit" | "tree" | "tag") => continue,
            Some("blob") => {}
            _ => return Err("Git 对象缺失或类型未知".into()),
        }
        let file = fields
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("(unknown)");
        if !rules.skip(file)? && seen.insert(oid) {
            blobs.push((oid.to_owned(), file.to_owned()));
        }
    }
    Ok(blobs)
}

// Request one blob at a time. A short read or failed subprocess invalidates the audit.
pub fn history(rules: &Rules, findings: &mut Vec<Finding>) -> Result<()> {
    let blobs = objects(rules)?;
    let mut batch = git()
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut requests = batch.stdin.take().unwrap();
        let mut response = BufReader::new(batch.stdout.take().unwrap());
        let mut header = String::new();
        let mut bytes = Vec::new();
        for (oid, file) in blobs {
            writeln!(requests, "{oid}")?;
            header.clear();
            response.read_line(&mut header)?;
            let size = header
                .trim_end()
                .strip_prefix(&format!("{oid} blob "))
                .ok_or("Git 历史对象不完整")?
                .parse::<usize>()?;
            bytes.resize(size, 0);
            response.read_exact(&mut bytes)?;
            let mut end = [0];
            response.read_exact(&mut end)?;
            if end != [b'\n'] {
                return Err("历史对象边界异常".into());
            }
            rules.scan(&file, &bytes, true, findings)?;
        }
        Ok(())
    })();
    let status = batch.wait()?;
    result?;
    if !status.success() {
        return Err("git cat-file 历史扫描失败".into());
    }
    Ok(())
}
