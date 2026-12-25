use crate::materials::{
    DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, Failure, InspectReply,
    InspectRequest, PortResult, ProjectFactPort, ProjectVerdict, ReadReply, ReadRequest,
    ScopeAccessPort, ScopeQuery, ScopeVerdict, SourceReadPort,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct DiscloseMock {
    verdict: RefCell<DiscloseVerdict>,
    reply: RefCell<PortResult<DiscloseReply>>,
    calls: Cell<usize>,
}
impl DiscloseMock {
    pub(super) fn new(verdict: DiscloseVerdict, reply: PortResult<DiscloseReply>) -> Self {
        Self {
            verdict: RefCell::new(verdict),
            reply: RefCell::new(reply),
            calls: Cell::new(0),
        }
    }
    pub(super) fn set_verdict(&self, verdict: DiscloseVerdict) {
        *self.verdict.borrow_mut() = verdict;
    }
    pub(super) fn set_reply(&self, reply: PortResult<DiscloseReply>) {
        *self.reply.borrow_mut() = reply;
    }
    pub(super) fn calls(&self) -> usize {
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

#[derive(Clone)]
struct ScopeInner {
    verdict: ScopeVerdict,
    host_id: String,
    root_id: String,
    allowed_dir: Option<String>,
    checks: usize,
}
#[derive(Clone)]
pub(super) struct TestScope(Rc<RefCell<ScopeInner>>);
impl TestScope {
    pub(super) fn granted(host: &str, root: &str, dir: Option<&str>) -> Self {
        Self(Rc::new(RefCell::new(ScopeInner {
            verdict: ScopeVerdict::Granted { revision: 1 },
            host_id: host.to_string(),
            root_id: root.to_string(),
            allowed_dir: dir.map(str::to_string),
            checks: 0,
        })))
    }
    pub(super) fn set(&self, verdict: ScopeVerdict) {
        self.0.borrow_mut().verdict = verdict;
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

pub(super) struct ProjectMock(pub(super) HashMap<String, ProjectVerdict>);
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
pub(super) struct SourceMock(Rc<RefCell<SourceState>>);
impl SourceMock {
    pub(super) fn new() -> Self {
        Self(Rc::new(RefCell::new(SourceState {
            inspect: None,
            read: None,
            inspect_calls: 0,
            read_calls: 0,
            on_inspect: None,
            on_read: None,
        })))
    }
    pub(super) fn set_inspect(&self, reply: InspectReply) {
        self.0.borrow_mut().inspect = Some(Ok(reply));
    }
    pub(super) fn set_inspect_err(&self, failure: Failure) {
        self.0.borrow_mut().inspect = Some(Err(failure));
    }
    pub(super) fn set_read(&self, reply: ReadReply) {
        self.0.borrow_mut().read = Some(Ok(reply));
    }
    pub(super) fn set_read_err(&self, failure: Failure) {
        self.0.borrow_mut().read = Some(Err(failure));
    }
    pub(super) fn set_on_read(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_read = Some(cb);
    }
    pub(super) fn set_on_inspect(&self, cb: Rc<dyn Fn()>) {
        self.0.borrow_mut().on_inspect = Some(cb);
    }
    pub(super) fn clear_on_read(&self) {
        self.0.borrow_mut().on_read = None;
    }
    pub(super) fn inspect_calls(&self) -> usize {
        self.0.borrow().inspect_calls
    }
    pub(super) fn read_calls(&self) -> usize {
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
