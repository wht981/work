use anyhow::Result;
use handoff::api::coordination::{Participation, Team};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
pub struct TeamRow {
    pub team: Team,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn team_from_row(r: &rusqlite::Row) -> rusqlite::Result<TeamRow> {
    Ok(TeamRow {
        team: Team {
            id: r.get(0)?,
            name: r.get(1)?,
            owner_id: r.get(2)?,
            revision: r.get(3)?,
        },
        updated_ms: r.get(4)?,
        updated_seq: r.get(5)?,
    })
}

pub fn team(db: &Connection, id: &str) -> Result<Option<TeamRow>> {
    Ok(db
        .query_row(
            "SELECT id,name,owner_id,revision,updated_ms,updated_seq FROM coordination_team WHERE id=?1",
            [id],
            team_from_row,
        )
        .optional()?)
}

pub fn teams_all(db: &Connection) -> Result<Vec<TeamRow>> {
    let mut st = db.prepare(
        "SELECT id,name,owner_id,revision,updated_ms,updated_seq FROM coordination_team",
    )?;
    let mapped = st.query_map([], team_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn team_insert(db: &Connection, row: &TeamRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_team(id,name,owner_id,revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            row.team.id,
            row.team.name,
            row.team.owner_id,
            row.team.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

pub fn team_update(db: &Connection, row: &TeamRow, updated_at: &str) -> Result<()> {
    db.execute(
        "UPDATE coordination_team SET name=?2,revision=?3,updated_at=?4,updated_ms=?5,updated_seq=?6 WHERE id=?1",
        params![
            row.team.id,
            row.team.name,
            row.team.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct PartRow {
    pub part: Participation,
    pub updated_ms: i64,
    pub updated_seq: i64,
}

fn part_from_row(r: &rusqlite::Row) -> rusqlite::Result<PartRow> {
    Ok(PartRow {
        part: Participation {
            subject_kind: r.get(0)?,
            subject_id: r.get(1)?,
            container_kind: r.get(2)?,
            container_id: r.get(3)?,
            present: r.get::<_, i64>(4)? != 0,
            revision: r.get(5)?,
        },
        updated_ms: r.get(6)?,
        updated_seq: r.get(7)?,
    })
}

const PART_COLS: &str =
    "subject_kind,subject_id,container_kind,container_id,present,revision,updated_ms,updated_seq";

pub fn participation(
    db: &Connection,
    sk: &str,
    sid: &str,
    ck: &str,
    cid: &str,
) -> Result<Option<PartRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {PART_COLS} FROM coordination_participation \
                 WHERE subject_kind=?1 AND subject_id=?2 AND container_kind=?3 AND container_id=?4"
            ),
            params![sk, sid, ck, cid],
            part_from_row,
        )
        .optional()?)
}

pub fn participations_all(db: &Connection) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation"
    ))?;
    let mapped = st.query_map([], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participations_for_container(db: &Connection, ck: &str, cid: &str) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation WHERE container_kind=?1 AND container_id=?2"
    ))?;
    let mapped = st.query_map(params![ck, cid], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participations_for_subject_bot(db: &Connection, bot_id: &str) -> Result<Vec<PartRow>> {
    let mut st = db.prepare(&format!(
        "SELECT {PART_COLS} FROM coordination_participation WHERE subject_kind='Bot' AND subject_id=?1"
    ))?;
    let mapped = st.query_map([bot_id], part_from_row)?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn participation_upsert(db: &Connection, row: &PartRow, updated_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_participation(subject_kind,subject_id,container_kind,container_id,present,revision,updated_at,updated_ms,updated_seq) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) \
         ON CONFLICT(subject_kind,subject_id,container_kind,container_id) DO UPDATE SET \
         present=excluded.present,revision=excluded.revision,updated_at=excluded.updated_at,updated_ms=excluded.updated_ms,updated_seq=excluded.updated_seq",
        params![
            row.part.subject_kind,
            row.part.subject_id,
            row.part.container_kind,
            row.part.container_id,
            i64::from(row.part.present),
            row.part.revision,
            updated_at,
            row.updated_ms,
            row.updated_seq
        ],
    )?;
    Ok(())
}
