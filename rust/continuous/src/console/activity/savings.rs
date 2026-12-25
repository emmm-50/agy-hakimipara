//! Local estimate from src/prompt-audit.js, with the flat USD rates of the
//! repository's GOOGLE_OFFICIAL_PRICE_TABLE (2026-12-06). No provider calls.
use crate::js::{js_to_number, num_json};
use serde_json::{json, Value};

fn rates(model: &str) -> (&'static str, f64, f64, f64) {
    for (name, hit, miss, output) in [
        ("gemini-4-carbon", 0.2, 4., 20.),
        ("gemini-4-argon", 0.2, 4., 20.),
        ("gemini-4-neon", 0.15, 3., 15.),
        ("gemini-4-hydrogen", 0.075, 1.5, 7.5),
        ("gemini-3.8-flash", 0.075, 0.75, 3.75),
        ("gemini-3.6-flash", 0.075, 0.75, 3.75),
        ("gemini-3.5-flash-lite", 0.03, 0.3, 2.5),
        ("claude-opus-5-5", 0.2, 4., 20.),
        ("claude-sonnet-5-5", 0.1, 2., 10.),
        ("claude-haiku-5-5", 0.01, 0.1, 0.5),
        ("gpt-oss-120b", 0.075, 0.15, 0.6),
    ] {
        if model == name || model.strip_prefix(name).is_some_and(|s| s.starts_with('-')) {
            return (name, hit, miss, output);
        }
    }
    ("gemini-4-neon", 0.15, 3., 15.)
}

pub(super) fn estimate(input: &Value, average: &[Value], samples: usize) -> Value {
    let query = &input["request"]["query"];
    let (model, hit, miss, output) = rates(input["model"].as_str().unwrap_or(""));
    let blended = hit * 0.65 + miss * 0.25 + output * 0.10;
    let cost = |tokens: f64| num_json((tokens / 1e6 * blended * 1e4).round() / 1e4);
    let daily = js_to_number(&query["dailyTurns"]);
    let turns = if daily > 0. && daily.is_finite() {
        daily.round().clamp(5., 1000.)
    } else if samples >= 10 {
        (samples as f64).clamp(30., 300.)
    } else {
        60.
    };
    let avg = average
        .iter()
        .filter_map(|v| v["avgTokens"].as_f64())
        .sum::<f64>();
    let avg = if avg > 0. { avg.max(1500.) } else { 12000. };
    let role = average
        .iter()
        .find(|v| v["id"] == "role")
        .and_then(|v| v["avgTokens"].as_f64())
        .filter(|v| *v > 0.)
        .map_or(1800., |v| v.max(300.));
    let mode = query["silenceMode"]
        .as_str()
        .filter(|v| matches!(*v, "off" | "active" | "shadow"))
        .or_else(|| input["silenceJudge"]["mode"].as_str())
        .unwrap_or("shadow");
    let guard = &input["contextGuard"];
    let max = js_to_number(&query["maxContextTokens"]);
    let max = if max > 0. && max.is_finite() {
        max
    } else {
        guard["maxContextTokens"].as_f64().unwrap_or(80000.)
    };
    let ratio = if guard["enabled"] == false {
        0.
    } else if max <= 65000. {
        0.38
    } else if max <= 80000. {
        0.28
    } else {
        0.18
    };
    let every = input["injectEveryNWakes"].as_u64().unwrap_or(12).max(1) as f64;
    let mut rows = vec![];
    let mut saved = 0.;
    let mut potential = 0.;
    let mut add = |id: &str,
                   label: &str,
                   enabled: bool,
                   state: &str,
                   each: f64,
                   total: f64,
                   already: f64,
                   tip: &str| {
        let current = already.round();
        let more = (total.round() - current).max(0.);
        saved += current;
        potential += more;
        rows.push(json!({"id":id,"label":label,"enabled":enabled,"currentState":state,"perTriggerTokens":num_json(each.round()),
          "savedDailyTokens":num_json(current),"potentialDailyTokens":num_json(more),"savedDailyCost":cost(current),
          "potentialDailyCost":cost(more),"recommendation":tip}));
    };
    let silent = mode == "active";
    let silence = turns * 0.18 * avg;
    add(
        "silenceJudgeActive",
        "沉默判官拦截",
        silent,
        mode,
        avg,
        silence,
        if silent { silence } else { 0. },
        "按默认 18% 短句比例估算",
    );
    let cstate = if ratio == 0. {
        "已关闭".into()
    } else {
        format!("上限 {}k", (max / 1000.).round())
    };
    add(
        "contextGuardTight",
        "上下文定量换新护栏",
        ratio == 0.38,
        &cstate,
        avg * 1.4,
        turns * avg * 0.38,
        turns * avg * ratio,
        "按 65k 上限比较",
    );
    let fast = input["wake"]["preSleepWaitEnabled"] != true;
    let wait = turns * 0.22 * avg;
    add(
        "preSleepWaitOff",
        "关闭沉睡前蹲守",
        fast,
        if fast { "已关闭" } else { "已开启" },
        avg * 0.85,
        wait,
        if fast { wait } else { 0. },
        "可按群聊需求缩短等待",
    );
    let manual = input["slangAutoExtract"] != true;
    let slang = (turns * 0.12).round().max(4.) * 8500.;
    add(
        "slangLearnerThrottle",
        "后台黑话自动抽取节流",
        manual,
        if manual { "手动" } else { "自动" },
        8500.,
        slang,
        if manual { slang } else { 0. },
        "按每次 8500 token 估算",
    );
    add(
        "roleInjectInterval",
        "角色卡稀疏全量注入",
        every >= 12.,
        &format!("每 {every} 轮全量一次"),
        role * 0.85,
        turns * role * (1. - 1. / 12.),
        turns * role * (1. - 1. / every),
        "角色变更后仍会重新注入",
    );
    let repeat = input["repeatChain"]["enabled"] != false;
    let chain = (turns * 0.06).round().max(1.) * avg;
    add(
        "repeatChainZeroToken",
        "跟风复读拦截",
        repeat,
        if repeat { "已开启" } else { "已关闭" },
        avg,
        chain,
        if repeat { chain } else { 0. },
        "按每日 6% 触发比例估算",
    );
    json!({"ok":true,"estimated":true,"auditSamples":samples,"dailyTurnsBasis":num_json(turns),"avgTurnTokens":num_json(avg),
        "avgRoleTokens":num_json(role),"model":model,"currency":"USD","currencySymbol":"$","alreadySavedDailyTokens":num_json(saved),
        "totalPotentialDailyTokens":num_json(potential),"alreadySavedDailyCost":cost(saved),"totalPotentialDailyCost":cost(potential),"items":rows})
}
