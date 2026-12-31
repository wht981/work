//! 相同的 ending 字节，分别由已关输出和仍可响应的子进程写入。
use super::*;

fn fixture(dir: &Sandbox) -> (Pool, LeaseKey, Lease, DuplexLease) {
    let key = dir.key();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let a = pool.acquire(&key).unwrap();
    let stream = pool.open_duplex(&a).unwrap();
    (pool, key, a, stream)
}

fn drain_once(stream: &mut DuplexLease, a: &Lease) {
    assert_eq!(stream.try_read(a, &mut []).unwrap(), 0);
    receive(stream, a, b"en");
    receive(stream, a, b"ding");
    for _ in 0..2 {
        assert_eq!(stream.try_read(a, &mut [0]).unwrap(), 0);
    }
}

#[test]
fn closed_with_tail_replaces_once_for_eight_waiters_before_any_read() {
    let dir = Sandbox::new();
    let (pool, key, a, mut old) = fixture(&dir);
    let pid = pool.instance_pid(&a).unwrap();
    send(&mut old, &a, b"ending\n");
    until(|| dir.0.join("closed").exists());

    let leases = concurrent_acquire(&pool, &key);
    let b = &leases[0];
    assert_ne!(b.generation, a.generation);
    assert!(leases.iter().all(|l| l.generation == b.generation));
    assert_eq!(pool.stats().starts, 2);
    assert_eq!(pool.health(&a), Health::Draining);
    assert_eq!(pool.instance_pid(&a), Some(pid));
    assert_eq!(
        old.try_write(&a, b"wrong\n").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    denied(old.try_write(b, b"cross\n"));
    let mut current = pool.open_duplex(b).unwrap();
    denied(current.try_read(&a, &mut [0]));
    send(&mut current, b, b"new-request\n");
    receive(&mut current, b, b"new-request");
    drain_once(&mut old, &a);
    pool.maintain();
    assert!(pool.take_exit().is_none());
    let next = pool.instance_pid(b).unwrap();
    assert_eq!(dir.log("starts"), [pid.to_string(), next.to_string()]);
    assert_eq!(
        dir.log("writes"),
        [format!("{pid} ending"), format!("{next} new-request")]
    );
    pool.release(&a).unwrap();
    assert_reaped(pid);
    for lease in leases {
        pool.release(&lease).unwrap();
    }
}

#[test]
fn existing_lease_checks_for_eof_after_previously_queued_bytes_before_writing() {
    let dir = Sandbox::new();
    let (pool, key, a, mut stream) = fixture(&dir);
    let pid = pool.instance_pid(&a).unwrap();
    send(&mut stream, &a, b"queued\n");
    until(|| dir.0.join("queued").exists());
    let b = pool.acquire(&key).unwrap();
    assert_eq!(b.generation, a.generation);
    send(&mut stream, &b, b"ending\n");
    until(|| dir.0.join("closed").exists());

    // 不经过新申请，原持有者也不能再向等待输入的旧进程写入。
    let result = stream.try_write(&a, b"new-request\n");
    if result.is_ok() {
        until(|| dir.log("writes").len() >= 3);
        panic!("旧进程收到请求 {:?}", dir.log("writes"));
    }
    assert_eq!(result.unwrap_err().kind(), ErrorKind::BrokenPipe);
    assert_eq!(pool.health(&b), Health::Draining);
    receive(&mut stream, &b, b"ending");
    drain_once(&mut stream, &a);
    assert_eq!(
        dir.log("writes"),
        [format!("{pid} queued"), format!("{pid} ending")]
    );
    assert_eq!(pool.stats().starts, 1);
    assert!(pool.take_exit().is_none());
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
}

#[test]
fn queued_tail_on_open_output_remains_shareable_and_ordered() {
    let dir = Sandbox::new();
    let (pool, key, a, mut stream) = fixture(&dir);
    let pid = pool.instance_pid(&a).unwrap();
    send(&mut stream, &a, b"queued\n");
    until(|| dir.0.join("queued").exists());
    let leases = concurrent_acquire(&pool, &key);
    assert!(leases.iter().all(|l| l.generation == a.generation));
    assert_eq!(pool.stats().starts, 1);
    send(&mut stream, &leases[0], b"new-request\n");
    receive(&mut stream, &a, b"endingnew-request");
    assert_eq!(
        stream.try_read(&a, &mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(
        dir.log("writes"),
        [format!("{pid} queued"), format!("{pid} new-request")]
    );
    for lease in leases {
        pool.release(&lease).unwrap();
    }
    pool.release(&a).unwrap();
}

#[test]
fn full_probe_buffer_refuses_work_until_the_reader_drains_it() {
    let dir = Sandbox::new();
    let (pool, key, a, mut stream) = fixture(&dir);
    // 每次只让子进程输出 4 KiB，下一次写前探测时暂存。总量达到 256 KiB。
    let mut chunk = vec![b' '; 4096];
    chunk[4095] = b'x';
    for count in 1..=64 {
        send(&mut stream, &a, b"chunk\n");
        until(|| fs::metadata(dir.0.join("chunks")).is_ok_and(|m| m.len() == count));
    }
    assert!(matches!(pool.acquire(&key), Err(PoolError::StartFailed(_))));
    assert_eq!(
        stream.try_write(&a, b"denied\n").unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(pool.health(&a), Health::Ready);
    assert!(pool.take_exit().is_none());

    receive(&mut stream, &a, &chunk.repeat(64));
    let b = pool.acquire(&key).unwrap();
    assert_eq!(a.generation, b.generation);
    send(&mut stream, &b, b"after\n");
    receive(&mut stream, &b, b"after");
    assert_eq!(pool.stats().starts, 1);
    assert_eq!(dir.log("writes").len(), 65);
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
}
