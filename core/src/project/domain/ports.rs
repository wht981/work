//! 只读端口。外部端点、目录和交付的权威事实各自独立。
/// TaskLink 端点（Chat/User/Bot）的可见与可写核对。读两端关系须两端
/// 可见，编辑还须两端写权；无权与不存在不提供可区分的细节。
pub trait EndpointAccessPort {
    fn visible(&self, kind: &str, id: &str) -> bool;
    fn writable(&self, kind: &str, id: &str) -> bool;
}

/// 缺提供方时的默认：一切端点不可见不可写，写入拒绝、读取收缩。
pub struct DenyAllAccess;
impl EndpointAccessPort for DenyAllAccess {
    fn visible(&self, _kind: &str, _id: &str) -> bool {
        false
    }
    fn writable(&self, _kind: &str, _id: &str) -> bool {
        false
    }
}

/// Chat/Source 目标的当前事实（#66/#68 拥有）。Task 目标由本模块本地核对。
pub struct TargetFact {
    pub revision: i64,
    pub state: String,
}

pub trait TargetCatalogPort {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact>;
}

/// 缺提供方时的默认：查不到任何目标，按 Denied 处理。
pub struct NullTargetCatalog;
impl TargetCatalogPort for NullTargetCatalog {
    fn target(&self, _kind: &str, _id: &str) -> Option<TargetFact> {
        None
    }
}

/// submit / 无验收完成时核对交付本身（F 行：deliveryId、任务归属、
/// 适用目标及版本、各自修订）。
pub struct DeliveryQuery {
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
    pub delivery_revision: i64,
}

pub struct DeliveryFact {
    pub revision: i64,
    pub version: String,
    pub task_ids: Vec<String>,
    pub criteria: String,
}

/// complete 前核对验收：对应交付、对象、版本和标准的所有必需判断。
pub struct AcceptanceQuery {
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
    pub criteria: String,
}

pub struct DecisionFact {
    pub point_id: String,
    pub point_revision: i64,
    pub decision_id: String,
    pub decision_revision: i64,
    pub criterion: String,
    pub accepted: bool,
}

pub struct AcceptanceFact {
    pub delivery_revision: i64,
    pub decisions: Vec<DecisionFact>,
}

/// return 前核对 12 已生效的退回决定。
pub struct ReturnQuery {
    pub decision_id: String,
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
}

pub struct ReturnFact {
    pub decision_revision: i64,
    pub point_id: String,
    pub returned: bool,
}

pub enum PortOutcome<T> {
    Verified(T),
    Rejected(String),
    Unsupported,
    Unavailable,
}

/// 交付验收判断点窄只读端口（#72 的 delivery 实现接入，#74 接线）。
/// 模块逻辑只通过该端口核对：返回不支持/不可用/不匹配或缺有效决定时
/// 显式拒绝，绝不把任务标成已完成。
pub trait DeliveryEvidencePort {
    fn check_delivery(&self, query: &DeliveryQuery) -> PortOutcome<DeliveryFact>;
    fn check_acceptance(&self, query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact>;
    fn check_return(&self, query: &ReturnQuery) -> PortOutcome<ReturnFact>;
}

/// 端口未接入时的默认：一律不支持，所有依赖交付事实的写入拒绝。
pub struct NoDeliveryEvidence;
impl DeliveryEvidencePort for NoDeliveryEvidence {
    fn check_delivery(&self, _query: &DeliveryQuery) -> PortOutcome<DeliveryFact> {
        PortOutcome::Unsupported
    }
    fn check_acceptance(&self, _query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact> {
        PortOutcome::Unsupported
    }
    fn check_return(&self, _query: &ReturnQuery) -> PortOutcome<ReturnFact> {
        PortOutcome::Unsupported
    }
}
