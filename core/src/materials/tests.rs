mod git_facade;

use super::domain::{fetch_version_row, VersionRow};
use super::*;
use handoff::api::files::*;
use rusqlite::Connection;
use std::cell::{Cell, RefCell};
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
#[allow(dead_code)]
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

#[derive(Clone)]
struct ScopeInner {
    verdict: ScopeVerdict,
    host_id: String,
    root_id: String,
    allowed_dir: Option<String>,
    checks: usize,
}
#[derive(Clone)]
struct TestScope(Rc<RefCell<ScopeInner>>);
#[allow(dead_code)]
impl TestScope {
    fn granted(host: &str, root: &str, dir: Option<&str>) -> Self {
        Self(Rc::new(RefCell::new(ScopeInner {
            verdict: ScopeVerdict::Granted { revision: 1 },
            host_id: host.to_string(),
            root_id: root.to_string(),
            allowed_dir: dir.map(str::to_string),
            checks: 0,
        })))
    }
    fn with_verdict(&self, verdict: ScopeVerdict) -> Self {
        let inner = self.0.borrow().clone();
        Self(Rc::new(RefCell::new(ScopeInner { verdict, ..inner })))
    }
    fn set(&self, verdict: ScopeVerdict) {
        self.0.borrow_mut().verdict = verdict;
    }
    fn set_allowed_dir(&self, dir: Option<&str>) {
        self.0.borrow_mut().allowed_dir = dir.map(str::to_string);
    }
    fn checks(&self) -> usize {
        self.0.borrow().checks
    }
}
impl ScopeAccessPort for TestScope {
    fn check(&self, query: &ScopeQuery) -> ScopeVerdict {
        let mut inner = self.0.borrow_mut();
        inner.checks += 1;
        if !matches!(inner.verdict, ScopeVerdict::Granted { .. }) {
            return inner.verdict.clone();
        }
        if query.host_id != inner.host_id || query.root_id != inner.root_id {
            return ScopeVerdict::Denied;
        }
        if let Some(dir) = &inner.allowed_dir {
            if &query.directory_id != dir {
                return ScopeVerdict::Denied;
            }
        }
        inner.verdict.clone()
    }
}

struct ProjectMock(HashMap<String, ProjectVerdict>);
impl ProjectFactPort for ProjectMock {
    fn check_source(&self, _actor: &str, project_id: &str, _source_id: &str) -> ProjectVerdict {
        self.0
            .get(project_id)
            .cloned()
            .unwrap_or(ProjectVerdict::Unknown)
    }
}

#[derive(Clone)]
struct SourceState {
    inspect: Option<PortResult<InspectReply>>,
    read: Option<PortResult<ReadReply>>,
    inspect_calls: usize,
    read_calls: usize,
    on_inspect: Option<Rc<dyn Fn()>>,
    on_read: Option<Rc<dyn Fn()>>,
}
#[derive(Clone)]
struct SourceMock(Rc<RefCell<SourceState>>);
#[allow(dead_code)]
impl SourceMock {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(SourceState {
            inspect: None,
            read: None,
            inspect_calls: 0,
            read_calls: 0,
            on_inspect: None,
            on_read: None,
        })))
    }
    fn set_inspect(&self, reply: InspectReply) {
        self.0.borrow_mut().inspect = Some(Ok(reply));
    }
    fn set_inspect_err(&self, failure: Failure) {
        self.0.borrow_mut().inspect = Some(Err(failure));
    }
    fn set_read(&self, reply: ReadReply) {
        self.0.borrow_mut().read = Some(Ok(reply));
    }
    fn set_read_err(&self, failure: Failure) {
        self.0.borrow_mut().read = Some(Err(failure));
    }
    fn set_on_read(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_read = Some(cb);
    }
    fn set_on_inspect(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_inspect = Some(cb);
    }
    fn clear_on_read(&self) {
        self.0.borrow_mut().on_read = None;
    }
    fn inspect_calls(&self) -> usize {
        self.0.borrow().inspect_calls
    }
    fn read_calls(&self) -> usize {
        self.0.borrow().read_calls
    }
}
impl SourceReadPort for SourceMock {
    fn inspect(&self, _req: &InspectRequest) -> PortResult<InspectReply> {
        let (reply, cb) = {
            let mut state = self.0.borrow_mut();
            state.inspect_calls += 1;
            (state.inspect.clone(), state.on_inspect.clone())
        };
        if let Some(cb) = cb {
            cb();
        }
        reply.unwrap_or_else(|| Err(Failure::Unsupported("mock inspect 未配置".into())))
    }
    fn read(&self, _req: &ReadRequest) -> PortResult<ReadReply> {
        let (reply, cb) = {
            let mut state = self.0.borrow_mut();
            state.read_calls += 1;
            (state.read.clone(), state.on_read.clone())
        };
        if let Some(cb) = cb {
            cb();
        }
        reply.unwrap_or_else(|| Err(Failure::Unsupported("mock read 未配置".into())))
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

#[derive(Clone)]
struct GitState {
    observation: Option<PortResult<GitObservation>>,
    calls: usize,
    on_observe: Option<Rc<dyn Fn()>>,
}
#[derive(Clone)]
struct GitMock(Rc<RefCell<GitState>>);
impl GitMock {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(GitState {
            observation: None,
            calls: 0,
            on_observe: None,
        })))
    }
    fn set_observation(&self, observation: GitObservation) {
        self.0.borrow_mut().observation = Some(Ok(observation));
    }
    fn set_err(&self, failure: Failure) {
        self.0.borrow_mut().observation = Some(Err(failure));
    }
    fn set_on_observe(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_observe = Some(cb);
    }
    fn calls(&self) -> usize {
        self.0.borrow().calls
    }
}
impl GitReadPort for GitMock {
    fn observe(&self, _req: &GitObserveRequest) -> PortResult<GitObservation> {
        let (reply, cb) = {
            let mut state = self.0.borrow_mut();
            state.calls += 1;
            (state.observation.clone(), state.on_observe.clone())
        };
        if let Some(cb) = cb {
            cb();
        }
        reply.unwrap_or_else(|| Err(Failure::Unsupported("mock git 未配置".into())))
    }
}

#[derive(Clone)]
struct RunState {
    verdict: ApprovalVerdict,
    submit: PortResult<RunReply>,
    reconcile: PortResult<RunReply>,
    approvals: usize,
    submits: usize,
    reconciles: usize,
    on_reconcile: Option<Rc<dyn Fn()>>,
}
#[derive(Clone)]
struct RunMock(Rc<RefCell<RunState>>);
impl RunMock {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(RunState {
            verdict: ApprovalVerdict::Approved,
            submit: Ok(RunReply::Dispatched {
                run_id: "run-1".into(),
                receipt: Some("rcpt-1".into()),
            }),
            reconcile: Ok(RunReply::Unknown { run_id: None }),
            approvals: 0,
            submits: 0,
            reconciles: 0,
            on_reconcile: None,
        })))
    }
    fn set_verdict(&self, verdict: ApprovalVerdict) {
        self.0.borrow_mut().verdict = verdict;
    }
    fn set_submit(&self, reply: PortResult<RunReply>) {
        self.0.borrow_mut().submit = reply;
    }
    fn set_reconcile(&self, reply: PortResult<RunReply>) {
        self.0.borrow_mut().reconcile = reply;
    }
    fn set_on_reconcile(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_reconcile = Some(cb);
    }
    fn call_counts(&self) -> (usize, usize, usize) {
        let state = self.0.borrow();
        (state.approvals, state.submits, state.reconciles)
    }
    fn submits(&self) -> usize {
        self.0.borrow().submits
    }
    fn reconciles(&self) -> usize {
        self.0.borrow().reconciles
    }
}
impl GitRunPort for RunMock {
    fn authorize(&self, _actor: &str, _plan: &GitPlan, _approval_id: &str) -> ApprovalVerdict {
        let mut state = self.0.borrow_mut();
        state.approvals += 1;
        state.verdict.clone()
    }
    fn submit(
        &self,
        _actor: &str,
        _plan: &GitPlan,
        _approval_id: &str,
        _request_id: &str,
    ) -> PortResult<RunReply> {
        let mut state = self.0.borrow_mut();
        state.submits += 1;
        state.submit.clone()
    }
    fn reconcile(&self, _actor: &str, _run_id: &str) -> PortResult<RunReply> {
        let (reply, cb) = {
            let mut state = self.0.borrow_mut();
            state.reconciles += 1;
            (state.reconcile.clone(), state.on_reconcile.clone())
        };
        if let Some(cb) = cb {
            cb();
        }
        reply
    }
}

struct DiscloseMock {
    verdict: RefCell<DiscloseVerdict>,
    reply: RefCell<PortResult<DiscloseReply>>,
    calls: Cell<usize>,
}
impl DiscloseMock {
    fn new(verdict: DiscloseVerdict, reply: PortResult<DiscloseReply>) -> Self {
        Self {
            verdict: RefCell::new(verdict),
            reply: RefCell::new(reply),
            calls: Cell::new(0),
        }
    }
    fn set_verdict(&self, verdict: DiscloseVerdict) {
        *self.verdict.borrow_mut() = verdict;
    }
    fn set_reply(&self, reply: PortResult<DiscloseReply>) {
        *self.reply.borrow_mut() = reply;
    }
    fn calls(&self) -> usize {
        self.calls.get()
    }
}
impl DisclosePort for DiscloseMock {
    fn authorize(&self, _req: &DiscloseRequest) -> DiscloseVerdict {
        self.verdict.borrow().clone()
    }
    fn deliver(&self, _req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.calls.set(self.calls.get() + 1);
        self.reply.borrow().clone()
    }
}

fn worktree_fact() -> WorktreeFact {
    WorktreeFact {
        worktree_id: "wt-1".to_string(),
        directory_id: "dir-1".to_string(),
        registration_id: "reg-1".to_string(),
        primary: false,
        manager: "work".to_string(),
        harness_id: None,
        creation_run_id: Some("run-create".to_string()),
        branch: Some("design".to_string()),
        head: Some("sha-c".to_string()),
        content_id: "tree-c".to_string(),
        risks: Vec::new(),
    }
}

fn git_observation(head: &str, design_tip: &str, content: &str) -> GitObservation {
    GitObservation {
        repository_id: "repo-1".to_string(),
        host_id: "host-1".to_string(),
        root_id: "root-1".to_string(),
        worktree: WorktreeFact {
            worktree_id: "wt-1".to_string(),
            directory_id: "dir-1".to_string(),
            registration_id: "reg-1".to_string(),
            primary: false,
            manager: "work".to_string(),
            harness_id: None,
            creation_run_id: Some("run-create".to_string()),
            branch: Some("design".to_string()),
            head: Some(head.to_string()),
            content_id: content.to_string(),
            risks: Vec::new(),
        },
        branches: vec![
            BranchFact {
                name: "design".to_string(),
                tip: Some(design_tip.to_string()),
            },
            BranchFact {
                name: "main".to_string(),
                tip: Some("sha-m".to_string()),
            },
        ],
        commits: vec![
            CommitFact {
                object_id: head.to_string(),
            },
            CommitFact {
                object_id: design_tip.to_string(),
            },
            CommitFact {
                object_id: "sha-m".to_string(),
            },
        ],
        staged: vec!["staged.txt".to_string()],
        unstaged: vec!["unstaged.txt".to_string()],
        untracked: vec!["new.txt".to_string()],
        unknown: Vec::new(),
    }
}

fn setup_git(db: &Connection) -> (TestScope, SourceMock, String, WorkLocation) {
    let out = register_one(
        db,
        "req-reg",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let source_id = out.source.id;
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let mut fact = dir_fact("dir-1", "/work/root/sub");
    fact.repository_id = Some("repo-1".to_string());
    fact.worktree_id = Some("wt-1".to_string());
    fact.worktree_fact = Some(worktree_fact());
    source_mock.set_inspect(InspectReply::Resolved(fact));
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(db, "local", &access);
    let location = match domain
        .inspect_location(
            "loc-key-1",
            &InspectLocation {
                source_id: source_id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".to_string(),
                scope_id: "scope-1".to_string(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None,
        )
        .unwrap()
    {
        LocationOutcome::Verified(location) => location,
        other => panic!("expected verified location, got {other:?}"),
    };
    (scope, source_mock, source_id, location)
}

// ---- 测试 ------------------------------------------------------------

#[test]
fn register_browse_and_idempotent_requests() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let s1 = snapshot("sel-1", "obj-1", "C", Some("甲😀乙"));
    let selections = Selections::new(vec![s1.clone()]);
    let req = RegisterMaterial {
        request_id: "req-1".into(),
        selection_id: "sel-1".into(),
        source_id: None,
        expected_revision: None,
    };
    let first = domain.register_material(&req, &selections).unwrap();
    assert_eq!(first.source.state, STATE_AVAILABLE);
    assert_eq!(first.source.revision, 1);
    assert_eq!(first.material.revision, 1);
    assert!(first.changed && !first.replayed);
    assert_eq!(
        first.material.version_id.as_deref(),
        Some(first.version.id.as_str())
    );
    let events_after_first = count_events(&db);
    assert_eq!(events_after_first, 2);

    // 同 requestId 同参重放：同结果、无新事实、零事件。
    let replay = domain.register_material(&req, &selections).unwrap();
    assert!(replay.replayed && !replay.changed);
    assert_eq!(replay.version.id, first.version.id);
    assert_eq!(replay.material.id, first.material.id);
    assert_eq!(count_events(&db), events_after_first);

    // 同 requestId 异参：conflict，状态不变。
    let mut changed = req.clone();
    changed.selection_id = "other-sel".into();
    assert!(matches!(
        domain.register_material(&changed, &selections),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(count_events(&db), events_after_first);

    // 不同 requestId 重报同事实：duplicate，零副作用。
    let again = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-2".into(),
                selection_id: "sel-1".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: Some(1),
            },
            &selections,
        )
        .unwrap();
    assert!(!again.replayed && !again.changed);
    assert_eq!(again.material.id, first.material.id);
    assert_eq!(again.version.id, first.version.id);

    let browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: first.source.id.clone(),
            material_id: None,
            version_ids: None,
        })
        .unwrap();
    assert_eq!(browse.source.id, first.source.id);
    assert_eq!(browse.materials.len(), 1);
    assert!(browse.materials[0].retained);
    assert_eq!(browse.materials[0].versions.len(), 1);
    assert!(browse.diff.is_none());

    let missing_browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: first.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![first.version.id.clone(), "version-missing".into()]),
        })
        .unwrap();
    assert!(missing_browse.diff.is_none());
    assert_eq!(missing_browse.missing, vec!["version-missing".to_string()]);
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: "source-missing".into(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: first.source.id,
            material_id: None,
            version_ids: Some(vec!["a".into(), "b".into(), "c".into()]),
        }),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn register_source_reuse_expected_revision_and_binary() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let s1 = snapshot("sel-1", "obj-1", "C", Some("正文"));
    let s2 = snapshot("sel-2", "obj-2", "D", Some("另一份"));
    let selections = Selections::new(vec![s1, s2]);
    let first = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-1".into(),
                selection_id: "sel-1".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections,
        )
        .unwrap();
    // 同来源范围自动复用已有来源。
    let second = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-2".into(),
                selection_id: "sel-2".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections,
        )
        .unwrap();
    assert_eq!(second.source.id, first.source.id);
    assert_ne!(second.material.id, first.material.id);
    // 复用给定来源时缺预期修订或修订不符都拒绝，且不写新事实。
    let before = count_events(&db);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-3".into(),
                selection_id: "sel-2".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: None,
            },
            &selections,
        ),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-4".into(),
                selection_id: "sel-2".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: Some(9),
            },
            &selections,
        ),
        Err(Failure::Stale(_))
    ));
    assert_eq!(count_events(&db), before);

    // 二进制快照带正文被拒；无正文的二进制可登记且选择整件。
    let mut bad_binary = snapshot("sel-bad", "obj-bin", "B", Some("文本"));
    bad_binary.kind = KIND_BINARY.to_string();
    let bad_selections = Selections::new(vec![bad_binary]);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-bad".into(),
                selection_id: "sel-bad".into(),
                source_id: None,
                expected_revision: None,
            },
            &bad_selections,
        ),
        Err(Failure::Invalid(_))
    ));
    let mut binary = snapshot("sel-bin", "obj-bin", "B", None);
    binary.kind = KIND_BINARY.to_string();
    let binary_selections = Selections::new(vec![binary]);
    let bin = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-bin".into(),
                selection_id: "sel-bin".into(),
                source_id: None,
                expected_revision: None,
            },
            &binary_selections,
        )
        .unwrap();
    let whole = domain
        .select_reference(&SelectReference {
            request_id: "req-bin-ref".into(),
            material_id: bin.material.id.clone(),
            version_id: bin.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        })
        .unwrap();
    let preview = domain
        .preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        })
        .unwrap();
    match preview {
        PreviewOutcome::Excerpt(excerpt) => {
            assert!(excerpt.text.is_none());
            assert_eq!(excerpt.withheld, vec!["binary".to_string()]);
        }
        other => panic!("unexpected preview {other:?}"),
    }
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "req-bin-off".into(),
            material_id: bin.material.id,
            version_id: bin.version.id,
            expected_revision: 1,
            start: Some(0),
            end: Some(1),
        }),
        Err(Failure::Range(_))
    ));
    // 缺失快照拒绝。
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-missing".into(),
                selection_id: "nope".into(),
                source_id: None,
                expected_revision: None,
            },
            &NoSelections,
        ),
        Err(Failure::Missing(_))
    ));
}

#[test]
fn select_reference_utf16_reverse_ranges_and_remove() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    assert_eq!(reg.version.id.is_empty(), false);
    let material_rev = fetch_material_for_test(&db, &reg.material.id);
    let events_before = count_events(&db);

    let partial = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    assert_eq!(partial.reference.start, Some(1));
    assert_eq!(partial.reference.end, Some(3));
    assert_eq!(partial.direction, DIRECTION_FORWARD);
    assert_eq!(partial.reference.revision, 1);
    assert_eq!(count_events(&db), events_before + 1);

    let excerpt = domain
        .preview_reference(&PreviewReference {
            reference_id: partial.reference.id.clone(),
            destination_id: Some("dest-1".into()),
        })
        .unwrap();
    match excerpt {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.text.as_deref(), Some("😀"));
            assert_eq!(e.destination_id.as_deref(), Some("dest-1"));
            assert_eq!(e.start, Some(1));
            assert_eq!(e.end, Some(3));
            assert_eq!(e.withheld, vec!["outside_selection".to_string()]);
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 反向选区：anchor > focus 时规范化为 [end,start) 并保留 backward。
    let reversed = domain
        .select_reference(&SelectReference {
            request_id: "sel-rev".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(3),
            end: Some(1),
        })
        .unwrap();
    assert_eq!(reversed.reference.start, Some(1));
    assert_eq!(reversed.reference.end, Some(3));
    assert_eq!(reversed.direction, DIRECTION_BACKWARD);
    match domain
        .preview_reference(&PreviewReference {
            reference_id: reversed.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.reference.direction, DIRECTION_BACKWARD);
            assert_eq!(e.text.as_deref(), Some("😀"));
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 越界、切开代理对、空选区、单边偏移、修订漂移全部拒绝，事件数不变。
    let before_bad = count_events(&db);
    for (start, end, expected) in [
        (1, 2, "range"),
        (-1, 1, "range"),
        (1, 1, "range"),
        (1, 99, "range"),
        (4, 5, "range"),
    ] {
        let err = domain
            .select_reference(&SelectReference {
                request_id: format!("bad-{start}-{end}"),
                material_id: reg.material.id.clone(),
                version_id: reg.version.id.clone(),
                expected_revision: material_rev,
                start: Some(start),
                end: Some(end),
            })
            .unwrap_err();
        assert_eq!(err.candidate(), expected, "{start}..{end}");
    }
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-one".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(0),
            end: None,
        }),
        Err(Failure::Invalid(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-rev".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 99,
            start: None,
            end: None,
        }),
        Err(Failure::Stale(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-ver".into(),
            material_id: reg.material.id.clone(),
            version_id: "version-missing".into(),
            expected_revision: material_rev,
            start: None,
            end: None,
        }),
        Err(Failure::Stale(_))
    ));
    assert_eq!(count_events(&db), before_bad);

    // 整件选择。
    let whole = domain
        .select_reference(&SelectReference {
            request_id: "sel-whole".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: None,
            end: None,
        })
        .unwrap();
    match domain
        .preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.text.as_deref(), Some("甲😀乙"));
            assert!(e.withheld.is_empty());
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 移除：修订不符拒绝；正确移除后预览缺失、重复移除拒绝。
    assert!(matches!(
        domain.remove_reference(&RemoveReference {
            request_id: "rm-bad".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 9,
        }),
        Err(Failure::Stale(_))
    ));
    let removed = domain
        .remove_reference(&RemoveReference {
            request_id: "rm-1".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert_eq!(removed.reference.state, STATE_REMOVED);
    assert_eq!(removed.reference.revision, 2);
    assert!(matches!(
        domain.preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        }),
        Ok(PreviewOutcome::Missing(_))
    ));
    assert!(matches!(
        domain.remove_reference(&RemoveReference {
            request_id: "rm-again".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Stale(_))
    ));
}

#[test]
fn write_request_idempotency_and_conflicts() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let req = SelectReference {
        request_id: "sel-req".into(),
        material_id: reg.material.id.clone(),
        version_id: reg.version.id.clone(),
        expected_revision: 1,
        start: Some(0),
        end: Some(1),
    };
    let first = domain.select_reference(&req).unwrap();
    let events = count_events(&db);
    let replay = domain.select_reference(&req).unwrap();
    assert_eq!(replay.reference.id, first.reference.id);
    assert_eq!(count_events(&db), events);
    let mut different = req.clone();
    different.start = Some(1);
    different.end = Some(3);
    assert!(matches!(
        domain.select_reference(&different),
        Err(Failure::Conflict(_))
    ));
    // 移除请求幂等与冲突。
    let rm = RemoveReference {
        request_id: "rm-req".into(),
        reference_id: first.reference.id.clone(),
        expected_revision: 1,
    };
    let removed = domain.remove_reference(&rm).unwrap();
    let replay_rm = domain.remove_reference(&rm).unwrap();
    assert_eq!(replay_rm, removed);
    let mut rm_diff = rm.clone();
    rm_diff.reference_id = "reference-other".into();
    assert!(matches!(
        domain.remove_reference(&rm_diff),
        Err(Failure::Conflict(_))
    ));
    // 撤回请求幂等与冲突。
    let rv = RevokeSource {
        request_id: "rv-req".into(),
        source_id: reg.source.id.clone(),
        expected_revision: 1,
    };
    let revoked = domain.revoke_source(&rv).unwrap();
    let replay_rv = domain.revoke_source(&rv).unwrap();
    assert_eq!(replay_rv, revoked);
    assert_eq!(revoked.source.state, STATE_REVOKED);
    let mut rv_diff = rv.clone();
    rv_diff.expected_revision = 2;
    assert!(matches!(
        domain.revoke_source(&rv_diff),
        Err(Failure::Conflict(_))
    ));
    // 撤回后重放选择请求按当前读权拒绝，不泄露旧结果。
    assert!(matches!(
        domain.select_reference(&req),
        Err(Failure::Revoked)
    ));
}

#[test]
fn version_observations_update_isolate_late_and_keep_reference() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    assert_eq!(ref_view.reference.version_id, reg.version.id);

    let obs2 = VersionObservation {
        version_id: "version-2".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 2,
        observed_at: "2026-12-25T00:01:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: Some("obj-1".into()),
    };
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &obs2)
            .unwrap(),
        ObserveVerdict::Updated
    );
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &obs2)
            .unwrap(),
        ObserveVerdict::Duplicate
    );
    let mut conflict = obs2.clone();
    conflict.content_id = "E".into();
    conflict.content = Some("另一版".into());
    assert!(matches!(
        domain.observe_material_version(&reg.material.id, &conflict),
        Err(Failure::Conflict(_))
    ));
    let mut resync = obs2.clone();
    resync.seq = 4;
    resync.version_id = "version-4".into();
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &resync)
            .unwrap(),
        ObserveVerdict::Resync
    );
    // 新版本生效，旧引用保留原版本、原选区，预览提示 stale 需重定位。
    let stale = domain
        .preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        })
        .unwrap();
    match stale {
        PreviewOutcome::Stale(notice) => {
            assert_eq!(notice.reference.version_id, reg.version.id);
            assert_eq!(notice.reference.start, Some(1));
            assert_eq!(notice.reference.end, Some(3));
            assert_eq!(notice.current_version_id.as_deref(), Some("version-2"));
            assert!(!notice.relocate);
        }
        other => panic!("unexpected preview {other:?}"),
    }
    // 旧版本正文仍在，不悄悄重写引用；迟到旧序号归原版登记不前移指针。
    let old_row = fetch_version_row_for_test(&db, &reg.version.id);
    assert_eq!(old_row.content.as_deref(), Some("甲😀乙"));
    let current: Option<String> = db
        .query_row(
            "SELECT version_id FROM files_materials WHERE id=?1",
            [&reg.material.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(current.as_deref(), Some("version-2"));

    // 新材料的当前序号为 2，再观测序号 1 属于迟到历史，不前移指针。
    let mut late_snap = snapshot("sel-late", "obj-late", "L2", Some("初始"));
    late_snap.seq = 2;
    let late_reg = register_one(&db, "reg-late", late_snap);
    let late_obs = VersionObservation {
        version_id: "version-late-1".into(),
        content_id: "L1".into(),
        kind: KIND_TEXT.into(),
        content: Some("旧版".into()),
        seq: 1,
        observed_at: "2026-12-24T23:00:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    assert_eq!(
        domain
            .observe_material_version(&late_reg.material.id, &late_obs)
            .unwrap(),
        ObserveVerdict::Historical
    );
    let still: Option<String> = db
        .query_row(
            "SELECT version_id FROM files_materials WHERE id=?1",
            [&late_reg.material.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(still.as_deref(), Some(late_reg.version.id.as_str()));
}

fn fetch_version_row_for_test(db: &Connection, id: &str) -> VersionRow {
    fetch_version_row(db, id).unwrap().unwrap()
}

#[test]
fn browse_diff_and_missing_after_content_cleared() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲乙丙")),
    );
    let obs = VersionObservation {
        version_id: "version-2".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 2,
        observed_at: "2026-12-25T00:02:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    domain
        .observe_material_version(&reg.material.id, &obs)
        .unwrap();
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: Some(reg.material.id.clone()),
            version_ids: Some(vec![reg.version.id.clone(), "version-2".into()]),
        })
        .unwrap();
    let diff = view.diff.expect("two retained versions must diff");
    assert_eq!(diff.from_version_id, reg.version.id);
    assert_eq!(diff.to_version_id, "version-2");
    assert!(!diff.equal);
    assert_eq!(diff.added, 1);
    assert_eq!(diff.removed, 1);
    assert_eq!(view.materials.len(), 1);
    assert_eq!(view.materials[0].versions.len(), 2);
    // 同内容两版本差异为零。
    let same = VersionObservation {
        version_id: "version-3".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 3,
        observed_at: "2026-12-25T00:03:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    domain
        .observe_material_version(&reg.material.id, &same)
        .unwrap();
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: Some(reg.material.id.clone()),
            version_ids: Some(vec!["version-2".into(), "version-3".into()]),
        })
        .unwrap();
    let diff = view.diff.unwrap();
    assert!(diff.equal);
    assert_eq!((diff.added, diff.removed), (0, 0));
}

#[test]
fn inspect_location_scope_denial_clarify_project_and_no_implicit_grant() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    let req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    // 缺权限拒绝且外部读取零调用。
    let denied = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.inspect_location("k-denied", &req, &denied, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 过期 / 撤回按语义区分且零外调。
    denied.set(ScopeVerdict::Expired);
    assert!(matches!(
        domain.inspect_location("k-exp", &req, &denied, Some(&source_mock), None),
        Err(Failure::Expired)
    ));
    denied.set(ScopeVerdict::Revoked);
    assert!(matches!(
        domain.inspect_location("k-rev", &req, &denied, Some(&source_mock), None),
        Err(Failure::Revoked)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 越界候选（`..`、绝对路径）在调用外部端口前拒绝。
    let scope = TestScope::granted("host-1", "root-1", None);
    for candidate in ["../escape", "/etc/passwd", "a/../../b"] {
        let mut bad = req.clone();
        bad.candidate_id = candidate.into();
        assert!(matches!(
            domain.inspect_location(
                &format!("k-bad-{candidate}"),
                &bad,
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Denied)
        ));
    }
    assert_eq!(source_mock.inspect_calls(), 0);
    // 来源修订不符先于外调拒绝。
    let mut stale_req = req.clone();
    stale_req.source_revision = 5;
    assert!(matches!(
        domain.inspect_location("k-stale", &stale_req, &scope, Some(&source_mock), None),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 项目关联事实：未关联拒绝，已关联写入项目修订，未知拒绝。
    let mut project_req = req.clone();
    project_req.project_id = Some("proj-a".into());
    let mut projects = HashMap::new();
    projects.insert("proj-a".into(), ProjectVerdict::Linked { revision: 4 });
    projects.insert("proj-no".into(), ProjectVerdict::NotLinked);
    let project_port = ProjectMock(projects);
    let mut unlinked = project_req.clone();
    unlinked.project_id = Some("proj-no".into());
    assert!(matches!(
        domain.inspect_location(
            "k-unlinked",
            &unlinked,
            &scope,
            Some(&source_mock),
            Some(&project_port)
        ),
        Err(Failure::Range(_))
    ));
    let mut missing_proj = project_req.clone();
    missing_proj.project_id = Some("proj-unknown".into());
    assert!(matches!(
        domain.inspect_location(
            "k-unknown-proj",
            &missing_proj,
            &scope,
            Some(&source_mock),
            Some(&project_port)
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);

    // 明确授权 scope 后成功，记录项目修订与位置修订。
    match domain
        .inspect_location(
            "k-ok",
            &project_req,
            &scope,
            Some(&source_mock),
            Some(&project_port),
        )
        .unwrap()
    {
        LocationOutcome::Verified(location) => {
            assert_eq!(location.project_id.as_deref(), Some("proj-a"));
            assert_eq!(location.project_revision, Some(4));
            assert_eq!(location.source_revision, 1);
            assert_eq!(location.revision, 1);
            assert_eq!(source_mock.inspect_calls(), 1);
        }
        other => panic!("unexpected {other:?}"),
    }
    // 绑定/打开位置不授予目录权限：同一路径用拒绝 scope 读仍拒绝且零外调。
    let read_source = SourceMock::new();
    let read_ref = select_whole_text(&db, &reg.material.id, &reg.version.id);
    let deny_scope = DenyAllScope;
    let location_id: String = db
        .query_row("SELECT id FROM files_locations LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let before_read = read_source.read_calls();
    assert!(matches!(
        domain.read_material(
            "k-read-deny",
            &ReadMaterial {
                location_id,
                location_revision: 1,
                reference_id: read_ref.reference.id,
                expected_revision: 1,
            },
            &deny_scope,
            Some(&read_source),
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(read_source.read_calls(), before_read);

    // clarify / unavailable 结果。
    source_mock.set_inspect(InspectReply::Candidates(vec![Candidate {
        candidate_id: "dir-2".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: "dir-2".into(),
        detail: "同名目录".into(),
    }]));
    match domain
        .inspect_location("k-clarify", &req, &scope, Some(&source_mock), None)
        .unwrap()
    {
        LocationOutcome::Clarify(candidates) => {
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].candidate_id, "dir-2");
        }
        other => panic!("unexpected {other:?}"),
    }
    source_mock.set_inspect(InspectReply::Unavailable);
    assert!(matches!(
        domain
            .inspect_location("k-unavail", &req, &scope, Some(&source_mock), None)
            .unwrap(),
        LocationOutcome::Unavailable(_)
    ));
    // 端口缺席为 unsupported，零外部调用。
    assert!(matches!(
        domain.inspect_location("k-no-port", &req, &scope, None, None),
        Err(Failure::Unsupported(_))
    ));
}

#[test]
fn inspect_location_containment_link_escape_and_f3_dedup() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    // 同级前缀但不同目录必须拒绝（/work/root2 不在 /work/root 内）。
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root2/sub")));
    assert!(matches!(
        domain.inspect_location("k-prefix", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    assert_eq!(count_locations(&db), 0);
    // 规范化路径含 .. 拒绝。
    let mut normalizing = dir_fact("dir-1", "/work/root/a/../b");
    normalizing.resolved_path = "/work/root/../escape".into();
    source_mock.set_inspect(InspectReply::Resolved(normalizing));
    assert!(matches!(
        domain.inspect_location("k-dots", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    // 符号链接逃逸由主机事实带回后拒绝，不登记位置。
    let mut escaped = dir_fact("dir-1", "/work/root/sub");
    escaped.link_escaped = true;
    source_mock.set_inspect(InspectReply::Resolved(escaped));
    let calls_before = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-link", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), calls_before + 1);
    assert_eq!(count_locations(&db), 0);

    // F3 去重：同一标识同参重放返回已登记拒绝，零新外调；异参 conflict。
    let cached_calls = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-link", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), cached_calls);
    let mut different = req.clone();
    different.scope_id = "scope-2".into();
    assert!(matches!(
        domain.inspect_location("k-link", &different, &scope, Some(&source_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(source_mock.inspect_calls(), cached_calls);

    // 已登记但未完成（模拟崩溃）的记录重放为 Unknown，且不再外调。
    let frozen = serde_json::to_value(&req).unwrap().to_string();
    db.execute(
        "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
         VALUES('k-crash','local','acct-local','InspectLocation',?,NULL,1,?)",
        rusqlite::params![&frozen, &reg.source.id],
    )
    .unwrap();
    let before_crash = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-crash", &req, &scope, Some(&source_mock), None),
        Err(Failure::Unknown)
    ));
    assert_eq!(source_mock.inspect_calls(), before_crash);
    // external=0 表示登记但尚未外调，允许重新外调并完成（不误判 Unknown）。
    db.execute(
        "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
         VALUES('k-unsent','local','acct-local','InspectLocation',?,NULL,0,?)",
        rusqlite::params![&frozen, &reg.source.id],
    )
    .unwrap();
    let before_unsent = source_mock.inspect_calls();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact(
        "dir-1",
        "/work/root/unsent",
    )));
    assert!(matches!(
        domain.inspect_location("k-unsent", &req, &scope, Some(&source_mock), None),
        Ok(LocationOutcome::Verified(_))
    ));
    assert_eq!(source_mock.inspect_calls(), before_unsent + 1);
    let unsent_external: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-unsent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unsent_external, 1);
    // 成功核实后的同参重放也零外调。
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    let first = domain
        .inspect_location("k-ok", &req, &scope, Some(&source_mock), None)
        .unwrap();
    let calls_after_ok = source_mock.inspect_calls();
    let replay = domain
        .inspect_location("k-ok", &req, &scope, Some(&source_mock), None)
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(source_mock.inspect_calls(), calls_after_ok);
    let external_flag: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-ok'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(external_flag, 1);
    let denied_flag: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-prefix'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(denied_flag, 1);
    // 拒绝发生在外部端口前时根本不登记外读。
    let rejected_scope = TestScope::granted("host-1", "root-1", None);
    rejected_scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.inspect_location("k-never", &req, &rejected_scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups WHERE request_key='k-never'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

fn count_locations(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM files_locations", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn read_material_scope_revision_replay_and_fragment() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key-1");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    // 范围拒绝 -> 零外调。
    let denied_scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied_scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-denied", &read_req, &denied_scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 位置或引用修订不符 -> 零外调。
    let mut stale_loc = read_req.clone();
    stale_loc.location_revision = 9;
    assert!(matches!(
        domain.read_material("read-stale-loc", &stale_loc, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    let mut stale_ref = read_req.clone();
    stale_ref.expected_revision = 9;
    assert!(matches!(
        domain.read_material("read-stale-ref", &stale_ref, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 成功读取仅返回受限片段与版本证据。
    match domain
        .read_material("read-ok", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => {
            assert_eq!(content.text, "😀");
            assert_eq!(content.start, Some(1));
            assert_eq!(content.end, Some(3));
            assert_eq!(content.content_id, "C");
            assert_eq!(content.version.id, reg.version.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    // 同键同参重放零新外调；异参 conflict 零外调。
    match domain
        .read_material("read-ok", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    let mut diff = read_req.clone();
    diff.location_revision = 1;
    diff.reference_id = ref_view.reference.id.clone();
    let mut diff_scope = req_with_scope(&diff);
    diff_scope.expected_revision = 2;
    assert!(matches!(
        domain.read_material("read-ok", &diff_scope, &scope, Some(&source_read)),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(source_read.read_calls(), 1);

    // 端口返回内容版本不符 -> stale 且丢弃在途内容，结果也被登记。
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "OTHER".into(),
    });
    match domain
        .read_material("read-wrong-cid", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(notice) => assert!(notice.reason.contains("版本")),
        other => panic!("unexpected {other:?}"),
    }
    // 端口返回片段长度不符 -> unavailable。
    source_read.set_read(ReadReply {
        text: "甲😀乙".into(),
        content_id: "C".into(),
    });
    assert!(matches!(
        domain.read_material("read-wrong-len", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unavailable(_))
    ));
    // 端口错误传播。
    source_read.set_read_err(Failure::Unavailable("主机离线".into()));
    assert!(matches!(
        domain.read_material("read-port-err", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unavailable(_))
    ));
}

fn req_with_scope(req: &ReadMaterial) -> ReadMaterial {
    req.clone()
}

#[test]
fn read_material_version_drift_and_revoke_between_read_and_return() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key-1");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });

    // 读取途中断言：回调里让材料换版，结果应为 stale 且不返回旧/新内容。
    let callback_db = db.clone();
    let material_id = reg.material.id.clone();
    source_read.set_on_read(Rc::new(move || {
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&callback_db, "local", &access);
        domain
            .observe_material_version(
                &material_id,
                &VersionObservation {
                    version_id: "version-drift".into(),
                    content_id: "D".into(),
                    kind: KIND_TEXT.into(),
                    content: Some("新正文".into()),
                    seq: 2,
                    observed_at: "2026-12-25T00:05:00Z".into(),
                    location_id: None,
                    repository_id: None,
                    commit_id: None,
                    relative_id: None,
                },
            )
            .unwrap();
    }));
    match domain
        .read_material("read-drift", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(notice) => {
            assert_eq!(notice.current_version_id.as_deref(), Some("version-drift"));
            assert!(!notice.relocate);
            assert_eq!(notice.reference.version_id, reg.version.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    // 换版后新请求在外部调用前直接 stale，外调零增量。
    source_read.0.borrow_mut().on_read = None;
    match domain
        .read_material("read-after-drift", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // 撤权发生在读取途中：丢弃在途内容，之后零读取、零披露，只保留原因。
    let reg2 = register_one(
        &db,
        "reg-2",
        snapshot("sel-2", "obj-2", "C2", Some("甲😀乙")),
    );
    let loc2 = inspect_plain(&db, &scope, &source_mock, &reg2.source.id, 1, "loc-key-2");
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "sel-2".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read2 = ReadMaterial {
        location_id: loc2.id.clone(),
        location_revision: 1,
        reference_id: ref2.reference.id.clone(),
        expected_revision: 1,
    };
    let source2 = SourceMock::new();
    source2.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C2".into(),
    });
    let cb_db = db.clone();
    let source_id = reg2.source.id.clone();
    source2.set_on_read(Rc::new(move || {
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&cb_db, "local", &access);
        domain
            .revoke_source(&RevokeSource {
                request_id: "revoke-during".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
    }));
    match domain
        .read_material("read2-1", &read2, &scope, Some(&source2))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source2.read_calls(), 1);
    match domain
        .read_material("read2-2", &read2, &scope, Some(&source2))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source2.read_calls(), 1);
    assert!(matches!(
        domain.preview_reference(&PreviewReference {
            reference_id: ref2.reference.id.clone(),
            destination_id: None,
        }),
        Ok(PreviewOutcome::Revoked(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "sel2-after".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Revoked)
    ));
    let disclose_port = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disclose-after".into(),
                reference_id: ref2.reference.id,
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &disclose_port
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(disclose_port.calls(), 0);
}

#[test]
fn revoke_source_clears_cache_and_lists_retained_copies() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let disclose = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "receipt-1".into(),
        }),
    );
    let out = domain
        .disclose_reference(
            &DiscloseReference {
                request_id: "disc-1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest-1".into(),
                purpose_id: "purpose-1".into(),
                run_id: Some("run-1".into()),
            },
            &disclose,
        )
        .unwrap();
    assert_eq!(out.receipt, "receipt-1");
    assert_eq!(out.disclosure_id, "disclosure-1");
    // 修订不符拒绝且不改状态。
    assert!(matches!(
        domain.revoke_source(&RevokeSource {
            request_id: "rv-bad".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 9,
        }),
        Err(Failure::Stale(_))
    ));
    let revoked = domain
        .revoke_source(&RevokeSource {
            request_id: "rv-1".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert_eq!(revoked.source.revision, 2);
    assert_eq!(revoked.source.state, STATE_REVOKED);
    assert_eq!(
        revoked.affected_references,
        vec![ref_view.reference.id.clone()]
    );
    assert_eq!(revoked.cache_cleared, 1);
    assert_eq!(revoked.retained.len(), 1);
    assert!(revoked.retained[0].contains("dest-1"));
    // 派生缓存清空，预览/浏览只保留缺失原因，不再返回正文。
    let row = fetch_version_row_for_test(&db, &reg.version.id);
    assert!(row.content.is_none());
    match domain
        .preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    let browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        })
        .unwrap();
    assert!(!browse.materials[0].retained);
    assert_eq!(browse.source.state, STATE_REVOKED);
    // 撤回后披露重放与新的披露都拒绝，且不调用交付端口。
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest-1".into(),
                purpose_id: "purpose-1".into(),
                run_id: Some("run-1".into()),
            },
            &disclose
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(disclose.calls(), 1);
    assert!(matches!(
        domain.revoke_source(&RevokeSource {
            request_id: "rv-2".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Revoked)
    ));
    let events = domain.events().unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains(&"SourceChanged"));
    let last_source_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "SourceChanged")
        .unwrap();
    assert_eq!(last_source_event.payload["state"], STATE_REVOKED);
    assert_eq!(last_source_event.payload["revision"], 2);
}

#[test]
fn disclose_approval_idempotency_unknown_and_errors() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let req = DiscloseReference {
        request_id: "disc-1".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
        destination_id: "dest-1".into(),
        purpose_id: "purpose-1".into(),
        run_id: None,
    };
    let port = DiscloseMock::new(
        DiscloseVerdict::Denied,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Denied)
    ));
    assert_eq!(port.calls(), 0);
    port.set_verdict(DiscloseVerdict::PurposeChanged);
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Range(_))
    ));
    port.set_verdict(DiscloseVerdict::Expired);
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Expired)
    ));
    assert_eq!(port.calls(), 0);
    let count_disclosures = || -> i64 {
        db.query_row("SELECT count(*) FROM files_disclosures", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count_disclosures(), 0);
    // 批准后交付一次；同请求重放零新交付；同号异参 conflict。
    port.set_verdict(DiscloseVerdict::Approved);
    port.set_reply(Ok(DiscloseReply::Delivered {
        receipt: "receipt-1".into(),
    }));
    let delivered = domain.disclose_reference(&req, &port).unwrap();
    assert_eq!(delivered.receipt, "receipt-1");
    assert_eq!(delivered.run_id, None);
    assert_eq!(port.calls(), 1);
    let replay = domain.disclose_reference(&req, &port).unwrap();
    assert_eq!(replay, delivered);
    assert_eq!(port.calls(), 1);
    let mut diff = req.clone();
    diff.destination_id = "dest-2".into();
    assert!(matches!(
        domain.disclose_reference(&diff, &port),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(port.calls(), 1);
    // 披露请求的版本漂移、引用修订不符均在外部端口前拒绝。
    let mut stale = req.clone();
    stale.request_id = "disc-stale".into();
    stale.expected_revision = 9;
    assert!(matches!(
        domain.disclose_reference(&stale, &port),
        Err(Failure::Stale(_))
    ));
    assert_eq!(port.calls(), 1);

    // 结果未知：保留原尝试，重复请求不再交付，只按原尝试核对。
    let mut unknown_req = req.clone();
    unknown_req.request_id = "disc-unknown".into();
    port.set_reply(Ok(DiscloseReply::Unknown));
    assert!(matches!(
        domain.disclose_reference(&unknown_req, &port),
        Err(Failure::Unknown)
    ));
    assert_eq!(port.calls(), 2);
    assert!(matches!(
        domain.disclose_reference(&unknown_req, &port),
        Err(Failure::Unknown)
    ));
    assert_eq!(port.calls(), 2);
    let state: String = db
        .query_row(
            "SELECT state FROM files_disclosures ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "unknown");
    // 交付途中发现撤回：记录撤回，不重试。
    let mut revoked_req = req.clone();
    revoked_req.request_id = "disc-revoked".into();
    port.set_reply(Ok(DiscloseReply::Revoked));
    assert!(matches!(
        domain.disclose_reference(&revoked_req, &port),
        Err(Failure::Revoked)
    ));
    assert_eq!(port.calls(), 3);
    // 目的、接收方为空非法。
    let mut bad = revoked_req.clone();
    bad.request_id = "disc-bad".into();
    bad.purpose_id = "  ".into();
    assert!(matches!(
        domain.disclose_reference(&bad, &port),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(port.calls(), 3);
}

#[test]
fn git_optional_degradation_inspect_read_and_branch_move() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    assert_eq!(location.repository_id.as_deref(), Some("repo-1"));
    assert_eq!(location.worktree_id.as_deref(), Some("wt-1"));

    // Git 端口缺席：普通目录仍可用，但依赖检出的动作明确 unsupported 且零外调。
    let inspect_git_req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git("git-no-port", &inspect_git_req, &scope, None, None),
        Err(Failure::Unsupported(_))
    ));
    // 端口在场但 scope 拒绝：零外调。
    let denied = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied.set(ScopeVerdict::Denied);
    let git_mock = GitMock::new();
    let mut first_obs = git_observation("sha-d", "sha-d", "tree-d");
    first_obs.unknown = vec!["lock".to_string()];
    git_mock.set_observation(first_obs);
    assert!(matches!(
        domain.inspect_git(
            "git-denied",
            &inspect_git_req,
            &denied,
            Some(&git_mock),
            None
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(git_mock.calls(), 0);

    // 观察一次：核实的仓库、工作树、分支、提交、分路径差异与未知项。
    let outcome = domain
        .inspect_git("git-1", &inspect_git_req, &scope, Some(&git_mock), None)
        .unwrap();
    let view = match outcome {
        InspectOutcome::Observed(view) => view,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(git_mock.calls(), 1);
    assert_eq!(view.repository.revision, 2);
    assert_eq!(view.worktree.revision, 2);
    assert_eq!(view.worktree.content_id, "tree-d");
    assert_eq!(view.staged, vec!["staged.txt".to_string()]);
    assert_eq!(view.unstaged, vec!["unstaged.txt".to_string()]);
    assert_eq!(view.untracked, vec!["new.txt".to_string()]);
    assert_eq!(view.unknown, vec!["lock".to_string()]);
    let design_branch = view.branches.iter().find(|b| b.name == "design").unwrap();
    assert_eq!(design_branch.revision, 2);
    assert!(view.commits.iter().any(|c| c.object_id == "sha-d"));
    // 同标识同参重放零新外调；异参 conflict 零外调。
    let replay = domain
        .inspect_git("git-1", &inspect_git_req, &scope, Some(&git_mock), None)
        .unwrap();
    assert_eq!(replay, InspectOutcome::Observed(view.clone()));
    assert_eq!(git_mock.calls(), 1);
    let mut diff = inspect_git_req.clone();
    diff.scope_id = "scope-2".into();
    assert!(matches!(
        domain.inspect_git("git-1", &diff, &scope, Some(&git_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(git_mock.calls(), 1);

    // ReadGit 只读本地事实，不启动扫描或伪造。
    let git_view = domain
        .read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: Some("wt-1".into()),
        })
        .unwrap();
    assert_eq!(git_view.repository.id, "repo-1");
    assert_eq!(git_view.worktrees.len(), 1);
    assert_eq!(git_view.unknown, vec!["lock".to_string()]);
    assert_eq!(
        git_view.head.as_ref().map(|c| c.object_id.as_str()),
        Some("sha-d")
    );
    assert_eq!(git_view.branches.len(), 2);
    assert_eq!(git_mock.calls(), 1);
    assert!(matches!(
        domain.read_git(&ReadGit {
            repository_id: "repo-missing".into(),
            worktree_id: None,
        }),
        Err(Failure::Missing(_))
    ));

    // 分支移动：分支须换修订，提交按对象标识，HEAD 更新；旧版本不冒充新版本。
    let mut moved = git_observation("sha-e", "sha-e", "tree-e");
    moved.commits.push(CommitFact {
        object_id: "sha-e".into(),
    });
    git_mock.set_observation(moved);
    let mut moved_req = inspect_git_req.clone();
    moved_req.compare_ids = Some(vec!["sha-e".into(), "sha-m".into()]);
    let view2 = match domain
        .inspect_git("git-2", &moved_req, &scope, Some(&git_mock), None)
        .unwrap()
    {
        InspectOutcome::Observed(view) => view,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(view2.repository.revision, 3);
    assert_eq!(view2.worktree.revision, 3);
    assert_eq!(view2.worktree.content_id, "tree-e");
    let design2 = view2.branches.iter().find(|b| b.name == "design").unwrap();
    assert_eq!(design2.revision, 3);
    let git_view2 = domain
        .read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: None,
        })
        .unwrap();
    assert_eq!(git_view2.repository.revision, 3);
    assert_eq!(
        git_view2.head.as_ref().map(|c| c.object_id.as_str()),
        Some("sha-e")
    );
    // 把浮动分支名当比较版本应被拒绝（不是不可变提交对象）。
    let mut branch_name_compare = inspect_git_req.clone();
    branch_name_compare.compare_ids = Some(vec!["design".into()]);
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    assert!(matches!(
        domain.inspect_git(
            "git-branch-compare",
            &branch_name_compare,
            &scope,
            Some(&git_mock),
            None
        ),
        Err(Failure::Missing(_))
    ));
    // 超过两个比较版本非法。
    let mut too_many = inspect_git_req.clone();
    too_many.compare_ids = Some(vec!["a".into(), "b".into(), "c".into()]);
    assert!(matches!(
        domain.inspect_git("git-too-many", &too_many, &scope, Some(&git_mock), None),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn inspect_git_run_reconcile_and_optional_plain_location() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let run = RunMock::new();
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: Some("run-9".into()),
    };
    // 原 Run 核对只走 reconcile，不再发第二次 Git 查询。
    let git_mock = GitMock::new();
    run.set_reconcile(Ok(RunReply::Unknown { run_id: None }));
    match domain
        .inspect_git("run-key-1", &req, &scope, Some(&git_mock), Some(&run))
        .unwrap()
    {
        InspectOutcome::Run(state) => {
            assert_eq!(state.run_id, "run-9");
            assert_eq!(state.state, "unknown");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.reconciles(), 1);
    assert_eq!(git_mock.calls(), 0);
    // 核对读权失效时零查询。
    let revoked = TestScope::granted("host-1", "root-1", Some("dir-1"));
    revoked.set(ScopeVerdict::Revoked);
    assert!(matches!(
        domain.inspect_git(
            "run-key-denied",
            &req,
            &revoked,
            Some(&git_mock),
            Some(&run)
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
    // 再次核对：状态推进到 verified，同键重放零新查询。
    let mut req2 = req.clone();
    req2.run_id = Some("run-10".into());
    run.set_reconcile(Ok(RunReply::Dispatched {
        run_id: "run-10".into(),
        receipt: Some("rcpt-10".into()),
    }));
    match domain
        .inspect_git("run-key-2", &req2, &scope, Some(&git_mock), Some(&run))
        .unwrap()
    {
        InspectOutcome::Run(state) => {
            assert_eq!(state.run_id, "run-10");
            assert_eq!(state.state, "verified");
            assert_eq!(state.receipt.as_deref(), Some("rcpt-10"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.reconciles(), 2);
    let replay = domain
        .inspect_git("run-key-2", &req2, &scope, Some(&git_mock), Some(&run))
        .unwrap();
    assert!(matches!(replay, InspectOutcome::Run(_)));
    assert_eq!(run.reconciles(), 2);

    // 普通目录位置（无检出）调用 InspectGit 明确 unsupported，零外调。
    let reg = register_one(
        &db,
        "reg-plain",
        snapshot("sel-plain", "obj-plain", "P", Some("正文")),
    );
    let plain_scope = TestScope::granted("host-1", "root-1", None);
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact(
        "dir-plain",
        "/work/root/plain",
    )));
    let plain_loc = match domain
        .inspect_location(
            "plain-key",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-plain".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &plain_scope,
            Some(&source_mock),
            None,
        )
        .unwrap()
    {
        LocationOutcome::Verified(location) => location,
        other => panic!("unexpected {other:?}"),
    };
    let plain_req = InspectGit {
        location_id: plain_loc.id,
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git(
            "plain-git",
            &plain_req,
            &plain_scope,
            Some(&git_mock),
            Some(&run)
        ),
        Err(Failure::Unsupported(_))
    ));
    assert_eq!(git_mock.calls(), 0);
    assert_eq!(run.reconciles(), 2);
    // 端口报告不可用时明确降级，不伪造 Git 信息。
    let git_err = GitMock::new();
    git_err.set_err(Failure::Unavailable("git 不可用".into()));
    let req_git = InspectGit {
        location_id: location.id,
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git("git-unavailable", &req_git, &scope, Some(&git_err), None),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(git_err.calls(), 1);
    // 工作树未单独核实时位置不能凭空绑定（不伪造修订）。
    // （由 setup_git 提供主机事实后才可绑定；这里用缺件事实验证拒绝。）
    let bad_source = SourceMock::new();
    let mut fact = dir_fact("dir-9", "/work/root/sub9");
    fact.repository_id = Some("repo-1".into());
    fact.worktree_id = Some("wt-unknown".into());
    bad_source.set_inspect(InspectReply::Resolved(fact));
    let reg9 = register_one(&db, "reg-9", snapshot("sel-9", "obj-9", "Z", Some("正文")));
    let broad_scope = TestScope::granted("host-1", "root-1", None);
    assert!(matches!(
        domain.inspect_location(
            "loc-no-wt",
            &InspectLocation {
                source_id: reg9.source.id,
                source_revision: 1,
                candidate_id: "dir-9".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &broad_scope,
            Some(&bad_source),
            None,
        ),
        Err(Failure::Unavailable(_))
    ));
}

fn preview(domain: &MaterialsDomain, req: PreviewGit) -> GitPlan {
    domain.preview_git(&req).unwrap()
}

#[test]
fn preview_git_risks_and_frozen_plan() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    let git_req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git("seed-git", &git_req, &scope, Some(&git_mock), None)
        .unwrap();
    let repo_rev: i64 = db
        .query_row(
            "SELECT revision FROM files_repositories WHERE id='repo-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    // remove 干净主树产出无风险计划，绑定仓库修订、范围、过期时间。
    let plan = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert_eq!(plan.operation, "remove");
    assert_eq!(plan.repository_id, "repo-1");
    assert_eq!(plan.repository_revision, repo_rev);
    assert_eq!(plan.worktree_id.as_deref(), Some("wt-1"));
    assert_eq!(plan.worktree_revision, Some(2));
    assert!(plan.risks.is_empty());
    assert_eq!(plan.scope_id, "scope-1");
    assert!(!plan.expires_at.is_empty());
    assert_eq!(plan.revision, 1);
    // 重复预览产生新依据，旧确认不可沿用。
    let plan_again = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert_ne!(plan_again.id, plan.id);

    // create：新分支/新槽位干净；占用路径/分支分别留风险。
    let create_clean = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("new-branch".into()),
            remote_id: None,
        },
    );
    assert!(create_clean.risks.is_empty());
    assert!(create_clean.worktree_id.is_none());
    let create_occupied = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "dir-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("design".into()),
            remote_id: None,
        },
    );
    assert_eq!(
        create_occupied.risks,
        vec!["occupied_branch".to_string(), "occupied_path".to_string()]
    );
    // 提示会随计划冻结。执行端必须原序返回，不能申请批准或派发。
    let run = RunMock::new();
    assert_eq!(
        domain.submit_git(
            &SubmitGit {
                request_id: "sub-occupied-both".into(),
                plan_id: create_occupied.id,
                expected_revision: create_occupied.revision,
                approval_id: "app-occupied-both".into(),
            },
            &run,
        ),
        Ok(SubmitOutcome::Blocked {
            reasons: create_occupied.risks
        })
    );
    assert_eq!(run.call_counts(), (0, 0, 0));
    assert_eq!(git_mock.calls(), 1);
    // 缺基准提交或分支参数拒绝；未知操作拒绝。
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot2".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-missing".into()),
            branch_id: Some("b2".into()),
            remote_id: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot2".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "forcePush".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Invalid(_))
    ));

    // switch / commit / pull / push 冻结工作树修订并携带风险。
    let switch_plan = preview(
        &domain,
        PreviewGit {
            operation: "switch".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("main".into()),
            remote_id: None,
        },
    );
    assert_eq!(switch_plan.worktree_revision, Some(2));
    assert!(switch_plan.branch_id.is_some());
    assert_eq!(switch_plan.scope_id, "scope-1");
    let commit_plan = preview(
        &domain,
        PreviewGit {
            operation: "commit".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: None,
            remote_id: None,
        },
    );
    let expected_commit_id: String = db
        .query_row(
            "SELECT id FROM files_commits WHERE repository_id='repo-1' AND object_id='sha-d'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        commit_plan.base_id.as_deref(),
        Some(expected_commit_id.as_str())
    );
    assert!(commit_plan.worktree_revision.is_some());
    let pull_plan = preview(
        &domain,
        PreviewGit {
            operation: "pull".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: Some("remote-1".into()),
        },
    );
    assert_eq!(pull_plan.remote_id.as_deref(), Some("remote-1"));
    let push_plan = preview(
        &domain,
        PreviewGit {
            operation: "push".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: Some("remote-1".into()),
        },
    );
    assert_eq!(push_plan.remote_id.as_deref(), Some("remote-1"));
    let fetch_plan = preview(
        &domain,
        PreviewGit {
            operation: "fetch".into(),
            repository_id: "repo-1".into(),
            target_id: "remote-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: Some("remote-1".into()),
        },
    );
    assert!(fetch_plan.risks.is_empty());
    // deleteBranch：使用中 + 合并依据未知都阻止。
    let delete_plan = preview(
        &domain,
        PreviewGit {
            operation: "deleteBranch".into(),
            repository_id: "repo-1".into(),
            target_id: "branch".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: None,
        },
    );
    assert!(delete_plan.risks.contains(&"branch_in_use".to_string()));
    assert!(delete_plan.risks.contains(&"merge_unverified".to_string()));
    // 主树 / 非 work 管理方 / 缺创建证据都进入 remove 风险。
    let mut primary = git_observation("sha-d", "sha-d", "tree-d");
    primary.worktree.primary = true;
    primary.worktree.manager = "harness".into();
    git_mock.set_observation(primary);
    let mut req = git_req.clone();
    req.compare_ids = None;
    let view = domain
        .inspect_git("seed-risky", &req, &scope, Some(&git_mock), None)
        .unwrap();
    let _: InspectOutcome = view;
    let risky = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert!(risky.risks.contains(&"main".to_string()));
    assert!(risky.risks.contains(&"manager:harness".to_string()));
    // 非管理方禁止接管，也无隐式清理。
    let submit = domain.submit_git(
        &SubmitGit {
            request_id: "sub-risky".into(),
            plan_id: risky.id.clone(),
            expected_revision: 1,
            approval_id: "app-1".into(),
        },
        &RunMock::new(),
    );
    match submit {
        Ok(SubmitOutcome::Blocked { reasons }) => {
            assert!(reasons.contains(&"main".to_string()));
            assert!(reasons.contains(&"manager:harness".to_string()));
        }
        other => panic!("unexpected {other:?}"),
    }
    let _ = repo_rev;
    let _ = plan_again;
}

#[test]
fn submit_git_approval_expiry_block_replay_and_unknown() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git(
            "seed-git",
            &InspectGit {
                location_id: location.id.clone(),
                location_revision: 1,
                scope_id: "scope-1".into(),
                compare_ids: None,
                run_id: None,
            },
            &scope,
            Some(&git_mock),
            None,
        )
        .unwrap();
    let make_plan = || {
        preview(
            &domain,
            PreviewGit {
                operation: "remove".into(),
                repository_id: "repo-1".into(),
                target_id: "wt-1".into(),
                scope_id: "scope-1".into(),
                base_id: None,
                branch_id: None,
                remote_id: None,
            },
        )
    };
    let plan = make_plan();
    let submit_req = SubmitGit {
        request_id: "sub-1".into(),
        plan_id: plan.id.clone(),
        expected_revision: 1,
        approval_id: "app-1".into(),
    };
    let run = RunMock::new();
    // 批准不通过 / 未批准：零派发，不消耗请求号。
    run.set_verdict(ApprovalVerdict::Denied);
    assert!(matches!(
        domain.submit_git(&submit_req, &run),
        Err(Failure::Denied)
    ));
    assert_eq!(run.submits(), 0);
    run.set_verdict(ApprovalVerdict::NeedsApproval);
    assert_eq!(
        domain.submit_git(&submit_req, &run).unwrap(),
        SubmitOutcome::NeedsApproval
    );
    assert_eq!(run.submits(), 0);
    run.set_verdict(ApprovalVerdict::Expired);
    assert!(matches!(
        domain.submit_git(&submit_req, &run),
        Err(Failure::Expired)
    ));
    assert_eq!(run.submits(), 0);
    // 计划修订不符 / 过期 / 不存在均在派发前拒绝。
    run.set_verdict(ApprovalVerdict::Approved);
    let mut stale = submit_req.clone();
    stale.expected_revision = 9;
    assert!(matches!(
        domain.submit_git(&stale, &run),
        Err(Failure::Stale(_))
    ));
    let mut missing = submit_req.clone();
    missing.plan_id = "plan-missing".into();
    assert!(matches!(
        domain.submit_git(&missing, &run),
        Err(Failure::Missing(_))
    ));
    let expired_plan = make_plan();
    db.execute(
        "UPDATE files_plans SET expires_at='2000-01-01T00:00:00Z' WHERE id=?1",
        [&expired_plan.id],
    )
    .unwrap();
    assert!(matches!(
        domain.submit_git(
            &SubmitGit {
                request_id: "sub-expired".into(),
                plan_id: expired_plan.id.clone(),
                expected_revision: 1,
                approval_id: "app-exp".into(),
            },
            &run
        ),
        Err(Failure::Expired)
    ));
    assert_eq!(run.submits(), 0);

    // 批准并派发一次；同请求同参重放零新派发；同号异参 conflict。
    run.set_submit(Ok(RunReply::Dispatched {
        run_id: "run-1".into(),
        receipt: Some("rcpt-1".into()),
    }));
    let outcome = domain.submit_git(&submit_req, &run).unwrap();
    match &outcome {
        SubmitOutcome::Dispatched {
            run_id,
            receipt,
            plan_id,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(receipt.as_deref(), Some("rcpt-1"));
            assert_eq!(plan_id, &plan.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
    let replay = domain.submit_git(&submit_req, &run).unwrap();
    assert_eq!(replay, outcome);
    assert_eq!(run.submits(), 1);
    let mut other_input = submit_req.clone();
    other_input.approval_id = "app-2".into();
    assert!(matches!(
        domain.submit_git(&other_input, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 1);
    // 派发成功关联 GitObserved 事件。
    let events = domain.events().unwrap();
    let git_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "GitObserved" && e.payload["runId"] == "run-1")
        .unwrap();
    assert_eq!(git_event.object_id, "repo-1");

    // 结果未知：保留原尝试，仅允许按原 Run 核对，不换号重试。
    let plan2 = make_plan();
    let req2 = SubmitGit {
        request_id: "sub-unknown".into(),
        plan_id: plan2.id.clone(),
        expected_revision: 1,
        approval_id: "app-2".into(),
    };
    run.set_submit(Ok(RunReply::Unknown {
        run_id: Some("run-u".into()),
    }));
    let unknown = domain.submit_git(&req2, &run).unwrap();
    assert_eq!(
        unknown,
        SubmitOutcome::Unknown {
            run_id: Some("run-u".into())
        }
    );
    assert_eq!(run.submits(), 2);
    assert_eq!(domain.submit_git(&req2, &run).unwrap(), unknown);
    assert_eq!(run.submits(), 2);
    // 同计划换新 requestId 不得重试，提示已有未结尝试。
    let retry = SubmitGit {
        request_id: "sub-unknown-2".into(),
        plan_id: plan2.id.clone(),
        expected_revision: 1,
        approval_id: "app-2".into(),
    };
    assert!(matches!(
        domain.submit_git(&retry, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 2);
    // B4：已派发计划/批准换新 requestId 也不得二次派发。
    let retry_dispatched = SubmitGit {
        request_id: "sub-retry-dispatched".into(),
        plan_id: plan.id.clone(),
        expected_revision: 1,
        approval_id: "app-3".into(),
    };
    assert!(matches!(
        domain.submit_git(&retry_dispatched, &run),
        Err(Failure::Conflict(_))
    ));
    let reuse_approval = SubmitGit {
        request_id: "sub-reuse-approval".into(),
        plan_id: make_plan().id,
        expected_revision: 1,
        approval_id: "app-1".into(),
    };
    assert!(matches!(
        domain.submit_git(&reuse_approval, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 2);
    // 执行域明确拒绝视为未发出，释放请求号且零重试。
    let plan3 = make_plan();
    let req3 = SubmitGit {
        request_id: "sub-rej".into(),
        plan_id: plan3.id.clone(),
        expected_revision: 1,
        approval_id: "app-3".into(),
    };
    run.set_submit(Ok(RunReply::Rejected("缺口".into())));
    assert!(matches!(
        domain.submit_git(&req3, &run),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(run.submits(), 3);
}

#[test]
fn atomic_rejections_leave_zero_partial_writes() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let baseline: (i64, i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_versions),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    // 同号异内容冲突必须整笔回滚，不新建版本或材料。
    let obs_conflict = VersionObservation {
        version_id: "v-conflict".into(),
        content_id: "C2".into(),
        kind: KIND_TEXT.into(),
        content: Some("冲突内容".into()),
        seq: 1,
        observed_at: "2026-12-25T01:00:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    assert!(matches!(
        domain.observe_material_version(&reg.material.id, &obs_conflict),
        Err(Failure::Conflict(_))
    ));
    let after: (i64, i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_versions),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(after, baseline);
    assert!(fetch_version_row_for_test(&db, &reg.version.id)
        .content
        .is_some());
    // 拒绝的选择/移除不产生引用或事件。
    let refs_before: i64 = db
        .query_row("SELECT count(*) FROM files_references", [], |r| r.get(0))
        .unwrap();
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "atomic-bad".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(2),
        }),
        Err(Failure::Range(_))
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_references", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        refs_before
    );
    // 无权限的披露、未批准的披露均零记录零调用。
    let port = DiscloseMock::new(
        DiscloseVerdict::Denied,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    let reg2 = register_one(&db, "reg-2", snapshot("sel-2", "obj-2", "D", Some("正文")));
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "sel-2".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        })
        .unwrap();
    let count_disclosures = || -> i64 {
        db.query_row("SELECT count(*) FROM files_disclosures", [], |r| r.get(0))
            .unwrap()
    };
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-deny".into(),
                reference_id: ref2.reference.id,
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &port
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(port.calls(), 0);
    assert_eq!(count_disclosures(), 0);
}

#[test]
fn events_are_minimal_and_ordered() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let _ = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key");
    domain
        .remove_reference(&RemoveReference {
            request_id: "rm-1".into(),
            reference_id: ref_view.reference.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    let events = domain.events().unwrap();
    assert!(events.len() >= 5);
    let mut last_seq = 0;
    for event in &events {
        assert!(event.seq > last_seq);
        last_seq = event.seq;
        assert_eq!(
            event.payload["eventId"].as_str(),
            Some(event.event_id.as_str())
        );
        assert!(event.payload["at"].is_string());
        let encoded = event.payload.to_string();
        assert!(!encoded.contains("甲😀乙"));
        assert!(!encoded.contains("/work/root"));
    }
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    for expected in [
        "SourceChanged",
        "MaterialVersionObserved",
        "ReferenceChanged",
        "LocationChanged",
    ] {
        assert!(kinds.contains(&expected), "missing {expected}");
    }
    assert_eq!(events[0].kind, "SourceChanged");
}

#[test]
fn f3_lookup_and_facts_persist_across_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "work-materials-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("core.sqlite");
    let (source_id, frozen_key) = {
        let db = Connection::open(&path).unwrap();
        init(&db).unwrap();
        let out = register_one(
            &db,
            "reg-1",
            snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
        );
        let access = TestAccess::allow_all();
        let _domain = MaterialsDomain::with_access(&db, "local", &access);
        let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
        let mock = SourceMock::new();
        let location = inspect_plain(&db, &scope, &mock, &out.source.id, 1, "persist-key");
        assert_eq!(location.revision, 1);
        (out.source.id, "persist-key".to_string())
    };
    let db = Connection::open(&path).unwrap();
    init(&db).unwrap();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    // 重开后同标识同参直接返回已登记位置，不再调用外部端口。
    let fresh_mock = SourceMock::new();
    let req = InspectLocation {
        source_id: source_id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    match domain
        .inspect_location(&frozen_key, &req, &scope, Some(&fresh_mock), None)
        .unwrap()
    {
        LocationOutcome::Verified(location) => {
            assert_eq!(location.id, "location-1");
            assert_eq!(location.revision, 1);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(fresh_mock.inspect_calls(), 0);
    let events = domain.events().unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "SourceChanged" && e.object_id == source_id));
    drop(db);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn observe_source_state_transitions_and_revocation_boundary() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let unavailable = domain
        .observe_source_state(&reg.source.id, 1, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(unavailable.state, STATE_UNAVAILABLE);
    assert_eq!(unavailable.revision, 2);
    // 重复同态观测零副作用。
    let same = domain
        .observe_source_state(&reg.source.id, 2, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(same, unavailable);
    // 旧修订观测拒绝。
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 1, STATE_AVAILABLE),
        Err(Failure::Stale(_))
    ));
    let available = domain
        .observe_source_state(&reg.source.id, 2, STATE_AVAILABLE)
        .unwrap();
    assert_eq!(available.state, STATE_AVAILABLE);
    assert_eq!(available.revision, 3);
    // 不可用来源不能选择引用。
    domain
        .observe_source_state(&reg.source.id, 3, STATE_UNAVAILABLE)
        .unwrap();
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "sel-unavail".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Unavailable(_))
    ));
    domain
        .observe_source_state(&reg.source.id, 4, STATE_AVAILABLE)
        .unwrap();
    // 撤回后可信观测不可复活来源。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 5,
        })
        .unwrap();
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 6, STATE_AVAILABLE),
        Err(Failure::Revoked)
    ));
    // 非法状态名拒绝。
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 1, "weird"),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn submit_create_and_blocked_preview_flow() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git(
            "seed-git",
            &InspectGit {
                location_id: location.id.clone(),
                location_revision: 1,
                scope_id: "scope-1".into(),
                compare_ids: None,
                run_id: None,
            },
            &scope,
            Some(&git_mock),
            None,
        )
        .unwrap();
    let create = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("new-branch".into()),
            remote_id: None,
        },
    );
    let run = RunMock::new();
    run.set_submit(Ok(RunReply::Dispatched {
        run_id: "run-create".into(),
        receipt: None,
    }));
    let req = SubmitGit {
        request_id: "sub-create".into(),
        plan_id: create.id.clone(),
        expected_revision: 1,
        approval_id: "app-create".into(),
    };
    match domain.submit_git(&req, &run).unwrap() {
        SubmitOutcome::Dispatched {
            run_id, receipt, ..
        } => {
            assert_eq!(run_id, "run-create");
            assert!(receipt.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
    // 已占用槽位预览含风险，提交阻止且零派发。
    let occupied = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "dir-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("new-branch-2".into()),
            remote_id: None,
        },
    );
    assert_eq!(occupied.risks, vec!["occupied_path".to_string()]);
    match domain
        .submit_git(
            &SubmitGit {
                request_id: "sub-occupied".into(),
                plan_id: occupied.id,
                expected_revision: 1,
                approval_id: "app-create".into(),
            },
            &run,
        )
        .unwrap()
    {
        SubmitOutcome::Blocked { reasons } => {
            assert_eq!(reasons, vec!["occupied_path".to_string()]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
}

#[test]
fn b1_external_read_replay_rechecks_permissions_state_and_scope() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-b1",
        snapshot("sel-b1", "obj-b1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-b1");
    assert_eq!(source_mock.inspect_calls(), 1);
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-b1-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // B1：范围拒绝后同键重放不得返回旧正文，零新外调；权限恢复后按
    // 已登记结果回放（零外调），行为显式记录。
    scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 1);
    scope.set(ScopeVerdict::Granted { revision: 1 });
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // B3：权限端口失效后同键重放拒绝且不返回旧内容。
    access.set_verdict(AccessVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    access.clear_verdict();

    // B1：引用移除后同键重放拒绝旧 Content；移除重放本身在撤权后也拒绝。
    let rm = RemoveReference {
        request_id: "rm-b1".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    domain.remove_reference(&rm).unwrap();
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_read.read_calls(), 1);

    // B2/B6：撤回后同键 ReadMaterial/InspectLocation/RemoveReference 重放拒绝，
    // 台账旧结果被清除且不再返回位置/正文。
    let revoked = domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(!revoked.pending_cleanup.iter().any(|_| true));
    assert!(revoked.cache_cleared >= 2);
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    assert!(matches!(
        domain.remove_reference(&rm),
        Err(Failure::Revoked)
    ));
    assert!(matches!(
        domain.inspect_location(
            "loc-b1",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    let lingering: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE source_id=?1 AND result IS NOT NULL",
            [&reg.source.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(lingering, 0);
    let any_old_payload: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%甲😀乙%' OR result LIKE '%/work/root%'
                OR result LIKE '%😀%' OR result LIKE '%location-%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(any_old_payload, 0);

    // M3：读取途中范围失效丢弃在途内容，并缓存拒绝；后续零外调。
    let reg4 = register_one(
        &db,
        "reg-b1-m3",
        snapshot("sel-b1-m3", "obj-b1-m3", "C4", Some("甲😀乙")),
    );
    let loc4 = inspect_plain(&db, &scope, &source_mock, &reg4.source.id, 1, "loc-b1-m3");
    let ref4 = domain
        .select_reference(&SelectReference {
            request_id: "sel-b1-m3".into(),
            material_id: reg4.material.id.clone(),
            version_id: reg4.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read4 = ReadMaterial {
        location_id: loc4.id.clone(),
        location_revision: 1,
        reference_id: ref4.reference.id.clone(),
        expected_revision: 1,
    };
    let source4 = SourceMock::new();
    source4.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C4".into(),
    });
    let scope4 = scope.clone();
    source4.set_on_read(Rc::new(move || scope4.set(ScopeVerdict::Denied)));
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Denied)
    ));
    assert_eq!(source4.read_calls(), 1);
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Denied)
    ));
    assert_eq!(source4.read_calls(), 1);
    scope.set(ScopeVerdict::Granted { revision: 1 });
    // 在途失效结果不写台账：恢复后旧键为已外调未回写（Unknown），零外调、不泄露内容。
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Unknown)
    ));
    assert_eq!(source4.read_calls(), 1);
    let m3_result: Option<String> = db
        .query_row(
            "SELECT result FROM files_lookups WHERE request_key='read-b1-m3'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(m3_result.is_none());

    // M7：RegisterMaterial 同号重放在撤权后拒绝，不返回旧登记。
    let reg5 = register_one(
        &db,
        "reg-b1-m7",
        snapshot("sel-b1-m7", "obj-b1-m7", "C5", Some("正文")),
    );
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1-m7".into(),
            source_id: reg5.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    let selections = Selections::new(vec![snapshot("sel-b1-m7", "obj-b1-m7", "C5", Some("正文"))]);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "reg-b1-m7".into(),
                selection_id: "sel-b1-m7".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Revoked)
    ));
}

#[test]
fn b1_inspect_git_replay_rechecks_state_and_revoke_clears_lookups() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    let first = domain
        .inspect_git("git-b1", &req, &scope, Some(&git_mock), None)
        .unwrap();
    assert!(matches!(first, InspectOutcome::Observed(_)));
    assert_eq!(git_mock.calls(), 1);
    // 同一观察无变化：不升仓库修订、不发事件；同键重放零外调。
    let events_before = count_events(&db);
    let same = domain
        .inspect_git("git-b1b", &req, &scope, Some(&git_mock), None)
        .unwrap();
    match (&first, &same) {
        (InspectOutcome::Observed(a), InspectOutcome::Observed(b)) => {
            assert_eq!(a.repository.revision, b.repository.revision);
            assert_eq!(a.worktree.revision, b.worktree.revision);
        }
        _ => panic!("unexpected"),
    }
    assert_eq!(git_mock.calls(), 2);
    assert_eq!(count_events(&db), events_before);
    let replay = domain
        .inspect_git("git-b1", &req, &scope, Some(&git_mock), None)
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(git_mock.calls(), 2);
    // 事件最小信封：不包含 null runId 键。
    let events = domain.events().unwrap();
    let git_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "GitObserved")
        .unwrap();
    let payload = git_event.payload.as_object().unwrap();
    assert!(!payload.contains_key("runId"));
    assert!(payload.contains_key("worktreeId"));

    // 撤权后同键 InspectGit 拒绝且零外调；ReadGit/PreviewGit 也停止。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1-git".into(),
            source_id: source_id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(matches!(
        domain.inspect_git("git-b1", &req, &scope, Some(&git_mock), None),
        Err(Failure::Revoked)
    ));
    assert_eq!(git_mock.calls(), 2);
    assert!(matches!(
        domain.read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: Some("wt-1".into()),
        }),
        Err(Failure::Revoked)
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Revoked)
    ));
    let lookups: Vec<Option<String>> = {
        let mut stmt = db
            .prepare("SELECT result FROM files_lookups WHERE source_id=?1")
            .unwrap();
        let rows = stmt
            .query_map([&source_id], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    };
    assert!(lookups.iter().all(|row| row.is_none()));
    let leaked: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%staged.txt%' OR result LIKE '%design%'
                OR result LIKE '%wt-1%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(leaked, 0);
}

#[test]
fn b3_cross_subject_and_account_isolation() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-b3",
        snapshot("sel-b3", "obj-b3", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-b3");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-b3-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    domain
        .read_material("read-b3", &read_req, &scope, Some(&source_read))
        .unwrap();
    assert_eq!(source_read.read_calls(), 1);

    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    let counts = |db: &Connection| -> (i64, i64, i64, i64) {
        db.query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_references),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    let before = counts(&db);

    // 跨主体同 requestId 冲突，不返回他人结果，也不写新事实。
    let selections = Selections::new(vec![snapshot("sel-b3", "obj-b3", "C", Some("甲😀乙"))]);
    assert!(matches!(
        user2.register_material(
            &RegisterMaterial {
                request_id: "reg-b3".into(),
                selection_id: "sel-b3".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.register_material(
            &RegisterMaterial {
                request_id: "u2-reg".into(),
                selection_id: "sel-b3".into(),
                source_id: Some(reg.source.id.clone()),
                expected_revision: Some(1),
            },
            &selections
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.select_reference(&SelectReference {
            request_id: "sel-b3-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.select_reference(&SelectReference {
            request_id: "u2-sel".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.read_material("read-b3", &read_req, &scope, Some(&source_read)),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.read_material("u2-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 1);
    assert!(matches!(
        user2.inspect_location(
            "loc-b3",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.inspect_location(
            "u2-loc",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    // 移除与披露：跨主体拒绝；同号冲突。
    assert!(matches!(
        user2.remove_reference(&RemoveReference {
            request_id: "u2-rm".into(),
            reference_id: ref_view.reference.id.clone(),
            expected_revision: 1,
        }),
        Err(Failure::Denied)
    ));
    let disclose_port = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "rcpt-b3".into(),
        }),
    );
    let disclose_req = DiscloseReference {
        request_id: "disc-b3".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
        destination_id: "dest-b3".into(),
        purpose_id: "purpose-b3".into(),
        run_id: None,
    };
    domain
        .disclose_reference(&disclose_req, &disclose_port)
        .unwrap();
    assert_eq!(disclose_port.calls(), 1);
    assert!(matches!(
        user2.disclose_reference(&disclose_req, &disclose_port),
        Err(Failure::Conflict(_))
    ));
    let mut u2_disclose = disclose_req.clone();
    u2_disclose.request_id = "u2-disc".into();
    assert!(matches!(
        user2.disclose_reference(&u2_disclose, &disclose_port),
        Err(Failure::Denied)
    ));
    assert_eq!(disclose_port.calls(), 1);
    // 同一 actor 换账户身份（profile/account）时同号冲突。
    let other_account = TestAccess::allow_all();
    other_account.set_account("acct-other");
    let same_actor_other_account = MaterialsDomain::with_access(&db, "local", &other_account);
    assert!(matches!(
        same_actor_other_account.register_material(
            &RegisterMaterial {
                request_id: "reg-b3".into(),
                selection_id: "sel-b3".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(counts(&db), before);

    // 撤回来源：跨主体同号冲突、换号无权拒绝。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b3".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(matches!(
        user2.revoke_source(&RevokeSource {
            request_id: "rv-b3".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        }),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.revoke_source(&RevokeSource {
            request_id: "u2-rv".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Denied)
    ));
}

#[test]
fn b3_cross_subject_git_actions_denied() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    domain
        .inspect_git("git-b3", &req, &scope, Some(&git_mock), None)
        .unwrap();
    let plan = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    assert!(matches!(
        user2.inspect_git("git-b3", &req, &scope, Some(&git_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.inspect_git("u2-git", &req, &scope, Some(&git_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(git_mock.calls(), 1);
    assert!(matches!(
        user2.read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.preview_git(&PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Denied)
    ));
    let run = RunMock::new();
    assert!(matches!(
        user2.submit_git(
            &SubmitGit {
                request_id: "u2-sub".into(),
                plan_id: plan.id,
                expected_revision: 1,
                approval_id: "u2-app".into(),
            },
            &run
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(run.submits(), 0);
}

#[test]
fn b5_browse_rejects_cross_source_versions() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg1 = register_one(
        &db,
        "reg-b5-1",
        snapshot("sel-b5-1", "obj-b5-1", "C1", Some("甲乙")),
    );
    let mut s2 = snapshot("sel-b5-2", "obj-b5-2", "C2", Some("丙丁"));
    s2.origin_id = "origin-2".into();
    s2.root_id = "root-2".into();
    s2.account_id = "account-2".into();
    let reg2 = register_one(&db, "reg-b5-2", s2);
    assert_ne!(reg1.source.id, reg2.source.id);
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: reg1.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![reg1.version.id.clone(), reg2.version.id.clone()]),
        }),
        Err(Failure::Denied)
    ));
    // 同来源正确 diff 仍可用。
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg1.source.id,
            material_id: Some(reg1.material.id),
            version_ids: Some(vec![reg1.version.id]),
        })
        .unwrap();
    assert!(view.diff.is_none());
}

#[test]
fn b2_revoke_clears_lookups_lists_unknown_and_survives_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "work-materials-r2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("core.sqlite");
    let source_id;
    let location_id;
    {
        let db = Connection::open(&path).unwrap();
        init(&db).unwrap();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "reg-b2",
            snapshot("sel-b2", "obj-b2", "C2", Some("甲😀乙")),
        );
        source_id = reg.source.id.clone();
        location_id = inspect_plain(
            &db,
            &TestScope::granted("host-1", "root-1", Some("dir-1")),
            &SourceMock::new(),
            &source_id,
            1,
            "loc-b2",
        )
        .id;
        let _ = location_id;
        let ref_view = domain
            .select_reference(&SelectReference {
                request_id: "sel-b2".into(),
                material_id: reg.material.id.clone(),
                version_id: reg.version.id.clone(),
                expected_revision: 1,
                start: None,
                end: None,
            })
            .unwrap();
        // 披露结果未知：进入 retained 待处理说明。
        let unknown_port = DiscloseMock::new(DiscloseVerdict::Approved, Ok(DiscloseReply::Unknown));
        assert!(matches!(
            domain.disclose_reference(
                &DiscloseReference {
                    request_id: "disc-b2-unknown".into(),
                    reference_id: ref_view.reference.id.clone(),
                    expected_revision: 1,
                    destination_id: "dest-unknown".into(),
                    purpose_id: "purpose-b2".into(),
                    run_id: None,
                },
                &unknown_port
            ),
            Err(Failure::Unknown)
        ));
        db.execute(
            "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
             VALUES('legacy-empty','local','acct-local','ReadMaterial','legacy','\"legacy-old\"',1,'')",
            [],
        )
        .unwrap();
        let revoked = domain
            .revoke_source(&RevokeSource {
                request_id: "rv-b2".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
        assert!(revoked.retained.iter().any(|r| r.contains("dest-unknown")));
        let legacy: Option<String> = db
            .query_row(
                "SELECT result FROM files_lookups WHERE request_key='legacy-empty'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(legacy.is_none());
        assert!(revoked.pending_cleanup.is_empty());
        let source_lookups: i64 = db
            .query_row(
                "SELECT count(*) FROM files_lookups WHERE source_id=?1 AND result IS NOT NULL",
                [&source_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(source_lookups, 0);
    }
    let db = Connection::open(&path).unwrap();
    init(&db).unwrap();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let fresh = SourceMock::new();
    assert!(matches!(
        domain.inspect_location(
            "loc-b2",
            &InspectLocation {
                source_id: source_id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&fresh),
            None
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(fresh.inspect_calls(), 0);
    let leaked: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%😀%' OR result LIKE '%/work/root%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(leaked, 0);
    drop(db);
    std::fs::remove_dir_all(&dir).ok();
}

struct DefaultDisclose {
    calls: Cell<usize>,
}
impl DisclosePort for DefaultDisclose {
    fn deliver(&self, _req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.calls.set(self.calls.get() + 1);
        Ok(DiscloseReply::Delivered {
            receipt: "default".into(),
        })
    }
}

struct DefaultRun {
    submits: Cell<usize>,
}
impl GitRunPort for DefaultRun {
    fn submit(
        &self,
        _actor: &str,
        _plan: &GitPlan,
        _approval_id: &str,
        _request_id: &str,
    ) -> PortResult<RunReply> {
        self.submits.set(self.submits.get() + 1);
        Ok(RunReply::Dispatched {
            run_id: "default".into(),
            receipt: None,
        })
    }
    fn reconcile(&self, _actor: &str, _run_id: &str) -> PortResult<RunReply> {
        Ok(RunReply::Unknown { run_id: None })
    }
}

#[test]
fn m1_m2_default_authorizers_and_access_deny_all() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-m12",
        snapshot("sel-m12", "obj-m12", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-m12".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    // M1：DisclosePort 默认 authorize 拒绝，零交还。
    let default_disclose = DefaultDisclose {
        calls: Cell::new(0),
    };
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-m1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &default_disclose
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(default_disclose.calls.get(), 0);
    // 未显式注入 AccessPort 的默认拒绝：所有动作拒绝且零写入。
    let deny_domain = MaterialsDomain::new(&db);
    assert!(matches!(
        deny_domain.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        deny_domain.select_reference(&SelectReference {
            request_id: "sel-deny".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    let refs_after: i64 = db
        .query_row("SELECT count(*) FROM files_references", [], |r| r.get(0))
        .unwrap();
    assert_eq!(refs_after, 1);
    drop(domain);
    drop(deny_domain);

    // M2：GitRunPort 默认 authorize 返回 NeedsApproval，零派发。
    let db2 = open_db();
    let access2 = TestAccess::allow_all();
    let domain2 = MaterialsDomain::with_access(&db2, "local", &access2);
    let (scope, _source_mock, _source_id, location) = setup_git(&db2);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain2
        .inspect_git(
            "seed-m2",
            &InspectGit {
                location_id: location.id,
                location_revision: 1,
                scope_id: "scope-1".into(),
                compare_ids: None,
                run_id: None,
            },
            &scope,
            Some(&git_mock),
            None,
        )
        .unwrap();
    let plan = preview(
        &domain2,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    let default_run = DefaultRun {
        submits: Cell::new(0),
    };
    assert_eq!(
        domain2
            .submit_git(
                &SubmitGit {
                    request_id: "sub-m2".into(),
                    plan_id: plan.id,
                    expected_revision: 1,
                    approval_id: "app-m2".into(),
                },
                &default_run
            )
            .unwrap(),
        SubmitOutcome::NeedsApproval
    );
    assert_eq!(default_run.submits.get(), 0);
    let runs: i64 = db2
        .query_row("SELECT count(*) FROM files_runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(runs, 0);
}

fn lookup_result(db: &Connection, key: &str) -> Option<String> {
    db.query_row(
        "SELECT result FROM files_lookups WHERE request_key=?1",
        [key],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn r1_r4_inspect_location_inflight_revoke_access_account_unavailable() {
    // R1：在途撤回来源后 InspectLocation 拒绝、不写位置、不复活台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r1-reg",
            unique_snapshot("r1-sel", "r1-obj", "C", Some("正文"), "r1"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r1"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-r1", "/work/root/sub")));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let source_id = reg.source.id.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.revoke_source(&RevokeSource {
                request_id: "r1-rv".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
        }));
        assert!(matches!(
            domain.inspect_location(
                "r1-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r1".into(),
                    scope_id: "scope-1".into(),
                    project_id: None,
                    harness_id: None,
                },
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Revoked)
        ));
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r1-key").is_none());
    }
    // R4：在途 AccessPort 失权拒绝且零位置写入。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r4-reg",
            unique_snapshot("r4-sel", "r4-obj", "C", Some("正文"), "r4"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r4"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-r4", "/work/root/sub")));
        let cb_access = access.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            cb_access.set_verdict(AccessVerdict::Denied);
        }));
        assert!(matches!(
            domain.inspect_location(
                "r4-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r4".into(),
                    scope_id: "scope-1".into(),
                    project_id: None,
                    harness_id: None,
                },
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Denied)
        ));
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r4-key").is_none());
    }
    // 在途账户切换拒绝且不写位置/台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r4a-reg",
            unique_snapshot("r4a-sel", "r4a-obj", "C", Some("正文"), "r4a"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r4a"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact(
            "dir-r4a",
            "/work/root/sub",
        )));
        let cb_access = access.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            cb_access.set_account("acct-other");
        }));
        assert!(matches!(
            domain.inspect_location(
                "r4a-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r4a".into(),
                    scope_id: "scope-1".into(),
                    project_id: None,
                    harness_id: None,
                },
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Denied)
        ));
        access.clear_account();
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r4a-key").is_none());
    }
    // 在途来源变为 unavailable：拒绝、不写位置/台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r1u-reg",
            unique_snapshot("r1u-sel", "r1u-obj", "C", Some("正文"), "r1u"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r1u"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact(
            "dir-r1u",
            "/work/root/sub",
        )));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let source_id = reg.source.id.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.observe_source_state(&source_id, 1, STATE_UNAVAILABLE)
                .unwrap();
        }));
        assert!(matches!(
            domain.inspect_location(
                "r1u-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r1u".into(),
                    scope_id: "scope-1".into(),
                    project_id: None,
                    harness_id: None,
                },
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Unavailable(_))
        ));
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r1u-key").is_none());
    }
}

#[test]
fn r2_inspect_git_inflight_revoke_account_and_unavailable() {
    // R2：在途撤回拒绝，不升修订、不发事件、不写 Git 路径台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let sid = source_id.clone();
        git_mock.set_on_observe(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.revoke_source(&RevokeSource {
                request_id: "r2-rv".into(),
                source_id: sid.clone(),
                expected_revision: 1,
            })
            .unwrap();
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2-key",
                &InspectGit {
                    location_id: location.id.clone(),
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Revoked)
        ));
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let wt_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_worktrees WHERE id='wt-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((repo_rev, wt_rev), (1, 1));
        let git_events: i64 = db
            .query_row(
                "SELECT count(*) FROM files_events WHERE kind='GitObserved'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(git_events, 0);
        assert!(lookup_result(&db, "r2-key").is_none());
    }
    // 在途账户切换拒绝，不升修订不发事件。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, _source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_access = access.clone();
        git_mock.set_on_observe(Rc::new(move || {
            cb_access.set_account("acct-other");
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2a-key",
                &InspectGit {
                    location_id: location.id.clone(),
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Denied)
        ));
        access.clear_account();
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repo_rev, 1);
        assert!(lookup_result(&db, "r2a-key").is_none());
        // 恢复后旧键为已外调未回写 Unknown，零新外调。
        assert!(matches!(
            domain.inspect_git(
                "r2a-key",
                &InspectGit {
                    location_id: location.id,
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Unknown)
        ));
        assert_eq!(git_mock.calls(), 1);
    }
    // 在途来源 unavailable 拒绝，不升修订不发事件。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let sid = source_id.clone();
        git_mock.set_on_observe(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.observe_source_state(&sid, 1, STATE_UNAVAILABLE).unwrap();
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2u-key",
                &InspectGit {
                    location_id: location.id,
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Unavailable(_))
        ));
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repo_rev, 1);
        assert!(lookup_result(&db, "r2u-key").is_none());
    }
}

#[test]
fn r3_inspect_git_reconcile_inflight_revoke_no_lookup_write() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, source_id, location) = setup_git(&db);
    let run = RunMock::new();
    run.set_reconcile(Ok(RunReply::Dispatched {
        run_id: "run-r3".into(),
        receipt: Some("rcpt-r3".into()),
    }));
    let cb_db = db.clone();
    let cb_access = access.clone();
    let sid = source_id.clone();
    run.set_on_reconcile(Rc::new(move || {
        let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
        d.revoke_source(&RevokeSource {
            request_id: "r3-rv".into(),
            source_id: sid.clone(),
            expected_revision: 1,
        })
        .unwrap();
    }));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: Some("run-r3".into()),
    };
    assert!(matches!(
        domain.inspect_git("r3-key", &req, &scope, None, Some(&run)),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
    assert!(lookup_result(&db, "r3-key").is_none());
    // 重放拒绝且不再次核对原尝试。
    assert!(matches!(
        domain.inspect_git("r3-key", &req, &scope, None, Some(&run)),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
}

#[test]
fn r5_unavailable_rejects_entry_replay_inflight_and_available_transition() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "r5-reg",
        unique_snapshot("r5-sel", "r5-obj", "C", Some("甲😀乙"), "r5"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let source_mock0 = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock0, &reg.source.id, 1, "r5-loc");
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    source_mock.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "r5-sel-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    match domain
        .read_material("r5-read", &read_req, &scope, Some(&source_mock))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_mock.read_calls(), 1);
    domain
        .observe_source_state(&reg.source.id, 1, STATE_UNAVAILABLE)
        .unwrap();
    assert!(lookup_result(&db, "r5-read").is_none());
    assert!(lookup_result(&db, "r5-loc").is_none());
    assert!(matches!(
        domain.read_material("r5-read", &read_req, &scope, Some(&source_mock)),
        Err(Failure::Unavailable(_))
    ));
    assert!(matches!(
        domain.inspect_location(
            "r5-loc",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source_mock.read_calls(), 1);
    assert_eq!(source_mock.inspect_calls(), 0);
    // 恢复 available 后旧键为已外调未回写 Unknown，零外调且不返回旧正文/位置；新键可读。
    domain
        .observe_source_state(&reg.source.id, 2, STATE_AVAILABLE)
        .unwrap();
    assert!(matches!(
        domain.read_material("r5-read", &read_req, &scope, Some(&source_mock)),
        Err(Failure::Unknown)
    ));
    assert!(matches!(
        domain.inspect_location(
            "r5-loc",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_mock.read_calls(), 1);
    assert_eq!(source_mock.inspect_calls(), 0);
    match domain
        .read_material("r5-read-new", &read_req, &scope, Some(&source_mock))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_mock.read_calls(), 2);

    // 在途变为 unavailable：ReadMaterial 拒绝、丢弃在途内容、不写台账。
    let reg2 = register_one(
        &db,
        "r5i-reg",
        unique_snapshot("r5i-sel", "r5i-obj", "Ci", Some("甲😀乙"), "r5i"),
    );
    let loc2 = inspect_plain(
        &db,
        &scope,
        &SourceMock::new(),
        &reg2.source.id,
        1,
        "r5i-loc",
    );
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "r5i-sel-ref".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read2 = ReadMaterial {
        location_id: loc2.id,
        location_revision: 1,
        reference_id: ref2.reference.id,
        expected_revision: 1,
    };
    let source2 = SourceMock::new();
    source2.set_read(ReadReply {
        text: "😀".into(),
        content_id: "Ci".into(),
    });
    let cb_db = db.clone();
    let cb_access = access.clone();
    let sid = reg2.source.id.clone();
    source2.set_on_read(Rc::new(move || {
        let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
        d.observe_source_state(&sid, 1, STATE_UNAVAILABLE).unwrap();
    }));
    assert!(matches!(
        domain.read_material("r5i-read", &read2, &scope, Some(&source2)),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source2.read_calls(), 1);
    assert!(lookup_result(&db, "r5i-read").is_none());
    assert!(matches!(
        domain.read_material("r5i-read", &read2, &scope, Some(&source2)),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source2.read_calls(), 1);
}

#[test]
fn r6_auth_before_peek_fetch_and_existence_oracle() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "r6-reg",
        unique_snapshot("r6-sel", "r6-obj", "C", Some("甲😀乙"), "r6"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let location = inspect_plain(&db, &scope, &SourceMock::new(), &reg.source.id, 1, "r6-loc");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "r6-used".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let deny = DenyAllAccess;
    let unauthorized = MaterialsDomain::with_access(&db, "intruder", &deny);
    let source_read = SourceMock::new();
    let existing_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let missing_req = ReadMaterial {
        reference_id: "reference-does-not-exist".into(),
        ..existing_req.clone()
    };
    assert!(matches!(
        unauthorized.read_material(
            "r6-read-existing",
            &existing_req,
            &scope,
            Some(&source_read)
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.read_material("r6-read-missing", &missing_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 无权者不能凭同号/新号区分台账存在性：均 Denied 而非 Conflict。
    assert!(matches!(
        unauthorized.select_reference(&SelectReference {
            request_id: "r6-used".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.select_reference(&SelectReference {
            request_id: "r6-fresh".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    let inspect_req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    assert!(matches!(
        unauthorized.inspect_location(
            "r6-loc",
            &inspect_req,
            &scope,
            Some(&SourceMock::new()),
            None
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.inspect_location(
            "r6-loc-fresh",
            &inspect_req,
            &scope,
            Some(&SourceMock::new()),
            None
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        unauthorized.browse_materials(&BrowseMaterials {
            source_id: "source-missing".into(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));
}

#[test]
fn m1_m2_m11_cross_subject_browse_preview_and_inflight_account_switch() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "m1m2-reg",
        unique_snapshot("m1m2-sel", "m1m2-obj", "C", Some("甲😀乙"), "m1m2"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "m1m2-loc");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "m1m2-sel-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    // M1：BrowseMaterials 来源所有者复核，跨主体拒绝且不泄露材料/版本。
    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    assert!(matches!(
        user2.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![reg.version.id.clone()]),
        }),
        Err(Failure::Denied)
    ));
    // M2：PreviewReference 所有者复核，跨主体拒绝不返回片段。
    assert!(matches!(
        user2.preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        }),
        Err(Failure::Denied)
    ));
    // M11：ReadMaterial 在途账户切换拒绝并丢弃在途内容，不写台账。
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    let cb_access = access.clone();
    source_read.set_on_read(Rc::new(move || {
        cb_access.set_account("acct-other");
    }));
    assert!(matches!(
        domain.read_material("m11-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    access.clear_account();
    source_read.clear_on_read();
    assert_eq!(source_read.read_calls(), 1);
    assert!(lookup_result(&db, "m11-read").is_none());
    // 恢复后旧键为已外调未回写 Unknown，零新外调。
    assert!(matches!(
        domain.read_material("m11-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unknown)
    ));
    assert_eq!(source_read.read_calls(), 1);
    // 新键在账户恢复后可正常读取（仅返回片段）。
    match domain
        .read_material("m11-read-new", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 2);
}
