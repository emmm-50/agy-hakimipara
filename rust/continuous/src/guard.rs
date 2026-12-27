//! PreToolUse checks the current turn. AGY drawing uses the generated-image
//! grant, and delivery still goes through the MCP dispatcher.
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    path::Path,
};

const LIMIT: u64 = 256 * 1024;

fn args(v: Option<&Value>) -> Option<Value> {
    let value = match v {
        None => json!({}),
        Some(Value::String(s)) => serde_json::from_str(s).ok()?,
        Some(v) => v.clone(),
    };
    value.is_object().then_some(value)
}

// Multiple representations of the same selector must agree. In particular,
// a wrapper may not carry a second server or tool in a different spelling.
fn select<'a>(sources: &[(&'a Value, &[&str])]) -> Option<Option<&'a Value>> {
    let mut found = None;
    for (source, keys) in sources {
        for &key in *keys {
            if let Some(value) = source.get(key) {
                if found.is_some_and(|old| old != value) {
                    return None;
                }
                found = Some(value);
            }
        }
    }
    Some(found)
}

fn allowed(path: &Path, payload: &Value) -> Option<Value> {
    if path == Path::new("-") || !payload.is_object() {
        return None;
    }
    let call = &payload["toolCall"];
    if payload.get("toolCall").is_some() && !call.is_object() {
        return None;
    }
    let name = select(&[(call, &["name"]), (payload, &["tool_name", "name"])])??.as_str()?;
    let raw = select(&[
        (call, &["args", "arguments", "parameters", "input"]),
        (payload, &["tool_input", "arguments", "args"]),
    ])?;
    let params = args(raw)?;
    // AGY may delegate drawing or call the image tool directly. Never pass
    // through generic subagent options or caller-supplied reference paths.
    let (tool, parameters, server) = if matches!(name, "invoke_subagent" | "generate_image") {
        let fields = params.as_object()?;
        if !params["Prompt"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return None;
        }
        let valid = if name == "invoke_subagent" {
            params["TypeName"] == "image-generator"
                && fields.iter().all(|(k, v)| {
                    matches!(k.as_str(), "TypeName" | "Role" | "Prompt") && v.is_string()
                })
        } else {
            fields.iter().all(|(k, v)| match k.as_str() {
                "Prompt" => true,
                "ImageName" => v.as_str().is_some_and(|s| {
                    !s.is_empty()
                        && s.chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                }),
                "ImagePaths" => v.as_array().is_some_and(Vec::is_empty),
                _ => false,
            })
        };
        if !valid {
            return None;
        }
        ("qq_send_generated_image", params.clone(), None)
    } else if name == "call_mcp_tool" {
        let server =
            select(&[(&params, &["ServerName", "serverName", "server_name"])])??.as_str()?;
        if !matches!(server, "onebot" | "qq-cat-runtime_onebot") {
            return None;
        }
        let tool = select(&[(&params, &["ToolName", "toolName", "tool_name"])])??.as_str()?;
        let nested = args(select(&[(
            &params,
            &["Arguments", "arguments", "Args", "args"],
        )])?)?;
        if params.as_object()?.keys().any(|k| {
            !matches!(
                k.as_str(),
                "ServerName"
                    | "serverName"
                    | "server_name"
                    | "ToolName"
                    | "toolName"
                    | "tool_name"
                    | "Arguments"
                    | "arguments"
                    | "Args"
                    | "args"
            )
        }) {
            return None;
        }
        (tool, nested, Some(server))
    } else if matches!(name, "finish" | "wait") {
        return crate::mcp::guard_allowed(path, "", None).then(|| json!({"decision":"allow"}));
    } else {
        let direct = [
            ("mcp__onebot__", "onebot"),
            ("mcp_onebot_", "onebot"),
            ("mcp__qq-cat-runtime_onebot__", "qq-cat-runtime_onebot"),
            ("mcp_qq-cat-runtime_onebot_", "qq-cat-runtime_onebot"),
        ]
        .into_iter()
        .find_map(|(prefix, server)| name.strip_prefix(prefix).map(|tool| (tool, server)));
        match direct {
            Some((tool, server)) => (tool, params.clone(), Some(server)),
            None => (name, params.clone(), None),
        }
    };
    if (!tool.starts_with("qq_") && crate::service_tools::find(tool).is_none())
        || !tool
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        || matches!(tool, "qq_cat_api_proxy" | "qq_api_proxy")
        || [
            "scope",
            "sessionKey",
            "turnId",
            "token",
            "authorization",
            "headers",
            "policy",
            "configOverride",
        ]
        .iter()
        .any(|k| parameters.get(k).is_some())
    {
        return None;
    }
    let key = match parameters.get("key") {
        Some(v) => Some(v.as_str().filter(|k| !k.is_empty())?),
        None => None,
    };
    if !crate::mcp::guard_allowed(path, tool, key) {
        return None;
    }
    let mut out = json!({"decision":"allow"});
    if let Some(server) = server {
        out["permissionOverrides"] = json!([format!("mcp({server}/{tool})")]);
    }
    Some(out)
}

pub(crate) fn run(path: &Path) -> io::Result<()> {
    let mut data = Vec::new();
    let decision = io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut data)
        .ok()
        .filter(|&size| size as u64 <= LIMIT)
        .and_then(|_| serde_json::from_slice(&data).ok())
        .and_then(|payload| allowed(path, &payload))
        .unwrap_or_else(|| json!({"decision":"deny","reason":"当前会话未授权该工具。"}));
    writeln!(io::stdout().lock(), "{decision}")
}

/// Desktop sessions have no implicit authority over a bot conversation.
/// The model workspace has its own per-turn hook and private socket.
pub(crate) fn client() -> io::Result<()> {
    let mut raw = Vec::new();
    io::stdin().take(LIMIT + 1).read_to_end(&mut raw)?;
    let v: Value = serde_json::from_slice(&raw).unwrap_or_default();
    let workspace = |p: &Value| {
        p.as_str().is_some_and(|p| {
            p.replace('\\', "/")
                .trim_end_matches('/')
                .to_ascii_lowercase()
                .ends_with("/cat-workspace")
        })
    };
    let cat = std::env::var_os("QQ_BRIDGE_SELF_KEY").is_some()
        || workspace(&v["cwd"])
        || v["workspacePaths"]
            .as_array()
            .is_some_and(|a| a.iter().any(workspace))
        || v["lastUserInput"]
            .as_str()
            .is_some_and(|s| s.trim_start().starts_with("<!-- qq-cat-sandbox -->"));
    if cat {
        let path = v["cwd"].as_str().map(Path::new).filter(|p| {
            p.ends_with("cat-workspace")
                && p.starts_with(crate::runtime::root())
                && p.canonicalize().ok().as_deref() == Some(*p)
        });
        let decision = path
            .and_then(|ws| {
                let file = ws.join(".agents/plugins/qq-cat-runtime/mcp_config.json");
                let config: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
                let endpoint = Path::new(config["mcpServers"]["onebot"]["args"][1].as_str()?);
                if !endpoint.starts_with(ws.parent()?.parent()?) {
                    return None;
                }
                allowed(endpoint, &v)
            })
            .unwrap_or_else(|| json!({"decision":"deny","reason":"未绑定当前隔离会话。"}));
        return writeln!(io::stdout().lock(), "{decision}");
    }
    let decision = match v["toolCall"]["name"].as_str() {
        Some(
            "read_file" | "view_file" | "list_dir" | "find_by_name" | "grep_search"
            | "ask_question" | "update_focus" | "update_steps",
        ) => "allow",
        Some(name)
            if (matches!(
                name,
                "write_file"
                    | "edit_file"
                    | "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
                    | "call_mcp_tool"
                    | "list_resources"
                    | "read_resource"
                    | "list_plugin_accounts"
                    | "search_marketplace"
                    | "search_web"
                    | "manage_task"
                    | "manage_subagents"
                    | "send_message"
                    | "invoke_subagent"
                    | "define_subagent"
                    | "generate_image"
                    | "enter_plan_mode"
                    | "exit_plan_mode"
                    | "run_workflow"
                    | "schedule"
                    | "swarm"
            ) || name.starts_with("mcp_")
                || name.starts_with("browser_"))
                && crate::standalone::permissive_desktop() =>
        {
            "allow"
        }
        _ => "ask",
    };
    writeln!(io::stdout().lock(), "{}", json!({"decision":decision}))
}
