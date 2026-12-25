mod activity;
pub(crate) use activity::Activity;
// Reserved2 console adapter. Authorization, conversation and clock come
// from the host. No request field is merged into the session envelope.
mod control;
pub(crate) mod memory_admin;
pub(crate) use control::{guard, guard_config};
mod settings;
pub(crate) use settings::Settings;
mod state;
use serde_json::{json, Value};
pub(crate) use state::view;

pub(crate) fn update_disabled(input: &Value) -> bool {
    input["request"]["path"]
        .as_str()
        .is_some_and(|p| p.starts_with("/api/system/update"))
}

const INVALID: &str = "invalid_console_request";
pub(crate) fn params(input: &Value) -> Result<(&str, &str, &Value), &'static str> {
    if input["canUseConsole"] != true {
        return Err("console_denied");
    }
    let req = &input["request"];
    let method = req["method"].as_str().ok_or(INVALID)?;
    let path = req["path"].as_str().ok_or(INVALID)?;
    let key = input["key"].as_str().ok_or(INVALID)?;
    for name in ["query", "body"] {
        if let Some(obj) = req.get(name) {
            if !obj.is_object() {
                return Err(INVALID);
            }
            for field in ["key", "scope", "sessionKey"] {
                if obj.get(field).is_some_and(|v| v != key) {
                    return Err("scope_mismatch");
                }
            }
            if obj
                .get("groupId")
                .is_some_and(|v| key.strip_prefix("group:") != Some(&crate::js::js_to_string(v)))
            {
                return Err("scope_mismatch");
            }
        }
    }
    Ok((
        method,
        path,
        if method == "GET" {
            &req["query"]
        } else {
            &req["body"]
        },
    ))
}

pub(crate) fn project(input: &Value) -> Result<Value, &'static str> {
    let (method, path, args) = params(input)?;
    if let Some(result) = memory_admin::project(input) {
        return result;
    }
    // Literal field names below are the only request data that may cross
    // into a session operation. Unknown paths never fall back to raw ops.
    let (op, permission, fields): (&str, &str, &[&str]) = match (method, path) {
        (
            "GET",
            "/api/status"
            | "/api/sessions"
            | "/api/socialV2/state"
            | "/api/socialV2/states"
            | "/api/socialV2/activity"
            | "/api/socialV2/config",
        ) => ("consoleView", "canReadStatus", &[]),
        ("POST", "/api/context-guard/compact") => {
            if args["all"] == true {
                return Err("single_scope_required");
            }
            (
                "consoleView",
                "canManageContextGuard",
                &["onlyOverThreshold"],
            )
        }
        ("POST", "/api/session/reset") => {
            if args["all"] == true {
                return Err("single_scope_required");
            }
            ("consoleView", "canResetSession", &[])
        }
        ("POST", "/api/socialV2/wake") => ("consoleView", "canWake", &["reason"]),
        ("POST", "/api/socialV2/wake-config") => ("consoleView", "canSetWakeConfig", &["config"]),
        ("POST", "/api/socialV2/wake-quota-reset") => ("consoleView", "canSetWakeConfig", &[]),
        ("GET", "/api/socialV2/memory") => ("consoleView", "canReadMemory", &["category"]),
        ("POST", "/api/socialV2/memory-append") => (
            "consoleView",
            "canAppendMemory",
            &["category", "content", "extra"],
        ),
        ("POST", "/api/socialV2/memory-update") => (
            "consoleView",
            "canUpdateMemory",
            &["category", "oldContent", "newContent", "target", "newExtra"],
        ),
        ("POST", "/api/socialV2/memory-remove") => (
            "consoleView",
            "canRemoveMemory",
            &["category", "content", "target"],
        ),
        ("GET", "/api/tokens/summary") => ("usageSummary", "canReadUsage", &["limit"]),
        ("GET", "/api/tokens/series") => ("usageSeries", "canReadUsage", &["hours"]),
        ("GET", "/api/tokens/recent") => ("usageRecent", "canReadUsage", &["limit"]),
        ("GET", "/api/tokens/turns") => ("usageTurns", "canReadUsage", &["limit"]),
        ("GET", "/api/memory-v2/events" | "/api/socialV2/history-search") => (
            "searchHistory",
            "canReadHistory",
            &[
                "query", "sender", "userId", "afterTs", "beforeTs", "limit", "offset",
            ],
        ),
        ("GET", "/api/socialV2/history-context") => {
            let op = if crate::js::js_to_number(&args["eventId"]) > 0. {
                "getHistoryContext"
            } else {
                "listHistoryPage"
            };
            (
                op,
                "canReadHistory",
                &[
                    "eventId", "before", "after", "beforeId", "beforeTs", "limit",
                ],
            )
        }
        ("POST", "/api/memory-v2/fact") => (
            "addFact",
            "canAppendMemory",
            &[
                "content",
                "category",
                "kind",
                "ownerUid",
                "visibility",
                "importance",
            ],
        ),
        ("POST", "/api/memory-v2/fact-archive") => ("archiveFact", "canAppendMemory", &["id"]),
        ("POST", "/api/memory-v2/fact-restore") => ("restoreFact", "canAppendMemory", &["id"]),
        ("POST", "/api/memory-v2/fact-update") => (
            "updateFact",
            "canMaintainFacts",
            &[
                "id",
                "content",
                "kind",
                "category",
                "importance",
                "visibility",
            ],
        ),
        ("POST", "/api/memory-v2/fact-delete") => ("deleteFact", "canMaintainFacts", &["id"]),
        ("POST", "/api/memory-v2/profile") => (
            "upsertProfile",
            "canWriteProfiles",
            &[
                "userId",
                "nickname",
                "tags",
                "aliases",
                "summary",
                "jokes",
                "relation",
                "dmNickname",
                "dmRelation",
                "dmSummary",
            ],
        ),
        ("POST", "/api/memory-v2/profile-delete") => {
            ("deleteProfile", "canWriteProfiles", &["userId"])
        }
        ("POST", "/api/memory-v2/affection/set") => (
            "setMemberAffection",
            "canWriteProfiles",
            &["userId", "nickname", "affinity", "locked", "note", "reason"],
        ),
        ("GET", "/api/memory-v2/member-detail") => {
            ("getMemberDetail", "canReadProfiles", &["userId"])
        }
        ("GET", "/api/memory-v2/overview") => ("memoryOverview", "canReadProfiles", &["q"]),
        ("GET", "/api/memory-v2/affection") => (
            "affectionOverview",
            "canReadProfiles",
            &["stage", "lockedOnly", "locked", "q", "limit"],
        ),
        _ => return Err("unsupported_console_route"),
    };
    if input[permission] != true {
        return Err("console_denied");
    }
    let mut out = json!({"op":op});
    for k in [
        "key",
        "now",
        "policy",
        "paused",
        "muted",
        "enabled",
        "sessionAllowed",
        "roleState",
        "contextGuard",
        "wake",
        "canUseConsole",
        permission,
    ] {
        if let Some(v) = input.get(k) {
            out[k] = v.clone();
        }
    }
    if permission == "canReadProfiles" {
        for k in [
            "canRecallFacts",
            "canReadHistory",
            "canReadRecent",
            "canReadUnread",
        ] {
            out[k] = (input[k] == true).into();
        }
    }
    if op == "consoleView" {
        out["consoleView"] = path.into();
    }
    for &k in fields {
        if let Some(v) = args.get(k) {
            out[k] = v.clone();
        }
    }
    if op == "affectionOverview" && (args["locked"] == "1" || args["locked"] == true) {
        out["lockedOnly"] = true.into();
    }
    if op == "searchHistory" {
        if let Some(q) = args.get("q") {
            out["query"] = q.clone();
        }
        if path == "/api/memory-v2/events" && args.get("limit").is_none() {
            out["limit"] = 30.into();
        }
        crate::tool_bridge::days_ago(&mut out, &args["daysAgo"]);
    }
    Ok(out)
}

pub(crate) fn finish(request: &Value, output: &mut Value) {
    if request["path"] == "/api/tokens/recent" {
        let limit = crate::js::js_to_number(&request["query"]["limit"]);
        if limit.is_finite() && limit > 0. {
            if let Some(rows) = output["entries"].as_array_mut() {
                rows.truncate(limit.round().clamp(1., 500.) as usize);
            }
        }
    }
    if request["path"] == "/api/memory-v2/events" && output["ok"] == true {
        let mut events = output["items"].take();
        if let Some(rows) = events.as_array_mut() {
            for row in rows {
                row["scope"] = output["scope"].clone();
            }
        }
        *output = json!({"ok":true,"events":events});
    }
}

// Called only after the host has enumerated and authorized each scope.
pub(crate) fn aggregate(path: &str, rows: Vec<Value>) -> Value {
    if let Some(error) = rows
        .iter()
        .find(|r| r["ok"] == false || r.get("error").is_some())
    {
        return error.clone();
    }
    let first = rows.first().cloned().unwrap_or_default();
    let collect = |k: &str| {
        rows.iter()
            .flat_map(|r| r[k].as_array().into_iter().flatten())
            .cloned()
            .collect::<Vec<_>>()
    };
    match path {
        "/api/sessions" => json!({"ok":true,"sessions":collect("sessions")}),
        "/api/socialV2/states" => {
            json!({"ok":true,"conversations":collect("conversations"),"limits":first["limits"]})
        }
        "/api/roles" if first.is_object() => {
            let mut result = first;
            for row in rows.iter().skip(1) {
                if let Some(map) = row["overrides"].as_object() {
                    for (k, v) in map {
                        result["overrides"][k] = v.clone();
                    }
                }
            }
            result
        }
        "/api/socialV2/config" if first.is_object() => {
            let mut result = first;
            for row in rows.iter().skip(1) {
                if let Some(map) = row["config"]["wake"]["sessionHintOverrides"].as_object() {
                    for (k, v) in map {
                        result["config"]["wake"]["sessionHintOverrides"][k] = v.clone();
                    }
                }
            }
            result
        }
        "/api/tokens/recent" => {
            let mut entries = collect("entries");
            entries.sort_by_key(|v| std::cmp::Reverse(v["time"].as_i64().unwrap_or_default()));
            entries.truncate(500);
            json!({"ok":true,"entries":entries})
        }
        "/api/tokens/series" if first.is_object() => series(first, &rows[1..]),
        "/api/status" | "/api/socialV2/activity" if first.is_object() => first,
        "/api/tokens/summary" => {
            let mut conversations = collect("conversations");
            conversations
                .sort_by_key(|v| std::cmp::Reverse(v["lastAt"].as_i64().unwrap_or_default()));
            let mut totals = json!({"cost":null,"conversations":conversations.len(),"buckets":{}});
            for k in ["cacheMiss", "cacheHit", "cacheWrite", "output", "reasoning"] {
                totals["buckets"][k] = crate::js::num_json(
                    rows.iter()
                        .filter_map(|v| v["totals"]["buckets"][k].as_f64())
                        .sum(),
                );
            }
            for k in ["totalTokens", "inputTokens", "turns", "steps"] {
                totals[k] =
                    crate::js::num_json(rows.iter().filter_map(|v| v["totals"][k].as_f64()).sum());
            }
            let input = totals["inputTokens"].as_f64().unwrap_or_default();
            totals["cacheHitRate"] = if input > 0. {
                totals["buckets"]["cacheHit"].as_f64().unwrap_or_default() / input
            } else {
                0.
            }
            .into();
            json!({"ok":true,"generatedAt":first["generatedAt"],"conversations":conversations,"totals":totals})
        }
        _ => json!({"ok":false,"error":"unsupported_console_route"}),
    }
}

fn series(mut out: Value, rows: &[Value]) -> Value {
    fn add(dst: &mut Value, src: &Value, fields: &[&str]) {
        for &k in fields {
            dst[k] = crate::js::num_json(
                dst[k].as_f64().unwrap_or_default() + src[k].as_f64().unwrap_or_default(),
            );
        }
    }
    for row in rows {
        if row["from"] != out["from"]
            || row["to"] != out["to"]
            || row["bucketMs"] != out["bucketMs"]
        {
            return json!({"ok":false,"error":"inconsistent_series"});
        }
        add(&mut out, row, &["countedSamples", "offChartTokens"]);
        add(
            &mut out["totals"],
            &row["totals"],
            &["tokens", "turns", "steps"],
        );
        if let (Some(bins), Some(src)) = (out["buckets"].as_array_mut(), row["buckets"].as_array())
        {
            for (bin, item) in bins.iter_mut().zip(src) {
                add(
                    bin,
                    item,
                    &[
                        "cacheHit",
                        "cacheMiss",
                        "cacheWrite",
                        "output",
                        "reasoning",
                        "tokens",
                        "turns",
                        "steps",
                    ],
                );
                if let (Some(keys), Some(extra)) =
                    (bin["keys"].as_array_mut(), item["keys"].as_array())
                {
                    keys.extend_from_slice(extra);
                }
            }
        }
    }
    out
}
