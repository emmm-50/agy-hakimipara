use super::*;
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct Job(pub PathBuf);
impl Job {
    pub fn new(root: &Path) -> Result<Self, String> {
        let id =
            fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|_| "无法初始化语音任务")?;
        let path = root.join(format!(".voice-{}", id.trim()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| "无法创建语音工作目录")?;
        Ok(Self(path.canonicalize().map_err(|_| "语音工作目录不可用")?))
    }

    pub fn run(
        &self,
        cmd: &mut Command,
        input: Option<&Path>,
        output: Option<&Path>,
        timeout: u64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        check(cancel)?;
        let stdin = match input {
            Some(path) => Stdio::from(File::open(path).map_err(|_| "读取语音输入失败")?),
            None => Stdio::null(),
        };
        let stdout = match output {
            Some(path) => Stdio::from(File::create(path).map_err(|_| "创建语音输出失败")?),
            None => Stdio::null(),
        };
        let name = Path::new(cmd.get_program())
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("语音程序")
            .to_owned();
        let mut child = cmd
            .env_clear()
            .env("HOME", &self.0)
            .env("TMPDIR", &self.0)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C.UTF-8")
            .current_dir(&self.0)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| format!("{name} 不可用"))?;
        let start = Instant::now();
        loop {
            let failed = match child.try_wait() {
                Ok(Some(status)) if status.success() => return check(cancel),
                Ok(Some(_)) => return Err(format!("{name} 执行失败")),
                Err(_) => "语音进程异常",
                Ok(None) if cancel() => "cancelled",
                Ok(None) if start.elapsed() >= Duration::from_secs(timeout) => "语音处理超时",
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
            };
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed.into());
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn read_audio(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "无法读取语音文件")?;
    read_file(file, max)
}

pub(super) fn read_file(file: File, max: u64) -> Result<Vec<u8>, String> {
    let meta = file.metadata().map_err(|_| "音频文件不可用")?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() == 0 || meta.len() > max {
        return Err("音频为空、非普通文件或超出大小限制".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "语音读取失败")?;
    if bytes.len() as u64 != meta.len() {
        return Err("读取期间音频已更改".into());
    }
    Ok(bytes)
}

// Demux only audio containers. A library file or remote response must not
// turn ffmpeg into a playlist reader or initiate its own network requests.
const INPUT: [&str; 8] = [
    "-v",
    "error",
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mp3,wav,ogg,mov,mp4,m4a,3gp,3g2,mj2,aac,flac,amr,asf",
    "-probesize",
    "4194304",
];
pub(super) fn probe(
    job: &Job,
    path: &Path,
    limits: &Value,
    cancel: &dyn Fn() -> bool,
) -> Result<Value, String> {
    let size = fs::metadata(path).map_err(|_| "读取音频失败")?.len();
    if size == 0 || size > limits["maxBytes"].as_u64().unwrap() {
        return Err("音频为空或超出大小限制".into());
    }
    let mut info = json!({"size":size,"bytes":size,"warnings":[]});
    if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("silk" | "slk")
    ) {
        let data = read_audio(path, size)?;
        let data = data.strip_prefix(&[2]).unwrap_or(&data);
        let mut frames = data.strip_prefix(b"#!SILK_V3").ok_or("SILK 文件头无效")?;
        let mut count = 0;
        while frames.len() >= 2 {
            let len = i16::from_le_bytes([frames[0], frames[1]]);
            if len == -1 && frames.len() == 2 {
                frames = &[];
                break;
            }
            if len < 0 {
                return Err("SILK 帧长度无效".into());
            }
            frames = frames.get(2 + len as usize..).ok_or("SILK 数据不完整")?;
            count += 1;
        }
        if count == 0 || !frames.is_empty() {
            return Err("SILK 音频无效".into());
        }
        info["codec"] = "silk".into();
        info["duration"] = (count as f64 * 0.02).into();
    } else {
        let out = job.0.join("probe.json");
        job.run(
            Command::new("/usr/bin/ffprobe")
                .args(INPUT)
                .args([
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "format=duration:stream=codec_name,sample_rate,channels,duration",
                    "-of",
                    "json",
                    "-i",
                ])
                .arg(path),
            None,
            Some(&out),
            10,
            cancel,
        )?;
        let data: Value = serde_json::from_slice(&fs::read(out).map_err(|_| "探测结果不可用")?)
            .map_err(|_| "音频探测结果无效")?;
        let stream = &data["streams"][0];
        if s(&stream["codec_name"]).is_empty() {
            return Err("文件没有音频流".into());
        }
        info["codec"] = stream["codec_name"].clone();
        info["channels"] = stream["channels"].clone();
        info["sampleRate"] = s(&stream["sample_rate"]).parse::<u64>().ok().into();
        let duration = [&data["format"]["duration"], &stream["duration"]]
            .into_iter()
            .filter_map(|v| s(v).parse::<f64>().ok())
            .find(|d| d.is_finite() && *d > 0.)
            .ok_or("无法校验语音时长")?;
        info["duration"] = duration.into();
    }
    let duration = info["duration"].as_f64().unwrap();
    if duration > limits["maxSeconds"].as_f64().unwrap() {
        return Err(format!("时长 {} 超过上限", format_duration(duration)));
    }
    if duration > 60. {
        info["warnings"] = json!(["QQ 会显示为长语音"])
    }
    info["detail"] = describe_audio(&info).into();
    Ok(info)
}

pub(super) fn process(
    job: &Job,
    path: &Path,
    plan: &Value,
    limits: &Value,
    cancel: &dyn Fn() -> bool,
) -> Result<(PathBuf, Value), String> {
    let mut info = probe(job, path, limits, cancel)?;
    let (filter, detail, mode) = if let Some(loudness) = plan["loudness"].as_f64() {
        (
            format!("loudnorm=I={loudness}:TP=-1.5:LRA=11"),
            format!("智能音量（响度归一 {loudness} LUFS）"),
            "loudnorm",
        )
    } else if let Some(volume) = plan["volume"].as_f64().filter(|v| (*v - 1.).abs() > 1e-9) {
        (
            format!("volume={volume}"),
            format!(
                "音量{}至 {}%",
                if volume > 1. { "提升" } else { "压低" },
                (volume * 100.).round()
            ),
            "volume",
        )
    } else {
        info["audioMode"] = "original".into();
        info["audioProcessing"] = "原始音量".into();
        return Ok((path.to_owned(), info));
    };
    // Preserve common audio containers. The WAV retry also covers systems
    // whose ffmpeg build lacks an optional encoder.
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let encode = |ext: &str| -> Result<(PathBuf, Value), String> {
        let out = job.0.join(format!("processed.{ext}"));
        let mut cmd = Command::new("/usr/bin/ffmpeg");
        cmd.args(INPUT).args(["-nostdin", "-i"]).arg(path).args([
            "-map",
            "0:a:0",
            "-vn",
            "-map_metadata",
            "-1",
            "-af",
            &filter,
            "-ac",
            "1",
            "-ar",
            "24000",
        ]);
        if ext == "wav" {
            cmd.args(["-c:a", "pcm_s16le"]);
        }
        cmd.args([
            "-fs",
            &(limits["maxBytes"].as_u64().unwrap() + 1).to_string(),
        ])
        .arg(&out);
        job.run(&mut cmd, None, None, 120, cancel)?;
        let processed = probe(job, &out, limits, cancel)?;
        Ok((out, processed))
    };
    let (out, processed) = if matches!(
        ext,
        "mp3" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "flac" | "wma"
    ) {
        match encode(ext) {
            Err(e) if cancel() || e == "语音处理超时" => return Err(e),
            Err(_) => encode("wav")?,
            Ok(done) => done,
        }
    } else {
        encode("wav")?
    };
    // Match the source metadata shown in the console's dry run. The wire
    // file has independently passed size and duration checks above.
    info["processedBytes"] = processed["bytes"].clone();
    info["audioMode"] = mode.into();
    info["audioProcessing"] = detail.into();
    Ok((out, info))
}

/// Decode gateway bytes only. Never interpret a gateway file name as a host path.
pub(crate) fn incoming(
    root: &Path,
    bytes: &[u8],
    cancel: &dyn Fn() -> bool,
) -> Result<Value, String> {
    check(cancel)?;
    if !(4..=20 * 1024 * 1024).contains(&bytes.len()) {
        return Err("语音输入大小无效".into());
    }
    if bytes
        .strip_prefix(&[2])
        .unwrap_or(bytes)
        .starts_with(b"#!SILK")
    {
        return Err("网关返回未解码的 SILK，请开启 MP3 转码或参考语音转写".into());
    }
    if !(bytes.starts_with(b"ID3")
        || bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0
        || bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE")
        || bytes.starts_with(b"OggS")
        || bytes.starts_with(b"fLaC")
        || bytes.get(4..8) == Some(b"ftyp")
        || bytes.starts_with(b"#!AMR"))
    {
        return Err("不支持的语音容器格式".into());
    }
    let job = Job::new(root)?;
    let src = job.0.join("received.audio");
    let dst = job.0.join("received.mp3");
    fs::write(&src, bytes).map_err(|_| "写入语音数据失败")?;
    let transcode = job.run(
        Command::new("/usr/bin/ffmpeg")
            .args(INPUT)
            .args(["-nostdin", "-t", "180", "-i"])
            .arg(&src)
            .args([
                "-vn",
                "-map",
                "0:a:0",
                "-map_metadata",
                "-1",
                "-ac",
                "1",
                "-ar",
                "22050",
                "-b:a",
                "64k",
                "-fs",
                "4194305",
            ])
            .arg(&dst),
        None,
        None,
        25,
        cancel,
    );
    if let Err(e) = transcode {
        check(cancel)?;
        // Only use a native MCP type when both magic and the probed audio
        // stream agree, and the unmodified clip meets the same duration cap.
        let info = probe(
            &job,
            &src,
            &json!({"maxSeconds":180,"maxBytes":4<<20}),
            cancel,
        )?;
        let mime = match s(&info["codec"]) {
            "mp3" if bytes.starts_with(b"ID3") || bytes[0] == 0xff => "audio/mpeg",
            "vorbis" | "opus" if bytes.starts_with(b"OggS") => "audio/ogg",
            codec if codec.starts_with("pcm_") && bytes.starts_with(b"RIFF") => "audio/wav",
            _ => return Err(e),
        };
        check(cancel)?;
        return Ok(
            json!({"ok":true,"mimeType":mime,"data":B64.encode(bytes),"bytes":bytes.len(),"transcoded":false}),
        );
    }
    let data = read_audio(&dst, 4 * 1024 * 1024)?;
    check(cancel)?;
    Ok(
        json!({"ok":true,"mimeType":"audio/mpeg","data":B64.encode(&data),"bytes":data.len(),"transcoded":true,"maxSecondsApplied":180}),
    )
}
