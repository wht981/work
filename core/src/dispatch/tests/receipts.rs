use super::super::{
    store, RunApprovalObservation, APPROVAL_PENDING, APPROVAL_RESOLVED, DECISION_ALLOW,
    KIND_ACCEPTED, KIND_FAILED, KIND_INTERRUPTED, KIND_NOT_SENT, KIND_PROGRESS, KIND_SUCCEEDED,
    RUN_ACCEPTED, RUN_FAILED, RUN_INTERRUPTED, RUN_NOT_SENT, RUN_SUCCEEDED, RUN_UNKNOWN,
};
use super::{
    accepted_setup, caller, granted_scope, obs_at, obs_for, submit_lost, submit_req, MockExec, EXP,
    NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::Run;

#[test]
fn receipt_validation_dedup_and_transitions() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "sub-1");
    let mismatches = [
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.account_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.profile_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.route_id = "route-x".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.generation = 2;
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.target_version = "B".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.event_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.evidence_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.native_object_id = "".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.observed_at = "now".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", "mystery");
            o.kind = "mystery".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(0);
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(99);
            o
        },
        obs_for(
            &Run {
                id: "missing".into(),
                ..run.clone()
            },
            "e1",
            KIND_ACCEPTED,
        ),
    ];
    for bad in &mismatches {
        let outcome = core.execution_observe_receipt(NOW, bad).unwrap();
        assert!(!outcome.recorded, "必须隔离错配回执：{bad:?}");
    }
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_UNKNOWN
    );

    // Valid acceptance moves unknown -> accepted and records one receipt.
    let outcome = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e1", KIND_ACCEPTED))
        .unwrap();
    assert!(outcome.recorded);
    assert_eq!(outcome.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(outcome.run.as_ref().unwrap().revision, 2);
    assert_eq!(outcome.receipt.as_ref().unwrap().run_revision, 2);

    // Accepted cannot be accepted twice even under a new event id.
    let duplicate_accept = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e2", KIND_ACCEPTED))
        .unwrap();
    assert!(!duplicate_accept.recorded);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);

    // Progress keeps accepted state, increments revision and records receipt.
    let progress_event = "progress-1";
    let progress = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(progress.recorded);
    assert_eq!(progress.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(progress.run.as_ref().unwrap().revision, 3);
    let receipts = core.execution_receipts(&run.id).unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[1].kind, KIND_PROGRESS);
    assert_eq!(receipts[1].run_revision, 3);

    // Same event id + same content is ignored; same event id different
    // content or another run is isolated.
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
            .unwrap()
            .recorded
    );
    let duplicate = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(duplicate
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("忽略重复"));
    let mut conflicting = obs_for(&run, progress_event, KIND_PROGRESS);
    conflicting.evidence_id = "other-evidence".into();
    assert!(
        !core
            .execution_observe_receipt(NOW, &conflicting)
            .unwrap()
            .recorded
    );
    // Same event/evidence/kind but a different observedAt is a content
    // conflict (isolated), not an ignored duplicate.
    let mut other_time = obs_for(&run, progress_event, KIND_PROGRESS);
    other_time.observed_at = "2026-12-25T00:00:01Z".into();
    let conflict_time = core.execution_observe_receipt(NOW, &other_time).unwrap();
    assert!(!conflict_time.recorded);
    assert!(conflict_time
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    // Different nativeRunId is also a content conflict.
    let mut other_native = obs_for(&run, progress_event, KIND_PROGRESS);
    other_native.native_run_id = Some("native-run-other".into());
    let conflict_native = core.execution_observe_receipt(NOW, &other_native).unwrap();
    assert!(!conflict_native.recorded);
    assert!(conflict_native
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 2);

    // Old revision receipt cannot move the newer state.
    let mut old_rev = obs_for(&run, "e3", KIND_SUCCEEDED);
    old_rev.run_revision = Some(2);
    assert!(
        !core
            .execution_observe_receipt(NOW, &old_rev)
            .unwrap()
            .recorded
    );
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_ACCEPTED
    );
    // A matching terminal receipt succeeds and seals the run.
    let mut terminal = obs_for(&run, "e3", KIND_SUCCEEDED);
    terminal.run_revision = Some(3);
    let done = core.execution_observe_receipt(NOW, &terminal).unwrap();
    assert!(done.recorded);
    assert_eq!(done.run.as_ref().unwrap().state, RUN_SUCCEEDED);
    assert_eq!(done.run.as_ref().unwrap().revision, 4);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    for (event, kind) in [("late-1", KIND_PROGRESS), ("late-2", KIND_FAILED)] {
        assert!(
            !core
                .execution_observe_receipt(NOW, &obs_for(&run, event, kind))
                .unwrap()
                .recorded
        );
    }
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_SUCCEEDED
    );
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 3);

    // Direct reliable terminal from unknown and not_sent from unknown.
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let run2 = submit_lost(&mut core, &c, "s2", "sub-2");
    let direct = core
        .execution_observe_receipt(NOW, &obs_at(&run2, "route-2", "term-1", KIND_INTERRUPTED))
        .unwrap();
    assert!(direct.recorded);
    assert_eq!(direct.run.as_ref().unwrap().state, RUN_INTERRUPTED);
    assert!(!store::run(&core.db, &run2.id).unwrap().unwrap().writer_held);

    granted_scope(&mut core, &c, "s3", "edit", "route-3");
    let run3 = submit_lost(&mut core, &c, "s3", "sub-3");
    let zero = core
        .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "proof-1", KIND_NOT_SENT))
        .unwrap();
    assert!(zero.recorded);
    assert_eq!(zero.run.as_ref().unwrap().state, RUN_NOT_SENT);
    assert!(!store::run(&core.db, &run3.id).unwrap().unwrap().writer_held);
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "late-ack", KIND_ACCEPTED),)
            .unwrap()
            .recorded
    );
}

#[test]
fn pending_approval_fences_writer_release_until_resolved() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                route_id: "route-1".into(),
                generation: 1,
                item_id: "item-1".into(),
                native_approval_id: "native-7".into(),
                scope_id: "s1".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    assert_eq!(approval.state, APPROVAL_PENDING);

    // Terminal receipt arrives while an approval is still pending.
    let terminal = core
        .execution_observe_receipt(NOW, &obs_for(&run, "end-1", KIND_FAILED))
        .unwrap();
    assert!(terminal.recorded);
    assert_eq!(terminal.run.as_ref().unwrap().state, RUN_FAILED);
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    granted_scope(&mut core, &c, "s2", "edit", "route-1");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s2", "sub-2"), &mut port)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port.external_calls(), 0);

    // External resolution of the approval releases the fenced writer.
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
        .unwrap();
    assert_eq!(resolved.state, APPROVAL_RESOLVED);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    let mut port2 = MockExec::ready();
    let next = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-2b"), &mut port2)
        .unwrap();
    assert_eq!(next.run.state, RUN_UNKNOWN);
    assert_eq!(port2.send_calls, 1);
}

// Exercise the real Chat -> Dispatch bridge on the D2 offline catalog.
pub(super) mod chat_recovery {
    use super::super::super::{
        ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnProof, ReturnReconcileRequest,
    };
    use super::super::{
        decide_allow, freeze, obs_at, request_approval, scope_with_target, temp_dispatch_db,
    };
    use super::{caller, store, Core, MockExec, EXP, KIND_ACCEPTED, NOW, RUN_ACCEPTED};

    use crate::chat::{AttemptState, CatalogObservation, ReadChatResult, SendRequest, SendVerdict};
    use crate::compose::SessionPrincipal;
    use crate::harness::{
        CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeObservation,
        ReadGrantInput, ScopeFacts, SubscribeRequest,
    };
    use handoff::api::chat::{CreateChat, ReadChat, SaveCheckpoint, SaveMessage, SelectChatTarget};
    use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};

    pub(in crate::dispatch::tests) const CLOCK: i64 = 1_798_156_800;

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
                actions: vec!["new".into(), "send".into()],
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

    fn local_route(core: &mut Core, s: &SessionPrincipal, chat_id: &str) -> (String, i64) {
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
                chat_id,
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
        let caps = core
            .harness_refresh_capabilities(
                &mut Catalog,
                NOW,
                &RefreshHarnessCapabilities {
                    request_id: "catalog".into(),
                    harness_id: harness.id.clone(),
                    scope_id: scope.scope_id.clone(),
                    selection: scope.selection,
                },
            )
            .unwrap()
            .capabilities;
        let route = core
            .harness_preview_route(
                NOW,
                &PreviewSessionRoute {
                    chat_id: chat_id.into(),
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
        assert_eq!(route.capabilities_id, caps.id);
        (route.id, caps.revision)
    }

    fn read_view(view: &str, chat: &str) -> ReadChat {
        ReadChat {
            view: view.into(),
            chat_id: Some(chat.into()),
            message_id: None,
            checkpoint_id: None,
            cursor_id: None,
            limit: Some(10),
            route_id: None,
            options_id: None,
            bot_id: None,
            bot_config_version: None,
            location_id: None,
        }
    }

    fn prepare_message(core: &mut Core, s: &SessionPrincipal) -> (SendRequest, String, i64) {
        let auth = s.chat_auth();
        let chat = core.with_chat(s, CLOCK, None, None, |c| {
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

        let (route, capability_revision) = local_route(core, s, &chat.id);
        let (message, selection) = core.with_chat(s, CLOCK, None, None, |c| {
            let targets = c
                .read_chat(
                    &auth,
                    &ReadChat {
                        route_id: Some(route.clone()),
                        ..read_view("targets", &chat.id)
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
                        route_id: route.clone(),
                        selection: target.selection,
                        generation: 1,
                        revision: capability_revision,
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

        let c = s.dispatch_caller(s.source_id());
        let mut scope = scope_with_target(
            "s",
            "chat.send",
            &route,
            &message.id,
            &message.revision.to_string(),
        );
        scope.origin_id = chat.id.clone();
        scope.content_ref = format!("{}@{}", message.id, message.revision);
        scope.capability_revision = capability_revision;
        core.execution_set_target_version(&message.id, &scope.target_version)
            .unwrap();
        freeze(core, &c, &scope);
        request_approval(core, &c, &scope.id);
        let grant = decide_allow(core, &c, &scope.id);
        core.compose_bind_chat_grant(s, &grant.id, "fixture", Some("local"), 1)
            .unwrap();
        let req = SendRequest {
            request_id: "send".into(),
            chat_id: chat.id,
            message_id: message.id,
            thread: route.clone(),
        };
        (req, route, selection)
    }

    #[derive(Default)]
    struct LookupLog {
        calls: Vec<ReconcileRequest>,
        reply: Option<ReceiptObservation>,
    }

    impl ReconcilePort for LookupLog {
        fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
            true
        }

        fn lookup(&mut self, req: &ReconcileRequest) -> Option<ReceiptObservation> {
            self.calls.push(req.clone());
            self.reply.take()
        }

        fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
            false
        }
        fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
            panic!("unexpected return lookup")
        }
    }

    pub(in crate::dispatch::tests) fn save_new_draft(
        core: &Core,
        s: &SessionPrincipal,
        chat_id: &str,
    ) -> handoff::api::chat::Draft {
        core.with_chat(s, CLOCK, None, None, |chat| {
            let auth = s.chat_auth();
            let draft = chat.open_draft(&auth, chat_id).unwrap();
            chat.save_checkpoint(
                &auth,
                &SaveCheckpoint {
                    request_id: "new-draft".into(),
                    chat_id: chat_id.into(),
                    draft_id: draft.id,
                    expected_revision: draft.revision,
                    text: "重开后继续写".into(),
                    reference_ids: vec![],
                    anchor: 3,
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

    fn assert_original(
        original: &ReconcileRequest,
        run: &handoff::api::execution::Run,
        req: &SendRequest,
        s: &SessionPrincipal,
    ) {
        assert_eq!(original.run_id, run.id);
        assert_eq!(original.grant_id, run.grant_id);
        assert_eq!(original.scope_id, run.scope_id);
        assert_eq!(original.route_ref, req.thread);
        assert_eq!(original.target_id, req.message_id);
        assert_eq!(
            original.content_ref,
            format!("{}@{}", req.message_id, run.target_version)
        );
        assert_eq!(original.origin_id, req.chat_id);
        assert_eq!(original.target_version, run.target_version);
        assert_eq!(original.origin_id, run.origin_id);
        assert_eq!(original.source_id, s.source_id());
        assert_eq!(original.account_id, s.account_id());
        assert_eq!(original.profile_id, s.profile_id());
        assert_eq!(original.generation, 1);
    }

    pub(in crate::dispatch::tests) fn approved_turn(
        core: &mut Core,
    ) -> (SessionPrincipal, SendRequest, String, i64) {
        let s = SessionPrincipal::for_user(
            "user",
            "srcA",
            "acct",
            "prof",
            "local",
            "scope",
            &[
                "read",
                "write",
                "approve",
                "execute",
                "external_read",
                "disclose",
            ],
        );
        let (req, route, selection) = prepare_message(core, &s);
        (s, req, route, selection)
    }

    #[test]
    fn v6_j09_normal() {
        let path = temp_dispatch_db("chat-recovery");
        let mut core = Core::open(&path).unwrap();
        let (s, req, route, selection) = approved_turn(&mut core);
        let auth = s.chat_auth();
        let mut exec = MockExec::ready();
        let sent = core.with_chat(&s, CLOCK, Some(&mut exec), None, |chat| {
            chat.send_message(&auth, &req).unwrap()
        });
        assert_eq!(sent, SendVerdict::Attempt(AttemptState::Unknown));
        let runs = core
            .execution_read_run(
                &caller(),
                &handoff::api::execution::ReadRun {
                    message_id: Some(req.message_id.clone()),
                    run_id: None,
                    request_id: None,
                },
            )
            .unwrap()
            .runs;
        assert_eq!(runs.len(), 1);
        let run = &runs[0];
        let mut lookups = LookupLog::default();
        let first = core.with_chat(&s, CLOCK, None, Some(&mut lookups), |chat| {
            chat.reconcile(&auth, &req.request_id, "first").unwrap()
        });
        assert!(first.queried);
        assert_eq!(first.state, AttemptState::Unknown);
        let draft = save_new_draft(&core, &s, &req.chat_id);
        assert_eq!(draft.text, "重开后继续写");
        drop(core);

        let core = Core::open(&path).unwrap();
        core.with_chat(&s, CLOCK, Some(&mut exec), Some(&mut lookups), |chat| {
            assert_eq!(chat.send_message(&auth, &req).unwrap(), sent);
            assert!(
                !chat
                    .reconcile(&auth, &req.request_id, "first")
                    .unwrap()
                    .queried
            );
        });
        assert_eq!(lookups.calls.len(), 1);
        assert_original(&lookups.calls[0], run, &req, &s);

        let proof = ReceiptObservation {
            target_version: run.target_version.clone(),
            ..obs_at(run, &route, "accepted", KIND_ACCEPTED)
        };
        lookups.reply = Some(proof.clone());
        core.with_chat(&s, CLOCK, None, Some(&mut lookups), |chat| {
            let second = chat.reconcile(&auth, &req.request_id, "second").unwrap();
            assert!(second.queried);
            assert_eq!(second.state, AttemptState::Accepted);
            assert!(
                !chat
                    .reconcile(&auth, &req.request_id, "third")
                    .unwrap()
                    .queried
            );
        });
        assert_eq!(lookups.calls.len(), 2);
        assert_eq!(lookups.calls[0], lookups.calls[1]);
        assert_eq!(
            (
                exec.acquire_calls,
                exec.start_calls,
                exec.send_calls,
                exec.release_calls
            ),
            (1, 1, 1, 1)
        );
        drop(core);

        let core = Core::open(&path).unwrap();
        assert!(
            !core
                .execution_observe_receipt(NOW, &proof)
                .unwrap()
                .recorded
        );
        assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);
        assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
        core.with_chat(&s, CLOCK, None, None, |chat| {
            assert_eq!(chat.open_draft(&auth, &req.chat_id).unwrap(), draft);
            let detail = chat
                .read_chat(
                    &auth,
                    &ReadChat {
                        message_id: Some(req.message_id.clone()),
                        ..read_view("detail", &req.chat_id)
                    },
                )
                .unwrap();
            let ReadChatResult::Detail(detail) = detail else {
                panic!("missing message")
            };
            assert_eq!(detail.attempts.len(), 1);
            let attempt = &detail.attempts[0];
            assert_eq!(attempt.request_id, req.request_id);
            assert_eq!(attempt.route_id, route);
            assert_eq!(attempt.selection, selection);
            assert_eq!(attempt.state, RUN_ACCEPTED);
            assert!(attempt.writer);
            let ReadChatResult::List(page) = chat
                .read_chat(&auth, &read_view("list", &req.chat_id))
                .unwrap()
            else {
                panic!("missing chat")
            };
            assert_eq!(run.target_version, detail.message.revision.to_string());
            assert_eq!(page.chats[0].id, req.chat_id);
            assert!(detail.message.target_id.is_some());
            assert_eq!(page.chats[0].target_id, detail.message.target_id);
        });
        drop(core);
        std::fs::remove_file(path).unwrap();
    }
}
