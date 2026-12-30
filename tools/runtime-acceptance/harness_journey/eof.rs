// No protocol reader has observed EOF yet. The child is still alive.
#[test]
fn h7_output_closed() {
    let dir = std::env::var_os("WORK_TEST_ROOT").unwrap();
    let marker = std::path::PathBuf::from(&dir).join("closed");
    let mut a = key("eof");
    a.program = "/bin/sh".into();
    a.work_dir = dir.into_string().unwrap();
    a.args = vec!["-c".into(), "exec 1>&-; : > closed; read -r line".into()];
    let pool = ProcessPool::new(
        DuplexFactory::new([a.clone()]),
        ManualClock::new(),
        Policy::default(),
    );
    let old = pool.acquire(&a).unwrap();
    wait(|| marker.exists());
    let next = pool.acquire(&a).unwrap();
    let changed = old.generation != next.generation;
    let starts = pool.stats().starts;
    pool.release(&old).unwrap();
    pool.release(&next).unwrap();
    assert_eq!((changed, starts), (true, 2));
}
