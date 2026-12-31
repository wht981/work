use anyhow::Result;
use handoff::api::coordination::BotMemory;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
pub struct MemRow {
    pub mem: BotMemory,
    pub expires_ms: i64,
    pub deleted: bool,
    pub source_revoked: bool,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn mem_from_row(r: &rusqlite::Row) -> rusqlite::Result<MemRow> {
    Ok(MemRow {
        mem: BotMemory {
            id: r.get(0)?,
            bot_id: r.get(1)?,
            source_ref: r.get(2)?,
            scope_ref: r.get(3)?,
            content_ref: r.get(4)?,
            expires_at: r.get(5)?,
            revision: r.get(6)?,
        },
        expires_ms: r.get(7)?,
        deleted: r.get::<_, i64>(8)? != 0,
        source_revoked: r.get::<_, i64>(9)? != 0,
        updated_ms: r.get(10)?,
        updated_seq: r.get(11)?,
    })
}

const MEM_COLS: &str = "id,bot_id,source_ref,scope_ref,content_ref,expires_at,revision,expires_at_ms,deleted,source_revoked,updated_ms,updated_seq";

pub fn memory(db: &Connection, id: &str) -> Result<Option<MemRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {MEM_COLS} FROM coordination_memory WHERE id=?1"),
            [id],
            mem_from_row,
        )
        .optional()?)
}

pub fn memories_all(db: &Connection) -> Result<Vec<MemRow>> {
    let mut st = db.prepare(&format!("SELECT {MEM_COLS} FROM coordination_memory"))?;
    let mapped = st.query_map([], mem_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn memories_for_bot(db: &Connection, bot_id: &str) -> Result<Vec<MemRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {MEM_COLS} FROM coordination_memory WHERE bot_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], mem_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn memory_insert(db: &Connection, row: &MemRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_memory(id,bot_id,source_ref,scope_ref,content_ref,expires_at,expires_at_ms,revision,deleted,source_revoked,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![
            row.mem.id,
            row.mem.bot_id,
            row.mem.source_ref,
            row.mem.scope_ref,
            row.mem.content_ref,
            row.mem.expires_at,
            row.expires_ms,
            row.mem.revision,
            i64::from(row.deleted),
            i64::from(row.source_revoked),
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn memory_update(db: &Connection, row: &MemRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_memory SET source_ref=?2,scope_ref=?3,content_ref=?4,expires_at=?5,expires_at_ms=?6,revision=?7,deleted=?8,source_revoked=?9,updated_at=?10,updated_ms=?11,updated_seq=?12 WHERE id=?1",
        params![
            row.mem.id,
            row.mem.source_ref,
            row.mem.scope_ref,
            row.mem.content_ref,
            row.mem.expires_at,
            row.expires_ms,
            row.mem.revision,
            i64::from(row.deleted),
            i64::from(row.source_revoked),
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn cache_clear_for_bot(db: &Connection, bot_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_memory_cache WHERE memory_id IN (SELECT id FROM coordination_memory WHERE bot_id=?1)",
        [bot_id],
    )?;
    Ok(())
}

pub fn cache_clear(db: &Connection, memory_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_memory_cache WHERE memory_id=?1",
        [memory_id],
    )?;
    Ok(())
}

pub fn cache_put(db: &Connection, memory: &BotMemory, derived_at: &str) -> Result<()> {
    // An indirect reference requires a fresh lookup. Never duplicate the
    // source content handle into an index with no identity or expiry column.
    let reference = format!("{}@{}", memory.id, memory.revision);
    db.execute(
        "INSERT INTO coordination_memory_cache(memory_id,content_ref,derived_at) VALUES(?1,?2,?3) \
         ON CONFLICT(memory_id) DO UPDATE SET content_ref=excluded.content_ref,derived_at=excluded.derived_at",
        params![memory.id, reference, derived_at],
    )?;
    Ok(())
}

pub fn cache_count(db: &Connection, bot_id: Option<&str>) -> Result<i64> {
    match bot_id {
        Some(b) => Ok(db.query_row(
            "SELECT COUNT(*) FROM coordination_memory_cache WHERE memory_id IN (SELECT id FROM coordination_memory WHERE bot_id=?1)",
            [b],
            |r| r.get(0),
        )?),
        None => Ok(db.query_row("SELECT COUNT(*) FROM coordination_memory_cache", [], |r| {
            r.get(0)
        })?),
    }
}

pub fn mark_source_revoked(db: &Connection, source_ref: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_meta(key,value) VALUES(?1,1) ON CONFLICT(key) DO UPDATE SET value=1",
        [format!("revoked-source:{source_ref}")],
    )?;
    Ok(())
}

pub fn is_source_revoked(db: &Connection, source_ref: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT value FROM coordination_meta WHERE key=?1",
            [format!("revoked-source:{source_ref}")],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or(0)
        == 1)
}

// As with the source tombstone, only a revision is stored in coordination_meta.
// A structured key keeps account/profile separators unambiguous. Missing pins
// (including legacy rows) are never inferred from the current reader.
fn binding_key(id: &str, actor: &crate::coordination::ActorContext) -> Result<String> {
    let key = serde_json::to_string(&(
        id,
        &actor.user_id,
        &actor.actor_kind,
        &actor.source_id,
        &actor.account_id,
        &actor.profile_id,
    ))?;
    Ok(format!("memory-source:{key}"))
}

pub fn bind_source(
    db: &Connection,
    id: &str,
    actor: &crate::coordination::ActorContext,
    revision: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_meta(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![binding_key(id, actor)?, revision],
    )?;
    Ok(())
}

pub fn bound_source(
    db: &Connection,
    id: &str,
    actor: &crate::coordination::ActorContext,
) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT value FROM coordination_meta WHERE key=?1",
            [binding_key(id, actor)?],
            |r| r.get(0),
        )
        .optional()?)
}
