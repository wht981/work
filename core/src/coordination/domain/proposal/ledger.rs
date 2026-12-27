//! Only structured Director suggestions share a journal slot across sources.
//! The full source-bound request stays in the parameters and is checked
//! before decoding a saved result. A slot never grants access to that result.
use super::super::{check_id, dedup_check, dedup_put, fingerprint, Dedup};
use super::receipt;
use crate::coordination::{
    db_err, init, ActorContext, CoordResult, ProposalDraft, ProposeCoordinationResult,
};
use handoff::api::{code, coordination::ProposeCoordination, ApiError};
use rusqlite::{Connection, Transaction, TransactionBehavior};

const ACTION: &str = "ProposeCoordination";

pub(super) fn begin(db: &Connection) -> CoordResult<Transaction<'_>> {
    init(db).map_err(db_err)?;
    // Serialize contenders before either takes a snapshot of the draft.
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)
}

fn exists() -> ApiError {
    ApiError::new(
        code::REQUEST_MISMATCH,
        "该草案版本的提案已存在。",
        None,
        &[],
    )
}

pub(super) struct Entry<'a> {
    key: String,
    params: String,
    binding: Option<&'a ProposeCoordination>,
}

impl<'a> Entry<'a> {
    pub(super) fn manual(req: &ProposeCoordination, draft: &ProposalDraft) -> CoordResult<Self> {
        Ok(Self {
            key: req.request_id.clone(),
            params: fingerprint(&(req, draft))?,
            binding: None,
        })
    }

    pub(super) fn director(
        actor: &ActorContext,
        req: &'a ProposeCoordination,
        params: String,
    ) -> CoordResult<Self> {
        check_id(&req.request_id, "requestId")?;
        Ok(Self {
            key: fingerprint(&(
                "DirectorDraft",
                &actor.user_id,
                &actor.account_id,
                &actor.profile_id,
                &req.draft_ref,
            ))?,
            params,
            binding: Some(req),
        })
    }

    pub(super) fn check(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
    ) -> CoordResult<Dedup<ProposeCoordinationResult>> {
        let replay = |id: &str| dedup_check(tx, actor, ACTION, id, &self.params);
        let result = replay(&self.key);
        let Some(req) = self.binding else {
            return result;
        };
        match result {
            Err(error) if error.code == code::REQUEST_MISMATCH => Err(exists()),
            Ok(Dedup::None) if legacy_exists(tx, actor, req)? => replay(&req.request_id),
            other => other,
        }
    }

    pub(super) fn save(
        self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        result: &ProposeCoordinationResult,
        now: &str,
    ) -> CoordResult<()> {
        if let Some(req) = self.binding {
            receipt::index(
                tx,
                actor,
                &result.proposal.id,
                &req.request_id,
                &self.key,
                now,
            )?;
        }
        dedup_put(tx, actor, ACTION, &self.key, &self.params, result, now)
    }
}

// Pre-existing receipts used the full binding as the primary key. Restrict
// this read to that old prefix in the request index. No new rows use it.
// Never read a different source's parameters or result to find a match.
fn legacy_exists(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    req: &ProposeCoordination,
) -> CoordResult<bool> {
    let mut stmt = tx
        .prepare(
            r#"SELECT request_id FROM coordination_request
           WHERE request_id >= '["DirectorIntent",' AND request_id < '["DirectorIntent"]'
           AND action = 'ProposeCoordination'"#,
        )
        .map_err(db_err)?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(db_err)?;
    for id in ids {
        let id = id.map_err(db_err)?;
        let Ok([_, _, account, profile, _, user, draft]) = serde_json::from_str::<[String; 7]>(&id)
        else {
            continue;
        };
        if user == actor.user_id
            && account == actor.account_id
            && profile == actor.profile_id
            && draft == req.draft_ref
        {
            if id != req.request_id {
                return Err(exists());
            }
            return Ok(true);
        }
    }
    Ok(false)
}
