//! New-wake scheduling plan extracted from `scheduleWakeV2`.
use crate::js::{js_to_string, js_trim, js_truthy, num, num_json, safe_seq_i64};
use hakimi_bm25::pending::{is_directed_wake_reason, is_timer_wake_reason};
use hakimi_bm25::schedule::{plan_wake_schedule, WakeScheduleInput, WakeSchedulePlan};
use hakimi_bm25::wake::{normalize_message_merge_config, MessageMergeConfig};
use serde_json::{json, Value};

const UNFINISHED_TAILS: &[&str] = &[
    "你知道",
    "等一下",
    "我跟你讲",
    "其实吧",
    "但是",
    "所以说",
    "然后",
    "那个",
    "就是",
    "我想说",
    "对了",
    "等我",
    "等等",
    "我看看",
    "还有",
    "再说",
    "主要是",
    "毕竟",
    "因为",
    "所以",
    "但是吧",
    "回头",
    "回头说",
    "待会",
    "晚点",
    "等会",
    "再说吧",
];

pub(crate) fn merge_config(wake: &Value) -> MessageMergeConfig {
    normalize_message_merge_config(
        wake.get("messageMergeEnabled").and_then(Value::as_bool) != Some(false),
        num(wake.get("messageMergeWaitMs")),
        num(wake.get("messageMergeMaxWaitMs")),
    )
}

fn timer_delay(value: Option<&Value>, fallback: f64, min: f64, max: f64) -> f64 {
    let raw = num(value);
    if !raw.is_finite() || raw == 0.0 {
        return fallback;
    }
    // The positive lower bound makes negative tie rounding immaterial.
    raw.clamp(min, max).round()
}

pub(crate) fn normal_wake_batch_ms(st: &Value) -> f64 {
    timer_delay(
        st["wakeConfig"].get("batchWindowMs"),
        2800.0,
        1000.0,
        3_600_000.0,
    )
}

pub(crate) fn looks_like_unfinished(text: &str) -> bool {
    let s = js_trim(text);
    let Some(last) = s.chars().next_back() else {
        return false;
    };
    if matches!(last, '。' | '！' | '？' | '!' | '?' | '…' | '～' | '~') {
        return false;
    }
    if UNFINISHED_TAILS.iter().any(|tail| s.ends_with(tail)) {
        return true;
    }
    matches!(last, '，' | '、' | '；' | '：' | ',' | ';' | ':')
}

pub(crate) fn last_self_sent_at_ms(st: &Value) -> f64 {
    let time = |field: &str| {
        if js_truthy(&st[field]) {
            num(st.get(field))
        } else {
            0.0
        }
    };
    let a = time("lastSelfSentAt");
    let b = time("lastAiReplyAt");
    if !a.is_nan() && !b.is_nan() && a.max(b) > 0.0 {
        return a.max(b);
    }
    st["recentMessages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter(|m| js_truthy(&m["isSelf"]))
        .map(|m| num(m.get("time")))
        .find(|t| t.is_finite() && *t > 0.0)
        .unwrap_or(0.0)
}

fn find_message_in<'a>(list: Option<&'a Value>, seq: i64) -> Option<&'a Value> {
    list?
        .as_array()?
        .iter()
        .find(|m| safe_seq_i64(m.get("seq")) == Some(seq))
}

fn find_message_by_seq(st: &Value, seq: Option<i64>) -> Option<&Value> {
    let target = seq.filter(|&s| s != 0)?;
    find_message_in(st.get("unread"), target)
        .or_else(|| find_message_in(st.get("recentMessages"), target))
}

pub(crate) struct Timing<'a> {
    pub direct: bool,
    pub direct_ms: f64,
    batch_ms: f64,
    msg: Option<&'a Value>,
    plain: String,
}

pub(crate) fn timing<'a>(input: &'a Value, reason: &str, seq: i64) -> Timing<'a> {
    let key = input["key"].as_str().unwrap_or_default();
    let st = &input["st"];
    let wake = &input["wake"];
    let msg = if is_timer_wake_reason(reason) {
        None
    } else {
        find_message_by_seq(st, Some(seq))
    };
    let plain = msg
        .and_then(|m| m.get("plain"))
        .map(js_to_string)
        .unwrap_or_default();
    let role_call = input.get("roleCall").map(js_truthy).unwrap_or_else(|| {
        reason.starts_with("keyword:")
            && msg.is_some_and(|m| {
                crate::address::role_call(
                    &plain,
                    input["sessionRole"].as_str().unwrap_or(""),
                    js_truthy(&m["replyToMessageId"]),
                    js_truthy(&m["quoteTargetIsSelf"]),
                )
            })
    });
    let direct = key.starts_with("private:")
        || is_directed_wake_reason(reason)
        || reason == "bootstrap"
        || reason == "admin"
        || role_call;

    let batch_ms = normal_wake_batch_ms(st);
    let direct_window = st["wakeConfig"]
        .get("directBatchWindowMs")
        .filter(|v| !v.is_null())
        .or_else(|| wake.get("directBatchWindowMs"));
    let direct_ms = batch_ms.min(timer_delay(direct_window, 500.0, 300.0, 8000.0));
    Timing {
        direct,
        direct_ms,
        batch_ms,
        msg,
        plain,
    }
}

pub(crate) fn plan_for(input: &Value, reason: &str, seq: i64, replayed: bool) -> WakeSchedulePlan {
    let st = &input["st"];
    let wake = &input["wake"];
    let now = num(input.get("now"));
    let Timing {
        direct,
        direct_ms,
        batch_ms,
        msg,
        plain,
    } = timing(input, reason, seq);
    let plain = js_trim(&plain);
    let merge = merge_config(wake);

    let has_msg = msg.is_some();
    let msg_has_media = msg.and_then(|m| m.get("hasMedia")).is_some_and(js_truthy);
    let msg_has_forward = msg.and_then(|m| m.get("hasForward")).is_some_and(js_truthy);
    let msg_plain_non_empty = !plain.is_empty();
    let msg_unfinished = has_msg
        && !msg_has_media
        && !msg_has_forward
        && msg_plain_non_empty
        && looks_like_unfinished(plain);

    plan_wake_schedule(&WakeScheduleInput {
        reason: reason.to_string(),
        clean_reason: js_trim(reason).to_string(),
        now,
        direct,
        batch_ms,
        direct_ms,
        replayed,
        merge_enabled: merge.enabled,
        merge_wait_ms: merge.wait_ms,
        merge_max_wait_ms: merge.max_wait_ms,
        msg_time: num(msg.and_then(|m| m.get("time"))),
        has_msg,
        msg_has_media,
        msg_has_forward,
        msg_plain_non_empty,
        msg_unfinished,
        last_incoming_at: num(st.get("lastIncomingAt")),
        last_sent: last_self_sent_at_ms(st),
        warm_ms: num(wake.get("speakerWarmWindowMs")),
    })
}

pub fn plan(input: &Value, reason: &str) -> Value {
    let seq = safe_seq_i64(input.get("triggerSeq"))
        .filter(|&s| s != 0)
        .or_else(|| safe_seq_i64(input["st"].get("lastUnreadSeq")))
        .unwrap_or(0);
    let planned = plan_for(input, reason, seq, js_truthy(&input["replayed"]));
    json!({
        "delayMs": num_json(planned.delay_ms),
        "firstAt": num_json(planned.first_at),
        "deadlineAt": num_json(planned.deadline_at),
    })
}
