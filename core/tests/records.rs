use handoff::*;
use records::*;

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
    assert_eq!(read(&db)?, c);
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
