//! A message revision identifies its saved ChatTarget. Never resolve a Bot
//! through its display name, the newest config, or the active window.
use rusqlite::{params, OptionalExtension, Transaction};

impl<P, W> crate::Core<P, W> {
    // Save the selection and lifecycle fence in the existing decision result.
    // A later grant binding cannot refresh it. No config or memory is copied.
    pub(crate) fn compose_bot_approval(
        &self,
        scope: &str,
    ) -> rusqlite::Result<Option<serde_json::Value>> {
        self.db.query_row(
            "SELECT t.id,t.bot_id,t.bot_config_version,x.selection,b.revision
             FROM dispatch_scope s
             JOIN chat_messages m ON m.id=s.target_id AND m.chat_id=s.origin_id
               AND CAST(m.revision AS TEXT)=s.target_version AND m.author_id=s.actor_id
             JOIN chat_chats c ON c.id=m.chat_id AND c.target_id=m.target_id
             JOIN chat_targets t ON t.id=m.target_id AND t.chat_id=c.id AND t.route_id=s.route_ref
             JOIN chat_selection x ON x.chat_id=c.id
             JOIN coordination_bot b ON b.id=t.bot_id AND b.owner_id=s.actor_id AND b.state='enabled'
             JOIN coordination_bot_config cfg ON cfg.bot_id=b.id AND cfg.version=t.bot_config_version
             WHERE s.id=?1 AND s.action='chat.send'",
            [scope],
            |r| Ok(serde_json::json!({
                "targetId": r.get::<_, String>(0)?,
                "botId": r.get::<_, String>(1)?,
                "botConfigVersion": r.get::<_, i64>(2)?,
                "selection": r.get::<_, i64>(3)?,
                "botRevision": r.get::<_, i64>(4)?,
            })),
        ).optional()
    }

    // Chat may already have pinned all three fields when serializing its
    // attempt. Only enrich an unpinned input in the registration transaction.
    // A partial or contradictory pin must fail the subsequent equality check.
    pub(crate) fn compose_freeze_chat_bot(
        &self,
        tx: &Transaction<'_>,
        request: &str,
    ) -> rusqlite::Result<Option<String>> {
        let (target, bot, version): (String, Option<String>, Option<i64>) = tx.query_row(
            "SELECT t.id,t.bot_id,t.bot_config_version FROM chat_attempts a
             JOIN chat_messages m ON m.id=a.message_id AND m.chat_id=a.chat_id
             JOIN chat_targets t ON t.id=m.target_id AND t.chat_id=a.chat_id AND t.route_id=a.route_id
             WHERE a.request_id=?1 AND a.state='unknown' AND a.writer=1 AND a.revision=0
               AND NOT EXISTS(SELECT 1 FROM chat_requests q WHERE q.request_id=a.request_id)",
            [request],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if bot.is_some() && version.is_some() {
            tx.execute(
                "UPDATE chat_attempts SET frozen=json_set(frozen,
                    '$.targetId',?2,'$.botId',?3,'$.botConfigVersion',?4)
                 WHERE request_id=?1 AND json_type(frozen,'$.targetId') IS NULL
                  AND json_type(frozen,'$.botId') IS NULL AND json_type(frozen,'$.botConfigVersion') IS NULL",
                params![request, target, bot, version],
            )?;
        }
        Ok(bot)
    }

    // Called in the registration transaction and again before each external
    // step. Editing creates a new version but leaves the selected one usable.
    // A disable/enable cycle invalidates even an otherwise identical approval.
    pub(super) fn chat_bot_current(&self, run: &str) -> bool {
        self.db.query_row(
            "SELECT EXISTS(
             SELECT 1 FROM dispatch_run d
             JOIN compose_attempt_link l ON l.run_id=d.id
             JOIN chat_attempts a ON a.request_id=l.chat_request_id
             JOIN chat_messages m ON m.id=a.message_id AND m.chat_id=a.chat_id
             JOIN chat_targets t ON t.id=m.target_id AND t.chat_id=m.chat_id AND t.bot_id=d.bot_id
             JOIN coordination_bot b ON b.id=d.bot_id AND b.owner_id=d.actor_id AND b.state='enabled'
             JOIN coordination_bot_config cfg ON cfg.bot_id=b.id AND cfg.version=t.bot_config_version
             JOIN harness_route r ON r.id=t.route_id AND r.harness_id=d.harness_id
             JOIN dispatch_request q ON q.action='DecideExecutionGrant' AND q.actor_id=d.actor_id
                AND q.source_id=d.source_id AND q.account_id=d.account_id AND q.profile_id=d.profile_id
             WHERE d.id=?1 AND d.action='chat.send' AND d.session_id IS NULL
               AND json_extract(q.params,'$.scopeId')=d.scope_id
               AND json_extract(q.params,'$.decision')='allow'
               AND json_extract(q.outcome,'$.ok.id')=d.grant_id
               AND json_extract(q.outcome,'$.chatBot.targetId')=t.id
               AND json_extract(q.outcome,'$.chatBot.botId')=b.id
               AND json_extract(q.outcome,'$.chatBot.botConfigVersion')=cfg.version
               AND json_extract(q.outcome,'$.chatBot.selection')=a.selection
               AND json_extract(q.outcome,'$.chatBot.botRevision') BETWEEN 1 AND b.revision
               AND NOT EXISTS(SELECT 1 FROM coordination_request change
                 WHERE change.action='ChangeBotState'
                   AND json_extract(change.result_json,'$.bot.id')=b.id
                   AND json_extract(change.result_json,'$.bot.revision')>json_extract(q.outcome,'$.chatBot.botRevision'))
               AND cfg.version BETWEEN 1 AND b.config_version AND trim(cfg.duty)<>''
               AND (cfg.harness_id IS NULL OR cfg.harness_id=r.harness_id)
               AND (cfg.model_ref IS NULL OR cfg.model_ref=r.model_id)
               AND r.mode='new' AND r.session_id IS NULL AND r.source_session_id IS NULL
               AND r.cutoff_id IS NULL AND json(r.material_ids)='[]' AND json(m.reference_ids)='[]'
               AND m.route_id=r.id
               AND json_extract(a.frozen,'$.targetId')=t.id
               AND json_extract(a.frozen,'$.botId')=b.id
               AND json_extract(a.frozen,'$.botConfigVersion')=cfg.version)",
            [run], |r| r.get(0),
        ).unwrap_or(false)
    }
}
