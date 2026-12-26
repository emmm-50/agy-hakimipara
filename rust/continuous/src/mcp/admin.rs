//! UI resources and app-only RPC live exclusively on the operator socket.
mod memory;
use crate::{
    http_console::{api, assets},
    runtime::Handle,
};
use serde_json::{json, Value};

const URIS: [&str; 2] = ["ui://qq-cat/console.html", "ui://hakimipara/console.html"];
const MIME: &str = "text/html;profile=mcp-app";
fn meta() -> Value {
    json!({"ui":{"prefersBorder":false,"csp":{"connectDomains":[],"resourceDomains":[]}},"com.google.antigravity/ui":{"appOrigin":"agy-mcp-app"}})
}

// Reuse the upstream adapter and actual ext-apps bundle. No Node server,
// bridge discovery, installed runtime, or external script is involved.
fn html() -> Option<String> {
    let source = include_str!("../../vendor/ext-apps/app-with-deps.js");
    let (body, exports) = source
        .rsplit_once("export{")
        .or_else(|| source.rsplit_once("export {"))?;
    let names = exports
        .trim()
        .trim_end_matches(';')
        .trim_end()
        .strip_suffix('}')?;
    let map = names
        .split(',')
        .map(|part| {
            let (local, public) = part
                .trim()
                .split_once(" as ")
                .unwrap_or((part.trim(), part.trim()));
            format!("{}:{local}", json!(public))
        })
        .collect::<Vec<_>>()
        .join(",");
    let iife = format!(
        "(function(){{{}\nglobalThis.__MCP_EXT_APPS__={{{map}}};}})();",
        body.replace("</script", "<\\/script")
    );
    let adapter = include_str!("adapter.html")
        .replace("${getBridgePort()}", "0")
        .replace("${extAppsIife}", &iife);
    let mut page = assets::PAGE.replacen("<head>", &format!("<head>\n{adapter}"), 1);
    for (path, script) in assets::VIEWS.iter() {
        let tag = format!(r#"<script src="{path}"></script>"#);
        page = page.replacen(
            &tag,
            &format!(
                "<script>\n{}\n</script>",
                script.replace("</script", "<\\/script")
            ),
            1,
        );
    }
    Some(page)
}

fn versioned_uri() -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(assets::PAGE.as_bytes());
    let mut scripts = assets::VIEWS.to_vec();
    scripts.sort_by_key(|(path, _)| *path);
    for (_, script) in scripts {
        hash.update(script.as_bytes());
    }
    let digest = format!("{:x}", hash.finalize());
    format!("ui://hakimipara/console-{}.html", &digest[..8])
}
pub(super) fn resources() -> Value {
    let versioned = versioned_uri();
    let uris = [URIS[0], URIS[1], &versioned];
    json!({"resources":uris.map(|uri|json!({"uri":uri,"name":"QQ 控制台","mimeType":MIME,"_meta":meta()}))})
}
pub(super) fn templates() -> Value {
    json!({"resourceTemplates":[{"name":"hakimipara-console-ui-wildcard","uriTemplate":"ui://hakimipara/{entry}","mimeType":MIME,"_meta":meta()}]})
}
pub(super) fn read(params: &Value) -> Option<Value> {
    let uri = params["uri"].as_str()?;
    let legacy = uri
        .strip_prefix("ui://hakimipara/console-")
        .and_then(|s| s.strip_suffix(".html"))
        .is_some_and(|s| {
            s == "v1" || !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
        });
    if !URIS.contains(&uri) && !legacy {
        return None;
    }
    Some(json!({"contents":[{"uri":uri,"mimeType":MIME,"text":html()?,"_meta":meta()}]}))
}
pub(super) fn list() -> Value {
    let mut list = json!({"tools":[
        {"name":"onebot_status","description":"只读查看本网关连接和账号状态","inputSchema":{"type":"object","additionalProperties":false,"properties":{}}},
        {"name":"open_qq_cat_console","title":"QQ 控制台","description":"打开本地控制台",
        "inputSchema":{"type":"object","properties":{"page":{"type":"string"}},"additionalProperties":false},
        "_meta":{"ui":{"resourceUri":URIS[1],"visibility":["model","app"]},
        "com.google.antigravity/ui":{"entrypoints":[{"type":"global","title":"QQ 控制台"},{"type":"aux_pane","title":"QQ 控制台"}]}}},
        {"name":"qq_cat_api_proxy","description":"Internal console API",
        "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"method":{"type":"string"},"body":{"type":"string"}},"required":["path"],"additionalProperties":false},
        "_meta":{"ui":{"visibility":["app"]}}}
    ]});
    list["tools"]
        .as_array_mut()
        .unwrap()
        .extend(memory::tools());
    list
}
pub(super) fn call(handle: &Handle, name: &str, args: &Value) -> Option<Value> {
    if name == "onebot_status" {
        let (_, data) = api::dispatch(handle, "GET", "/api/status", json!({}), json!({}));
        let v: Value = serde_json::from_str(&data).ok()?;
        let value = if v["ok"] == true {
            json!({"reachable":v["onebot"]["connected"]==true,"online":v["onebot"]["accountOnline"],"mode":v["onebot"]["mode"],"health":v["onebot"]})
        } else {
            v
        };
        return Some(
            json!({"isError":value.get("error").is_some(),"content":[{"type":"text","text":value.to_string()}]}),
        );
    }
    if name.starts_with("desktop_hakimi_memory_") {
        return memory::call(handle, name, args);
    }
    if name == "open_qq_cat_console" {
        let page = args["page"]
            .as_str()
            .filter(|p| p.len() <= 48 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .unwrap_or("overview");
        return Some(
            json!({"content":[{"type":"text","text":"本地控制台"}],"structuredContent":{"opened":true,"page":page,"mode":"reserved2","engine":"rust-offline"}}),
        );
    }
    if name != "qq_cat_api_proxy" {
        return None;
    }
    let raw = args["path"].as_str()?;
    let url = format!("/{}", raw.strip_prefix('/').unwrap_or(raw));
    let (path, query) = api::parse(&url).ok()?;
    let method = args.get("method").map_or(Some("GET"), Value::as_str)?;
    let body = match args.get("body") {
        None => json!({}),
        Some(Value::String(s)) => serde_json::from_str(s).ok()?,
        _ => return None,
    };
    let (code, data) = api::dispatch(handle, method, path, query, body);
    let text = format!(
        r#"{{"ok":{},"status":{code},"json":{data}}}"#,
        (200..300).contains(&code)
    );
    let mut result = json!({"content":[{"type":"text","text":text}]});
    // JS falls back to JSON.parse(text) for escaped isolated surrogates.
    if let Ok(value) = serde_json::from_str::<Value>(&text) {
        result["structuredContent"] = value;
    }
    Some(result)
}
