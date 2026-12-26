use anyhow::Result;
use handoff::api::coordination::{Bot, BotConfig};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
pub struct BotRow {
    pub bot: Bot,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn bot_from_row(r: &rusqlite::Row) -> rusqlite::Result<BotRow> {
    Ok(BotRow {
        bot: Bot {
            id: r.get(0)?,
            owner_id: r.get(1)?,
            name: r.get(2)?,
            revision: r.get(3)?,
            config_version: r.get(4)?,
            state: r.get(5)?,
        },
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

pub fn bot(db: &Connection, id: &str) -> Result<Option<BotRow>> {
    Ok(db
        .query_row(
            "SELECT id,owner_id,name,revision,config_version,state,updated_ms,updated_seq \
             FROM coordination_bot WHERE id=?1",
            [id],
            bot_from_row,
        )
        .optional()?)
}

pub fn bots_all(db: &Connection) -> Result<Vec<BotRow>> {
    let mut st = db.prepare(
        "SELECT id,owner_id,name,revision,config_version,state,updated_ms,updated_seq FROM coordination_bot",
    )?;
    let mapped = st.query_map([], bot_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn bot_insert(db: &Connection, row: &BotRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_bot(id,owner_id,name,revision,config_version,state,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            row.bot.id,
            row.bot.owner_id,
            row.bot.name,
            row.bot.revision,
            row.bot.config_version,
            row.bot.state,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn bot_update(db: &Connection, row: &BotRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_bot SET name=?2,revision=?3,config_version=?4,state=?5,updated_at=?6,updated_ms=?7,updated_seq=?8 WHERE id=?1",
        params![
            row.bot.id,
            row.bot.name,
            row.bot.revision,
            row.bot.config_version,
            row.bot.state,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn config_insert(db: &Connection, cfg: &BotConfig, created_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_bot_config(bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            cfg.bot_id,
            cfg.version,
            cfg.duty,
            serde_json::to_string(&cfg.skill_refs)?,
            serde_json::to_string(&cfg.tools)?,
            cfg.harness_id,
            cfg.model_ref,
            created_at
        ],
    )?;
    Ok(())
}

fn config_from_row(r: &rusqlite::Row) -> rusqlite::Result<(BotConfig, String)> {
    let skills: String = r.get(3)?;
    let tools: String = r.get(4)?;
    Ok((
        BotConfig {
            bot_id: r.get(0)?,
            version: r.get(1)?,
            duty: r.get(2)?,
            skill_refs: serde_json::from_str(&skills).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            tools: serde_json::from_str(&tools).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            harness_id: r.get(5)?,
            model_ref: r.get(6)?,
        },
        r.get(7)?,
    ))
}

pub fn config(db: &Connection, bot_id: &str, version: i64) -> Result<Option<BotConfig>> {
    Ok(db
        .query_row(
            "SELECT bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at \
             FROM coordination_bot_config WHERE bot_id=?1 AND version=?2",
            params![bot_id, version],
            config_from_row,
        )
        .optional()?
        .map(|(c, _)| c))
}

pub fn config_history(db: &Connection, bot_id: &str) -> Result<Vec<BotConfig>> {
    let mut st = db.prepare(
        "SELECT bot_id,version,duty,skill_refs,tools,harness_id,model_ref,created_at \
         FROM coordination_bot_config WHERE bot_id=?1 ORDER BY version ASC",
    )?;
    let mapped = st.query_map([bot_id], config_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().map(|(c, _)| c).collect())
}
