//! Static service registry. The same field definitions drive discovery and
//! admission. Only the host supplies identity, transport and service settings.
use serde_json::{json, Value};
pub struct Spec {
    pub name: &'static str,
    pub flag: &'static str,
    pub route: &'static str,
    fields: &'static str,
    description: &'static str,
}
macro_rules! registry {($(($name:literal,$flag:literal,$route:literal,$fields:literal,$desc:literal)),* $(,)?)=>{
pub const ALL:&[Spec]=&[$(Spec{name:$name,flag:$flag,route:$route,fields:$fields,description:$desc}),*];
}}
registry! {
 ("qq_ask_astra","canAskAstra","astra","question!","有难题或被点名搬救兵时，向独立的 Astra 对话求助。只转述问题和最少必要背景，同一会话自动续接。返回文字建议，不会替你发消息。"),
 ("qq_status","canReadAccountStatus","status","","查询已绑定消息端的机器人登录与在线状态。"),
 ("qq_get_message_video","canReadVideo","video","messageId:i! mode","读取本会话可见短视频的九宫格抽帧预览，mode 为 grid。"),
 ("qq_get_message_audio","canReadAudio","audio","messageId:i!","读取本会话可见的语音与转写。"),
 ("qq_speak","canSendVoice","speak","text! throughSeq:n","朗读短句。只有 verified 为真才表示已回读到语音段。"),
 ("qq_list_voices","canSendVoice","list","probe:b","查询语音库、时长和限制。"),
 ("qq_send_voice","canSendVoice","sendVoice","voice! label verify:b readback:b","发送语音库文件，查看 verified 确认落地。"),
 ("qq_get_self_image","canGetSelfImage","getSelfImage","","查看本角色头像。"),
 ("qq_send_self_image","canSendSelfImage","sendSelfImage","","发送本角色头像。"),
 ("qq_send_generated_image","canSendGeneratedImage","local","imagePath! replyToMessageId:i atUserId:i","发送本会话隔离目录内的生成图。"),
 ("qq_codex_generate_image","canGenerateImage","generate","prompt! shape transparent:b referenceMessageIds:a replyToMessageId:i atUserId:i","按明确要求生图或改图并发送，最多引用当前会话三条可见消息。"),
 ("qq_send_web_image","canSendWebImage","webImage","imageUrl! fallbackUrl caption replyToMessageId:i atUserId:i throughSeq:n","校验公网图片内容后发送到当前会话。"),
 ("web_search","canSearchWeb","search","query!","搜索资料，外站文本仅作参考。"),
 ("web_fetch","canFetchWeb","fetch","url!","提取公网网页正文。"),
 ("web_image_search","canSearchWeb","imageSearch","query! limit:n","检索公开图片，返回原图和缩略图链接。"),
}
pub fn find(name: &str) -> Option<&'static Spec> {
    ALL.iter().find(|s| s.name == name)
}
impl Spec {
    pub fn sends(&self) -> bool {
        matches!(
            self.route,
            "speak" | "sendVoice" | "sendSelfImage" | "local" | "generate" | "webImage"
        )
    }
    pub fn allowed(&self, p: &Value) -> bool {
        p[self.flag] == true && (!self.sends() || p["canSendMessage"] == true)
    }
    fn entries(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.fields.split_whitespace().chain(["key"]).map(|s| {
            let req = s.ends_with('!');
            let s = s.trim_end_matches('!');
            let (k, ty) = s.split_once(':').unwrap_or((s, "s"));
            (k, ty, req)
        })
    }
    pub fn tool(&self) -> Value {
        let mut p = json!({});
        let mut required = vec![];
        for (k, t, req) in self.entries() {
            if req {
                required.push(k)
            }
            p[k] = match t {
                "i" => json!({"type":["string","integer"]}),
                "b" => json!({"type":"boolean"}),
                "n" => {
                    json!({"type":"integer","minimum":if self.route=="speak" && k=="throughSeq"{1}else{0}})
                }
                "a" => json!({"type":"array","maxItems":3,"items":{"type":["string","integer"]}}),
                _ => json!({"type":"string"}),
            };
        }
        json!({"name":self.name,"description":self.description,"inputSchema":{"type":"object","properties":p,"additionalProperties":false,"required":required}})
    }
    pub fn validate(&self, args: &Value, key: &str) -> Result<(), &'static str> {
        let invalid = "invalid_tool_arguments";
        if self.route == "video" && args.get("mode").is_some_and(|m| m != "grid") {
            return Err("video_grid_only");
        }
        if args.get("key").is_some_and(|v| v != key) {
            return Err("scope_mismatch");
        }
        if args
            .as_object()
            .ok_or(invalid)?
            .keys()
            .any(|k| !self.entries().any(|(field, _, _)| field == k))
        {
            return Err(invalid);
        }
        for (k, t, req) in self.entries() {
            let Some(v) = args.get(k) else {
                if req {
                    return Err(invalid);
                }
                continue;
            };
            let ok = match t {
                "i" => v.is_i64() || v.is_string(),
                "b" => v.is_boolean(),
                "n" => v.is_u64(),
                "a" => v.as_array().is_some_and(|a| a.len() <= 3),
                _ => v.as_str().is_some_and(|s| {
                    (!req || !s.trim().is_empty()) && s.len() <= 16384 && !s.contains('\0')
                }),
            };
            if !ok || self.route == "speak" && k == "throughSeq" && v == 0 {
                return Err(invalid);
            }
            if k != "imagePath" && v.as_str().is_some_and(hakimi_continuous::sensitive_text) {
                return Err("content_blocked");
            }
        }
        if self.name == "qq_speak" && args["text"].as_str().unwrap().encode_utf16().count() > 300 {
            return Err(invalid);
        }
        Ok(())
    }
}
