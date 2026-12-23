//! Both observation points are installed on the very core that handles
//! desktop calls. The approved control must trigger both.
use crate::{Core, Outcome};
use anyhow::Result;
use handoff::*;
use mock_codex::Wire;
use mock_pool::PoolStub;

fn fixture() -> Result<Core<PoolStub, Wire>> {
    Ok(Core::memory()?.with_ports(PoolStub::default(), Wire::default()))
}
fn counters(c: &Core<PoolStub, Wire>) -> (usize, usize, usize, usize) {
    (
        c.pool.requests,
        c.pool.starts,
        c.wire.sent.len(),
        c.wire.reads,
    )
}
fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "work-{}-{}-{}.sqlite",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn no_grant_and_manual_report_never_reach_service() -> Result<()> {
    let mut c = fixture()?;
    let r = sample().request;
    assert_eq!(c.dispatch(&r, 10)?, Outcome::Denied);
    assert_eq!(counters(&c), (0, 0, 0, 0));
    c.mock_approve(&r, 20)?;
    assert!(c.reading()?.snapshot.report.attempt.is_none());
    let first = c.select(0, "ime-c")?;
    let mut d = Decision {
        target: first.report.target,
        event: first.report.event,
        version: "C".into(),
        action: "defer".into(),
        reason: String::new(),
    };
    c.save(1, &first.scene, Some(&d))?;
    assert_eq!(c.read()?.decision, Some(d.clone()));
    let second = c.select(2, "design-c")?;
    d.target = second.report.target;
    d.event = second.report.event;
    d.action = "return".into();
    d.reason = "仅本地".into();
    c.save(3, &second.scene, Some(&d))?;
    assert_eq!(c.reading()?.snapshot.decision, Some(d));
    assert_eq!(counters(&c), (0, 0, 0, 0));
    assert!(matches!(c.dispatch(&r, 11)?, Outcome::Accepted(_)));
    assert_eq!(counters(&c), (1, 1, 1, 0));
    Ok(())
}
#[test]
fn invalidated_before_dispatch() -> Result<()> {
    for expected in [
        Outcome::Revoked,
        Outcome::Expired,
        Outcome::Stale,
        Outcome::Conflict,
        Outcome::Denied,
    ] {
        let mut c = fixture()?;
        let mut r = sample().request;
        c.mock_approve(&r, 20)?;
        match expected {
            Outcome::Revoked => c.revoke(&r.id)?,
            Outcome::Stale => {
                c.db.execute("UPDATE tasks SET current_version='D' WHERE id='WK-42'", [])?;
            }
            Outcome::Conflict => r.budget = 2,
            Outcome::Denied => r.id.push('!'),
            _ => (),
        }
        let now = if expected == Outcome::Expired { 20 } else { 19 };
        assert_eq!(c.dispatch(&r, now)?, expected);
        assert_eq!(counters(&c), (0, 0, 0, 0));
    }
    Ok(())
}
#[test]
fn once_only_and_single_writer() -> Result<()> {
    let mut c = fixture()?;
    let mut r = sample().request;
    c.mock_approve(&r, 20)?;
    for _ in 0..2 {
        assert_eq!(
            c.dispatch(&r, 10)?,
            Outcome::Accepted("mock/check-1".into())
        );
    }
    r.destination = "network".into();
    assert_eq!(c.dispatch(&r, 11)?, Outcome::Conflict);
    assert!(c.mock_approve(&r, 20).is_err());
    r = sample().request;
    r.id.push('2');
    assert_eq!(c.dispatch(&r, 11)?, Outcome::Denied);
    c.mock_approve(&r, 20)?;
    assert_eq!(c.dispatch(&r, 11)?, Outcome::Busy);
    assert_eq!(counters(&c), (1, 1, 1, 0));
    assert_eq!(c.wire.sent[0].1, sample().request);
    assert!(c.pool.active.is_empty());
    Ok(())
}
#[test]
fn lost_receipt_reopens_unknown_and_only_reads_original_attempt() -> Result<()> {
    let path = temp("lost");
    let r = sample().request;
    {
        let mut c = Core::open(&path)?.with_ports(
            PoolStub::default(),
            Wire {
                lose_receipt: true,
                ..Default::default()
            },
        );
        c.mock_approve(&r, 20)?;
        assert_eq!(c.dispatch(&r, 10)?, Outcome::Unknown);
        assert_eq!(counters(&c), (1, 1, 1, 0));
    }
    {
        let mut c = Core::open(&path)?.with_ports(PoolStub::default(), Wire::default());
        for _ in 0..3 {
            assert_eq!(c.dispatch(&r, 11)?, Outcome::Unknown);
        }
        assert_eq!(counters(&c), (0, 0, 0, 0));
        let mut other = r.clone();
        other.id.push('2');
        c.mock_approve(&other, 20)?;
        assert_eq!(c.dispatch(&other, 11)?, Outcome::Busy);
        c.wire.lookup_result = Some((other, "other".into()));
        assert_eq!(c.reconcile(&r, 11)?, Outcome::Unknown);
        assert_eq!(counters(&c), (0, 0, 0, 1));
        c.wire.lookup_result = Some((r.clone(), "receipt".into()));
        assert_eq!(c.reconcile(&r, 12)?, Outcome::Accepted("receipt".into()));
        assert_eq!(c.dispatch(&r, 13)?, Outcome::Accepted("receipt".into()));
        assert_eq!(counters(&c), (0, 0, 0, 2));
    }
    let mut c = Core::open(&path)?.with_ports(PoolStub::default(), Wire::default());
    assert_eq!(c.reconcile(&r, 14)?, Outcome::Accepted("receipt".into()));
    assert_eq!(counters(&c), (0, 0, 0, 0));
    drop(c);
    std::fs::remove_file(path)?;
    Ok(())
}
#[test]
fn no_lookup_without_live_read_scope() -> Result<()> {
    for revoke in [false, true] {
        let mut c = fixture()?;
        c.wire.lose_receipt = true;
        let r = sample().request;
        c.mock_approve(&r, 20)?;
        assert_eq!(c.dispatch(&r, 10)?, Outcome::Unknown);
        if revoke {
            c.revoke(&r.id)?;
        }
        assert_eq!(
            c.reconcile(&r, if revoke { 11 } else { 20 })?,
            Outcome::Unknown
        );
        assert_eq!(counters(&c), (1, 1, 1, 0));
    }
    Ok(())
}
#[derive(Default)]
struct Refuse {
    calls: usize,
}
impl Pool for Refuse {
    fn acquire(&mut self, _: Config) -> Option<Lease> {
        self.calls += 1;
        None
    }
    fn release(&mut self, _: &Lease) {
        panic!("no lease")
    }
    fn take_exit(&mut self) -> Option<Exit> {
        None
    }
}
#[test]
fn failed_acquire_is_final_and_releases_writer_only_for_fresh_grant() -> Result<()> {
    let path = temp("refused");
    let mut r = sample().request;
    {
        let mut c = Core::open(&path)?.with_ports(Refuse::default(), Wire::default());
        c.mock_approve(&r, 20)?;
        assert_eq!(c.dispatch(&r, 10)?, Outcome::NotSent);
        assert_eq!(c.dispatch(&r, 11)?, Outcome::NotSent);
        assert_eq!((c.pool.calls, c.wire.sent.len()), (1, 0));
    }
    let mut c = Core::open(&path)?.with_ports(PoolStub::default(), Wire::default());
    assert_eq!(c.reconcile(&r, 12)?, Outcome::NotSent);
    assert_eq!(c.dispatch(&r, 13)?, Outcome::NotSent);
    assert!(c.mock_approve(&r, 20).is_err());
    r.budget += 1;
    assert_eq!(c.dispatch(&r, 13)?, Outcome::Conflict);
    r.budget -= 1;
    r.id.push('2');
    assert_eq!(c.dispatch(&r, 13)?, Outcome::Denied);
    assert_eq!(counters(&c), (0, 0, 0, 0));
    c.mock_approve(&r, 20)?;
    for _ in 0..2 {
        assert!(matches!(c.dispatch(&r, 14)?, Outcome::Accepted(_)));
    }
    assert_eq!(counters(&c), (1, 1, 1, 0));
    drop(c);
    std::fs::remove_file(path)?;
    Ok(())
}
