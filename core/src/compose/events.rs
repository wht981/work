use super::d_err;
use super::EventsAccessAdapter;
use super::EventsSnapshotsAdapter;
use super::SessionPrincipal;
use crate::events::EventsDomain;
use crate::events::Failure as EventsFailure;
use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use crate::events::{MessageStream, ViewPageResult};
use handoff::api::events::CancelView;
use handoff::api::events::QueryView;
use handoff::api::events::ReadViewChanges;
use handoff::api::events::RebuildView;
use handoff::api::events::SubscribeView;
use handoff::api::events::ViewQuery;
use handoff::api::events::ViewSubscription;
use rusqlite::params;
use rusqlite::OptionalExtension;

impl<P, W> crate::Core<P, W> {
    fn with_events<T>(
        &self,
        session: &SessionPrincipal,
        now: i64,
        f: impl FnOnce(&mut EventsDomain<'_>) -> Result<T, EventsFailure>,
    ) -> Result<T, EventsFailure> {
        crate::events::init(&self.db).map_err(|e| d_err(e.to_string()))?;
        let access = EventsAccessAdapter {
            db: &self.db,
            session,
            now,
        };
        let snapshots = EventsSnapshotsAdapter {
            db: &self.db,
            session,
        };
        let mut d = EventsDomain::new(&self.db, &access, &snapshots);
        d.set_now(now);
        d.set_local_archive(Some(session.archive.clone()));
        // 查询仍按原主体和用途登记。短期句柄还须核对来源、档案，不能凭同修订跨来源重放。
        d.bind_handles(
            serde_json::json!([session.purpose, session.source_id, session.profile_id]).to_string(),
        );
        f(&mut d)
    }

    pub fn compose_ingest_events(
        &self,
        session: &SessionPrincipal,
        now: i64,
        events: Vec<IncomingEvent>,
    ) -> Result<Vec<IngestOutcome>, EventsFailure> {
        self.with_events(session, now, |d| {
            if events.iter().any(|e| e.kind == "MessageSaved") {
                d.precheck_reader(&session.reader())?;
            }
            d.ingest_events(events)
        })
    }

    /// 打开已登记的 Chat 进度流。after 必须等于已核实快照的连续消息数。
    pub fn compose_message_stream(
        &self,
        session: &SessionPrincipal,
        now: i64,
        query_id: &str,
        after: u64,
    ) -> Result<MessageStream, EventsFailure> {
        self.with_events(session, now, |d| {
            d.history_stream(&session.reader(), query_id, after)
        })
    }

    /// 仅投递已保存的 MessageSaved。序号取自 Chat Message.sequence，不能用 revision 代替。
    pub fn compose_ingest_message(
        &self,
        session: &SessionPrincipal,
        now: i64,
        stream: &mut MessageStream,
        sequence: u64,
        event: IncomingEvent,
    ) -> Result<Vec<IngestOutcome>, EventsFailure> {
        self.with_events(session, now, |d| {
            stream.ingest_history(d, &session.reader(), sequence, event)
        })
    }

    pub fn compose_cancel_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &CancelView,
    ) -> Result<(), EventsFailure> {
        self.with_events(session, now, |d| d.cancel_view(&session.reader(), action))
    }

    pub fn compose_query_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &QueryView,
        query: &ViewQuery,
    ) -> Result<ViewPageResult, EventsFailure> {
        self.with_events(session, now, |d| {
            d.query_view(&session.reader(), action, query)
        })
    }

    pub fn compose_subscribe_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &SubscribeView,
        query: &ViewQuery,
    ) -> Result<ViewSubscription, EventsFailure> {
        if query.id != action.query_id {
            return Err(EventsFailure::Invalid(
                "SubscribeView.queryId 与传入 ViewQuery.id 不一致".to_string(),
            ));
        }
        // Validate caller's query matches the registered query spec before subscribing.
        let stored: Option<String> = self
            .db
            .query_row(
                "SELECT spec FROM events_queries WHERE archive=?1 AND query_id=?2",
                params![session.archive, action.query_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| d_err(e.to_string()))?;
        if let Some(spec_str) = stored {
            let spec_val: serde_json::Value =
                serde_json::from_str(&spec_str).map_err(|e| d_err(e.to_string()))?;
            let given_val = serde_json::to_value(query).map_err(|e| d_err(e.to_string()))?;
            if spec_val != given_val {
                return Err(EventsFailure::Invalid(
                    "SubscribeView 传入的查询条件与已登记查询规格不一致".to_string(),
                ));
            }
        }
        self.with_events(session, now, |d| {
            d.subscribe_view(&session.reader(), action)
        })
    }

    pub fn compose_read_view_changes(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &ReadViewChanges,
    ) -> Result<crate::events::ChangeBatchResult, EventsFailure> {
        self.with_events(session, now, |d| {
            d.read_view_changes(&session.reader(), action)
        })
    }

    pub fn compose_rebuild_view(
        &self,
        session: &SessionPrincipal,
        now: i64,
        action: &RebuildView,
    ) -> Result<ViewPageResult, EventsFailure> {
        self.with_events(session, now, |d| d.rebuild_view(&session.reader(), action))
    }
}
