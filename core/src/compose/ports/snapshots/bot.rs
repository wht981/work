//! One immutable attribution for the callback, event, replay and rebuild paths.
//! The current Chat target, corrected message target and live Bot are mutable.
use super::{base_row, EventsSnapshotsAdapter};
use crate::{
    dispatch::ReceiptObservation,
    events::{RowFact, SourceReadRequest},
};
use rusqlite::{params, Result};

pub(super) struct Origin {
    chat: String,
    request: String,
    route: String,
    bot: String,
    version: i64,
    revision: i64,
    state: String,
    updated: String,
}

impl Origin {
    pub(super) fn stamp(&self, row: &mut RowFact) {
        row.provenance.push(format!("bot:{}", self.bot));
        row.provenance
            .push(format!("botConfigVersion:{}", self.version));
        row.version = Some(self.version.to_string());
        row.audience = vec!["Chat".into()];
    }
}

// A partial pin cannot silently turn into an ordinary conversation.
const BOT_RUNS: &str = "
 FROM dispatch_run r
 LEFT JOIN compose_attempt_link l ON l.run_id=r.id
 LEFT JOIN chat_attempts a ON a.request_id=l.chat_request_id
 WHERE (r.bot_id IS NOT NULL OR json_type(a.frozen,'$.botId') IS NOT NULL
    OR json_type(a.frozen,'$.botConfigVersion') IS NOT NULL
    OR json_type(a.frozen,'$.targetId') IS NOT NULL)";

impl EventsSnapshotsAdapter<'_> {
    pub(super) fn is_bot_run(&self, id: &str) -> Result<bool> {
        self.db.query_row(
            &format!("SELECT EXISTS(SELECT 1 {BOT_RUNS} AND r.id=?)"),
            [id],
            |r| r.get(0),
        )
    }

    pub(super) fn origin(&self, id: &str) -> Result<Origin> {
        let s = self.session;
        if s.actor_kind != "user" || s.user_id != s.actor_id || s.grant_revision < 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.db.query_row(
            "SELECT r.chat_id,a.request_id,t.route_id,t.bot_id,t.bot_config_version,
                    r.revision,r.state,coalesce(r.checked_at,r.created_at)
             FROM dispatch_run r
             JOIN compose_attempt_link l ON l.run_id=r.id AND l.dispatch_request_id=r.request_id
               AND l.scope_id=r.scope_id AND l.grant_id=r.grant_id
             JOIN chat_attempts a ON a.request_id=l.chat_request_id
             JOIN chat_targets t ON t.id=json_extract(a.frozen,'$.targetId')
             JOIN harness_route h ON h.id=t.route_id AND h.chat_id=t.chat_id
             JOIN harness_env e ON e.id=h.harness_id
             WHERE r.id=?1 AND r.actor_id=?2 AND r.source_id=?3 AND r.account_id=?4 AND r.profile_id=?5
               AND a.principal=?6 AND h.scope_id=?7 AND a.chat_id=r.chat_id AND a.message_id=r.message_id
               AND a.generation=r.generation AND r.route_ref=t.route_id AND r.action='chat.send' AND a.route_id=t.route_id
               AND t.chat_id=r.chat_id AND t.bot_id=r.bot_id AND length(trim(t.bot_id))>0
               AND t.bot_config_version>0 AND h.harness_id=r.harness_id AND h.generation=r.generation
               AND e.source_id=r.source_id AND e.account_id=r.account_id AND e.profile_id=r.profile_id
               AND json_type(a.frozen,'$.botConfigVersion')='integer'
               AND json_extract(a.frozen,'$.botConfigVersion')=t.bot_config_version
               AND json_type(a.frozen,'$.botId')='text' AND json_type(a.frozen,'$.targetId')='text'
               AND json_extract(a.frozen,'$.botId')=r.bot_id
               AND json_extract(a.frozen,'$.requestId')=a.request_id
               AND json_extract(a.frozen,'$.chatId')=r.chat_id
               AND json_extract(a.frozen,'$.messageId')=r.message_id
               AND CAST(json_extract(a.frozen,'$.messageRevision') AS TEXT)=r.target_version
               AND json_extract(a.frozen,'$.sourceId')=r.source_id
               AND json_extract(a.frozen,'$.accountId')=r.account_id
               AND json_extract(a.frozen,'$.profileId')=r.profile_id
               AND json_extract(a.frozen,'$.harnessId')=r.harness_id
               AND json_extract(a.frozen,'$.modelId')=h.model_id
               AND json_extract(a.frozen,'$.routeId')=t.route_id
               AND json_extract(a.frozen,'$.thread')=r.route_ref
               AND json_extract(a.frozen,'$.generation')=r.generation
               AND json_extract(a.frozen,'$.selection')=a.selection
               AND NOT EXISTS(SELECT 1 FROM chat_tombstones WHERE id=r.chat_id)
               AND EXISTS(SELECT 1 FROM chat_requests q WHERE q.action='CreateChat'
                   AND q.principal=a.principal AND json_extract(q.result,'$.chat.id')=r.chat_id)",
            params![
                id, s.actor_id, s.source_id, s.account_id, s.profile_id,
                crate::chat::principal_key(&s.chat_auth()), s.scope
            ],
            |row| Ok(Origin {
                chat: row.get(0)?,
                request: row.get(1)?,
                route: row.get(2)?,
                bot: row.get(3)?,
                version: row.get(4)?,
                revision: row.get(5)?,
                state: row.get(6)?,
                updated: row.get(7)?,
            }),
        )
    }

    fn bot_row(&self, id: &str) -> Result<RowFact> {
        let origin = self.origin(id)?;
        let mut row = base_row(
            format!("Run:{id}"),
            "Run",
            id.into(),
            origin.revision,
            Some(origin.updated.clone()),
            format!("run {id} {}", origin.state),
            vec!["progress".into()],
            Some(origin.chat.clone()),
            Some(self.session.scope.clone()),
        );
        row.provenance.push(format!("run:{id}"));
        row.provenance.push(format!("route:{}", origin.route));
        origin.stamp(&mut row);
        Ok(row)
    }

    pub(super) fn bot_event(&self, id: &str, req: &SourceReadRequest) -> Option<RowFact> {
        super::super::EventsAccessAdapter::read_authority(self.db, self.session)?;
        let payload: String = self
            .db
            .query_row(
                "SELECT payload FROM dispatch_event WHERE event_id=? AND kind=? AND revision=?",
                params![req.event_id, req.kind, req.revision],
                |r| r.get(0),
            )
            .ok()?;
        if serde_json::from_str::<serde_json::Value>(&payload).ok()? != req.payload {
            return None;
        }
        let row = self.bot_row(id).ok()?;
        (row.revision >= req.revision).then_some(row)
    }

    pub(super) fn bot_history(&self, chat: &str) -> Result<Vec<RowFact>> {
        let mut stmt = self
            .db
            .prepare(&format!("SELECT r.id {BOT_RUNS} AND r.chat_id=?"))?;
        let ids = stmt.query_map([chat], |r| r.get::<_, String>(0))?;
        ids.map(|id| self.bot_row(&id?)).collect()
    }

    pub(in crate::compose::ports) fn permits_run(&self, chat: &str, fact: &RowFact) -> bool {
        self.bot_row(&fact.source_id).is_ok_and(|row| {
            row.anchor_id.as_deref() == Some(chat)
                && row.row_id == fact.row_id
                && row.provenance == fact.provenance
                && row.version == fact.version
                && row.revision >= fact.revision
        })
    }
}

impl EventsSnapshotsAdapter<'_> {
    // The adapter must present the exact observation already accepted by Dispatch.
    // Neither a native event id by itself nor the currently selected target suffices.
    pub(in crate::compose) fn bot_inbound(
        &self,
        obs: &ReceiptObservation,
        text: &str,
        now: i64,
    ) -> Option<(String, crate::chat::RegisterInbound)> {
        let origin = self.origin(&obs.run_id).ok()?;
        let id: String = self.db.query_row(
            "SELECT p.id FROM dispatch_receipt p
             JOIN dispatch_run r ON r.id=p.run_id AND r.target_version=p.target_version
               AND r.source_id=p.source_id AND r.account_id=p.account_id AND r.profile_id=p.profile_id
             JOIN dispatch_grant g ON g.id=r.grant_id AND g.revoked=0
             WHERE r.id=?1 AND p.source_id=?2 AND p.account_id=?3 AND p.profile_id=?4
               AND r.route_ref=?5 AND r.generation=?6 AND p.target_version=?7
               AND p.native_object=?8 AND p.native_run_id IS ?9 AND p.event_id=?10
               AND p.evidence_id=?11 AND p.observed_at=?12 AND p.kind=?13
               AND p.kind IN ('progress','succeeded','failed','interrupted')
               AND (?14 IS NULL OR p.run_revision-1=?14) AND p.run_revision<=r.revision
               AND EXISTS(SELECT 1 FROM dispatch_read_grant d WHERE d.source_id=r.source_id
                 AND d.account_id=r.account_id AND d.profile_id=r.profile_id
                 AND d.revoked=0 AND d.expires_at_ms>?15)",
            params![
                obs.run_id, obs.source_id, obs.account_id, obs.profile_id, obs.route_id,
                obs.generation, obs.target_version, obs.native_object_id, obs.native_run_id,
                obs.event_id, obs.evidence_id, obs.observed_at, obs.kind, obs.run_revision,
                super::super::now_ms_of(now)
            ],
            |row| row.get(0),
        ).ok()?;
        let reference = format!("bot-reply:{id}");
        Some((
            origin.request,
            crate::chat::RegisterInbound {
                request_id: reference.clone(),
                chat_id: origin.chat,
                source: "native".into(),
                author_id: Some(origin.bot),
                source_run_id: Some(obs.run_id.clone()),
                source_ref: Some(reference),
                text: Some(text.into()),
                reference_ids: Vec::new(),
            },
        ))
    }
}
