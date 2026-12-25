//! Only registered by the operator Unix endpoint. Every operation delegates
//! to the console owner, including owner binding and public-content approval.
use super::{api, json, Handle, Value};

pub(super) fn tools() -> [Value; 3] {
    let visibility = json!({"type":"string","enum":["owner","public"],"default":"owner"});
    let category =
        json!({"type":"string","enum":["preference","event","note","group_fun"],"default":"note"});
    [
        json!({"name":"desktop_hakimi_memory_list","description":"查询主人私密记忆与公开共享记忆。",
            "inputSchema":{"type":"object","additionalProperties":false,"properties":{
                "visibility":{"type":"string","enum":["all","owner","public"],"default":"all"},
                "category":{"type":"string","enum":["all","preference","event","note","group_fun"],"default":"all"},
                "keyword":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100,"default":50}}}}),
        json!({"name":"desktop_hakimi_memory_add","description":"添加共享记忆，默认仅主人可见。公开写入需获批准。",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["content"],"properties":{
                "content":{"type":"string","minLength":1,"maxLength":360},"visibility":visibility,
                "category":category,"pinned":{"type":"boolean","default":false}}}}),
        json!({"name":"desktop_hakimi_memory_delete","description":"按共享记忆条目 ID 删除一条记录。",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"string","minLength":1}}}}),
    ]
}

pub(super) fn call(handle: &Handle, name: &str, args: &Value) -> Option<Value> {
    let list = name == "desktop_hakimi_memory_list";
    let add = name == "desktop_hakimi_memory_add";
    let delete = name == "desktop_hakimi_memory_delete";
    if !args.as_object()?.iter().all(|(k, v)| match k.as_str() {
        "visibility" if list || add => {
            matches!(v.as_str(), Some("owner" | "public")) || list && v == "all"
        }
        "category" if list || add => {
            matches!(
                v.as_str(),
                Some("preference" | "event" | "note" | "group_fun")
            ) || list && v == "all"
        }
        "keyword" if list => v.is_string(),
        "limit" if list => v.as_u64().is_some_and(|n| (1..=100).contains(&n)),
        "pinned" if add => v.is_boolean(),
        "content" if add => v
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 360),
        "id" if delete => v.as_str().is_some_and(|s| !s.trim().is_empty()),
        _ => false,
    }) {
        return None;
    }
    let (method, path, query, body) = if list {
        let mut query = args.clone();
        if args.get("limit").is_none() {
            query["limit"] = 50.into();
        }
        ("GET", "/api/shared-memory/admin/list", query, json!({}))
    } else if add && args["content"].is_string() {
        (
            "POST",
            "/api/shared-memory/admin/upsert",
            json!({}),
            args.clone(),
        )
    } else if delete && args["id"].is_string() {
        (
            "POST",
            "/api/shared-memory/admin/delete",
            json!({}),
            args.clone(),
        )
    } else {
        return None;
    };
    let (status, raw) = api::dispatch(handle, method, path, query, body);
    let mut data: Value = serde_json::from_str(&raw).ok()?;
    if let Some(obj) = data.as_object_mut() {
        obj.remove("config");
        obj.remove("isOwnerSession");
    }
    let failed = !(200..300).contains(&status) || data["ok"] != true;
    Some(
        json!({"isError":failed,"content":[{"type":"text","text":data.to_string()}],"structuredContent":data}),
    )
}
