//! The latest DSH projection already includes every sample at or below its
//! sequence. Keep covered turn detail and import only the unexplained residue.
use super::*;
use std::io::{BufRead, BufReader};
type Buckets = [i64; 5];
#[derive(Default)]
struct Session {
    key: Option<String>,
    ambiguous: bool,
    base: Option<Sample>,
    evicted: Option<Sample>,
    turns: BTreeMap<(i64, i64, i64), Sample>,
}
struct Sample {
    seq: i64,
    at: i64,
    model: Option<String>,
    buckets: Buckets,
    dropped: i64,
}
fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| text(v).parse().ok())
}
fn buckets(b: &Value) -> R<Buckets> {
    if !b.is_object() {
        return Err("legacy_invalid_usage".into());
    }
    let mut counts = [0; 5];
    for (i, keys) in [
        &["cacheMiss", "uncachedInputTokens", "inputTokens"][..],
        &["cacheHit", "cacheReadTokens"],
        &["cacheWrite", "cacheWriteTokens"],
        &["output", "outputTokens"],
        &["reasoning", "reasoningTokens"],
    ]
    .iter()
    .enumerate()
    {
        for &k in *keys {
            if b[k].is_null() {
                continue;
            }
            let n = int(&b[k])
                .filter(|n| (0..=9_007_199_254_740_991).contains(n))
                .ok_or("legacy_invalid_usage_count")?;
            if n > 0 {
                counts[i] = n;
                break;
            }
        }
    }
    Ok(counts)
}
fn load(file: File, stats: &mut Stats) -> R<BTreeMap<String, Session>> {
    let mut sessions = BTreeMap::<String, Session>::new();
    for line in BufReader::new(file).lines() {
        let line = line?;
        let raw = line.trim_start_matches('\u{feff}').trim();
        if raw.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(raw)?;
        let sid = required(&v, "sid")?;
        let hash = format!("{:x}", Sha256::digest(sid.as_bytes()));
        let session = sessions.entry(hash).or_default();
        let key = text(&v["key"]);
        if !key.is_empty() {
            if !scope(key) || session.key.as_ref().is_some_and(|s| s != key) {
                session.ambiguous = true;
            } else {
                session.key = Some(key.to_owned());
            }
        }
        let model = text(&v["model"]);
        let model = if crate::usage_records::rates(model).is_some() {
            Some(model.to_owned())
        } else {
            None
        };
        let mut sample = Sample {
            seq: int(&v["seq"]).unwrap_or(-1),
            at: int(&v["t"]).unwrap_or(0),
            model,
            buckets: buckets(&v["b"])?,
            dropped: int(&v["dropped"]).unwrap_or(0),
        };
        count(stats, "usageLines");
        match text(&v["k"]) {
            "base" => {
                if session.base.as_ref().is_none_or(|s| s.seq <= sample.seq) {
                    session.base = Some(sample)
                }
            }
            "evict" => {
                sample.seq = int(&v["maxSeq"]).unwrap_or(-1);
                if session
                    .evicted
                    .as_ref()
                    .is_none_or(|s| s.dropped < sample.dropped)
                {
                    session.evicted = Some(sample)
                }
            }
            "turn" => {
                let slot = (
                    int(&v["turn"]).ok_or("legacy_usage_turn")?,
                    int(&v["step"]).ok_or("legacy_usage_step")?,
                    int(&v["retry"]).unwrap_or(0),
                );
                if session
                    .turns
                    .get(&slot)
                    .is_none_or(|s| sample.seq < 0 || s.seq < sample.seq)
                {
                    session.turns.insert(slot, sample);
                }
            }
            _ => return Err("legacy_unknown_usage_type".into()),
        }
    }
    Ok(sessions)
}

pub(super) fn copy(file: File, db: &Connection, stats: &mut Stats) -> R {
    let mut rows = Vec::new();
    for (sid, mut session) in load(file, stats)? {
        let mut groups = BTreeMap::new();
        let mut covered = [0i64; 5];
        for sample in session.turns.values() {
            if session.base.as_ref().is_some_and(|b| sample.seq <= b.seq) {
                for (a, b) in covered.iter_mut().zip(sample.buckets) {
                    *a = a.saturating_add(b)
                }
            }
        }
        let inconsistent = session
            .base
            .as_ref()
            .is_some_and(|base| base.buckets.iter().zip(covered).any(|(b, c)| c > *b));
        for ((turn, step, retry), sample) in session.turns {
            if inconsistent && session.base.as_ref().is_some_and(|b| sample.seq <= b.seq) {
                archive(
                    db,
                    stats,
                    "usageCoveredByProjection",
                    &json!({"sessionHash":sid,"turn":turn,"step":step,"retry":retry,"buckets":sample.buckets,"at":sample.at,"model":sample.model}),
                )?;
                continue;
            }
            let group = groups
                .entry((turn, sample.model.clone()))
                .or_insert((0i64, [0i64; 5]));
            group.0 = group.0.max(sample.at);
            for (a, b) in group.1.iter_mut().zip(sample.buckets) {
                *a = a.checked_add(b).ok_or("legacy_usage_overflow")?;
            }
        }
        let key = session.key.filter(|_| !session.ambiguous);
        let mut push = |id: String, at: i64, model: Option<String>, buckets: Buckets| -> R {
            if buckets == [0; 5] {
                return Ok(());
            }
            let dedup = format!("legacy:{sid}:{id}");
            if let Some(scope) = key.as_ref() {
                rows.push((at, scope.clone(), dedup, model, buckets))
            } else {
                archive(
                    db,
                    stats,
                    "unassignedUsage",
                    &json!({"sample":dedup,"at":at,"model":model,"buckets":buckets}),
                )?
            }
            Ok(())
        };
        for ((turn, model), (at, buckets)) in groups {
            push(
                format!("turn:{turn}:{}", model.as_deref().unwrap_or("")),
                at,
                model,
                buckets,
            )?;
        }
        if let Some(evict) = session
            .evicted
            .filter(|e| e.seq < 0 || session.base.as_ref().is_none_or(|b| e.seq > b.seq))
        {
            push("evict".into(), evict.at, evict.model, evict.buckets)?;
        }
        if let Some(base) = session.base.as_mut() {
            if !inconsistent {
                for (n, c) in base.buckets.iter_mut().zip(covered) {
                    *n -= c
                }
            }
            push("base".into(), base.at, base.model.take(), base.buckets)?;
        }
    }
    rows.sort_by_key(|r| r.0);
    let mut ordinal = BTreeMap::new();
    let mut stmt=db.prepare("INSERT INTO usage_turn_v1(scope,dedup,ordinal,at_ms,model,miss,hit,written,output,reasoning) VALUES(?,?,?,?,?,?,?,?,?,?)")?;
    for (at, key, dedup, model, [miss, hit, write, out, reason]) in rows {
        let index = ordinal.entry(key.clone()).or_insert(0i64);
        *index += 1;
        stmt.execute(params![
            key, dedup, *index, at, model, miss, hit, write, out, reason
        ])?;
        count(stats, "usageRows");
        if dedup.ends_with(":base") || dedup.ends_with(":evict") {
            count(stats, "usageAggregateRows")
        }
    }
    Ok(())
}
