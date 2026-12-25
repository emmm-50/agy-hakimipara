//! One normalized sample per economic turn, on the session owner's transaction.
//! No provider IDs, prompt text, raw events, prices or cross-scope queries.
use crate::js::{num, num_json, safe_seq_i64};
use hakimi_bm25::receipt::MAX_SAFE_INTEGER;
use rusqlite::{params, Connection, Result, Row};
use serde_json::{json, Value};

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS usage_turn_v1 (
            scope TEXT NOT NULL, dedup TEXT NOT NULL, ordinal INTEGER NOT NULL, at_ms INTEGER NOT NULL,
            model TEXT, miss INTEGER NOT NULL, hit INTEGER NOT NULL, written INTEGER NOT NULL,
            output INTEGER NOT NULL, reasoning INTEGER NOT NULL, prompt_chars INTEGER, prompt_estimate INTEGER,
            PRIMARY KEY(scope,dedup), UNIQUE(scope,ordinal)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS usage_time_v1 ON usage_turn_v1(scope,at_ms DESC,ordinal DESC);"
    )
}

pub(crate) fn handles(op: &str) -> bool {
    matches!(
        op,
        "usageSummary" | "usageSeries" | "usageRecent" | "usageTurns"
    )
}

// The model field may be arbitrary caller text. Only retain known model names
// from src/model-prices.js. Unknown models still contribute all their counts.
fn known_model(s: &str) -> bool {
    matches!(
        s,
        "deepseek-flash"
            | "deepseek-v4-flash"
            | "deepseek-v4-flash-vision-exp"
            | "deepseek-v4-pro"
            | "deepseek-pro"
            | "gemini-4-carbon"
            | "gemini-4-argon"
            | "gemini-4-neon"
            | "gemini-4-hydrogen"
            | "gemini-3.8-flash"
            | "gemini-3.6-flash"
            | "gemini-3.5-flash-lite"
            | "claude-opus-5-5"
            | "claude-sonnet-5-5"
            | "claude-haiku-5-5"
            | "gpt-oss-120b"
    )
}

pub(crate) fn record(input: &Value, output: &Value, db: &Connection) -> Result<()> {
    let turn = &output["turn"];
    let usage = &turn["usage"];
    if input["recordUsage"] != true || !usage.is_object() || turn["result"]["blocked"] != false {
        return Ok(());
    }
    let (Some(key), Some(at)) = (
        input["key"].as_str(),
        safe_seq_i64(input.get("now")).filter(|v| *v >= 0),
    ) else {
        return Ok(());
    };
    let (dedup, audit) = match input["op"].as_str() {
        Some("complete")
            if matches!(
                output["status"].as_str(),
                Some("awaiting_confirmation" | "finished")
            ) =>
        {
            let Some(id) = input["turnId"]
                .as_str()
                .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            else {
                return Ok(());
            };
            (format!("s:{id}"), &input["promptAudit"])
        }
        Some("incoming" | "deliver") if input["delivered"] != false => {
            let Some(n) = safe_seq_i64(input.get("usageTurn")).filter(|n| *n > 0) else {
                return Ok(());
            };
            (format!("n:{n}"), &turn["result"]["context"]["audit"])
        }
        _ => return Ok(()),
    };
    let [miss, hit, written, out, reasoning] = [
        "inputTokens",
        "cacheReadTokens",
        "cacheWriteTokens",
        "outputTokens",
        "reasoningTokens",
    ]
    .map(|k| {
        usage[k]
            .as_f64()
            .filter(|n| *n > 0. && *n <= MAX_SAFE_INTEGER)
            .unwrap_or_default()
            .round() as i64
    });
    if miss + hit + written + out == 0 {
        return Ok(());
    }
    let model = usage["model"].as_str().filter(|s| known_model(s));
    let [chars, estimate] =
        ["totalChars", "totalTokens"].map(|k| safe_seq_i64(audit.get(k)).filter(|v| *v >= 0));
    db.execute(
        "INSERT INTO usage_turn_v1
        SELECT ?1,?2,coalesce(max(ordinal),0)+1,?3,?4,?5,?6,?7,?8,?9,?10,?11
        FROM usage_turn_v1 WHERE scope=?1 ON CONFLICT(scope,dedup) DO NOTHING",
        params![key, dedup, at, model, miss, hit, written, out, reasoning, chars, estimate],
    )?;
    Ok(())
}

fn bounded(value: Option<&Value>, fallback: f64, min: f64, max: f64) -> f64 {
    let n = num(value);
    if n.is_nan() || n == 0. {
        fallback
    } else {
        n.clamp(min, max)
    }
}

// Reasoning is reported separately and already represented in output.
#[derive(Default, Clone)]
struct Counts {
    turns: i64,
    miss: f64,
    hit: f64,
    written: f64,
    output: f64,
    reasoning: f64,
}
impl Counts {
    fn read(r: &Row<'_>) -> Result<Self> {
        Ok(Self {
            turns: r.get(0)?,
            miss: r.get(1)?,
            hit: r.get(2)?,
            written: r.get(3)?,
            output: r.get(4)?,
            reasoning: r.get(5)?,
        })
    }
    fn input(&self) -> f64 {
        self.miss + self.hit + self.written
    }
    fn tokens(&self) -> f64 {
        self.input() + self.output
    }
    fn buckets(&self) -> Value {
        json!({"cacheMiss":num_json(self.miss),"cacheHit":num_json(self.hit),
            "cacheWrite":num_json(self.written),"output":num_json(self.output),"reasoning":num_json(self.reasoning)})
    }
}

fn details(db: &Connection, key: &str, limit: i64, recent: bool) -> Result<Vec<Value>> {
    let mut stmt=db.prepare("SELECT 1,miss,hit,written,output,reasoning,ordinal,at_ms,model,prompt_chars,prompt_estimate
        FROM usage_turn_v1 WHERE scope=? ORDER BY at_ms DESC,ordinal DESC LIMIT ?")?;
    let rows=stmt.query_map(params![key,limit],|r|{
        let c=Counts::read(r)?;
        let at=r.get::<_,i64>(7)?;
        let mut v=json!({"key":key,"turn":r.get::<_,i64>(6)?,"model":r.get::<_,Option<String>>(8)?,
            "tokens":num_json(c.tokens()),"cost":null,"tier":null});
        if let (Some(chars),Some(tokens))=(r.get::<_,Option<i64>>(9)?,r.get::<_,Option<i64>>(10)?) {
            v["promptAudit"]=json!({"totalChars":chars,"totalTokens":tokens});
        }
        if recent {
            v["time"]=at.into();
            v.as_object_mut().unwrap().extend(c.buckets().as_object().unwrap().clone());
        } else {
            v["startedAt"]=at.into();
            v["endedAt"]=at.into();
            v["steps"]=1.into();
            v["buckets"]=c.buckets();
        }
        Ok(v)
    })?;
    rows.collect()
}

fn series(input: &Value, db: &Connection, key: &str, now: i64) -> Result<Value> {
    let hours = bounded(input.get("hours"), 24., 1., 2160.);
    let max = bounded(
        input.get("maxBuckets").or_else(|| input.get("buckets")),
        48.,
        6.,
        120.,
    );
    let window = hours * 3_600_000.;
    let width = [5, 15, 30, 60, 120, 180, 360, 720, 1440, 2880, 10080]
        .into_iter()
        .map(|m: i64| m * 60_000)
        .find(|&w| window / w as f64 <= max)
        .unwrap_or(604_800_000);
    let end = (now / width + 1) * width;
    let count = (window / width as f64).ceil() as usize;
    let start = end - count as i64 * width;
    let mut bins = vec![Counts::default(); count];
    let mut off = 0.;
    let mut stmt = db.prepare(
        "SELECT count(*),total(miss),total(hit),total(written),total(output),total(reasoning),
        CASE WHEN at_ms>=?2 AND at_ms<?3 THEN (at_ms-?2)/?4 ELSE -1 END AS bucket
        FROM usage_turn_v1 WHERE scope=?1 GROUP BY bucket",
    )?;
    let mut rows = stmt.query(params![key, start, end, width])?;
    while let Some(row) = rows.next()? {
        let c = Counts::read(row)?;
        let i = row.get::<_, i64>(6)?;
        if i < 0 {
            off = c.tokens()
        } else {
            bins[i as usize] = c
        }
    }
    let mut turns = 0;
    let mut tokens = 0.;
    let buckets: Vec<_> = bins
        .iter()
        .enumerate()
        .map(|(i, c)| {
            turns += c.turns;
            tokens += c.tokens();
            let mut v = c.buckets();
            v["t"] = (start + i as i64 * width).into();
            v["tokens"] = num_json(c.tokens());
            v["turns"] = c.turns.into();
            v["steps"] = c.turns.into();
            v["cost"] = Value::Null;
            v["tier"] = Value::Null;
            v["keys"] = if c.turns > 0 { json!([key]) } else { json!([]) };
            v
        })
        .collect();
    Ok(
        json!({"ok":true,"generatedAt":now,"hours":num_json(hours),"bucketMs":width,"from":start,"to":end,
        "buckets":buckets,"countedSamples":turns,"offChartTokens":num_json(off),"offChartCost":null,"busiest":null,
        "totals":{"tokens":num_json(tokens),"turns":turns,"steps":turns,"cost":null}}),
    )
}

pub(crate) fn run(input: &Value, db: &Connection) -> Result<Value> {
    if input["canReadUsage"] != true {
        return Ok(json!({"ok":false,"error":"permission_denied"}));
    }
    let Some(key) = input["key"].as_str() else {
        return Ok(json!({"ok":false,"error":"invalid_key"}));
    };
    let now = safe_seq_i64(input.get("now"))
        .filter(|n| *n >= 0)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    match input["op"].as_str() {
        Some("usageSeries") => return series(input, db, key, now),
        Some("usageRecent") => {
            let limit = bounded(input.get("limit"), 50., 1., 500.) as i64;
            return Ok(json!({"ok":true,"entries":details(db,key,limit,true)?}));
        }
        Some("usageSummary" | "usageTurns") => (),
        _ => return Ok(json!({"ok":false,"error":"invalid_operation"})),
    }
    let (counts, first, last) = db.query_row(
        "SELECT count(*),total(miss),total(hit),total(written),total(output),total(reasoning),
        min(at_ms),max(at_ms) FROM usage_turn_v1 WHERE scope=?",
        [key],
        |r| {
            Ok((
                Counts::read(r)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        },
    )?;
    let mut stmt=db.prepare("SELECT DISTINCT model FROM usage_turn_v1 WHERE scope=? AND model IS NOT NULL ORDER BY model")?;
    let models = stmt
        .query_map([key], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>>>()?;
    let mut totals = json!({"buckets":counts.buckets(),"totalTokens":num_json(counts.tokens()),
        "inputTokens":num_json(counts.input()),"cacheHitRate":if counts.input()>0. {counts.hit/counts.input()} else {0.},
        "turns":counts.turns,"steps":counts.turns,"cost":null});
    let mut view = totals.clone();
    view["key"] = key.into();
    view["firstAt"] = first.into();
    view["lastAt"] = last.into();
    view["models"] = models.into();
    if input["op"] == "usageTurns" {
        if counts.turns == 0 {
            return Ok(json!({"ok":false,"error":"not_found"}));
        }
        let limit = bounded(
            input.get("limit").or_else(|| input.get("turnLimit")),
            200.,
            1.,
            1000.,
        ) as i64;
        view["ok"] = true.into();
        view["generatedAt"] = now.into();
        view["turnLimit"] = limit.into();
        view["turns"] = Value::Array(details(db, key, limit, false)?);
        return Ok(view);
    }
    let conversations = if counts.turns > 0 { vec![view] } else { vec![] };
    totals["conversations"] = conversations.len().into();
    Ok(json!({"ok":true,"generatedAt":now,"totals":totals,"conversations":conversations}))
}
