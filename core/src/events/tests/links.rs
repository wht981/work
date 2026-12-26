use super::{
    assert_failure, json, query, with_test_link_scope, IncomingEvent, IngestOutcome, LinkFact,
    PairRead, Rig, ARCHIVE,
};

#[test]
fn link_batch_missing_snapshot_resets_whole_batch_without_partial_writes() {
    let mut rig = Rig::new();
    let left = |rev| {
        with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: "a".into(),
            mark: "assigned".into(),
            revision: rev,
            updated_at: "2026-12-25T00:00:01Z".into(),
            provenance: vec!["TaskLink".into()],
            anchor_ids: Vec::new(),
            scope_id: None,
        })
    };
    let right = |rev| {
        with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: "b".into(),
            mark: "related".into(),
            revision: rev,
            updated_at: "2026-12-25T00:00:01Z".into(),
            provenance: vec!["TaskLink".into()],
            anchor_ids: Vec::new(),
            scope_id: None,
        })
    };
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(left(1)));
    rig.snap
        .set_link("T", "Chat", "b", PairRead::Present(right(1)));
    let e1 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "seed-a", "at": "2026-12-25T00:00:01Z"}),
    );
    let e2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "seed-b", "at": "2026-12-25T00:00:01Z"}),
    );
    rig.ingest(vec![e1.clone(), e2.clone()]).unwrap();
    assert_eq!(rig.projection_ids().len(), 2);
    let before_log = rig.log_count();
    let before_seen = rig.table_count("events_seen");
    let before_q = query("links", "links", 1);
    let before_page = rig.query(&before_q, None).unwrap();
    let before_page_cursor = before_page.page.page_cursor_id.clone().unwrap();
    let before_cursor = rig
        .query(&before_q, Some(&before_page_cursor))
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let before_sub = rig
        .subscribe("links", &before_cursor, "links-before")
        .unwrap();

    // 一端缺快照：整批 reset，现有投影与游标不受影响。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(left(2)));
    rig.snap.set_link("T", "Chat", "b", PairRead::Missing);
    let a2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "transfer", "linked": true, "mark": "related", "at": "2026-12-25T00:00:02Z"}),
    );
    let b2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "transfer", "linked": true, "mark": "assigned", "at": "2026-12-25T00:00:02Z"}),
    );
    assert_failure(rig.ingest(vec![a2.clone(), b2.clone()]), "reset");
    assert_eq!(rig.projection_ids().len(), 2);
    assert_eq!(rig.log_count(), before_log);
    assert_eq!(rig.table_count("events_seen"), before_seen);
    let after_page = rig.query(&before_q, None).unwrap();
    assert_eq!(after_page.rows, before_page.rows);
    // 旧快照分页游标与订阅游标仍可用（未部分推进）。
    let page2 = rig.query(&before_q, Some(&before_page_cursor)).unwrap();
    assert_eq!(page2.rows.len(), 1);
    let batch = rig.read(&before_sub.id, &before_cursor).unwrap();
    assert!(batch.changes.is_empty());
}

#[test]
fn link_notice_missing_mark_or_linked_never_infers_unbind_and_shared_change_id_not_merged() {
    let mut rig = Rig::new();
    let link = |kind_target: &str, mark: &str, rev| {
        with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: kind_target.into(),
            mark: mark.into(),
            revision: rev,
            updated_at: "2026-12-25T00:00:01Z".into(),
            provenance: vec![],
            anchor_ids: Vec::new(),
            scope_id: None,
        })
    };
    rig.snap.set_link(
        "T",
        "Chat",
        "a",
        PairRead::Present(link("a", "assigned", 1)),
    );
    rig.snap
        .set_link("T", "Chat", "b", PairRead::Present(link("b", "related", 1)));
    let seed_a = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "seed", "at": "2026-12-25T00:00:01Z"}),
    );
    let seed_b = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "seed", "at": "2026-12-25T00:00:01Z"}),
    );
    rig.ingest(vec![seed_a, seed_b]).unwrap();

    // 缺 linked/mark 的旧版通知：快照仍为 present 则保持关系，不解绑。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(link("a", "related", 2)));
    let legacy = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "transfer", "at": "2026-12-25T00:00:02Z"}),
    );
    let out = rig.ingest(vec![legacy.clone()]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let q = query("links", "links", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    let row_a = rows.iter().find(|r| r.id.contains("|a")).unwrap();
    assert_eq!(row_a.summary, "related");
    // 重投同一 eventId 幂等，不顺带应用共用 changeId 的另一端。
    let out = rig.ingest(vec![legacy]).unwrap();
    assert_eq!(out, vec![IngestOutcome::Replayed]);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(
        rows.iter().find(|r| r.id.contains("|b")).unwrap().summary,
        "related"
    );
    assert_eq!(rows.len(), 2);

    // 来源明确确认解除才移除该对；另一端保留。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::ConfirmedAbsent { revision: 3 });
    let unlink = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a3", "revision": 3, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "unlink", "linked": false, "at": "2026-12-25T00:00:03Z"}),
    );
    assert!(matches!(
        rig.ingest(vec![unlink]).unwrap()[0],
        IngestOutcome::Applied { .. }
    ));
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].id.contains("|b"));
    // 深夜旧修订（低于墓碑上界）不复活已解除关系。
    rig.snap.set_link(
        "T",
        "Chat",
        "a",
        PairRead::Present(link("a", "assigned", 2)),
    );
    let stale = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a-old", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "old", "at": "2026-12-25T00:00:01Z"}),
    );
    let out = rig.ingest(vec![stale]).unwrap();
    assert_eq!(out, vec![IngestOutcome::Stale]);
    assert_eq!(rig.query(&q, None).unwrap().rows.len(), 1);
}

#[test]
fn link_pair_stale_wrong_or_incomplete_snapshot_resets_without_touching_rows() {
    let mut rig = Rig::new();
    let fact = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "a".into(),
        mark: "assigned".into(),
        revision: 2,
        updated_at: "2026-12-25T00:00:02Z".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(fact.clone()));
    let e1 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "c", "at": "2026-12-25T00:00:02Z"}),
    );
    rig.ingest(vec![e1]).unwrap();
    let q = query("links", "links", 10);
    let before = rig.query(&q, None).unwrap().rows;

    let e2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a3", "revision": 3, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "c", "at": "2026-12-25T00:00:03Z"}),
    );
    for outcome in [
        PairRead::Stale { revision: 2 },
        PairRead::Incomplete("缺 mark".into()),
        PairRead::WrongPair,
    ] {
        rig.snap.set_link("T", "Chat", "a", outcome);
        assert_failure(rig.ingest(vec![e2.clone()]), "reset");
        assert_eq!(rig.query(&q, None).unwrap().rows, before);
    }
    rig.snap.set_link(
        "T",
        "Chat",
        "a",
        PairRead::Present(with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: "other".into(),
            mark: "assigned".into(),
            revision: 3,
            updated_at: "x".into(),
            provenance: vec![],
            anchor_ids: Vec::new(),
            scope_id: None,
        })),
    );
    assert_failure(rig.ingest(vec![e2.clone()]), "reset");
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Unavailable("离线".into()));
    assert_failure(rig.ingest(vec![e2.clone()]), "unavailable");
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Unsupported("未知".into()));
    assert_failure(rig.ingest(vec![e2]), "unsupported");
}

#[test]
fn link_batch_conflict_rolls_back_other_end_and_keeps_quarantine() {
    let mut rig = Rig::new();
    let left = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "a".into(),
        mark: "assigned".into(),
        revision: 1,
        updated_at: "t1".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    let right = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "b".into(),
        mark: "related".into(),
        revision: 1,
        updated_at: "t1".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    rig.snap.set_link("T", "Chat", "a", PairRead::Present(left));
    rig.snap
        .set_link("T", "Chat", "b", PairRead::Present(right));
    let seed = |target: &str, rev: i64, ev: &str| {
        IncomingEvent::new(
            ARCHIVE,
            "project",
            "local",
            "TaskLinkChanged",
            json!({"eventId": ev, "revision": rev, "taskId": "T", "targetKind": "Chat", "targetId": target, "changeId": "seed", "at": "2026-12-25T00:00:01Z"}),
        )
    };
    rig.ingest(vec![seed("a", 1, "a1"), seed("b", 1, "b1")])
        .unwrap();
    // b 端先以 revision 2 应用一次。
    let right_new = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "b".into(),
        mark: "assigned".into(),
        revision: 2,
        updated_at: "t2".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    rig.snap
        .set_link("T", "Chat", "b", PairRead::Present(right_new.clone()));
    rig.ingest(vec![IncomingEvent::new(ARCHIVE, "project", "local", "TaskLinkChanged", json!({"eventId": "b2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "move", "at": "2026-12-25T00:00:02Z"}))]).unwrap();
    // 再次提交两端：原事件重放不受来源快照变化影响（指纹只含事件不可变内容）；
    // a2 正常应用、b2 判定 Replayed，不误隔离。
    let left_new = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "a".into(),
        mark: "related".into(),
        revision: 2,
        updated_at: "t2".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(left_new));
    rig.snap.set_link(
        "T",
        "Chat",
        "b",
        PairRead::Present(with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: "b".into(),
            mark: "related".into(),
            revision: 2,
            updated_at: "t2".into(),
            provenance: vec![],
            anchor_ids: Vec::new(),
            scope_id: None,
        })),
    );
    let a2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "move", "at": "2026-12-25T00:00:02Z"}),
    );
    let b2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "move", "at": "2026-12-25T00:00:02Z"}),
    );
    let out = rig.ingest(vec![a2, b2.clone()]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    assert_eq!(out[1], IngestOutcome::Replayed);
    let q = query("links", "links", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(
        rows.iter().find(|r| r.id.contains("|a")).unwrap().summary,
        "related"
    );
    assert_eq!(
        rows.iter().find(|r| r.id.contains("|b")).unwrap().summary,
        "assigned"
    );
    assert!(!rig
        .quarantine_entries()
        .unwrap()
        .iter()
        .any(|q| q.reason == "same-event-different-content"));
    // 同 eventId 异载荷仍判 same-event-different-content 隔离。
    let mut forged = b2.clone();
    forged.payload["changeId"] = json!("forged-change");
    let out = rig.ingest(vec![forged]).unwrap();
    assert_eq!(
        out,
        vec![IngestOutcome::Quarantined {
            reason: "same-event-different-content".into()
        }]
    );
}
