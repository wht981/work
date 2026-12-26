use anyhow::Result;
use handoff::api::coordination::{Director, DirectorInvitation};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
pub struct DirRow {
    pub dir: Director,
    pub expires_ms: Option<i64>,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn dir_from_row(r: &rusqlite::Row) -> rusqlite::Result<DirRow> {
    Ok(DirRow {
        dir: Director {
            user_id: r.get(0)?,
            scope_ref: r.get(1)?,
            bot_id: r.get(2)?,
            revision: r.get(3)?,
            expires_at: r.get(4)?,
        },
        expires_ms: r.get(5)?,
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

const DIR_COLS: &str =
    "user_id,scope_ref,bot_id,revision,expires_at,expires_at_ms,updated_ms,updated_seq";

pub fn director(db: &Connection, user_id: &str, scope_ref: &str) -> Result<Option<DirRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {DIR_COLS} FROM coordination_director WHERE user_id=?1 AND scope_ref=?2"
            ),
            params![user_id, scope_ref],
            dir_from_row,
        )
        .optional()?)
}

pub fn directors_all(db: &Connection) -> Result<Vec<DirRow>> {
    let mut st = db.prepare(&format!("SELECT {DIR_COLS} FROM coordination_director"))?;
    let mapped = st.query_map([], dir_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn directors_for_bot(db: &Connection, bot_id: &str) -> Result<Vec<DirRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {DIR_COLS} FROM coordination_director WHERE bot_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], dir_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn director_upsert(db: &Connection, row: &DirRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_director(user_id,scope_ref,bot_id,revision,expires_at,expires_at_ms,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) \
         ON CONFLICT(user_id,scope_ref) DO UPDATE SET bot_id=excluded.bot_id,revision=excluded.revision,expires_at=excluded.expires_at,expires_at_ms=excluded.expires_at_ms,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.dir.user_id,
            row.dir.scope_ref,
            row.dir.bot_id,
            row.dir.revision,
            row.dir.expires_at,
            row.expires_ms,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct InvRow {
    pub inv: DirectorInvitation,
    pub not_before_ms: i64,
    pub last_prompt_prop_rev: i64,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn inv_from_row(r: &rusqlite::Row) -> rusqlite::Result<InvRow> {
    Ok(InvRow {
        inv: DirectorInvitation {
            proposal_id: r.get(0)?,
            user_id: r.get(1)?,
            revision: r.get(2)?,
            not_before: r.get(3)?,
            muted: r.get::<_, i64>(5)? != 0,
        },
        not_before_ms: r.get(4)?,
        last_prompt_prop_rev: r.get(6)?,
        updated_ms: r.get(7)?,
        updated_seq: r.get(8)?,
    })
}

pub fn invitation(db: &Connection, proposal_id: &str, user_id: &str) -> Result<Option<InvRow>> {
    Ok(db
        .query_row(
            "SELECT proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_ms,updated_seq \
             FROM coordination_invitation WHERE proposal_id=?1 AND user_id=?2",
            params![proposal_id, user_id],
            inv_from_row,
        )
        .optional()?)
}

pub fn invitations_all(db: &Connection) -> Result<Vec<InvRow>> {
    let mut st = db.prepare(
        "SELECT proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_ms,updated_seq FROM coordination_invitation",
    )?;
    let mapped = st.query_map([], inv_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn invitation_upsert(
    db: &Connection,
    row: &InvRow,
    updated_at: &str,
    last_prompt_prop_rev: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_invitation(proposal_id,user_id,revision,not_before,not_before_ms,muted,last_prompt_proposal_revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
         ON CONFLICT(proposal_id,user_id) DO UPDATE SET revision=excluded.revision,not_before=excluded.not_before,not_before_ms=excluded.not_before_ms,muted=excluded.muted,last_prompt_proposal_revision=excluded.last_prompt_proposal_revision,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.inv.proposal_id,
            row.inv.user_id,
            row.inv.revision,
            row.inv.not_before,
            row.not_before_ms,
            i64::from(row.inv.muted),
            last_prompt_prop_rev,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}
