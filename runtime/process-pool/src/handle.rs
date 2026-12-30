//! 进程句柄与工厂端口。池只持有自己经工厂创建的句柄，
//! 绝不接管或结束外部进程。
use std::fmt;
use std::io;
use std::process::{Child, Command, Stdio};

use crate::key::LeaseKey;

/// 池独占的子进程句柄。
pub trait ProcessHandle: Send {
    /// 仅带双向标准流的句柄提供。旧工厂和模拟进程默认关闭。
    #[cfg(unix)]
    fn pipes(&mut self) -> Option<&mut crate::ChildPipes> {
        None
    }
    /// 操作系统进程号，仅用于观测与核对残留。
    fn id(&self) -> u32;
    /// 非阻塞探测退出。`Ok(Some(_))` 表示进程已退出，内容为人读状态。
    fn poll_exit(&mut self) -> io::Result<Option<String>>;
    /// 终止进程。只用于池自己创建的句柄。
    fn kill(&mut self) -> io::Result<()>;
    /// 等待并回收进程，避免僵尸残留。
    fn reap(&mut self) -> io::Result<()>;
}

/// 启动失败。`partial` 携带半成品句柄，由池负责终止并回收。
pub struct LaunchError {
    pub reason: String,
    pub partial: Option<Box<dyn ProcessHandle>>,
}

impl LaunchError {
    pub fn new(reason: impl Into<String>) -> Self {
        LaunchError {
            reason: reason.into(),
            partial: None,
        }
    }
}

impl fmt::Debug for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchError")
            .field("reason", &self.reason)
            .field("partial", &self.partial.as_ref().map(|h| h.id()))
            .finish()
    }
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for LaunchError {}

/// 进程工厂端口。由可信宿主装配，协议适配器不启动进程。
pub trait ProcessFactory: Send {
    fn spawn(&mut self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError>;
}

/// 系统子进程句柄。
pub struct SystemProcess {
    child: Child,
    #[cfg(unix)]
    pub(crate) pipes: Option<crate::ChildPipes>,
}

impl SystemProcess {
    pub fn new(child: Child) -> Self {
        SystemProcess {
            child,
            #[cfg(unix)]
            pipes: None,
        }
    }
}

impl ProcessHandle for SystemProcess {
    #[cfg(unix)]
    fn pipes(&mut self) -> Option<&mut crate::ChildPipes> {
        self.pipes.as_mut()
    }

    fn id(&self) -> u32 {
        self.child.id()
    }

    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        Ok(self.child.try_wait()?.map(|s| s.to_string()))
    }

    fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn reap(&mut self) -> io::Result<()> {
        self.child.wait().map(|_| ())
    }
}

/// 按兼容键直接启动系统进程的工厂。标准流全部置空，
/// 池不提供任何业务输入输出通道。
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemFactory;

impl ProcessFactory for SystemFactory {
    fn spawn(&mut self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        let mut command = Command::new(&key.program);
        command
            .args(&key.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !key.work_dir.is_empty() {
            command.current_dir(&key.work_dir);
        }
        for (name, value) in &key.env {
            command.env(name, value);
        }
        #[cfg(unix)]
        let _launch = crate::pipes::launch_guard();
        match command.spawn() {
            Ok(child) => Ok(Box::new(SystemProcess::new(child))),
            Err(error) => Err(LaunchError::new(format!(
                "启动 {} 失败: {error}",
                key.program
            ))),
        }
    }
}
