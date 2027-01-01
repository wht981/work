//! A2 · 仅启动本地合成子进程。序号由子进程产生，可观察重复发送和错误复用。
#![cfg(unix)]

use mock_pool::{DuplexFactory, Health, LeaseKey, ManualClock, Policy, PoolError, ProcessPool};
use std::io::{self, ErrorKind, Read, Write};
use std::thread;
use std::time::{Duration, Instant};

const CHILD: &str = r#"
n=0
while IFS= read -r line; do
    n=$((n + 1))
    case "$line" in
        close) exec 0<&-; printf '%s:closed' "$n"; exec /bin/sleep 30 ;;
        exit) printf '%s:tail' "$n"; exit 19 ;;
        *) printf '%s:%s' "$n" "$line" ;;
    esac
done
"#;

type Pool = ProcessPool<DuplexFactory, ManualClock>;

fn fixture() -> (Pool, LeaseKey) {
    let mut key = LeaseKey::shareable("synthetic", "test-profile", "/bin/sh");
    key.protocol = "counter-v1".into();
    key.args = vec!["-c".into(), CHILD.into()];
    key.work_dir = std::env::temp_dir().to_str().unwrap().into();
    let pool = Pool::new(
        DuplexFactory::new([key.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    (pool, key)
}

fn until(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !done() {
        assert!(Instant::now() < deadline, "合成子进程未按期推进");
        thread::sleep(Duration::from_millis(1));
    }
}

fn receive(mut read_chunk: impl FnMut(&mut [u8]) -> io::Result<usize>, expected: &[u8]) {
    let mut buf = vec![0; expected.len()];
    let mut read = 0;
    until(|| match read_chunk(&mut buf[read..]) {
        Ok(0) => panic!("输出提前结束"),
        Ok(n) => {
            read += n;
            read == buf.len()
        }
        Err(error) if error.kind() == ErrorKind::WouldBlock => false,
        Err(error) => panic!("读失败 {error}"),
    });
    assert_eq!(buf, expected);
}

#[track_caller]
fn denied(result: io::Result<usize>) {
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
}

// 与适配器相同的泛型约束，无池依赖、无自制转发层。
fn exchange(stream: &mut (impl Read + Write), bytes: &[u8], expected: &[u8]) {
    assert_eq!(
        stream.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    stream.write_all(bytes).unwrap();
    stream.flush().unwrap();
    receive(|buf| stream.read(buf), expected);
}

#[test]
fn wave_a2_normal() {
    let (pool, key) = fixture();
    let first = pool.acquire(&key).unwrap();
    let mut stream = pool.open_duplex(&first).unwrap();
    // 相同路径不代表相同的启动规格。未登记的变更不能借用在跑的实例。
    for other in [
        LeaseKey {
            account: "other".into(),
            ..key.clone()
        },
        LeaseKey {
            profile: "other".into(),
            ..key.clone()
        },
        LeaseKey {
            args: vec!["-c".into(), "exit 1".into()],
            ..key.clone()
        },
    ] {
        assert!(matches!(
            pool.acquire(&other),
            Err(PoolError::StartFailed(_))
        ));
    }
    let peer = pool.acquire(&key).unwrap();
    assert_eq!(first.generation, peer.generation);
    assert_ne!(first.id, peer.id);
    assert_eq!(
        pool.open_duplex(&peer).err().unwrap().kind(),
        ErrorKind::AlreadyExists
    );
    pool.release(&peer).unwrap();
    denied(stream.try_write(&peer, b"released\n"));
    exchange(&mut stream, b"one\n", b"1:one");
    let remaining = pool.acquire(&key).unwrap();
    pool.release(&first).unwrap();
    denied(stream.write(b"stale\n"));
    denied(stream.read(&mut [0]));
    assert_eq!(stream.try_write(&remaining, b"two\n").unwrap(), 4);
    receive(|buf| stream.try_read(&remaining, buf), b"2:two");
    assert_eq!(pool.stats().starts, 1);
    pool.release(&remaining).unwrap();
    drop(stream);
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn wave_a2_reject() {
    let (pool, key) = fixture();
    let first = pool.acquire(&key).unwrap();
    let mut old = pool.open_duplex(&first).unwrap();
    assert_eq!(old.write(b"close\n").unwrap(), 6);
    // 确认子进程已关闭输入，仍保留输出。不能靠业务试写才能发现。
    receive(|buf| old.read(buf), b"1:cl");
    let next = pool.acquire(&key).unwrap();
    assert_ne!(first.generation, next.generation);
    assert_eq!(pool.health(&first), Health::Draining);
    assert!(pool.take_exit().is_none());
    assert_eq!(
        old.write(b"lost\n").unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
    receive(|buf| old.read(buf), b"osed");
    denied(old.try_write(&next, b"cross\n"));
    pool.release(&first).unwrap();

    let mut stream = pool.open_duplex(&next).unwrap();
    denied(stream.try_write(&first, b"cross\n"));
    assert_eq!(stream.write(b"exit\n").unwrap(), 5);
    until(|| pool.health(&next) == Health::Invalid);
    denied(stream.write(b"retry\n"));
    receive(|buf| stream.read(buf), b"1:tail");
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    let exit = pool.take_exit().unwrap();
    assert_eq!(exit.instance, next.instance);
    assert_eq!(exit.generation, next.generation);
    assert_eq!(exit.affected.as_slice(), std::slice::from_ref(&next));
    pool.release(&next).unwrap();
    pool.maintain();
    assert!(pool.take_exit().is_none());
    assert_eq!(pool.stats().starts, 2);
    assert_eq!(pool.stats().instances, 0);
}
