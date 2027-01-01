//! 一个实例代次只能交给一个协议所有者。令牌不延长池或实例寿命，
//! 不缓存待写数据。每次实际 I/O 与释放、退出探测共用同一把锁。
use super::monitor::{destroy, take_recycled};
use super::{idle_decision, Clock, Inner, Instance, Lease, ProcessFactory, ProcessPool, Slot};
use crate::{ChildPipes, PoolError, ProcessHandle};
use std::io::{self, ErrorKind, Read, Write};
use std::sync::{Arc, Mutex, Weak};

/// 仅在可信进程内移动，不可复制。连接代次、授权及消息边界由上层管理。
/// 标准 Read 和 Write 始终使用开流租约，释放后不会借用同代其他租约。
/// 共享连接的唯一读者仍可显式传入在册租约调用 try_read 和 try_write。
pub struct DuplexLease {
    pool: Weak<Mutex<Inner>>,
    opening: Lease,
}

fn denied() -> io::Error {
    ErrorKind::PermissionDenied.into()
}

fn pipes(inst: &mut Instance) -> io::Result<&mut ChildPipes> {
    inst.handle.pipes().ok_or(ErrorKind::Unsupported.into())
}

impl Inner {
    pub(super) fn closed_for_reuse(&mut self, id: u64) -> Result<bool, PoolError> {
        let Some(Slot::Running(inst)) = self.slots.get_mut(&id) else {
            return Err(PoolError::InvalidLease);
        };
        let Some(stream) = inst.handle.pipes() else {
            return Ok(false); // 原工厂没有双向通道。
        };
        stream
            .closed_for_reuse()
            .map_err(|error| PoolError::StartFailed(format!("无法确认现有进程管道状态: {error}")))
    }

    /// 断开或失去读者时停止共享。仍有租约或负载的实例由原持有者排空。
    pub(super) fn disconnect(&mut self, id: u64) -> Option<Box<dyn ProcessHandle>> {
        self.drain(id);
        let Some(Slot::Running(inst)) = self.slots.get_mut(&id) else {
            return None;
        };
        // 已退役只判断能否立即回收，不需要读取空闲时钟。
        let cause = idle_decision(inst, 0)?;
        take_recycled(self, id, cause)
    }
}

fn live<'a>(inner: &'a mut Inner, lease: &Lease) -> io::Result<&'a mut Instance> {
    // 拒绝已释放、错代次的请求，连存活探测都不触发。
    inner.holder(lease).map_err(|_| denied())?;
    if !inner.probe(lease.instance)? {
        return Err(denied());
    }
    inner.holder(lease).map_err(|_| denied())
}

impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
    /// 每代只可领取一次。共享实例的其他租约由原协议所有者服务。
    pub fn open_duplex(&self, lease: &Lease) -> io::Result<DuplexLease> {
        let mut inner = self.lock();
        let stream = pipes(live(&mut inner, lease)?)?;
        if stream.claimed {
            return Err(ErrorKind::AlreadyExists.into());
        }
        stream.claimed = true;
        Ok(DuplexLease {
            pool: Arc::downgrade(&self.inner),
            opening: lease.clone(),
        })
    }
}

impl DuplexLease {
    fn access<T>(
        &mut self,
        lease: &Lease,
        operation: impl FnOnce(&mut Inner) -> io::Result<T>,
    ) -> io::Result<T> {
        if lease.instance != self.opening.instance || lease.generation != self.opening.generation {
            return Err(denied());
        }
        let pool = self.pool.upgrade().ok_or_else(denied)?;
        let mut inner = pool.lock().map_err(|_| denied())?;
        operation(&mut inner)
    }

    /// 检查输出后只尝试一次非阻塞写。预读已满时返回 WouldBlock，先排空输出。
    /// 短写和 WouldBlock 不会触发补写。
    pub fn try_write(&mut self, lease: &Lease, bytes: &[u8]) -> io::Result<usize> {
        self.access(lease, |inner| {
            let stream = pipes(live(inner, lease)?)?;
            if stream.input.is_none() || stream.output_closed()? {
                inner.drain(lease.instance);
                return Err(ErrorKind::BrokenPipe.into());
            }
            let input = stream.input.as_mut().ok_or(ErrorKind::BrokenPipe)?;
            let result = input.write(bytes);
            if fatal(&result) {
                stream.disconnected = true;
                inner.drain(lease.instance);
            }
            result
        })
    }

    /// 非空缓冲区返回 0 表示输出 EOF。确认进程退出后，原持有者仍能排空尾字节。
    pub fn try_read(&mut self, lease: &Lease, buf: &mut [u8]) -> io::Result<usize> {
        self.access(lease, |inner| {
            let inst = inner.holder(lease).map_err(|_| denied())?;
            let stream = pipes(inst)?;
            let result = stream.read_output(buf);
            if (matches!(result, Ok(0)) && !buf.is_empty()) || fatal(&result) {
                stream.disconnected = true;
                inner.drain(lease.instance);
            }
            result
        })
    }

    /// 主动排空只允许唯一持有者在负载清零后关闭输入，原读端继续读至 EOF。
    pub fn close_input(&mut self, lease: &Lease) -> io::Result<()> {
        self.access(lease, |inner| {
            let inst = live(inner, lease)?;
            if inst.leases.len() != 1 || inst.in_flight != 0 || inst.pending_approvals != 0 {
                return Err(ErrorKind::ResourceBusy.into());
            }
            pipes(inst)?.input.take();
            inner.drain(lease.instance);
            Ok(())
        })
    }
}

impl Read for DuplexLease {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.try_read(&self.opening.clone(), buf)
    }
}

impl Write for DuplexLease {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.try_write(&self.opening.clone(), bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        // 无用户态写缓冲。成功不代表对端已接收或处理。
        Ok(())
    }
}

fn fatal(result: &io::Result<usize>) -> bool {
    result
        .as_ref()
        .is_err_and(|error| !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted))
}

impl Drop for DuplexLease {
    fn drop(&mut self) {
        // 原读者消失后不能让另一个连接继承残留输出。仍在册的使用者自行释放。
        let Some(pool) = self.pool.upgrade() else {
            return;
        };
        let mut inner = pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = inner.disconnect(self.opening.instance) {
            drop(inner);
            destroy(handle);
        }
    }
}
