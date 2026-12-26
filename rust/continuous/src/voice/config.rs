use super::s;
use serde_json::{json, Value};
fn defaults() -> Value {
    json!({
      "enabled": false,
      "engine": "edge",
      "voice": "zh-CN-XiaoyiNeural",
      "rate": "+0%",
      "pitch": "+0Hz",
      "fallbackToSystem": true,
      "fallbackToText": true,
      "maxTextChars": 180,
      "doubaoApiKey": "",
      "doubaoVoice": "zh_female_vv_uranus_bigtts",
      "doubaoResourceId": "",
      "doubaoSpeedRatio": 1,
      "geminiApiKey": "",
      "geminiBaseUrl": "",
      "geminiModel": "gemini-3.8-flash-lite-tts",
      "geminiVoice": "Kore",
      "googlecloudApiKey": "",
      "googlecloudBaseUrl": "",
      "googlecloudLanguageCode": "cmn-CN",
      "googlecloudVoice": "cmn-CN-Wavenet-A",
      "googlecloudSpeakingRate": 1,
      "googlecloudPitch": 0,
      "googlecloudVolumeGainDb": 0,
      "googlecloudEffectsProfile": "",
      "openaiBaseUrl": "",
      "openaiApiKey": "",
      "openaiModel": "tts-1",
      "openaiVoice": "alloy",
      "gptsovitsUrl": "http://127.0.0.1:9880/tts",
      "gptsovitsRefAudio": "",
      "gptsovitsPromptText": "",
      "gptsovitsPromptLang": "zh",
      "gptsovitsTextLang": "zh",
    })
}
fn voices() -> Value {
    json!({
    "voices":[
      { "id": "zh-CN-XiaoyiNeural", "name": "晓伊 · 活泼少女（推荐默认）", "locale": "zh-CN" },
      { "id": "zh-CN-XiaoxiaoNeural", "name": "晓晓 · 温暖自然", "locale": "zh-CN" },
      { "id": "zh-CN-YunxiNeural", "name": "云希 · 阳光少年", "locale": "zh-CN" },
      { "id": "zh-CN-YunyangNeural", "name": "云扬 · 沉稳播音", "locale": "zh-CN" },
      { "id": "zh-CN-liaoning-XiaobeiNeural", "name": "晓北 · 东北幽默", "locale": "zh-CN" },
      { "id": "zh-CN-shaanxi-XiaoniNeural", "name": "晓妮 · 陕西特色", "locale": "zh-CN" },
      { "id": "zh-TW-HsiaoChenNeural", "name": "晓臻 · 台湾软萌", "locale": "zh-TW" },
    ],

    "doubaoVoices":[
      { "id": "zh_female_vv_uranus_bigtts", "name": "Vivi 2.0 · 自然通用女声（推荐默认）", "ver": "2.0" },
      { "id": "zh_female_sajiaoxuemei_uranus_bigtts", "name": "撒娇学妹 2.0 · 角色扮演", "ver": "2.0" },
      { "id": "zh_female_qiaopinv_uranus_bigtts", "name": "俏皮女声 2.0 · 灵动活泼", "ver": "2.0" },
      { "id": "zh_female_kailangjiejie_uranus_bigtts", "name": "开朗姐姐 2.0 · 亲和热情", "ver": "2.0" },
      { "id": "zh_female_qinqienv_uranus_bigtts", "name": "亲切女声 2.0 · 温柔自然", "ver": "2.0" },
      { "id": "zh_female_gufengshaoyu_uranus_bigtts", "name": "古风少御 2.0 · 角色扮演", "ver": "2.0" },
      { "id": "zh_female_xiaohe_uranus_bigtts", "name": "小何 2.0 · 清新女声", "ver": "2.0" },
      { "id": "zh_female_shuangkuaisisi_moon_bigtts", "name": "爽快思思 1.0 · 清脆口语", "ver": "1.0" },
      { "id": "zh_male_yangguangqingnian_moon_bigtts", "name": "阳光青年 1.0 · 少年音", "ver": "1.0" },
    ],

    "googlecloudVoices":[
      { "id": "cmn-CN-Wavenet-A", "name": "cmn-CN-Wavenet-A · 普通话女声 A（推荐默认）", "lang": "cmn-CN" },
      { "id": "cmn-CN-Wavenet-D", "name": "cmn-CN-Wavenet-D · 普通话女声 D（清晰自然）", "lang": "cmn-CN" },
      { "id": "cmn-CN-Wavenet-B", "name": "cmn-CN-Wavenet-B · 普通话男声 B", "lang": "cmn-CN" },
      { "id": "cmn-CN-Wavenet-C", "name": "cmn-CN-Wavenet-C · 普通话男声 C", "lang": "cmn-CN" },
      { "id": "cmn-CN-Chirp3-HD-Aoede", "name": "cmn-CN-Chirp3-HD-Aoede · 普通话高清女声 Aoede", "lang": "cmn-CN" },
      { "id": "cmn-CN-Chirp3-HD-Leda", "name": "cmn-CN-Chirp3-HD-Leda · 普通话高清少女 Leda", "lang": "cmn-CN" },
      { "id": "cmn-CN-Chirp3-HD-Kore", "name": "cmn-CN-Chirp3-HD-Kore · 普通话高清女声 Kore", "lang": "cmn-CN" },
      { "id": "cmn-CN-Chirp3-HD-Puck", "name": "cmn-CN-Chirp3-HD-Puck · 普通话高清男声 Puck", "lang": "cmn-CN" },
      { "id": "cmn-TW-Wavenet-A", "name": "cmn-TW-Wavenet-A · 台湾国语女声 A", "lang": "cmn-TW" },
      { "id": "cmn-TW-Wavenet-B", "name": "cmn-TW-Wavenet-B · 台湾国语男声 B", "lang": "cmn-TW" },
      { "id": "cmn-TW-Wavenet-C", "name": "cmn-TW-Wavenet-C · 台湾国语男声 C", "lang": "cmn-TW" },
      { "id": "yue-HK-Standard-A", "name": "yue-HK-Standard-A · 粤语女声 A", "lang": "yue-HK" },
      { "id": "yue-HK-Standard-C", "name": "yue-HK-Standard-C · 粤语女声 C", "lang": "yue-HK" },
      { "id": "yue-HK-Standard-B", "name": "yue-HK-Standard-B · 粤语男声 B", "lang": "yue-HK" },
      { "id": "yue-HK-Standard-D", "name": "yue-HK-Standard-D · 粤语男声 D", "lang": "yue-HK" },
    ],
    })
}
fn signed(raw: &str, unit: &str, max: i32) -> String {
    let n = raw
        .to_ascii_lowercase()
        .strip_suffix(&unit.to_ascii_lowercase())
        .filter(|v| v.trim_start_matches(['-', '+']).len() <= 3)
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or_default()
        .clamp(-50, max);
    format!("{n:+}{unit}")
}

const KEYS: [(&str, &str); 4] = [
    ("doubaoApiKey", "Doubao"),
    ("geminiApiKey", "Gemini"),
    ("googlecloudApiKey", "Googlecloud"),
    ("openaiApiKey", "Openai"),
];

pub(crate) fn normalize(raw: &Value, prev: &Value) -> Value {
    let mut out = defaults();
    for (k, v) in out.as_object_mut().unwrap() {
        let Some(val) = raw.get(k).or_else(|| prev.get(k)) else {
            continue;
        };
        if v.is_boolean() {
            *v = (if k == "enabled" {
                val == true
            } else {
                val != false
            })
            .into();
            continue;
        }
        if v.is_number() {
            let Some(n) = val
                .as_f64()
                .or_else(|| val.as_str()?.parse::<f64>().ok())
                .filter(|n| n.is_finite())
            else {
                continue;
            };
            let (min, max, scale) = match k.as_str() {
                "maxTextChars" => {
                    *v = (n.round().clamp(20., 400.) as u64).into();
                    continue;
                }
                "googlecloudPitch" => (-20., 20., 10.),
                "googlecloudVolumeGainDb" => (-96., 16., 10.),
                "googlecloudSpeakingRate" => (0.25, 4., 100.),
                _ => (0.5, 2., 100.),
            };
            *v = ((n.clamp(min, max) * scale).round() / scale).into();
            continue;
        }
        let limit = match k.as_str() {
            "doubaoResourceId" => 60,
            "googlecloudVoice" | "doubaoVoice" => 100,
            "googlecloudLanguageCode" => 24,
            "gptsovitsPromptLang" | "gptsovitsTextLang" => 16,
            "gptsovitsRefAudio" => 260,
            k if k.ends_with("Url") || k == "gptsovitsPromptText" => 240,
            k if k.ends_with("ApiKey") => 300,
            _ => 80,
        };
        let text: String = s(val)
            .chars()
            .filter(|c| !c.is_ascii_control())
            .take(limit)
            .collect();
        let t = text.trim();
        if t.is_empty() {
            continue;
        }
        *v = match k.as_str() {
            "engine"
                if !matches!(
                    t,
                    "edge"
                        | "doubao"
                        | "gemini"
                        | "googlecloud"
                        | "openai"
                        | "gptsovits"
                        | "system"
                ) =>
            {
                continue
            }
            "voice"
                if t.len() < 3
                    || !t
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) =>
            {
                continue
            }
            "rate" => signed(t, "%", 100).into(),
            "pitch" => signed(t, "Hz", 50).into(),
            k if k.ends_with("BaseUrl") => t.trim_end_matches('/').into(),
            _ => t.into(),
        };
    }
    for (k, provider) in KEYS {
        let base = format!("{}BaseUrl", provider.to_ascii_lowercase());
        if s(&out[&base]) != s(&prev[&base]) && s(&raw[k]).is_empty() {
            out[k] = "".into();
            continue;
        }
        if raw.get(k).is_some()
            && s(&out[k]).is_empty()
            && raw[format!("clear{provider}Secret")] != true
        {
            out[k] = s(&prev[k]).into()
        }
    }
    if s(&out["gptsovitsUrl"]) != s(&prev["gptsovitsUrl"]) {
        for k in ["gptsovitsRefAudio", "gptsovitsPromptText"] {
            if raw.get(k).is_none() {
                out[k] = "".into()
            }
        }
    }
    if raw.get("googlecloudLanguageCode").is_some() && s(&raw["googlecloudLanguageCode"]).is_empty()
    {
        let mut chunks = s(&out["googlecloudVoice"]).split('-');
        if let (Some(lang), Some(region)) = (chunks.next(), chunks.next()) {
            if (2..=3).contains(&lang.len())
                && region.len() == 2
                && lang.bytes().all(|b| b.is_ascii_lowercase())
                && region.bytes().all(|b| b.is_ascii_uppercase())
            {
                out["googlecloudLanguageCode"] = format!("{lang}-{region}").into()
            }
        }
    }
    out
}
pub(crate) fn config(tts: &Value) -> Value {
    let mut cfg = normalize(tts, &Value::Null);
    for (k, provider) in KEYS {
        let present = !s(&cfg[k]).is_empty();
        cfg.as_object_mut().unwrap().remove(k);
        cfg[format!("has{provider}ApiKey")] = present.into()
    }
    let mut out = voices();
    out["config"] = cfg;
    out["ok"] = true.into();
    out
}
