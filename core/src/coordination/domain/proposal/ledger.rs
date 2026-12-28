//! Both Director entry points reserve the same draft across sources. Ordinary
//! requests keep their global requestId, including across different actions.
//! The full source-bound request stays in the parameters and is checked
//! before decoding a saved result. A slot never grants access to that result.
use super::super::{check_id, dedup_check, dedup_put, fingerprint, principal_key, Dedup};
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
        tx: &Transaction<'_>,
        actor: &ActorContext,
        req: &'a ProposeCoordination,
        draft: &ProposalDraft,
        structured: Option<String>,
    ) -> CoordResult<Self> {
        check_id(&req.request_id, "requestId")?;
        check_id(&actor.account_id, "accountId")?;
        check_id(&actor.profile_id, "profileId")?;
        let key = fingerprint(&(
            "DirectorDraft",
            &actor.user_id,
            &actor.account_id,
            &actor.profile_id,
            &req.draft_ref,
        ))?;
        let legacy = check_ordinary(tx, actor, req, &key, structured.is_some())?;
        if let Some(params) = structured {
            return Ok(Self {
                key,
                params,
                binding: Some(req),
            });
        }
        // A caller can supply a requestId that looks like our private key.
        // Check the recorded entry point without loading its proposal.
        let occupied: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM coordination_request
             WHERE request_id=?1 AND action=?2 AND CASE WHEN json_valid(params)
                 THEN json_type(params,'$[2]')='object' ELSE 1 END)",
                rusqlite::params![key, ACTION],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if occupied || legacy_exists(tx, actor, req)? {
            return Err(exists());
        }
        if legacy {
            return Self::manual(req, draft);
        }
        let identity = [&key, &actor.source_id, &actor.actor_kind];
        Ok(Self {
            key: req.request_id.clone(),
            params: fingerprint(&(req, draft, identity))?,
            binding: None,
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
// Only a candidate object marks a structured request. Do not fetch results.
fn legacy_exists(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    req: &ProposeCoordination,
) -> CoordResult<bool> {
    let mut stmt = tx
        .prepare(
            r#"SELECT request_id FROM coordination_request
           WHERE request_id >= '["DirectorIntent",' AND request_id < '["DirectorIntent"]'
           AND action = 'ProposeCoordination'
           AND CASE WHEN json_valid(params) THEN json_type(params,'$[2]')='object' ELSE 1 END"#,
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

// The ordinary request ID is caller-supplied. Keep its original primary key
// and find its Director scope in the existing receipt, without a second write.
// Older (request, draft) fingerprints only have identity in principal_key.
// The third element for ordinary Director requests is a scope/source tuple;
// for structured requests it is the candidate object.
fn check_ordinary(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    req: &ProposeCoordination,
    key: &str,
    structured: bool,
) -> CoordResult<bool> {
    let mut stmt = tx
        .prepare(
            "SELECT request_id, principal_key, json_array_length(params)
         FROM coordination_request
         WHERE action=?1 AND CASE WHEN json_valid(params) THEN
           json_extract(params,'$[2][0]')=?2
           OR (json_array_length(params)=2 AND json_extract(params,'$[0].draftRef')=?3
               AND (json_extract(params,'$[1].origin_kind')='director'
                    OR json_extract(params,'$[1].director_revision') IS NOT NULL))
         END",
        )
        .map_err(db_err)?;
    let mut rows = stmt
        .query(rusqlite::params![ACTION, key, req.draft_ref])
        .map_err(db_err)?;
    let mut legacy_replay = false;
    while let Some(row) = rows.next().map_err(db_err)? {
        let id: String = row.get(0).map_err(db_err)?;
        let principal: String = row.get(1).map_err(db_err)?;
        let legacy = row.get::<_, i64>(2).map_err(db_err)? == 2;
        if legacy && !legacy_scope(&principal, actor) {
            continue;
        }
        if structured || id != req.request_id || principal != principal_key(actor) {
            return Err(exists());
        }
        // A delimiter inside a legacy identity makes exact ownership ambiguous.
        if legacy && principal.matches('|').count() != 4 {
            return Err(crate::coordination::hidden());
        }
        legacy_replay = legacy;
    }
    Ok(legacy_replay)
}

fn legacy_scope(principal: &str, actor: &ActorContext) -> bool {
    let Some((prefix, _kind)) = principal
        .strip_suffix(&format!("|{}", actor.user_id))
        .and_then(|s| s.rsplit_once('|'))
    else {
        return false;
    };
    prefix.ends_with(&format!("|{}|{}", actor.account_id, actor.profile_id))
}
