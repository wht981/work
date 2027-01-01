//! Read-only, host-supplied review facts. A review is never an owner decision.
use super::errors::{denied, internal, invalid, stale, unavailable};
use super::rows::get_point;
use super::{eligibility, support, Access, DeliveryApi, Grant};
use handoff::api::delivery::{DecisionPoint, Delivery};
use handoff::api::ApiError;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

/// The host resolves identities and effective grants for this exact scope.
/// The nominated reviewer is not evidence that a review took place.
#[derive(Clone, Copy)]
pub struct ReviewInput<'a> {
    pub delivery: &'a Delivery,
    pub point: &'a DecisionPoint,
    /// Complete, trusted task revisions from the project snapshot, when available.
    pub task_revisions: Option<&'a BTreeMap<String, i64>>,
    pub evidence_ids: &'a [String],
    pub author_id: &'a str,
    pub reviewer: Option<&'a Access>,
    pub reviewed: Option<PeerReview<'a>>,
}

/// A verified result from the original reviewer, never inferred from text.
#[derive(Clone, Copy)]
pub struct PeerReview<'a> {
    pub key: &'a ReviewKey,
    pub actor_id: &'a str,
    pub verdict: Verdict,
}

#[derive(Clone, Copy)]
pub enum Verdict {
    Pass,
    ChangesRequested,
}

/// Compare structured fields, not a concatenation of untrusted identifiers.
/// Delivery revision guards the read. The point revision changes only for
/// this judgment, so evidence added to another target need not restart it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReviewKey {
    pub owner_id: String,
    pub delivery_id: String,
    pub point_id: String,
    pub point_revision: i64,
    pub target_id: String,
    pub version: String,
    pub criterion: String,
    pub task_ids: BTreeSet<String>,
    pub task_revisions: Option<BTreeMap<String, i64>>,
    pub evidence_ids: BTreeSet<String>,
    pub author_id: String,
    pub reviewer_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewState {
    NeedsEvidence,
    NeedsReviewer,
    NeedsReview,
    ChangesRequested,
    AwaitingOwner,
}

#[derive(Debug, PartialEq)]
struct Assessment {
    key: ReviewKey,
    state: ReviewState,
    gap: Option<ApiError>,
}

#[derive(Default, Debug)]
pub struct ReviewChecklist {
    // Only delivery can issue a current result. Old or inaccessible points
    // supply a gap, never an actionable key.
    checks: BTreeMap<String, Result<Option<Assessment>, ApiError>>,
    recheck_tasks: BTreeSet<String>,
}

impl ReviewChecklist {
    pub fn recheck_tasks(&self) -> impl Iterator<Item = &str> {
        self.recheck_tasks.iter().map(String::as_str)
    }

    pub fn items(&self) -> impl Iterator<Item = (&ReviewKey, ReviewState)> {
        self.checks.values().filter_map(|item| {
            let check = item.as_ref().ok()?.as_ref()?;
            Some((&check.key, check.state))
        })
    }

    pub fn gaps(&self) -> impl Iterator<Item = (&str, &ApiError)> {
        self.checks.iter().filter_map(|(id, result)| {
            let gap = match result {
                Ok(Some(check)) => check.gap.as_ref()?,
                Ok(None) => return None,
                Err(error) => error,
            };
            Some((id.as_str(), gap))
        })
    }
}

impl DeliveryApi {
    /// Compute one consistent snapshot. No execution port, journal or clock.
    pub fn review_checklist(
        &self,
        db: &Connection,
        access: &Access,
        inputs: &[ReviewInput<'_>],
    ) -> Result<ReviewChecklist, ApiError> {
        access.read.require("复验清单")?;
        if !self.is_owner(access) {
            return Err(denied("复验清单限当前本人查阅。"));
        }
        let tx = db.unchecked_transaction().map_err(internal)?;
        let mut list = ReviewChecklist::default();
        for input in inputs {
            let id = &input.point.id;
            let result = self.review_point(&tx, access, input);
            if list
                .checks
                .get(id)
                .is_some_and(|previous| previous != &result)
            {
                return Err(invalid("同一判断点的复验输入冲突，请重读。"));
            }
            if let Ok(Some(check)) = &result {
                if check.state != ReviewState::AwaitingOwner {
                    list.recheck_tasks
                        .extend(affected(&check.key, input.reviewed));
                }
            }
            list.checks.insert(id.clone(), result);
        }
        tx.commit().map_err(internal)?;
        Ok(list)
    }

    fn review_point(
        &self,
        db: &Connection,
        access: &Access,
        input: &ReviewInput<'_>,
    ) -> Result<Option<Assessment>, ApiError> {
        let row = get_point(db, &input.point.id)?.ok_or_else(|| unavailable("判断点缺失。"))?;
        let p = &row.point;
        // Compare the whole registered snapshot, including report, replacement
        // and attempt references. Only task membership is order-independent.
        let mut delivery = eligibility::require_current(db, p)?;
        let mut supplied = input.delivery.clone();
        let tasks = support::task_set(std::mem::take(&mut delivery.task_ids))?;
        let supplied_tasks = support::task_set(std::mem::take(&mut supplied.task_ids))?;
        if p != input.point
            || p.criterion != delivery.criteria
            || tasks != supplied_tasks
            || delivery != supplied
        {
            return Err(stale("交付、判断点修订或完整任务集合已变化。"));
        }
        if let Some(id) = &p.decision_id {
            eligibility::verify_decision(db, &row, id)?;
        } else if !matches!(p.state.as_str(), "pending" | "deferred") {
            return Err(unavailable("缺少当前决定。"));
        }
        if matches!(p.state.as_str(), "deferred" | "accepted") {
            return Ok(None);
        }
        if !identity(input.author_id) {
            return Err(unavailable("无法核实交付作者。"));
        }
        if let Some(revisions) = input.task_revisions {
            if revisions.keys().ne(tasks.iter()) || revisions.values().any(|rev| *rev < 1) {
                return Err(stale("任务修订必须覆盖完整的交付任务集合。"));
            }
        }
        let mut key = ReviewKey {
            owner_id: self.owner_id.clone(),
            delivery_id: delivery.id,
            point_id: p.id.clone(),
            point_revision: p.revision,
            target_id: p.target_id.clone(),
            version: p.version.clone(),
            criterion: p.criterion.clone(),
            task_ids: tasks,
            task_revisions: input.task_revisions.cloned(),
            evidence_ids: BTreeSet::new(),
            author_id: input.author_id.to_owned(),
            reviewer_id: None,
        };
        if p.state == "returned" {
            return Ok(Some(Assessment {
                key,
                state: ReviewState::ChangesRequested,
                gap: None,
            }));
        }
        access.external_read.require("复用来源依据")?;
        if let Err(error) = support::review_basis(db, &row, input.evidence_ids) {
            return Ok(Some(Assessment {
                key,
                state: ReviewState::NeedsEvidence,
                gap: Some(error),
            }));
        }
        key.evidence_ids.extend(input.evidence_ids.iter().cloned());
        let Some(reviewer) = input.reviewer.filter(|reviewer| {
            identity(&reviewer.actor_id)
                && reviewer.actor_id != input.author_id
                && reviewer.read == Grant::Live
                && reviewer.external_read == Grant::Live
        }) else {
            return Ok(Some(Assessment {
                key,
                state: ReviewState::NeedsReviewer,
                gap: Some(denied("缺少有读权的非作者复核人。")),
            }));
        };
        key.reviewer_id = Some(reviewer.actor_id.clone());
        let state = match input.reviewed {
            Some(review) if review.actor_id == reviewer.actor_id && *review.key == key => {
                match review.verdict {
                    Verdict::Pass => ReviewState::AwaitingOwner,
                    Verdict::ChangesRequested => ReviewState::ChangesRequested,
                }
            }
            _ => ReviewState::NeedsReview,
        };
        Ok(Some(Assessment {
            key,
            state,
            gap: None,
        }))
    }
}

fn identity(id: &str) -> bool {
    !id.is_empty() && id.trim() == id
}

// A previous review can narrow the work list, never the evidence scope.
// An unexplained version change still needs a full check.
fn affected(key: &ReviewKey, previous: Option<PeerReview<'_>>) -> BTreeSet<String> {
    let Some(review) = previous else {
        return key.task_ids.clone();
    };
    let old = review.key;
    let (Some(before), Some(now)) = (&old.task_revisions, &key.task_revisions) else {
        return key.task_ids.clone();
    };
    if old.owner_id != key.owner_id
        || old.author_id != key.author_id
        || old.reviewer_id.as_deref() != Some(review.actor_id)
        || old.author_id == review.actor_id
        || old.target_id != key.target_id
        || old.criterion != key.criterion
        || old.task_ids != key.task_ids
        || before.keys().ne(now.keys())
        || before == now
    {
        return key.task_ids.clone();
    }
    now.iter()
        .filter(|(id, revision)| before.get(*id) != Some(*revision))
        .map(|(id, _)| id.clone())
        .collect()
}
