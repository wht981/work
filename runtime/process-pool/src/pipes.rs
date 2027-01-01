//! 可信端只在装配时传入已核准的完整启动规格。子进程的两条标准流
//! 各用一对匿名本地套接字，独立保留 EOF。只有池端非阻塞。
use crate::{LaunchError, LeaseKey, ProcessFactory, ProcessHandle, SystemProcess};
use std::collections::{HashSet, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};

/// 由进程句柄保管。协议读者只拿到 DuplexLease，不能复制或取走文件描述符。
pub struct ChildPipes {
    pub(crate) input: Option<UnixStream>,
    output: UnixStream,
    pending: VecDeque<u8>,
    pub(crate) claimed: bool,
    pub(crate) disconnected: bool,
}

// 每代只暂存一段待读输出。锁内另限读取次数，防止持续短读占住整池。
const MAX_PENDING: usize = 256 * 1024;
const MAX_PROBES: usize = 64;

impl ChildPipes {
    /// 子进程可能只关了 stdin，仍在输出尾字节。非阻塞空写只检测
    /// Unix 流的断开错误，不给客户端注入探测字节，也不消费旧输出。
    pub(crate) fn closed_for_reuse(&mut self) -> io::Result<bool> {
        let Some(input) = self.input.as_mut() else {
            return Ok(true);
        };
        match input.write(&[]) {
            Ok(_) => self.output_closed(),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::NotConnected
                ) =>
            {
                self.disconnected = true;
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }

    /// 复用和实际写入前都检查。已排队的字节可能紧接 EOF，必须继续探测。
    /// 预算耗尽时先让唯一读者排空，不能据此签发租约、写入或判定退出。
    pub(crate) fn output_closed(&mut self) -> io::Result<bool> {
        if self.disconnected {
            return Ok(true);
        }
        let mut buf = [0; 8192];
        for _ in 0..MAX_PROBES {
            let size = buf.len().min(MAX_PENDING - self.pending.len());
            if size == 0 {
                break;
            }
            match self.output.read(&mut buf[..size]) {
                Ok(0) => {
                    self.disconnected = true;
                    return Ok(true);
                }
                Ok(n) => self.pending.extend(&buf[..n]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Err(ErrorKind::WouldBlock.into())
    }

    /// 即使已观察到 EOF 或进程退出，先按原序交还探测时暂存的字节。
    pub(crate) fn read_output(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            self.output.read(buf)
        } else {
            self.pending.read(buf)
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

/// 另一工厂并发派生时可能暂持子端副本，直到 exec 才释放，延后 EOF。
/// 两种系统工厂共用此锁，不持有池锁，不覆盖运行、读写或回收。
pub(super) fn launch_guard() -> std::sync::MutexGuard<'static, ()> {
    static LAUNCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LAUNCH.lock().unwrap_or_else(|e| e.into_inner())
}

fn spawn_piped(key: &LeaseKey) -> io::Result<SystemProcess> {
    // 先取得锁，让 Command 及其子端副本在解锁前析构。
    let _launch = launch_guard();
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
        output,
        pending: VecDeque::new(),
        claimed: false,
        disconnected: false,
    });
    Ok(process)
}
