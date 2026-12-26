use super::*;

pub(super) fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS lexicon_v1(
 id TEXT PRIMARY KEY NOT NULL DEFAULT (lower(hex(randomblob(12)))),
 scope TEXT NOT NULL,style INTEGER NOT NULL,term TEXT NOT NULL,status TEXT NOT NULL,
 freq INTEGER NOT NULL,stamp INTEGER NOT NULL,body TEXT NOT NULL,UNIQUE(scope,style,term));
 CREATE INDEX IF NOT EXISTS lexicon_status_v1 ON lexicon_v1(scope,style,status,freq DESC,stamp DESC);
 CREATE TABLE IF NOT EXISTS lexicon_state_v1(
 scope TEXT NOT NULL,style INTEGER NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
 PRIMARY KEY(scope,style,key)) WITHOUT ROWID;")
}
pub(super) fn parse(body: String) -> Result<Value> {
    serde_json::from_str(&body).map_err(|_| rusqlite::Error::InvalidQuery)
}
pub(super) fn get(db: &Connection, scope: &str, style: bool, key: &str) -> Result<Value> {
    db.query_row(
        "SELECT value FROM lexicon_state_v1 WHERE scope=?1 AND style=?2 AND key=?3",
        params![scope, style, key],
        |r| parse(r.get(0)?),
    )
    .optional()
    .map(|v| v.unwrap_or_default())
}
pub(super) fn set(
    db: &Connection,
    scope: &str,
    style: bool,
    key: &str,
    value: &Value,
) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO lexicon_state_v1 VALUES(?1,?2,?3,?4)",
        params![scope, style, key, value.to_string()],
    )?;
    Ok(())
}
pub(super) fn term(row: &Value, style: bool) -> String {
    if style {
        format!("{}\n{}", text(&row["situation"]), text(&row["expression"])).to_lowercase()
    } else {
        text(&row["content"]).to_owned()
    }
}
fn decode(row: &rusqlite::Row<'_>) -> Result<Value> {
    let mut value = parse(row.get(1)?)?;
    if !value.is_object() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    value["id"] = row.get::<_, String>(0)?.into();
    Ok(value)
}
pub(super) fn one(db: &Connection, scope: &str, style: bool, id: &str) -> Result<Option<Value>> {
    db.query_row(
        "SELECT id,body FROM lexicon_v1 WHERE scope=?1 AND style=?2 AND id=?3",
        params![scope, style, id],
        decode,
    )
    .optional()
}
pub(super) fn existing(
    db: &Connection,
    scope: &str,
    style: bool,
    row: &Value,
) -> Result<Option<Value>> {
    db.query_row(
        "SELECT id,body FROM lexicon_v1 WHERE scope=?1 AND style=?2 AND term=?3",
        params![scope, style, term(row, style)],
        decode,
    )
    .optional()
}
pub(super) fn save(db: &Connection, style: bool, row: &mut Value) -> Result<()> {
    let id = text(&row["id"]);
    let scope = text(&row["scope"]);
    let term = term(row, style);
    let status = text(&row["status"]);
    let count = row["count"].as_i64().unwrap_or_default();
    let stamp = row["updatedAt"].as_i64().unwrap_or_default();
    let body = row.to_string();
    if id.is_empty() {
        let new_id: String = db.query_row(
            "INSERT INTO lexicon_v1(scope,style,term,status,freq,stamp,body)
 VALUES(?1,?2,?3,?4,?5,?6,?7) RETURNING id",
            params![scope, style, term, status, count, stamp, body],
            |r| r.get(0),
        )?;
        row["id"] = new_id.into();
    } else {
        db.execute("UPDATE lexicon_v1 SET term=?3,status=?4,freq=?5,stamp=?6,body=?7 WHERE scope=?1 AND style=?2 AND id=?8",params![scope,style,term,status,count,stamp,body,id])?;
    }
    Ok(())
}
pub(super) fn list(
    db: &Connection,
    scope: &str,
    style: bool,
    status: &str,
    global: bool,
    limit: usize,
) -> Result<Vec<Value>> {
    let mut stmt=db.prepare("SELECT id,body FROM lexicon_v1 WHERE (scope=?1 OR (?2 AND scope='global')) AND style=?3 AND (?4='' OR status=?4) ORDER BY freq DESC,stamp DESC,id LIMIT ?5")?;
    let rows = stmt.query_map(params![scope, global, style, status, limit as i64], decode)?;
    rows.collect()
}
pub(super) fn count(db: &Connection, scope: &str, style: bool) -> Result<usize> {
    db.query_row(
        "SELECT count(*) FROM lexicon_v1 WHERE scope=?1 AND style=?2",
        params![scope, style],
        |r| Ok(r.get::<_, i64>(0)? as usize),
    )
}
pub(super) fn remove(db: &Connection, scope: &str, style: bool, id: &str) -> Result<usize> {
    db.execute(
        "DELETE FROM lexicon_v1 WHERE scope=?1 AND style=?2 AND id=?3",
        params![scope, style, id],
    )
}
