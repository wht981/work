use anyhow::{ensure, Result};
use handoff::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
#[derive(Debug, PartialEq)]
pub enum Imported {
    New,
    Duplicate,
    Conflict,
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
pub(crate) fn validate(scene: &Scene) -> Result<()> {
    let fixture = sample();
    ensure!(
        scene.material == fixture.scene.material && scene.version == fixture.scene.version,
        "material"
    );
    ensure!(
        matches!(scene.focus.as_str(), "paper" | "draft")
            && scene.draft.encode_utf16().count() <= 8192
            && !scene.draft.contains('\r'),
        "invalid"
    );
    for (a, text) in [(&scene.paper, &fixture.paper), (&scene.note, &scene.draft)] {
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
pub(crate) fn read(db: &Connection) -> Result<Snapshot> {
    let (revision, json): (i64, String) =
        db.query_row("SELECT revision,scene FROM reading WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let scene = serde_json::from_str(&json)?;
    validate(&scene)?;
    // Version drift makes a delivery historical. It must not invalidate the
    // independent reading scene, nor turn old evidence into a new report.
    let (payload, target, version, event, current_version): (String, String, String, String, String) = db.query_row(
        "SELECT payload, target, version, reports.event, current_version FROM reports JOIN tasks ON target=tasks.id
         JOIN selection ON reports.event=selection.event
         WHERE source='manual' AND account='sample' AND selection.id=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let report: Report = serde_json::from_str(&payload)?;
    ensure!(
        sample().reports[..2].contains(&report)
            && report.target == target
            && report.version == version
            && report.event == event,
        "unverified"
    );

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
    let current_version: String = db.query_row(
        "SELECT current_version FROM tasks WHERE id=?",
        [&report.target],
        |r| r.get(0),
    )?;
    let stale = report.version != current_version;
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
    ensure!(
        import(&tx, report)? != Imported::Conflict,
        "conflicting report"
    );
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
    validate(scene)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
