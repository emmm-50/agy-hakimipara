//! Only the host's validated result identifies a readable message or
//! forward. No request argument can supply an action, target or locator.
use serde_json::{json, Value};

pub(super) fn plan(req: &Value, result: &Value, keys: &[String]) -> Option<Value> {
    if result["ok"] != true {
        return None;
    }
    if req["op"] == "console"
        && req["request"]["method"] == "GET"
        && req["request"]["path"] == "/api/onebot/contacts"
        && result["readPlan"]["kind"] == "contacts"
    {
        return Some(json!({"kind":"contacts","keys":keys}));
    }
    if req["op"] != "toolCall" {
        return None;
    }
    let turn = req["turnId"].as_str()?;
    let key = result["key"].as_str()?;
    let read = &result["readPlan"];
    let mut p = match req["tool"]["name"].as_str()? {
        "qq_get_message_video" | "qq_get_message_images" | "qq_get_message_audio" => {
            let first = read.as_array()?.first()?;
            if first["key"] != key || first["messageId"].is_null() || first["seq"].is_null() {
                return None;
            }
            json!({"kind":match req["tool"]["name"].as_str(){Some("qq_get_message_audio")=>"audio",Some("qq_get_message_video")=>"video",_=>"images"},"messageId":first["messageId"],"visible":read})
        }
        "qq_get_forward_msg"
            if read["key"] == key && read["id"].is_string() && read["seq"].is_number() =>
        {
            json!({"kind":"forward","visible":read})
        }
        "qq_get_message_detail"
            if result["info"].is_object()
                && !result["info"]["messageId"].is_null()
                && !result["info"]["seq"].is_null() =>
        {
            let requested = result["messageId"].as_str()?;
            let matches = |v: &Value| {
                v == requested || v.as_i64().is_some_and(|n| n.to_string() == requested)
            };
            if matches(&result["info"]["seq"]) || !matches(&result["info"]["messageId"]) {
                return None;
            }
            json!({"kind":"detail","messageId":result["info"]["messageId"],"seq":result["info"]["seq"]})
        }
        _ => return None,
    };
    p["key"] = key.into();
    p["turnId"] = turn.into();
    Some(p)
}

pub(super) fn finish(plan: &Value, current: &Value, reply: &Value, keys: &[String]) -> Value {
    let denied = || json!({"ok":false,"error":"platform_read_revoked"});
    if current["ok"] != true {
        return denied();
    }
    if plan["kind"] == "contacts" {
        if current["readPlan"]["kind"] != "contacts" {
            return denied();
        }
        if reply["ok"] != true {
            return reply.clone();
        }
        let mut out = reply.clone();
        for (field, id, prefix) in [
            ("groups", "group_id", "group:"),
            ("friends", "user_id", "private:"),
        ] {
            if let Some(rows) = out[field].as_array_mut() {
                rows.retain(|row| {
                    row[id].as_str().is_some_and(|id| {
                        let key = format!("{prefix}{id}");
                        keys.contains(&key)
                            && plan["keys"]
                                .as_array()
                                .is_some_and(|v| v.iter().any(|k| k == &key))
                    })
                });
            }
        }
        return out;
    }
    if current["key"] != plan["key"] {
        return denied();
    }
    if plan["kind"] == "detail" {
        if current["info"]["messageId"] != plan["messageId"]
            || current["info"]["seq"] != plan["seq"]
        {
            return denied();
        }
        // Never re-use the pre-request snapshot on a platform failure.
        if reply["ok"] != true || !reply["text"].is_string() {
            return current.clone();
        }
    } else if current["readPlan"] != plan["visible"] {
        return denied();
    }
    if reply["ok"] != true {
        return reply.clone();
    }
    let mut out = current.clone();
    if let Some(map) = out.as_object_mut() {
        map.remove("readPlan");
    }
    match plan["kind"].as_str() {
        Some("detail") => {
            out["info"]["text"] = reply["text"].clone();
            out["info"]["textTruncated"] = reply["textTruncated"].clone();
        }
        Some("forward" | "images") => {
            out["images"] = reply["images"].clone();
            if plan["kind"] == "forward" {
                out["messages"] = reply["messages"].clone();
                out["truncated"] = reply["truncated"].clone();
            }
        }
        _ => return denied(),
    }
    out
}
