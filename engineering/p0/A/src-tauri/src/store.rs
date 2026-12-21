use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    draft: String,
    revision: i64,
}

pub fn open(file: &Path) -> rusqlite::Result<Connection> {
    let mut db = Connection::open(file)?;
    db.busy_timeout(Duration::ZERO)?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match version {
        0 => {
            let tx = db.transaction()?;
            if tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get::<_, bool>(0)
            })? {
                return Err(rusqlite::Error::InvalidQuery);
            }
            tx.execute_batch(include_str!("../../src/schema.sql"))?;
            tx.commit()?;
        }
        1 => (),
        _ => return Err(rusqlite::Error::InvalidQuery),
    }
    Ok(db)
}

pub fn read(db: &Connection) -> rusqlite::Result<Value> {
    db.query_row(
        "SELECT title, version, draft, revision FROM delivery WHERE id=1",
        [],
        |r| {
            Ok(json!({"value": {
                "title": r.get::<_, String>(0)?, "version": r.get::<_, String>(1)?,
                "draft": r.get::<_, String>(2)?, "revision": r.get::<_, i64>(3)?
            }}))
        },
    )
}

pub fn save(db: &Connection, input: Value) -> rusqlite::Result<Value> {
    // Serde also decodes structs from positional arrays. IPC accepts named fields only.
    if !input.is_object() {
        return Ok(json!({"error": "invalid"}));
    }
    let Ok(c) = serde_json::from_value::<Change>(input) else {
        return Ok(json!({"error": "invalid"}));
    };
    if c.draft.encode_utf16().count() > 4096
        || c.draft.contains('\0')
        || !(0..=9007199254740991).contains(&c.revision)
    {
        return Ok(json!({"error": "invalid"}));
    }
    let updated = db.query_row(
        "UPDATE delivery SET draft=?1, revision=revision+1 WHERE id=1 AND revision=?2 RETURNING revision",
        (&c.draft, c.revision), |r| r.get::<_, i64>(0)
    ).optional()?;
    Ok(match updated {
        Some(revision) => json!({"value": revision}),
        None => json!({"error": "stale"}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_request_and_replay() {
        let db = open(Path::new(":memory:")).unwrap();
        for input in [
            Value::Null,
            json!(["array", 0]),
            json!({"draft": "a\0b", "revision": 0}),
            json!({"draft": "🍎".repeat(2049), "revision": 0}),
            json!({"draft":"x", "revision":0, "title":"overwrite"}),
            json!({"draft":"x", "revision":-1}),
        ] {
            assert_eq!(save(&db, input).unwrap(), json!({"error":"invalid"}));
        }
        let change = json!({"draft": "🍎".repeat(2048), "revision":0});
        assert_eq!(save(&db, change.clone()).unwrap(), json!({"value":1}));
        assert_eq!(save(&db, change).unwrap(), json!({"error":"stale"}));
        assert_eq!(read(&db).unwrap()["value"]["revision"], 1);
    }
}
