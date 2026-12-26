//! The model sees only tools backed by a session operation. Neither session
//! identity nor authority is an MCP argument. A legacy key is checked by the
//! session projector, never used for routing.
use serde_json::{json, Value};

const TOOLS: &[(&str, &str, &str)] = &[
    (
        "qq_adjust_affection",
        "canAdjustAffection",
        "调整本会话成员的好感度，群聊默认最近发言人。发文字时可用 qq_send_message 一并调整。",
    ),
    (
        "qq_send_burst",
        "canSendBurst",
        "向当前群分条发消息，按顺序等待回执。",
    ),
    (
        "qq_memory_clear",
        "canRemoveMemory",
        "清空当前会话指定类别的轻量记忆。省略类别则清空三类轻量记忆。",
    ),
    (
        "qq_slang_query",
        "canReadSlang",
        "查询本会话和全局已确认的黑话。",
    ),
    (
        "qq_slang_submit",
        "canSubmitSlang",
        "提交本会话词条供审核。",
    ),
    (
        "qq_shared_memory_list",
        "canReadSharedMemory",
        "按关键词查共享记忆，主人私聊可见私密层，群聊仅可见公开层。",
    ),
    (
        "qq_shared_memory_add",
        "canWriteSharedMemory",
        "添加共享记忆。主人私聊默认私密，群聊只可写经批准的公开记忆。",
    ),
    (
        "qq_report_feedback",
        "canReportFeedback",
        "向控制台反馈本次会话中的问题。",
    ),
    (
        "qq_reminder_add",
        "canUseReminders",
        "设置当前会话的北京时间提醒；once 未指定日期时取下一次。",
    ),
    (
        "qq_reminder_list",
        "canUseReminders",
        "列出当前会话的提醒。",
    ),
    (
        "qq_reminder_remove",
        "canUseReminders",
        "按提醒 id 删除当前会话提醒。",
    ),
    (
        "qq_get_unread_messages",
        "canReadUnread",
        "查看未读消息，可传 afterSeq 续读。",
    ),
    (
        "qq_get_recent_messages",
        "canReadRecent",
        "按 offset 查看最近消息。",
    ),
    (
        "qq_mark_read",
        "canMarkRead",
        "用已看过的 readThroughSeq 标记已读。",
    ),
    (
        "qq_set_wake_config",
        "canSetWakeConfig",
        "修改当前会话的唤醒条件。",
    ),
    (
        "qq_send_poke",
        "canSendPoke",
        "拍一拍。群聊需指定当前群成员 targetUserId，私聊默认当前对象。",
    ),
    (
        "qq_react_emoji",
        "canReactEmoji",
        "给当前会话消息贴表情。传消息 ID 或序号和数字表情 ID，set=false 取消。",
    ),
    (
        "qq_recall_message",
        "canRecallMessage",
        "按消息 ID 或序号撤回自己在当前会话刚发送的消息。",
    ),
    (
        "qq_reply",
        "canUseTextAliases",
        "引用当前群的一条消息并发送一条文本。",
    ),
    (
        "qq_send_group_message",
        "canUseTextAliases",
        "仅向当前群发送一条文本。",
    ),
    (
        "qq_send_private_message",
        "canUseTextAliases",
        "仅向当前私聊对象发送一条文本。",
    ),
    (
        "qq_send_message",
        "canSendMessage",
        "提交文字消息并等候宿主回执。仅引用旧消息时指定 replyToMessageId。",
    ),
    (
        "qq_wait_for_messages",
        "canWaitMessages",
        "等待后续消息。reply 用于等对方说完。",
    ),
    (
        "qq_get_my_recent_messages",
        "canReadMyRecent",
        "查看自己的近期发言。",
    ),
    (
        "qq_get_message_detail",
        "canReadMessageDetail",
        "按消息 ID 或本地序号查看详情。",
    ),
    (
        "qq_memory_append",
        "canAppendMemory",
        "添加当前会话的轻量记忆。",
    ),
    (
        "qq_memory_query",
        "canReadMemory",
        "查询当前会话的轻量记忆。",
    ),
    (
        "qq_memory_remove",
        "canRemoveMemory",
        "按原文或对象删除指定的轻量记忆。",
    ),
    (
        "qq_get_prompt",
        "canReadPrompt",
        "查看获准的当前角色、唤醒设置或记忆。",
    ),
    (
        "qq_social_state",
        "canReadStatus",
        "查看当前会话的唤醒状态。",
    ),
    (
        "qq_search_history",
        "canReadHistory",
        "按关键词、成员和时间检索当前会话的历史。",
    ),
    (
        "qq_get_history_context",
        "canReadHistory",
        "按 eventId 获取上下文，或按 beforeId 翻页。",
    ),
    (
        "qq_get_active_members",
        "canReadActiveMembers",
        "列出本会话近期活跃成员。",
    ),
    (
        "qq_get_message_images",
        "canReadImages",
        "查看可见消息的本地图片元数据。",
    ),
    (
        "qq_get_forward_msg",
        "canReadForward",
        "查看当前会话可见的合并转发引用。",
    ),
    (
        "qq_get_sticker_image",
        "canReadStickerImage",
        "按表情 ID 查看内置图片。",
    ),
    (
        "qq_send_sticker",
        "canSendSticker",
        "单独发送当前授权的内置表情。",
    ),
    (
        "qq_list_stickers",
        "canListStickers",
        "检索宿主提供的本地表情目录。",
    ),
];
pub(super) fn allowed(name: &str, permissions: &Value) -> bool {
    if let Some(spec) = crate::service_tools::find(name) {
        return spec.allowed(permissions);
    }
    TOOLS.iter().any(|&(tool, flag, _)| {
        tool == name
            && permissions[flag] == true
            && match name {
                "qq_send_burst" => {
                    permissions["canAliasGroup"] == true && permissions["canSendMessage"] == true
                }
                "qq_reply" => {
                    permissions["canAliasGroup"] == true && permissions["canReply"] != false
                }
                "qq_send_group_message" => permissions["canAliasGroup"] == true,
                "qq_send_private_message" => permissions["canAliasPrivate"] == true,
                _ => true,
            }
            && (!matches!(
                flag,
                "canSendSticker"
                    | "canUseTextAliases"
                    | "canSendPoke"
                    | "canReactEmoji"
                    | "canRecallMessage"
            ) || permissions["canSendMessage"] == true)
            && (!matches!(flag, "canReadHistory" | "canReadActiveMembers")
                || permissions["canReadRecent"] == true)
    })
}
pub(super) fn list(permissions: &Value) -> Value {
    let mut tools: Vec<_> = TOOLS
        .iter()
        .filter(|(name, _, _)| allowed(name, permissions))
        .map(|(name, _, description)| {
            let mut schema = schema(name);
            if *name == "qq_send_message" && permissions["canAdjustAffection"] != true {
                schema["properties"]
                    .as_object_mut()
                    .unwrap()
                    .retain(|k, _| !k.starts_with("affection"));
            }
            if *name == "qq_send_message" && permissions["canSendSticker"] != true {
                schema["properties"]
                    .as_object_mut()
                    .unwrap()
                    .remove("stickerId");
            }
            json!({"name":name,"description":description,"inputSchema":schema})
        })
        .collect();
    tools.extend(
        crate::service_tools::ALL
            .iter()
            .filter(|s| s.allowed(permissions))
            .map(|s| s.tool()),
    );
    json!({"tools":tools})
}
fn schema(name: &str) -> Value {
    let string = json!({"type":"string"});
    let number = json!({"type":"number"});
    let boolean = json!({"type":"boolean"});
    let id = json!({"type":["string","number"]});
    let seq = json!({"type":"integer","minimum":0,"maximum":9007199254740991_i64});
    let category = json!({"enum":["activeTopic","pendingThought","memberImpression"]});
    let (mut fields, required): (Value, &[&str]) = match name {
        "qq_adjust_affection" => (
            json!({"delta":{"type":"number","minimum":-10,"maximum":10},"reason":{"type":"string","minLength":1,"maxLength":100},"target":{"type":"string","maxLength":48},"isFriendlyBanter":boolean}),
            &["delta", "reason"],
        ),
        "qq_memory_clear" => (json!({"category":category}), &[]),
        "qq_send_burst" => (
            json!({"groupId":id,"messages":{"anyOf":[string,{"type":"array","minItems":1,"items":string}]}}),
            &["groupId", "messages"],
        ),
        "qq_slang_query" => (json!({"q":string}), &[]),
        "qq_slang_submit" => (json!({"content":string,"context":string}), &["content"]),
        "qq_shared_memory_list" => (json!({"keyword":string}), &[]),
        "qq_shared_memory_add" => (
            json!({"content":{"type":"string","minLength":1,"maxLength":360},
            "visibility":{"enum":["owner","public"]},"category":{"enum":["preference","event","note","group_fun"]}}),
            &["content"],
        ),
        "qq_report_feedback" => (
            json!({"level":{"enum":["info","warning","error"]},"message":string}),
            &["message"],
        ),
        "qq_reminder_add" => (
            json!({"scheduleType":{"enum":["daily","weekdays","once"]},"time":string,"date":string,
            "message":{"type":"string","minLength":1,"maxLength":200},"speakVoice":boolean}),
            &["scheduleType", "time", "message"],
        ),
        "qq_reminder_remove" => (json!({"id":string}), &["id"]),
        "qq_get_unread_messages" => (json!({"limit":number,"afterSeq":seq}), &[]),
        "qq_get_recent_messages" => (json!({"limit":number,"offset":number}), &[]),
        "qq_get_my_recent_messages" | "qq_get_active_members" => (json!({"limit":number}), &[]),
        "qq_get_message_detail" | "qq_get_message_images" => {
            (json!({"messageId":id}), &["messageId"])
        }
        "qq_get_forward_msg" => (json!({"id":id,"includeImages":boolean}), &["id"]),
        "qq_get_sticker_image" => (json!({"stickerId":string}), &["stickerId"]),
        "qq_send_sticker" => (
            json!({"stickerId":string,"replyToMessageId":id,"atUserId":id}),
            &["stickerId"],
        ),
        "qq_list_stickers" => (json!({"query":string,"count":number,"limit":number}), &[]),
        "qq_mark_read" => (json!({"throughSeq":seq}), &[]),
        "qq_set_wake_config" => {
            let triggers = json!({"type":"object","additionalProperties":false,"properties":{
                "atMention":boolean,"nameMention":boolean,"question":boolean,"poke":boolean,"anyMessage":boolean,
                "probability":number,"speakerIds":{"type":"array","items":id,"maxItems":20},
                "keywords":{"anyOf":[string,{"type":"array","items":id}]}}});
            (
                json!({"throughSeq":seq,"config":{"type":"object","additionalProperties":false,"properties":{
                "mode":{"enum":["diving","active"]},"triggers":triggers,"batchWindowMs":number,"infinite":boolean}}}),
                &["config"],
            )
        }
        "qq_send_poke" => (json!({"targetUserId":id}), &[]),
        "qq_react_emoji" => (
            json!({"messageId":id,"emojiId":id,"set":boolean}),
            &["messageId", "emojiId"],
        ),
        "qq_recall_message" => (json!({"messageId":id}), &["messageId"]),
        "qq_reply" => (
            json!({"groupId":id,"message":string,"replyToMessageId":id}),
            &["groupId", "message", "replyToMessageId"],
        ),
        "qq_send_group_message" => (
            json!({"groupId":id,"message":string,"replyToMessageId":id}),
            &["groupId", "message"],
        ),
        "qq_send_private_message" => (
            json!({"userId":id,"message":string,"replyToMessageId":id}),
            &["userId", "message"],
        ),
        "qq_send_message" => (
            json!({"messages":{"anyOf":[string,{"type":"array","minItems":1,"items":string}]},
            "throughSeq":id,"replyToMessageId":id,"atUserId":id,"stickerId":string,"affectionDelta":{"type":"number","minimum":-10,"maximum":10},"affectionReason":{"type":"string","maxLength":100},"affectionTarget":{"type":"string","maxLength":48},"affectionFriendlyBanter":boolean}),
            &["messages"],
        ),
        "qq_wait_for_messages" => (
            json!({"purpose":{"enum":["messages","reply"]},"timeoutMs":number,"minNewMessages":number,"quietMs":number}),
            &[],
        ),
        "qq_memory_append" => (
            json!({"category":category,"content":string,"extra":{"type":"object","additionalProperties":false,
            "properties":{"target":string,"participants":{"type":"array","items":string},"pendingQuestion":string,"motivation":string,"expiresAtMs":number}}}),
            &["category", "content"],
        ),
        "qq_memory_query" => (json!({"category":category}), &[]),
        "qq_memory_remove" => (
            json!({"category":category,"content":string,"target":string}),
            &["category"],
        ),
        "qq_get_prompt" => (
            json!({"section":{"enum":["all","role","config","memory"]}}),
            &[],
        ),
        "qq_search_history" => (
            json!({"query":string,"sender":string,"userId":string,"daysAgo":number,
            "startTime":id,"endTime":id,"limit":number,"offset":number}),
            &[],
        ),
        "qq_get_history_context" => (
            json!({"eventId":number,"before":number,"after":number,"beforeId":number,"limit":number}),
            &[],
        ),
        _ => (json!({}), &[]),
    };
    fields["key"] = string;
    json!({"type":"object","additionalProperties":false,"properties":fields,"required":required})
}
