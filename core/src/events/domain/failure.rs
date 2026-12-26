pub type DResult<T> = Result<T, Failure>;

/// 候选域结果名（events README）与 canonical 线上码映射见 [`Failure::canonical`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid(String),
    Denied,
    Reset(String),
    Closed,
    Paused,
    /// events 域 `conflict` = 同号异参（canonical request_mismatch）。
    Conflict(String),
    TargetMissing(String),
    /// 未知版本/必要字段缺失/无法辨认操作（canonical unsupported_version）。
    Unsupported(String),
    Unavailable(String),
    ForeignArchive,
}

impl Failure {
    pub fn candidate(&self) -> &'static str {
        match self {
            Failure::Invalid(_) => "invalid",
            Failure::Denied => "denied",
            Failure::Reset(_) => "reset",
            Failure::Closed => "closed",
            Failure::Paused => "paused",
            Failure::Conflict(_) => "conflict",
            Failure::TargetMissing(_) => "target_missing",
            Failure::Unsupported(_) => "unsupported",
            Failure::Unavailable(_) => "unavailable",
            Failure::ForeignArchive => "foreign-archive",
        }
    }

    /// canonical 错误码；reset/closed/paused 是生命周期类别而非错误。
    pub fn canonical(&self) -> Option<&'static str> {
        match self {
            Failure::Invalid(_) | Failure::ForeignArchive => Some(handoff::api::code::INVALID),
            Failure::Denied => Some(handoff::api::code::NOT_PERMITTED),
            Failure::Reset(_) | Failure::Closed | Failure::Paused => None,
            Failure::Conflict(_) => Some(handoff::api::code::REQUEST_MISMATCH),
            Failure::TargetMissing(_) => Some(handoff::api::code::TARGET_MISSING),
            Failure::Unsupported(_) => Some(handoff::api::code::UNSUPPORTED_VERSION),
            Failure::Unavailable(_) => Some(handoff::api::code::TEMPORARILY_UNAVAILABLE),
        }
    }

    pub fn api_error(&self, action: &str) -> Option<handoff::api::ApiError> {
        let code = self.canonical()?;
        let (reason, allowed): (String, &[&str]) = match self {
            Failure::Invalid(detail) => (
                format!("查询条件或字段非法：{detail}。"),
                &["修正参数", "重读本地状态"],
            ),
            Failure::ForeignArchive => (
                "事件档案与当前核心档案不一致，已拒绝且不进入本地去重空间。".to_string(),
                &["核对事件档案", "保留本地投影"],
            ),
            Failure::Denied => (
                "权限已撤权、过期或范围不足。".to_string(),
                &["重新授权后重取快照", "不恢复旧句柄"],
            ),
            Failure::Reset(detail) => (
                format!("游标失效或无法证明连续：{detail}。"),
                &["重建视图", "重取快照"],
            ),
            Failure::Closed => (
                "订阅已关闭，旧句柄不可恢复。".to_string(),
                &["重新订阅", "重取快照"],
            ),
            Failure::Paused => (
                "连接中断，订阅暂停等待补读。".to_string(),
                &["重连后从最后游标补读", "必要时重建"],
            ),
            Failure::Conflict(detail) => (
                format!("同一请求号或事件身份提交了不同内容：{detail}。"),
                &["沿用原标识与原内容", "另换标识或回源核实"],
            ),
            Failure::TargetMissing(detail) => (
                format!("缺少必需目标引用：{detail}。"),
                &["先明确目标", "保留输入"],
            ),
            Failure::Unsupported(detail) => (
                format!("未知事件版本、必要字段缺失或无法辨认操作：{detail}。"),
                &["停止增量", "核对协议版本或回源核实"],
            ),
            Failure::Unavailable(detail) => (
                format!("依赖当前不可核实：{detail}。"),
                &["稍后重读", "保留现场"],
            ),
        };
        Some(handoff::api::ApiError::new(
            code,
            reason,
            Some(action.to_string()),
            allowed,
        ))
    }
}

pub(super) fn db_err<E: std::fmt::Display>(err: E) -> Failure {
    Failure::Unavailable(format!("存储访问失败：{err}"))
}

pub(super) fn invalid(msg: impl Into<String>) -> Failure {
    Failure::Invalid(msg.into())
}

pub(super) fn reset(msg: impl Into<String>) -> Failure {
    Failure::Reset(msg.into())
}
