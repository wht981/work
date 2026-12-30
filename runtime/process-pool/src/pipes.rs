//! 可信端只在装配时传入已核准的完整启动规格。子进程的两条标准流
//! 各用一对匿名本地套接字，独立保留 EOF。只有池端非阻塞。
use crate::{LaunchError, LeaseKey, ProcessFactory, ProcessHandle, SystemProcess};
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};

/// 由进程句柄保管。协议读者只拿到 DuplexLease，不能复制或取走文件描述符。
pub struct ChildPipes {
    pub(crate) input: Option<UnixStream>,
    pub(crate) output: BufReader<UnixStream>,
    pub(crate) claimed: bool,
    pub(crate) disconnected: bool,
}

impl ChildPipes {
    /// 进程仍存活时，输出也可能已经关闭。只看下一字节，保留给原读者。
    /// 有未读内容时不能据此推测其后的 EOF。
    pub(crate) fn output_closed(&mut self) -> io::Result<bool> {
        match self.output.fill_buf() {
            Ok([]) => {
                self.disconnected = true;
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// #26 的可选工厂。规格来自可信装配，不能从界面或协议请求动态登记。
pub struct DuplexFactory {
    approved: HashSet<LeaseKey>,
}

impl DuplexFactory {
    pub fn new(approved: impl IntoIterator<Item = LeaseKey>) -> Self {
        Self {
            approved: approved.into_iter().map(LeaseKey::normalized).collect(),
        }
    }
}

impl ProcessFactory for DuplexFactory {
    fn spawn(&mut self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        if !self.approved.contains(key)
            || !Path::new(&key.program).is_absolute()
            || !Path::new(&key.work_dir).is_absolute()
            || key.account.trim().is_empty()
            || key.profile.trim().is_empty()
            || key.protocol.trim().is_empty()
            || key.env.windows(2).any(|pair| pair[0].0 == pair[1].0)
            || key
                .env
                .iter()
                .any(|(name, _)| name.is_empty() || name.contains('='))
        {
            return Err(LaunchError::new("未登记或不完整的双向启动规格"));
        }
        spawn_piped(key)
            .map(|child| Box::new(child) as Box<dyn ProcessHandle>)
            .map_err(|error| LaunchError::new(format!("创建双向子进程失败 {error}")))
    }
}

fn endpoint(unused: Shutdown) -> io::Result<(UnixStream, Stdio)> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    parent.shutdown(unused)?;
    Ok((parent, Stdio::from(OwnedFd::from(child))))
}

fn spawn_piped(key: &LeaseKey) -> io::Result<SystemProcess> {
    let (input, stdin) = endpoint(Shutdown::Read)?;
    let (output, stdout) = endpoint(Shutdown::Write)?;
    // 所有可能失败的管道设置均在 spawn 前完成。没有转发线程、待写队列或 stderr 堵塞。
    let mut command = Command::new(&key.program);
    command.env_clear();
    for (name, value) in &key.env {
        command.env(name, value);
    }
    let child = command
        .args(&key.args)
        .current_dir(&key.work_dir)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()?;
    let mut process = SystemProcess::new(child);
    process.pipes = Some(ChildPipes {
        input: Some(input),
        output: BufReader::with_capacity(1, output),
        claimed: false,
        disconnected: false,
    });
    Ok(process)
}
