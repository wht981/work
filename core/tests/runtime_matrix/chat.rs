//! One message through the existing Harness -> Chat -> Dispatch ports.
use super::dispatch::{approve, count, receipt, session, Port, EXP, NOW};
use handoff::api::chat::{CreateChat, ReadChat, SaveMessage, SelectChatTarget};
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use records::chat::{
    AttemptState, CatalogObservation, IncomingReceipt, ReadChatResult, ReceiptKind, ReceiptVerdict,
    SendRequest, SendVerdict,
};
use records::harness::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeObservation, ReadGrantInput,
    ScopeFacts, SubscribeRequest,
};
use records::Core;
use serde_json::{json, Value};
use std::path::Path;

pub(super) const CLOCK: i64 = 1_798_156_800;

struct Catalog;
impl HarnessPort for Catalog {
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage> {
        Some(CatalogPage {
            scope_key: request.scope_key.clone(),
            generation: request.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["local".into()],
            actions: vec!["new".into()],
            evidence_id: "catalog".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("inspect")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("subscribe")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unsubscribe")
    }
}

pub(super) fn prepare(core: &mut Core) -> (SendRequest, String, i64) {
    let s = session();
    let auth = s.chat_auth();
    let chat = core.with_chat(&s, CLOCK, None, None, |c| {
        c.create_chat(
            &auth,
            &CreateChat {
                request_id: "new".into(),
                title: "local".into(),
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
    let harness = Harness {
        id: "fixture".into(),
        revision: 1,
        display_name: "fixture".into(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        client_version: "1".into(),
        protocol_version: "1".into(),
    };
    core.harness_register(&harness, None).unwrap();
    let scope = core
        .harness_select_scope(
            &chat.id,
            &harness.id,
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
        id: "read".into(),
        source_id: harness.source_id,
        account_id: harness.account_id,
        profile_id: harness.profile_id,
        expires_at: EXP.into(),
    })
    .unwrap();
    core.harness_refresh_capabilities(
        &mut Catalog,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "catalog".into(),
            harness_id: harness.id.clone(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    let route = core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: chat.id.clone(),
                harness_id: harness.id.clone(),
                selection: scope.selection,
                mode: "new".into(),
                scope_id: scope.scope_id,
                model_id: Some("local".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    let (message, selection) = core.with_chat(&s, CLOCK, None, None, |c| {
        let targets = c
            .read_chat(
                &auth,
                &ReadChat {
                    view: "targets".into(),
                    chat_id: Some(chat.id.clone()),
                    message_id: None,
                    checkpoint_id: None,
                    cursor_id: None,
                    limit: Some(10),
                    route_id: Some(route.id.clone()),
                    options_id: None,
                    bot_id: None,
                    bot_config_version: None,
                    location_id: None,
                },
            )
            .unwrap();
        let ReadChatResult::Targets(page) = targets else {
            panic!("targets")
        };
        let target = c
            .select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: "select".into(),
                    chat_id: chat.id.clone(),
                    expected_revision: chat.revision,
                    target_id: Some(page.target.unwrap().id),
                    location_id: None,
                },
            )
            .unwrap();
        assert!(c
            .observe_catalog(
                &auth,
                &CatalogObservation {
                    chat_id: chat.id.clone(),
                    route_id: route.id.clone(),
                    selection: target.selection,
                    generation: 1,
                    revision: 1,
                    expires_at: CLOCK + 3600,
                    complete: true,
                    model_ids: vec!["local".into()],
                }
            )
            .unwrap());
        let saved = c
            .save_message(
                &auth,
                &SaveMessage {
                    request_id: "message".into(),
                    chat_id: chat.id.clone(),
                    expected_revision: target.chat.revision,
                    text: "fixture".into(),
                    reference_ids: vec![],
                    target_id: None,
                    draft_revision: None,
                },
            )
            .unwrap();
        (saved.message, target.selection)
    });
    core.compose_bind_chat_grant(&s, &approve(core), &harness.id, Some("local"), 1)
        .unwrap();
    (
        SendRequest {
            request_id: "send".into(),
            chat_id: chat.id,
            message_id: message.id,
            thread: handoff::sample().request.thread,
        },
        route.id,
        selection,
    )
}

pub fn observe(file: &Path) -> Value {
    let mut core = Core::open(file).unwrap();
    let s = session();
    let (req, route_id, selection) = prepare(&mut core);
    let send = |core: &Core, port: &mut Port<'_>| {
        core.with_chat(&s, CLOCK, Some(port), None, |c| {
            c.send_message(&s.chat_auth(), &req).unwrap()
        })
    };
    let mut port = Port::default();
    assert_eq!(
        send(&core, &mut port),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(port.calls.len(), 1);
    let run = &port.calls[0];
    let progress = receipt(run, "progress");
    assert!(
        core.execution_observe_receipt(NOW, &progress)
            .unwrap()
            .recorded
    );
    assert!(
        !core
            .execution_observe_receipt(NOW, &progress)
            .unwrap()
            .recorded
    );
    let terminal = core
        .execution_observe_receipt(NOW, &receipt(run, "succeeded"))
        .unwrap();
    let proof = terminal.receipt.unwrap();
    let update = IncomingReceipt {
        request_id: req.request_id.clone(),
        chat_id: req.chat_id.clone(),
        message_id: req.message_id.clone(),
        route_id,
        selection,
        generation: 1,
        thread: req.thread.clone(),
        revision: proof.run_revision,
        kind: ReceiptKind::Succeeded,
        harness_id: "fixture".into(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        evidence_id: proof.evidence_id,
    };
    core.with_chat(&s, CLOCK, None, None, |c| {
        assert_eq!(
            c.apply_receipt(&update).unwrap(),
            ReceiptVerdict::Applied(AttemptState::Succeeded)
        );
        assert_eq!(c.apply_receipt(&update).unwrap(), ReceiptVerdict::Duplicate);
    });
    drop(core);
    let reopened = Core::open(file).unwrap();
    let mut replay = Port::default();
    assert_eq!(
        send(&reopened, &mut replay),
        SendVerdict::Attempt(AttemptState::Succeeded)
    );
    assert_eq!(replay.acquired, 0);
    let result = reopened
        .execution_read_run(
            &s.dispatch_caller(s.source_id()),
            &handoff::api::execution::ReadRun {
                request_id: None,
                run_id: None,
                message_id: Some(req.message_id),
            },
        )
        .unwrap();
    assert_eq!(result.runs.len(), 1);
    assert_eq!(&result.runs[0].id, run);
    assert_eq!(result.runs[0].state, "succeeded");
    drop(reopened);
    let spends = count(file, "SELECT count(*) FROM dispatch_grant g JOIN dispatch_run r ON g.spent_by=r.id AND r.grant_id=g.id");
    let runs = count(file, "SELECT count(*) FROM dispatch_run");
    let messages = count(file, "SELECT count(*) FROM chat_messages");
    let links = count(file, "SELECT count(*) FROM compose_attempt_link l JOIN dispatch_run r ON l.run_id=r.id WHERE l.chat_request_id='send'");
    assert_eq!((spends, runs, messages, links), (1, 1, 1, 1));
    json!({"ledger.spends": spends, "ledger.runs": runs, "ledger.links": links, "wire.sends": port.calls.len(),
        "wire.replays": replay.calls.len(), "reopen.messages": messages, "reopen.state": result.runs[0].state})
}
