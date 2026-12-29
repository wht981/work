//! S02 uses only the trusted Core's local API and synthetic client evidence.
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use handoff::api::{code, ApiError};
use records::harness::{
    AvailabilitySignal, CatalogPage, CatalogRequest, ClientObservation, HarnessPort,
    InspectRequest, ModelObservation, ModelSelection, NativeObservation, ReadGrantInput,
    ScopeFacts, SessionChoice, SessionPreview, SubscribeRequest, MODE_FORK, MODE_NEW, MODE_RESUME,
};
use records::Core;
use rusqlite::{Connection, OpenFlags};
use std::{cell::Cell, path::Path, path::PathBuf, rc::Rc, sync::Arc};

const NOW: &str = "2026-12-29T01:00:00Z";
const UNTIL: &str = "2026-12-29T01:00:01.250Z";
const LATER: &str = "2026-12-30T00:00:00Z";
const CLIENT: &str = "/fixture/bin/session-client";

#[derive(Clone, Default)]
struct Calls(Rc<Cell<usize>>);

impl Calls {
    fn record(&self) {
        self.0.set(self.0.get() + 1);
    }
}

impl handoff::Pool for Calls {
    fn acquire(&mut self, _: handoff::Config) -> Option<handoff::Lease> {
        self.record();
        None
    }
    fn release(&mut self, _: &handoff::Lease) {
        self.record();
    }
    fn take_exit(&mut self) -> Option<handoff::Exit> {
        self.record();
        None
    }
}

impl handoff::Connection for Calls {
    fn send(&mut self, _: &handoff::Lease, _: &handoff::Request) -> Option<String> {
        self.record();
        None
    }
    fn lookup(&mut self, _: &handoff::Request) -> Option<String> {
        self.record();
        None
    }
}

#[derive(Default)]
struct Catalog(usize);

impl HarnessPort for Catalog {
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage> {
        self.0 += 1;
        Some(CatalogPage {
            scope_key: request.scope_key.clone(),
            generation: request.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["m7".into()],
            actions: ["new", "resume", "fork", "send", "inspect"]
                .map(String::from)
                .into(),
            evidence_id: "observed".into(),
            observed_at: NOW.into(),
            expires_at: LATER.into(),
        })
    }

    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("preview must not read native history")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected release")
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Fixture {
    core: Core<Calls, Calls>,
    observer: Connection,
    catalog: Catalog,
    pool: Calls,
    wire: Calls,
    _dir: TempDir,
}

fn grant(id: &str) -> ReadGrantInput {
    ReadGrantInput {
        id: id.into(),
        source_id: "vendor".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        expires_at: LATER.into(),
    }
}

impl Fixture {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("work-s02-{label}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let dir = TempDir(path);
        let db = dir.0.join("preview.sqlite");
        let (pool, wire) = (Calls::default(), Calls::default());
        let mut core = Core::open(&db)
            .unwrap()
            .with_ports(pool.clone(), wire.clone());
        let read = grant("read-1");
        core.harness_register(
            &Harness {
                id: "A".into(),
                revision: 1,
                display_name: "同名".into(),
                source_id: read.source_id.clone(),
                account_id: read.account_id.clone(),
                profile_id: read.profile_id.clone(),
                client_version: "1".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
        core.harness_register_read_grant(&read).unwrap();
        Self {
            core,
            observer: Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap(),
            catalog: Catalog::default(),
            pool,
            wire,
            _dir: dir,
        }
    }

    fn select(&mut self, chat: &str) -> (PreviewSessionRoute, String) {
        let scope = self
            .core
            .harness_select_scope(
                chat,
                "A",
                None,
                ScopeFacts {
                    host_id: "host".into(),
                    root_id: "root".into(),
                    directory_id: "dir".into(),
                    online: true,
                    compatible: true,
                    bounded: true,
                    can_create_independent: true,
                    source_read_ok: true,
                    fork_independent_ok: true,
                    disclose_ok: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let catalog = self
            .core
            .harness_refresh_capabilities(
                &mut self.catalog,
                NOW,
                &RefreshHarnessCapabilities {
                    request_id: format!("refresh-{}", scope.scope_id),
                    harness_id: "A".into(),
                    scope_id: scope.scope_id.clone(),
                    selection: scope.selection,
                },
            )
            .unwrap()
            .capabilities;
        let req = PreviewSessionRoute {
            chat_id: chat.into(),
            harness_id: "A".into(),
            scope_id: scope.scope_id,
            selection: scope.selection,
            mode: MODE_NEW.into(),
            model_id: Some("m7".into()),
            session_id: None,
            source_session_id: None,
            cutoff_id: None,
            material_ids: vec![],
        };
        (req, catalog.id)
    }

    fn bind(&mut self, req: &PreviewSessionRoute, thread: &str) -> String {
        let run = format!("run-{thread}");
        let id = self
            .core
            .harness_register_intent(
                &req.chat_id,
                "A",
                MODE_NEW,
                None,
                None,
                &req.scope_id,
                Some(&run),
            )
            .unwrap();
        self.core
            .harness_bind_session(&id, thread, &run, true)
            .unwrap()
            .id
    }

    fn preview(
        &self,
        choice: &mut SessionChoice,
        req: &PreviewSessionRoute,
        caps: &str,
    ) -> Arc<SessionPreview> {
        self.core
            .harness_preview_session(NOW, choice, req, &allowed(), &client(caps))
            .unwrap()
    }

    fn confirm(
        &mut self,
        choice: &mut SessionChoice,
        preview: &Arc<SessionPreview>,
        caps: &str,
    ) -> Result<ModelSelection, ApiError> {
        self.core
            .harness_confirm_session(NOW, choice, preview, &allowed(), &client(caps))
    }

    fn scalar(&self, sql: &str) -> i64 {
        self.observer.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn idle(&self, catalogs: usize, sessions: i64, routes: i64) {
        assert_eq!(
            (self.catalog.0, self.pool.0.get(), self.wire.0.get()),
            (catalogs, 0, 0)
        );
        assert_eq!(
            self.scalar("SELECT count(*) FROM harness_read_log"),
            catalogs as i64
        );
        assert_eq!(self.scalar("SELECT count(*) FROM harness_route"), routes);
        assert_eq!(
            self.scalar("SELECT count(*) FROM harness_session"),
            sessions
        );
        assert_eq!(self.scalar("SELECT count(*) FROM harness_intent"), sessions);
        for table in [
            "harness_writer",
            "harness_subscription",
            "chat_messages",
            "chat_targets",
            "chat_attempts",
            "dispatch_run",
            "dispatch_grant",
        ] {
            assert_eq!(
                self.scalar(&format!("SELECT count(*) FROM {table}")),
                0,
                "{table}"
            );
        }
    }
}

fn allowed() -> [(&'static str, &'static Path); 1] {
    [("vendor", Path::new(CLIENT))]
}

fn client(caps: &str) -> ClientObservation<'_> {
    ClientObservation {
        source_id: "vendor",
        account_id: Some("account"),
        profile_id: "profile",
        executable: Some(Path::new(CLIENT)),
        client_version: "1",
        protocol_version: "1",
        generation: 1,
        online: true,
        verified_at: NOW,
        expires_at: UNTIL,
        model: Some(ModelObservation {
            capabilities_id: caps,
            revision: 1,
            model_id: "m7",
            actions: &["new", "resume", "fork", "send"],
        }),
    }
}

fn rejected<T: std::fmt::Debug>(result: Result<T, ApiError>, expected: &str) {
    let error = result.unwrap_err();
    assert_eq!(error.code, expected, "{error:?}");
    assert!(!error.reason.is_empty() && !error.allowed.is_empty());
}

#[test]
fn w2_s02_normal() {
    let mut f = Fixture::new("normal");
    let (new, caps) = f.select("parent");
    let original = f.bind(&new, "private-1");
    let other = f.bind(&new, "private-2");
    let (child, child_caps) = f.select("child");
    let resume = PreviewSessionRoute {
        mode: MODE_RESUME.into(),
        session_id: Some(original.clone()),
        ..new.clone()
    };
    let fork = PreviewSessionRoute {
        mode: MODE_FORK.into(),
        source_session_id: Some(original.clone()),
        cutoff_id: Some("msg@3".into()),
        material_ids: vec!["excerpt@2".into()],
        ..child
    };
    let mut choice = SessionChoice::default();
    let before = f.scalar("PRAGMA data_version");
    let fresh = f.preview(&mut choice, &new, &caps);
    assert_eq!(fresh.request(), &new);
    assert!(fresh.differences().iter().any(|s| s == "history:fresh"));
    assert_eq!(fresh.basis().expires_at, UNTIL);
    assert_eq!(fresh.basis().actions, ["new", "resume", "fork", "send"]);
    assert!(!fresh.basis().executable);
    choice.cancel(&fresh).unwrap();

    let current = f.preview(&mut choice, &resume, &caps);
    assert_eq!(current.request().session_id.as_ref(), Some(&original));
    assert_ne!(current.request().session_id.as_ref(), Some(&other));
    assert!(current
        .differences()
        .contains(&format!("history:continue:{original}")));
    assert!(!format!("{current:?}").contains("private-1"));
    let mut separate = SessionChoice::default();
    let prefix = f.preview(&mut separate, &fork, &child_caps);
    assert!(prefix
        .differences()
        .contains(&"history:prefix:msg@3".into()));
    assert!(prefix
        .differences()
        .contains(&"disclosure:materials:1".into()));
    assert_eq!(f.scalar("PRAGMA data_version"), before);
    f.idle(2, 2, 0);

    let selected = f.confirm(&mut choice, &current, &caps).unwrap();
    rejected(
        f.confirm(&mut choice, &current, &caps),
        code::REVISION_MISMATCH,
    );
    assert_eq!(selected.route().mode, MODE_RESUME);
    assert_eq!(selected.route().session_id.as_ref(), Some(&original));
    let branch = f.confirm(&mut separate, &prefix, &child_caps).unwrap();
    assert_eq!(branch.route().source_session_id, Some(original));
    assert_eq!(branch.route().cutoff_id, fork.cutoff_id);
    assert!(branch.route().session_id.is_none());
    assert_ne!(selected.route().id, branch.route().id);
    let checked = f
        .core
        .harness_check_model(NOW, &selected, &allowed(), &client(&caps), None)
        .unwrap();
    assert!(!checked.executable);
    f.idle(2, 2, 2);
}

#[test]
fn w2_s02_reject() {
    let mut f = Fixture::new("reject");
    let (new, caps) = f.select("parent");
    let id = f.bind(&new, "private");
    let resume = PreviewSessionRoute {
        mode: MODE_RESUME.into(),
        session_id: Some(id.clone()),
        ..new.clone()
    };
    let mut choice = SessionChoice::default();
    let stale = code::REVISION_MISMATCH;
    let first = f.preview(&mut choice, &resume, &caps);
    choice.cancel(&first).unwrap();
    rejected(f.confirm(&mut choice, &first, &caps), stale);

    let old = f.preview(&mut choice, &resume, &caps);
    let temporary = f.preview(&mut choice, &new, &caps);
    let latest = f.preview(&mut choice, &resume, &caps);
    rejected(choice.cancel(&temporary), stale);
    rejected(f.confirm(&mut choice, &old, &caps), stale);
    rejected(
        f.confirm(&mut SessionChoice::default(), &latest, &caps),
        stale,
    );
    let renewed = ClientObservation {
        expires_at: LATER,
        ..client(&caps)
    };
    rejected(
        f.core
            .harness_confirm_session(UNTIL, &mut choice, &latest, &allowed(), &renewed),
        code::AUTHORIZATION_EXPIRED,
    );
    rejected(f.confirm(&mut choice, &latest, &caps), stale);

    for change in [
        "source",
        "account",
        "profile",
        "generation",
        "model",
        "mode",
    ] {
        let mut wrong = client(&caps);
        match change {
            "source" => wrong.source_id = "other",
            "account" => wrong.account_id = Some("other"),
            "profile" => wrong.profile_id = "other",
            "generation" => wrong.generation = 2,
            "model" => wrong.model.as_mut().unwrap().model_id = "other",
            _ => wrong.model.as_mut().unwrap().actions = &["new", "send"],
        }
        let previous = f.preview(&mut choice, &new, &caps);
        rejected(
            f.core
                .harness_preview_session(NOW, &mut choice, &resume, &allowed(), &wrong),
            code::CAPABILITY_MISSING,
        );
        rejected(f.confirm(&mut choice, &previous, &caps), stale);
    }
    let pending = f.preview(&mut choice, &resume, &caps);
    f.core.harness_note_writer(&id, "other-window").unwrap();
    rejected(
        f.confirm(&mut choice, &pending, &caps),
        code::WRITE_LOCK_HELD,
    );
    f.core.harness_clear_writer(&id).unwrap();
    let pending = f.preview(&mut choice, &resume, &caps);
    f.core
        .harness_note_availability(&id, AvailabilitySignal::Lost, false)
        .unwrap();
    rejected(
        f.confirm(&mut choice, &pending, &caps),
        code::SESSION_UNAVAILABLE,
    );
    f.core
        .harness_note_availability(&id, AvailabilitySignal::Recovered, true)
        .unwrap();

    let pending = f.preview(&mut choice, &resume, &caps);
    f.core.harness_revoke_read_grant("read-1").unwrap();
    f.core
        .harness_register_read_grant(&grant("read-2"))
        .unwrap();
    rejected(f.confirm(&mut choice, &pending, &caps), stale);

    let first_scope = f.preview(&mut choice, &resume, &caps);
    let (again, next_caps) = f.select("parent");
    rejected(f.confirm(&mut choice, &first_scope, &caps), stale);
    let last = f.preview(&mut choice, &again, &next_caps);
    f.core.harness_advance_generation("A", None, NOW).unwrap();
    rejected(f.confirm(&mut choice, &last, &next_caps), stale);
    f.idle(2, 1, 0);
}
