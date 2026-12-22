use crate::{
    reports::*,
    storage::{memory, open},
};
use handoff::*;

#[test]
fn manual_c_duplicate_conflict_and_late_b() -> anyhow::Result<()> {
    let mut db = memory()?;
    let mut reports = sample().reports;
    let r = &reports[0];
    assert_eq!(read(&db)?.report, *r);
    assert_eq!(import(&db, r)?, Imported::Duplicate);
    assert_eq!(import(&db, &reports[1])?, Imported::New);
    let decision = Decision {
        target: r.target.clone(),
        version: r.version.clone(),
        event: r.event.clone(),
        action: "defer".into(),
        reason: "先继续读".into(),
    };
    save(&mut db, 0, &sample().scene, Some(&decision))?;
    let c = read(&db)?;
    assert_eq!(c.decision, Some(decision));
    assert_eq!(import(&db, &reports[2])?, Imported::New);
    reports[0].evidence.push('!');
    assert_eq!(import(&db, &reports[0])?, Imported::Conflict);
    let mut with_history = read(&db)?;
    assert_eq!(with_history.review.history.take(), Some(reports[2].clone()));
    assert_eq!(with_history, c);
    assert_eq!(import(&db, &reports[2])?, Imported::Duplicate);
    assert_eq!(
        db.query_row("SELECT count(*) FROM reports", [], |r| r.get::<_, i64>(0))?,
        3
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM attempts", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}
#[test]
fn stale_windows_invalid_anchors_and_wrong_versions_are_atomic() -> anyhow::Result<()> {
    let mut db = memory()?;
    let mut scene = sample().scene;
    scene.draft = "写作📄".into();
    scene.note.start = 2;
    scene.note.end = 4;
    scene.note.direction = "backward".into();
    save(&mut db, 0, &scene, None)?;
    let saved = read(&db)?;
    assert!(save(&mut db, 0, &sample().scene, None).is_err());
    let wrong = Decision {
        target: "WK-42".into(),
        version: "B".into(),
        event: "design-c".into(),
        action: "return".into(),
        reason: String::new(),
    };
    assert!(save(&mut db, 1, &scene, Some(&wrong)).is_err());
    scene.note.start = 3;
    assert!(save(&mut db, 1, &scene, None).is_err());
    scene.note.start = 2;
    scene.version = "2".into();
    assert!(save(&mut db, 1, &scene, None).is_err());
    assert_eq!(read(&db)?, saved);
    Ok(())
}

#[test]
fn pick_is_scoped_to_current_catalog_and_previous_decisions_survive() -> anyhow::Result<()> {
    let mut db = memory()?;
    let a = read(&db)?;
    let choice = Decision {
        target: a.report.target.clone(),
        version: "C".into(),
        event: a.report.event.clone(),
        action: "return".into(),
        reason: "核对".into(),
    };
    save(&mut db, 0, &a.scene, Some(&choice))?;
    assert!(select(&mut db, 1, "test-b").is_err());
    assert!(select(&mut db, 0, "ime-c").is_err());
    let b = select(&mut db, 1, "ime-c")?;
    assert_eq!(b.report, sample().reports[1]);
    assert_eq!(b.decision, None);
    assert!(save(&mut db, 2, &a.scene, Some(&choice)).is_err());
    assert_eq!(select(&mut db, 2, "design-c")?.decision, Some(choice));
    Ok(())
}

#[test]
fn resume_only_applies_to_previous_deferral() -> anyhow::Result<()> {
    let mut db = memory()?;
    let s = read(&db)?;
    let mut d = Decision {
        target: s.report.target,
        event: s.report.event,
        version: s.report.version,
        action: "resume".into(),
        reason: String::new(),
    };
    assert!(save(&mut db, 0, &s.scene, Some(&d)).is_err());
    d.action = "defer".into();
    save(&mut db, 0, &s.scene, Some(&d))?;
    d.action = "resume".into();
    save(&mut db, 1, &s.scene, Some(&d))?;
    assert_eq!(read(&db)?.decision, None);
    assert_eq!(
        db.query_row("SELECT count(*) FROM decisions", [], |row| row
            .get::<_, i64>(0))?,
        2
    );
    assert!(save(&mut db, 2, &s.scene, Some(&d)).is_err());
    Ok(())
}

#[test]
fn stale_delivery_keeps_draft_readable_across_reopen() -> anyhow::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "work-stale-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&root)?;
    let path = root.join("sample.sqlite");
    let result = (|| -> anyhow::Result<()> {
        let mut db = open(&path)?;
        let mut scene = read(&db)?.scene;
        scene.draft.push_str("写到一半");
        scene.focus = "draft".into();
        scene.note.start = 2;
        scene.note.end = 6;
        scene.note.direction = "backward".into();
        let mut choice = Decision {
            target: "WK-42".into(),
            version: "C".into(),
            event: "design-c".into(),
            action: "defer".into(),
            reason: String::new(),
        };
        save(&mut db, 0, &scene, Some(&choice))?;
        db.execute("UPDATE tasks SET current_version='D' WHERE id='WK-42'", [])?;
        drop(db);
        let mut db = open(&path)?;
        let restored = read(&db)?;
        assert_eq!(restored.scene, scene);
        assert_eq!(restored.revision, 1);
        assert_eq!(restored.report.version, "C");
        assert_eq!(restored.current_version, "D");
        assert!(restored.decision.is_none());
        for action in ["defer", "resume", "return"] {
            choice.action = action.into();
            assert!(save(&mut db, 1, &sample().scene, Some(&choice)).is_err());
            assert_eq!(read(&db)?, restored);
        }
        scene.draft.push_str("继续");
        assert_eq!(save(&mut db, 1, &scene, None)?, 2);
        drop(db);
        let mut db = open(&path)?;
        assert_eq!(read(&db)?.scene, scene);
        assert_eq!(select(&mut db, 2, "ime-c")?.report.target, "WK-43");
        assert!(select(&mut db, 3, "design-c").is_err());
        assert_eq!(read(&db)?.revision, 3);
        assert_eq!(
            db.query_row("SELECT count(*) FROM decisions", [], |r| r.get::<_, i64>(0))?,
            1
        );
        Ok(())
    })();
    std::fs::remove_dir_all(root)?;
    result
}

#[test]
fn historical_evidence_requires_a_matching_import() -> anyhow::Result<()> {
    let mut core = crate::Core::memory()?;
    let mut historical = sample().reports[2].clone();
    historical.evidence = "来自隔离档案的实际结果，B 未通过".into();
    assert!(core.read()?.review.history.is_none());
    let mut unrelated = historical.clone();
    unrelated.account = "other".into();
    core.import(&unrelated)?;
    assert!(core.read()?.review.history.is_none());
    assert_eq!(core.import(&historical)?, Imported::New);
    let before = core.read()?;
    assert_eq!(before.review.history, Some(historical.clone()));
    assert_eq!(before.report.version, "C");
    assert_eq!(core.import(&historical)?, Imported::Duplicate);
    assert_eq!(core.read()?, before);
    assert!(core.select(0, "ime-c")?.review.history.is_none());
    Ok(())
}
#[test]
fn separate_returns_are_terminal_and_reopen_together() -> anyhow::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "work-returns-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut core = crate::Core::open(&path)?;
    let first = core.read()?;
    let mut d = Decision {
        target: first.report.target,
        event: first.report.event,
        version: "C".into(),
        action: "return".into(),
        reason: "第一份".into(),
    };
    core.save(0, &first.scene, Some(&d))?;
    assert!(core.save(1, &first.scene, Some(&d)).is_err());
    let next = core.select(1, "ime-c")?;
    drop(core);
    let mut core = crate::Core::open(&path)?;
    let read = core.read()?;
    assert_eq!(read.review.first.decision, Some(d.clone()));
    assert!(!read.review.first.can_return && read.review.second.pending && read.review.pending);
    d.target = next.report.target;
    d.event = next.report.event;
    d.reason = "第二份".into();
    core.save(2, &first.scene, Some(&d))?;
    drop(core);
    let mut core = crate::Core::open(&path)?;
    let read = core.read()?;
    assert!(read.review.all_returned && !read.review.pending);
    assert_eq!(read.review.first.decision.unwrap().reason, "第一份");
    assert_eq!(read.review.second.decision, Some(d.clone()));
    assert!(!read.review.second.can_return);
    for action in ["return", "defer", "resume"] {
        d.action = action.into();
        assert!(core.save(3, &first.scene, Some(&d)).is_err());
    }
    let again = core.select(3, "design-c")?;
    assert!(!again.review.pending && again.review.all_returned);
    assert_eq!(again.decision.unwrap().reason, "第一份");
    drop(core);
    std::fs::remove_file(path)?;
    Ok(())
}
