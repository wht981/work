use super::{
    ingest_one, json, query, run_event, task_event, task_row, with_test_anchor_scope,
    IncomingEvent, IngestOutcome, Rig, RowFact, ARCHIVE,
};

#[test]
fn duplicate_event_same_quadruple_is_idempotent_without_revision_advance() {
    let mut rig = Rig::new();
    let ev = task_event("local", "e1", 1);
    let first = ingest_one(&mut rig, &ev, task_row(1, "2026-12-25T00:00:01Z", "第一版"));
    assert!(matches!(first, IngestOutcome::Applied { .. }));
    assert_eq!(rig.log_count(), 1);
    let second = ingest_one(&mut rig, &ev, task_row(1, "2026-12-25T00:00:01Z", "第一版"));
    assert_eq!(second, IngestOutcome::Replayed);
    assert_eq!(rig.log_count(), 1, "重放不推进日志/可见修订");
    assert_eq!(rig.table_count("events_seen"), 1);
}

#[test]
fn same_event_different_payload_or_timestamp_is_quarantined_without_overwrite() {
    let mut rig = Rig::new();
    let ev = run_event("local", "e1", 1, "2026-12-25T00:00:01Z");
    ingest_one(&mut rig, &ev, task_row(1, "2026-12-25T00:00:01Z", "原值"));
    // 同号同载荷但来源时间戳不同：不可变内容不同，隔离。
    let mut changed_time = ev.clone();
    changed_time.payload["occurredAt"] = json!("2026-12-25T00:00:09Z");
    rig.snap.set_rows(
        ARCHIVE,
        "execution",
        "local",
        "e1",
        vec![task_row(1, "2026-12-25T00:00:01Z", "覆盖值")],
    );
    let out = rig.ingest(vec![changed_time]).unwrap();
    assert_eq!(
        out,
        vec![IngestOutcome::Quarantined {
            reason: "same-event-different-content".into()
        }]
    );
    // 同号不同载荷也隔离；隔离条目按完整内容去重，重复投递不膨胀。
    let mut changed_payload = ev.clone();
    changed_payload.payload["runId"] = json!("r2");
    let out = rig.ingest(vec![changed_payload.clone()]).unwrap();
    assert_eq!(
        out,
        vec![IngestOutcome::Quarantined {
            reason: "same-event-different-content".into()
        }]
    );
    let _ = rig.ingest(vec![changed_payload]).unwrap();
    assert_eq!(rig.table_count("events_quarantine"), 2);
    assert_eq!(rig.log_count(), 1);
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].summary, "原值");
    assert_eq!(page.rows[0].revision, 1);
}

#[test]
fn same_revision_different_content_is_quarantined_and_not_overwritten() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 2),
        task_row(2, "2026-12-25T00:00:02Z", "已受理"),
    );
    let out = ingest_one(
        &mut rig,
        &task_event("local", "e2", 2),
        task_row(2, "2026-12-25T00:00:02Z", "未知"),
    );
    assert_eq!(
        out,
        IngestOutcome::Quarantined {
            reason: "same-revision-different-content".into()
        }
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].summary, "已受理");
    assert_eq!(page.rows[0].revision, 2);
    assert_eq!(rig.table_count("events_quarantine"), 1);
}

#[test]
fn dedup_key_separates_accounts_sources_and_archives() {
    let mut rig = Rig::new();
    let ev_a = task_event("acct-a", "same", 1);
    let ev_b = task_event("acct-b", "same", 1);
    ingest_one(
        &mut rig,
        &ev_a,
        with_test_anchor_scope(RowFact::new(
            "Task:a",
            "Task",
            "a",
            1,
            "2026-12-25T00:00:01Z",
            "A",
        )),
    );
    // 不同账户同 eventId 各自独立，且快照内容不同也不会冲突。
    let out = ingest_one(
        &mut rig,
        &ev_b,
        with_test_anchor_scope(RowFact::new(
            "Task:b",
            "Task",
            "b",
            1,
            "2026-12-25T00:00:02Z",
            "B",
        )),
    );
    assert!(matches!(out, IngestOutcome::Applied { .. }));
    assert_eq!(rig.table_count("events_seen"), 2);
    assert_eq!(rig.projection_ids(), vec!["Task:a", "Task:b"]);

    // 不同来源同 eventId 独立。
    let ev_source = IncomingEvent::new(
        ARCHIVE,
        "delivery",
        "acct-a",
        "DeliveryChanged",
        json!({"eventId": "same", "revision": 1, "deliveryId": "d1", "version": "C", "recordedAt": "2026-12-25T00:00:03Z"}),
    );
    rig.snap.set_rows(
        ARCHIVE,
        "delivery",
        "acct-a",
        "same",
        vec![with_test_anchor_scope(RowFact::new(
            "Delivery:d1",
            "Delivery",
            "d1",
            1,
            "2026-12-25T00:00:03Z",
            "交付",
        ))],
    );
    assert!(matches!(
        rig.ingest(vec![ev_source]).unwrap()[0],
        IngestOutcome::Applied { .. }
    ));
    // 不同档案同 eventId 独立，不串投影/去重。
    let ev_other_archive = IncomingEvent::new(
        "archive-other",
        "project",
        "acct-a",
        "TaskChanged",
        json!({"eventId": "same", "revision": 1, "taskId": "t1"}),
    );
    rig.snap.set_rows(
        "archive-other",
        "project",
        "acct-a",
        "same",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:t1",
            "Task",
            "t1",
            1,
            "2026-12-25T00:00:04Z",
            "异档案",
        ))],
    );
    assert!(matches!(
        rig.ingest(vec![ev_other_archive]).unwrap()[0],
        IngestOutcome::Applied { .. }
    ));
    assert_eq!(rig.table_count("events_seen"), 4);
    // 其他档案的投影不进入本档案查询。
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows.len(), 2);
    assert!(page.rows.iter().all(|r| r.id != "Delivery:d1"));
}

#[test]
fn stale_lower_revision_never_regresses_or_resurrects() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e2", 2),
        task_row(2, "2026-12-25T00:00:02Z", "已受理"),
    );
    // 迟到的旧修订 unknown 不覆盖已受理，也不回退修订。
    let out = ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "复检未核清"),
    );
    assert_eq!(out, IngestOutcome::Stale);
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].summary, "已受理");
    assert_eq!(page.rows[0].revision, 2);
    assert_eq!(rig.log_count(), 1);

    // 删除后保留最小修订上界，迟到旧记录不能复活。
    let deleted = task_row(3, "2026-12-25T00:00:03Z", "").with_deleted();
    ingest_one(&mut rig, &task_event("local", "e3", 3), deleted);
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.is_empty());
    let out = ingest_one(
        &mut rig,
        &task_event("local", "e4", 2),
        task_row(2, "2026-12-25T00:00:04Z", "复活尝试"),
    );
    assert_eq!(out, IngestOutcome::Stale);
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.is_empty());
}

#[test]
fn private_only_edit_does_not_move_visible_row_or_revision() {
    let mut rig = Rig::new();
    let hidden_v1 = task_row(1, "2026-12-25T00:00:01Z", "私有 v1").hidden_summary();
    ingest_one(&mut rig, &task_event("local", "e1", 1), hidden_v1);
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].revision, 1);
    assert_eq!(page.rows[0].updated_at, "2026-12-25T00:00:01Z");
    assert_eq!(page.rows[0].summary, "");
    assert_eq!(rig.log_count(), 1);

    let hidden_v2 = task_row(2, "2026-12-25T00:00:09Z", "私有 v2").hidden_summary();
    let out = ingest_one(&mut rig, &task_event("local", "e2", 2), hidden_v2);
    assert_eq!(out, IngestOutcome::Unchanged);
    assert_eq!(rig.log_count(), 1, "私有字段变化不产生可见日志");
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].revision, 1);
    assert_eq!(page.rows[0].updated_at, "2026-12-25T00:00:01Z");
    assert_eq!(page.rows[0].summary, "");

    let public_v3 = task_row(3, "2026-12-25T00:00:10Z", "公开 v3");
    let out = ingest_one(&mut rig, &task_event("local", "e3", 3), public_v3);
    assert!(matches!(out, IngestOutcome::Applied { .. }));
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows[0].revision, 3);
    assert_eq!(page.rows[0].summary, "公开 v3");
}

#[test]
fn b4_seen_and_quarantine_store_only_fingerprint_and_prune_clears_old_basis() {
    let mut rig = Rig::new();
    let event = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskChanged",
        json!({"eventId": "e1", "revision": 1, "taskId": "t-secret", "note": "机密载荷XYZ"}),
    );
    ingest_one(
        &mut rig,
        &event,
        task_row(1, "2026-12-25T00:00:01Z", "机密摘要ABC"),
    );
    let mut conflict = event.clone();
    conflict.payload["note"] = json!("机密载荷XYZ 改");
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e1",
        vec![task_row(1, "2026-12-25T00:00:01Z", "机密摘要ABC")],
    );
    assert_eq!(
        rig.ingest(vec![conflict]).unwrap(),
        vec![IngestOutcome::Quarantined {
            reason: "same-event-different-content".into()
        }]
    );
    // 台账列只含不可逆指纹，不含事件载荷、摘要或旧正文。
    let seen_fp: Vec<String> = {
        let mut stmt = rig
            .db
            .prepare("SELECT fingerprint FROM events_seen")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let quar_fp: Vec<String> = {
        let mut stmt = rig
            .db
            .prepare("SELECT fingerprint FROM events_quarantine")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(seen_fp.len(), 1);
    assert_eq!(quar_fp.len(), 1);
    for fp in seen_fp.iter().chain(quar_fp.iter()) {
        assert_eq!(fp.len(), 32);
        assert!(fp.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(!fp.contains("机密摘要ABC"));
        assert!(!fp.contains("机密载荷XYZ"));
    }
    let q = rig.quarantine_entries().unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].reason, "same-event-different-content");
    assert!(!q[0].fingerprint.contains("机密"));
    // 冲突仍可检出（再次同号改内容仍隔离，但隔离条目不重复膨胀）。
    let mut conflict2 = event.clone();
    conflict2.payload["note"] = json!("机密载荷XYZ 二次改");
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e1",
        vec![task_row(1, "2026-12-25T00:00:01Z", "机密摘要ABC")],
    );
    let _ = rig.ingest(vec![conflict2]).unwrap();
    assert_eq!(rig.quarantine_entries().unwrap().len(), 2);
    // 保留窗口清理后旧去重/隔离依据与旧日志不可从表恢复。
    let head = rig.log_count();
    rig.prune_before(head + 1).unwrap();
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.table_count("events_quarantine"), 0);
    assert_eq!(rig.table_count("events_log"), 0);
    let dump: String = rig
        .db
        .query_row(
            "SELECT COALESCE(group_concat(fingerprint), '') FROM events_seen",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(dump.is_empty());
}
