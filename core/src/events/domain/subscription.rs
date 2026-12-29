//! 订阅的创建、归属与状态迁移。补读和断线操作都经 checked_subscription 核权。
mod changes;
mod native;
use super::{
    cursor::{Binding, Usage},
    db_err, invalid,
    query::load_query,
    store, AccessGrant, DResult, EventsDomain, Failure, Reader,
};
use handoff::api::events::{CancelView, SubscribeView, ViewQuery, ViewSubscription};
pub(crate) use native::NativeBinding;
pub use native::NativeNotification;
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::json;

#[derive(Clone, Debug)]
struct SubRow {
    id: String,
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    query_id: String,
    spec: String,
    auth_revision: i64,
    generation: i64,
    query_epoch: i64,
    state: String,
    expires_epoch: i64,
    expires_at: String,
}

fn load_sub(conn: &Connection, id: &str) -> rusqlite::Result<Option<SubRow>> {
    conn.query_row(
        "SELECT id, archive, principal, account, scope, purpose, query_id, spec,
                auth_revision, generation, query_epoch, state, expires_epoch, expires_at
         FROM events_subscriptions WHERE id=?1",
        [id],
        |r| {
            Ok(SubRow {
                id: r.get(0)?,
                archive: r.get(1)?,
                principal: r.get(2)?,
                account: r.get(3)?,
                scope: r.get(4)?,
                purpose: r.get(5)?,
                query_id: r.get(6)?,
                spec: r.get(7)?,
                auth_revision: r.get(8)?,
                generation: r.get(9)?,
                query_epoch: r.get(10)?,
                state: r.get(11)?,
                expires_epoch: r.get(12)?,
                expires_at: r.get(13)?,
            })
        },
    )
    .optional()
}

struct CheckedSubscription<'a> {
    tx: Transaction<'a>,
    sub: SubRow,
    query: ViewQuery,
    grant: AccessGrant,
    generation: i64,
    query_epoch: i64,
}

impl SubRow {
    fn belongs_to(&self, reader: &Reader, purpose: &str) -> bool {
        self.archive == reader.archive
            && self.principal == reader.principal
            && self.account == reader.account
            && self.scope == reader.scope
            && self.purpose == purpose
    }
}

impl EventsDomain<'_> {
    fn close_sub_tx(conn: &Connection, sub_id: &str) -> DResult<()> {
        conn.execute(
            "UPDATE events_subscriptions SET state='closed' WHERE id=?1",
            [sub_id],
        )
        .map_err(db_err)?;
        Ok(())
    }

    fn sub_binding_ok(
        &self,
        sub: &SubRow,
        reader: &Reader,
        grant: &AccessGrant,
        generation: i64,
        query_epoch: i64,
    ) -> bool {
        sub.belongs_to(reader, self.handle_purpose(reader))
            && sub.auth_revision == grant.revision
            && sub.generation == generation
            && sub.query_epoch == query_epoch
    }

    fn view_subscription(sub: &SubRow) -> ViewSubscription {
        ViewSubscription {
            id: sub.id.clone(),
            query_id: sub.query_id.clone(),
            state: sub.state.clone(),
            expires_at: sub.expires_at.clone(),
        }
    }

    fn checked_subscription(
        &self,
        reader: &Reader,
        subscription_id: &str,
    ) -> DResult<CheckedSubscription<'_>> {
        if !store::non_empty(subscription_id) {
            return Err(invalid("订阅标识不能为空"));
        }
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let Some(sub) = load_sub(self.db, subscription_id).map_err(db_err)? else {
            return Err(Failure::Denied);
        };

        if !sub.belongs_to(reader, self.handle_purpose(reader)) {
            return Err(Failure::Denied);
        }
        let qrow = load_query(self.db, &sub.archive, &sub.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        // 查询级拒绝先于状态检查：live/closed/缺失句柄统一 Denied；有效
        // 权限下 closed→Closed、缺失→Denied 的生命周期行为保留。
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        if sub.state == "closed" {
            return Err(Failure::Closed);
        }
        if !self.sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
            || self.now >= sub.expires_epoch
        {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }

        Ok(CheckedSubscription {
            tx,
            sub,
            query,
            grant,
            generation,
            query_epoch: qrow.epoch,
        })
    }

    pub fn subscribe_view(
        &mut self,
        reader: &Reader,
        action: &SubscribeView,
    ) -> DResult<ViewSubscription> {
        if !store::non_empty(&action.query_id)
            || !store::non_empty(&action.change_cursor_id)
            || !store::non_empty(&action.request_id)
        {
            return Err(invalid(
                "SubscribeView 需要非空 queryId/changeCursorId/requestId",
            ));
        }
        // 完整鉴权（身份+允许+未过期）先于任何查询/订阅/去重台账读取；
        // 身份未验证零副作用，身份已验证但撤权/过期才关闭订阅。
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let qrow = load_query(self.db, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        Self::ensure_query_owner(&qrow, reader)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let frozen = json!({
            "reader": reader,
            "binding": self.handle_purpose(reader),
            "queryId": action.query_id,
            "spec": qrow.spec,
            "changeCursorId": action.change_cursor_id,
        })
        .to_string();

        let existing = tx
            .query_row(
                "SELECT frozen, subscription_id FROM events_requests
                 WHERE principal=?1 AND request_id=?2",
                rusqlite::params![reader.principal, action.request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((existing_frozen, sub_id)) = existing {
            if existing_frozen != frozen {
                return Err(Failure::Conflict(
                    "同一 requestId 提交了不同订阅输入".to_string(),
                ));
            }
            let sub = load_sub(&tx, &sub_id)
                .map_err(db_err)?
                .ok_or(Failure::Closed)?;
            if sub.state == "closed" {
                return Err(Failure::Closed);
            }
            if !self.sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
                || self.now >= sub.expires_epoch
            {
                Self::close_sub_tx(&tx, &sub.id)?;
                tx.commit().map_err(db_err)?;
                return Err(Failure::Closed);
            }
            if sub.state != "live" && sub.state != "paused" {
                Self::close_sub_tx(&tx, &sub.id)?;
                tx.commit().map_err(db_err)?;
                return Err(Failure::Closed);
            }
            tx.commit().map_err(db_err)?;
            return Ok(Self::view_subscription(&sub));
        }

        let binding = Binding {
            reader,
            query: &query,
            spec: &qrow.spec,
            grant: &grant,
            generation,
            query_epoch: qrow.epoch,
        };
        let cursor = self.resolve(&tx, &binding, &action.change_cursor_id, Usage::Open)?;
        let seq = store::next_meta(&tx, "sub_seq").map_err(db_err)?;
        let sub_id = format!("sub-{seq}");
        let expires_epoch = self
            .now
            .saturating_add(self.subscription_ttl)
            .min(grant.expires_at);
        let expires_at = store::rfc3339(expires_epoch);
        tx.execute(
            "INSERT INTO events_subscriptions(
                id, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, state, expires_epoch, expires_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'live',?13,?14)",
            rusqlite::params![
                sub_id,
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                self.handle_purpose(reader),
                query.entry,
                query.id,
                qrow.spec,
                grant.revision,
                generation,
                qrow.epoch,
                expires_epoch,
                expires_at,
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_subscription_progress(subscription_id, cursor_id, position)
             VALUES(?1,?2,?3)",
            rusqlite::params![sub_id, cursor.id, cursor.position],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_requests(principal, request_id, frozen, subscription_id)
             VALUES(?1,?2,?3,?4)",
            rusqlite::params![reader.principal, action.request_id, frozen, sub_id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ViewSubscription {
            id: sub_id,
            query_id: action.query_id.clone(),
            state: "live".to_string(),
            expires_at,
        })
    }

    /// 取消本人订阅：重复、未知或他人的句柄对调用者同样无内容；已失去
    /// 内容权时仍允许清理自己的句柄（不要求 allowed，只核对身份可验证）。
    pub fn cancel_view(&mut self, reader: &Reader, action: &CancelView) -> DResult<()> {
        if !store::non_empty(&action.subscription_id) {
            return Err(invalid("CancelView 需要非空 subscriptionId"));
        }
        let identity = self.access.grant(reader, self.now, None);
        if !identity.identity_verified {
            return Err(Failure::Denied);
        }
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let Some(sub) = load_sub(&tx, &action.subscription_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Ok(());
        };

        let purpose = if sub.query_id.is_empty() {
            self.native_purpose.as_deref()
        } else {
            Some(self.handle_purpose(reader))
        };
        if !purpose.is_some_and(|value| sub.belongs_to(reader, value)) {
            // 他人的句柄对调用者同样无内容，不影响他人。
            tx.commit().map_err(db_err)?;
            return Ok(());
        }
        Self::close_sub_tx(&tx, &sub.id)?;
        tx.execute(
            "DELETE FROM events_batches WHERE subscription_id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_subscription_progress WHERE subscription_id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    // ---- 断线暂停/恢复（连接中断不等同于撤权/换代） --------------------

    pub fn pause_view(&mut self, reader: &Reader, subscription_id: &str) -> DResult<()> {
        let CheckedSubscription { tx, sub, .. } =
            self.checked_subscription(reader, subscription_id)?;
        if sub.state != "paused" {
            tx.execute(
                "UPDATE events_subscriptions SET state='paused' WHERE id=?1",
                [&sub.id],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn resume_view(
        &mut self,
        reader: &Reader,
        subscription_id: &str,
    ) -> DResult<ViewSubscription> {
        let CheckedSubscription { tx, sub, .. } =
            self.checked_subscription(reader, subscription_id)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='live' WHERE id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        let mut resumed = sub.clone();
        resumed.state = "live".to_string();
        tx.commit().map_err(db_err)?;
        Ok(Self::view_subscription(&resumed))
    }
}
