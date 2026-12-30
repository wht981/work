use super::d_err;
use super::EventsAccessAdapter;
use super::EventsSnapshotsAdapter;
use super::SessionPrincipal;
use crate::events::EventsDomain;
use crate::events::Failure as EventsFailure;
use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use crate::events::{MessageStream, NativeBinding, NativeNotification, ViewPageResult};
use crate::harness::{HarnessPort, NativeKey, SubscriptionView};
use handoff::api::events::CancelView;
use handoff::api::events::QueryView;
use handoff::api::events::ReadViewChanges;
use handoff::api::events::RebuildView;
use handoff::api::events::SubscribeView;
use handoff::api::events::ViewQuery;
use handoff::api::events::ViewSubscription;
use handoff::api::{code, harness::SubscribeNativeSession, ApiError};
use rusqlite::params;
use rusqlite::OptionalExtension;
use rusqlite::{Transaction, TransactionBehavior};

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
            serde_json::json!([
                session.purpose,
                session.source_id,
                session.profile_id,
                session.user_id,
                session.actor_kind
            ])
            .to_string(),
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
            if events.iter().any(|e| {
                matches!(
                    e.kind.as_str(),
                    "MessageSaved" | "RunChanged" | "ReceiptRecorded"
                )
            }) {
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

fn native_error(failure: EventsFailure) -> ApiError {
    failure
        .api_error("SubscribeNativeSession")
        .unwrap_or_else(|| {
            ApiError::new(
                code::SESSION_UNAVAILABLE,
                "原订阅已停止。",
                None,
                &["显式重新订阅"],
            )
        })
}

impl<P, W> crate::Core<P, W> {
    /// Explicitly open an observation. A history read or a local SubscribeView
    /// cannot create this binding. A replay can only recover live progress.
    pub fn compose_subscribe_native_session(
        &mut self,
        session: &SessionPrincipal,
        port: &mut dyn HarnessPort,
        now: &str,
        action: &SubscribeNativeSession,
    ) -> Result<(SubscriptionView, ReadViewChanges), ApiError> {
        let at = self.native_seconds(now).map_err(native_error)?;
        let initial = EventsAccessAdapter::for_core(self, session, at)
            .native_binding(&action.session_id)
            .map_err(native_error)?;
        let requested = self.native_seconds(&action.until).map_err(native_error)?;
        let mut bounded = action.clone();
        if requested >= session.grant_expires_at {
            bounded.until = crate::chat::iso8601(session.grant_expires_at);
        }
        let view = self.harness_subscribe_session(port, now, &bounded)?;
        let id = &view.subscription_id;
        if view.replayed {
            self.with_events(session, at, |d| d.native_owner(&session.reader(), id))
                .map_err(native_error)?;
        }
        let result = self.with_live_native(session, port, now, id, |domain, binding| {
            if binding != &initial {
                return Err(EventsFailure::Closed);
            }
            domain.open_native(&session.reader(), id, binding, view.replayed, &action.until)
        });
        if result.is_err() && !view.replayed {
            // A failed local registration must not leave a new wire active.
            self.harness_cancel_subscription(port, id)?;
        }
        Ok((view, result.map_err(native_error)?))
    }

    /// The callback supplies the original subscription, key and generation.
    /// Never infer these from the selected window. No execution port is used.
    pub fn compose_deliver_native_event(
        &mut self,
        session: &SessionPrincipal,
        port: &mut dyn HarnessPort,
        now: &str,
        cursor: &mut ReadViewChanges,
        key: &NativeKey,
        event: &NativeNotification<'_>,
    ) -> Result<Option<String>, EventsFailure> {
        if cursor.subscription_id != event.subscription_id {
            return Err(EventsFailure::Denied);
        }
        self.with_events(session, 0, |d| {
            d.native_owner(&session.reader(), event.subscription_id)
        })?;
        let next = self.with_live_native(
            session,
            port,
            now,
            event.subscription_id,
            |domain, binding| {
                if key.encode() != binding.native_key {
                    return Err(EventsFailure::Denied);
                }
                domain.deliver_native(&session.reader(), binding, cursor, event)
            },
        )?;
        Ok(next.map(|id| {
            cursor.change_cursor_id = id;
            event.content_ref.to_owned()
        }))
    }

    /// Clear local progress first. Repeated cancellation may still release a
    /// pending external handle after a previous local-only CancelView.
    pub fn compose_cancel_native_session(
        &mut self,
        session: &SessionPrincipal,
        port: &mut dyn HarnessPort,
        action: &CancelView,
    ) -> Result<bool, EventsFailure> {
        let id = &action.subscription_id;
        self.with_events(session, 0, |d| {
            d.native_owner(&session.reader(), id)?;
            d.cancel_view(&session.reader(), action)
        })?;
        self.harness_cancel_subscription(port, id)
            .map_err(|e| d_err(e.reason))
    }

    // Harness owns deadlines, current selection, capability and release.
    // The data version bridges its transaction and our immediate write: a
    // concurrent commit requires a fresh poll, never a speculative delivery.
    fn with_live_native<T>(
        &mut self,
        session: &SessionPrincipal,
        port: &mut dyn HarnessPort,
        now: &str,
        id: &str,
        f: impl FnOnce(&EventsDomain<'_>, &NativeBinding) -> Result<T, EventsFailure>,
    ) -> Result<T, EventsFailure> {
        let version = self.native_data_version()?;
        let state = self
            .harness_poll_subscription(port, id, now)
            .map_err(|e| d_err(e.reason))?;
        let at = self.native_seconds(now)?;
        let result = self.with_events(session, at, |domain| {
            if state != "active" {
                return Err(EventsFailure::Closed);
            }
            let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
                .map_err(|e| d_err(e.to_string()))?;
            if self.native_data_version()? != version {
                return Err(d_err("订阅核对期间记录已变化，请重新核对"));
            }
            let session_id: String = tx
                .query_row(
                    "SELECT session_id FROM harness_subscription
                 WHERE id=?1 AND state='active' AND length(trim(handle))>0",
                    [id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| d_err(e.to_string()))?
                .ok_or(EventsFailure::Closed)?;
            let binding = EventsAccessAdapter::for_core(self, session, at)
                .native_binding(&session_id)
                .map_err(|e| match e {
                    EventsFailure::Denied => EventsFailure::Closed,
                    other => other,
                })?;
            let value = f(domain, &binding)?;
            tx.commit().map_err(|e| d_err(e.to_string()))?;
            Ok(value)
        });
        if matches!(result, Err(EventsFailure::Closed)) {
            self.compose_cancel_view(
                session,
                at,
                &CancelView {
                    subscription_id: id.into(),
                },
            )?;
            self.harness_cancel_subscription(port, id)
                .map_err(|e| d_err(e.reason))?;
        }
        result
    }

    // The host uses whole UTC seconds. Validate before shortening a request
    // so the cap cannot turn a malformed deadline into a valid subscription.
    // Keep the original fractional timestamp for Harness millisecond checks.
    fn native_seconds(&self, value: &str) -> Result<i64, EventsFailure> {
        let invalid = || EventsFailure::Invalid("原生订阅需要有效的 RFC3339 时刻".into());
        let (local, tail) = value.split_at_checked(19).ok_or_else(invalid)?;
        let zone = if let Some(fraction) = tail.strip_prefix('.') {
            let n = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return Err(invalid());
            }
            &fraction[n..]
        } else {
            tail
        };
        let offset = match zone.as_bytes() {
            b"Z" => 0,
            [sign @ (b'+' | b'-'), a, b, b':', c, d]
                if [a, b, c, d].iter().all(|v| v.is_ascii_digit()) =>
            {
                let hours = (a - b'0') * 10 + (b - b'0');
                let minutes = (c - b'0') * 10 + (d - b'0');
                if hours > 23 || minutes > 59 {
                    return Err(invalid());
                }
                (i64::from(hours) * 3600 + i64::from(minutes) * 60)
                    * if *sign == b'+' { 1 } else { -1 }
            }
            _ => return Err(invalid()),
        };
        let secs: i64 = self
            .db
            .query_row(
                "SELECT unixepoch(?1) WHERE strftime('%Y-%m-%dT%H:%M:%S', ?1, '+0 seconds')=?1",
                [local],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| d_err(e.to_string()))?
            .ok_or_else(invalid)?;
        Ok(secs - offset)
    }

    fn native_data_version(&self) -> Result<i64, EventsFailure> {
        self.db
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(|e| d_err(e.to_string()))
    }
}

impl<P, W> crate::Core<P, W> {
    /// Trusted adapter only. One retained fragment per already recorded progress
    /// or terminal receipt. Chat owns message sequencing, conflicts and replay.
    /// The caller delivers its MessageSaved notification through the usual stream.
    pub fn compose_register_bot_reply(
        &self,
        session: &SessionPrincipal,
        now: i64,
        observation: &crate::dispatch::ReceiptObservation,
        text: &str,
    ) -> Result<crate::chat::SaveMessageResult, ApiError> {
        session.require("read")?;
        session.require("write")?;
        session.require("external_read")?;
        if !session.online || now >= session.grant_expires_at {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "当前会话不可接收回复。",
                None,
                &[],
            ));
        }
        let mismatch = || {
            ApiError::new(
                code::TARGET_MISMATCH,
                "无法核对原 Bot 运行、读权和回执。",
                None,
                &[],
            )
        };
        let (request, inbound) = EventsSnapshotsAdapter::for_core(self, session)
            .bot_inbound(observation, text, now)
            .ok_or_else(mismatch)?;
        let run = self
            .execution_read_run(
                &session.dispatch_caller(&session.source_id),
                &handoff::api::execution::ReadRun {
                    run_id: Some(observation.run_id.clone()),
                    message_id: None,
                    request_id: None,
                },
            )?
            .runs
            .into_iter()
            .find(|r| r.id == observation.run_id && r.bot_id == inbound.author_id)
            .ok_or_else(mismatch)?;
        self.with_chat(session, now, None, None, |chat| {
            chat.register_inbound_with_origin(
                &session.chat_auth(),
                &inbound,
                Some((&request, &run)),
            )
        })
    }
}
