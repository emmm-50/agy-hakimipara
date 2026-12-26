use super::text;
use hakimi_bm25::{
    fusion::{fuse_rrf_and_mmr, memory_decay, Candidate},
    rank_by_bm25,
    semantic::cosine_similarity,
    tokenize_multilingual, Options,
};
use rusqlite::{Connection, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn transient(s: &str) -> bool {
    ![
        "经常",
        "每天",
        "总是",
        "习惯",
        "一直",
        "喜欢",
        "讨厌",
        "老家",
        "生日",
        "工作是",
        "职业",
        "住址",
    ]
    .iter()
    .any(|w| s.contains(*w))
        && [
            "刚吃完",
            "刚吃过",
            "正在吃",
            "准备吃",
            "饿了",
            "好饿",
            "困了",
            "好困",
            "刚醒",
            "刚起床",
            "准备睡",
            "要睡了",
            "去睡觉",
            "在上班",
            "在摸鱼",
            "去洗澡",
            "刚洗完澡",
            "刚到家",
            "在路上",
            "在回家",
            "发烧了",
            "感冒中",
            "刚下班",
            "刚下课",
            "刚才在",
            "刚刚在",
        ]
        .iter()
        .any(|w| s.contains(*w))
}

use crate::memory_care::vector;

struct Fact {
    row: Value,
    decay: f64,
    own: bool,
    lexical: bool,
    embedding: Option<Vec<f64>>,
}

impl Fact {
    fn content(&self) -> &str {
        text(&self.row["content"])
    }
    fn updated(&self) -> i64 {
        self.row["updated_at"].as_i64().unwrap_or_default()
    }
    fn importance(&self) -> i64 {
        self.row["importance"].as_i64().unwrap_or_default()
    }
}

fn fuse(rows: &[Fact], channels: &[(&[usize], f64)], limit: usize) -> Vec<usize> {
    let mut keys = Vec::new();
    let mut positions = HashMap::new();
    let mut items: Vec<Candidate> = Vec::new();
    for &(channel, weight) in channels {
        for (rank, &i) in channel.iter().enumerate() {
            let pos = *positions.entry(i).or_insert_with(|| {
                keys.push(i);
                items.push(Candidate {
                    text: rows[i].content().to_owned(),
                    decay: rows[i].decay,
                    ranks: vec![],
                });
                items.len() - 1
            });
            items[pos].ranks.push((rank as u32, weight));
        }
    }
    fuse_rrf_and_mmr(&items, limit, 60., 0.72)
        .into_iter()
        .map(|i| keys[i])
        .collect()
}

fn ranked(rows: &[Fact], query: &str, limit: usize, opts: &Value) -> Vec<usize> {
    let local = opts["localVector"] == true && !query.is_empty();
    let lexical: Vec<_> = (0..rows.len()).filter(|&i| rows[i].lexical).collect();
    let docs: Vec<_> = lexical.iter().map(|&i| rows[i].content()).collect();
    let hits: Vec<_> = rank_by_bm25(&docs, query, Options::default())
        .iter()
        .map(|h| lexical[h.index])
        .collect();
    let mut recent: Vec<_> = lexical
        .into_iter()
        .filter(|i| rows[*i].own || hits.contains(i))
        .collect();
    recent.sort_by_key(|&i| std::cmp::Reverse((rows[i].importance(), rows[i].updated())));
    let recent_weight = if hits.is_empty() { 1. } else { 0.65 };
    let list = fuse(
        rows,
        &[(&hits, 1.85), (&recent, recent_weight)],
        if local {
            (limit * 3).clamp(12, 20)
        } else {
            limit
        },
    );
    if !local {
        return list;
    }
    let q = vector(query);
    let mut scores = vec![0.; rows.len()];
    let mut pool = list.clone();
    for (i, r) in rows.iter().enumerate() {
        if !r.own && !hits.contains(&i) {
            continue;
        }
        scores[i] = match &r.embedding {
            Some(v) => cosine_similarity(&q, v),
            None => cosine_similarity(&q, &vector(r.content())),
        };
        if scores[i] > 0.05 && !pool.contains(&i) {
            pool.push(i);
        }
    }
    let mut by_vec: Vec<_> = pool.iter().copied().filter(|&i| scores[i] > 0.05).collect();
    by_vec.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let mut pinned: Vec<_> = pool
        .into_iter()
        .filter(|&i| rows[i].importance() >= 5)
        .collect();
    pinned.sort_by_key(|&i| std::cmp::Reverse(rows[i].updated()));
    let vw = opts["vectorWeight"]
        .as_f64()
        .filter(|w| *w != 0.)
        .unwrap_or(0.35)
        .clamp(0.05, 0.85);
    fuse(
        rows,
        &[
            (&list, (1. - vw) * 2.2),
            (&by_vec, vw * 2.2),
            (&pinned, 0.5),
        ],
        limit,
    )
}

pub(super) fn recall(
    db: &Connection,
    input: &Value,
    query: &str,
    owner: &str,
    limit: usize,
    opts: &Value,
) -> Result<Vec<Value>> {
    let scope = text(&input["key"]);
    let private = scope.starts_with("private:");
    let owner = if private { "" } else { owner };
    let now = input["now"].as_f64().unwrap_or_default();
    let mut words = Vec::new();
    for word in tokenize_multilingual(query) {
        if word.encode_utf16().count() >= 2 && !words.contains(&word) {
            words.push(word);
        }
        if words.len() == 6 {
            break;
        }
    }
    // Literal substring matching also finds old CJK phrases without an FTS5
    // tokenizer. Keep independent keyword and recent windows, in that order.
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let local = opts["localVector"] == true && !query.is_empty();
    let payload = if local && db.table_exists(None, "session_vectors_v1")? {
        "(SELECT payload FROM session_vectors_v1 v WHERE v.id=session_facts_v1.id AND v.scope=?1 AND length(v.payload)=2048)"
    } else {
        "NULL"
    };
    for keyword in [true, false] {
        if keyword && words.is_empty() {
            continue;
        }
        let condition = if keyword {
            words
                .iter()
                .enumerate()
                .map(|(i, _)| format!("instr(lower(content),?{})>0", i + 2))
                .collect::<Vec<_>>()
                .join(" OR ")
        } else {
            "?2='' OR owner_uid='' OR owner_uid=?2".to_owned()
        };
        let count = if !keyword && local { 150 } else { 60 };
        let mut stmt = db.prepare(&format!(
            "SELECT id,owner_uid,kind,category,content,importance,hits,created_at,updated_at,{payload}
            FROM session_facts_v1 WHERE scope=?1 AND archived=0 AND ({condition})
            ORDER BY importance DESC,updated_at DESC LIMIT {count}"
        ))?;
        stmt.raw_bind_parameter(1, scope)?;
        if keyword {
            for (i, w) in words.iter().enumerate() {
                stmt.raw_bind_parameter(i + 2, w)?;
            }
        } else {
            stmt.raw_bind_parameter(2, owner)?;
        }
        let mut cursor = stmt.raw_query();
        let mut index = 0;
        while let Some(r) = cursor.next()? {
            index += 1;
            let id: i64 = r.get(0)?;
            if !seen.insert(id) {
                continue;
            }
            let updated: i64 = r.get(8)?;
            let importance: i64 = r.get(5)?;
            let content: String = r.get(4)?;
            let decay = if importance >= 5 {
                1.
            } else {
                memory_decay(
                    (updated > 0).then_some(now - updated as f64),
                    transient(&content),
                )
            };
            if decay <= 0. {
                continue;
            }
            let user: String = r.get(1)?;
            let own = owner.is_empty() || user.is_empty() || owner == user;
            let row = json!({"id":id,"scope":scope,"owner_uid":user,"kind":r.get::<_,String>(2)?,"category":r.get::<_,String>(3)?,
                "content":content,"importance":importance,"hits":r.get::<_,i64>(6)?,"created_at":r.get::<_,i64>(7)?,
                "updated_at":updated,"archived":0,"visibility":if private{"dm"}else{"public"}});
            rows.push(Fact {
                row,
                decay,
                own,
                lexical: index <= 60,
                embedding: r
                    .get::<_, Option<Vec<u8>>>(9)?
                    .and_then(crate::memory_care::cached_vector),
            });
        }
    }
    Ok(ranked(&rows, query, limit, opts)
        .into_iter()
        .map(|i| rows[i].row.take())
        .collect())
}
