use super::{
    exp_iso, full_session, now_iso, now_s, open_core, read_chat_req, setup_harness_route,
    sql_count, MockExecPort, MockHarnessPort,
};
use crate::harness::{
    CatalogPage, CatalogRequest, ClientObservation, HarnessPort, InspectRequest, ModelObservation,
    ModelSelection, NativeObservation, ReadGrantInput, ScopeFacts, SubscribeRequest,
};
use handoff::api::chat::{
    Chat, CreateChat, Draft, ReadChat, SaveCheckpoint, SaveMessage, SelectChatTarget,
};
use handoff::api::code;
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use rusqlite::params;
use std::path::Path;

#[test]
fn harness_advance_generation_port_none_and_bind_run_consistency_and_pins() {
    let mut core = open_core();
    let session = full_session();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "h-chat".into(),
                title: "h".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
        .id
    });
    let _route = setup_harness_route(&mut core, &session, &chat_id, "HH", "m7");

    // harness_register_intent + harness_bind_session Run consistency.
    let scope_id: String = core
        .db
        .query_row(
            "SELECT id FROM harness_scope WHERE harness_id='HH' ORDER BY selection DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let intent_id = core
        .harness_register_intent(
            &chat_id,
            "HH",
            "new",
            None,
            None,
            &scope_id,
            Some("run-intent-A"),
        )
        .unwrap();
    let bad_bind = core.harness_bind_session(&intent_id, "native-t-1", "run-WRONG", true);
    assert!(bad_bind.is_err());
    assert_eq!(
        core.db
            .query_row(
                "SELECT state FROM harness_intent WHERE id=?1",
                [&intent_id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "pending"
    );
    let sess = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    let replay = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    assert_eq!(replay.id, sess.id);
    assert!(core
        .harness_bind_session(&intent_id, "native-t-1", "run-OTHER", true)
        .is_err());

    // harness_advance_generation(port=None): stops subscription and clears handle without native unsubscribe;
    // subsequent advance with Some(port) does not unsubscribe already-cleared handle.
    core.db.execute(
        "INSERT INTO harness_subscription(id, request_id, session_id, scope_id, until, until_ms, generation, handle, state)
         VALUES('sub-h1', 'req-sub-h1', ?1, ?2, ?3, ?4, 1, 'handle-xyz', 'active')",
        params![sess.id, scope_id, exp_iso(), now_s() * 1000 + 3600_000],
    ).unwrap();
    let g1 = core
        .harness_advance_generation("HH", None, &now_iso())
        .unwrap();
    assert_eq!(g1, 2);
    let sub_row: (String, Option<String>) = core
        .db
        .query_row(
            "SELECT state, handle FROM harness_subscription WHERE id='sub-h1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sub_row.0, "stopped");
    assert_eq!(sub_row.1, None);
    let mut hp = MockHarnessPort::default();
    let g2 = core
        .harness_advance_generation("HH", Some(&mut hp), &now_iso())
        .unwrap();
    assert_eq!(g2, 3);
    assert!(hp.unsubscribed.is_empty());

    // Also compose_advance_harness_generation advances dispatch route generation together.
    let mut core2 = open_core();
    let s2 = full_session();
    let c2id = core2.with_chat(&s2, now_s(), None, None, |c| {
        c.create_chat(
            &s2.chat_auth(),
            &CreateChat {
                request_id: "hc2".into(),
                title: "h2".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
        .id
    });
    let r2 = setup_harness_route(&mut core2, &s2, &c2id, "HH2", "m7");
    core2
        .execution_register_route_generation(&r2.id, 1)
        .unwrap();
    let (hg, dg) = core2
        .compose_advance_harness_generation("HH2", &r2.id, &now_iso())
        .unwrap();
    assert_eq!((hg, dg), (2, 2));

    // ChatPin/ChatTargetPin From conversions and harness_resolve_target join.
    let mut core3 = open_core();
    let s3 = full_session();
    let created3 = core3.with_chat(&s3, now_s(), None, None, |c| {
        c.create_chat(
            &s3.chat_auth(),
            &CreateChat {
                request_id: "hc3".into(),
                title: "h3".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
    });
    let r3 = setup_harness_route(&mut core3, &s3, &created3.id, "HH3", "m7");
    let (sel_t, target3) = core3.with_chat(&s3, now_s(), None, None, |c| {
        let prev = c
            .read_chat(
                &s3.chat_auth(),
                &ReadChat {
                    route_id: Some(r3.id.clone()),
                    ..read_chat_req("targets", &created3.id)
                },
            )
            .unwrap();
        let t = match prev {
            crate::chat::ReadChatResult::Targets(p) => p.target.unwrap(),
            _ => panic!("targets"),
        };
        let res = c
            .select_chat_target(
                &s3.chat_auth(),
                &SelectChatTarget {
                    request_id: "sel3".into(),
                    chat_id: created3.id.clone(),
                    expected_revision: created3.revision,
                    target_id: Some(t.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        (res.chat.revision, t)
    });
    let _ = sel_t;
    let chat_contract: handoff::api::chat::Chat = core3.with_chat(&s3, now_s(), None, None, |c| {
        match c
            .read_chat(&s3.chat_auth(), &read_chat_req("list", ""))
            .unwrap()
        {
            crate::chat::ReadChatResult::List(p) => {
                p.chats.into_iter().find(|x| x.id == created3.id).unwrap()
            }
            _ => panic!("list"),
        }
    });
    assert_eq!(
        chat_contract.target_id.as_deref(),
        Some(target3.id.as_str())
    );
    let resolved = core3
        .compose_resolve_chat_route(&chat_contract, &target3)
        .unwrap();
    assert_eq!(resolved.id, r3.id);
    // Pin mismatch (different chat id in pin) -> target_mismatch.
    let mut wrong_chat = chat_contract.clone();
    wrong_chat.id = "chat-different".into();
    let err_pin = core3
        .compose_resolve_chat_route(&wrong_chat, &target3)
        .unwrap_err();
    assert_eq!(err_pin.code, code::TARGET_MISMATCH);
}

struct LocalCatalog(MockHarnessPort);

impl HarnessPort for LocalCatalog {
    fn read_catalog(&mut self, req: &CatalogRequest) -> Option<CatalogPage> {
        let mut page = self.0.read_catalog(req)?;
        page.actions.push("send".into());
        Some(page)
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspection")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected release")
    }
}

fn local_client(caps: &str) -> ClientObservation<'_> {
    ClientObservation {
        source_id: "srcA",
        executable: Some(Path::new("/fixture/bin/client")),
        account_id: Some("acctA"),
        profile_id: "profA",
        client_version: "1",
        protocol_version: "1",
        online: true,
        generation: 1,
        verified_at: "2026-12-25T00:00:00Z",
        expires_at: "2026-12-26T00:00:00Z",
        model: Some(ModelObservation {
            capabilities_id: caps,
            revision: 1,
            model_id: "m7",
            actions: &["new", "send"],
        }),
    }
}

fn ordinary_chat(core: &mut crate::Core, port: &mut MockExecPort<'_>) -> (Chat, ModelSelection) {
    let session = full_session();
    let chat = core.with_chat(&session, now_s(), Some(port), None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "create".into(),
                title: "普通对话".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
    });
    let selected = prepare_model(core, &chat);
    (chat, selected)
}

fn prepare_model(core: &mut crate::Core, chat: &Chat) -> ModelSelection {
    let h = core
        .harness_register(
            &Harness {
                id: "A".into(),
                revision: 1,
                display_name: "离线".into(),
                source_id: "srcA".into(),
                account_id: "acctA".into(),
                profile_id: "profA".into(),
                client_version: "1".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read-a".into(),
        source_id: h.source_id,
        account_id: h.account_id,
        profile_id: h.profile_id,
        expires_at: exp_iso(),
    })
    .unwrap();
    let scope = core
        .harness_select_scope(
            &chat.id,
            &h.id,
            None,
            ScopeFacts {
                online: true,
                bounded: true,
                compatible: true,
                can_create_independent: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "directory".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mut catalog = LocalCatalog(MockHarnessPort::default());
    let caps = core
        .harness_refresh_capabilities(
            &mut catalog,
            &now_iso(),
            &RefreshHarnessCapabilities {
                request_id: "refresh".into(),
                harness_id: h.id.clone(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap()
        .capabilities;
    let client = local_client(&caps.id);
    let allowed = [("srcA", Path::new("/fixture/bin/client"))];
    let options = core
        .harness_model_catalog(&now_iso(), &chat.id, &allowed, &[("A", &client)])
        .unwrap();
    assert_eq!(options.len(), 1);
    let option = &options[0];
    assert_eq!(option.model_id.as_deref(), Some("m7"));
    assert!(option.readable && !option.executable);
    let selected = core
        .harness_preview_model(
            &now_iso(),
            &PreviewSessionRoute {
                chat_id: chat.id.clone(),
                harness_id: h.id,
                selection: scope.selection,
                scope_id: scope.scope_id,
                model_id: option.model_id.clone(),
                mode: "new".into(),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
            &allowed,
            &client,
        )
        .unwrap();
    assert_eq!(selected.basis(), option);
    assert_eq!(catalog.0.catalog_calls, 1);
    selected
}

fn edit(
    core: &crate::Core,
    port: &mut MockExecPort<'_>,
    id: &str,
    expected: &str,
    text: &str,
) -> Draft {
    let session = full_session();
    core.with_chat(&session, now_s(), Some(port), None, |c| {
        let auth = session.chat_auth();
        let draft = c.open_draft(&auth, id).unwrap();
        assert_eq!(draft.text, expected);
        c.save_checkpoint(
            &auth,
            &SaveCheckpoint {
                request_id: format!("edit-{}", draft.revision),
                chat_id: id.into(),
                draft_id: draft.id,
                expected_revision: draft.revision,
                text: text.into(),
                reference_ids: vec![],
                anchor: 1,
                focus: 1,
                scroll_top: 0.0,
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

fn assert_idle(core: &crate::Core, port: &MockExecPort<'_>) {
    assert_eq!(
        (port.acquire_calls, port.start_calls, port.send_calls),
        (0, 0, 0)
    );
    assert_eq!(sql_count(&core.db, "SELECT COUNT(*) FROM chat_attempts"), 0);
    assert_eq!(sql_count(&core.db, "SELECT COUNT(*) FROM dispatch_run"), 0);
}

#[test]
fn v1_j01_normal() {
    let mut core = open_core();
    let mut port = MockExecPort::default();
    let (chat, selected) = ordinary_chat(&mut core, &mut port);
    assert!(chat.target_id.is_none() && chat.location_id.is_none());
    assert!(selected.route().session_id.is_none());
    let draft = edit(&core, &mut port, &chat.id, "", "写到这里");
    let session = full_session();
    let restored = core.with_chat(&session, now_s(), Some(&mut port), None, |c| {
        c.open_draft(&session.chat_auth(), &chat.id).unwrap()
    });
    assert_eq!(restored, draft);
    assert_eq!(restored.text, "写到这里");
    assert_idle(&core, &port);
}

fn select_message(
    core: &crate::Core,
    port: &mut MockExecPort<'_>,
    chat: &Chat,
    selected: &ModelSelection,
    draft: &Draft,
) -> handoff::api::chat::Message {
    let session = full_session();
    let auth = session.chat_auth();
    let route = selected.route();
    let (chosen, target, message) = core.with_chat(&session, now_s(), Some(port), None, |c| {
        let view = c
            .read_chat(
                &auth,
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read_chat_req("targets", &chat.id)
                },
            )
            .unwrap();
        let crate::chat::ReadChatResult::Targets(preview) = view else {
            panic!("targets")
        };
        let target = preview.target.unwrap();
        let result = c
            .select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: "choose".into(),
                    chat_id: chat.id.clone(),
                    expected_revision: chat.revision,
                    target_id: Some(target.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        let basis = selected.basis();
        assert!(c
            .observe_catalog(
                &auth,
                &crate::chat::CatalogObservation {
                    chat_id: chat.id.clone(),
                    route_id: route.id.clone(),
                    selection: result.selection,
                    generation: basis.scope.generation,
                    revision: basis.capability_revision.unwrap(),
                    expires_at: selected.expires_at_seconds().unwrap(),
                    complete: true,
                    model_ids: vec![basis.model_id.clone().unwrap()],
                }
            )
            .unwrap());
        let saved = c
            .save_message(
                &auth,
                &SaveMessage {
                    request_id: "save".into(),
                    chat_id: chat.id.clone(),
                    expected_revision: result.chat.revision,
                    text: draft.text.clone(),
                    reference_ids: vec![],
                    target_id: None,
                    draft_revision: Some(draft.revision),
                },
            )
            .unwrap();
        (result.chat, target, saved.message)
    });
    assert_eq!(
        core.compose_resolve_chat_route(&chosen, &target).unwrap(),
        *route
    );
    assert_eq!(message.route_id.as_ref(), Some(&route.id));
    message
}

#[test]
fn v1_j01_reject() {
    let mut core = open_core();
    let mut port = MockExecPort::default();
    let (chat, selected) = ordinary_chat(&mut core, &mut port);
    let draft = edit(&core, &mut port, &chat.id, "", "未完");
    let session = full_session();
    let auth = session.chat_auth();
    let route = selected.route();
    let message = select_message(&core, &mut port, &chat, &selected, &draft);
    let err = core.with_chat(&session, now_s(), Some(&mut port), None, |c| {
        c.send_message(
            &auth,
            &crate::chat::SendRequest {
                request_id: "no-grant".into(),
                chat_id: chat.id.clone(),
                message_id: message.id,
                thread: route.id.clone(),
            },
        )
        .unwrap_err()
    });
    assert_eq!(err.code, code::NOT_PERMITTED);
    core.harness_revoke_read_grant("read-a").unwrap();
    let client = local_client(&route.capabilities_id);
    let allowed = [("srcA", Path::new("/fixture/bin/client"))];
    assert_eq!(
        core.harness_check_model(&now_iso(), &selected, &allowed, &client, None)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert!(core
        .harness_model_catalog(&now_iso(), &chat.id, &allowed, &[("A", &client)])
        .unwrap()
        .is_empty());
    let continued = edit(&core, &mut port, &chat.id, "未完", "未完，继续");
    assert_eq!(continued.id, draft.id);
    assert_eq!(continued.revision, draft.revision + 1);
    assert_eq!(continued.text, "未完，继续");
    assert_idle(&core, &port);
}

fn approve_message(
    core: &crate::Core,
    selected: &ModelSelection,
    message: &handoff::api::chat::Message,
) -> (
    handoff::api::execution::ExecutionScope,
    handoff::api::execution::ExecutionGrant,
) {
    use handoff::api::execution::{DecideExecutionGrant, ExecutionScope, RequestExecutionApproval};
    let session = full_session();
    let basis = selected.basis();
    let caller = session.dispatch_caller(&basis.harness.source_id);
    let scope = ExecutionScope {
        id: "chat-send".into(),
        revision: 1,
        actor_id: caller.actor_id.clone(),
        origin_id: message.chat_id.clone(),
        action: "chat.send".into(),
        account_id: caller.account_id.clone(),
        profile_id: caller.profile_id.clone(),
        target_id: message.id.clone(),
        target_version: message.revision.to_string(),
        content_ref: format!("{}@{}", message.id, message.revision),
        route_ref: selected.route().id.clone(),
        capability_revision: basis.capability_revision.unwrap(),
        limits_ref: "one".into(),
        expires_at: basis.expires_at.clone(),
    };
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    core.execution_freeze_scope(&caller, &scope, basis.scope.generation)
        .unwrap();
    core.execution_request_approval(
        &caller,
        &now_iso(),
        &RequestExecutionApproval {
            request_id: "approve".into(),
            expected_revision: scope.revision,
            scope_id: scope.id.clone(),
        },
    )
    .unwrap();
    let grant = core
        .execution_decide_grant(
            &caller,
            &now_iso(),
            &DecideExecutionGrant {
                request_id: "allow".into(),
                expected_revision: scope.revision,
                scope_id: scope.id.clone(),
                decision: "allow".into(),
            },
        )
        .unwrap()
        .grant
        .unwrap();
    core.compose_bind_chat_grant(
        &session,
        &grant.id,
        &basis.harness.id,
        basis.model_id.as_deref(),
        basis.scope.generation,
    )
    .unwrap();
    (scope, grant)
}

#[test]
fn v1_j02_normal() {
    let mut core = open_core();
    let mut port = MockExecPort::default();
    let (chat, selected) = ordinary_chat(&mut core, &mut port);
    let draft = edit(&core, &mut port, &chat.id, "", "第一版");
    let message = select_message(&core, &mut port, &chat, &selected, &draft);
    let (scope, grant) = approve_message(&core, &selected, &message);
    let route = selected.route();
    let allowed = [("srcA", Path::new("/fixture/bin/client"))];
    let session = full_session();
    // Even a real unspent grant cannot replace current evidence for m7.
    let submit = |client: &ClientObservation<'_>, port: &mut MockExecPort<'_>| {
        let checked = core.harness_check_model(
            &now_iso(),
            &selected,
            &allowed,
            client,
            Some((&message, &scope, &grant)),
        )?;
        assert!(checked.executable);
        core.with_chat(&session, now_s(), Some(port), None, |c| {
            c.send_message(
                &session.chat_auth(),
                &crate::chat::SendRequest {
                    request_id: "verified-send".into(),
                    chat_id: chat.id.clone(),
                    message_id: message.id.clone(),
                    thread: route.id.clone(),
                },
            )
        })
    };
    let mut client = local_client(&route.capabilities_id);
    client.model.as_mut().unwrap().actions = &["new"];
    assert_eq!(
        submit(&client, &mut port).unwrap_err().code,
        code::CAPABILITY_MISSING
    );
    assert_idle(&core, &port);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"
        ),
        0
    );

    client.model.as_mut().unwrap().actions = &["new", "send"];
    assert_eq!(
        submit(&client, &mut port).unwrap(),
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(
        (
            port.acquire_calls,
            port.start_calls,
            port.send_calls,
            port.release_calls
        ),
        (1, 1, 1, 1)
    );
    let matched: i64 = core.db.query_row(
        "SELECT count(*) FROM dispatch_run d JOIN dispatch_scope s ON s.id=d.scope_id
         JOIN dispatch_grant g ON g.id=d.grant_id AND g.spent_by=d.id
         JOIN harness_route r ON r.id=d.route_ref AND r.harness_id=d.harness_id
         WHERE d.source_id='srcA' AND d.account_id='acctA' AND d.profile_id='profA'
           AND d.route_ref=? AND r.capabilities_id=? AND r.model_id='m7'
           AND d.message_id=? AND d.target_version='1' AND s.content_ref=? AND s.capability_revision=1",
        params![route.id,route.capabilities_id,message.id,scope.content_ref], |r| r.get(0)).unwrap();
    assert_eq!(matched, 1);
}

#[test]
fn bot_catalog_never_borrows_another_account() {
    use crate::compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal};
    use crate::coordination::CoordinationFactsPort;

    let mut core = open_core();
    let mut port = MockExecPort::default();
    let (_, selected) = ordinary_chat(&mut core, &mut port);
    let other = SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "other",
        "profA",
        "archive-1",
        &selected.route().scope_id,
        &["read", "write"],
    );
    let inputs = CoordHostInputs::default();
    let facts = CoordFactsAdapter::for_core(&core, &other, &inputs);
    assert!(!facts.model_in_harness("A", "m7"));

    // The same selection is valid for the original identity at the
    // fixture instant. A deadline is exclusive even with the right model.
    let check = |now| {
        crate::harness::bot_model_in_catalog(
            &core.db,
            now,
            ("srcA", "acctA", "profA"),
            &selected.route().scope_id,
            "A",
            "m7",
        )
    };
    assert!(check(now_s() * 1000).unwrap());
    assert_eq!(
        check((now_s() + 86_400) * 1000).unwrap_err().code,
        code::AUTHORIZATION_EXPIRED
    );
}
