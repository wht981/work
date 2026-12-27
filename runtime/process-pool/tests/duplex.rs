//! 仅依赖本机回显程序和 shell 内建命令，无厂商客户端、服务或账号。
#![cfg(unix)]

use handoff::Lease;
use mock_pool::{
    DuplexFactory, DuplexLease, Health, LaunchError, LeaseKey, ManualClock, Policy, PoolError,
    PoolEvent, ProcessFactory, ProcessHandle, ProcessPool, SystemFactory,
};
use std::collections::HashSet;
use std::io::{self, ErrorKind};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(8);
type Pool = ProcessPool<DuplexFactory, ManualClock>;

fn echo(profile: &str) -> LeaseKey {
    let mut key = LeaseKey::shareable("synthetic", profile, "/bin/cat");
    key.protocol = "echo-1".into();
    key.work_dir = std::env::temp_dir().to_str().unwrap().into();
    key
}

fn script(text: &str) -> LeaseKey {
    let mut key = echo("script");
    key.program = "/bin/sh".into();
    key.args = vec!["-c".into(), text.into()];
    key
}

fn fixture(keys: &[LeaseKey]) -> (Pool, ManualClock) {
    let clock = ManualClock::new();
    let factory = DuplexFactory::new(keys.iter().cloned());
    (Pool::new(factory, clock.clone(), Policy::default()), clock)
}

fn alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < LIMIT, "子进程或通道没有按期推进");
        thread::sleep(Duration::from_millis(1));
    }
}

fn read_some(io: &mut DuplexLease, lease: &Lease, buf: &mut [u8]) -> usize {
    let mut count = 0;
    until(|| match io.try_read(lease, buf) {
        Ok(n) => {
            count = n;
            true
        }
        Err(e) if e.kind() == ErrorKind::WouldBlock => false,
        Err(e) => panic!("读取失败 {e}"),
    });
    count
}

fn read_exact(io: &mut DuplexLease, lease: &Lease, expected: &[u8]) {
    let mut result = vec![0; expected.len()];
    let mut offset = 0;
    while offset < result.len() {
        let n = read_some(io, lease, &mut result[offset..]);
        assert_ne!(n, 0, "输出提前关闭");
        offset += n;
    }
    assert_eq!(result, expected);
}

#[track_caller]
fn denied<T>(result: io::Result<T>) {
    assert!(matches!(result, Err(e) if e.kind() == ErrorKind::PermissionDenied));
}

#[test]
fn eight_acquires_share_one_reader_and_releasing_b_keeps_a_writable() {
    let key = echo("shared");
    let other = echo("separate");
    let (pool, clock) = fixture(&[key.clone(), other.clone()]);
    let gate = Barrier::new(8);
    let leases = thread::scope(|scope| {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    pool.acquire(&key).unwrap()
                })
            })
            .collect();
        tasks
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    let a = &leases[0];
    let b = &leases[1];
    let pid = pool.instance_pid(a).unwrap();
    assert_eq!(pool.stats().starts, 1);
    assert_eq!(leases.iter().map(|l| l.id).collect::<HashSet<_>>().len(), 8);
    assert!(leases.iter().all(|l| pool.instance_pid(l) == Some(pid)));
    let c = pool.acquire(&other).unwrap();
    let second = pool.instance_pid(&c).unwrap();
    assert_ne!(pid, second);
    assert_eq!(pool.stats().starts, 2);

    // 读者归实例，即使由 B 首次领取也能继续服务 A。
    let mut io = pool.open_duplex(b).unwrap();
    assert_eq!(
        pool.open_duplex(a).err().unwrap().kind(),
        ErrorKind::AlreadyExists
    );
    assert!(io.close_input(b).is_err());
    assert_eq!(
        io.try_read(a, &mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    denied(io.try_write(&c, b"cross"));
    denied(io.try_write(
        &Lease {
            generation: a.generation + 1,
            ..a.clone()
        },
        b"wrong",
    ));
    for lease in &leases[1..] {
        pool.release(lease).unwrap();
    }
    clock.advance(31_000);
    pool.maintain();
    assert!(alive(pid));
    denied(io.try_write(b, b"released"));
    denied(io.try_read(b, &mut [0]));
    denied(io.close_input(b));
    assert_eq!(io.try_write(a, b"\0\xe4").unwrap(), 2);
    assert_eq!(io.try_write(a, b"\xb8\xad\xff").unwrap(), 3);
    read_exact(&mut io, a, b"\0");
    read_exact(&mut io, a, b"\xe4\xb8\xad\xff");
    assert_eq!(
        io.try_read(a, &mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    pool.release(a).unwrap();
    denied(io.try_write(a, b"old"));
    pool.release(&c).unwrap();
    clock.advance(31_000);
    pool.maintain();
    assert!(!alive(pid) && !alive(second));
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn backpressure_reports_progress_and_half_close_drains_exactly_that_prefix() {
    let key = echo("blocked");
    let (pool, _) = fixture(std::slice::from_ref(&key));
    let a = pool.acquire(&key).unwrap();
    let mut stream = pool.open_duplex(&a).unwrap();
    let chunk: Vec<u8> = (0..65536).map(|i| (i % 251) as u8).collect();
    let mut sent = Vec::new();
    loop {
        match stream.try_write(&a, &chunk) {
            Ok(n) => {
                assert!(n > 0);
                sent.extend_from_slice(&chunk[..n]);
                assert!(sent.len() < 16 * 1024 * 1024, "未观察到有界背压");
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => panic!("非预期写失败 {e}"),
        }
    }
    assert!(!sent.is_empty());
    pool.update_load(&a, 0, 1).unwrap();
    assert!(stream.close_input(&a).is_err());
    pool.update_load(&a, 0, 0).unwrap();
    stream.close_input(&a).unwrap();
    assert!(stream.try_write(&a, b"extra").is_err());
    read_exact(&mut stream, &a, &sent);
    assert_eq!(read_some(&mut stream, &a, &mut [0]), 0);
    pool.release(&a).unwrap();
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn exit_revokes_writes_but_only_the_original_reader_can_drain_the_tail() {
    let key = script(r#"IFS= read -r x; printf '%s' "$x"; exit 7"#);
    let (pool, _) = fixture(std::slice::from_ref(&key));
    let a = pool.acquire(&key).unwrap();
    let b = pool.acquire(&key).unwrap();
    let mut old = pool.open_duplex(&a).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    assert_eq!(old.try_write(&a, b"tail\n").unwrap(), 5);
    until(|| {
        pool.maintain();
        pool.health(&a) == Health::Invalid
    });
    assert!(!alive(pid));
    let exit = pool.take_exit().unwrap();
    assert_eq!((exit.instance, exit.generation), (a.instance, a.generation));
    assert_eq!(exit.affected.len(), 2);
    assert!(exit.affected.contains(&a) && exit.affected.contains(&b));
    denied(old.try_write(&a, b"again"));
    denied(pool.open_duplex(&b));
    assert_eq!(pool.stats().starts, 1);
    let next = pool.acquire(&key).unwrap();
    let mut current = pool.open_duplex(&next).unwrap();
    assert_ne!(next.generation, a.generation);
    denied(old.try_write(&next, b"wrong"));
    denied(current.try_write(&a, b"stale"));
    assert_eq!(current.try_write(&next, b"fresh\n").unwrap(), 6);
    read_exact(&mut current, &next, b"fresh");
    read_exact(&mut old, &b, b"tail");
    assert_eq!(read_some(&mut old, &a, &mut [0]), 0);
    assert!(pool.take_exit().is_none());
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
    pool.release(&next).unwrap();
}

#[test]
fn output_eof_retires_the_stream_without_inventing_process_exit() {
    let key = script("exec 1>&-; read -r x");
    let (pool, _) = fixture(std::slice::from_ref(&key));
    let a = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut io = pool.open_duplex(&a).unwrap();
    assert_eq!(read_some(&mut io, &a, &mut [0]), 0);
    pool.maintain();
    assert_eq!(pool.health(&a), Health::Draining);
    assert!(pool.take_exit().is_none() && alive(pid));
    assert_eq!(
        io.try_write(&a, b"x\n").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    let new = pool.acquire(&key).unwrap();
    assert_ne!(a.instance, new.instance);
    pool.release(&a).unwrap();
    assert!(!alive(pid));
    pool.release(&new).unwrap();
}

#[test]
fn losing_reader_never_hands_unread_bytes_to_another_connection() {
    let key = echo("one-reader");
    let (pool, _) = fixture(std::slice::from_ref(&key));
    let a = pool.acquire(&key).unwrap();
    let b = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut stream = pool.open_duplex(&a).unwrap();
    assert_eq!(stream.try_write(&a, b"private").unwrap(), 7);
    drop(stream);
    assert!(pool.open_duplex(&b).is_err());
    assert_eq!(pool.health(&b), Health::Draining);
    pool.release(&a).unwrap();
    assert!(alive(pid));
    let c = pool.acquire(&key).unwrap();
    let mut fresh = pool.open_duplex(&c).unwrap();
    assert_eq!(fresh.try_write(&c, b"new").unwrap(), 3);
    read_exact(&mut fresh, &c, b"new");
    pool.release(&b).unwrap();
    assert!(!alive(pid));
    pool.release(&c).unwrap();
    drop(fresh);
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn stale_lease_cannot_write_after_rebuilding_the_pool() {
    let key = echo("rebuild");
    let (first, _) = fixture(std::slice::from_ref(&key));
    let stale = first.acquire(&key).unwrap();
    let pid = first.instance_pid(&stale).unwrap();
    let mut old = first.open_duplex(&stale).unwrap();
    drop(first);
    assert!(!alive(pid));
    denied(old.try_write(&stale, b"after-drop"));
    let (second, _) = fixture(std::slice::from_ref(&key));
    let new = second.acquire(&key).unwrap();
    let mut stream = second.open_duplex(&new).unwrap();
    assert_eq!(
        stream.try_write(&stale, b"stale").unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(stream.try_write(&new, b"new").unwrap(), 3);
    read_exact(&mut stream, &new, b"new");
}

#[test]
fn duplex_is_opt_in_and_requires_the_registered_specification() {
    let mut key = echo("env");
    key.env = vec![("Z".into(), "1".into()), ("A".into(), "2".into())];
    let mut ambiguous = key.clone();
    ambiguous.env.push(("Z".into(), "2".into()));
    let mut unknown = key.clone();
    unknown.protocol.clear();
    let (pool, _) = fixture(&[key.clone(), ambiguous.clone(), unknown.clone()]);
    let mut unlisted = key.clone();
    unlisted.args.push("-u".into());
    for invalid in [ambiguous, unknown, unlisted] {
        assert!(matches!(
            pool.acquire(&invalid),
            Err(PoolError::StartFailed(_))
        ));
    }
    assert_eq!(pool.stats().starts, 0);
    let a = pool.acquire(&key).unwrap();
    let original = key.clone();
    key.env.reverse();
    assert!(original.compatible_with(&key));
    let b = pool.acquire(&key).unwrap();
    assert_eq!(a.instance, b.instance);
    let legacy = ProcessPool::new(SystemFactory, ManualClock::new(), Policy::default());
    let lease = legacy.acquire(&script("exec /bin/sleep 30")).unwrap();
    assert_eq!(
        legacy.open_duplex(&lease).err().unwrap().kind(),
        ErrorKind::Unsupported
    );
}

// 让子进程真的在启动槽开放期间退出。工厂返回时，七个等待方都已登记。
struct Exiting {
    factory: DuplexFactory,
    started: mpsc::Sender<u32>,
    finish: mpsc::Receiver<()>,
}

impl ProcessFactory for Exiting {
    fn spawn(&mut self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        let mut handle = self.factory.spawn(key)?;
        self.started.send(handle.id()).unwrap();
        self.finish.recv_timeout(LIMIT).unwrap();
        until(|| handle.poll_exit().unwrap().is_some());
        Ok(handle)
    }
}

#[test]
fn exit_during_start_wakes_seven_waiters_reaps_only_our_child_and_frees_capacity() {
    let key = script("printf 'tail'; exit 13");
    let (started, pid) = mpsc::channel();
    let (finish, gate) = mpsc::channel();
    let factory = Exiting {
        factory: DuplexFactory::new([key.clone()]),
        started,
        finish: gate,
    };
    let pool = ProcessPool::new(
        factory,
        ManualClock::new(),
        Policy {
            max_instances: 1,
            ..Policy::default()
        },
    );
    // 独立的外部对照由测试持有 stdin，池不知道它的句柄。
    let mut external = Command::new("/bin/cat")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let barrier = Barrier::new(8);
    let child_pid = thread::scope(|scope| {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    pool.acquire(&key)
                })
            })
            .collect();
        let child = pid.recv_timeout(LIMIT).unwrap();
        until(|| pool.stats().waiting == 7);
        finish.send(()).unwrap();
        let errors: Vec<_> = tasks
            .into_iter()
            .map(|t| t.join().unwrap().unwrap_err())
            .collect();
        assert!(matches!(&errors[0], PoolError::StartFailed(reason) if reason.contains("13")));
        assert!(errors.iter().all(|e| e == &errors[0]));
        child
    });
    assert!(pid.try_recv().is_err());
    assert_eq!(pool.stats(), Default::default());
    assert!(matches!(
        pool.take_event(),
        Some(PoolEvent::StartFailed { .. })
    ));
    assert!(pool.take_event().is_none() && pool.take_exit().is_none());
    drop(pool);
    assert!(!alive(child_pid));
    assert!(external.try_wait().unwrap().is_none());
    drop(external.stdin.take());
    assert!(external.wait().unwrap().success());
}
