use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug)]
pub struct ImpactPreviewRow {
    pub impact_ref: String,
    pub kind: String,
    pub bot_id: Option<String>,
    pub container_kind: Option<String>,
    pub container_id: Option<String>,
    pub revision: i64,
    pub fingerprint: String,
    pub expires_at: String,
    pub expires_ms: i64,
}

pub fn impact_insert(db: &Connection, row: &ImpactPreviewRow, created_at: &str) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_impact_preview(impact_ref,kind,bot_id,container_kind,container_id,revision,fingerprint,expires_at,expires_at_ms,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            row.impact_ref,
            row.kind,
            row.bot_id,
            row.container_kind,
            row.container_id,
            row.revision,
            row.fingerprint,
            row.expires_at,
            row.expires_ms,
            created_at
        ],
    )?;
    Ok(())
}

pub fn impact_get(db: &Connection, impact_ref: &str) -> Result<Option<ImpactPreviewRow>> {
    Ok(db
        .query_row(
            "SELECT impact_ref,kind,bot_id,container_kind,container_id,revision,fingerprint,expires_at,expires_at_ms FROM coordination_impact_preview WHERE impact_ref=?1",
            [impact_ref],
            |r| {
                Ok(ImpactPreviewRow {
                    impact_ref: r.get(0)?,
                    kind: r.get(1)?,
                    bot_id: r.get(2)?,
                    container_kind: r.get(3)?,
                    container_id: r.get(4)?,
                    revision: r.get(5)?,
                    fingerprint: r.get(6)?,
                    expires_at: r.get(7)?,
                    expires_ms: r.get(8)?,
                })
            },
        )
        .optional()?)
}

pub fn impact_delete_for_bot(db: &Connection, bot_id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_impact_preview WHERE bot_id=?1",
        [bot_id],
    )?;
    Ok(())
}

// Parallel windows can hold different references to the same snapshot.
pub(in crate::coordination) fn retire_snapshot(
    db: &Connection,
    preview: &ImpactPreviewRow,
) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_impact_preview WHERE kind='bot' AND bot_id=?1 AND fingerprint=?2",
        params![preview.bot_id, preview.fingerprint],
    )?;
    Ok(())
}
