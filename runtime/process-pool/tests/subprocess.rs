//! 隔离子进程集成测试：只用池自己创建的 `/bin/sh`、`sleep` 等
//! 无副作用本地进程，独立核对真实启动次数、退出回收与零残留。
//! 不接触外部已有进程，不调用真实 Codex 二进制或真实账户。
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use mock_pool::{
    Health, LeaseKey, ManualClock, Policy, PoolEvent, ProcessPool, RecycleCause, SystemFactory,
};

fn sh_key(tag: &str, script: &str) -> LeaseKey {
    let mut key = LeaseKey::shareable("pool-test", tag, "/bin/sh");
    key.args = vec!["-c".to_string(), script.to_string()];
    key.work_dir = std::env::temp_dir().to_str().unwrap().into();
    key
}

fn alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn spin_until(deadline_ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(deadline_ms) {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    f()
}

type RealPool = ProcessPool<SystemFactory, ManualClock>;

fn real_pool() -> (RealPool, ManualClock) {
    let clock = ManualClock::new();
    (
        ProcessPool::new(SystemFactory, clock.clone(), Policy::default()),
        clock,
    )
}

#[test]
fn real_concurrent_acquires_spawn_once_and_recycle_clean() {
    let (pool, clock) = real_pool();
    let key = sh_key("real-concurrent", "exec /bin/sleep 60");
    let barrier = Arc::new(Barrier::new(4));
    let leases = thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let barrier = barrier.clone();
                let pool = &pool;
                let key = &key;
                scope.spawn(move || {
                    barrier.wait();
                    pool.acquire(key)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let leases: Vec<_> = leases.into_iter().map(|r| r.unwrap()).collect();
    assert_eq!(pool.stats().starts, 1);
    assert_eq!(pool.stats().instances, 1);
    let first = &leases[0];
    for lease in &leases[1..] {
        assert_eq!(lease.instance, first.instance);
        assert_eq!(lease.generation, first.generation);
    }
    let pid = pool.instance_pid(first).unwrap();
    assert!(alive(pid), "实例进程 {pid} 应存活");
    for lease in &leases {
        pool.release(lease).unwrap();
    }
    clock.advance(31_000);
    pool.maintain();
    assert!(matches!(pool.take_event(), Some(PoolEvent::Started { .. })));
    assert!(matches!(
        pool.take_event(),
        Some(PoolEvent::Recycled {
            cause: RecycleCause::Idle,
            ..
        })
    ));
    assert!(!alive(pid), "回收后进程 {pid} 应无残留");
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn real_exit_faults_lease_and_leaves_no_residue() {
    let (pool, _clock) = real_pool();
    // 先存活一小段，越过 acquire 的启动即退检测。
    let key = sh_key("real-exit", "sleep 0.3; exit 3");
    let lease = pool.acquire(&key).unwrap();
    let pid = pool.instance_pid(&lease).unwrap();
    assert!(alive(pid));
    assert!(spin_until(5_000, || {
        pool.maintain();
        pool.health(&lease) == Health::Invalid
    }));
    let mut faulted = 0;
    while let Some(event) = pool.take_event() {
        if matches!(&event, PoolEvent::LeaseFaulted { lease: l, .. } if l.id == lease.id) {
            faulted += 1;
        }
    }
    assert_eq!(faulted, 1);
    assert!(!alive(pid), "退出进程 {pid} 应已回收无残留");
    pool.release(&lease).unwrap();
    assert_eq!(pool.stats().instances, 0);
    // 池不重启、不补发。
    assert_eq!(pool.stats().starts, 1);
}

#[test]
fn real_retire_recycles_old_and_keeps_new() {
    let (pool, clock) = real_pool();
    let key = sh_key("real-retire", "exec /bin/sleep 60");
    let a = pool.acquire(&key).unwrap();
    let pid_a = pool.instance_pid(&a).unwrap();
    pool.retire(&a).unwrap();
    let b = pool.acquire(&key).unwrap();
    let pid_b = pool.instance_pid(&b).unwrap();
    assert_ne!(a.instance, b.instance);
    assert_ne!(pid_a, pid_b);
    pool.release(&a).unwrap();
    assert!(!alive(pid_a), "退役实例 {pid_a} 释放后应立即回收");
    assert!(alive(pid_b), "新实例 {pid_b} 不受影响");
    pool.release(&b).unwrap();
    clock.advance(31_000);
    pool.maintain();
    assert!(!alive(pid_b));
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn drop_kills_remaining_instances() {
    let pid;
    {
        let (pool, _clock) = real_pool();
        let lease = pool
            .acquire(&sh_key("real-drop", "exec /bin/sleep 60"))
            .unwrap();
        pid = pool.instance_pid(&lease).unwrap();
        assert!(alive(pid));
    }
    assert!(
        spin_until(2_000, || !alive(pid)),
        "池销毁后实例 {pid} 应被终止并回收"
    );
}

#[test]
fn external_process_is_never_signaled() {
    let mut external = Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .expect("测试自建的外部对照进程");
    let external_pid = external.id();
    let (pool, clock) = real_pool();
    let lease = pool
        .acquire(&sh_key("real-external", "exec /bin/sleep 60"))
        .unwrap();
    let pid = pool.instance_pid(&lease).unwrap();
    pool.release(&lease).unwrap();
    clock.advance(60_000);
    pool.maintain();
    assert!(!alive(pid), "池自己的实例应已回收");
    assert!(alive(external_pid), "外部进程不受池任何信号影响");
    assert!(external.try_wait().unwrap().is_none());
    external.kill().unwrap();
    external.wait().unwrap();
}
