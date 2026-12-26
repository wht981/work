use super::{
    assert_failure, envelope_mapping, ingest_one, init, json, normalize_event, query, task_event,
    task_row, with_test_link_scope, Connection, Failure, IncomingEvent, LinkFact, PairRead, Reader,
    RebuildView, Rig, SubscribeView, ARCHIVE,
};

#[test]
fn init_idempotent_creates_all_events_tables() {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    init(&db).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name LIKE 'events_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 15);
}

#[test]
fn envelope_mapping_matches_contract_deviations() {
    assert_eq!(
        envelope_mapping("ViewChanged"),
        Some(("events", "id", None))
    );
    assert_eq!(
        envelope_mapping("TaskChanged"),
        Some(("project", "eventId", None))
    );
    assert_eq!(
        envelope_mapping("TaskLinkChanged"),
        Some(("project", "eventId", Some("at")))
    );
    assert_eq!(
        envelope_mapping("RunChanged"),
        Some(("execution", "eventId", Some("occurredAt")))
    );
    assert_eq!(
        envelope_mapping("DeliveryChanged"),
        Some(("delivery", "eventId", Some("recordedAt")))
    );
    assert_eq!(
        envelope_mapping("ChatChanged"),
        Some(("chat", "eventId", None))
    );
    assert_eq!(envelope_mapping("UnknownEvent"), None);
}

#[test]
fn normalize_view_changed_uses_id_and_missing_timestamp_stays_none() {
    let event = IncomingEvent::new(
        ARCHIVE,
        "events",
        "local",
        "ViewChanged",
        json!({"id": "view-1", "revision": 3, "rowId": "Task:t1"}),
    );
    let normalized = normalize_event(&event).unwrap();
    assert_eq!(normalized.event_id, "view-1");
    assert_eq!(normalized.id_field, "id");
    assert_eq!(normalized.timestamp, None);
    assert_eq!(normalized.timestamp_field, None);
}

#[test]
fn normalize_preserves_source_timestamps_and_rejects_bad_envelopes() {
    let with_time = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "e1", "revision": 2, "at": "2026-12-25T00:00:00Z", "taskId": "t", "targetKind": "Chat", "targetId": "c"}),
    );
    let normalized = normalize_event(&with_time).unwrap();
    assert_eq!(
        normalized.timestamp.as_deref(),
        Some("2026-12-25T00:00:00Z")
    );
    assert_eq!(normalized.timestamp_field, Some("at"));

    let missing_id = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskChanged",
        json!({"revision": 1}),
    );
    assert_failure(normalize_event(&missing_id), "unsupported");
    let unknown = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "Nope",
        json!({"eventId": "e", "revision": 1}),
    );
    assert_failure(normalize_event(&unknown), "unsupported");
    let missing_rev = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskChanged",
        json!({"eventId": "e"}),
    );
    assert_failure(normalize_event(&missing_rev), "unsupported");
    let bad_time = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "e", "revision": 1, "at": 123, "taskId": "t", "targetKind": "Chat", "targetId": "c"}),
    );
    assert_failure(normalize_event(&bad_time), "unsupported");
}

#[test]
fn failure_candidates_and_canonical_mapping() {
    assert_eq!(Failure::Denied.candidate(), "denied");
    assert_eq!(
        Failure::Denied.canonical(),
        Some(handoff::api::code::NOT_PERMITTED)
    );
    assert_eq!(
        Failure::Conflict("x".into()).canonical(),
        Some(handoff::api::code::REQUEST_MISMATCH)
    );
    assert_eq!(
        Failure::Unsupported("x".into()).canonical(),
        Some(handoff::api::code::UNSUPPORTED_VERSION)
    );
    assert_eq!(Failure::Reset("x".into()).canonical(), None);
    assert_eq!(Failure::Closed.canonical(), None);
    assert_eq!(Failure::Paused.canonical(), None);
    assert!(Failure::Reset("x".into())
        .api_error("ReadViewChanges")
        .is_none());
    assert!(Failure::Denied.api_error("QueryView").is_some());
}

#[test]
fn n4_event_source_domain_mismatch_rejected_and_m7_m8_owner_checks() {
    let mut rig = Rig::new();
    // source 与事件类型所属域不一致 → unsupported。
    let mismatched = IncomingEvent::new(
        ARCHIVE,
        "delivery",
        "local",
        "TaskChanged",
        json!({"eventId": "e1", "revision": 1, "taskId": "t1"}),
    );
    assert_failure(rig.ingest(vec![mismatched]), "unsupported");

    // M7/M8：其他主体不得用已有 queryId 订阅或重建（ensure_query_owner 守卫）。
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let before_calls = rig.snap.projection_calls.get();
    assert_failure(
        rig.domain().rebuild_view(
            &other,
            &RebuildView {
                query_id: "q1".into(),
            },
        ),
        "denied",
    );
    assert_eq!(
        rig.snap.projection_calls.get(),
        before_calls,
        "拒绝不得读取快照"
    );
    assert_failure(
        rig.domain().subscribe_view(
            &other,
            &SubscribeView {
                query_id: "q1".into(),
                change_cursor_id: cursor,
                request_id: "other-owner".into(),
            },
        ),
        "denied",
    );
    assert_eq!(rig.table_count("events_subscriptions"), 0);
    // 其他主体重建不存在的 query 与已有 query 同样 denied，不泄露归属/存在性。
    assert_failure(
        rig.domain().rebuild_view(
            &other,
            &RebuildView {
                query_id: "missing".into(),
            },
        ),
        "denied",
    );
}
#[test]
fn n2_link_timestamp_missing_stays_none_and_empty_link_time_rejected() {
    let mut rig = Rig::new();
    let link = with_test_link_scope(LinkFact {
        task_id: "T".into(),
        target_kind: "Chat".into(),
        target_id: "a".into(),
        mark: "assigned".into(),
        revision: 1,
        updated_at: "2026-12-25T00:00:01Z".into(),
        provenance: vec![],
        anchor_ids: Vec::new(),
        scope_id: None,
    });
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(link.clone()));
    let seed = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "seed", "at": "2026-12-25T00:00:01Z"}),
    );
    rig.ingest(vec![seed]).unwrap();
    // 快照 present 但 updatedAt 空：不完整 reset。
    let mut bad = link.clone();
    bad.revision = 2;
    bad.updated_at = String::new();
    rig.snap.set_link("T", "Chat", "a", PairRead::Present(bad));
    let upd = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "c", "at": "2026-12-25T00:00:02Z"}),
    );
    assert_failure(rig.ingest(vec![upd]), "reset");
    // 明确解除但事件没有 at：墓碑行 updated_at 保留 None，不伪造空/0。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::ConfirmedAbsent { revision: 3 });
    let absent = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a3", "revision": 3, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "unlink", "linked": false}),
    );
    rig.ingest(vec![absent]).unwrap();
    let facts: Vec<String> = {
        let mut stmt = rig
            .db
            .prepare("SELECT fact FROM events_current WHERE row_id LIKE 'TaskLink|T|Chat|a@%'")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(facts.len(), 1);
    let value: serde_json::Value = serde_json::from_str(&facts[0]).unwrap();
    assert!(value["updated_at"].is_null());
    assert!(value["deleted"].as_bool().unwrap());
    let q = query("links", "links", 10);
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
}
