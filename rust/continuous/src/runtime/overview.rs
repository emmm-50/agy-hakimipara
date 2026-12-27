//! Read-only transport views. The runtime first asks Host to authorize a
//! same-scope status request, including its current policy and console grants.
use super::{model, Platform, Result};
use serde_json::{json, Value};

pub(super) fn handles(path: &str) -> bool {
    matches!(
        path,
        "/api/status"
            | "/api/doctor"
            | "/api/security"
            | "/api/onebot/config"
            | "/api/onebot/contacts"
            | "/api/pending"
            | "/api/presets"
    )
}

fn unavailable(reason: &str) -> Value {
    json!({"ok":false,"error":reason,"status":501})
}

pub(super) fn project(
    req: &Value,
    config: &Value,
    platform: Option<&Platform>,
    pool: Option<&model::Pool>,
    status: &mut Value,
) -> Result<bool> {
    let request = &req["request"];
    let path = request["path"].as_str().unwrap_or_default();
    if request["method"] != "GET" || !handles(path) {
        return Ok(false);
    }
    if request["body"].as_object().is_some_and(|v| !v.is_empty()) {
        return Err("invalid_console_request");
    }
    if config["permissions"]["canUseConsole"] != true
        || config["permissions"]["canReadStatus"] != true
        || status["ok"] != true
        || status.get("error").is_some()
    {
        return Err("console_denied");
    }
    match path {
        "/api/doctor" | "/api/security" => {
            *status = diagnostics(path, config, platform, pool, status);
        }
        "/api/status" => {
            status["backend"] = if config["synthetic"] == true {
                "rust-offline"
            } else {
                "rust"
            }
            .into();
            status["onebot"] = platform.map(Platform::health).unwrap_or(Value::Null);
            status["modelConfigured"] = pool.is_some().into();
            status["modelBackend"] = json!(pool.map(|p| p.backend().name()));
            status["dshReady"] = pool.is_some().into();
            status["dshConnected"] = pool.is_some_and(model::Pool::connected).into();
            if let Some(mode @ ("reserved2" | "closed-agent" | "chat" | "reserved")) =
                config["policy"]["mode"].as_str()
            {
                status["mode"] = mode.into();
            }
        }
        "/api/onebot/contacts" => {
            if config["permissions"]["canReadContacts"] != true
                || config["policy"]["canReadContacts"] == false
                || config["policy"]["tools"]["getContacts"] == false
                || config["policy"]["socialV2"]["tools"]["getContacts"] == false
            {
                return Err("console_denied");
            }
            *status = if platform.is_some() {
                json!({"ok":true,"readPlan":{"kind":"contacts"}})
            } else {
                unavailable("platform_not_configured")
            };
        }
        "/api/onebot/config" => {
            *status = platform
                .map(Platform::public_config)
                .unwrap_or_else(|| unavailable("platform_not_configured"))
        }
        "/api/presets" => {
            *status = json!({"ok":true,"presets":[{"id":"qq-chat-v2","trust":"system"},{"id":"qq-chat","trust":"system"},{"id":"standard","trust":"system"}],"current":config["agentPreset"]})
        }
        "/api/pending" => *status = unavailable("pending_approvals_unavailable"),
        _ => return Ok(false),
    }
    Ok(true)
}

// Never pass through raw status, pool info, credentials, identifiers or ACLs.
fn diagnostics(
    path: &str,
    config: &Value,
    platform: Option<&Platform>,
    pool: Option<&model::Pool>,
    status: &Value,
) -> Value {
    let health = platform.map(Platform::health).unwrap_or(Value::Null);
    let running = pool.is_some_and(model::Pool::connected);
    let scopes = config["__overviewKeys"].as_array().map_or(0, Vec::len);
    let paused = status["socialV2Paused"] == true;
    let broad = config["policy"]["allowAllWhenEmpty"] == true;
    let mut result = json!({
        "ok":true,"readOnly":true,"synthetic":config["synthetic"],"passive":true,
        "onlineUpdates":false,"modelConfigured":pool.is_some(),"modelRunning":running,
        "platform":{"configured":platform.is_some(),"connected":health["connected"],
            "accountOnline":health["accountOnline"],"good":health["good"],"degraded":health["degraded"]},
        "permissions":{"canUseConsole":true,"canReadStatus":true,
            "visibleScopeCount":scopes,"allowAllWhenEmpty":broad,"paused":paused},
    });
    if path == "/api/security" {
        // There is no external client's session hook in this runtime.
        result["security"] = json!({"interceptNotify":false,"normalSessionPolicy":null,
            "clientHookSupported":false,"readOnly":true});
        result["stateDir"] = json!({"hardened":null,"checked":false});
        result["summary"] = "隔离运行，仅查看状态。未接入客户端钩子，未核实目录权限。".into();
        return result;
    }
    let (model_state, model_summary) = if running {
        ("ok", "已有模型进程，未主动测试响应。")
    } else if pool.is_some() {
        ("warn", "已配置模型，当前无运行中的进程。")
    } else {
        ("warn", "未配置模型。")
    };
    let (link_state, link_summary) = if platform.is_none() {
        ("warn", "未配置平台连接。")
    } else if health["connected"] != true {
        ("warn", "未连接，无法核实上游状态。")
    } else if health["degraded"] == true || health["good"] == false {
        ("fail", "连接存在，但心跳或上游状态异常。")
    } else if health["accountOnline"] != true {
        ("warn", "连接存在，尚未确认账号在线。")
    } else {
        ("ok", "已连接，最近上报的账号状态为在线。")
    };
    let boundary = if broad {
        "空名单可放行"
    } else {
        "空名单不默认放行"
    };
    let pause = if paused {
        "接话已暂停"
    } else {
        "接话未全局暂停"
    };
    result["checks"] = json!([
        {"name":"隔离运行","status":"ok","summary":"合成模式，仅查看本机运行状态，在线更新已禁用。"},
        {"name":"模型进程","status":model_state,"summary":model_summary},
        {"name":"平台连接","status":link_state,"summary":link_summary},
        {"name":"控制台权限","status":if broad||paused{"warn"}else{"ok"},
            "summary":format!("已授权读取状态，当前可见 {scopes} 个会话。{boundary}，{pause}。发送仍需逐会话授权与审计。")},
        {"name":"外部安全状态","status":"warn","summary":"未检查目录权限、客户端钩子或外部服务。"}
    ]);
    result
}
