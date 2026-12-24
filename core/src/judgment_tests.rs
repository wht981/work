use crate::{
    judgment::{judge, propose},
    reports::*,
    storage::memory,
    Judgment, Supporter,
};
use handoff::*;

#[test]
fn shared_decision_merges_with_both_supporters() -> anyhow::Result<()> {
    let mut db = memory()?;
    let scene = sample().scene;
    let first = read(&db)?;
    let d1 = Decision {
        target: first.report.target,
        event: first.report.event,
        version: "C".into(),
        action: "return".into(),
        reason: "方案一不可行".into(),
    };
    save(&mut db, 0, &scene, Some(&d1))?;
    let next = select(&mut db, 1, "ime-c")?;
    let d2 = Decision {
        target: next.report.target,
        event: next.report.event,
        version: "C".into(),
        action: "return".into(),
        reason: "组字不可用".into(),
    };
    save(&mut db, 2, &scene, Some(&d2))?;
    // One shared decision can be displayed merged, with both supporters.
    assert_eq!(
        judge(&db)?,
        Judgment::Merged {
            action: "return".into(),
            supporters: vec![
                Supporter {
                    event: "design-c".into(),
                    action: "return".into(),
                    reason: "方案一不可行".into(),
                },
                Supporter {
                    event: "ime-c".into(),
                    action: "return".into(),
                    reason: "组字不可用".into(),
                },
            ],
        }
    );
    // The Director's matching proposal is accepted and audited.
    assert!(propose(&mut db, "shared", "两份都要退回")?);
    // A mismatched proposal is rejected but still recorded.
    assert!(!propose(&mut db, "opposed", "臆测分歧")?);
    let rows: Vec<(String, i64)> = db
        .prepare("SELECT relation,accepted FROM proposals ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(
        rows,
        vec![("shared".to_string(), 1), ("opposed".to_string(), 0)]
    );
    // Proposals never become facts.
    assert_eq!(
        db.query_row("SELECT count(*) FROM decisions", [], |r| r.get::<_, i64>(0))?,
        2
    );
    assert!(read(&db)?.review.all_returned);
    Ok(())
}

#[test]
fn opposite_decisions_split_with_both_bases_visible() -> anyhow::Result<()> {
    let mut db = memory()?;
    let scene = sample().scene;
    let first = read(&db)?;
    let d1 = Decision {
        target: first.report.target,
        event: first.report.event,
        version: "C".into(),
        action: "return".into(),
        reason: "证据不足".into(),
    };
    save(&mut db, 0, &scene, Some(&d1))?;
    let next = select(&mut db, 1, "ime-c")?;
    let d2 = Decision {
        target: next.report.target,
        event: next.report.event,
        version: "C".into(),
        action: "defer".into(),
        reason: "等系统输入法结论".into(),
    };
    save(&mut db, 2, &scene, Some(&d2))?;
    // Opposite opinions keep both bases visible, supporters split.
    assert_eq!(
        judge(&db)?,
        Judgment::Split {
            entries: vec![
                Supporter {
                    event: "design-c".into(),
                    action: "return".into(),
                    reason: "证据不足".into(),
                },
                Supporter {
                    event: "ime-c".into(),
                    action: "defer".into(),
                    reason: "等系统输入法结论".into(),
                },
            ],
        }
    );
    assert!(propose(&mut db, "opposed", "意见相反，各自保留依据")?);
    assert!(!propose(&mut db, "shared", "误报一致")?);
    Ok(())
}

#[test]
fn unknown_target_clarifies_first() -> anyhow::Result<()> {
    let mut db = memory()?;
    db.execute("UPDATE tasks SET state='unknown' WHERE id='WK-42'", [])?;
    assert_eq!(
        judge(&db)?,
        Judgment::Clarify {
            target: "WK-42".into()
        }
    );
    assert!(propose(&mut db, "unknown-target", "目标状态未知")?);
    assert!(!propose(&mut db, "shared", "误报")?);
    Ok(())
}

#[test]
fn deferral_suppresses_reinvitation_until_resumed() -> anyhow::Result<()> {
    let mut db = memory()?;
    let scene = sample().scene;
    let first = read(&db)?;
    let mut d = Decision {
        target: first.report.target,
        event: first.report.event,
        version: "C".into(),
        action: "defer".into(),
        reason: "稍后处理".into(),
    };
    save(&mut db, 0, &scene, Some(&d))?;
    assert_eq!(
        judge(&db)?,
        Judgment::Deferred {
            events: vec!["design-c".into()]
        }
    );
    // A deferred item must not be invited again immediately.
    assert!(!read(&db)?.review.queue_pending);
    assert!(propose(&mut db, "deferred", "已暂缓")?);
    d.action = "resume".into();
    d.reason = String::new();
    save(&mut db, 1, &scene, Some(&d))?;
    assert_eq!(judge(&db)?, Judgment::Pending);
    Ok(())
}

#[test]
fn director_proposals_never_write_facts() -> anyhow::Result<()> {
    let mut db = memory()?;
    let before = read(&db)?;
    // Nothing decided yet: every relation claim is false.
    for relation in ["shared", "opposed", "unknown-target", "deferred"] {
        assert!(!propose(&mut db, relation, "试探")?);
    }
    assert!(propose(&mut db, "merged", "未知关系").is_err());
    assert!(propose(&mut db, "shared", &"长".repeat(501)).is_err());
    assert_eq!(read(&db)?, before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM decisions", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM proposals WHERE accepted=1", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
