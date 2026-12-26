use crate::coordination::store::journal;
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    conflict, db_err, hidden, init, invalid, not_permitted, sender_err, store, ActorContext,
    CoordResult, CoordinationDomain, CoordinationEvent, StoredCoordinationEvent,
};
use handoff::api::coordination::{
    CoordinationChanged, DirectorChanged, InvitationChanged, ParticipantChanged,
};
use rusqlite::{Connection, Transaction};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashSet;

mod bot_state;
mod bots;
mod cleanup;
mod director;
mod followup;
mod invitation;
mod link;
mod memory;
mod participation;
mod proposal;
mod reconcile;
mod returns;
mod selection;
mod teams;
mod views;

const MAX_SAFE_INT: i64 = 9_007_199_254_740_991;

fn now_millis(now: &str) -> CoordResult<i64> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("核心时钟 now 必须是合法 RFC3339 时间戳。"))
}

fn check_id(value: &str, field: &str) -> CoordResult<()> {
    if value.is_empty() || value.trim() != value || value.len() > 1024 {
        return Err(invalid(format!("{field} 必须是非空且无首尾空白的引用。")));
    }
    Ok(())
}

fn check_nonnegative(value: i64, field: &str) -> CoordResult<()> {
    if !(0..=MAX_SAFE_INT).contains(&value) {
        return Err(invalid(format!("{field} 必须是非负安全整数。")));
    }
    Ok(())
}

fn trimmed(value: &str, field: &str) -> CoordResult<String> {
    let t = value.trim();
    if t.is_empty() {
        return Err(invalid(format!("{field} 去除首尾空白后不能为空。")));
    }
    Ok(t.to_string())
}

fn dedup_ids(items: &[String], field: &str) -> CoordResult<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        check_id(item, field)?;
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    Ok(out)
}

pub(crate) fn principal_key(actor: &ActorContext) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        actor.source_id, actor.account_id, actor.profile_id, actor.actor_kind, actor.user_id
    )
}

enum Dedup<T> {
    None,
    Replay(T),
}

fn dedup_check<T: DeserializeOwned>(
    db: &Connection,
    actor: &ActorContext,
    action: &str,
    request_id: &str,
    params: &str,
) -> CoordResult<Dedup<T>> {
    check_id(request_id, "requestId")?;
    match journal::request(db, request_id).map_err(db_err)? {
        None => Ok(Dedup::None),
        Some(row) => decode_replay(
            &row,
            action,
            &principal_key(actor),
            params,
            "同一 requestId 已绑定其他主体、动作或参数，不返回旧结果。",
        )
        .map(Dedup::Replay),
    }
}

// Never deserialize a stored response until its owner, action and exact
// parameters have been checked, including after a bridge call.
fn decode_replay<T: DeserializeOwned>(
    row: &journal::RequestRow,
    action: &str,
    principal: &str,
    params: &str,
    mismatch: &str,
) -> CoordResult<T> {
    if row.action != action || row.principal_key != principal || row.params != params {
        return Err(conflict(mismatch));
    }
    serde_json::from_str(&row.result_json).map_err(db_err)
}

fn dedup_put<T: Serialize>(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    action: &str,
    request_id: &str,
    params: &str,
    result: &T,
    now: &str,
) -> CoordResult<()> {
    let result_json = serde_json::to_string(result).map_err(db_err)?;
    journal::request_insert(
        tx,
        request_id,
        &journal::RequestRow {
            action: action.to_string(),
            principal_key: principal_key(actor),
            params: params.to_string(),
            result_json,
        },
        now,
    )
    .map_err(db_err)
}

fn fingerprint<T: Serialize>(value: &T) -> CoordResult<String> {
    serde_json::to_string(value).map_err(db_err)
}

fn emit_participant(
    tx: &Transaction<'_>,
    kind: &str,
    target_ref: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = ParticipantChanged {
        event_id: event_id.clone(),
        kind: kind.to_string(),
        target_ref: target_ref.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    journal::event_insert(tx, &event_id, "ParticipantChanged", &payload, at).map_err(db_err)
}

fn emit_director(
    tx: &Transaction<'_>,
    user_id: &str,
    scope_ref: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = DirectorChanged {
        event_id: event_id.clone(),
        user_id: user_id.to_string(),
        scope_ref: scope_ref.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    journal::event_insert(tx, &event_id, "DirectorChanged", &payload, at).map_err(db_err)
}

fn emit_proposal(
    tx: &Transaction<'_>,
    proposal_id: &str,
    revision: i64,
    state: &str,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = CoordinationChanged {
        event_id: event_id.clone(),
        proposal_id: proposal_id.to_string(),
        revision,
        state: state.to_string(),
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    journal::event_insert(tx, &event_id, "CoordinationChanged", &payload, at).map_err(db_err)
}

fn emit_invitation(
    tx: &Transaction<'_>,
    proposal_id: &str,
    user_id: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = InvitationChanged {
        event_id: event_id.clone(),
        proposal_id: proposal_id.to_string(),
        user_id: user_id.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    journal::event_insert(tx, &event_id, "InvitationChanged", &payload, at).map_err(db_err)
}

fn check_plan_actor(
    actor: &ActorContext,
    expected_principal: &str,
    permission: &str,
) -> CoordResult<()> {
    if !actor.verified || principal_key(actor) != expected_principal || !actor.has(permission) {
        return Err(not_permitted(
            "当前主体或有效权限与三段式预检冻结主体不一致。",
        ));
    }
    Ok(())
}

impl CoordinationDomain<'_> {
    fn begin_tx<'d>(&self, db: &'d Connection) -> CoordResult<Transaction<'d>> {
        init(db).map_err(db_err)?;
        db.unchecked_transaction().map_err(db_err)
    }

    fn require_actor(&self, actor: &ActorContext, permission: &str) -> CoordResult<()> {
        if !actor.verified || actor.user_id.trim().is_empty() || actor.source_id.trim().is_empty() {
            return Err(sender_err());
        }
        if !actor.has(permission) {
            return Err(hidden());
        }
        if actor.actor_kind == "user" && self.facts.verified_user(&actor.user_id).is_none() {
            return Err(sender_err());
        }
        Ok(())
    }

    fn require_human(&self, actor: &ActorContext, permission: &str) -> CoordResult<()> {
        self.require_actor(actor, permission)?;
        if actor.actor_kind != "user" || self.facts.verified_user(&actor.user_id).is_none() {
            return Err(hidden());
        }
        Ok(())
    }

    fn live_bot(&self, db: &Connection, bot_id: &str) -> CoordResult<store::bots::BotRow> {
        store::bots::bot(db, bot_id)
            .map_err(db_err)?
            .ok_or_else(hidden)
    }

    /// Events persisted in the caller's transaction; exact four contract
    /// kinds and exact field sets (no body, reason or memory content).
    pub fn events(&self, db: &Connection) -> CoordResult<Vec<StoredCoordinationEvent>> {
        init(db).map_err(db_err)?;
        let rows = journal::event_rows(db).map_err(db_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for (seq, kind, payload) in rows {
            let event = match kind.as_str() {
                "ParticipantChanged" => CoordinationEvent::ParticipantChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "DirectorChanged" => CoordinationEvent::DirectorChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "CoordinationChanged" => CoordinationEvent::CoordinationChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                "InvitationChanged" => CoordinationEvent::InvitationChanged(
                    serde_json::from_str(&payload).map_err(db_err)?,
                ),
                other => return Err(invalid(format!("未知协调事件类别 {other}"))),
            };
            out.push(StoredCoordinationEvent { seq, event });
        }
        Ok(out)
    }
}
