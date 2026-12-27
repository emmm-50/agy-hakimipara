//! DSH headless 0.3.0-rc.5. One isolated, stdin-fed invocation per turn.
use super::Line;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command,
};

pub(crate) fn api_key(home: &Path) -> Result<String, &'static str> {
    let dir = home.join(".dsh");
    crate::standalone::private_dir(&dir).map_err(|_| "invalid_model_home")?;
    // Never use the operator's DSH profile or copy the key into a patch or argv.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(dir.join("api-key"))
        .map_err(|_| "missing_dsh_key")?;
    let meta = file.metadata().map_err(|_| "invalid_dsh_key")?;
    if !meta.is_file() || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1 || meta.len() > 4096 {
        return Err("invalid_dsh_key");
    }
    let mut key = String::new();
    file.take(4097)
        .read_to_string(&mut key)
        .map_err(|_| "invalid_dsh_key")?;
    let key = key.trim();
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("invalid_dsh_key");
    }

    Ok(key.to_owned())
}

pub(super) fn configure(
    cmd: &mut Command,
    home: &Path,
    model: &str,
    effort: Option<&str>,
    resume: Option<&str>,
    mcp: Option<(&Path, &Value)>,
) -> Result<(), &'static str> {
    let mut selection = json!({"provider":"deepseek-official","model":model});
    if let Some(level) = effort {
        if !matches!(level, "low" | "high" | "max") {
            return Err("invalid_effort");
        }
        selection["reasoningEffort"] = level.into();
    }
    let dir = home.join(".dsh");
    crate::standalone::private_dir(&dir).map_err(|_| "invalid_model_home")?;
    let key = api_key(home)?;

    // Native registry filters both declaration and dispatch. An empty allow
    // list exposes nothing. The bridge rechecks live grants on every tool call.
    let mut allow = Vec::new();
    let mut patch = Vec::new();
    if let Some((socket, permissions)) = mcp {
        let tools = crate::mcp::model_tools(permissions);
        for tool in tools["tools"].as_array().ok_or("invalid_model_mcp")? {
            let name = tool["name"].as_str().ok_or("invalid_model_mcp")?;
            allow.push(format!("mcp__onebot__{name}"));
        }
        let exe = std::env::current_exe().map_err(|_| "invalid_model_mcp")?;
        patch.push(json!({"insert":[{"id":"mcp-onebot","name":"@deepseek-ai/dsh-mcp-client",
            "config":{"serverName":"onebot","transport":"stdio","command":exe,
                      "args":["--mcp",socket],"failOnStartupError":true,"reconnect":{"enabled":false}}}]}));
    }
    // The named preset exists only in this overlay. A missing overlay must not
    // let headless proceed with the unrestricted default tool registry.
    patch.extend([
        json!({"id":"tool-registry-native","config":{"allow":allow}}),
        json!({"id":"tool-registry-ptc","disabled":true}),
        json!({"id":"agent-default-model","config":selection}),
        json!({"id":"system-prompt","config":{"personaPrefix":""}}),
        json!({"id":"agent-instructions","config":{"maxBytes":65536,
            "projectRootMarkers":["AGENTS.md"],"instructionFileCandidates":["AGENTS.md"],
            "localInstructionFileCandidates":[]}}),
        json!({"id":"skill-filesystem","disabled":true}),
        json!({"id":"session-title-llm","disabled":true}),
        json!({"id":"session-log-deepseek","disabled":true}),
        json!({"id":"session-telemetry-otel","disabled":true}),
        json!({"id":"permission","config":{"defaultPreset":"qq-only",
                "presets":{"qq-only":{"sandbox":"read-only","approval":"ask"}}}}),
    ]);
    let path = mcp
        .map(|(socket, _)| socket.with_file_name("onebot.patch.yml"))
        .unwrap_or_else(|| dir.join("onebot.patch.yml"));
    crate::standalone::write(&path, Value::Array(patch).to_string().as_bytes())
        .map_err(|_| "workspace_failed")?;
    cmd.env("DSH_HOME", &dir)
        .env("DEEPSEEK_API_KEY", key)
        .env("DSH_PERMISSION_MODE", "read-only")
        .args(["headless", "--patch"])
        .arg(path)
        .args(["--json", "--permission-mode", "qq-only"]);
    if let Some(id) = resume {
        if !hakimi_continuous::valid_conversation_id(id) {
            return Err("invalid_model_session");
        }
        cmd.args(["--session-id", id]);
    }
    cmd.arg("-");
    Ok(())
}

fn failure(error: &Value) -> Line {
    let kind = match error["code"].as_str() {
        Some("QUOTA" | "RATE_LIMIT") => "rateLimited",
        Some("AUTH" | "MISSING_CREDENTIAL" | "INVALID_CREDENTIAL") => "upstream",
        _ => {
            let message = error["message"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if [
                "402",
                "insufficient balance",
                "insufficient_balance",
                "quota",
                "rate_limit",
                "余额不足",
            ]
            .iter()
            .any(|s| message.contains(s))
            {
                "rateLimited"
            } else {
                super::failure(&message)
            }
        }
    };
    Line::Failed(kind)
}

#[derive(Default)]
pub(super) struct Decoder {
    session: Option<String>,
    ended: bool,
    finished: bool,
    index: u64,
    calls: HashMap<String, u64>,
}

impl Decoder {
    pub(super) fn push(&mut self, v: &Value) -> Option<Line> {
        if self.finished {
            return Some(Line::Failed("failed"));
        }
        let mut conversation = None;
        let mut thinking_chars = 0;
        let mut reset_thinking = false;
        let payload = match v["type"].as_str()? {
            "session" => {
                let Some(id) = v["sessionId"].as_str().filter(|id| {
                    self.session.is_none() && hakimi_continuous::valid_conversation_id(id)
                }) else {
                    return Some(Line::Failed("failed"));
                };
                self.session = Some(id.to_owned());
                conversation = self.session.clone();
                Some(json!({"event":"init"}))
            }
            "error" => return Some(failure(v)),
            "thinking" => {
                thinking_chars = v["text"].as_str()?.encode_utf16().count();
                None
            }
            // Intermediate blocks are truncated by DSH and may precede tool
            // calls. Only the unbounded final text is an answer.
            "text" => {
                reset_thinking = true;
                None
            }
            "tool_call" | "tool_result" => {
                reset_thinking = true;
                let id = v["callId"].as_str()?;
                let (index, state) = if v["type"] == "tool_call" {
                    self.index += 1;
                    self.calls.insert(id.to_owned(), self.index);
                    (self.index, "ACTIVE")
                } else {
                    (
                        self.calls.remove(id)?,
                        if v["status"] == "completed" {
                            "DONE"
                        } else {
                            "ERROR"
                        },
                    )
                };
                Some(json!({"event":"step_update","step_update":{
                    "step_type":"tool","tool_name":"tool","step_index":index,"state":state}}))
            }
            "status" if v["phase"] == "step_end" => {
                let raw = &v["usage"];
                let uncached = raw["inputTokens"].as_u64()?;
                let usage = json!({"uncached_input_tokens":uncached,
                    "output_tokens":raw["outputTokens"].as_u64(),
                    "cache_read_tokens":raw["cacheReadTokens"].as_u64(),
                    "cache_write_tokens":raw["cacheWriteTokens"].as_u64(),
                    "thinking_tokens":raw["reasoningTokens"].as_u64(),
                    "total_tokens":raw["totalTokens"].as_u64()});
                self.index += 1;
                Some(json!({"event":"step_update","step_update":{
                    "step_type":"agent_response","step_index":self.index,"state":"DONE","usage":usage}}))
            }
            "status" if v["phase"] == "turn_start" => {
                self.ended = false;
                return None;
            }
            "status" if v["phase"] == "turn_end" => {
                self.ended = v["reason"]["kind"] == "completed";
                return None;
            }
            "final" => {
                self.finished = true;
                if v["reason"]["kind"] != "completed" {
                    return Some(failure(&v["reason"]["error"]));
                }
                if !self.ended
                    || self.session.is_none()
                    || self.session.as_deref() != v["sessionId"].as_str()
                    || !v["text"].is_string()
                {
                    return Some(Line::Failed("failed"));
                }
                Some(json!({"event":"result","result":{"status":"SUCCESS","response":v["text"]}}))
            }
            _ => return None,
        };
        Some(Line::Record {
            payload,
            conversation,
            thinking_chars,
            reset_thinking,
        })
    }
}
