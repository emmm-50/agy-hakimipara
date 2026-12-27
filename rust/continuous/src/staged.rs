//! One process-local, single-use snapshot receipt per session. No prompt or
//! authority is re-imported from the client on complete / confirm.
mod tools;
use crate::{event, history, incoming, message, PreviewCuts};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

type Result<T> = std::result::Result<T, &'static str>;
pub(crate) type Output = (Value, Vec<(char, u16)>);
const TTL: i64 = 15 * 60_000;

#[derive(Clone)]
pub(crate) struct Flight {
    id: String,
    started: i64,
    reason: String,
    direct: bool,
    basis: Value,
    exposure: Option<Value>,
    through: i64,
    pending: Option<(Value, Value)>,
    send_plan: Value,
    cli: Option<crate::cli_events::CliEvents>,
    wait: Option<Value>,
    tool_sent: bool,
    uncertain: bool,
    marked: bool,
    configured: bool,
}

impl Flight {
    fn render(&self, input: &Value, plan: &mut Value) {
        if plan["messages"].is_array() {
            let mut cfg = json!({"selfUserId":self.basis["selfUserId"],"selfDisplayName":self.basis["selfDisplayName"],"longForward":self.basis["longForward"]});
            cfg["canSendForward"] =
                (self.basis["canSendForward"] == true && input["canSendForward"] == true).into();
            plan["wire"] =
                crate::wire::render(input["key"].as_str().unwrap_or_default(), plan, &cfg);
        }
    }
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn deadline(&self) -> i64 {
        self.started.saturating_add(TTL)
    }
    pub(crate) fn require_content_guard(&mut self) {
        self.basis["send"]["contentGuard"] = true.into();
    }
    pub(crate) fn drop_wait(&mut self) {
        self.wait = None;
    }
    pub(crate) fn waiting(&self) -> bool {
        self.wait.is_some()
    }
    pub(crate) fn granted(&self, flag: &str) -> bool {
        self.basis[flag] == true
    }
    pub(crate) fn allows(&self, input: &Value, flag: &str, now: i64) -> bool {
        input["turnId"] == self.id.as_str()
            && self.basis[flag] == true
            && !self.awaiting_confirmation()
            && now >= self.started
            && !self.expired(now)
    }

    pub(crate) fn interaction_allowed(&self, input: &Value) -> bool {
        !self.send_plan["interaction"].is_object()
            || crate::interaction::authorized(input, &self.basis, &self.send_plan)
    }
    pub(crate) fn awaiting_confirmation(&self) -> bool {
        self.pending.is_some() || self.send_plan["sendId"].is_string()
    }

    pub(crate) fn discard_cli(&mut self) {
        self.cli = None;
    }
    pub(crate) fn expired(&self, now: i64) -> bool {
        now >= self.started.saturating_add(TTL)
    }

    pub(crate) fn reserve(&self, cuts: &mut PreviewCuts<'_>) {
        if let Some(cli) = &self.cli {
            cli.reserve(cuts);
        }
        cuts.reserve(&self.basis.to_string());
        cuts.reserve(&self.send_plan.to_string());
        if let Some((turn, candidate)) = &self.pending {
            cuts.reserve(&turn.to_string());
            cuts.reserve(&candidate.to_string());
        }
        if let Some(patch) = &self.exposure {
            cuts.reserve(&patch.to_string());
        }
    }

    pub(crate) fn usage_request(&self, input: &Value) -> Option<Value> {
        (self.basis["recordUsage"] == true).then(|| {
            json!({"key":input["key"],"op":"complete","turnId":self.id,
            "now":input["now"],"recordUsage":true,"promptAudit":self.basis["promptAudit"]})
        })
    }
    fn record_affection(&self, input: &mut Value, db: Option<&rusqlite::Connection>) -> Result<()> {
        if input["affectionEval"].is_object()
            && self.basis["affectionConfig"]["autoBackgroundEval"] == true
            && input["affectionConfig"]["autoBackgroundEval"] != false
        {
            input["affectionConfig"] = self.basis["affectionConfig"].clone();
            for flag in ["canAdjustAffection", "canReadRecent", "canReadUnread"] {
                input[flag] = (input[flag] == true && self.basis[flag] == true).into();
            }
            if let Some(db) = db {
                crate::profiles::confirmed(db, input).map_err(|_| "history_failed")?;
            }
        }
        Ok(())
    }
    pub(crate) fn wake(&self) -> &Value {
        &self.basis["wake"]
    }
    fn expose(&mut self, st: &mut Value) {
        if let Some(Value::Object(patch)) = self.exposure.take() {
            st.as_object_mut().unwrap().extend(patch);
        }
    }

    pub(crate) fn abandon(&self, st: &mut Value) {
        if self.send_plan["interaction"].is_object() {
            crate::interaction::rollback(st, &self.send_plan);
        } else if !self.send_plan.is_null() {
            crate::outbound::rollback(st, &self.send_plan, 0);
        }
        if self.exposure.is_some() && !matches!(self.reason.as_str(), "inject" | "reminder") {
            if let Some(times) = st["wakeTimes"].as_array_mut() {
                if let Some(pos) = times.iter().rposition(|v| v.as_i64() == Some(self.started)) {
                    times.remove(pos);
                }
            }
        }
    }
}

fn response(input: &mut Value, id: &str, status: &str, turn: Value) -> Value {
    let mut output = json!({"turnId":id,"status":status});
    output["turn"] = turn;
    output["st"] = input["st"].take();
    output
}

pub(crate) fn read_media(input: Value, flight: &mut Flight) -> Option<Output> {
    tools::tool(input, flight, None).ok()
}

fn prepare(
    mut input: Value,
    now: i64,
    active: &mut Option<Flight>,
    db: Option<&rusqlite::Connection>,
) -> Result<Output> {
    if active.is_some() {
        return Err("session_busy");
    }
    if input["delivered"] == false {
        return Err("invalid_request");
    }
    let instruction = input["_instruction"].is_object();
    let (reason, direct) = if instruction {
        if incoming::paused(&input) || input["st"]["notInGroup"] == true {
            return Err("session_denied");
        }
        (
            input["_instruction"]["reason"]
                .as_str()
                .ok_or("invalid_instruction")?
                .to_owned(),
            true,
        )
    } else if let Some((Some(reason), direct, _, _)) = incoming::consume_ready(&mut input, true) {
        (reason, direct)
    } else {
        return Ok((response(&mut input, "", "not_ready", Value::Null), vec![]));
    };
    if input["recordUsage"] == true && db.is_none() {
        return Err("history_disabled");
    }
    crate::rotation::apply(&mut input);
    if !instruction && input["contextRequest"].is_object() && input["canReadSharedMemory"] == true {
        let db = db.ok_or("history_disabled")?;
        crate::ledger::init(db)
            .and_then(|_| crate::ledger::inject(&mut input, db))
            .map_err(|_| "history_failed")?;
    }
    if !instruction
        && (input["contextRequest"]["recallFacts"] == true
            || input["contextRequest"]["recallProfiles"] == true)
    {
        input["contextRequest"]["sqliteMemory"] = Value::Null;
        if (input["canRecallFacts"] == true && input["contextRequest"]["recallFacts"] == true)
            || (input["canRecallProfiles"] == true
                && input["contextRequest"]["recallProfiles"] == true)
        {
            let db = db.ok_or("history_disabled")?;
            crate::facts::init(db)
                .and_then(|_| crate::facts::inject(db, &mut input))
                .map_err(|_| "history_failed")?;
        }
    }
    let enabled = !instruction
        && input["directReplyEnabled"] != false
        && input["contextRequest"]["directReplyEnabled"] != false;
    if !enabled && input["contextRequest"].is_object() {
        input["contextRequest"]["directReplyEnabled"] = false.into();
    }
    if !instruction {
        crate::local_hints::prepare(&mut input, &reason);
    }
    let mut cuts = PreviewCuts::new(&input);
    let meta = json!({"reason":reason,"isDirect":direct});
    let mut result = if instruction {
        json!({"blocked":false,"direct":null,"markedCount":0,"context":crate::context::instruction(&input,&reason),
            "state":{"modelSeenSeqs":input["st"]["modelSeenSeqs"],"shownContextSeqs":input["st"]["shownContextSeqs"]}})
    } else {
        message::process_with_turn(&input, &meta, &mut cuts)
    };
    let escapes = cuts.escapes;
    let mut patch = json!({});
    let mut basis = json!({"directReplyEnabled":enabled,"directAllowed":input["canSendMessage"]!=false,"canSendMessage":input["toolSendAllowed"]==true});
    for field in [
        "send",
        "canAtMention",
        "canReply",
        "canUseTextAliases",
        "canSendBurst",
        "canSendPoke",
        "canReactEmoji",
        "canRecallMessage",
        "pokeCooldownSec",
        "autoReplyCheckMs",
        "wait",
        "clientLsMode",
        "canWaitMessages",
        "canReadMyRecent",
        "canReadMessageDetail",
        "contextGuard",
        "wake",
        "context",
        "focusId",
        "selfUserId",
        "selfDisplayName",
        "triggerSeq",
        "canReadRecent",
        "canReadUnread",
        "canMarkRead",
        "canSetWakeConfig",
        "canAppendMemory",
        "canReadMemory",
        "canUpdateMemory",
        "canRemoveMemory",
        "canRecallFacts",
        "recordUsage",
        "sessionRole",
        "exposeUserId",
        "canReadActiveMembers",
        "canSendForward",
        "longForward",
        "canReadHistory",
        "canReadStatus",
        "canReadAccountStatus",
        "canReadPrompt",
        "canReadUsage",
        "canReadProfiles",
        "canWriteProfiles",
        "canAdjustAffection",
        "canMaintainFacts",
        "canRecallProfiles",
        "affectionConfig",
        "canReadImages",
        "canSendVoice",
        "canGetSelfImage",
        "canSendSelfImage",
        "canSendGeneratedImage",
        "canGenerateImage",
        "canSendWebImage",
        "canSearchWeb",
        "canFetchWeb",
        "canAskAstra",
        "canReadAudio",
        "canReadSlang",
        "canSubmitSlang",
        "canReadVideo",
        "canReportFeedback",
        "canUseReminders",
        "canReadForward",
        "canSendSticker",
        "canReadStickerImage",
        "canListStickers",
        "stickerConfig",
        "stickerEntries",
        "stickerRoll",
        "_stickerTurnRoll",
        "canReadSharedMemory",
        "sharedPublicApproved",
        "canWriteSharedMemory",
        "allowLegacyMarkAll",
    ] {
        if let Some(v) = input.get(field) {
            basis[field] = v.clone();
        }
    }
    basis["sharedOwner"] = crate::ledger::owner(&input).into();
    basis["allowPublic"] = (input["policy"]["sharedMemory"]["allowCatWritePublic"] == true).into();
    if let Some(card) = input["contextRequest"].get("roleCard") {
        basis["roleCard"] = card.clone();
    }
    for field in ["modelSeenSeqs", "shownContextSeqs"] {
        patch[field] = result["state"][field].take();
    }
    if let Some(context) = result.get("context") {
        if basis["recordUsage"] == true {
            for name in ["totalChars", "totalTokens"] {
                if context["audit"][name].is_number() {
                    basis["promptAudit"][name] = context["audit"][name].clone();
                }
            }
        }
        for field in ["roleInjection", "injectedMemoryLines"] {
            if let Some(v) = input["st"].get(field) {
                patch[field] = v.clone();
            }
        }
        crate::role::delivered(&input, &mut patch, context["first"] == true);
        if !instruction {
            crate::context::record_memory(&mut patch, context, crate::context::rotated(&input));
        }
    }
    let through = if instruction {
        input["st"]["lastReadThroughSeq"].as_i64().unwrap_or(0)
    } else {
        message::watermark(&input["st"], &patch["modelSeenSeqs"])
    };
    result.as_object_mut().unwrap().remove("state");
    let mut turn = json!({"reason":reason,"isDirect":direct});
    turn["result"] = result;
    // An opaque correlation ID, not an authorization credential. The actual
    // receipt remains private, bound to the canonical key and this process.
    let id = format!(
        "{:016x}{:016x}",
        RandomState::new().hash_one((&input["key"], now)),
        RandomState::new().hash_one((now, &reason))
    );
    *active = Some(Flight {
        id: id.clone(),
        started: now,
        reason,
        direct,
        basis,
        exposure: Some(patch),
        through,
        pending: None,
        send_plan: Value::Null,
        cli: None,
        wait: None,
        tool_sent: false,
        uncertain: false,
        marked: false,
        configured: false,
    });
    let mut output = response(&mut input, &id, "prepared", turn);
    if let Some(reason) = input["contextGuard"]["reason"].as_str() {
        output["rotationReason"] = reason.into();
    }
    output["expiresAt"] = now.saturating_add(TTL).into();
    Ok((output, escapes))
}

fn confirmed(turn: &mut Value, candidate: &Value) -> Result<bool> {
    let Some(messages) = candidate["messages"]
        .as_array()
        .filter(|_| candidate["kind"] == "reply")
    else {
        if turn["sent"] == true
            || turn["sentMessages"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
            || turn.get("sentMessageIds").is_some()
        {
            return Err("invalid_confirmation");
        }
        return Ok(true);
    };
    if turn.get("sent").is_none() && turn.get("sentMessages").is_none() {
        return if turn.get("sentMessageIds").is_some() {
            Err("invalid_confirmation")
        } else {
            Ok(false)
        };
    }
    if let Some(v) = turn.get("sent") {
        if !v.is_boolean() {
            return Err("invalid_confirmation");
        }
    }
    let count = if let Some(values) = turn.get("sentMessages") {
        let mut remaining = messages.iter();
        let sent = values.as_array().ok_or("invalid_confirmation")?;
        if sent
            .iter()
            .any(|v| !remaining.any(|candidate| candidate == v))
        {
            return Err("invalid_confirmation");
        }
        sent.len()
    } else if turn["sent"] == true {
        messages.len()
    } else {
        0
    };
    if let Some(ids) = turn.get("sentMessageIds") {
        let ids = ids.as_array().ok_or("invalid_confirmation")?;
        if ids.len() != count
            || ids
                .iter()
                .any(|v| !v.is_null() && !v.is_string() && !v.is_number())
        {
            return Err("invalid_confirmation");
        }
    }
    Ok(true)
}

pub(crate) fn run(
    mut input: Value,
    now: i64,
    active: &mut Option<Flight>,
    db: Option<&rusqlite::Connection>,
) -> Result<Output> {
    if input["op"] == "prepare" {
        return prepare(input, now, active, db);
    }
    let f = active.as_mut().ok_or("invalid_turn")?;
    if input["turnId"] != f.id.as_str() || now < f.started {
        return Err("invalid_turn");
    }
    if input["op"] == "cancel" || input["delivered"] == false {
        f.abandon(&mut input["st"]);
        let output = response(&mut input, &f.id, "cancelled", Value::Null);
        *active = None;
        return Ok((output, vec![]));
    }
    if !matches!(input["op"].as_str(), Some("confirm" | "confirmSend")) && incoming::paused(&input)
    {
        return Err("session_denied");
    }
    if crate::session_tools::handles(input["op"].as_str().unwrap_or_default()) {
        return tools::tool(input, f, db);
    }
    if f.send_plan["sendId"].is_string() && input["op"] != "cliStream" {
        return Err("pending_send");
    }
    let confirm = input["op"] == "confirm";
    if confirm != f.pending.is_some() {
        return Err("invalid_stage");
    }
    if input["op"] == "cliStream" {
        crate::cli_events::append(&mut f.cli, &input["turn"])?;
        f.expose(&mut input["st"]);
        return Ok((
            response(&mut input, &f.id, "streaming", Value::Null),
            vec![],
        ));
    }
    let (mut model, candidate) = if confirm {
        let (mut turn, direct) = f.pending.take().unwrap();
        for name in ["sent", "sentMessages", "sentMessageIds"] {
            if let Some(v) = input["turn"].get(name).or_else(|| input.get(name)) {
                turn[name] = v.clone();
            }
        }
        (turn, direct)
    } else {
        f.wait = None;
        crate::cli_events::project(&mut f.cli, &mut input["turn"])?;
        if !input["turn"]["events"].is_array() && !input["turn"]["completed"].is_boolean() {
            return Err("invalid_result");
        }
        let mut model = event::build_turn(&input, &f.reason, f.direct);
        if matches!(f.reason.as_str(), "inject" | "reminder") {
            model["isSilentTurn"] = true.into();
        }
        if f.basis["contextGuard"].is_object() {
            crate::rotation::event_result(&input["turn"]["events"], &mut model);
            model["guardEndedAt"] = now.into();
        }
        if f.tool_sent {
            model["sendToolSucceeded"] = true.into();
        }
        if f.marked {
            model["hadExplicitMarkRead"] = true.into();
        }
        if f.configured {
            model["hadExplicitWakeConfig"] = true.into();
        }
        model["turnStart"] = f.started.into();
        if f.basis["send"].is_object() {
            model["maxBubbles"] = crate::outbound::max_bubbles(&f.basis["send"]).into();
        }
        let direct = if !f.uncertain && f.basis["directReplyEnabled"] == true {
            message::classify(&input, &model)
        } else {
            Value::Null
        };
        (model, direct)
    };
    let may_send = f.basis["directAllowed"] == true && input["canSendMessage"] != false;
    let mut candidate = candidate;
    if !confirm {
        let guarded =
            f.basis["send"]["contentGuard"] == true || input["send"]["contentGuard"] == true;
        if guarded
            && candidate["kind"] == "reply"
            && may_send
            && f.basis["send"]["auditAllowed"] != false
            && input["auditAllowed"] != false
            && (model["finalText"]
                .as_str()
                .is_some_and(crate::content_guard::sensitive)
                || candidate
                    .get("messages")
                    .is_some_and(crate::content_guard::blocked))
        {
            candidate = Value::Null;
            f.send_plan = json!({"status":403,"error":"content_blocked"});
        } else {
            f.send_plan = crate::outbound::reserve(
                &mut input,
                &f.basis["send"],
                &mut candidate,
                now,
                may_send,
            );
        }
        if !may_send && candidate["kind"] == "reply" {
            candidate = Value::Null;
        }
    }
    let done = confirmed(&mut model, &candidate)?;
    if confirm && !done {
        return Err("invalid_confirmation");
    }
    f.expose(&mut input["st"]);
    let mut turn = json!({"reason":f.reason,"isDirect":f.direct,"result":{"blocked":false,"direct":candidate,"markedCount":0}});
    if !confirm && !f.send_plan.is_null() {
        turn["result"]["sendPlan"] = f.send_plan.clone();
        f.render(&input, &mut turn["result"]["sendPlan"]);
    }
    if model["usage"].is_object() {
        turn["usage"] = crate::audit::usage(&model["usage"], &model["model"]);
    }
    if !done {
        f.pending = Some((model, candidate));
        return Ok((
            response(&mut input, &f.id, "awaiting_confirmation", turn),
            vec![],
        ));
    }
    for name in [
        "contextGuard",
        "context",
        "wake",
        "focusId",
        "selfUserId",
        "selfDisplayName",
        "triggerSeq",
    ] {
        input[name] = f.basis[name].take();
    }
    input["turn"] = model;
    crate::rotation::finish(&mut input, &turn["usage"], now);
    let sent = message::confirmed_messages(&input["turn"], &candidate);
    let sent_count = sent.len();
    if !f.send_plan.is_null() {
        crate::outbound::rollback(&mut input["st"], &f.send_plan, sent_count);
    }
    if sent_count > 0 {
        f.record_affection(&mut input, db)?;
    }
    if sent_count > 0 || message::handled_without_send(&turn["result"]) {
        let st = input["st"].as_object();
        let (count, state) = message::acknowledge(
            &input,
            f.through,
            &message::raw_seq_array(st, "shownContextSeqs"),
            &message::raw_seq_array(st, "modelSeenSeqs"),
            sent_count,
        );
        turn["result"]["markedCount"] = count.into();
        turn["result"]["state"] = state;
    }
    turn["outcome"] = crate::finish::plan(&input, &input["turn"], &turn["result"]);
    if let Some(db) = db {
        history::record_sent(db, &input, &turn).map_err(|_| "history_failed")?;
    }
    let mut cuts = PreviewCuts::new(&input);
    cuts.reserve(&candidate.to_string());
    let sent = incoming::sent_records(&input, &turn, &mut cuts);
    let escapes = cuts.escapes;
    let mut output = incoming::finish(input, false, turn, sent);
    if !may_send && candidate["kind"] == "reply" {
        output["turn"]["result"]["direct"] = Value::Null;
    }
    output["turnId"] = f.id.clone().into();
    output["status"] = "finished".into();
    *active = None;
    Ok((output, escapes))
}
