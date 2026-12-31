//! H7. Own only the allowlisted echo processes created in this test.
#![cfg(unix)]
use handoff::Lease;
use mock_pool::{DuplexFactory, DuplexLease, Health, LeaseKey, ManualClock, Policy, ProcessPool};
use std::{
    io::ErrorKind,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

fn key(profile: &str) -> LeaseKey {
    let mut key = LeaseKey::shareable("fixture", profile, "/bin/cat");
    key.protocol = "echo".into();
    key.work_dir = std::env::temp_dir().to_str().unwrap().into();
    key
}

fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "synthetic process deadline");
        thread::sleep(Duration::from_millis(2));
    }
}

fn byte(pipe: &mut DuplexLease, lease: &Lease, expected: u8) {
    let mut buf = [0];
    wait(|| match pipe.try_read(lease, &mut buf) {
        Ok(1) => {
            assert_eq!(buf[0], expected);
            true
        }
        Err(e) if e.kind() == ErrorKind::WouldBlock => false,
        other => panic!("unexpected read {other:?}"),
    });
}

#[test]
fn h7_normal() {
    let (a, b) = (key("left"), key("right"));
    let clock = ManualClock::new();
    let pool = ProcessPool::new(
        DuplexFactory::new([a.clone(), b.clone()]),
        clock.clone(),
        Policy::default(),
    );
    let gate = Barrier::new(2);
    let get = || {
        gate.wait();
        pool.acquire(&a).unwrap()
    };
    let (first, second) = thread::scope(|s| {
        let other = s.spawn(get);
        (get(), other.join().unwrap())
    });
    assert_ne!(first.id, second.id);
    assert_eq!(
        pool.instance_pid(&first).unwrap(),
        pool.instance_pid(&second).unwrap()
    );
    assert_eq!(pool.stats().starts, 1);
    let third = pool.acquire(&b).unwrap();
    assert_ne!(pool.instance_pid(&first), pool.instance_pid(&third));
    let mut pipe = pool.open_duplex(&first).unwrap();
    pool.release(&first).unwrap();
    assert!(pipe.try_write(&first, b"old").is_err());
    assert!(pipe.try_write(&third, b"other").is_err());
    assert_eq!(pipe.try_write(&second, b"b").unwrap(), 1);
    byte(&mut pipe, &second, b'b');
    pool.release(&second).unwrap();
    pool.release(&third).unwrap();
    clock.advance(31000);
    pool.maintain();
    assert_eq!(pool.stats().starts, 2);
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn h7_reject() {
    let a = key("shared");
    let pool = ProcessPool::new(
        DuplexFactory::new([a.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let old = pool.acquire(&a).unwrap();
    let mut stream = pool.open_duplex(&old).unwrap();
    assert_eq!(stream.try_write(&old, b"a").unwrap(), 1);
    stream.close_input(&old).unwrap();
    assert!(stream.try_write(&old, b"retry").is_err());
    wait(|| {
        pool.maintain();
        pool.health(&old) == Health::Invalid
    });
    let exit = pool.take_exit().unwrap();
    assert_eq!(exit.affected, [old.clone()]);
    assert_eq!(
        (exit.instance, exit.generation),
        (old.instance, old.generation)
    );
    assert_eq!(pool.stats().starts, 1);
    let next = pool.acquire(&a).unwrap();
    assert_ne!(old.generation, next.generation);
    let mut fresh = pool.open_duplex(&next).unwrap();
    assert!(pool.open_duplex(&old).is_err());
    assert!(fresh.try_write(&old, b"stale").is_err());
    assert!(stream.try_write(&next, b"foreign").is_err());
    assert_eq!(fresh.try_write(&next, b"b").unwrap(), 1);
    byte(&mut fresh, &next, b'b');
    byte(&mut stream, &old, b'a');
    assert!(pool.take_exit().is_none());
    assert_eq!(pool.stats().starts, 2);
    pool.release(&old).unwrap();
    pool.release(&next).unwrap();
}
