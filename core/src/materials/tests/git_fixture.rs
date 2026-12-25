//! Git 端口替身记录真实收到的 Run 标识，独立于预设的回执。
use super::fixtures::{SourceMock, TestScope};
use super::{dir_fact, register_one, snapshot, TestAccess};
use crate::materials::{
    ApprovalVerdict, BranchFact, CommitFact, Failure, GitObservation, GitObserveRequest,
    GitReadPort, GitRunPort, InspectReply, LocationOutcome, MaterialsDomain, PortResult, RunReply,
    WorktreeFact,
};
use handoff::api::files::{GitPlan, InspectLocation, PreviewGit, WorkLocation};
use rusqlite::Connection;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone)]
struct GitState {
    observation: Option<PortResult<GitObservation>>,
    calls: usize,
    on_observe: Option<Rc<dyn Fn()>>,
}
#[derive(Clone)]
pub(super) struct GitMock(Rc<RefCell<GitState>>);
impl GitMock {
    pub(super) fn new() -> Self {
        Self(Rc::new(RefCell::new(GitState {
            observation: None,
            calls: 0,
            on_observe: None,
        })))
    }
    pub(super) fn set_observation(&self, observation: GitObservation) {
        self.0.borrow_mut().observation = Some(Ok(observation));
    }
    pub(super) fn set_err(&self, failure: Failure) {
        self.0.borrow_mut().observation = Some(Err(failure));
    }
    pub(super) fn set_on_observe(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_observe = Some(cb);
    }
    pub(super) fn calls(&self) -> usize {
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
    reconciled: Vec<String>,
    on_reconcile: Option<Rc<dyn Fn()>>,
}
#[derive(Clone)]
pub(super) struct RunMock(Rc<RefCell<RunState>>);
impl RunMock {
    pub(super) fn new() -> Self {
        Self(Rc::new(RefCell::new(RunState {
            verdict: ApprovalVerdict::Approved,
            submit: Ok(RunReply::Dispatched {
                run_id: "run-1".into(),
                receipt: Some("rcpt-1".into()),
            }),
            reconcile: Ok(RunReply::Unknown { run_id: None }),
            approvals: 0,
            submits: 0,
            reconciled: Vec::new(),
            on_reconcile: None,
        })))
    }
    pub(super) fn set_verdict(&self, verdict: ApprovalVerdict) {
        self.0.borrow_mut().verdict = verdict;
    }
    pub(super) fn set_submit(&self, reply: PortResult<RunReply>) {
        self.0.borrow_mut().submit = reply;
    }
    pub(super) fn set_reconcile(&self, reply: PortResult<RunReply>) {
        self.0.borrow_mut().reconcile = reply;
    }
    pub(super) fn set_on_reconcile(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_reconcile = Some(cb);
    }
    pub(super) fn call_counts(&self) -> (usize, usize, usize) {
        let state = self.0.borrow();
        (state.approvals, state.submits, state.reconciled.len())
    }
    pub(super) fn submits(&self) -> usize {
        self.0.borrow().submits
    }
    pub(super) fn reconciles(&self) -> usize {
        self.0.borrow().reconciled.len()
    }
    pub(super) fn reconciled_ids(&self) -> Vec<String> {
        self.0.borrow().reconciled.clone()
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
    fn reconcile(&self, _actor: &str, run_id: &str) -> PortResult<RunReply> {
        let (reply, cb) = {
            let mut state = self.0.borrow_mut();
            state.reconciled.push(run_id.to_owned());
            (state.reconcile.clone(), state.on_reconcile.clone())
        };
        if let Some(cb) = cb {
            cb();
        }
        reply
    }
}

pub(super) fn worktree_fact() -> WorktreeFact {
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

pub(super) fn git_observation(head: &str, design_tip: &str, content: &str) -> GitObservation {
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

pub(super) fn setup_git(db: &Connection) -> (TestScope, SourceMock, String, WorkLocation) {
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

pub(super) fn preview(domain: &MaterialsDomain, req: PreviewGit) -> GitPlan {
    domain.preview_git(&req).unwrap()
}
