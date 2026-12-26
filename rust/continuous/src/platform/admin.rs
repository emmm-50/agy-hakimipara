//! The console can select previously authorized loopback endpoints. It
//! cannot introduce a new dial target, supply credentials or start a client.
use super::*;
use query::{clean, fetch, number};

fn address(raw: &str, scheme: &str) -> Result<String> {
    let (_, url) = endpoint(raw, scheme)?;
    Ok(if scheme == "http" {
        url.trim_end_matches('/').to_owned()
    } else {
        url
    })
}

pub(crate) fn config(payload: &Value, current: &Value) -> Result<Value> {
    let body = payload.as_object().ok_or("invalid_platform_config")?;
    if body.keys().any(|k| {
        !matches!(
            k.as_str(),
            "mode"
                | "preset"
                | "wsUrl"
                | "httpUrl"
                | "reversePath"
                | "reversePort"
                | "silenceWarnMs"
                | "requestTimeoutMs"
                | "accessToken"
                | "httpAccessToken"
                | "tokenInQuery"
                | "clearToken"
        )
    }) {
        return Err("invalid_platform_config");
    }
    if ["accessToken", "httpAccessToken"]
        .iter()
        .any(|k| payload.get(*k).is_some_and(|v| v != ""))
        || ["tokenInQuery", "clearToken"]
            .iter()
            .any(|k| payload.get(*k).is_some_and(|v| v != false))
    {
        return Err("platform_auth_not_editable");
    }
    if payload.get("preset").is_some_and(|v| {
        !v.as_str().is_some_and(|s| {
            s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
    }) {
        return Err("invalid_platform_preset");
    }
    let field = |k: &str| payload.get(k).or_else(|| current.get(k));
    let mode = field("mode")
        .map_or(Some("ws-reverse"), Value::as_str)
        .ok_or("invalid_platform_mode")?;
    if !matches!(mode, "ws-reverse" | "ws" | "hybrid") {
        return Err("invalid_platform_mode");
    }
    let mut next = json!({"mode":mode});
    for (k, scheme) in [("wsUrl", "ws"), ("httpUrl", "http")] {
        let raw = field(k)
            .map_or(Some(""), Value::as_str)
            .ok_or("invalid_platform_url")?
            .trim();
        let required = match scheme {
            "ws" => mode == "ws",
            _ => mode == "hybrid",
        };
        if raw.is_empty() {
            if required {
                return Err("missing_platform_endpoint");
            }
            continue;
        }
        let normalized = address(raw, scheme)?;
        // The HTML form posts hidden fields too. Validate every supplied
        // address but never retain an inactive endpoint on a mode switch.
        if mode == "ws-reverse" || mode == "ws" && scheme == "http" {
            continue;
        }
        let allowed = current[k]
            .as_str()
            .ok_or("platform_endpoint_not_authorized")?;
        if address(allowed, scheme)? != normalized {
            return Err("platform_endpoint_not_authorized");
        }
        next[k] = normalized.into();
    }
    let path = field("reversePath")
        .map_or(Some("/onebot/v11/ws"), Value::as_str)
        .ok_or("invalid_platform_path")?
        .trim()
        .trim_matches('/');
    if path.is_empty() || !path_ok(path) || path.split('/').any(|p| p.is_empty() || p == ".") {
        return Err("invalid_platform_path");
    }
    next["reversePath"] = format!("/{path}").into();
    let port = field("reversePort")
        .map_or(Some(0), Value::as_u64)
        .ok_or("invalid_platform_port")?;
    if port != 0
        && (!(1024..=65535).contains(&port) || port == 3120 || current["reversePort"] != port)
    {
        return Err("invalid_platform_port");
    }
    if next["wsUrl"].is_null() {
        next["reversePort"] = port.into()
    }
    for (k, min, max) in [
        ("silenceWarnMs", 60000, 86400000),
        ("requestTimeoutMs", 100, 30000),
    ] {
        if let Some(value) = field(k) {
            let n = value.as_u64().ok_or("invalid_platform_timeout")?;
            next[k] = n.clamp(min, max).into()
        }
    }
    Ok(next)
}

impl MediaReader {
    /// Run on a read worker. Only the bound transport can supply a peer or
    /// fallback HTTP URL. Neither endpoint nor response text is echoed back.
    pub(crate) fn probe(&self) -> Result<Value> {
        let start = Instant::now();
        let owner = &self.0;
        let cancel = Arc::new(AtomicBool::new(false));
        let call = |action: &str| fetch(owner, &cancel, action, json!({}));
        let has_ws = !owner
            .peers
            .lock()
            .map_err(|_| "platform_closed")?
            .is_empty();
        let login = call("get_login_info")?;
        let id = number(&login["user_id"])
            .filter(|v| *v > 0)
            .ok_or("invalid_platform_login")?;
        if owner
            .expected_id
            .is_some_and(|expected| expected != id as u64)
        {
            return Err("platform_account_mismatch");
        }
        let mut warnings = Vec::new();
        let mut version = Value::Null;
        let mut status = Value::Null;
        if let Ok(v) = call("get_version_info") {
            version = json!({});
            for k in ["app_name", "app_version", "protocol_version"] {
                if let Some(raw) = v[k].as_str() {
                    version[k] = clean(raw, 80).into()
                }
            }
        } else {
            warnings.push("协议端未提供版本信息")
        }
        if let Ok(v) = call("get_status") {
            status = json!({"online":v["online"].as_bool(),"good":v["good"].as_bool()});
            if status["online"] == false || status["good"] == false {
                warnings.push("协议端报告账号离线或状态异常")
            }
        }
        let http = if let Some(base) = &owner.http {
            if !has_ws {
                warnings.push("WebSocket 尚未连入，登录信息由 HTTP 端提供");
                Some(true)
            } else {
                let matched = matches!(delivery::http(owner,&cancel,base,"get_login_info",&json!({}),owner.timeout.min(Duration::from_millis(1800))),
                    delivery::Receipt::Accepted(v) if number(&v["user_id"])==Some(id));
                if !matched {
                    warnings.push("HTTP 登录探测失败或两端账号不一致")
                }
                Some(matched)
            }
        } else {
            None
        };
        if owner.stopped() {
            return Err("platform_closed");
        }
        Ok(
            json!({"ok":true,"mode":self.1,"latencyMs":start.elapsed().as_millis() as u64,
            "self":{"user_id":id,"nickname":clean(login["nickname"].as_str().unwrap_or(""),80)},
            "version":version,"status":status,"partialWarning":warnings.join("；"),"httpReachable":http}),
        )
    }
}
