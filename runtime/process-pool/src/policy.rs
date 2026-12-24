//! 池策略参数。容量上限与空闲回收期限的具体默认值待本产品实测确定
//! （见 README 与工单 #26），当前默认仅为可配置的保守占位。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// 同时存活的实例上限（含启动中与 draining）。超出即拒绝新申请。
    /// 未定值：默认 4，仅作占位。
    pub max_instances: usize,
    /// 实例在零使用者、零在途任务、零待审批后进入空闲计时，
    /// 超过该毫秒数才允许回收。未定值：默认 30_000，仅作占位。
    pub idle_timeout_ms: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            max_instances: 4,
            idle_timeout_ms: 30_000,
        }
    }
}
