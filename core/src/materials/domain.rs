//! 材料域共享一个连接和已核实的主体。各动作在自己的模块中直接实现。
mod access;
mod browse;
mod catalog;
mod checkout;
mod disclose;
mod events;
mod git_inspect;
mod git_observation;
mod git_plan;
mod git_read;
mod location;
mod lookup;
mod read;
mod references;
mod register;
mod requests;
mod selection;
mod source;
mod versions;
use crate::materials::{invalid, store, AccessPort, DenyAllAccess, Failure};
pub use events::events;
use rusqlite::Connection;

pub type PortResult<T> = Result<T, Failure>;

pub const KIND_TEXT: &str = "text";
pub const KIND_BINARY: &str = "binary";
pub const DIRECTION_FORWARD: &str = "forward";
pub const DIRECTION_BACKWARD: &str = "backward";
pub const STATE_AVAILABLE: &str = "available";
pub const STATE_UNAVAILABLE: &str = "unavailable";
pub const STATE_REVOKED: &str = "revoked";
pub const STATE_SELECTED: &str = "selected";
pub const STATE_REMOVED: &str = "removed";
pub const STATE_VERIFIED: &str = "verified";

fn db_err<E: std::fmt::Display>(_: E) -> Failure {
    Failure::Unknown
}

fn check_id(value: &str, field: &str) -> PortResult<String> {
    let trimmed = store::trim_owned(value);
    if trimmed.is_empty() {
        return invalid(format!("{field} 为空"));
    }
    Ok(trimmed)
}

fn check_revision(value: i64, field: &str) -> PortResult<()> {
    if !(0..9_007_199_254_740_991).contains(&value) {
        return invalid(format!("{field} 不是安全整数"));
    }
    Ok(())
}

static DENY_ALL_ACCESS: DenyAllAccess = DenyAllAccess;

fn begin(db: &Connection) -> PortResult<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(db_err)
}

/// 材料域门面。与核心共用同一连接，外读和执行派发前先提交尝试登记。
pub struct MaterialsDomain<'a> {
    db: &'a Connection,
    actor: String,
    access: &'a dyn AccessPort,
}

impl<'a> MaterialsDomain<'a> {
    /// 缺省权限端口为 `DenyAllAccess`：未显式注入 AccessPort 时一切动作拒绝。
    pub fn new(db: &'a Connection) -> Self {
        Self {
            db,
            actor: "local".to_string(),
            access: &DENY_ALL_ACCESS,
        }
    }

    pub fn with_actor(db: &'a Connection, actor: impl Into<String>) -> Self {
        Self {
            db,
            actor: actor.into(),
            access: &DENY_ALL_ACCESS,
        }
    }

    /// 注入调用主体与权限端口；所有动作按合同权限先经 AccessPort 授权。
    pub fn with_access(
        db: &'a Connection,
        actor: impl Into<String>,
        access: &'a dyn AccessPort,
    ) -> Self {
        Self {
            db,
            actor: actor.into(),
            access,
        }
    }
}

pub fn init(db: &Connection) -> anyhow::Result<()> {
    store::apply(db)
}
