use super::*;
use hakimi_bm25::affection::{
    compute_damped_affection_delta, resolve_affection_stage_index, DamperConfig, DeltaInput,
};
use std::sync::LazyLock;

// Static data from AFFECTION_STAGES in src/affection-system.js.
pub(super) static STAGES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("stages.json")).unwrap());
pub(super) fn stage(score: f64) -> &'static Value {
    &STAGES[resolve_affection_stage_index(score)]
}

fn config(c: &Value) -> DamperConfig {
    let read = |k: &str, d: f64, min: f64, max: f64, scale: f64| {
        (c[k].as_f64().unwrap_or(d).clamp(min, max) * scale).round() / scale
    };
    DamperConfig {
        max_step_gain: read("maxStepGain", 6., 1., 20., 10.),
        max_step_drop: read("maxStepDrop", 8., 1., 25., 10.),
        high_damper_threshold: read("highDamperThreshold", 40., 20., 90., 1.),
        high_damper_multiplier: read("highDamperMultiplier", 0.5, 0.1, 1., 100.),
        negative_spiral_limit: read("negativeSpiralLimit", 2., 1., 10., 1.),
        negative_spiral_decay: read("negativeSpiralDecay", 0.5, 0.1, 0.9, 100.),
        daily_max_drop: read("dailyMaxDrop", 12., 2., 50., 10.),
    }
}

pub(super) fn logs(db: &Connection, key: &str, user: &str, limit: i64) -> Result<Value> {
    let mut stmt=db.prepare("SELECT id,entry FROM affection_logs_v1 WHERE scope=?1 AND (?2='' OR user_id=?2) ORDER BY id DESC LIMIT ?3")?;
    let rows = stmt
        .query_map(params![key, user, limit], |r| {
            let mut log =
                serde_json::from_str::<Value>(&r.get::<_, String>(1)?).unwrap_or_default();
            log["id"] = r.get::<_, i64>(0)?.into();
            Ok(log)
        })?
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"ok":true,"logs":rows}))
}

pub(super) fn adjust(
    db: &Connection,
    input: &Value,
    user: &str,
    mut p: Value,
    source: &str,
) -> Result<Value> {
    let key = text(&input["key"]);
    let ts = now(input);
    let shifted = ts.saturating_add(28_800_000);
    let day = shifted.div_euclid(86_400_000);
    let date = chrono::DateTime::from_timestamp_millis(shifted)
        .map(|dt| dt.format("%Y-%m-%d").to_string());
    let manual = input["op"] == "setMemberAffection" && source == "llm";
    let before = p["affinity"].as_f64().unwrap_or(0.);
    let mut result = json!({"ok":true,"groupId":gid(key),"userId":user,"nickname":p["nickname"],"beforeScore":before});
    let reason = clean(&input["reason"], 120);
    let (source, raw, applied, after, damped, note) = if manual {
        let after = input["affinity"]
            .as_f64()
            .map_or(before, round_affection_score);
        if let Some(lock) = input["locked"].as_bool() {
            p["affinityLocked"] = lock.into();
        }
        if let Some(v) = input.get("note") {
            p["affinityNote"] = clean(v, 120).into();
        }
        let locked = p["affinityLocked"] == true;
        let source = if input.get("affinity").is_some() {
            "manual"
        } else if locked {
            "lock"
        } else {
            "unlock"
        };
        let delta = ((after - before) * 10.).round() / 10.;
        let note = if locked {
            "🔒条目已锁定"
        } else if input["locked"] == false {
            "🔓已解除锁定"
        } else {
            ""
        };
        result["note"] = p["affinityNote"].clone();
        (source, delta, delta, after, false, note.to_owned())
    } else {
        let cfg = &input["affectionConfig"];
        if cfg["enabled"] == false || cfg["llmEvalEnabled"] == false {
            return Ok(
                json!({"ok":false,"skipped":true,"reason":if cfg["enabled"]==false{"affection_disabled"}else{"llm_eval_disabled"}}),
            );
        }
        if p["affinityLocked"] == true {
            return Ok(
                json!({"ok":false,"skipped":true,"locked":true,"reason":"该成员好感度条目已被锁定，跳过自动变更",
                "groupId":gid(key),"userId":user,"nickname":p["nickname"],"beforeScore":before,"afterScore":before,"appliedDelta":0,"stage":stage(before)}),
            );
        }
        let Some(delta) = input["delta"].as_f64() else {
            return Ok(json!({"ok":false,"error":"invalid_delta"}));
        };
        // Keep negative budgets within this session, including private conversations.
        let (count, used) = db.query_row(
            "SELECT COUNT(*),COALESCE(SUM(-applied),0) FROM affection_logs_v1
            WHERE scope=? AND user_id=? AND day=? AND automatic AND applied<0",
            params![key, user, day],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let calc = compute_damped_affection_delta(DeltaInput {
            current_score: before,
            raw_delta: delta,
            config: config(cfg),
            daily_negative_count: count,
            daily_negative_drop_used: used,
            is_friendly_banter: input["isFriendlyBanter"] == true,
        });
        result["damperNotes"] = json!(calc.damper_notes);
        result["stageChanged"] = calc.stage_changed.into();
        result["beforeStage"] = stage(before).clone();
        result["afterStage"] = stage(calc.after_score).clone();
        (
            source,
            calc.raw_delta,
            calc.applied_delta,
            calc.after_score,
            calc.damped,
            calc.damper_notes.join(" + "),
        )
    };
    let s = stage(after);
    if manual || applied.abs() >= 0.05 || p.get("updatedAt").is_none() {
        p["affinity"] = after.into();
        p["affinityUpdatedAt"] = ts.into();
        save(db, key, user, &p, ts)?;
    }
    if manual || raw.abs() >= 0.05 {
        let log = json!({"scope":key,"groupId":gid(key),"userId":user,"nickname":p["nickname"],"source":source,"rawDelta":raw,
            "appliedDelta":applied,"beforeScore":before,"afterScore":after,"stageKey":s["key"],"stageLabel":s["label"],
            "damped":damped,"damperNote":note,"reason":reason,"dateStr":date,"createdAt":ts});
        db.execute("INSERT INTO affection_logs_v1(scope,user_id,day,applied,automatic,entry) VALUES(?,?,?,?,?,?)",
            params![key,user,day,applied,!manual,log.to_string()])?;
    }
    result["rawDelta"] = raw.into();
    result["appliedDelta"] = applied.into();
    result["afterScore"] = after.into();
    result["locked"] = p["affinityLocked"].clone();
    result["reason"] = reason.into();
    result["damperNote"] = note.into();
    result["damped"] = damped.into();
    result["stage"] = s.clone();
    Ok(result)
}

// Only consume a caller-provided evaluation. No model calls or message I/O.
pub(crate) fn confirmed(db: &Connection, input: &Value) -> Result<()> {
    let eval = &input["affectionEval"];
    let cfg = &input["affectionConfig"];
    if input["canAdjustAffection"] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || crate::incoming::paused(input)
        || input["canReadRecent"] != true
        || cfg["autoBackgroundEval"] != true
        || cfg["enabled"] == false
        || cfg["llmEvalEnabled"] == false
        || eval["delta"].as_f64().unwrap_or_default().abs() < 0.1
    {
        return Ok(());
    }
    let filtered = crate::context::authorized_input(input);
    let Some(msg) = filtered["st"]["recentMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|v| v["isSelf"] != true && v["recalled"] != true && !uid(&v["userId"]).is_empty())
    else {
        return Ok(());
    };
    let key = text(&input["key"]);
    let user = uid(&msg["userId"]);
    if key.strip_prefix("private:").is_some_and(|id| id != user) {
        return Ok(());
    }
    init(db)?;
    let Some(p) = load(db, key, &user)? else {
        return Ok(());
    };
    let ts = now(input);
    if db.execute("INSERT INTO affection_eval_v1 VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET ts=excluded.ts
        WHERE affection_eval_v1.ts<?3",params![key,ts,ts.saturating_sub(30_000)])?==0{return Ok(());}
    let req = json!({"key":key,"now":ts,"affectionConfig":cfg,"delta":eval["delta"],"isFriendlyBanter":eval["isFriendlyBanter"],"reason":eval["reason"]});
    adjust(db, &req, &user, p, "llm_bg")?;
    Ok(())
}

// Resolve only against the caller's permitted message windows. A miss for
// an explicit selector must not silently transfer its delta to another user.
pub(crate) fn tool_target(input: &Value, key: &str) -> Option<(String, String)> {
    if let Some(user) = key.strip_prefix("private:") {
        return Some((user.into(), String::new()));
    }
    let st = &input["st"];
    let unread = input["canReadUnread"] == true;
    let mut visible = if input["canReadRecent"] == true {
        crate::session_tools::visible_recent(st, unread)
    } else {
        Vec::new()
    };
    if unread {
        visible.extend(st["unread"].as_array().into_iter().flatten())
    }
    visible.retain(|m| {
        m["isSelf"] != true
            && m["recalled"] != true
            && m["isRecalled"] != true
            && ["key", "scope", "sessionKey"]
                .iter()
                .all(|&k| m.get(k).is_none_or(|v| v == key))
            && m.get("groupId").is_none_or(|g| uid(g) == gid(key))
            && !uid(&m["userId"]).is_empty()
    });
    let selector = |v: &Value| match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let target = selector(&input["target"]);
    let at = selector(&input["atUserId"]);
    let reply = selector(&input["replyToMessageId"]);
    let latest = |m: &&&Value| m["seq"].as_i64().unwrap_or(0);
    let m = if !target.is_empty() {
        if target.bytes().all(|b| b.is_ascii_digit()) {
            visible
                .iter()
                .filter(|m| uid(&m["userId"]) == target)
                .max_by_key(latest)?
        } else {
            let mut same = visible.iter().filter(|m| text(&m["sender"]) == target);
            let hit = same.next()?;
            if same.any(|other| uid(&other["userId"]) != uid(&hit["userId"])) {
                return None;
            }
            hit
        }
    } else if !at.is_empty() {
        visible
            .iter()
            .filter(|m| uid(&m["userId"]) == at)
            .max_by_key(latest)?
    } else if !reply.is_empty() {
        visible
            .iter()
            .find(|m| selector(&m["messageId"]) == reply)
            .or_else(|| visible.iter().find(|m| selector(&m["seq"]) == reply))?
    } else {
        visible.iter().max_by_key(latest)?
    };
    Some((uid(&m["userId"]), sanitize_display_name(m.get("sender"))))
}

pub(crate) fn tool_delta(db: &Connection, input: &Value, source: &str) -> Result<Value> {
    let key = text(&input["key"]);
    if !matches!(source, "llm_tool" | "llm_turn")
        || input["canAdjustAffection"] != true
        || input["sessionAllowed"] == false
        || input["enabled"] == false
        || crate::incoming::paused(input)
        || crate::sessions::canonical(key).as_deref() != Some(key)
    {
        return Ok(json!({"ok":false,"error":"tool_denied"}));
    }
    let Some(delta) = input["delta"].as_f64().filter(|d| d.is_finite()) else {
        return Ok(json!({"ok":false,"error":"invalid_delta"}));
    };
    if source == "llm_turn" && delta.abs() < 0.05 {
        return Ok(json!({"ok":true,"skipped":true,"appliedDelta":0}));
    }
    let Some((user, nickname)) = tool_target(input, key) else {
        return Ok(json!({"ok":false,"error":"target_not_visible"}));
    };
    let reason = match text(&input["reason"]) {
        "" if source == "llm_tool" => "对话互动好感调整",
        "" => "对话互动好感动态评估",
        reason if crate::sensitive_text(reason) => {
            return Ok(json!({"ok":false,"error":"content_blocked"}))
        }
        reason => reason,
    };
    init(db)?;
    let mut profile=load(db,key,&user)?.unwrap_or_else(||json!({"tags":[],"affinity":0,"affinityLocked":false,"nickname":"","summary":"","affinityNote":""}));
    if !nickname.is_empty() && !crate::sensitive_text(&nickname) {
        profile["nickname"] = nickname.into()
    }
    let ts = now(input);
    let req = json!({"key":key,"now":ts,"delta":delta,"affectionConfig":input["affectionConfig"],
        "isFriendlyBanter":input["isFriendlyBanter"]==true,"reason":clip(reason,100)});
    let result = adjust(db, &req, &user, profile, source)?;
    let ok = result["ok"] == true || result["locked"] == true || result["skipped"] == true;
    if ok {
        // A confirmed tool/turn evaluation suppresses the background pass.
        db.execute("INSERT INTO affection_eval_v1(scope,ts) VALUES(?,?) ON CONFLICT(scope) DO UPDATE SET ts=MAX(ts,excluded.ts)",params![key,ts])?;
    }
    let mut out = json!({"ok":ok,"locked":result["locked"]==true,"skipped":result["skipped"]==true,
        "appliedDelta":result.get("appliedDelta").cloned().unwrap_or_else(||json!(0)),
        "stage":text(&result["stage"]["label"]),"damped":result["damped"]==true,"damperNote":text(&result["damperNote"])});
    for k in ["beforeScore", "afterScore", "error"] {
        if let Some(value) = result.get(k) {
            out[k] = value.clone()
        }
    }
    Ok(out)
}
