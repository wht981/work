//! #73 / P2-L 查询、事件与权限变化同步核心模块。
//!
//! 实现 `design/api/domains/events/contract.json` 全部五个动作：
//! QueryView、SubscribeView、ReadViewChanges、CancelView、RebuildView。
//! 公共对象/动作/事件类型复用 `handoff::api::events`，不另建公共契约类型。
//!
//! 模块只写同一 Core SQLite 连接上的 `events_*` 派生投影/日志/游标/订阅/
//! 去重台账；来源事实经 [`SnapshotReadPort`] 窄只读端口在鉴权后重读，
//! 不跨库写其他权威域表。幂等 DDL 由 [`init`] 提供，供 #74 在接入事务内
//! 调用。F9 分类张力与语义边界见 README 与 `domain.rs` 顶部说明。
mod domain;
mod store;
#[cfg(test)]
mod tests;

pub use domain::NativeNotification;
pub(crate) use domain::{link_anchor_row_key, link_key, NativeBinding};
pub use domain::{
    AccessGrant, AllowAllAccess, ChangeBatchResult, EpochChange, EventsDomain, Failure,
    IncomingEvent, IngestOutcome, LinkFact, LinkReadRequest, MessageStream, PairRead,
    ProjectionReadRequest, QuarantineEntry, Reader, RowFact, RowsRead, SnapshotReadPort,
    SourceReadRequest, ViewAccessPort, ViewPageResult,
};

/// 幂等初始化全部 `events_*` 表；可重复调用。正式环境已由 `core/migrations/004.sql`
/// 建表，本函数保留供独立使用与兼容测试；不开第二个数据库文件或连接。
pub fn init(db: &rusqlite::Connection) -> anyhow::Result<()> {
    store::apply(db)
}
