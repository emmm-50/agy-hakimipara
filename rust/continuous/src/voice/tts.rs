use super::*;
use crate::service_http;
use std::{fs, process::Command};

fn endpoint(base: &str, suffix: &str) -> String {
    if base.ends_with(suffix) {
        return base.into();
    }
    let version = base
        .rsplit('/')
        .next()
        .and_then(|s| s.strip_prefix('v'))
        .unwrap_or("");
    let major = version.split("beta").next().unwrap_or("");
    if !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()) {
        format!("{base}{suffix}")
    } else {
        format!("{base}/v1{suffix}")
    }
}

fn decode(v: &Value) -> Result<Vec<u8>, String> {
    B64.decode(s(v)).map_err(|_| "TTS 音频编码无效".into())
}
fn gemini(data: &Value) -> Result<Vec<u8>, String> {
    let audio = |v: &&Value| {
        !s(&v["data"]).is_empty()
            && (v["type"] == "audio"
                || s(&v["mime_type"]).starts_with("audio/")
                || s(&v["mimeType"]).starts_with("audio/"))
    };
    let part = data["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|step| step["content"].as_array().into_iter().flatten())
        .rev()
        .find(audio)
        .or_else(|| {
            [&data["output_audio"], &data["outputAudio"]]
                .into_iter()
                .find(|v| v["data"].is_string())
        })
        .or_else(|| data["outputs"].as_array().into_iter().flatten().find(audio))
        .ok_or("Gemini TTS 响应未包含音频数据")?;
    decode(&part["data"])
}
fn doubao(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    for obj in serde_json::Deserializer::from_slice(raw).into_iter::<Value>() {
        let v = obj.map_err(|_| "豆包 TTS 响应无效")?;
        if let Some(code) = v["header"]["code"].as_i64().or_else(|| v["code"].as_i64()) {
            if code != 0 && code != 20000000 {
                return Err(format!("豆包语音合成失败 ({code})"));
            }
        }
        if v["data"].is_string() {
            result.extend(decode(&v["data"])?)
        }
    }
    Ok(result)
}

fn remote(cfg: &Value, trusted: &Value, text: &str) -> Result<Vec<u8>, String> {
    let engine = s(&cfg["engine"]);
    let mut headers = vec![("Content-Type", "application/json")];
    let key = s(&cfg[format!("{engine}ApiKey")]);
    if matches!(engine, "gemini" | "googlecloud" | "doubao") && key.is_empty() {
        return Err(format!("{engine} TTS 尚未配置 API Key"));
    }
    let auth;
    let uuid;
    let (url, payload) = match engine {
        "doubao" => {
            let speaker = s(&cfg["doubaoVoice"]);
            let resource = match s(&cfg["doubaoResourceId"]) {
                "" if speaker.to_ascii_lowercase().contains("uranus") => "seed-tts-2.0",
                "" => "seed-tts-1.0",
                r => r,
            };
            uuid = fs::read_to_string("/proc/sys/kernel/random/uuid")
                .map_err(|_| "无法生成请求标识")?;
            headers.extend([
                ("X-Api-Key", key),
                ("X-Api-Resource-Id", resource),
                ("X-Api-Request-Id", uuid.trim()),
            ]);
            let mut audio = json!({"format":"mp3","sample_rate":24000});
            let speed = cfg["doubaoSpeedRatio"].as_f64().unwrap_or(1.);
            if speed != 1. {
                audio["speech_rate"] = ((speed - 1.) * 100.).round().into()
            }
            (
                "https://openspeech.bytedance.com/api/v3/tts/unidirectional".to_string(),
                json!({"user":{"uid":"hakimi"},"req_params":{"text":text,"speaker":speaker,"audio_params":audio}}),
            )
        }
        "gemini" => {
            headers.push(("x-goog-api-key", key));
            let base = match s(&cfg["geminiBaseUrl"]) {
                "" => "https://generativelanguage.googleapis.com",
                b => b,
            };
            (
                format!("{base}/v1beta/interactions"),
                json!({"model":cfg["geminiModel"],"input":[{"type":"user_input","content":[{"type":"text","text":text}]}],
 "response_format":{"type":"audio"},"generation_config":{"speech_config":[{"voice":cfg["geminiVoice"]}]}}),
            )
        }
        "googlecloud" => {
            headers.push(("X-Goog-Api-Key", key));
            let base = match s(&cfg["googlecloudBaseUrl"]) {
                "" => "https://texttospeech.googleapis.com",
                b => b,
            };
            let name = s(&cfg["googlecloudVoice"]);
            let mut audio = json!({"audioEncoding":"MP3","speakingRate":cfg["googlecloudSpeakingRate"],"volumeGainDb":cfg["googlecloudVolumeGainDb"]});
            if !name.to_ascii_lowercase().contains("chirp3")
                && cfg["googlecloudPitch"].as_f64() != Some(0.)
            {
                audio["pitch"] = cfg["googlecloudPitch"].clone()
            }
            if !s(&cfg["googlecloudEffectsProfile"]).is_empty() {
                audio["effectsProfileId"] = json!([cfg["googlecloudEffectsProfile"]])
            }
            (
                endpoint(base, "/text:synthesize"),
                json!({"input":{"text":text},"voice":{"name":name,"languageCode":cfg["googlecloudLanguageCode"]},"audioConfig":audio}),
            )
        }
        "openai" => {
            let base = s(&cfg["openaiBaseUrl"]);
            if base.is_empty() {
                return Err("OpenAI 兼容 TTS 尚未配置 Base URL".into());
            }
            if !key.is_empty() {
                auth = format!("Bearer {key}");
                headers.push(("Authorization", &auth))
            }
            (
                endpoint(base, "/audio/speech"),
                json!({"model":cfg["openaiModel"],"voice":cfg["openaiVoice"],"input":text,"response_format":"mp3"}),
            )
        }
        "gptsovits" => {
            let mut payload = json!({"text":text,"text_lang":cfg["gptsovitsTextLang"],"prompt_lang":cfg["gptsovitsPromptLang"],"media_type":"wav"});
            if !s(&cfg["gptsovitsRefAudio"]).is_empty() {
                payload["ref_audio_path"] = cfg["gptsovitsRefAudio"].clone()
            }
            if !s(&cfg["gptsovitsPromptText"]).is_empty() {
                payload["prompt_text"] = cfg["gptsovitsPromptText"].clone()
            }
            (s(&cfg["gptsovitsUrl"]).into(), payload)
        }
        _ => return Err("未知语音引擎".into()),
    };
    // A console preview (or a previously saved setting) is not authority
    // to call an arbitrary service on the host. Pin the entire configured
    // base, not just the port. The transport separately checks DNS and TLS.
    let host = url
        .split_once("://")
        .map(|(_, v)| v.split([':', '/', '?', '#']).next().unwrap_or_default());
    if host == Some("127.0.0.1") {
        let field = match engine {
            "gemini" => "geminiBaseUrl",
            "googlecloud" => "googlecloudBaseUrl",
            "openai" => "openaiBaseUrl",
            "gptsovits" => "gptsovitsUrl",
            _ => return Err("voice_loopback_denied".into()),
        };
        let allowed = s(&trusted[field]);
        let expected = if engine == "gptsovits" {
            allowed
        } else {
            allowed.trim_end_matches('/')
        };
        if expected.is_empty() || expected != s(&cfg[field]) {
            return Err("voice_loopback_denied".into());
        }
    }
    let response = service_http::request(
        &url,
        "POST",
        &headers,
        payload.to_string().as_bytes(),
        32 * 1024 * 1024,
        if engine == "gptsovits" { 60 } else { 45 },
    )?;
    if !(200..300).contains(&response.status) {
        return Err(format!("{engine} TTS 请求失败 (HTTP {})", response.status));
    }
    match engine {
        "doubao" => doubao(&response.body),
        "gemini" | "googlecloud" => {
            let data: Value =
                serde_json::from_slice(&response.body).map_err(|_| "TTS 响应格式无效")?;
            if engine == "gemini" {
                gemini(&data)
            } else {
                decode(&data["audioContent"])
            }
        }
        _ => Ok(response.body),
    }
}
fn local(
    job: &Job,
    voice: &Value,
    cfg: &Value,
    text: &str,
    edge: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let input = job.0.join("text.txt");
    fs::write(&input, text).map_err(|_| "写入语音输入失败")?;
    let out = job.0.join(if edge { "speech.mp3" } else { "speech.wav" });
    if edge {
        if voice["online"] != true {
            return Err("在线语音引擎未启用".into());
        }
        let binary = voice["edgeTtsPath"].as_str().unwrap_or("/usr/bin/edge-tts");
        if !Path::new(binary).is_absolute() {
            return Err("Edge TTS 程序路径无效".into());
        }
        job.run(
            Command::new(binary)
                .args(["--voice", s(&cfg["voice"])])
                .arg(format!("--rate={}", s(&cfg["rate"])))
                .arg(format!("--pitch={}", s(&cfg["pitch"])))
                .arg("--file")
                .arg(&input)
                .arg("--write-media")
                .arg(&out),
            None,
            None,
            25,
            cancel,
        )?;
    } else {
        let exe = std::env::current_exe().map_err(|_| "系统语音程序不可用")?;
        job.run(
            Command::new(exe).arg("--voice-system"),
            Some(&input),
            Some(&out),
            25,
            cancel,
        )?;
    }
    read_audio(&out, DEFAULT_MAX_BYTES)
}

pub(super) fn audited_text(voice: &Value, cfg: &Value, text: &str) -> Result<String, String> {
    let clean = clean_text_for_tts(text, cfg["maxTextChars"].as_f64());
    // Audit both forms. Removing markdown can join fragments into a secret.
    for candidate in [text, clean.as_str()] {
        if hakimi_continuous::sensitive_text(candidate)
            || [cfg, &voice["tts"], &voice["trustedTts"]]
                .iter()
                .any(|source| {
                    [
                        "doubaoApiKey",
                        "geminiApiKey",
                        "googlecloudApiKey",
                        "openaiApiKey",
                    ]
                    .iter()
                    .any(|field| {
                        let secret = s(&source[*field]);
                        !secret.is_empty() && candidate.contains(secret)
                    })
                })
        {
            return Err("voice_sensitive_text".into());
        }
    }
    if clean.is_empty() {
        return Err("语音文本清洗后为空".into());
    }
    Ok(clean)
}

pub(super) fn synth(
    job: &Job,
    voice: &Value,
    cfg: &Value,
    clean: String,
    cancel: &dyn Fn() -> bool,
) -> Result<(PathBuf, Value), String> {
    let mut engine = s(&cfg["engine"]);
    check(cancel)?;
    let bytes = match engine {
        "system" => local(job, voice, cfg, &clean, false, cancel)?,
        "edge" => match local(job, voice, cfg, &clean, true, cancel) {
            Ok(v) => v,
            Err(_) if cfg["fallbackToSystem"] == true && !cancel() => {
                engine = "system";
                local(job, voice, cfg, &clean, false, cancel)?
            }
            Err(e) => return Err(e),
        },
        _ if voice["online"] != true => return Err("在线语音引擎未启用".into()),
        _ => remote(cfg, &voice["trustedTts"], &clean)?,
    };
    check(cancel)?;
    if bytes.len() < 256 || bytes.len() > DEFAULT_MAX_BYTES as usize {
        return Err("合成音频大小无效".into());
    }
    let (ext, mime) = if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
        ("wav", "audio/wav")
    } else if bytes.starts_with(b"ID3") || bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0 {
        ("mp3", "audio/mpeg")
    } else {
        return Err("合成引擎未返回 WAV 或 MP3 音频".into());
    };
    let path = job.0.join(format!("input.{ext}"));
    fs::write(&path, &bytes).map_err(|_| "写入合成音频失败")?;
    Ok((
        path,
        json!({"engineUsed":engine,"cleanText":clean,"mimeType":mime,"fallbackText":false}),
    ))
}
