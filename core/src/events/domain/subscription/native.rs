//! 原生通知只交付引用，不建立 Chat 行、查询或写权。Harness 独占外部句柄。
//! 复用订阅和进度表，空 query_id 不会命中任何合法的本地视图查询。
use super::super::{current_log_head, ingest::content_fingerprint, reset};
use super::{db_err, load_sub, store, DResult, EventsDomain, Failure, Reader};
use handoff::api::events::ReadViewChanges;
use rusqlite::{params, OptionalExtension};
use serde_json::json;

/// Trusted adapter metadata captured at subscription time, never inferred
/// from the currently visible thread. Only opaque references may cross.
pub struct NativeNotification<'a> {
    pub subscription_id: &'a str,
    pub generation: i64,
    pub event_id: &'a str,
    pub content_ref: &'a str,
}

fn valid_reference(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with(['.', '/'])
        && !value.starts_with("sk-")
        && !value.contains("..")
        && !value.contains("//")
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || "-_.:/@+".contains(ch))
}

#[derive(PartialEq)]
pub(crate) struct NativeBinding {
    pub session_id: String,
    pub native_key: String,
    pub generation: i64,
    pub revision: i64,
    pub expires: i64,
    pub session_revision: i64,
    pub host_revision: i64,
}

impl EventsDomain<'_> {
    pub(crate) fn native_owner(&self, reader: &Reader, id: &str) -> DResult<()> {
        let sub = load_sub(self.db, id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        if sub.query_id.is_empty()
            && sub.belongs_to(
                reader,
                self.native_purpose.as_deref().ok_or(Failure::Denied)?,
            )
        {
            Ok(())
        } else {
            Err(Failure::Denied)
        }
    }

    fn native_cursor(
        &self,
        reader: &Reader,
        id: &str,
        binding: &NativeBinding,
        replay_until: Option<&str>,
    ) -> DResult<String> {
        let sub = load_sub(self.db, id)
            .map_err(db_err)?
            .ok_or(Failure::Closed)?;
        if !sub.query_id.is_empty()
            || !sub.belongs_to(
                reader,
                self.native_purpose.as_deref().ok_or(Failure::Denied)?,
            )
        {
            return Err(Failure::Denied);
        }
        let (session, version, host_revision, until): (String, i64, i64, String) =
            serde_json::from_str(&sub.spec).map_err(db_err)?;
        if replay_until.is_some_and(|requested| requested != until) {
            return Err(Failure::Conflict("重放订阅的原始截止时间不一致".into()));
        }
        if sub.state != "live"
            || sub.auth_revision != binding.revision
            || session != binding.session_id
            || version != binding.session_revision
            || host_revision != binding.host_revision
            || sub.generation != self.generation()?
            || sub.query_epoch != binding.generation
            || self.now >= sub.expires_epoch
        {
            return Err(Failure::Closed);
        }
        self.db
            .query_row(
                "SELECT cursor_id FROM events_subscription_progress WHERE subscription_id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?
            .ok_or(Failure::Closed)
    }

    fn next_native_cursor(&self) -> DResult<String> {
        let seq = store::next_meta(self.db, "cursor_seq").map_err(db_err)?;
        Ok(format!("native-cur-{seq}"))
    }

    // Caller holds the same immediate transaction as the live authority check.
    pub(crate) fn open_native(
        &self,
        reader: &Reader,
        id: &str,
        binding: &NativeBinding,
        replay: bool,
        requested_until: &str,
    ) -> DResult<ReadViewChanges> {
        let cursor = if replay {
            // A recorded Harness outcome alone can never recreate progress.
            self.native_cursor(reader, id, binding, Some(requested_until))?
        } else {
            let cursor = self.next_native_cursor()?;
            self.db
                .execute(
                    "INSERT INTO events_subscriptions(
                    id, archive, principal, account, scope, purpose, entry, query_id, spec,
                    auth_revision, generation, query_epoch, state, expires_epoch, expires_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'NativeSession','',?7,?8,?9,?10,'live',?11,?12)",
                    params![
                        id,
                        reader.archive,
                        reader.principal,
                        reader.account,
                        reader.scope,
                        self.native_purpose.as_deref().ok_or(Failure::Denied)?,
                        json!([
                            binding.session_id,
                            binding.session_revision,
                            binding.host_revision,
                            requested_until
                        ])
                        .to_string(),
                        binding.revision,
                        self.generation()?,
                        binding.generation,
                        binding.expires,
                        store::rfc3339(binding.expires)
                    ],
                )
                .map_err(db_err)?;
            self.db
                .execute(
                    "INSERT INTO events_subscription_progress(subscription_id, cursor_id, position)
                         VALUES(?1,?2,0)",
                    params![id, cursor],
                )
                .map_err(db_err)?;
            cursor
        };
        Ok(ReadViewChanges {
            subscription_id: id.into(),
            change_cursor_id: cursor,
        })
    }

    pub(crate) fn deliver_native(
        &self,
        reader: &Reader,
        binding: &NativeBinding,
        cursor: &ReadViewChanges,
        event: &NativeNotification<'_>,
    ) -> DResult<Option<String>> {
        let id = &cursor.subscription_id;
        if self.native_cursor(reader, id, binding, None)? != cursor.change_cursor_id {
            return Err(reset("原生进度已失效"));
        }
        if event.subscription_id != id || event.generation != binding.generation {
            return Err(Failure::Denied);
        }
        if !valid_reference(event.event_id) || !valid_reference(event.content_ref) {
            return Err(Failure::Invalid("通知需要有效的事件与内容引用".into()));
        }
        // Dedup belongs to the observer and the original session, not the
        // short-lived handle. A fresh handle gets no old cursor or payload.
        let source = json!([
            "native",
            reader.principal,
            reader.scope,
            self.native_purpose.as_deref().ok_or(Failure::Denied)?,
            binding.session_id
        ])
        .to_string();
        let fingerprint = content_fingerprint(event.content_ref);
        let changed = self
            .db
            .execute(
                "INSERT INTO events_seen(archive, source, account, event_id, fingerprint, seq)
             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(archive,source,account,event_id) DO NOTHING",
                params![
                    reader.archive,
                    source,
                    reader.account,
                    event.event_id,
                    fingerprint,
                    current_log_head(self.db)?
                ],
            )
            .map_err(db_err)?;
        if changed == 0 {
            let original: String = self.db.query_row(
                "SELECT fingerprint FROM events_seen WHERE archive=?1 AND source=?2 AND account=?3 AND event_id=?4",
                params![reader.archive, source, reader.account, event.event_id], |r| r.get(0)
            ).map_err(db_err)?;
            if original != fingerprint {
                return Err(Failure::Conflict("同一原生事件对应不同引用".into()));
            }
            return Ok(None);
        }
        let next = self.next_native_cursor()?;
        if self
            .db
            .execute(
                "UPDATE events_subscription_progress SET cursor_id=?1, position=position+1
             WHERE subscription_id=?2 AND cursor_id=?3",
                params![next, id, cursor.change_cursor_id],
            )
            .map_err(db_err)?
            != 1
        {
            return Err(reset("原生进度未更新"));
        }
        Ok(Some(next))
    }
}
