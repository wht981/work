use super::ports::{Catalog, Wire};
use handoff::api::{chat::*, execution::*, harness::*, ApiError};
use records::{
    chat::{CatalogObservation, MessagePage, ReadChatResult, SendRequest, SendVerdict},
    compose::SessionPrincipal,
    dispatch::DispatchCaller,
    harness::{ReadGrantInput, ScopeFacts},
    Core,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

pub const NOW: &str = "2026-12-25T00:00:00Z";
pub const EXP: &str = "2026-12-26T00:00:00Z";
pub const CLOCK: i64 = 1_798_156_800;

pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "work-v7-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path.join("journey.db"))
    }
    pub fn open(&self) -> Core {
        Core::open(&self.0).unwrap()
    }
    // Observe only committed effects. Fault injection, where needed, is separate.
    pub fn count(&self, sql: &str) -> i64 {
        rusqlite::Connection::open_with_flags(&self.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap()
    }
}

pub fn user(id: &str) -> SessionPrincipal {
    principal(
        &format!("source-{id}"),
        &format!("account-{id}"),
        &format!("profile-{id}"),
    )
}
pub fn principal(source: &str, account: &str, profile: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        source,
        account,
        profile,
        "archive",
        "local",
        &[
            "read",
            "write",
            "external_read",
            "execute",
            "approve",
            "disclose",
        ],
    )
}
pub fn caller(s: &SessionPrincipal) -> DispatchCaller {
    s.dispatch_caller(s.source_id())
}

pub fn create(core: &Core, s: &SessionPrincipal, wire: &mut Wire, name: &str) -> Chat {
    core.with_chat(s, CLOCK, Some(wire), None, |c| {
        c.create_chat(
            &s.chat_auth(),
            &CreateChat {
                request_id: format!("create-{name}"),
                title: name.into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
    })
}

pub fn draft(core: &Core, s: &SessionPrincipal, id: &str) -> Draft {
    core.with_chat(s, CLOCK, None, None, |c| {
        c.open_draft(&s.chat_auth(), id).unwrap()
    })
}

pub fn checkpoint(core: &Core, s: &SessionPrincipal, id: &str, text: &str) -> Draft {
    let d = draft(core, s, id);
    core.with_chat(s, CLOCK, None, None, |c| {
        c.save_checkpoint(
            &s.chat_auth(),
            &SaveCheckpoint {
                request_id: format!("save-{id}-{}", d.revision),
                chat_id: id.into(),
                draft_id: d.id,
                expected_revision: d.revision,
                text: text.into(),
                reference_ids: vec![],
                anchor: 1,
                focus: 1,
                scroll_top: 0.,
                focus_area: "draft".into(),
                material_id: None,
                material_version_id: None,
                position_id: None,
            },
        )
        .unwrap()
        .draft
    })
}

pub fn read(id: &str, view: &str) -> ReadChat {
    ReadChat {
        view: view.into(),
        chat_id: Some(id.into()),
        message_id: None,
        checkpoint_id: None,
        cursor_id: None,
        limit: Some(20),
        route_id: None,
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: None,
    }
}
pub fn page(
    core: &Core,
    s: &SessionPrincipal,
    id: &str,
    limit: i64,
    cursor_id: Option<String>,
) -> MessagePage {
    core.with_chat(s, CLOCK, None, None, |c| {
        let ReadChatResult::Messages(p) = c
            .read_chat(
                &s.chat_auth(),
                &ReadChat {
                    cursor_id,
                    limit: Some(limit),
                    ..read(id, "messages")
                },
            )
            .unwrap()
        else {
            panic!("expected messages")
        };
        p
    })
}
pub fn save(core: &Core, s: &SessionPrincipal, chat: &mut Chat, text: &str) -> Message {
    let saved = core.with_chat(s, CLOCK, None, None, |c| {
        c.save_message(
            &s.chat_auth(),
            &SaveMessage {
                request_id: format!("message-{}-{}", chat.id, chat.revision),
                chat_id: chat.id.clone(),
                expected_revision: chat.revision,
                text: text.into(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
    });
    chat.revision = saved.chat_revision;
    saved.message
}

pub struct Directory {
    pub caps: HarnessCapabilities,
    pub selection: i64,
    pub generation: i64,
}
pub fn directory(
    core: &mut Core,
    s: &SessionPrincipal,
    chat: &Chat,
    catalog: &mut Catalog,
) -> Directory {
    let id = s.profile_id();
    core.harness_register(
        &Harness {
            id: id.into(),
            revision: 1,
            display_name: "same".into(),
            source_id: s.source_id().into(),
            account_id: s.account_id().into(),
            profile_id: id.into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    let scope = core
        .harness_select_scope(
            &chat.id,
            id,
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                inspect_side_effect_free: true,
                subscribe_side_effect_free: true,
                disclose_ok: true,
                source_read_ok: true,
                fork_independent_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
            },
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: format!("read-{id}"),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: id.into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    let caps = core
        .harness_refresh_capabilities(
            catalog,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: format!("catalog-{id}"),
                harness_id: id.into(),
                scope_id: scope.scope_id,
                selection: scope.selection,
            },
        )
        .unwrap()
        .capabilities;
    assert_eq!(catalog.reads.len(), 1);
    let read = &catalog.reads[0];
    assert_eq!(read.source_id, s.source_id());
    assert_eq!(read.account_id, s.account_id());
    assert_eq!(read.profile_id, s.profile_id());
    assert_eq!(read.generation, scope.generation);
    assert!(caps.complete);
    assert_eq!(caps.expires_at, EXP);
    Directory {
        caps,
        selection: scope.selection,
        generation: scope.generation,
    }
}

pub struct Turn {
    pub route: SessionRoute,
    pub obs: CatalogObservation,
    pub message: Message,
    pub req: SendRequest,
}
pub fn turn(
    core: &mut Core,
    s: &SessionPrincipal,
    chat: &mut Chat,
    dir: &Directory,
    model: &str,
) -> Turn {
    let route = core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: chat.id.clone(),
                harness_id: dir.caps.harness_id.clone(),
                selection: dir.selection,
                mode: "new".into(),
                scope_id: dir.caps.scope_id.clone(),
                model_id: Some(model.into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    assert_eq!(route.capabilities_id, dir.caps.id);
    let selected = core.with_chat(s, CLOCK, None, None, |c| {
        let ReadChatResult::Targets(p) = c
            .read_chat(
                &s.chat_auth(),
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read(&chat.id, "targets")
                },
            )
            .unwrap()
        else {
            panic!("expected target")
        };
        use super::baseline::BaselineSelection as _;
        let req = SelectChatTarget {
            request_id: format!("select-{}", route.id),
            chat_id: chat.id.clone(),
            expected_revision: chat.revision,
            target_id: Some(p.target.unwrap().id),
            location_id: None,
        };
        if chat.target_id.is_some() {
            c.switch_model(&s.chat_auth(), &req).unwrap()
        } else {
            c.select_chat_target(&s.chat_auth(), &req).unwrap()
        }
    });
    *chat = selected.chat;
    let obs = CatalogObservation {
        chat_id: chat.id.clone(),
        route_id: route.id.clone(),
        selection: selected.selection,
        generation: dir.generation,
        revision: dir.caps.revision,
        expires_at: CLOCK + 86400,
        complete: dir.caps.complete,
        model_ids: dir.caps.model_ids.clone(),
    };
    let message = save(core, s, chat, &format!("prompt {}", route.id));
    let req = SendRequest {
        request_id: format!("send-{}", message.id),
        chat_id: chat.id.clone(),
        message_id: message.id.clone(),
        thread: route.id.clone(),
    };
    Turn {
        route,
        obs,
        message,
        req,
    }
}

pub fn observe(core: &Core, s: &SessionPrincipal, obs: &CatalogObservation) -> bool {
    core.with_chat(s, CLOCK, None, None, |c| {
        c.observe_catalog(&s.chat_auth(), obs).unwrap()
    })
}

pub fn scope(s: &SessionPrincipal, t: &Turn) -> ExecutionScope {
    ExecutionScope {
        id: format!("scope-{}", t.message.id),
        revision: 1,
        actor_id: s.actor_id().into(),
        origin_id: t.message.chat_id.clone(),
        action: "chat.send".into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        target_id: t.message.id.clone(),
        target_version: t.message.revision.to_string(),
        content_ref: format!("{}@{}", t.message.id, t.message.revision),
        route_ref: t.route.id.clone(),
        capability_revision: t.obs.revision,
        limits_ref: "one".into(),
        expires_at: EXP.into(),
    }
}
pub fn approve(
    core: &Core,
    s: &SessionPrincipal,
    t: &Turn,
    scope: ExecutionScope,
) -> Result<String, ApiError> {
    let who = caller(s);
    core.execution_set_target_version(&scope.target_id, &scope.target_version)?;
    core.execution_freeze_scope(&who, &scope, t.obs.generation)?;
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("ask-{}", scope.id),
            expected_revision: 1,
            scope_id: scope.id.clone(),
        },
    )?;
    let grant = core
        .execution_decide_grant(
            &who,
            NOW,
            &DecideExecutionGrant {
                request_id: format!("allow-{}", scope.id),
                expected_revision: 1,
                scope_id: scope.id,
                decision: "allow".into(),
            },
        )?
        .grant
        .unwrap();
    core.compose_bind_chat_grant(
        s,
        &grant.id,
        &t.route.harness_id,
        t.route.model_id.as_deref(),
        t.obs.generation,
    )?;
    Ok(grant.id)
}
pub fn ready(core: &mut Core, s: &SessionPrincipal, wire: &mut Wire) -> Turn {
    let mut chat = create(core, s, wire, s.profile_id());
    let dir = directory(core, s, &chat, &mut Catalog::default());
    let t = turn(core, s, &mut chat, &dir, "A");
    assert!(observe(core, s, &t.obs));
    approve(core, s, &t, scope(s, &t)).unwrap();
    t
}
pub fn send(
    core: &Core,
    s: &SessionPrincipal,
    wire: &mut Wire,
    req: &SendRequest,
) -> Result<SendVerdict, ApiError> {
    core.with_chat(s, CLOCK, Some(wire), None, |c| {
        c.send_message(&s.chat_auth(), req)
    })
}
pub fn run(core: &Core, s: &SessionPrincipal, t: &Turn) -> Run {
    let view = core
        .execution_read_run(
            &caller(s),
            &ReadRun {
                message_id: Some(t.message.id.clone()),
                run_id: None,
                request_id: None,
            },
        )
        .unwrap();
    assert_eq!(view.runs.len(), 1);
    let run = view.runs.into_iter().next().unwrap();
    assert_eq!(run.chat_id.as_ref(), Some(&t.req.chat_id));
    assert_eq!(run.message_id.as_ref(), Some(&t.req.message_id));
    assert_eq!(run.harness_id.as_ref(), Some(&t.route.harness_id));
    run
}
