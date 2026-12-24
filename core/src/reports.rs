use anyhow::{ensure, Result};
use handoff::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
#[derive(Debug, PartialEq)]
pub enum Imported {
    New,
    Duplicate,
    Conflict,
    Removed,
}
pub(crate) fn import(db: &Connection, report: &Report) -> Result<Imported> {
    ensure!(
        report.attempt.is_none()
            && [
                &report.source,
                &report.account,
                &report.event,
                &report.version,
                &report.time,
                &report.evidence
            ]
            .iter()
            .all(|s| !s.trim().is_empty()),
        "unverified"
    );
    let json = serde_json::to_string(report)?;
    let key = params![report.source, report.account, report.event];
    // A removed source stays missing; a replay must not resurrect it.
    if db
        .prepare("SELECT 1 FROM tombstones WHERE source=? AND account=? AND event=?")?
        .exists(key)?
    {
        return Ok(Imported::Removed);
    }
    let old: Option<String> = db
        .query_row(
            "SELECT payload FROM reports WHERE source=? AND account=? AND event=?",
            key,
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = old {
        return Ok(if old == json {
            Imported::Duplicate
        } else {
            Imported::Conflict
        });
    }
    db.execute(
        "INSERT INTO reports VALUES(?,?,?,?,?,?)",
        params![
            report.source,
            report.account,
            report.event,
            report.target,
            report.version,
            json
        ],
    )?;
    Ok(Imported::New)
}
fn material(db: &Connection, identity: &str) -> Result<(String, i64, String)> {
    Ok(db.query_row(
        "SELECT version,revision,content FROM materials WHERE identity=?",
        [identity],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}
/// The current text of the open material, for rendering after a re-version.
pub(crate) fn paper(db: &Connection) -> Result<String> {
    let json: String = db.query_row("SELECT scene FROM reading WHERE id=1", [], |r| r.get(0))?;
    let scene: Scene = serde_json::from_str(&json)?;
    Ok(material(db, &scene.material)?.2)
}
fn shape(scene: &Scene, paper: &str) -> Result<()> {
    ensure!(
        matches!(scene.focus.as_str(), "paper" | "draft")
            && scene.draft.encode_utf16().count() <= 8192
            && !scene.draft.contains('\r'),
        "invalid"
    );
    for (a, text) in [(&scene.paper, paper), (&scene.note, scene.draft.as_str())] {
        let units: Vec<_> = text.encode_utf16().collect();
        ensure!(
            a.start <= a.end
                && a.end as usize <= units.len()
                && a.scroll <= 1_000_000
                && matches!(a.direction.as_str(), "none" | "backward" | "forward"),
            "anchor"
        );
        for i in [a.start, a.end] {
            ensure!(
                !matches!(units.get(i as usize), Some(0xdc00..=0xdfff)),
                "surrogate"
            )
        }
    }
    Ok(())
}
/// Fixture-pinned validation for the pre-003 layouts, where the material was
/// not yet a stored record. Only the migration integrity check uses this.
pub(crate) fn validate(scene: &Scene) -> Result<()> {
    let fixture = sample();
    ensure!(
        scene.material == fixture.scene.material && scene.version == fixture.scene.version,
        "material"
    );
    shape(scene, &fixture.paper)
}
pub(crate) fn read(db: &Connection) -> Result<Snapshot> {
    let (revision, json): (i64, String) =
        db.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let scene: Scene = serde_json::from_str(&json)?;
    let (material_version, _, material_content) = material(db, &scene.material)?;
    ensure!(scene.version == material_version, "material");
    shape(&scene, &material_content)?;
    // Version drift makes a delivery historical. It must not invalidate the
    // independent reading scene, nor turn old evidence into a new report.
    let row: Option<(String, String, String, String, String)> = db.query_row(
        "SELECT payload, target, version, reports.event, current_version FROM reports JOIN tasks ON target=tasks.id
         JOIN selection ON reports.event=selection.event
         WHERE source='manual' AND account='sample' AND selection.id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    ).optional()?;
    // A removed report reads as missing: provenance stays, the empty current
    // version marks the record unavailable, decisions are disabled and the
    // scene with the draft stays readable.
    let (report, current_version) = match row {
        Some((payload, target, version, event, current_version)) => {
            let report: Report = serde_json::from_str(&payload)?;
            ensure!(
                sample().reports[..2].contains(&report)
                    && report.target == target
                    && report.version == version
                    && report.event == event,
                "unverified"
            );
            (report, current_version)
        }
        None => {
            let event: String =
                db.query_row("SELECT event FROM selection WHERE id=1", [], |r| r.get(0))?;
            let payload: String = match db
                .query_row(
                    "SELECT payload FROM tombstones WHERE source='manual' AND account='sample' AND event=?",
                    [&event],
                    |r| r.get(0),
                )
                .optional()?
            {
                Some(payload) => payload,
                None => {
                    let catalog = sample();
                    let known = catalog.reports[..2]
                        .iter()
                        .find(|r| r.event == event)
                        .ok_or_else(|| anyhow::anyhow!("unavailable"))?;
                    serde_json::to_string(known)?
                }
            };
            let report: Report = serde_json::from_str(&payload)?;
            ensure!(
                sample().reports[..2].contains(&report) && report.event == event,
                "unverified"
            );
            (report, String::new())
        }
    };

    let catalog = sample();
    let first = item(db, &catalog.reports[0])?;
    let second = item(db, &catalog.reports[1])?;
    let selected = if report.event == first.event {
        &first
    } else {
        &second
    };
    ensure!(selected.current_version == current_version, "version drift");
    let decision = selected.decision.clone();
    let historical = &catalog.reports[2];
    let history = if historical.target == report.target && historical.version != current_version {
        let stored: Option<String> = db.query_row(
            "SELECT payload FROM reports WHERE source=? AND account=? AND event=? AND target=? AND version=?",
            params![historical.source,historical.account,historical.event,report.target,historical.version],
            |row|row.get(0)).optional()?;
        stored
            .map(|json| serde_json::from_str::<Report>(&json))
            .transpose()?
            .filter(|value| {
                value.source == historical.source
                    && value.account == historical.account
                    && value.event == historical.event
                    && value.target == report.target
                    && value.version == historical.version
                    && value.attempt.is_none()
                    && !value.evidence.trim().is_empty()
                    && !value.time.trim().is_empty()
            })
    } else {
        None
    };
    let returned = |item: &ReviewItem| item.decision.as_ref().is_some_and(|d| d.action == "return");
    let pending = first.pending || second.pending;
    let review = Review {
        pending,
        queue_pending: selected.pending || (returned(selected) && pending),
        all_returned: returned(&first) && returned(&second),
        first,
        second,
        history,
    };
    Ok(Snapshot {
        revision,
        scene,
        report,
        current_version,
        decision,
        review,
    })
}

fn item(db: &Connection, report: &Report) -> Result<ReviewItem> {
    let removed = db
        .prepare("SELECT 1 FROM tombstones WHERE source=? AND account=? AND event=?")?
        .exists(params![report.source, report.account, report.event])?;
    let current_version: String = db.query_row(
        "SELECT current_version FROM tasks WHERE id=?",
        [&report.target],
        |r| r.get(0),
    )?;
    let current_version = if removed {
        String::new()
    } else {
        current_version
    };
    let stale = removed || report.version != current_version;
    let decision = if stale {
        None
    } else {
        let last:Option<String>=db.query_row("SELECT payload FROM decisions WHERE target=? AND version=? AND event=? ORDER BY revision DESC LIMIT 1",
            params![report.target,report.version,report.event],|row|row.get(0)).optional()?;
        last.map(|json| serde_json::from_str::<Decision>(&json))
            .transpose()?
            .filter(|d| d.action != "resume")
    };
    if let Some(d) = &decision {
        ensure!(
            (&d.target, &d.version, &d.event) == (&report.target, &report.version, &report.event)
                && matches!(d.action.as_str(), "return" | "defer"),
            "unverified decision"
        );
    }
    let pending = !stale && decision.is_none();
    let held = decision.as_ref().is_some_and(|d| d.action == "defer");
    Ok(ReviewItem {
        event: report.event.clone(),
        target: report.target.clone(),
        version: report.version.clone(),
        current_version,
        stale,
        decision,
        pending,
        can_defer: pending,
        can_resume: held,
        can_return: pending || held,
    })
}
/// Accept only a stable reference from the local catalog. The renderer supplies no evidence.
pub(crate) fn select(db: &mut Connection, expected: i64, event: &str) -> Result<Snapshot> {
    let fixture = sample();
    let report = fixture.reports[..2]
        .iter()
        .find(|r| r.event == event)
        .ok_or_else(|| anyhow::anyhow!("unavailable"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        tx.execute(
            "UPDATE reading SET revision=revision+1 WHERE id=1 AND revision=?",
            [expected]
        )? == 1,
        "conflict"
    );
    match import(&tx, report)? {
        Imported::Conflict => anyhow::bail!("conflicting report"),
        Imported::Removed => anyhow::bail!("unavailable"),
        Imported::New | Imported::Duplicate => {}
    }
    tx.execute("UPDATE selection SET event=? WHERE id=1", [event])?;
    let next = read(&tx)?;
    ensure!(
        next.report == *report && next.current_version == report.version,
        "stale report"
    );
    tx.commit()?;
    Ok(next)
}

pub(crate) fn save(
    db: &mut Connection,
    expected: i64,
    scene: &Scene,
    decision: Option<&Decision>,
) -> Result<i64> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Material identity, current version and the window basis are checked in
    // the same transaction: a stale window cannot overwrite a newer version.
    let (version, _, content) = material(&tx, &scene.material)?;
    ensure!(scene.version == version, "material");
    shape(scene, &content)?;
    ensure!(
        expected >= 0
            && expected < 9_007_199_254_740_990
            && tx.execute(
                "UPDATE reading SET revision=revision+1,scene=? WHERE id=1 AND revision=?",
                params![serde_json::to_string(scene)?, expected]
            )? == 1,
        "conflict"
    );
    if let Some(d) = decision {
        let current = read(&tx)?;
        let actions = if current.report.event == current.review.first.event {
            &current.review.first
        } else {
            &current.review.second
        };
        let r = current.report;
        ensure!(r.version == current.current_version, "stale report");
        ensure!(
            (&d.target, &d.version, &d.event) == (&r.target, &r.version, &r.event),
            "stale"
        );
        ensure!(
            (match d.action.as_str() {
                "return" => actions.can_return,
                "defer" => actions.can_defer,
                "resume" => actions.can_resume && d.reason.is_empty(),
                _ => false,
            }) && d.reason.encode_utf16().count() <= 500,
            "decision"
        );
        tx.execute(
            "INSERT INTO decisions VALUES(?,'local',?,?,?,?)",
            params![
                expected + 1,
                d.target,
                d.version,
                d.event,
                serde_json::to_string(d)?
            ],
        )?;
    }
    tx.commit()?;
    Ok(expected + 1)
}

/// Tombstone one delivered report. The scene, draft and material stay
/// readable; the removed report's decisions become history only.
pub(crate) fn remove(
    db: &mut Connection,
    source: &str,
    account: &str,
    event: &str,
) -> Result<bool> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT target,version,payload FROM reports WHERE source=? AND account=? AND event=?",
            params![source, account, event],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((target, version, payload)) = row else {
        return Ok(false);
    };
    tx.execute("UPDATE reading SET revision=revision+1 WHERE id=1", [])?;
    let revision: i64 =
        tx.query_row("SELECT revision FROM reading WHERE id=1", [], |r| r.get(0))?;
    tx.execute(
        "INSERT INTO tombstones VALUES(?,?,?,?,?,?,?)",
        params![source, account, event, target, version, payload, revision],
    )?;
    tx.execute(
        "DELETE FROM reports WHERE source=? AND account=? AND event=?",
        params![source, account, event],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Tombstone every report delivered by one source account in one transaction.
pub(crate) fn remove_source(db: &mut Connection, source: &str, account: &str) -> Result<usize> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let rows: Vec<(String, String, String, String)> = tx
        .prepare("SELECT event,target,version,payload FROM reports WHERE source=? AND account=?")?
        .query_map(params![source, account], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    if rows.is_empty() {
        return Ok(0);
    }
    tx.execute("UPDATE reading SET revision=revision+1 WHERE id=1", [])?;
    let revision: i64 =
        tx.query_row("SELECT revision FROM reading WHERE id=1", [], |r| r.get(0))?;
    for (event, target, version, payload) in &rows {
        tx.execute(
            "INSERT INTO tombstones VALUES(?,?,?,?,?,?,?)",
            params![source, account, event, target, version, payload, revision],
        )?;
    }
    tx.execute(
        "DELETE FROM reports WHERE source=? AND account=?",
        params![source, account],
    )?;
    tx.commit()?;
    Ok(rows.len())
}

/// A trusted source replaces the material with a new version. Version,
/// material revision and the persisted window basis advance together, so a
/// stale window keeps failing instead of silently overwriting the new text.
pub(crate) fn replace_material(
    db: &mut Connection,
    identity: &str,
    version: &str,
    content: &str,
) -> Result<()> {
    ensure!(
        !identity.trim().is_empty() && !version.trim().is_empty() && !content.is_empty(),
        "material"
    );
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (current, material_revision): (String, i64) = tx.query_row(
        "SELECT version,revision FROM materials WHERE identity=?",
        [identity],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(current != version, "unchanged");
    let (revision, json): (i64, String) =
        tx.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut scene: Scene = serde_json::from_str(&json)?;
    ensure!(scene.material == identity, "material");
    scene.version = version.to_string();
    // Old paper offsets cannot be mapped onto the new text. The draft and its
    // own note anchor carry over unchanged.
    scene.paper = Anchor {
        start: 0,
        end: 0,
        direction: "none".into(),
        scroll: 0,
    };
    shape(&scene, content)?;
    ensure!(
        tx.execute(
            "UPDATE materials SET version=?,revision=?,content=? WHERE identity=? AND version=? AND revision=?",
            params![version, material_revision + 1, content, identity, current, material_revision],
        )? == 1,
        "conflict"
    );
    ensure!(
        tx.execute(
            "UPDATE reading SET revision=revision+1,scene=? WHERE id=1 AND revision=?",
            params![serde_json::to_string(&scene)?, revision],
        )? == 1,
        "conflict"
    );
    tx.commit()?;
    Ok(())
}
