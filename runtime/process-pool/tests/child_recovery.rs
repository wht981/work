//! #279 只运行自建的本地 shell。子进程自行记下每次启动和收到的行，
//! 独立于池内计数。控制字只由夹具解释，池只接触字节。
#![cfg(unix)]

use handoff::Lease;
use mock_pool::{
    DuplexFactory, DuplexLease, Health, LeaseKey, ManualClock, Policy, PoolError, PoolEvent,
    ProcessPool, RecycleCause,
};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

#[path = "child_recovery/tail.rs"]
mod tail;

const CHILD: &str = r#"
printf '%s\n' "$$" >> starts
while IFS= read -r line; do
    printf '%s %s\n' "$$" "$line" >> writes
    case "$line" in
        ending) printf ending; exec 1>&-; : > closed ;;
        queued) printf ending; : > queued ;;
        chunk) printf '%4096s' x; printf x >> chunks ;;
        disconnect) exec 1>&-; : > closed ;;
        pending) printf unread; : > pending ;;
        broken) exec 0<&-; printf closed; exec /bin/sleep 30 ;;
        crash) printf tail; exit 17 ;;
        *) printf '%s' "$line" ;;
    esac
done
"#;

type Pool = ProcessPool<DuplexFactory, ManualClock>;

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let id = SERIAL.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pool-279-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn key(&self) -> LeaseKey {
        let mut key = LeaseKey::shareable("synthetic", "fixture", "/bin/sh");
        key.work_dir = self.0.to_str().unwrap().into();
        key.protocol = "fixture-v1".into();
        key.args = vec!["-c".into(), CHILD.into()];
        key
    }

    fn log(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.0.join(name))
            .unwrap()
            .lines()
            .map(String::from)
            .collect()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !done() {
        assert!(Instant::now() < deadline, "子进程未按期推进");
        thread::sleep(Duration::from_millis(1));
    }
}

fn send(stream: &mut DuplexLease, lease: &Lease, bytes: &[u8]) {
    assert_eq!(stream.try_write(lease, bytes).unwrap(), bytes.len());
}

fn receive(stream: &mut DuplexLease, lease: &Lease, expected: &[u8]) {
    let mut buffer = vec![0; expected.len()];
    let mut read = 0;
    until(|| match stream.try_read(lease, &mut buffer[read..]) {
        Ok(0) => panic!("输出提前断开"),
        Ok(n) => {
            read += n;
            read == expected.len()
        }
        Err(error) if error.kind() == ErrorKind::WouldBlock => false,
        Err(error) => panic!("读取失败 {error}"),
    });
    assert_eq!(buffer, expected);
}

#[track_caller]
fn denied<T>(result: io::Result<T>) {
    assert!(matches!(result, Err(error) if error.kind() == ErrorKind::PermissionDenied));
}

#[test]
fn disconnected_child_is_not_shared_before_the_reader_observes_eof() {
    let dir = Sandbox::new();
    let key = dir.key();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let a = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut old = pool.open_duplex(&a).unwrap();
    send(&mut old, &a, b"disconnect\n");
    until(|| dir.0.join("closed").exists());

    // 子进程仍等待输入。原读者还没调用 try_read，也没有维护轮询。
    let b = pool.acquire(&key).unwrap();
    assert_ne!(b.generation, a.generation);
    assert_eq!(pool.health(&a), Health::Draining);
    assert_eq!(pool.instance_pid(&a), Some(pid));
    assert!(pool.take_exit().is_none());
    assert_eq!(
        old.try_write(&a, b"retry\n").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    assert_eq!(old.try_read(&a, &mut [0]).unwrap(), 0);
    denied(pool.open_duplex(&Lease {
        generation: a.generation,
        ..b.clone()
    }));
    let mut new = pool.open_duplex(&b).unwrap();
    denied(new.try_write(&a, b"stale\n"));
    send(&mut new, &b, b"fresh\n");
    receive(&mut new, &b, b"fresh");
    assert_eq!(
        dir.log("writes"),
        [
            format!("{pid} disconnect"),
            format!("{} fresh", pool.instance_pid(&b).unwrap())
        ]
    );
    pool.release(&a).unwrap();
    assert_eq!(pool.stats().instances, 1);
    pool.release(&b).unwrap();
}

fn assert_reaped(pid: u32) {
    // 仅探测本用例记录的 PID，不向它发送信号。
    let status = std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .env_clear()
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "未回收 {pid}");
}

#[test]
fn idle_disconnect_releases_the_only_slot_before_replacement() {
    let dir = Sandbox::new();
    let key = dir.key();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        ManualClock::new(),
        Policy {
            max_instances: 1,
            ..Policy::default()
        },
    );
    let a = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut old = pool.open_duplex(&a).unwrap();
    send(&mut old, &a, b"disconnect\n");
    until(|| dir.0.join("closed").exists());
    pool.update_load(&a, 0, 1).unwrap();
    pool.release(&a).unwrap();
    assert_eq!(pool.acquire(&key), Err(PoolError::Capacity { limit: 1 }));
    assert_eq!(pool.stats().starts, 1);
    pool.update_load(&a, 0, 0).unwrap();
    assert_reaped(pid);
    let b = pool.acquire(&key).unwrap();
    assert_ne!(b.generation, a.generation);
    fs::remove_file(dir.0.join("closed")).unwrap();
    let mut second = pool.open_duplex(&b).unwrap();
    send(&mut second, &b, b"disconnect\n");
    let second_pid = pool.instance_pid(&b).unwrap();
    // 确认第二个子进程也已关闭输出，再释放最后一份无负载租约。
    until(|| dir.0.join("closed").exists());
    pool.release(&b).unwrap();
    let c = pool.acquire(&key).unwrap();
    assert_ne!(c.generation, b.generation);
    assert_reaped(second_pid);
    drop(second);
    denied(old.try_write(&c, b"old\n"));
    assert_eq!(pool.health(&c), Health::Ready);
    assert!(pool.take_exit().is_none());
    pool.release(&c).unwrap();
}

#[test]
fn failed_write_stops_sharing_without_fabricating_exit_or_resending() {
    let dir = Sandbox::new();
    let key = dir.key();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let a = pool.acquire(&key).unwrap();
    let b = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut old = pool.open_duplex(&a).unwrap();
    send(&mut old, &a, b"broken\n");
    receive(&mut old, &b, b"closed");
    let failure = old.try_write(&b, b"lost\n").unwrap_err();
    assert!(matches!(
        failure.kind(),
        ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
    ));
    pool.release(&b).unwrap();
    pool.maintain();
    assert_eq!(pool.health(&a), Health::Draining);
    assert_eq!(pool.stats().starts, 1);
    assert!(pool.take_exit().is_none());
    let c = pool.acquire(&key).unwrap();
    let mut fresh = pool.open_duplex(&c).unwrap();
    let new_pid = pool.instance_pid(&c).unwrap();
    assert_ne!(pid, new_pid);
    denied(old.try_write(&c, b"wrong\n"));
    denied(fresh.try_read(&a, &mut [0]));
    pool.release(&a).unwrap();
    assert_reaped(pid);
    send(&mut fresh, &c, b"current\n");
    receive(&mut fresh, &c, b"current");
    assert_eq!(
        dir.log("writes"),
        [format!("{pid} broken"), format!("{new_pid} current")]
    );
    pool.release(&c).unwrap();
}

fn concurrent_acquire(pool: &Pool, key: &LeaseKey) -> Vec<Lease> {
    let gate = Barrier::new(8);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    pool.acquire(key).unwrap()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    })
}

fn assert_faults(pool: &Pool, a: &Lease, peer: &Lease) {
    let exit = pool.take_exit().unwrap();
    assert_eq!((exit.instance, exit.generation), (a.instance, a.generation));
    assert_eq!(exit.affected.len(), 2);
    assert!(exit.affected.contains(a) && exit.affected.contains(peer));
    let faults: Vec<_> = std::iter::from_fn(|| pool.take_event())
        .filter_map(|e| match e {
            PoolEvent::LeaseFaulted { lease, .. } => Some(lease),
            _ => None,
        })
        .collect();
    assert_eq!(faults.len(), 2);
    assert!(faults.contains(a) && faults.contains(peer));
    pool.maintain();
    assert!(pool.take_exit().is_none() && pool.take_event().is_none());
}

#[test]
fn concurrent_sharing_preserves_queued_output_and_faults_only_active_peers() {
    let dir = Sandbox::new();
    let key = dir.key();
    let mut other = key.clone();
    other.protocol = "fixture-v2".into();
    let pool = Pool::new(
        DuplexFactory::new([key.clone(), other.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let mut unlisted = key.clone();
    unlisted.account = "unlisted".into();
    assert!(matches!(
        pool.acquire(&unlisted),
        Err(PoolError::StartFailed(_))
    ));
    assert!(!dir.0.join("starts").exists());
    let leases = concurrent_acquire(&pool, &key);
    let a = &leases[0];
    let pid = pool.instance_pid(a).unwrap();
    assert!(leases
        .iter()
        .all(|lease| pool.instance_pid(lease) == Some(pid)));
    let mut original = pool.open_duplex(&leases[1]).unwrap();
    for lease in &leases[1..] {
        pool.release(lease).unwrap();
        denied(original.try_write(lease, b"released\n"));
    }
    send(&mut original, a, b"pending\n");
    until(|| dir.0.join("pending").exists());
    let peer = pool.acquire(&key).unwrap();
    assert_eq!(peer.generation, a.generation);
    receive(&mut original, a, b"unread");
    assert_eq!(dir.log("starts"), [pid.to_string()]);
    let isolated = pool.acquire(&other).unwrap();
    let separate_pid = pool.instance_pid(&isolated).unwrap();
    assert_ne!(pid, separate_pid);
    let mut separate = pool.open_duplex(&isolated).unwrap();
    denied(separate.try_write(a, b"cross\n"));
    send(&mut separate, &isolated, b"before\n");
    receive(&mut separate, &isolated, b"before");
    send(&mut original, &peer, b"crash\n");
    until(|| {
        pool.maintain();
        pool.health(a) == Health::Invalid
    });
    assert_reaped(pid);
    assert_faults(&pool, a, &peer);
    assert_eq!(pool.stats().starts, 2);
    let next = pool.acquire(&key).unwrap();
    let new_pid = pool.instance_pid(&next).unwrap();
    assert_ne!(next.generation, a.generation);
    denied(pool.open_duplex(a));
    let mut fresh = pool.open_duplex(&next).unwrap();
    denied(original.try_write(&next, b"stale\n"));
    denied(fresh.try_write(&peer, b"stale\n"));
    receive(&mut original, &peer, b"tail");
    pool.release(a).unwrap();
    pool.release(&peer).unwrap();
    send(&mut separate, &isolated, b"after\n");
    receive(&mut separate, &isolated, b"after");
    send(&mut fresh, &next, b"fresh\n");
    receive(&mut fresh, &next, b"fresh");
    assert_eq!(
        dir.log("starts"),
        [
            pid.to_string(),
            separate_pid.to_string(),
            new_pid.to_string()
        ]
    );
    assert_eq!(
        dir.log("writes"),
        [
            format!("{pid} pending"),
            format!("{separate_pid} before"),
            format!("{pid} crash"),
            format!("{separate_pid} after"),
            format!("{new_pid} fresh")
        ]
    );
    pool.release(&next).unwrap();
    pool.release(&isolated).unwrap();
    drop(pool);
    assert_reaped(separate_pid);
    assert_reaped(new_pid);
}

#[test]
fn idle_timer_starts_at_zero_load_and_reacquiring_resets_it() {
    let dir = Sandbox::new();
    let key = dir.key();
    let clock = ManualClock::new();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        clock.clone(),
        Policy {
            max_instances: 1,
            idle_timeout_ms: 10,
        },
    );
    let a = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&a).unwrap();
    let mut stream = pool.open_duplex(&a).unwrap();
    pool.update_load(&a, 1, 0).unwrap();
    pool.release(&a).unwrap();
    clock.advance(100);
    pool.maintain();
    pool.update_load(&a, 0, 1).unwrap();
    clock.advance(100);
    pool.maintain();
    pool.update_load(&a, 0, 0).unwrap();
    clock.advance(9);
    pool.maintain();
    let b = pool.acquire(&key).unwrap();
    assert_eq!(pool.instance_pid(&b), Some(pid));
    clock.advance(10);
    pool.maintain();
    denied(stream.try_write(&a, b"released\n"));
    send(&mut stream, &b, b"alive\n");
    receive(&mut stream, &b, b"alive");
    pool.release(&b).unwrap();
    clock.advance(9);
    pool.maintain();
    assert_eq!(pool.stats().instances, 1);
    clock.advance(1);
    pool.maintain();
    assert_eq!(pool.stats().instances, 0);
    assert_eq!(pool.stats().starts, 1);
    assert_reaped(pid);
    assert!(matches!(pool.take_event(), Some(PoolEvent::Started { .. })));
    assert_eq!(
        pool.take_event(),
        Some(PoolEvent::Recycled {
            instance: a.instance,
            generation: a.generation,
            cause: RecycleCause::Idle
        })
    );
    assert!(pool.take_exit().is_none());
    assert_eq!(dir.log("writes"), [format!("{pid} alive")]);
}

#[test]
fn rebuilding_with_reused_slot_and_lease_numbers_rejects_the_old_reader_first() {
    let dir = Sandbox::new();
    let key = dir.key();
    let build = || {
        Pool::new(
            DuplexFactory::new([key.clone()]),
            ManualClock::new(),
            Policy::default(),
        )
    };
    let first = build();
    let old = first.acquire(&key).unwrap();
    let pid = first.instance_pid(&old).unwrap();
    let mut stale = first.open_duplex(&old).unwrap();
    send(&mut stale, &old, b"pending\n");
    until(|| dir.0.join("pending").exists());
    drop(first);
    assert_reaped(pid);

    let pool = build();
    let current = pool.acquire(&key).unwrap();
    assert_eq!((old.instance, old.id), (current.instance, current.id));
    assert_ne!(old.generation, current.generation);
    denied(pool.open_duplex(&old));
    denied(stale.try_read(&old, &mut [0]));
    denied(stale.try_write(&current, b"retry\n"));
    assert_eq!(pool.release(&old), Err(PoolError::InvalidLease));
    assert_eq!(pool.retire(&old), Err(PoolError::InvalidLease));
    assert_eq!(pool.update_load(&old, 1, 1), Err(PoolError::InvalidLease));
    let mut fresh = pool.open_duplex(&current).unwrap();
    send(&mut fresh, &current, b"new\n");
    receive(&mut fresh, &current, b"new");
    let new_pid = pool.instance_pid(&current).unwrap();
    assert_eq!(
        dir.log("writes"),
        [format!("{pid} pending"), format!("{new_pid} new")]
    );
    assert!(pool.take_exit().is_none());
    pool.release(&current).unwrap();
    drop(pool);
    assert_reaped(new_pid);
}
