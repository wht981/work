//! 同一条 Chat 事实生成增量行和重建行。只保留出处，不复制正文或原生凭据。
use super::{base_row, EventsSnapshotsAdapter};
use crate::events::{RowFact, RowsRead, SourceReadRequest};
use rusqlite::{params, Row};

// 不从当前选择推断历史路由。带 Run 的原生回复必须仍能追溯到同主体的冻结请求。
const MESSAGES: &str = "
 SELECT m.id, m.revision, m.sequence, m.created_at, m.source, m.route_id, m.source_run_id,
        m.id IN (SELECT json_extract(q.result,'$.message.id') FROM chat_requests q
                WHERE q.action IN ('SaveMessage','RegisterInbound') AND q.principal=?2
                  AND json_extract(q.result,'$.message.chatId')=?1)
        AND (m.route_id IS NULL OR EXISTS(
          SELECT 1 FROM harness_route route JOIN harness_env env ON env.id=route.harness_id
          WHERE route.id=m.route_id AND route.chat_id=m.chat_id
            AND env.source_id=?3 AND env.account_id=?5 AND env.profile_id=?6))
        AND (m.source_run_id IS NULL OR EXISTS(
          SELECT 1 FROM dispatch_run r
          JOIN compose_attempt_link l ON l.run_id=r.id AND l.dispatch_request_id=r.request_id
          JOIN chat_attempts a ON a.request_id=l.chat_request_id
          WHERE r.id=m.source_run_id AND r.chat_id=m.chat_id AND r.state<>'not_sent'
            AND r.source_id=?3 AND r.actor_id=?4 AND r.account_id=?5 AND r.profile_id=?6
            AND a.principal=?2 AND a.state<>'not_sent'
            AND (r.bot_id IS NULL OR (m.source='native' AND m.author_id=r.bot_id
              AND EXISTS(SELECT 1 FROM dispatch_receipt p WHERE p.run_id=r.id
                AND m.source_ref='bot-reply:'||p.id AND p.run_revision<=r.revision
                AND p.kind IN ('progress','succeeded','failed','interrupted')
                AND p.source_id=r.source_id AND p.account_id=r.account_id
                AND p.profile_id=r.profile_id AND p.target_version=r.target_version)))
            AND json_extract(a.frozen,'$.requestId')=l.chat_request_id
            AND json_extract(a.frozen,'$.sourceId')=r.source_id
            AND json_extract(a.frozen,'$.accountId')=r.account_id
            AND json_extract(a.frozen,'$.profileId')=r.profile_id
            AND json_extract(a.frozen,'$.chatId')=m.chat_id
            AND json_extract(a.frozen,'$.messageId')=r.message_id
            AND json_extract(a.frozen,'$.harnessId')=r.harness_id
            AND json_extract(a.frozen,'$.routeId')=m.route_id))
 FROM chat_messages m
 WHERE m.chat_id=?1 AND NOT EXISTS(SELECT 1 FROM chat_tombstones WHERE id=m.chat_id)";

impl EventsSnapshotsAdapter<'_> {
    // 共享投影、缓存和续页都要按原路由复核；当前账号的另一个来源不能借用旧归属。
    pub(in crate::compose::ports) fn permits_message(&self, chat: &str, fact: &RowFact) -> bool {
        let s = self.session;
        self.db
            .query_row(
                &format!("{MESSAGES} AND m.id=?7"),
                params![
                    chat,
                    crate::chat::principal_key(&s.chat_auth()),
                    s.source_id,
                    s.actor_id,
                    s.account_id,
                    s.profile_id,
                    fact.source_id
                ],
                |row| self.message_row(chat, row),
            )
            .is_ok_and(|current| {
                current.provenance == fact.provenance
                    && current.version == fact.version
                    && current.row_id == fact.row_id
                    && current.revision >= fact.revision
            })
    }

    fn message_row(&self, chat: &str, row: &Row<'_>) -> rusqlite::Result<RowFact> {
        if !row.get::<_, bool>(7)? {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        let id: String = row.get(0)?;
        let rev: i64 = row.get(1)?;
        let sequence: i64 = row.get(2)?;
        let source: String = row.get(4)?;
        let mut fact = base_row(
            format!("Message:{id}"),
            "Message",
            id,
            rev,
            Some(row.get(3)?),
            format!("message rev {rev}"),
            vec!["progress".into()],
            Some(chat.into()),
            Some(self.session.scope.clone()),
        );
        fact.provenance.push(format!("source:{source}"));
        fact.provenance.push(format!("sequence:{sequence}"));
        for (column, kind) in [(5, "route"), (6, "run")] {
            if let Some(value) = row.get::<_, Option<String>>(column)? {
                fact.provenance.push(format!("{kind}:{value}"));
            }
        }
        // A bare Bot label is not proof. Bound native replies were checked
        // against the original receipt and author in MESSAGES above.
        if source == "bot" {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        if let Some(run) = row.get::<_, Option<String>>(6)? {
            if self.is_bot_run(&run)? {
                self.origin(&run)?.stamp(&mut fact);
            }
        }
        Ok(fact)
    }

    pub(super) fn message_saved(&self, req: &SourceReadRequest) -> RowsRead {
        let (Some(chat), Some(id)) = (
            req.payload["chatId"].as_str(),
            req.payload["messageId"].as_str(),
        ) else {
            return RowsRead::Unavailable("消息缺口：无法定位来源".into());
        };
        let s = self.session;
        if super::super::EventsAccessAdapter::read_authority(self.db, s).is_none() {
            return RowsRead::Unavailable("读权不可用".into());
        }
        let sql = format!(
            "{MESSAGES} AND m.id=?7 AND m.revision>=?8
            AND EXISTS(SELECT 1 FROM chat_events e WHERE e.kind='MessageSaved'
                AND e.chat_id=m.chat_id AND e.message_id=m.id AND e.revision=?8 AND e.event_id=?9)"
        );
        self.db
            .query_row(
                &sql,
                params![
                    chat,
                    crate::chat::principal_key(&s.chat_auth()),
                    s.source_id,
                    s.actor_id,
                    s.account_id,
                    s.profile_id,
                    id,
                    req.revision,
                    req.event_id
                ],
                |row| self.message_row(chat, row),
            )
            .map(|fact| RowsRead::Rows(vec![fact]))
            .unwrap_or_else(|_| RowsRead::Unavailable("消息缺口：通知与来源无法核对".into()))
    }

    pub(super) fn message_history(&self, chat: &str) -> rusqlite::Result<Vec<RowFact>> {
        let s = self.session;
        let mut stmt = self
            .db
            .prepare(&format!("{MESSAGES} ORDER BY m.sequence"))?;
        let mut rows = stmt.query(params![
            chat,
            crate::chat::principal_key(&s.chat_auth()),
            s.source_id,
            s.actor_id,
            s.account_id,
            s.profile_id
        ])?;
        let mut facts = Vec::new();
        while let Some(row) = rows.next()? {
            if row.get::<_, i64>(2)? != facts.len() as i64 + 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            facts.push(self.message_row(chat, row)?);
        }
        // 最后一条消息丢失时，单看相邻序号也会误认为完整。
        let saved: i64 = self.db.query_row(
            "SELECT count(DISTINCT message_id) FROM chat_events WHERE chat_id=? AND kind='MessageSaved'",
            [chat], |r|r.get(0))?;
        if saved != facts.len() as i64 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        facts.extend(self.bot_history(chat)?);
        Ok(facts)
    }
}
