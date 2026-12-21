use handoff::*;
use mock_codex::Wire;
use mock_pool::PoolStub;
use work_desktop::*;

#[test]
fn no_grant_and_manual_report_never_reach_service() -> anyhow::Result<()> {
    let mut db = records::memory()?;
    let mut pool = PoolStub::default();
    let mut wire = Wire::default();
    records::select(&mut db, 0, "ime-c")?;
    let report = records::select(&mut db, 1, "design-c")?;
    let decision = Decision {
        target: report.report.target.clone(),
        version: "C".into(),
        event: report.report.event.clone(),
        action: "return".into(),
        reason: "仅本地".into(),
    };
    records::save(&mut db, 2, &report.scene, Some(&decision))?;
    assert_eq!(records::read(&db)?.decision, Some(decision));
    assert_eq!(
        (pool.starts, pool.requests, wire.sent.len(), wire.reads),
        (0, 0, 0, 0)
    );
    assert_eq!(report.report.version, "C");
    assert!(report.report.attempt.is_none());
    let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
    assert_eq!(gate.dispatch(&sample().request, 10)?, Outcome::Denied);
    assert_eq!(
        (pool.starts, pool.requests, wire.sent.len(), wire.reads),
        (0, 0, 0, 0)
    );
    Ok(())
}

#[test]
fn invalidated_before_dispatch() -> anyhow::Result<()> {
    for expected in [
        Outcome::Revoked,
        Outcome::Expired,
        Outcome::Stale,
        Outcome::Conflict,
        Outcome::Denied,
    ] {
        let mut db = records::memory()?;
        let (mut pool, mut wire) = (PoolStub::default(), Wire::default());
        let mut r = sample().request;
        Gate::new(&mut db, &mut pool, &mut wire).mock_approve(&r, 20)?;
        match expected {
            Outcome::Revoked => Gate::new(&mut db, &mut pool, &mut wire).revoke(&r.id)?,
            Outcome::Stale => {
                db.execute("UPDATE tasks SET current_version='D' WHERE id='WK-42'", [])?;
            }
            Outcome::Conflict => r.budget = 2,
            Outcome::Denied => r.id.push('!'),
            _ => (),
        }
        let now = if expected == Outcome::Expired { 20 } else { 19 };
        assert_eq!(
            Gate::new(&mut db, &mut pool, &mut wire).dispatch(&r, now)?,
            expected
        );
        assert_eq!((pool.requests, pool.starts, wire.sent.len()), (0, 0, 0));
    }
    Ok(())
}

#[test]
fn once_only_and_single_writer() -> anyhow::Result<()> {
    let mut db = records::memory()?;
    let (mut pool, mut wire) = (PoolStub::default(), Wire::default());
    let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
    let mut r = sample().request;
    gate.mock_approve(&r, 20)?;
    for _ in 0..2 {
        assert_eq!(
            gate.dispatch(&r, 10)?,
            Outcome::Accepted("mock/check-1".into())
        )
    }
    r.destination = "network".into();
    assert_eq!(gate.dispatch(&r, 11)?, Outcome::Conflict);
    assert!(gate.mock_approve(&r, 20).is_err());
    r = sample().request;
    r.id.push('2');
    assert_eq!(gate.dispatch(&r, 11)?, Outcome::Denied);
    gate.mock_approve(&r, 20)?;
    assert_eq!(gate.dispatch(&r, 11)?, Outcome::Busy);
    assert_eq!(wire.sent.len(), 1);
    assert_eq!(wire.sent[0].1, sample().request);
    assert_eq!(pool.starts, 1);
    assert!(pool.active.is_empty());
    Ok(())
}

#[test]
fn lost_receipt_reopens_unknown_and_only_reads_original_attempt() -> anyhow::Result<()> {
    let file = std::env::temp_dir().join(format!(
        "work-lost-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut pool = PoolStub::default();
    let mut wire = Wire {
        lose_receipt: true,
        ..Default::default()
    };
    let r = sample().request;
    {
        let mut db = records::open(&file)?;
        let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
        gate.mock_approve(&r, 20)?;
        assert_eq!(gate.dispatch(&r, 10)?, Outcome::Unknown);
    }
    {
        let mut db = records::open(&file)?;
        let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
        assert_eq!(gate.dispatch(&r, 11)?, Outcome::Unknown);
        assert_eq!(gate.reconcile(&r, 11)?, Outcome::Unknown);

        assert_eq!((wire.sent.len(), wire.reads, pool.requests), (1, 1, 1));
        wire.lookup_result = Some((r.clone(), "receipt".into()));
        let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
        assert_eq!(gate.reconcile(&r, 12)?, Outcome::Accepted("receipt".into()));
        assert_eq!(gate.dispatch(&r, 13)?, Outcome::Accepted("receipt".into()));
        assert_eq!((wire.sent.len(), wire.reads, pool.starts), (1, 2, 1));
    }
    std::fs::remove_file(file)?;
    Ok(())
}

#[test]
fn no_lookup_without_live_read_scope() -> anyhow::Result<()> {
    let mut db = records::memory()?;
    let mut pool = PoolStub::default();
    let mut wire = Wire {
        lose_receipt: true,
        ..Default::default()
    };
    let mut gate = Gate::new(&mut db, &mut pool, &mut wire);
    let r = sample().request;
    gate.mock_approve(&r, 20)?;
    assert_eq!(gate.dispatch(&r, 10)?, Outcome::Unknown);
    assert_eq!(gate.reconcile(&r, 20)?, Outcome::Unknown);
    gate.revoke(&r.id)?;
    assert_eq!(gate.reconcile(&r, 21)?, Outcome::Unknown);
    assert_eq!((wire.reads, wire.sent.len()), (0, 1));
    Ok(())
}
