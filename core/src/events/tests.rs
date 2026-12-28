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

mod atomicity;
mod changes;
mod dedup;
mod envelopes;
mod expiry;
mod links;
mod paging;
mod query_access;
mod rebuild;
mod replay;
mod retention;
mod revocation;
mod stream;
mod subscriptions;
mod views;
