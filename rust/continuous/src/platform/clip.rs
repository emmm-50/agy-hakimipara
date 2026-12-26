//! Only decoded bytes cross the FFmpeg boundary. Use the same isolated,
//! cancellable subprocess owner as voice. Never hand it an upstream locator.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, path::Path, process::Command};

pub(super) fn grid(root: &Path, bytes: &[u8], cancel: &Cancel) -> Result<Value> {
    let format = if bytes.get(4..8) == Some(b"ftyp") {
        "mov"
    } else if bytes.starts_with(b"\x1a\x45\xdf\xa3") {
        "matroska"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI ") {
        "avi"
    } else {
        return Err("unsupported_video_container");
    };
    let stopped = || cancel.load(Ordering::Acquire);
    let job = crate::voice::Job::new(root).map_err(|_| "video_workspace_unavailable")?;
    let input = job.0.join("clip");
    let probe = job.0.join("probe.json");
    let output = job.0.join("grid.jpg");
    fs::write(&input, bytes).map_err(|_| "video_input_failed")?;
    // Explicit demuxer and local-file protocol exclude playlists and network IO.
    let source = [
        "-v",
        "error",
        "-max_alloc",
        "67108864",
        "-protocol_whitelist",
        "file",
        "-probesize",
        "4194304",
        "-f",
        format,
        "-threads",
        "1",
        "-max_pixels",
        "16777216",
    ];
    job.run(
        Command::new("/usr/bin/ffprobe")
            .args(source)
            .args([
                "-select_streams",
                "V:0",
                "-show_entries",
                "stream=width,height,duration:format=duration",
                "-of",
                "json",
                "-i",
            ])
            .arg(&input),
        None,
        Some(&probe),
        8,
        &stopped,
    )
    .map_err(|_| "video_probe_failed")?;
    let probe: Value = serde_json::from_slice(&fs::read(probe).map_err(|_| "video_probe_failed")?)
        .map_err(|_| "video_probe_failed")?;
    let stream = &probe["streams"][0];
    let dim = |k: &str| stream[k].as_u64().unwrap_or(0);
    if !(1..=16_777_216).contains(&dim("width").saturating_mul(dim("height"))) {
        return Err("invalid_video_dimensions");
    }
    let duration = [&stream["duration"], &probe["format"]["duration"]]
        .into_iter()
        .filter_map(|v| v.as_str()?.parse::<f64>().ok())
        .find(|s| s.is_finite() && *s > 0.)
        .ok_or("invalid_video_duration")?;
    // Cover short clips as well as long ones. Cap the decoded interval and
    // avoid generating hundreds of duplicate frames on malformed timestamps.
    let seconds = duration.clamp(0.3, 180.);
    let filter=format!("setpts=PTS-STARTPTS,fps=fps=9/{seconds:.6}:round=up:eof_action=pass,scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2,setsar=1,tile=3x3:padding=2:color=black");
    job.run(
        Command::new("/usr/bin/ffmpeg")
            .args(source)
            .args(["-nostdin", "-t", "180", "-i"])
            .arg(&input)
            .args([
                "-map",
                "0:V:0",
                "-an",
                "-sn",
                "-dn",
                "-map_metadata",
                "-1",
                "-filter_threads",
                "1",
                "-vf",
                &filter,
                "-frames:v",
                "1",
                "-threads",
                "1",
                "-q:v",
                "4",
                "-fs",
                "1572865",
                "-update",
                "1",
            ])
            .arg(&output),
        None,
        None,
        25,
        &stopped,
    )
    .map_err(|_| "video_grid_failed")?;
    let image = fs::read(output).map_err(|_| "video_grid_failed")?;
    if image.len() > 1_572_864 || crate::imagegen::mime(&image) != Ok("image/jpeg") {
        return Err("invalid_video_grid");
    }
    Ok(
        json!({"mode":"grid","mimeType":"image/jpeg","data":STANDARD.encode(&image),"bytes":image.len(),"durationSeconds":duration,"truncated":duration>180.}),
    )
}
