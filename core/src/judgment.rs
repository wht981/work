//! Candidate judgments over the current review group. Relations are simple
//! and explicit; the Director proposes and the core verifies each proposal
//! against stored facts. A proposal never becomes a decision on its own.
use crate::reports;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

/// One report's own basis inside a judgment: event, action and reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Supporter {
    pub event: String,
    pub action: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Judgment {
    /// A target is still unknown: clarify before any decision.
    Clarify { target: String },
    /// Both reports share one decision: display merged, supporters together.
    Merged {
        action: String,
        supporters: Vec<Supporter>,
    },
    /// The decisions differ: both bases stay visible, supporters split.
    Split { entries: Vec<Supporter> },
    /// A deferral holds: do not invite again immediately.
    Deferred { events: Vec<String> },
    /// Nothing decidable yet.
    Pending,
}

pub(crate) fn judge(db: &Connection) -> Result<Judgment> {
    let snapshot = reports::read(db)?;
    let items = [&snapshot.review.first, &snapshot.review.second];
    for item in items {
        let state: String =
            db.query_row("SELECT state FROM tasks WHERE id=?", [&item.target], |r| {
                r.get(0)
            })?;
        if state == "unknown" {
            return Ok(Judgment::Clarify {
                target: item.target.clone(),
            });
        }
    }
    let basis = |item: &handoff::ReviewItem| {
        item.decision.as_ref().map(|d| Supporter {
            event: item.event.clone(),
            action: d.action.clone(),
            reason: d.reason.clone(),
        })
    };
    let decided: Vec<Supporter> = items.iter().filter_map(|i| basis(i)).collect();
    if decided.len() == 2 {
        return Ok(if decided[0].action == decided[1].action {
            Judgment::Merged {
                action: decided[0].action.clone(),
                supporters: decided,
            }
        } else {
            Judgment::Split { entries: decided }
        });
    }
    let deferred: Vec<String> = decided
        .iter()
        .filter(|s| s.action == "defer")
        .map(|s| s.event.clone())
        .collect();
    Ok(if deferred.is_empty() {
        Judgment::Pending
    } else {
        Judgment::Deferred { events: deferred }
    })
}

/// Record a Director proposal. Only simple explicit relations over the
/// current pair are allowed, and they hold only when they match the stored
/// facts. Accepted or not, the proposal is kept for audit; returns held.
pub(crate) fn propose(db: &mut Connection, relation: &str, note: &str) -> Result<bool> {
    ensure!(
        matches!(
            relation,
            "shared" | "opposed" | "unknown-target" | "deferred"
        ),
        "relation"
    );
    ensure!(note.encode_utf16().count() <= 500, "note");
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let held = matches!(
        (relation, judge(&tx)?),
        ("shared", Judgment::Merged { .. })
            | ("opposed", Judgment::Split { .. })
            | ("unknown-target", Judgment::Clarify { .. })
            | ("deferred", Judgment::Deferred { .. })
    );
    let snapshot = reports::read(&tx)?;
    let events =
        serde_json::to_string(&[&snapshot.review.first.event, &snapshot.review.second.event])?;
    tx.execute(
        "INSERT INTO proposals(revision,relation,events,note,accepted) VALUES(?,?,?,?,?)",
        params![snapshot.revision, relation, events, note, held as i64],
    )?;
    tx.commit()?;
    Ok(held)
}
