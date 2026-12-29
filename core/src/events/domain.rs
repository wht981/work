//! 模块 14 核心：查询视图、事件回放投影、游标、订阅与权限变化同步。
//!
//! 设计依据 `design/api/domains/events/`（#48）与正式公共类型
//! `handoff::api::events`（ADR 0009 镜像）。公共对象/事件/动作类型全部复用
//! `handoff::api`，本模块不另建第二套公共类型；下面定义的 `Reader`、
//! `RowFact`、`IncomingEvent`、端口 trait 等是核心内部/端口适配类型。
//!
//! F9 分类张力（`events-read-mutates`）：contract.json 把五个动作都标为
//! `read/read`。含义是“不写业务事实、无外部副作用”，但 QueryView 会登记
//! 查询与游标，SubscribeView/CancelView/RebuildView 会创建、取消或重建
//! 视图派生状态。因此它们仍按写事务实现：SubscribeView 使用 requestId
//! 幂等键，同号异参 `conflict`，已关闭 `closed`；重放不重复建订阅；
//! RebuildView 在影子构建完成后同一事务原子切换并关闭旧订阅。此张力
//! 供 #74 契约核对。
//!
//! 事件信封差异：`ViewChanged` 身份字段为 `id`（其余 `eventId`）；
//! 时间戳分别可能为 `occurredAt`/`at`/`recordedAt` 或缺失。内部显式
//! 映射并保留缺失时间戳为 `None`，绝不伪造当前时间或填 0 排序。
//!
//! 权威状态边界：本模块只写 `events_*` 派生投影/日志/游标/订阅/去重
//! 台账；任务关联与外部来源事实经 [`SnapshotReadPort`] 获准重读，绝不
//! 直接跨库写其他领域表，也不把事件载荷当作业务事实。
use super::store;

mod access;
mod cursor;
mod envelope;
mod failure;
mod ingest;
mod maintenance;
mod ports;
mod query;
mod subscription;
pub(crate) use subscription::NativeBinding;
pub use subscription::NativeNotification;
mod visibility;

#[cfg(test)]
pub(crate) use envelope::envelope_mapping;
pub(crate) use envelope::normalize_event;
use failure::{db_err, invalid, reset};

pub use failure::{DResult, Failure};
use ingest::Batch;
pub use ingest::MessageStream;
pub(crate) use ingest::{link_anchor_row_key, link_key};
pub use ports::{
    AccessGrant, AllowAllAccess, ChangeBatchResult, EpochChange, IncomingEvent, IngestOutcome,
    LinkFact, LinkReadRequest, PairRead, ProjectionReadRequest, QuarantineEntry, Reader, RowFact,
    RowsRead, SnapshotReadPort, SourceReadRequest, ViewAccessPort, ViewPageResult,
};
use rusqlite::{Connection, OptionalExtension};

/// 事件/查询核心。`db` 复用 Core 的同一连接；不开第二连接或数据库。
pub struct EventsDomain<'c> {
    db: &'c Connection,
    access: &'c dyn ViewAccessPort,
    snapshots: &'c dyn SnapshotReadPort,
    now: i64,
    cursor_ttl: i64,
    subscription_ttl: i64,
    local_archive: Option<String>,
    handle_binding: Option<String>,
    native_purpose: Option<String>,
}

impl<'c> EventsDomain<'c> {
    pub fn new(
        db: &'c Connection,
        access: &'c dyn ViewAccessPort,
        snapshots: &'c dyn SnapshotReadPort,
    ) -> Self {
        Self {
            db,
            access,
            snapshots,
            now: 0,
            cursor_ttl: 60,
            subscription_ttl: 120,
            local_archive: None,
            handle_binding: None,
            native_purpose: None,
        }
    }

    pub(crate) fn bind_handles(&mut self, binding: String, native_purpose: String) {
        self.native_purpose = Some(native_purpose);
        self.handle_binding = Some(binding);
    }

    fn handle_purpose<'a>(&'a self, reader: &'a Reader) -> &'a str {
        self.handle_binding.as_deref().unwrap_or(&reader.purpose)
    }

    pub fn set_now(&mut self, now: i64) {
        self.now = now;
    }

    pub fn set_cursor_ttl(&mut self, secs: i64) {
        self.cursor_ttl = secs.max(0);
    }

    pub fn set_subscription_ttl(&mut self, secs: i64) {
        self.subscription_ttl = secs.max(0);
    }

    /// 单档案保护（#65 的 foreign-archive 边界）：设置后其他档案事件在入口
    /// 被拒绝且不进入本地去重空间；默认 None 支持多档案独立命名空间。
    pub fn set_local_archive(&mut self, archive: Option<String>) {
        self.local_archive = archive;
    }

    pub fn generation(&self) -> DResult<i64> {
        store::get_meta(self.db, "generation", 1).map_err(db_err)
    }

    pub fn retention_floor(&self) -> DResult<i64> {
        store::get_meta(self.db, "retention_floor", 0).map_err(db_err)
    }

    /// 可信核心事件回放入口。批次内所有事件按到达顺序处理，快照重读在
    /// SQLite 事务之前完成；任一条校验失败/快照缺失/异常时整批不写投影、
    /// 游标与去重记录。关联批次遇到冲突隔离时整批回滚并保留隔离记录，
    /// 返回 `conflict`。
    pub fn ingest_events(&mut self, events: Vec<IncomingEvent>) -> DResult<Vec<IngestOutcome>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let generation = self.generation()?;
        let mut normalized = Vec::with_capacity(events.len());
        for event in &events {
            let n = normalize_event(event)?;
            if let Some(local) = &self.local_archive {
                if &n.archive != local {
                    return Err(Failure::ForeignArchive);
                }
            }
            normalized.push(n);
        }

        let mut batch = Batch::default();
        for event in &normalized {
            batch.stage(self.db, self.snapshots, generation, event)?;
        }
        batch.commit(self.db, generation, self.now)
    }
}

fn current_log_head(conn: &Connection) -> DResult<i64> {
    let max: i64 = conn
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM events_log", [], |r| {
            r.get(0)
        })
        .map_err(db_err)?;
    let floor = store::get_meta(conn, "retention_floor", 0).map_err(db_err)?;
    Ok(max.max(floor))
}

fn load_current(conn: &Connection, archive: &str, row_id: &str) -> DResult<Option<RowFact>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT fact FROM events_current WHERE archive=?1 AND row_id=?2",
            rusqlite::params![archive, row_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match raw {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}"))),
    }
}
