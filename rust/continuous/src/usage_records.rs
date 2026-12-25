mod price;
pub(crate) use price::rates;
// One normalized sample per economic turn, on the session owner's transaction.
// No provider IDs, prompt text or raw events are persisted.
use price::Money;
mod series;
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
    let model = usage["model"]
        .as_str()
        .filter(|s| price::lookup(s).is_some());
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
    fn add(&mut self, other: &Self) {
        self.turns += other.turns;
        self.miss += other.miss;
        self.hit += other.hit;
        self.written += other.written;
        self.output += other.output;
        self.reasoning += other.reasoning;
    }
    fn from_json(v: &Value, turns: i64) -> Self {
        let n = |k: &str| v[k].as_f64().unwrap_or_default();
        Self {
            turns,
            miss: n("cacheMiss"),
            hit: n("cacheHit"),
            written: n("cacheWrite"),
            output: n("output"),
            reasoning: n("reasoning"),
        }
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
        let mut bill=Money::default();
        bill.add(&c,v["model"].as_str(),at);
        bill.write(&mut v);
        if let (Some(chars),Some(tokens))=(r.get::<_,Option<i64>>(9)?,r.get::<_,Option<i64>>(10)?) {
            v["promptAudit"]=json!({"totalChars":chars,"totalTokens":tokens});
        }
        if recent {
            v["time"]=at.into();v["step"]=1.into();v["retry"]=0.into();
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

// Group by UTC hour as well as chart bin: all Beijing tariff boundaries
// are whole hours, even when a chart bin spans several tariff periods.
fn grouped(
    db: &Connection,
    key: &str,
    start: i64,
    end: i64,
    width: i64,
    mut visit: impl FnMut(i64, Counts, Money),
) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT count(*),total(miss),total(hit),total(written),total(output),total(reasoning),
        CASE WHEN at_ms>=?2 AND at_ms<?3 THEN (at_ms-?2)/?4 ELSE -1 END AS bucket,
        model,at_ms/3600000 AS hour FROM usage_turn_v1 WHERE scope=?1 GROUP BY bucket,model,hour",
    )?;
    let mut rows = stmt.query(params![key, start, end, width])?;
    while let Some(r) = rows.next()? {
        let c = Counts::read(r)?;
        let mut bill = Money::default();
        bill.add(
            &c,
            r.get::<_, Option<String>>(7)?.as_deref(),
            r.get::<_, i64>(8)? * 3_600_000,
        );
        visit(r.get(6)?, c, bill);
    }
    Ok(())
}

fn totals(c: &Counts, bill: &Money) -> Value {
    let mut out = json!({"buckets":c.buckets(),"totalTokens":num_json(c.tokens()),
        "inputTokens":num_json(c.input()),"cacheHitRate":if c.input()>0.{c.hit/c.input()}else{0.},
        "turns":c.turns,"steps":c.turns});
    bill.write(&mut out);
    let cost = out["cost"].as_f64();
    out["attributedCost"] = cost.into();
    out["unattributedCost"] = cost.map(|_| 0).into();
    for field in ["avgCostPerTurn", "avgCostPerStep"] {
        out[field] = cost.map(|v| v / (c.turns.max(1) as f64)).into();
    }
    out
}

fn summary(now: i64, mut conversations: Vec<Value>) -> Value {
    let mut counts = Counts::default();
    let mut bill = Money::default();
    for row in &conversations {
        counts.add(&Counts::from_json(
            &row["buckets"],
            row["turns"].as_i64().unwrap_or_default(),
        ));
        bill.merge(&Money::read(row));
    }
    conversations.sort_by(|a, b| {
        let cost = |row: &Value| {
            if bill.currency().is_some() {
                row["cost"].as_f64().unwrap_or(-1.)
            } else {
                0.
            }
        };
        cost(b)
            .total_cmp(&cost(a))
            .then_with(|| num(b.get("totalTokens")).total_cmp(&num(a.get("totalTokens"))))
    });
    let mut t = totals(&counts, &bill);
    t["conversations"] = conversations.len().into();
    let mut result = json!({"ok":true,"generatedAt":now,"totals":t,"conversations":conversations,
        "currency":t["currency"],"symbol":t["symbol"],"pricingSource":"repository_snapshot"});
    if let Some(currency) = bill.currency() {
        price::catalog(&mut result, currency, now);
    }
    result
}

pub(crate) fn empty(input: &Value) -> Value {
    let now = safe_seq_i64(input.get("now")).unwrap_or_default();
    match input["op"].as_str() {
        Some("usageSeries") => series::Chart::new(input, now).render(),
        Some("usageSummary") => summary(now, vec![]),
        Some("usageRecent") => json!({"ok":true,"entries":[]}),
        _ => json!({"ok":false,"error":"invalid_operation"}),
    }
}

pub(crate) fn aggregate(path: &str, rows: &[Value]) -> Value {
    let now = rows
        .first()
        .and_then(|v| v["generatedAt"].as_i64())
        .unwrap_or_default();
    let collect = |field: &str| {
        rows.iter()
            .flat_map(|r| r[field].as_array().into_iter().flatten())
            .cloned()
            .collect::<Vec<_>>()
    };
    match path {
        "/api/tokens/recent" => {
            let mut entries = collect("entries");
            entries.sort_by_key(|v| std::cmp::Reverse(v["time"].as_i64()));
            entries.truncate(500);
            json!({"ok":true,"entries":entries})
        }
        "/api/tokens/summary" => summary(now, collect("conversations")),
        "/api/tokens/series" => series::merge(rows),
        _ => json!({"ok":false,"error":"invalid_operation"}),
    }
}

pub(crate) fn run(input: &Value, db: &Connection) -> Result<Value> {
    if input["canReadUsage"] != true {
        return Ok(json!({"ok":false,"error":"permission_denied"}));
    }
    let Some(key) = input["key"].as_str() else {
        return Ok(json!({"ok":false,"error":"invalid_key"}));
    };
    let now = safe_seq_i64(input.get("now"))
        .filter(|v| *v >= 0)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    match input["op"].as_str() {
        Some("usageSeries") => return series::run(input, db, key, now),
        Some("usageRecent") => {
            let limit = bounded(input.get("limit"), 50., 1., 500.) as i64;
            return Ok(json!({"ok":true,"entries":details(db,key,limit,true)?}));
        }
        Some("usageSummary" | "usageTurns") => (),
        _ => return Ok(json!({"ok":false,"error":"invalid_operation"})),
    }
    let (mut counts, mut bill) = (Counts::default(), Money::default());
    grouped(db, key, 0, 0, 1, |_, c, m| {
        counts.add(&c);
        bill.merge(&m);
    })?;
    if counts.turns == 0 {
        return Ok(if input["op"] == "usageTurns" {
            json!({"ok":false,"error":"not_found"})
        } else {
            summary(now, vec![])
        });
    }
    let mut view = totals(&counts, &bill);
    let (first, last): (i64, i64) = db.query_row(
        "SELECT min(at_ms),max(at_ms) FROM usage_turn_v1 WHERE scope=?",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut stmt=db.prepare("SELECT DISTINCT model FROM usage_turn_v1 WHERE scope=? AND model IS NOT NULL ORDER BY model")?;
    let models = stmt
        .query_map([key], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>>>()?;
    view["key"] = key.into();
    view["firstAt"] = first.into();
    view["lastAt"] = last.into();
    view["models"] = models.into();
    if input["op"] == "usageTurns" {
        let limit = bounded(
            input.get("limit").or_else(|| input.get("turnLimit")),
            200.,
            1.,
            1000.,
        ) as i64;
        view["ok"] = true.into();
        view["generatedAt"] = now.into();
        view["turnLimit"] = limit.into();
        view["turns"] = details(db, key, limit, false)?.into();
        return Ok(view);
    }
    Ok(summary(now, vec![view]))
}
