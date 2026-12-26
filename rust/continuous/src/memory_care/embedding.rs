use super::*;
use hakimi_bm25::semantic::local_features;

pub(crate) fn vector(s: &str) -> Vec<f64> {
    let mut v = local_features(
        &s.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        256,
    );
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0. {
        for x in &mut v {
            *x = (*x / norm * 1e6).round() / 1e6;
        }
    }
    v
}

pub(crate) fn cached_vector(payload: Vec<u8>) -> Option<Vec<f64>> {
    let values = payload
        .chunks_exact(8)
        .map(|v| f64::from_le_bytes(v.try_into().unwrap()))
        .collect::<Vec<_>>();
    (values.len() == 256 && values.iter().all(|v| v.is_finite())).then_some(values)
}
pub(crate) fn put(db: &Connection, key: &str, id: i64, values: &[f64]) -> Result<()> {
    let payload: Vec<u8> = values.iter().flat_map(|n| n.to_le_bytes()).collect();
    db.prepare("INSERT OR REPLACE INTO session_vectors_v1(id,scope,payload) VALUES(?,?,?)")?
        .execute(params![id, key, payload])?;
    Ok(())
}
fn stats(db: &Connection, key: &str) -> Result<Value> {
    let (total,embedded)=db.query_row("SELECT count(*),count(v.id) FROM session_facts_v1 f LEFT JOIN session_vectors_v1 v ON v.id=f.id AND v.scope=f.scope WHERE f.scope=? AND f.archived=0",[key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;
    let models = if embedded > 0 {
        json!([{"model":"local-hash-256d","dim":256}])
    } else {
        json!([])
    };
    Ok(
        json!({"totalFacts":total,"embeddedFacts":embedded,"missingFacts":total-embedded,"models":models}),
    )
}
pub(super) fn status(db: &Connection, key: &str) -> Result<Value> {
    Ok(
        json!({"ok":true,"config":{"backend":"rule","embeddingBackend":"local-hash","embeddingModel":"local-hash-256d","externalModel":false},"embeddingStats":stats(db,key)?}),
    )
}
pub(super) fn sync(db: &Connection, key: &str, args: &Value) -> Result<Value> {
    let limit = crate::facts::bounded(&args["limit"], 60, 1, 200);
    let mut stmt=db.prepare("SELECT f.id,f.content FROM session_facts_v1 f LEFT JOIN session_vectors_v1 v ON v.id=f.id AND v.scope=f.scope WHERE f.scope=? AND f.archived=0 AND v.id IS NULL ORDER BY f.importance DESC,f.updated_at DESC,f.id LIMIT ?")?;
    let rows = stmt
        .query_map(params![key, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>>>()?;
    for (id, content) in &rows {
        put(db, key, *id, &vector(content))?
    }
    Ok(
        json!({"ok":true,"processed":rows.len(),"embedded":rows.len(),"failed":0,"embeddingStats":stats(db,key)?}),
    )
}
