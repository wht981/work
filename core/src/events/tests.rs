//! #73 单测：合成端口替身与内存 SQLite，覆盖 contract 全部五个动作与
//! 去重、乱序单调、事务一致、关联双端、撤权零外调、换代、重建原子切换。
use super::domain::{
    envelope_mapping, normalize_event, AccessGrant, EventsDomain, Failure, IncomingEvent,
    IngestOutcome, LinkFact, LinkReadRequest, PairRead, ProjectionReadRequest, Reader, RowFact,
    RowsRead, SnapshotReadPort, SourceReadRequest, ViewAccessPort,
};
use super::init;
use handoff::api::events::{
    CancelView, QueryView, ReadViewChanges, RebuildView, SubscribeView, ViewQuery,
};
use rusqlite::Connection;
use serde_json::json;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

const ARCHIVE: &str = "archive-local";

struct MockAccess {
    allowed: bool,
    identity_verified: bool,
    revision: i64,
    expires_at: i64,
    hidden: HashSet<String>,
    deny_query: Option<String>,
}

impl Default for MockAccess {
    fn default() -> Self {
        Self {
            allowed: true,
            identity_verified: true,
            revision: 10,
            expires_at: 100_000,
            hidden: HashSet::new(),
            deny_query: None,
        }
    }
}

impl ViewAccessPort for MockAccess {
    fn grant(&self, _reader: &Reader, _now: i64, query: Option<&ViewQuery>) -> AccessGrant {
        let query_denied = query
            .zip(self.deny_query.as_deref())
            .is_some_and(|(query, denied)| query.id == denied);
        AccessGrant {
            allowed: self.allowed && !query_denied,
            identity_verified: self.identity_verified,
            revision: self.revision,
            expires_at: self.expires_at,
        }
    }

    fn row_permitted(&self, _reader: &Reader, _archive: &str, row: &RowFact) -> bool {
        !self.hidden.contains(&row.row_id)
    }
}

struct MockSnapshots {
    rows: HashMap<String, RowsRead>,
    links: HashMap<String, PairRead>,
    projection: RowsRead,
    row_calls: Cell<usize>,
    link_calls: Cell<usize>,
    projection_calls: Cell<usize>,
}

impl Default for MockSnapshots {
    fn default() -> Self {
        Self {
            rows: HashMap::new(),
            links: HashMap::new(),
            projection: RowsRead::Rows(vec![]),
            row_calls: Cell::new(0),
            link_calls: Cell::new(0),
            projection_calls: Cell::new(0),
        }
    }
}

fn event_key(archive: &str, source: &str, account: &str, event_id: &str) -> String {
    format!("{archive}|{source}|{account}|{event_id}")
}

fn link_key(task: &str, kind: &str, id: &str) -> String {
    format!("{task}|{kind}|{id}")
}

impl MockSnapshots {
    fn set_rows(
        &mut self,
        archive: &str,
        source: &str,
        account: &str,
        event_id: &str,
        rows: Vec<RowFact>,
    ) {
        self.rows.insert(
            event_key(archive, source, account, event_id),
            RowsRead::Rows(rows),
        );
    }

    fn set_link(&mut self, task: &str, kind: &str, id: &str, outcome: PairRead) {
        self.links.insert(link_key(task, kind, id), outcome);
    }

    fn total_calls(&self) -> usize {
        self.row_calls.get() + self.link_calls.get() + self.projection_calls.get()
    }
}

impl SnapshotReadPort for MockSnapshots {
    fn read_rows(&self, req: &SourceReadRequest) -> RowsRead {
        self.row_calls.set(self.row_calls.get() + 1);
        self.rows
            .get(&event_key(
                &req.archive,
                &req.source,
                &req.account,
                &req.event_id,
            ))
            .cloned()
            .unwrap_or(RowsRead::Rows(vec![]))
    }

    fn read_link_pair(&self, req: &LinkReadRequest) -> PairRead {
        self.link_calls.set(self.link_calls.get() + 1);
        self.links
            .get(&link_key(&req.task_id, &req.target_kind, &req.target_id))
            .cloned()
            .unwrap_or(PairRead::Missing)
    }

    fn read_projection(&self, _req: &ProjectionReadRequest) -> RowsRead {
        self.projection_calls.set(self.projection_calls.get() + 1);
        self.projection.clone()
    }
}

struct Rig {
    db: Connection,
    access: MockAccess,
    snap: MockSnapshots,
    reader: Reader,
    now: i64,
    cursor_ttl: i64,
    sub_ttl: i64,
}

impl Rig {
    fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        Self {
            db,
            access: MockAccess::default(),
            snap: MockSnapshots::default(),
            reader: Reader::new(ARCHIVE, "reader", "local", "design", "review"),
            now: 0,
            cursor_ttl: 60,
            sub_ttl: 120,
        }
    }

    fn domain(&self) -> EventsDomain<'_> {
        let mut d = EventsDomain::new(&self.db, &self.access, &self.snap);
        d.set_now(self.now);
        d.set_cursor_ttl(self.cursor_ttl);
        d.set_subscription_ttl(self.sub_ttl);
        d
    }

    fn ingest(&mut self, events: Vec<IncomingEvent>) -> Result<Vec<IngestOutcome>, Failure> {
        self.domain().ingest_events(events)
    }

    fn query(
        &mut self,
        q: &ViewQuery,
        page: Option<&str>,
    ) -> Result<super::domain::ViewPageResult, Failure> {
        let action = QueryView {
            query_id: q.id.clone(),
            page_cursor_id: page.map(str::to_string),
        };
        self.domain().query_view(&self.reader.clone(), &action, q)
    }

    fn subscribe(
        &mut self,
        query_id: &str,
        cursor: &str,
        request_id: &str,
    ) -> Result<handoff::api::events::ViewSubscription, Failure> {
        let action = SubscribeView {
            query_id: query_id.to_string(),
            change_cursor_id: cursor.to_string(),
            request_id: request_id.to_string(),
        };
        self.domain().subscribe_view(&self.reader.clone(), &action)
    }

    fn read(
        &mut self,
        sub_id: &str,
        cursor: &str,
    ) -> Result<super::domain::ChangeBatchResult, Failure> {
        let action = ReadViewChanges {
            subscription_id: sub_id.to_string(),
            change_cursor_id: cursor.to_string(),
        };
        self.domain()
            .read_view_changes(&self.reader.clone(), &action)
    }

    fn cancel(&mut self, sub_id: &str) -> Result<(), Failure> {
        let action = CancelView {
            subscription_id: sub_id.to_string(),
        };
        self.domain().cancel_view(&self.reader.clone(), &action)
    }

    fn rebuild(&mut self, query_id: &str) -> Result<super::domain::ViewPageResult, Failure> {
        let action = RebuildView {
            query_id: query_id.to_string(),
        };
        self.domain().rebuild_view(&self.reader.clone(), &action)
    }

    fn log_count(&self) -> i64 {
        self.db
            .query_row("SELECT COUNT(*) FROM events_log", [], |r| r.get(0))
            .unwrap()
    }

    fn table_count(&self, table: &str) -> i64 {
        self.db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn quarantine_entries(&self) -> Result<Vec<super::domain::QuarantineEntry>, Failure> {
        self.domain().quarantine_entries()
    }

    fn subscription_state(&self, id: &str) -> Result<Option<String>, Failure> {
        self.domain().subscription_state(id)
    }

    fn prune_before(&mut self, seq: i64) -> Result<(), Failure> {
        self.domain().prune_before(seq)
    }

    fn projection_ids(&self) -> Vec<String> {
        let mut stmt = self
            .db
            .prepare("SELECT row_id FROM events_projection ORDER BY row_id")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }
}

fn with_test_anchor_scope(mut r: RowFact) -> RowFact {
    r.anchor_id = Some("anchor".to_string());
    r.scope_id = Some("design".to_string());
    r
}

fn with_test_link_scope(l: LinkFact) -> LinkFact {
    with_test_link_fields(l)
}

fn with_test_link_fields(mut l: LinkFact) -> LinkFact {
    if l.anchor_ids.is_empty() {
        l.anchor_ids = vec!["anchor".to_string()];
    }
    if l.scope_id.is_none() {
        l.scope_id = Some("design".to_string());
    }
    l
}

fn query(id: &str, mode: &str, limit: i64) -> ViewQuery {
    ViewQuery {
        id: id.to_string(),
        entry: "Task".to_string(),
        anchor_id: "anchor".to_string(),
        scope_id: "design".to_string(),
        mode: mode.to_string(),
        term: None,
        day: None,
        zone: None,
        limit,
    }
}

fn task_event(account: &str, event_id: &str, revision: i64) -> IncomingEvent {
    IncomingEvent::new(
        ARCHIVE,
        "project",
        account,
        "TaskChanged",
        json!({"eventId": event_id, "revision": revision, "taskId": "t1"}),
    )
}

fn run_event(account: &str, event_id: &str, revision: i64, at: &str) -> IncomingEvent {
    IncomingEvent::new(
        ARCHIVE,
        "execution",
        account,
        "RunChanged",
        json!({"eventId": event_id, "revision": revision, "runId": "r1", "occurredAt": at}),
    )
}

fn task_row(rev: i64, updated: &str, summary: &str) -> RowFact {
    with_test_anchor_scope(RowFact::new("Task:t1", "Task", "t1", rev, updated, summary))
}

fn ingest_one(rig: &mut Rig, event: &IncomingEvent, row: RowFact) -> IngestOutcome {
    let key = event_key(
        &event.archive,
        &event.source,
        &event.account,
        &event_id(event),
    );
    rig.snap.rows.insert(key, RowsRead::Rows(vec![row]));
    rig.ingest(vec![event.clone()]).unwrap().remove(0)
}

fn event_id(event: &IncomingEvent) -> String {
    event
        .payload
        .get("eventId")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn assert_failure<T: std::fmt::Debug>(result: Result<T, Failure>, candidate: &str) {
    let failure = result.expect_err("应当失败");
    assert_eq!(failure.candidate(), candidate, "实际 {failure:?}");
}

// ---- 初始化与信封映射 ------------------------------------------------------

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

// ---- 去重、冲突隔离与单调性 ------------------------------------------------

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

#[test]
fn old_epoch_events_are_ignored_without_polluting_dedupe_or_projection() {
    let mut rig = Rig::new();
    let old = task_event("local", "old", 1).with_epoch(0);
    let out = rig.ingest(vec![old]).unwrap();
    assert_eq!(out, vec![IngestOutcome::IgnoredOldEpoch]);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.projection_ids().len(), 0);
    assert_eq!(rig.snap.row_calls.get(), 0, "旧代事件不触发快照读取");
}

// ---- 查询过滤、搜索、分页与游标绑定 ----------------------------------------

#[test]
fn query_validation_rejects_illegal_conditions() {
    let mut rig = Rig::new();
    let mut q = query("q1", "progress", 10);
    q.entry = "Nope".into();
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "progress", 10);
    q.mode = "unknown".into();
    assert_failure(rig.query(&q, None), "invalid");
    for bad in [0, -1, 101] {
        let q = query("q1", "progress", bad);
        assert_failure(rig.query(&q, None), "invalid");
    }
    let mut q = query("q1", "search", 10);
    assert_failure(rig.query(&q, None), "invalid");
    q.term = Some("  ".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "progress", 10);
    q.term = Some("x".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "today", 10);
    assert_failure(rig.query(&q, None), "invalid");
    q.day = Some("2026-02-30".into());
    q.zone = Some("Asia/Shanghai".into());
    assert_failure(rig.query(&q, None), "invalid");
    q.day = Some("2024-02-29".into());
    assert!(rig.query(&q, None).is_ok(), "闰年合法公历日期");
    q.zone = Some("not a zone".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q2", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    assert!(rig.query(&q, None).is_ok());
}

#[test]
fn query_orders_by_updated_desc_then_row_id_and_filters_entry_permission() {
    let mut rig = Rig::new();
    let rows = vec![
        with_test_anchor_scope(RowFact::new(
            "Task:b",
            "Task",
            "b",
            1,
            "2026-12-25T00:00:02Z",
            "同时间 B",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:a",
            "Task",
            "a",
            1,
            "2026-12-25T00:00:02Z",
            "同时间 A",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:c",
            "Task",
            "c",
            1,
            "2026-12-25T00:00:05Z",
            "最新 C",
        )),
    ];
    rig.snap.set_rows(ARCHIVE, "project", "local", "seed", rows);
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let ids: Vec<_> = page.rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, vec!["Task:c", "Task:a", "Task:b"]);
    // 隐藏行不出现在结果，也没有可区分的占位或错误细节。
    rig.access.hidden.insert("Task:c".into());
    let page = rig.query(&q, None).unwrap();
    let ids: Vec<_> = page.rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, vec!["Task:a", "Task:b"]);
    // entry 过滤先于匹配/计数。
    let mut q_chat = query("q2", "progress", 10);
    q_chat.entry = "Chat".into();
    rig.access.hidden.clear();
    // 不满足 audience 的行不出现。
    let hidden_entry = with_test_anchor_scope(RowFact::new(
        "Task:h",
        "Task",
        "h",
        1,
        "2026-12-25T00:00:09Z",
        "仅 Chat",
    ))
    .with_audience(&["Chat"]);
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "e-h", vec![hidden_entry]);
    rig.ingest(vec![task_event("local", "e-h", 1)]).unwrap();
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.iter().all(|r| r.id != "Task:h"));
    // 隐藏对象的历史变化不会通过重新授权/当前过滤泄露（无 remove 事件）。
    let sub = rig
        .subscribe(
            "q1",
            page.page.change_cursor_id.as_ref().unwrap(),
            "sub-hidden",
        )
        .unwrap();
    let _ = sub.id;
    rig.access.hidden.insert("Task:a".into());
    let batch = rig
        .read(&sub.id, page.page.change_cursor_id.as_ref().unwrap())
        .unwrap();
    assert!(batch.changes.is_empty(), "权限隐藏不产生暴露存在性的变化");
}

#[test]
fn search_hidden_summary_never_matches_and_private_text_not_leaked() {
    let mut rig = Rig::new();
    let hidden = task_row(1, "2026-12-25T00:00:01Z", "自动测试通过").hidden_summary();
    ingest_one(&mut rig, &task_event("local", "e1", 1), hidden);
    let mut q = query("q1", "search", 10);
    q.term = Some("自动测试".into());
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.is_empty(), "隐藏摘要不命中搜索");
    let mut q_all = query("q2", "progress", 10);
    let page = rig.query(&q_all, None).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].summary, "");
    assert!(!format!("{:?}", page.rows).contains("自动测试"));
    // 公开后重新可见且可搜索。
    let public = task_row(2, "2026-12-25T00:00:02Z", "自动测试通过");
    ingest_one(&mut rig, &task_event("local", "e2", 2), public);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].revision, 2);
    q_all.limit = 10;
    assert!(rig.query(&q_all, None).unwrap().rows[0]
        .summary
        .contains("自动测试"));
}

#[test]
fn query_modes_today_links_unresolved_progress_members_filter_sources() {
    let mut rig = Rig::new();
    let mut task = with_test_anchor_scope(RowFact::new(
        "Task:due",
        "Task",
        "due",
        1,
        "2026-12-25T00:00:01Z",
        "待办",
    ));
    task.due_day = Some("2026-12-25".into());
    let run = with_test_anchor_scope(RowFact::new(
        "Run:r1",
        "Run",
        "r1",
        1,
        "2026-12-25T00:00:02Z",
        "未核清",
    ));
    let member = with_test_anchor_scope(RowFact::new(
        "Membership:m1",
        "Membership",
        "m1",
        1,
        "2026-12-25T00:00:03Z",
        "参与",
    ));
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "rows", vec![task, run, member]);
    rig.ingest(vec![task_event("local", "rows", 1)]).unwrap();
    let mut q = query("today", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:due");
    let q = query("unresolved", "unresolved", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Run:r1");
    let q = query("progress", "progress", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:due");
    let q = query("members", "members", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Membership:m1");
    let q = query("links", "links", 10);
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
}

#[test]
fn paging_snapshot_ties_and_gap_before_subscribe() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d",
        vec![with_test_anchor_scope(RowFact::new(
            "Decision:d",
            "Task",
            "d",
            1,
            "2026-12-25T00:00:01Z",
            "决定",
        ))],
    );
    rig.ingest(vec![task_event("local", "d", 1)]).unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "u",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:u",
            "Task",
            "u",
            1,
            "2026-12-25T00:00:02Z",
            "待核",
        ))],
    );
    rig.ingest(vec![task_event("local", "u", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].id, "Task:u");
    let page_cursor = first.page.page_cursor_id.clone().unwrap();
    assert!(first.page.change_cursor_id.is_none());
    let as_of = first.page.as_of.clone();
    // 翻页期间提交新记录：第二页仍属原快照。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "late",
        vec![with_test_anchor_scope(RowFact::new(
            "Delivery:late",
            "Task",
            "late",
            1,
            "2026-12-25T00:00:09Z",
            "迟到 B",
        ))],
    );
    rig.ingest(vec![task_event("local", "late", 1)]).unwrap();
    let second = rig.query(&q, Some(&page_cursor)).unwrap();
    assert_eq!(second.page.as_of, as_of);
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].id, "Decision:d");
    let change_cursor = second.page.change_cursor_id.clone().unwrap();
    assert!(second.page.page_cursor_id.is_none());
    // 页游标不能直接开订阅。
    assert_failure(rig.subscribe("q1", &page_cursor, "bad"), "reset");
    let sub = rig.subscribe("q1", &change_cursor, "open").unwrap();
    let batch = rig.read(&sub.id, &change_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.changes[0].row_id, "Delivery:late");
    assert_eq!(batch.rows[0].id, "Delivery:late");
    assert!(batch.rows.iter().any(|r| r.summary == "迟到 B"));
    assert_eq!(batch.changes[0].value_id.as_deref(), Some("Delivery:late"));
}

#[test]
fn cursor_binding_rejects_wrong_query_limit_reader_and_kind() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d",
        vec![
            with_test_anchor_scope(RowFact::new(
                "Task:a",
                "Task",
                "a",
                1,
                "2026-12-25T00:00:01Z",
                "A",
            )),
            with_test_anchor_scope(RowFact::new(
                "Task:b",
                "Task",
                "b",
                1,
                "2026-12-25T00:00:02Z",
                "B",
            )),
        ],
    );
    rig.ingest(vec![task_event("local", "d", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    let page_cursor = first.page.page_cursor_id.unwrap();
    // 同 queryId 换条件 → conflict。
    let mut q_changed = q.clone();
    q_changed.limit = 2;
    assert_failure(rig.query(&q_changed, Some(&page_cursor)), "conflict");
    // 新 queryId 使用别查询的页游标 → reset。
    let q2 = query("q2", "progress", 1);
    assert_failure(rig.query(&q2, Some(&page_cursor)), "reset");
    // 页游标用于 change 期望用途错误 → reset。
    let q3 = query("q3", "progress", 2);
    let last = rig.query(&q3, None).unwrap();
    let change_cursor = last.page.change_cursor_id.unwrap();
    assert_failure(rig.query(&q3, Some(&change_cursor)), "reset");
    // 其他主体使用游标 → reset（不泄露）。
    let mut other = Rig::new();
    let _ = &mut other;
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: Some(page_cursor),
    };
    assert_failure(
        rig.domain().query_view(&other_reader, &action, &q),
        "denied",
    );
}

#[test]
fn query_id_immutable_and_owner_bound() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    rig.query(&q, None).unwrap();
    let mut changed = q.clone();
    changed.anchor_id = "other-anchor".into();
    assert_failure(rig.query(&changed, None), "conflict");
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain().query_view(&other_reader, &action, &q),
        "denied",
    );
}

// ---- 订阅、补读、取消、断线重连 --------------------------------------------

#[test]
fn subscribe_request_id_is_idempotent_and_conflicts_on_different_input() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "req-1").unwrap();
    assert_eq!(sub1.state, "live");
    let sub2 = rig.subscribe("q1", &cursor, "req-1").unwrap();
    assert_eq!(sub1, sub2, "同号同冻结输入返回原订阅");
    assert_eq!(rig.table_count("events_subscriptions"), 1);
    // 同号换游标 → conflict（即使游标不同也先于新建）。
    let q2 = query("q2", "progress", 10);
    let other_cursor = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    assert_failure(rig.subscribe("q2", &other_cursor, "req-1"), "conflict");
    assert_eq!(rig.table_count("events_subscriptions"), 1);
    // 不同请求号可各有独立订阅进度。
    let sub3 = rig.subscribe("q1", &cursor, "req-2").unwrap();
    assert_ne!(sub1.id, sub3.id);
    // 已关闭：同请求号重放返回 closed，不能恢复旧句柄。
    rig.cancel(&sub1.id).unwrap();
    assert_failure(rig.subscribe("q1", &cursor, "req-1"), "closed");
}

#[test]
fn read_view_changes_returns_full_txn_and_replays_same_batch() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    // 空批不推进游标。
    let empty = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(empty.batch.next_cursor_id, cursor);
    assert!(empty.changes.is_empty());
    assert!(!empty.batch.more);
    // 同一 ingest 批次多行属于同一事务，整批一次交付。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "batch",
        vec![
            with_test_anchor_scope(RowFact::new(
                "Task:a",
                "Task",
                "a",
                1,
                "2026-12-25T00:00:01Z",
                "A",
            )),
            with_test_anchor_scope(RowFact::new(
                "Task:b",
                "Task",
                "b",
                1,
                "2026-12-25T00:00:02Z",
                "B",
            )),
        ],
    );
    rig.ingest(vec![task_event("local", "batch", 1)]).unwrap();
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 2);
    assert_eq!(batch.rows.len(), 2);
    assert!(!batch.batch.more);
    assert_eq!(batch.batch.change_ids.len(), 2);
    for change in &batch.changes {
        if change.op == "upsert" {
            assert_eq!(change.value_id.as_deref(), Some(change.row_id.as_str()));
            assert!(batch.rows.iter().any(|r| r.id == change.row_id));
        }
    }
    // 同一游标重放返回完全相同的批次（幂等，不重复生成游标/变更）。
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay, batch);
    // 从 next 继续取，空批不倒退游标。
    let next = batch.batch.next_cursor_id.clone();
    let after = rig.read(&sub.id, &next).unwrap();
    assert!(after.changes.is_empty());
    assert_eq!(after.batch.next_cursor_id, next);
    // 两步事务：more 为真，按 next 继续取到第二事务。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "one",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:c",
            "Task",
            "c",
            1,
            "2026-12-25T00:00:03Z",
            "C",
        ))],
    );
    rig.ingest(vec![task_event("local", "one", 1)]).unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "two",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d",
            "Task",
            "d",
            1,
            "2026-12-25T00:00:04Z",
            "D",
        ))],
    );
    rig.ingest(vec![task_event("local", "two", 1)]).unwrap();
    let multi = rig.read(&sub.id, &next).unwrap();
    assert_eq!(multi.changes.len(), 1);
    assert_eq!(multi.changes[0].row_id, "Task:c");
    assert!(multi.batch.more);
    let second = rig.read(&sub.id, &multi.batch.next_cursor_id).unwrap();
    assert_eq!(second.changes.len(), 1);
    assert_eq!(second.changes[0].row_id, "Task:d");
    assert!(!second.batch.more);
}

#[test]
fn cursor_from_another_subscription_is_reset_and_filtered_removal_emits_remove() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "seed",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:t1",
            "Task",
            "t1",
            1,
            "2026-12-25T00:00:01Z",
            "关键任务",
        ))],
    );
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let mut q = query("q1", "search", 10);
    q.term = Some("关键".into());
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "s1").unwrap();
    let sub2 = rig.subscribe("q1", &cursor, "s2").unwrap();
    // 更新摘要不再匹配搜索：普通筛选退出，发 remove（不带正文）。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "upd",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:t1",
            "Task",
            "t1",
            2,
            "2026-12-25T00:00:02Z",
            "无关内容",
        ))],
    );
    rig.ingest(vec![task_event("local", "upd", 2)]).unwrap();
    let batch = rig.read(&sub1.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.changes[0].op, "remove");
    assert!(batch.changes[0].value_id.is_none());
    assert!(batch.rows.is_empty());
    // 另一个订阅用自己的进度；直接拿先返回的 next 游标也不行（非本订阅进度）。
    assert_failure(rig.read(&sub2.id, &batch.batch.next_cursor_id), "reset");
}

#[test]
fn cancel_is_idempotent_unknown_and_other_handles_no_content() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.cancel(&sub.id).unwrap();
    rig.cancel(&sub.id).unwrap();
    rig.cancel("unknown").unwrap();
    // 他人取消本人句柄：同样无内容，不影响本人。
    let sub2 = rig.subscribe("q1", &cursor, "second").unwrap();
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    rig.domain()
        .cancel_view(
            &other,
            &CancelView {
                subscription_id: sub2.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live")
    );
    // 本人取消后旧句柄 closed。
    rig.cancel(&sub2.id).unwrap();
    assert_failure(rig.read(&sub2.id, &cursor), "closed");
    // 空标识非法。
    assert_failure(rig.cancel(""), "invalid");
}

#[test]
fn cancel_still_cleans_own_handle_after_read_right_loss() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.access.allowed = false;
    rig.cancel(&sub.id).unwrap();
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    // 身份无法验证时拒绝。
    let q = query("q2", "progress", 10);
    rig.access.allowed = true;
    let cursor2 = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "open2").unwrap();
    rig.access.identity_verified = false;
    assert_failure(rig.cancel(&sub2.id), "denied");
}

#[test]
fn disconnect_pauses_and_resumes_from_last_persisted_cursor() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d1",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d1",
            "Task",
            "d1",
            1,
            "2026-12-25T00:00:01Z",
            "D1",
        ))],
    );
    rig.ingest(vec![task_event("local", "d1", 1)]).unwrap();
    let first = rig.read(&sub.id, &cursor).unwrap();
    // 断线：暂停期间读取失败（尚未应用）。
    rig.domain()
        .pause_view(&rig.reader.clone(), &sub.id)
        .unwrap();
    assert_failure(rig.read(&sub.id, &cursor), "paused");
    // 离线期间还有新提交。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d2",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d2",
            "Task",
            "d2",
            1,
            "2026-12-25T00:00:02Z",
            "D2",
        ))],
    );
    rig.ingest(vec![task_event("local", "d2", 1)]).unwrap();
    // 重连保持同一订阅句柄，重放旧批相同，再补读后续。
    let resumed = rig
        .domain()
        .resume_view(&rig.reader.clone(), &sub.id)
        .unwrap();
    assert_eq!(resumed.id, sub.id);
    assert_eq!(resumed.state, "live");
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay, first);
    let next = rig.read(&sub.id, &replay.batch.next_cursor_id).unwrap();
    assert_eq!(next.changes.len(), 1);
    assert_eq!(next.changes[0].row_id, "Task:d2");
    let after = rig.read(&sub.id, &next.batch.next_cursor_id).unwrap();
    assert!(after.changes.is_empty());
}

#[test]
fn revocation_blocks_everything_and_zero_snapshot_reads() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "u", 1),
        task_row(1, "2026-12-25T00:00:01Z", "复检未核清"),
    );
    let q = query("q1", "progress", 1);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.clone().unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "v",
        vec![task_row(2, "2026-12-25T00:00:02Z", "已受理")],
    );
    rig.ingest(vec![task_event("local", "v", 2)]).unwrap();
    let pending = rig.read(&sub.id, &cursor).unwrap();

    // 分页：第一页非末页，撤回阅读权。
    let mut q_pages = query("q-pages", "progress", 1);
    q_pages.limit = 1;
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "p2",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:p2",
            "Task",
            "p2",
            1,
            "2026-12-25T00:00:03Z",
            "P2",
        ))],
    );
    rig.ingest(vec![task_event("local", "p2", 1)]).unwrap();
    let first_page = rig.query(&q_pages, None).unwrap();
    let old_page_cursor = first_page.page.page_cursor_id.clone().unwrap();

    let calls_before = rig.snap.total_calls();
    rig.access.revision = 11;
    rig.access.allowed = false;
    // 撤权后：旧订阅读、旧游标次页、重建全部拒绝，快照端口调用增量为 0。
    assert_failure(rig.read(&sub.id, &pending.batch.from_cursor_id), "denied");
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "denied");
    assert_failure(rig.rebuild("q1"), "denied");
    assert_failure(rig.query(&q, None), "denied");
    assert_failure(rig.subscribe("q1", &cursor, "again"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "撤权后快照端口调用严格为 0"
    );
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );

    // 重新授权（授权修订递增）：旧页游标、旧 change 游标、旧订阅句柄全部失效。
    rig.access.allowed = true;
    rig.access.revision = 12;
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "reset");
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "reset");
    assert_failure(rig.subscribe("q1", &cursor, "again-2"), "reset");
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    // 必须拉新快照 + 新游标/新订阅；只显示最新状态。
    let q_all = query("q-all", "progress", 10);
    let fresh = rig.query(&q_all, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q-all", &fresh_cursor, "fresh").unwrap();
    let accepted = fresh.rows.iter().find(|r| r.id == "Task:t1").unwrap();
    assert_eq!(accepted.summary, "已受理");
    assert_eq!(accepted.revision, 2);
    assert_eq!(fresh.rows.len(), 2);
    assert_eq!(
        rig.subscription_state(&fresh_sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 新订阅从新快照起不重放旧事件。
    let empty = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert!(empty.changes.is_empty());
}

#[test]
fn permission_and_cursor_expiry_have_distinct_results() {
    let mut rig = Rig::new();
    rig.access.expires_at = 100;
    rig.cursor_ttl = 10;
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    // 等于期限即失效：游标过期而读权有效 → reset（可重建）。
    rig.now = 10;
    assert_failure(rig.subscribe("q1", &cursor, "s1"), "reset");
    assert!(rig.query(&q, None).is_ok(), "读权仍有效时可重取新快照");
    let fresh_cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &fresh_cursor, "fresh").unwrap();
    let batch_cursor = fresh_cursor;
    // 订阅期限到 20（now=10+10? subscription_ttl 120 capped by grant 100; use cursor/sub expiry check separately)
    // 读权到期边界：now=100 即失效 → denied，且订阅转 closed。
    rig.now = 100;
    assert_failure(rig.read(&sub.id, &batch_cursor), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.query(&q, None), "denied");
}

#[test]
fn subscription_expiry_and_cursor_retention_floor_close_or_reset() {
    let mut rig = Rig::new();
    rig.access.expires_at = 1_000;
    rig.sub_ttl = 5;
    rig.cursor_ttl = 50;
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.now = 5;
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );

    let q2 = query("q2", "progress", 10);
    rig.now = 0;
    let cursor2 = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    rig.prune_before(1).unwrap();
    rig.now = 1;
    assert_failure(rig.subscribe("q2", &cursor2, "s"), "reset");
}

#[test]
fn epoch_rotation_closes_old_subscriptions_and_rejects_stale_cursors_and_events() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "u", 1),
        task_row(1, "2026-12-25T00:00:01Z", "未核清"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "old").unwrap();
    let old_generation = rig.domain().generation().unwrap();
    let new_generation = rig.domain().rotate_epoch("connection").unwrap();
    assert_eq!(new_generation, old_generation + 1);
    // 旧代订阅 closed；旧游标重置；旧代事件被忽略。
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_failure(rig.query(&q, Some(&cursor)), "reset");
    let ignored = rig
        .ingest(vec![
            task_event("local", "stale-gen", 2).with_epoch(old_generation)
        ])
        .unwrap();
    assert_eq!(ignored, vec![IngestOutcome::IgnoredOldEpoch]);
    let q = query("q1", "progress", 10);
    // 旧订阅请求号也不能复活。
    assert_failure(rig.subscribe("q1", &cursor, "old"), "closed");
    // 新代新快照/新请求号可用，旧代事件未污染状态。
    let fresh = rig.query(&q, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q1", &fresh_cursor, "new").unwrap();
    assert_eq!(
        rig.read(&fresh_sub.id, &fresh_cursor)
            .unwrap()
            .changes
            .len(),
        0
    );
    // 第二次服务代次切换。
    let gen2 = rig.domain().rotate_epoch("service").unwrap();
    assert_eq!(gen2, new_generation + 1);
    let changes = rig.domain().epoch_changes().unwrap();
    assert_eq!(
        changes.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        vec!["connection", "service"]
    );
    assert_eq!(
        rig.subscription_state(&fresh_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.domain().rotate_epoch("bad"), "invalid");
}

#[test]
fn rebuild_atomically_switches_projection_and_closes_query_subscriptions() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "seed",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:old",
            "Task",
            "old",
            1,
            "2026-12-25T00:00:01Z",
            "旧视图",
        ))],
    );
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let old_page = rig.query(&q1, None).unwrap();
    let old_cursor = old_page.page.change_cursor_id.clone().unwrap();
    let old_sub = rig.subscribe("q1", &old_cursor, "old").unwrap();
    let other_cursor = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    let other_sub = rig.subscribe("q2", &other_cursor, "other").unwrap();

    // 影子构建：完整新快照在事务内一次性切换；旧视图不能半构建可见。
    rig.snap.projection = RowsRead::Rows(vec![
        with_test_anchor_scope(RowFact::new(
            "Task:new-a",
            "Task",
            "new-a",
            2,
            "2026-12-25T00:00:05Z",
            "新 A",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:new-b",
            "Task",
            "new-b",
            2,
            "2026-12-25T00:00:04Z",
            "新 B",
        )),
    ]);
    let calls_before = rig.snap.projection_calls.get();
    let fresh = rig.rebuild("q1").unwrap();
    assert_eq!(rig.snap.projection_calls.get(), calls_before + 1);
    assert_eq!(fresh.page.row_ids, vec!["Task:new-a", "Task:new-b"]);
    assert_eq!(fresh.rows.len(), 2);
    assert!(fresh.page.change_cursor_id.is_some());
    assert_eq!(fresh.rows[0].summary, "新 A");
    // 旧订阅关闭、旧游标 reset；同 queryId 新快照看到完整新视图。
    assert_eq!(
        rig.subscription_state(&old_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&old_sub.id, &old_cursor), "closed");
    assert_failure(rig.query(&q1, Some(&old_cursor)), "reset");
    assert_failure(rig.subscribe("q1", &old_cursor, "old-2"), "reset");
    let reread = rig.query(&q1, None).unwrap();
    assert_eq!(reread.rows.len(), 2);
    assert_eq!(reread.rows[0].id, "Task:new-a");
    assert_eq!(reread.rows[1].id, "Task:new-b");
    // 其他查询代次不受影响，其他窗口订阅仍有效（但投影共享刷新）。
    assert_eq!(
        rig.subscription_state(&other_sub.id).unwrap().as_deref(),
        Some("live")
    );
    let _ = rig.read(&other_sub.id, &other_cursor).unwrap();
}

#[test]
fn rebuild_failure_keeps_old_view_and_old_handles_working() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "旧可用"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.projection = RowsRead::Unavailable("来源离线".into());
    let calls_before = rig.snap.projection_calls.get();
    assert_failure(rig.rebuild("q1"), "unavailable");
    assert_eq!(rig.snap.projection_calls.get(), calls_before + 1);
    // 原视图、游标、订阅保持可用。
    let still = rig.query(&q, None).unwrap();
    assert_eq!(still.rows[0].summary, "旧可用");
    assert_eq!(still.rows.len(), 1);
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert!(batch.changes.is_empty());
    // 快照不完整也保旧。
    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "",
        "Task",
        "x",
        1,
        "2026-12-25T00:00:01Z",
        "坏行",
    ))]);
    assert_failure(rig.rebuild("q1"), "reset");
    assert_eq!(rig.query(&q, None).unwrap().rows.len(), 1);
    // 重建未登记查询统一 denied（不区分「无此 query」与「无权」）。
    assert_failure(rig.rebuild("missing"), "denied");
}

#[test]
fn rebuild_auth_denied_zero_snapshot_calls() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    rig.query(&q, None).unwrap();
    rig.access.allowed = false;
    let calls_before = rig.snap.total_calls();
    assert_failure(rig.rebuild("q1"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "撤权后重建不得调用快照端口"
    );
    rig.access.allowed = true;
    rig.access.expires_at = 0;
    rig.now = 0;
    assert_failure(rig.rebuild("q1"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "过期等于期限即失效且零外调"
    );
}

#[test]
fn generic_batch_snapshot_failure_rolls_back_projection_cursor_and_dedupe() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let before = rig.query(&q, None).unwrap();
    let before_cursor = before.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &before_cursor, "open").unwrap();
    // 同批第一条有完整快照，第二条快照缺失：整批失败，不写投影/日志/去重。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "good",
        vec![task_row(1, "2026-12-25T00:00:01Z", "好")],
    );
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "bad", vec![]);
    let good = task_event("local", "good", 1);
    let bad = task_event("local", "bad", 1);
    assert_failure(rig.ingest(vec![good, bad]), "reset");
    assert_eq!(rig.log_count(), 0);
    assert_eq!(rig.projection_ids().len(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.table_count("events_quarantine"), 0);
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
    // 上方订阅游标未被推进；重试成功后只交付成功事件。
    let empty = rig.read(&sub.id, &before_cursor).unwrap();
    assert!(empty.changes.is_empty());
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "good",
        vec![task_row(1, "2026-12-25T00:00:01Z", "好")],
    );
    let out = rig.ingest(vec![task_event("local", "good", 1)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let batch = rig.read(&sub.id, &before_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.rows[0].summary, "好");
}

#[test]
fn hidden_row_update_does_not_emit_remove_or_upsert_that_leaks_existence() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "公开旧值"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.access.hidden.insert("Task:t1".into());
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e2",
        vec![task_row(2, "2026-12-25T00:00:02Z", "隐藏新值")],
    );
    rig.ingest(vec![task_event("local", "e2", 2)]).unwrap();
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert!(
        batch.changes.is_empty(),
        "隐藏对象变化不得通过 remove/upsert 泄露"
    );
    assert!(batch.rows.is_empty());
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
}

#[test]
fn link_transfer_two_ends_same_txn_delivered_together_after_authorization() {
    let mut rig = Rig::new();
    let link = |target: &str, mark: &str, rev| {
        with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: target.into(),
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
        json!({"eventId": "a1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "seed-a", "at": "2026-12-25T00:00:01Z"}),
    );
    let seed_b = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "seed-b", "at": "2026-12-25T00:00:01Z"}),
    );
    rig.ingest(vec![seed_a, seed_b]).unwrap();
    let q = query("links", "links", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("links", &cursor, "open").unwrap();
    // 转移：两条通知共用 changeId，但各自按 eventId 去重，同一事务两行一起交付。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(link("a", "related", 2)));
    rig.snap.set_link(
        "T",
        "Chat",
        "b",
        PairRead::Present(link("b", "assigned", 2)),
    );
    let a2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "transfer", "at": "2026-12-25T00:00:02Z"}),
    );
    let b2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "transfer", "at": "2026-12-25T00:00:02Z"}),
    );
    let out = rig.ingest(vec![a2, b2]).unwrap();
    assert_eq!(out.len(), 2);
    assert!(out
        .iter()
        .all(|o| matches!(o, IngestOutcome::Applied { .. })));
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 2);
    assert_eq!(batch.rows.len(), 2);
    assert!(!batch.batch.more, "同一事务不拆成多批");
    let marks: Vec<_> = batch
        .rows
        .iter()
        .map(|r| (r.id.clone(), r.summary.clone()))
        .collect();
    assert!(marks
        .iter()
        .any(|(id, m)| id.contains("|a") && m == "related"));
    assert!(marks
        .iter()
        .any(|(id, m)| id.contains("|b") && m == "assigned"));
}

#[test]
fn new_epoch_event_applies_after_rotation_and_old_subscription_stays_closed() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "old").unwrap();
    let gen = rig.domain().rotate_epoch("service").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e1",
        vec![task_row(1, "2026-12-25T00:00:01Z", "新代")],
    );
    let out = rig
        .ingest(vec![task_event("local", "e1", 1).with_epoch(gen)])
        .unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let fresh = rig.query(&q, None).unwrap();
    assert_eq!(fresh.rows.len(), 1);
    assert_eq!(fresh.rows[0].summary, "新代");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub.id, &cursor), "closed");
}

#[test]
fn read_with_expired_cursor_while_subscription_still_live_resets() {
    let mut rig = Rig::new();
    rig.access.expires_at = 1_000;
    rig.cursor_ttl = 10;
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.now = 10;
    assert_failure(rig.read(&sub.id, &cursor), "reset");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 重建快照后新订阅恢复。
    let fresh_cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q1", &fresh_cursor, "fresh").unwrap();
    assert!(rig
        .read(&fresh_sub.id, &fresh_cursor)
        .unwrap()
        .changes
        .is_empty());
}

// ---- 审查返工 B1-B4 与非阻塞项回归 ----------------------------------------

#[test]
fn b1_page_continuation_filters_rows_hidden_after_snapshot() {
    let mut rig = Rig::new();
    let rows = vec![
        with_test_anchor_scope(RowFact::new(
            "Task:r1",
            "Task",
            "r1",
            1,
            "2026-12-25T00:00:03Z",
            "R1 正文",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:r2",
            "Task",
            "r2",
            1,
            "2026-12-25T00:00:02Z",
            "R2 正文",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:r3",
            "Task",
            "r3",
            1,
            "2026-12-25T00:00:01Z",
            "R3 正文",
        )),
    ];
    rig.snap.set_rows(ARCHIVE, "project", "local", "seed", rows);
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].id, "Task:r1");
    let page_cursor = first.page.page_cursor_id.clone().unwrap();
    // 首屏之后隐藏下一页对象：续页不得返回被隐藏行或其正文。
    rig.access.hidden.insert("Task:r2".into());
    let second = rig.query(&q, Some(&page_cursor)).unwrap();
    assert!(second.rows.iter().all(|r| r.id != "Task:r2"));
    assert!(!format!("{:?}", second).contains("R2 正文"));
    assert!(second.page.page_cursor_id.is_some(), "后续仍有未取页");
    // 同一页剩余可见行仍可读（下一页返回 r3）。
    let third = rig
        .query(&q, second.page.page_cursor_id.as_deref())
        .unwrap();
    assert_eq!(third.rows.len(), 1);
    assert_eq!(third.rows[0].id, "Task:r3");
    assert!(third.page.change_cursor_id.is_some());
    // 新查询才看到隐藏后的新视图（不含 r2）。
    let fresh = rig.query(&q, None).unwrap();
    assert_eq!(fresh.rows.len(), 1);
    assert_eq!(fresh.rows[0].id, "Task:r1");
    // 授权修订变化仍走 reset 路径，而不是静默过滤。
    rig.access.revision += 1;
    assert_failure(rig.query(&q, Some(&page_cursor)), "reset");
}

#[test]
fn b1_cached_batch_replay_filters_rows_hidden_after_batch_formed() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        with_test_anchor_scope(RowFact::new(
            "Task:a",
            "Task",
            "a",
            1,
            "2026-12-25T00:00:01Z",
            "A 旧值",
        )),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "upd",
        vec![
            with_test_anchor_scope(RowFact::new(
                "Task:a",
                "Task",
                "a",
                2,
                "2026-12-25T00:00:02Z",
                "A 秘密新值",
            )),
            with_test_anchor_scope(RowFact::new(
                "Task:b",
                "Task",
                "b",
                1,
                "2026-12-25T00:00:02Z",
                "B 可见值",
            )),
        ],
    );
    rig.ingest(vec![task_event("local", "upd", 2)]).unwrap();
    let first = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(first.changes.len(), 2);
    assert_eq!(first.rows.len(), 2);
    // 先形成批次，再隐藏其中对象；重放旧游标不得返回隐藏行/正文。
    rig.access.hidden.insert("Task:a".into());
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay.changes.len(), 1);
    assert_eq!(replay.changes[0].row_id, "Task:b");
    assert_eq!(replay.rows.len(), 1);
    assert_eq!(replay.rows[0].id, "Task:b");
    assert!(!format!("{:?}", replay).contains("A 秘密新值"));
    assert_eq!(replay.batch.change_ids.len(), 1);
}

#[test]
fn b2_revoked_or_expired_caller_gets_uniform_denied_without_ledger_oracle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    let missing_q = query("q-missing", "progress", 10);
    let action_missing = QueryView {
        query_id: "q-missing".into(),
        page_cursor_id: None,
    };
    let missing_sub_action = ReadViewChanges {
        subscription_id: "sub-missing".into(),
        change_cursor_id: "cur-missing".into(),
    };

    for (mode, revoke) in [("allowed", true), ("expired", false)] {
        if revoke {
            rig.access.allowed = false;
        } else {
            rig.now = rig.access.expires_at;
        }
        // QueryView 存在 vs 不存在 query 返回同一 denied（不能探出存在性）。
        assert_failure(
            rig.domain()
                .query_view(&rig.reader.clone(), &action_missing, &missing_q),
            "denied",
        );
        let existing_action = QueryView {
            query_id: "q1".into(),
            page_cursor_id: None,
        };
        assert_failure(
            rig.domain()
                .query_view(&rig.reader.clone(), &existing_action, &q),
            "denied",
        );
        // SubscribeView 存在 query（带有效游标）vs 不存在 query 同样 denied。
        assert_failure(rig.subscribe("q1", &cursor, "probe-existing"), "denied");
        assert_failure(
            rig.subscribe("q-missing", &cursor, "probe-missing"),
            "denied",
        );
        // ReadViewChanges 存在订阅/游标 vs 不存在同样 denied。
        assert_failure(rig.read(&sub.id, &cursor), "denied");
        let _ = &missing_sub_action;
        let read_missing = ReadViewChanges {
            subscription_id: "sub-missing".into(),
            change_cursor_id: "cur-missing".into(),
        };
        assert_failure(
            rig.domain()
                .read_view_changes(&rig.reader.clone(), &read_missing),
            "denied",
        );
        // pause/resume 存在 vs 不存在同样 denied。
        assert_failure(
            rig.domain().pause_view(&rig.reader.clone(), &sub.id),
            "denied",
        );
        assert_failure(
            rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
            "denied",
        );
        assert_failure(
            rig.domain().resume_view(&rig.reader.clone(), &sub.id),
            "denied",
        );
        assert_failure(
            rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
            "denied",
        );
        let _ = mode;
        if revoke {
            rig.access.allowed = true;
            rig.access.revision += 1;
        } else {
            rig.now = 0;
        }
    }
}

#[test]
fn b3_rebuild_is_query_scoped_and_does_not_touch_other_queries_or_readers() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "旧共享行"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let page1 = rig.query(&q1, None).unwrap();
    let cursor1 = page1.page.change_cursor_id.clone().unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let page2 = rig.query(&q2, None).unwrap();
    let cursor2 = page2.page.change_cursor_id.clone().unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "s2").unwrap();
    // 另一读者另一查询也拥有独立投影视图。
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let q3 = query("q3", "progress", 10);
    let action3 = QueryView {
        query_id: "q3".into(),
        page_cursor_id: None,
    };
    let page3 = rig
        .domain()
        .query_view(&other_reader, &action3, &q3)
        .unwrap();
    let cursor3 = page3.page.change_cursor_id.clone().unwrap();
    let sub3 = rig
        .domain()
        .subscribe_view(
            &other_reader,
            &SubscribeView {
                query_id: "q3".into(),
                change_cursor_id: cursor3.clone(),
                request_id: "s3".into(),
            },
        )
        .unwrap();

    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "Task:new",
        "Task",
        "new",
        2,
        "2026-12-25T00:00:05Z",
        "仅 q1 重建行",
    ))]);
    let rebuilt = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt.page.row_ids, vec!["Task:new"]);
    // q1 旧订阅关闭/旧游标 reset；q1 新快照见重建行。
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub1.id, &cursor1), "closed");
    assert_failure(rig.query(&q1, Some(&cursor1)), "reset");
    assert_eq!(rig.query(&q1, None).unwrap().rows[0].id, "Task:new");
    // q2 的行、游标与订阅完全不受影响；全局共享投影未被覆盖。
    let q2_after = rig.query(&q2, None).unwrap();
    assert_eq!(q2_after.rows.len(), 1);
    assert_eq!(q2_after.rows[0].id, "Task:t1");
    assert_eq!(q2_after.rows[0].summary, "旧共享行");
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live")
    );
    assert!(rig.read(&sub2.id, &cursor2).unwrap().changes.is_empty());
    let q2_again = rig.query(&q2, None).unwrap();
    assert_eq!(q2_again.rows.len(), 1);
    assert_eq!(q2_again.rows[0].id, "Task:t1");
    // 另一读者/另一查询同样不受影响。
    let q3_after = rig
        .domain()
        .query_view(&other_reader, &action3, &q3)
        .unwrap();
    assert_eq!(q3_after.rows.len(), 1);
    assert_eq!(q3_after.rows[0].id, "Task:t1");
    assert_eq!(
        rig.subscription_state(&sub3.id).unwrap().as_deref(),
        Some("live")
    );
    assert!(rig
        .domain()
        .read_view_changes(
            &other_reader,
            &ReadViewChanges {
                subscription_id: sub3.id.clone(),
                change_cursor_id: cursor3,
            },
        )
        .unwrap()
        .changes
        .is_empty());
    // 重复 rebuild 继续只影响 q1，新代次递增并关闭上一代 q1 订阅。
    let fresh1 = rig.query(&q1, None).unwrap();
    let fresh_cursor1 = fresh1.page.change_cursor_id.clone().unwrap();
    let fresh_sub1 = rig.subscribe("q1", &fresh_cursor1, "s1-fresh").unwrap();
    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "Task:new2",
        "Task",
        "new2",
        3,
        "2026-12-25T00:00:06Z",
        "二次重建",
    ))]);
    let rebuilt2 = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt2.page.row_ids, vec!["Task:new2"]);
    assert_eq!(
        rig.subscription_state(&fresh_sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.query(&q1, Some(&fresh_cursor1)), "reset");
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].id, "Task:t1");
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

#[test]
fn n1_cross_subscription_cursor_cannot_open_new_subscription() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "s1").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "next",
        vec![task_row(2, "2026-12-25T00:00:02Z", "B")],
    );
    rig.ingest(vec![task_event("local", "next", 2)]).unwrap();
    let batch = rig.read(&sub1.id, &cursor).unwrap();
    let next_cursor = batch.batch.next_cursor_id.clone();
    // 原订阅内可继续读取与重放。
    assert_eq!(rig.read(&sub1.id, &cursor).unwrap(), batch);
    assert!(rig.read(&sub1.id, &next_cursor).unwrap().changes.is_empty());
    // 订阅产生的进度游标不可拿去另开新订阅。
    assert_failure(rig.subscribe("q1", &next_cursor, "s2"), "reset");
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

#[test]
fn n3_today_requires_day_match_even_with_today_mode_tag() {
    let mut rig = Rig::new();
    let mut wrong = with_test_anchor_scope(RowFact::new(
        "Task:wrong",
        "Task",
        "wrong",
        1,
        "2026-12-25T00:00:01Z",
        "错日",
    ))
    .with_modes(&["today"]);
    wrong.due_day = Some("2026-12-24".into());
    let mut right = with_test_anchor_scope(RowFact::new(
        "Task:right",
        "Task",
        "right",
        1,
        "2026-12-25T00:00:02Z",
        "当日",
    ));
    right.due_day = Some("2026-12-25".into());
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "rows", vec![wrong, right]);
    rig.ingest(vec![task_event("local", "rows", 1)]).unwrap();
    let mut q = query("q1", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:right");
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

// ---- 第二轮复验返工 N1-N3 与非阻塞回归 ------------------------------------

#[test]
fn n1_unverified_identity_denied_with_zero_side_effects() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    let subs_before = rig.table_count("events_subscriptions");
    let req_before = rig.table_count("events_requests");

    // 身份不可验证：所有动作直接 denied，且不得关闭/改写任何订阅或请求台账。
    rig.access.identity_verified = false;
    assert_failure(rig.subscribe("q1", &cursor, "forged-1"), "denied");
    rig.access.allowed = false;
    assert_failure(rig.read(&sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub.id),
        "denied",
    );
    assert_failure(rig.subscribe("q-missing", &cursor, "forged-2"), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live"),
        "身份未验证不得关闭订阅"
    );
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), req_before);

    // 身份恢复后原订阅仍可正常使用。
    rig.access.identity_verified = true;
    rig.access.allowed = true;
    assert!(rig.read(&sub.id, &cursor).unwrap().changes.is_empty());
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 对照：身份可验证但撤权时关闭订阅并 denied（既有行为保持）。
    rig.access.allowed = false;
    assert_failure(rig.read(&sub.id, &cursor), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
}

#[test]
fn n2_prune_clears_logs_but_new_snapshot_cursors_and_subscriptions_work() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let old_cursor = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let old_sub = rig.subscribe("q1", &old_cursor, "old").unwrap();
    // 清理所有旧日志与去重依据：floor = head + 1 = 2。
    let head = rig.log_count();
    assert_eq!(head, 1);
    rig.prune_before(head + 1).unwrap();
    assert_eq!(rig.table_count("events_log"), 0);
    // 旧游标按保留窗口 reset，旧订阅旧游标读取也 reset。
    assert_failure(rig.subscribe("q1", &old_cursor, "old-again"), "reset");
    assert_failure(rig.read(&old_sub.id, &old_cursor), "reset");

    // 清理后新建查询快照/订阅/补读可用，游标位置不低于保留下界。
    let new_q = query("q2", "progress", 10);
    let fresh = rig.query(&new_q, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.clone().unwrap();
    let fresh_sub = rig.subscribe("q2", &fresh_cursor, "fresh").unwrap();
    let empty = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert!(empty.changes.is_empty());
    // 新事件 seq 必须大于清理后游标位置；新订阅正常补读到变化。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "next",
        vec![task_row(2, "2026-12-25T00:00:02Z", "B")],
    );
    let out = rig.ingest(vec![task_event("local", "next", 2)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let batch = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.rows[0].summary, "B");
    // 清理后的旧查询（未重建）新快照也可订阅。
    let fresh2 = rig.query(&q1, None).unwrap();
    let cursor2 = fresh2.page.change_cursor_id.unwrap();
    assert!(rig.subscribe("q1", &cursor2, "fresh-q1").is_ok());
}

#[test]
fn n3_rebuild_old_snapshot_never_lowers_global_current_or_allows_rollback() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 5),
        task_row(5, "2026-12-25T00:00:05Z", "rev5"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let _ = rig.query(&q2, None).unwrap();

    // q1 重建返回旧快照 rev1：只影响 q1 查询快照，不得把全局 current 降为 rev1。
    rig.snap.projection = RowsRead::Rows(vec![task_row(1, "2026-12-25T00:00:01Z", "rev1-old")]);
    let rebuilt = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt.rows[0].revision, 1);
    assert_eq!(rebuilt.rows[0].summary, "rev1-old");
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.query(&q2, None).unwrap().rows[0].revision,
        5,
        "全局投影保持 rev5"
    );
    let current_rev: i64 = {
        let fact: String = rig
            .db
            .query_row(
                "SELECT fact FROM events_current WHERE row_id='Task:t1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&fact).unwrap();
        value["revision"].as_i64().unwrap()
    };
    assert_eq!(current_rev, 5, "重建旧快照不得覆盖全局 current");

    // 迟到的 rev3 事件必须 Stale，不得回退全局或 q2/q1 投影。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "late3",
        vec![task_row(3, "2026-12-25T00:00:03Z", "rev3-late")],
    );
    let out = rig.ingest(vec![task_event("local", "late3", 3)]).unwrap();
    assert_eq!(out, vec![IngestOutcome::Stale]);
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].revision, 5);
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].summary, "rev5");
    assert_eq!(rig.query(&q1, None).unwrap().rows[0].revision, 1);

    // 新修订 rev6 正常接受，并同步到 q1 重建查询快照与 q2。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "new6",
        vec![task_row(6, "2026-12-25T00:00:06Z", "rev6")],
    );
    let out = rig.ingest(vec![task_event("local", "new6", 6)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let q2_row = &rig.query(&q2, None).unwrap().rows[0];
    assert_eq!((q2_row.revision, q2_row.summary.as_str()), (6, "rev6"));
    let q1_row = &rig.query(&q1, None).unwrap().rows[0];
    assert_eq!((q1_row.revision, q1_row.summary.as_str()), (6, "rev6"));
}

#[test]
fn n3_query_level_denial_same_code_as_missing_ledger_handle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub_a = rig.subscribe("q1", &cursor, "a").unwrap();
    let sub_b = rig.subscribe("q1", &cursor, "b").unwrap();
    let sub_c = rig.subscribe("q1", &cursor, "c").unwrap();
    // grant(None) 允许，但 query 级范围不足拒绝；存在与不存在的 handle 同码 denied。
    rig.access.deny_query = Some("q1".into());
    assert_failure(rig.subscribe("q1", &cursor, "probe-exist"), "denied");
    assert_failure(
        rig.subscribe("q-missing", &cursor, "probe-missing"),
        "denied",
    );
    assert_failure(rig.read(&sub_a.id, &cursor), "denied");
    let read_missing = ReadViewChanges {
        subscription_id: "sub-unknown".into(),
        change_cursor_id: "cur-unknown".into(),
    };
    assert_failure(
        rig.domain()
            .read_view_changes(&rig.reader.clone(), &read_missing),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub_b.id),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-unknown"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub_c.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-unknown"),
        "denied",
    );
}

// ---- 第三轮复验返工 F1 / F1b / F2 ----------------------------------------

#[test]
fn f1_query_level_denial_closes_query_subscriptions_once_and_uniform_denied() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let cursor2 = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "s2").unwrap();
    let subs_before = rig.table_count("events_subscriptions");
    let reqs_before = rig.table_count("events_requests");
    let calls_before = rig.snap.projection_calls.get();

    // RebuildView 查询级拒绝：关闭该查询订阅（一次性写），零快照调用。
    rig.access.deny_query = Some("q1".into());
    let total0 = rig.db.total_changes();
    assert_failure(
        rig.domain().rebuild_view(
            &rig.reader.clone(),
            &RebuildView {
                query_id: "q1".into(),
            },
        ),
        "denied",
    );
    let total1 = rig.db.total_changes();
    assert_eq!(total1 - total0, 1, "只关闭 q1 的 live 订阅一次");
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live"),
        "其他查询订阅不受影响"
    );
    assert_eq!(rig.snap.projection_calls.get(), calls_before);
    // 同句柄再次 pause/resume/read、QueryView/SubscribeView 与缺失句柄均 Denied，
    // 且 total_changes 不再增长（一次性迁移后重放只读拒绝）。
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub1.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub1.id),
        "denied",
    );
    assert_failure(rig.read(&sub1.id, &cursor1), "denied");
    assert_failure(rig.subscribe("q1", &cursor1, "new-under-deny"), "denied");
    let q1_action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q1_action, &q1),
        "denied",
    );
    let missing_read = ReadViewChanges {
        subscription_id: "sub-missing".into(),
        change_cursor_id: "cur-missing".into(),
    };
    assert_failure(
        rig.domain()
            .read_view_changes(&rig.reader.clone(), &missing_read),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_eq!(rig.db.total_changes(), total1, "重放/缺失句柄不再写账本");
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), reqs_before);

    // QueryView 查询级拒绝：关闭 q2 订阅（一次性写）并 Denied，q1 已 closed 不变。
    rig.access.deny_query = Some("q2".into());
    let total2 = rig.db.total_changes();
    let q2_action = QueryView {
        query_id: "q2".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q2_action, &q2),
        "denied",
    );
    assert_eq!(rig.db.total_changes() - total2, 1);
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q2_action, &q2),
        "denied",
    );
    assert_eq!(rig.db.total_changes() - total2, 1, "重复拒绝不重复迁移");
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), reqs_before);
}

#[test]
fn f1b_pause_resume_query_denial_before_state_and_valid_permission_lifecycle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let live_sub = rig.subscribe("q1", &cursor, "live").unwrap();
    let closed_sub = rig.subscribe("q1", &cursor, "closed").unwrap();
    rig.cancel(&closed_sub.id).unwrap();
    // 有效权限下：live 暂停/恢复成功；closed→Closed；缺失→Denied。
    rig.domain()
        .pause_view(&rig.reader.clone(), &live_sub.id)
        .unwrap();
    let resumed = rig
        .domain()
        .resume_view(&rig.reader.clone(), &live_sub.id)
        .unwrap();
    assert_eq!(resumed.state, "live");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &closed_sub.id),
        "closed",
    );
    assert_failure(
        rig.domain()
            .resume_view(&rig.reader.clone(), &closed_sub.id),
        "closed",
    );
    assert_failure(rig.read(&closed_sub.id, &cursor), "closed");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(rig.read("sub-missing", &cursor), "denied");

    // 查询级拒绝：先授权后状态，live 句柄 pause 返回 Denied 并关闭查询订阅；
    // 随后 closed 句柄 pause/resume/read 以及缺失句柄全部 Denied（非 Closed）。
    rig.access.deny_query = Some("q1".into());
    let total0 = rig.db.total_changes();
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    let total1 = rig.db.total_changes();
    assert_eq!(total1 - total0, 1);
    assert_eq!(
        rig.subscription_state(&live_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    assert_failure(rig.read(&live_sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &closed_sub.id),
        "denied",
    );
    assert_failure(
        rig.domain()
            .resume_view(&rig.reader.clone(), &closed_sub.id),
        "denied",
    );
    assert_failure(rig.read(&closed_sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(rig.read("sub-missing", &cursor), "denied");
    assert_eq!(rig.db.total_changes(), total1, "后续拒绝不再写账本");
}

#[test]
fn f2_queryview_and_rebuild_use_precheck_and_close_only_matching_principal_subs() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    // 另一主体及其 own query/sub 不受影响。
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let q_other = query("q-other", "progress", 10);
    let page_other = rig
        .domain()
        .query_view(
            &other,
            &QueryView {
                query_id: "q-other".into(),
                page_cursor_id: None,
            },
            &q_other,
        )
        .unwrap();
    let cursor_other = page_other.page.change_cursor_id.unwrap();
    let sub_other = rig
        .domain()
        .subscribe_view(
            &other,
            &SubscribeView {
                query_id: "q-other".into(),
                change_cursor_id: cursor_other,
                request_id: "other".into(),
            },
        )
        .unwrap();

    // 撤权：QueryView 入口也走 precheck_reader，关闭同主体订阅但不影响他人。
    rig.access.allowed = false;
    let q1_action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q1_action, &q1),
        "denied",
    );
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.subscription_state(&sub_other.id).unwrap().as_deref(),
        Some("live"),
        "其他主体订阅不因撤权关闭"
    );

    // 过期：RebuildView 入口也走 precheck_reader，拒绝零快照且关闭同主体订阅。
    let mut rig2 = Rig::new();
    ingest_one(
        &mut rig2,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    rig2.access.expires_at = 10;
    rig2.now = 0;
    let c = rig2
        .query(&q1, None)
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let s = rig2.subscribe("q1", &c, "s").unwrap();
    let other2 = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let page_o2 = rig2
        .domain()
        .query_view(
            &other2,
            &QueryView {
                query_id: "q-other".into(),
                page_cursor_id: None,
            },
            &q_other,
        )
        .unwrap();
    let so2 = rig2
        .domain()
        .subscribe_view(
            &other2,
            &SubscribeView {
                query_id: "q-other".into(),
                change_cursor_id: page_o2.page.change_cursor_id.unwrap(),
                request_id: "o2".into(),
            },
        )
        .unwrap();
    rig2.now = 10; // 等于期限即失效
    let calls_before = rig2.snap.projection_calls.get();
    assert_failure(rig2.rebuild("q1"), "denied");
    assert_eq!(
        rig2.snap.projection_calls.get(),
        calls_before,
        "撤权/过期零快照调用"
    );
    assert_eq!(
        rig2.subscription_state(&s.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig2.subscription_state(&so2.id).unwrap().as_deref(),
        Some("live")
    );
}

#[test]
fn view_visible_enforces_row_anchor_and_scope_bindings() {
    let rig = Rig::new();
    let mut domain = EventsDomain::new(&rig.db, &rig.access, &rig.snap);
    domain.set_now(100);
    let reader = Reader::new(ARCHIVE, "u", "local", "s", "p");
    let mut row = with_test_anchor_scope(RowFact::new(
        "rA",
        "Task",
        "tA",
        1,
        "2026-12-25T00:00:00Z",
        "A",
    ));
    row.anchor_id = Some("anchor-pA".into());
    row.scope_id = Some("scope-A".into());
    let mut q = query("qA", "progress", 10);
    q.anchor_id = "anchor-pA".into();
    q.scope_id = "scope-A".into();
    assert!(domain.view_visible(&reader, ARCHIVE, &q, &row));
    let mut q_cross_anchor = q.clone();
    q_cross_anchor.anchor_id = "anchor-ONLY-pB".into();
    assert!(!domain.view_visible(&reader, ARCHIVE, &q_cross_anchor, &row));
    let mut q_cross_scope = q.clone();
    q_cross_scope.scope_id = "scope-OTHER".into();
    assert!(!domain.view_visible(&reader, ARCHIVE, &q_cross_scope, &row));
    let mut none_anchor = row.clone();
    none_anchor.anchor_id = None;
    assert!(
        !domain.view_visible(&reader, ARCHIVE, &q, &none_anchor),
        "row.anchor_id=None must never wildcard a concrete query anchor"
    );
    let mut none_scope = row.clone();
    none_scope.scope_id = None;
    assert!(
        !domain.view_visible(&reader, ARCHIVE, &q, &none_scope),
        "row.scope_id=None must never wildcard a concrete query scope"
    );
    let mut both_none = row.clone();
    both_none.anchor_id = None;
    both_none.scope_id = None;
    assert!(!domain.view_visible(&reader, ARCHIVE, &q, &both_none));
}

mod atomicity;
mod expiry;
mod replay;
