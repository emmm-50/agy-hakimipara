//! Frozen data exported from src/model-prices.js. This is a local estimate,
//! not provider billing. Unknown models never use a fallback tariff.
use super::*;
use chrono::{Datelike, Timelike};
use std::sync::LazyLock;

static TABLES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("prices.json")).unwrap());

fn effort(s: &str) -> bool {
    matches!(
        s,
        "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "tiered" | "thinking"
    )
}

fn normalize(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let mut s = lower.as_str();
    if let Some(inner) = s.strip_suffix([')', ']', '）', '】']) {
        if let Some((name, tier)) = inner.rsplit_once(['(', '[', '（', '【']) {
            if effort(tier.trim()) {
                s = name.trim_end();
            }
        }
    }
    while let Some((name, suffix)) = s.rsplit_once('-') {
        if !effort(suffix) {
            break;
        }
        s = name;
    }
    let key = s.split_whitespace().collect::<Vec<_>>().join("-");
    match key.as_str() {
        "gemini-pro-orchestrator-neon" | "orchestrator-neon" => "gemini-4-neon",
        "gemini-pro-orchestrator-argon" | "orchestrator-argon" => "gemini-4-argon",
        "gemini-pro-orchestrator-hydrogen" | "orchestrator-hydrogen" => "gemini-4-hydrogen",
        "gemini-pro-orchestrator"
        | "gemini-pro-orchestrator-carbon"
        | "orchestrator-carbon"
        | "pro" => "gemini-4-carbon",
        "flash" => "gemini-3.8-flash",
        "flash_lite" | "flash-lite" => "gemini-3.5-flash-lite",
        _ => return key,
    }
    .to_owned()
}

pub(super) fn lookup(raw: &str) -> Option<(&'static str, &'static str, &'static Value)> {
    if raw.len() > 128 {
        return None;
    }
    let key = normalize(raw);
    for currency in ["USD", "CNY"] {
        if let Some((model, row)) = TABLES[currency]["models"].as_object()?.get_key_value(&key) {
            return Some((currency, model.as_str(), &row["off"]));
        }
    }
    None
}

// Shared with the prompt savings panel, which reports USD only.
pub(crate) fn rates(model: &str) -> Option<(&'static str, f64, f64, f64)> {
    let ("USD", key, r) = lookup(model)? else {
        return None;
    };
    Some((
        key,
        r["cacheHit"].as_f64()?,
        r["cacheMiss"].as_f64()?,
        r["output"].as_f64()?,
    ))
}

pub(super) fn peak(currency: &str, at: i64) -> bool {
    if currency != "CNY" {
        return false;
    }
    let Some(dt) = chrono::DateTime::from_timestamp_millis(at.saturating_add(28_800_000)) else {
        return false;
    };
    let table = &TABLES[currency];
    let day = dt.weekday().number_from_monday();
    table["peakWeekdays"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == &day)
        && table["peakWindows"].as_array().unwrap().iter().any(|w| {
            let hour = dt.hour() as u64;
            w[0].as_u64().unwrap() <= hour && hour < w[1].as_u64().unwrap()
        })
        && !table["holidays"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(&dt.date_naive().to_string()))
}

pub(super) fn catalog(out: &mut Value, currency: &str, at: i64) {
    let mut table = TABLES[currency].clone();
    let peak = peak(currency, at);
    let fallback = table["fallbackModel"].as_str().unwrap();
    let row = &table["models"][fallback];
    let mut tier = json!({"tier":if peak{"peak"}else{"off"},"tierLabel":if currency=="USD"{"统一价"}else if peak{"高峰时段"}else{"空闲时段"},
        "model":fallback,"label":row["label"],"unit":table["unit"],"currency":currency,"symbol":table["symbol"],"estimated":false});
    for field in ["cacheHit", "cacheMiss", "cacheWrite", "output"] {
        tier[field] = (row["off"][field].as_f64().unwrap()
            * if peak {
                table["peakMultiplier"].as_f64().unwrap()
            } else {
                1.
            })
        .into();
    }
    table["holidayCount"] = table["holidays"].as_array().unwrap().len().into();
    table.as_object_mut().unwrap().remove("holidays");
    out["priceVersion"] = table["version"].clone();
    out["priceTable"] = table;
    out["nowTier"] = tier;
}

#[derive(Default, Clone)]
pub(super) struct Money {
    // USD and CNY are kept separate even if one of the amounts is zero.
    values: std::collections::BTreeMap<String, [f64; 2]>,
    unknown: i64,
}

impl Money {
    pub fn add(&mut self, c: &Counts, model: Option<&str>, at: i64) {
        let Some((cur, _, r)) = model.and_then(lookup) else {
            self.unknown += c.turns;
            return;
        };
        let peak = peak(cur, at);
        let factor = if peak {
            TABLES[cur]["peakMultiplier"].as_f64().unwrap()
        } else {
            1.
        };
        let unit = TABLES[cur]["unit"].as_f64().unwrap();
        let charge = |key: &str, n: f64| n / unit * (r[key].as_f64().unwrap() * factor);
        let total = charge("cacheHit", c.hit)
            + charge("cacheMiss", c.miss)
            + charge("cacheWrite", c.written)
            + charge("output", c.output);
        self.values.entry(cur.to_owned()).or_default()[peak as usize] += total;
    }
    pub fn currency(&self) -> Option<&str> {
        (self.values.len() == 1).then(|| self.values.keys().next().unwrap().as_str())
    }
    pub fn merge(&mut self, other: &Money) {
        self.unknown += other.unknown;
        for (currency, values) in &other.values {
            let row = self.values.entry(currency.clone()).or_default();
            row[0] += values[0];
            row[1] += values[1];
        }
    }
    pub fn read(v: &Value) -> Self {
        let mut out = Self {
            unknown: v["unpricedTurns"].as_i64().unwrap_or_default(),
            ..Self::default()
        };
        for cur in ["USD", "CNY"] {
            let row = &v["byCurrency"][cur];
            if let (Some(off), Some(peak)) = (row["off"].as_f64(), row["peak"].as_f64()) {
                out.values.insert(cur.into(), [off, peak]);
            }
        }
        out
    }
    pub fn write(&self, v: &mut Value) {
        let mut currencies = json!({});
        for (currency, [off, peak]) in &self.values {
            currencies[currency] = json!({"off":off,"peak":peak,"cost":off+peak});
        }
        let cur = self.currency();
        v["currency"] = cur.into();
        v["symbol"] = cur.map(|c| TABLES[c]["symbol"].clone()).unwrap_or_default();
        v["estimated"] = (!self.values.is_empty()).into();
        v["unpricedTurns"] = self.unknown.into();
        v["byCurrency"] = currencies;
        let [off, peak] = self.values.values().next().copied().unwrap_or_default();
        let complete = self.unknown == 0 && self.values.len() <= 1;
        v["cost"] = complete.then_some(off + peak).into();
        v["byTier"] = if complete {
            json!({"off":off,"peak":peak})
        } else {
            Value::Null
        };
        v["tier"] = if !complete || cur.is_none() {
            Value::Null
        } else if off > 0. && peak > 0. {
            "mixed".into()
        } else if peak > 0. {
            "peak".into()
        } else {
            "off".into()
        };
    }
}
