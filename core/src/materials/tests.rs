mod authorization;
mod browse;
mod default_access;
mod disclose;
mod fixtures;
mod git_create;
mod git_facade;
mod git_fixture;
mod git_inflight;
mod git_inspect;
mod git_preview;
mod git_submit;
mod location;
mod location_inflight;
mod ownership;
mod persistence;
mod read;
mod read_inflight;
mod references;
mod register;
mod replay;
mod source;
mod versions;

use crate::materials::{
    init, AccessPort, AccessRequest, AccessVerdict, DirFact, InspectReply, LocationOutcome,
    MaterialsDomain, ReferenceView, RegisterOutcome, SelectionPort, SelectionSnapshot, KIND_TEXT,
};
use fixtures::{SourceMock, TestScope};
use handoff::api::files::{InspectLocation, RegisterMaterial, SelectReference, WorkLocation};
use rusqlite::Connection;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

fn open_db() -> Rc<Connection> {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    init(&db).unwrap();
    Rc::new(db)
}

fn snapshot(
    sel_id: &str,
    object_id: &str,
    content_id: &str,
    content: Option<&str>,
) -> SelectionSnapshot {
    SelectionSnapshot {
        selection_id: sel_id.to_string(),
        origin_id: "origin-1".to_string(),
        account_id: "account-1".to_string(),
        root_id: "root-1".to_string(),
        host_id: Some("host-1".to_string()),
        object_id: object_id.to_string(),
        content_id: content_id.to_string(),
        kind: KIND_TEXT.to_string(),
        content: content.map(str::to_string),
        seq: 1,
        observed_at: "2026-12-25T00:00:00Z".to_string(),
    }
}

#[derive(Clone)]
struct AccessState {
    denied_actions: Vec<String>,
    verdict: Option<AccessVerdict>,
    account_override: Option<String>,
    calls: usize,
}
#[derive(Clone)]
struct TestAccess(Rc<RefCell<AccessState>>);
impl TestAccess {
    fn allow_all() -> Self {
        Self(Rc::new(RefCell::new(AccessState {
            denied_actions: Vec::new(),
            verdict: None,
            account_override: None,
            calls: 0,
        })))
    }
    fn deny_action(&self, action: &str) {
        let mut state = self.0.borrow_mut();
        if !state.denied_actions.iter().any(|a| a == action) {
            state.denied_actions.push(action.to_string());
        }
    }
    fn set_verdict(&self, verdict: AccessVerdict) {
        self.0.borrow_mut().verdict = Some(verdict);
    }
    fn clear_verdict(&self) {
        self.0.borrow_mut().verdict = None;
    }
    fn set_account(&self, account: &str) {
        self.0.borrow_mut().account_override = Some(account.to_string());
    }
    fn clear_account(&self) {
        self.0.borrow_mut().account_override = None;
    }
    fn calls(&self) -> usize {
        self.0.borrow().calls
    }
}
impl AccessPort for TestAccess {
    fn authorize(&self, request: &AccessRequest) -> AccessVerdict {
        let mut state = self.0.borrow_mut();
        state.calls += 1;
        if let Some(verdict) = &state.verdict {
            return verdict.clone();
        }
        if state.denied_actions.iter().any(|a| a == &request.action) {
            return AccessVerdict::Denied;
        }
        let account = state
            .account_override
            .clone()
            .unwrap_or_else(|| format!("acct-{}", request.actor));
        AccessVerdict::Granted {
            account_id: account,
            revision: 1,
        }
    }
}

fn unique_snapshot(
    sel_id: &str,
    object_id: &str,
    content_id: &str,
    content: Option<&str>,
    suffix: &str,
) -> SelectionSnapshot {
    let mut s = snapshot(sel_id, object_id, content_id, content);
    s.origin_id = format!("origin-{suffix}");
    s.account_id = format!("account-{suffix}");
    s
}

struct Selections(HashMap<String, SelectionSnapshot>);
impl Selections {
    fn new(items: Vec<SelectionSnapshot>) -> Self {
        let mut map = HashMap::new();
        for item in items {
            map.insert(item.selection_id.clone(), item);
        }
        Self(map)
    }
}
impl SelectionPort for Selections {
    fn resolve(&self, _actor: &str, selection_id: &str) -> Option<SelectionSnapshot> {
        self.0.get(selection_id).cloned()
    }
}

fn dir_fact(directory_id: &str, resolved_path: &str) -> DirFact {
    DirFact {
        host_id: "host-1".to_string(),
        root_id: "root-1".to_string(),
        directory_id: directory_id.to_string(),
        root_path: "/work/root".to_string(),
        resolved_path: resolved_path.to_string(),
        link_escaped: false,
        repository_id: None,
        worktree_id: None,
        worktree_fact: None,
    }
}

fn register_one(db: &Connection, req_id: &str, selection: SelectionSnapshot) -> RegisterOutcome {
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(db, "local", &access);
    let selections = Selections::new(vec![selection]);
    let snap = selections.0.values().next().unwrap().clone();
    domain
        .register_material(
            &RegisterMaterial {
                request_id: req_id.to_string(),
                selection_id: snap.selection_id,
                source_id: None,
                expected_revision: None,
            },
            &selections,
        )
        .unwrap()
}

fn inspect_plain(
    db: &Connection,
    scope: &TestScope,
    source_mock: &SourceMock,
    source_id: &str,
    source_revision: i64,
    key: &str,
) -> WorkLocation {
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(db, "local", &access);
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    let req = InspectLocation {
        source_id: source_id.to_string(),
        source_revision,
        candidate_id: "dir-1".to_string(),
        scope_id: "scope-1".to_string(),
        project_id: None,
        harness_id: None,
    };
    match domain
        .inspect_location(key, &req, scope, Some(source_mock), None)
        .unwrap()
    {
        LocationOutcome::Verified(location) => location,
        other => panic!("expected verified, got {other:?}"),
    }
}

fn select_whole_text(db: &Connection, material_id: &str, version_id: &str) -> ReferenceView {
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(db, "local", &access);
    let material = fetch_material_for_test(db, material_id);
    domain
        .select_reference(&SelectReference {
            request_id: format!("sel-ref-{version_id}"),
            material_id: material_id.to_string(),
            version_id: version_id.to_string(),
            expected_revision: material,
            start: None,
            end: None,
        })
        .unwrap()
}

fn fetch_material_for_test(db: &Connection, material_id: &str) -> i64 {
    db.query_row(
        "SELECT revision FROM files_materials WHERE id=?1",
        [material_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn count_events(db: &Connection) -> usize {
    db.query_row("SELECT count(*) FROM files_events", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap() as usize
}

fn stored_content(db: &Connection, id: &str) -> Option<String> {
    db.query_row(
        "SELECT content FROM files_versions WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

fn lookup_result(db: &Connection, key: &str) -> Option<String> {
    db.query_row(
        "SELECT result FROM files_lookups WHERE request_key=?1",
        [key],
        |r| r.get(0),
    )
    .unwrap()
}
