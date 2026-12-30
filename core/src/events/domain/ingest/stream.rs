//! 单条已归属消息流。只暂存契约内的失效通知，不存消息正文或派发凭据。
//! 单个 Run 按可信端给定的顺序投递。跨 Run 的 Chat 历史流按本地消息序号复核。
use super::super::{
    db_err, invalid, load_current, normalize_event, query::load_query, reset, store, DResult,
    EventsDomain, Failure, IncomingEvent, IngestOutcome, Reader,
};
use super::{snapshot, Batch, Decision, NormalizedEnvelope};
use handoff::api::{chat::MessageSaved, events::ViewQuery};
use std::collections::BTreeMap;

const MAX_GAP: u64 = 64;

pub struct MessageStream {
    reader: Reader,
    handle_purpose: String,
    query: ViewQuery,
    query_epoch: i64,
    generation: i64,
    grant_revision: i64,
    grant_expires_at: i64,
    stream_id: String,
    closed: bool,
    next: u64,
    pending: BTreeMap<u64, NormalizedEnvelope>,
}

impl EventsDomain<'_> {
    /// 只供核心装配。调用方持有每条流的唯一实例，重开须先核对完整快照截点。
    pub(crate) fn history_stream(
        &self,
        reader: &Reader,
        query_id: &str,
        after: u64,
    ) -> DResult<MessageStream> {
        let stream = self.message_stream(reader, query_id, query_id, after)?;
        let row = load_query(self.db, &reader.archive, query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        let facts = self.collect_visible_facts(
            self.db,
            reader,
            &reader.archive,
            &stream.query,
            row.rebuilt,
        )?;
        let mut count = 0;
        for fact in facts.iter().filter(|r| r.source_kind == "Message") {
            count += 1;
            if fact.message_sequence() != Some(count) {
                return Err(reset(format!("消息历史缺口：{count}")));
            }
        }
        if count != after {
            return Err(reset("消息流起点与可见快照不符"));
        }
        Ok(stream)
    }

    pub(crate) fn message_stream(
        &self,
        reader: &Reader,
        query_id: &str,
        stream_id: &str,
        after: u64,
    ) -> DResult<MessageStream> {
        self.precheck_reader(reader)?;
        let row = load_query(self.db, &reader.archive, query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        Self::ensure_query_owner(&row, reader)?;
        let query: ViewQuery =
            serde_json::from_str(&row.spec).map_err(|_| reset("无法核对消息流的查询条件"))?;
        let grant = self.precheck_query(reader, &query)?;
        if query.scope_id != reader.scope
            || self
                .local_archive
                .as_ref()
                .is_some_and(|a| a != &reader.archive)
        {
            return Err(Failure::Denied);
        }
        if !store::non_empty(stream_id) || query.entry != "Chat" || query.mode != "progress" {
            return Err(invalid("消息流需要可信标识和 Chat 进度查询"));
        }
        Ok(MessageStream {
            reader: reader.clone(),
            handle_purpose: self.handle_purpose(reader).into(),
            query,
            query_epoch: row.epoch,
            generation: self.generation()?,
            grant_revision: grant.revision,
            grant_expires_at: grant.expires_at,
            stream_id: stream_id.into(),
            closed: false,
            next: after.checked_add(1).ok_or_else(|| reset("消息序号溢出"))?,
            pending: BTreeMap::new(),
        })
    }
}

impl MessageStream {
    pub fn gap(&self) -> Option<u64> {
        (!self.pending.is_empty()).then_some(self.next)
    }

    // 每次收包（含补洞、重放）先核对当前主体和授权，旧流不能借重授继续。
    fn check_binding(&self, domain: &EventsDomain<'_>) -> DResult<()> {
        if self.closed {
            return Err(Failure::Closed);
        }
        domain.precheck_reader(&self.reader)?;
        if domain
            .local_archive
            .as_ref()
            .is_some_and(|a| a != &self.reader.archive)
        {
            return Err(Failure::Denied);
        }
        let row = load_query(domain.db, &self.reader.archive, &self.query.id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        EventsDomain::ensure_query_owner(&row, &self.reader)?;
        let grant = domain.precheck_query(&self.reader, &self.query)?;
        if grant.revision != self.grant_revision || domain.now >= self.grant_expires_at {
            return Err(Failure::Denied);
        }
        if domain.generation()? != self.generation || row.epoch != self.query_epoch {
            return Err(reset("消息流已换代"));
        }
        Ok(())
    }

    pub(crate) fn ingest_history(
        &mut self,
        domain: &EventsDomain<'_>,
        reader: &Reader,
        sequence: u64,
        mut event: IncomingEvent,
    ) -> DResult<Vec<IngestOutcome>> {
        event.epoch.get_or_insert(self.generation);
        let query_id = self.query.id.clone();
        self.ingest(domain, reader, &query_id, sequence, event)
    }

    pub(crate) fn ingest(
        &mut self,
        domain: &EventsDomain<'_>,
        reader: &Reader,
        stream_id: &str,
        sequence: u64,
        event: IncomingEvent,
    ) -> DResult<Vec<IngestOutcome>> {
        if reader != &self.reader
            || self.handle_purpose != domain.handle_purpose(reader)
            || stream_id != self.stream_id
            || event.archive != reader.archive
            || event.account != reader.account
            || event.payload["chatId"].as_str() != Some(&self.query.anchor_id)
        {
            return Err(Failure::Denied);
        }
        let result = self
            .check_binding(domain)
            .and_then(|()| self.receive(domain, sequence, event));
        // 主体核对失败不能关掉他人的流。流自身失效后，即使重授沿用旧修订也不能复用。
        if matches!(result, Err(Failure::Denied | Failure::Reset(_))) {
            self.pending.clear();
            self.closed = true;
        }
        result
    }

    fn receive(
        &mut self,
        domain: &EventsDomain<'_>,
        sequence: u64,
        event: IncomingEvent,
    ) -> DResult<Vec<IngestOutcome>> {
        if event.epoch != Some(self.generation) {
            return Ok(vec![IngestOutcome::IgnoredOldEpoch]);
        }
        if sequence == 0 || event.kind != "MessageSaved" {
            return Err(invalid("缺少消息序号或消息保存通知"));
        }
        let normalized = normalize_event(&event)?;
        let message: MessageSaved =
            serde_json::from_value(event.payload).map_err(|_| invalid("无效的消息保存通知"))?;
        if !store::non_empty(&message.message_id) {
            return Err(invalid("消息标识不能为空"));
        }
        if sequence.saturating_sub(self.next) > MAX_GAP {
            return Err(reset(format!(
                "消息缺口超过保留范围，缺少序号 {}",
                self.next
            )));
        }

        self.enqueue(domain, sequence, normalized)
    }

    fn enqueue(
        &mut self,
        domain: &EventsDomain<'_>,
        sequence: u64,
        normalized: NormalizedEnvelope,
    ) -> DResult<Vec<IngestOutcome>> {
        let mut batch = Batch::default();
        match batch.ledger.check(domain.db, &normalized)? {
            Decision::Skip(IngestOutcome::Replayed) => {
                // 序号在 MessageSaved 信封之外。即使游标已越过两个位置，
                // 也不能把同一 Run 的终态片段当作先前增量的重放。
                let id = normalized.payload["messageId"]
                    .as_str()
                    .ok_or_else(|| invalid("消息标识缺失"))?;
                let key = format!("Message:{id}");
                let row = load_current(domain.db, &self.reader.archive, &key)?
                    .ok_or_else(|| reset("重放消息已无归属依据"))?;
                if sequence >= self.next
                    || row.row_id != key
                    || row.source_id != id
                    || row.source_kind != "Message"
                    || row.message_sequence().is_some_and(|seq| seq != sequence)
                {
                    return Err(reset("事件号已用于其它序号"));
                }
                if !domain.view_visible(&self.reader, &self.reader.archive, &self.query, &row) {
                    return Err(Failure::Denied);
                }
                return Ok(vec![IngestOutcome::Replayed]);
            }
            Decision::Skip(result) => {
                batch.outcomes.push(result);
                return batch.commit(domain.db, self.generation, domain.now);
            }
            Decision::Project(_) if sequence < self.next => {
                return Err(reset("旧序号已无可核对的去重依据"));
            }
            Decision::Project(candidate) => {
                for (seq, pending) in &self.pending {
                    if *seq != sequence && pending.event_id != normalized.event_id {
                        continue;
                    }
                    if *seq == sequence && pending.content == normalized.content {
                        return Ok(vec![IngestOutcome::Replayed]);
                    }
                    let reason = "conflicting-stream-message";
                    batch.ledger.quarantine(&candidate, reason);
                    batch.commit_quarantine(domain.db)?;
                    return Ok(vec![IngestOutcome::Quarantined {
                        reason: reason.into(),
                    }]);
                }
            }
        }
        if sequence > self.next {
            self.pending.insert(sequence, normalized);
            return Ok(vec![]);
        }
        self.flush(domain, batch, &normalized)
    }

    fn flush(
        &mut self,
        domain: &EventsDomain<'_>,
        mut batch: Batch,
        first: &NormalizedEnvelope,
    ) -> DResult<Vec<IngestOutcome>> {
        let mut next = self.next;
        let mut event = first;
        loop {
            let snapshot = snapshot::read(domain.snapshots, event)?;
            let [row] = snapshot.rows.as_slice() else {
                return Err(reset("消息快照无法唯一定位"));
            };
            if row.message_sequence().is_some_and(|seq| seq != next) {
                return Err(reset(format!("消息缺口：期望序号 {next}")));
            }
            if row.source_kind != "Message"
                || row.row_id != format!("Message:{}", row.source_id)
                || Some(row.source_id.as_str()) != event.payload["messageId"].as_str()
                || row.anchor_id.as_ref() != Some(&self.query.anchor_id)
                || row.scope_id.as_ref() != Some(&self.reader.scope)
                || row.source_revision < event.revision
            {
                return Err(reset("消息快照归属或版本不匹配"));
            }
            if !domain
                .access
                .row_permitted(&self.reader, &self.reader.archive, row)
            {
                return Err(Failure::Denied);
            }
            batch.stage_snapshot(domain.db, event, snapshot)?;
            if batch.ledger.has_conflict() {
                // 不允许以冲突事件填洞，也不提交同批中已暂存的前缀。
                batch.commit_quarantine(domain.db)?;
                return Err(reset("消息流含冲突，需重取快照"));
            }
            next = next.checked_add(1).ok_or_else(|| reset("消息序号溢出"))?;
            let Some(pending) = self.pending.get(&next) else {
                break;
            };
            event = pending;
        }
        // 失败保留原缺口。只有投影、日志、去重一并落库后才移动内存进度。
        let result = batch.commit(domain.db, self.generation, domain.now)?;
        self.next = next;
        self.pending.retain(|seq, _| *seq >= next);
        Ok(result)
    }
}
