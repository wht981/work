//! 统一进程池（#26）：按需管理 Work 自己创建的零到多个实例。
//!
//! 池独占进程句柄与实例生命周期：启动、兼容合并（single-flight）、
//! 实例代次、健康状态、退出检测、安全回收与逐条故障通知。
//! 池不解析业务协议、不发送业务请求、不代审批、不恢复或重发任务，
//! 也不判断业务授权；占用、在途与待审批计数由可信核心传入。
//! 未申请时池保持零进程。
mod clock;
mod handle;
mod key;
#[cfg(unix)]
mod pipes;
mod policy;
mod pool;
mod port;
mod stub;

pub use clock::{Clock, ManualClock, SystemClock};
pub use handle::{LaunchError, ProcessFactory, ProcessHandle, SystemFactory, SystemProcess};
pub use key::{LeaseKey, Sharing};
#[cfg(unix)]
pub use pipes::{ChildPipes, DuplexFactory};
pub use policy::Policy;
#[cfg(unix)]
pub use pool::DuplexLease;
pub use pool::{FaultReason, Health, PoolError, PoolEvent, PoolStats, ProcessPool, RecycleCause};
pub use stub::PoolStub;
