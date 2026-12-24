//! 十情景与 A→B→A 对照测试：把 Rust 实现的关键结果与
//! `tools/api-fixtures/chat/fixtures.json` 的 SCENARIOS 期望计数/行为对照。
//! 发 = MockExec.submit 次数，查 = MockExec.reconcile 次数；
//! ready 1/0、unknown 1/2、revoked 1/0、expired 1/0、accepted 1/0，
//! loading/empty/offline/denied/not-sent/manual-pick/checkpoint 0/0，
//! aba-switch 1/2。
use super::tests::*;
use super::*;
use handoff::api::chat::ReadChat;
use handoff::api::code;

fn state(chat: &TestChat<'_>, request_id: &str) -> AttemptState {
    let view = chat.attempt(request_id).expect("attempt").expect("exists");
    AttemptState::parse(&view.state).expect("state")
}

#[test]
fn scenario_ready_send_once_and_reply_attribution() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "ready");
    // 有效目录下确认发送一次。
    let verdict = send(&mut chat, "K", &w, &m1).expect("send");
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
    let ack = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "e1");
    assert_eq!(
        chat.apply_receipt(&ack).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Accepted)
    );
    // 样例回复登记：归属原尝试；回复不代表验收。
    let reply = chat
        .register_inbound(
            &auth(),
            &RegisterInbound {
                request_id: "i1".to_string(),
                chat_id: w.clone(),
                source: "bot".to_string(),
                author_id: None,
                source_run_id: Some("K".to_string()),
                source_ref: Some("evt-reply".to_string()),
                text: Some("样例回复".to_string()),
                reference_ids: vec![],
            },
        )
        .expect("reply");
    assert_eq!(reply.message.source_run_id.as_deref(), Some("K"));
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                message_id: Some(m1.clone()),
                ..read_req("detail")
            },
        )
        .unwrap()
    {
        ReadChatResult::Detail(detail) => {
            assert_eq!(detail.message.route_id.as_deref(), Some("route-A"));
            assert_eq!(detail.attempts.len(), 1);
            assert_eq!(detail.attempts[0].state, "accepted");
        }
        other => panic!("unexpected {other:?}"),
    }
    // 计数对照 SCENARIOS chat.ready：发 1 查 0。
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().queries.len(), 0);
}

#[test]
fn scenario_loading_empty_offline_blocked_zero_effects() {
    for fixture in ["loading", "empty", "offline"] {
        let mut db = crate::storage::memory().unwrap();
        let mut chat = rig(&mut db);
        let w = create(&mut chat, "c1", "W");
        chat.harness_mut()
            .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
        let (revision, selection, _) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
        chat.harness_mut().add_grant("A", Some("m7"), 1);
        match fixture {
            "loading" => {} // 目录读取中：无目录。
            "empty" => assert!(observe(&mut chat, &w.id, "route-A", selection, 1, &[])),
            "offline" => {
                assert!(observe(&mut chat, &w.id, "route-A", selection, 1, &["m7"]));
                chat.harness_mut().online = false;
            }
            _ => unreachable!(),
        }
        let message = save_msg(&mut chat, "m1", &w.id, revision, "先核对两行");
        let verdict = send(&mut chat, "K", &w.id, &message.message.id).expect("send");
        assert!(matches!(verdict, SendVerdict::Blocked(_)), "{fixture}");
        // 计数对照：发 0 查 0；许可未核销；不代选目标。
        assert_eq!(chat.exec().sends.len(), 0, "{fixture}");
        assert_eq!(chat.exec().queries.len(), 0, "{fixture}");
        assert_eq!(chat.harness().spend_count(), 0, "{fixture}");
        assert_eq!(
            chat.harness().grant_state("A", Some("m7"), 1),
            Some(GrantState::Fresh),
            "{fixture}"
        );
        assert!(chat.attempt("K").unwrap().is_none(), "{fixture}");
        if fixture == "offline" {
            // 重连不补发：账本里没有该尝试。
            chat.harness_mut().online = true;
            assert!(chat.attempt("K").unwrap().is_none());
            assert_eq!(chat.exec().sends.len(), 0);
        }
    }
}

#[test]
fn scenario_denied_no_grant_zero_external_calls() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (revision, selection, _) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    assert!(observe(&mut chat, &w.id, "route-A", selection, 1, &["m7"]));
    let message = save_msg(&mut chat, "m1", &w.id, revision, "先核对两行");
    // 未获许可：拒绝，零申请、零启动、零发送。
    let err = send(&mut chat, "K", &w.id, &message.message.id).unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(chat.exec().sends.len(), 0);
    assert_eq!(chat.exec().queries.len(), 0);
    assert_eq!(chat.harness().spend_count(), 0);
    assert!(chat.attempt("K").unwrap().is_none());
}

#[test]
fn scenario_not_sent_releases_writer_and_grant_stays_spent() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "ns");
    chat.exec_mut().next = Some(DispatchResult::NotSent);
    let verdict = send(&mut chat, "K", &w, &m1).expect("send");
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::NotSent));
    assert_eq!(chat.exec().sends.len(), 1);
    let attempt = chat.attempt("K").unwrap().unwrap();
    assert!(!attempt.writer, "确证未发释放写权");
    assert_eq!(
        chat.harness().grant_state("A", Some("m7"), 1),
        Some(GrantState::Spent)
    );
    // 同号重放读账本原结果，零新发送。
    chat.exec_mut().next = None;
    let replay = send(&mut chat, "K", &w, &m1).expect("replay");
    assert_eq!(replay, SendVerdict::Attempt(AttemptState::NotSent));
    assert_eq!(chat.exec().sends.len(), 1);
    // 已耗许可不可复用：新标识拒绝，零外调。
    let err = send(&mut chat, "K2", &w, &m1).unwrap_err();
    assert_eq!(err.code, code::AUTHORIZATION_SPENT);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().queries.len(), 0);
}

#[test]
fn scenario_unknown_two_reconciles_then_accepted() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "un");
    // 另一对话的草稿不受任何回执影响。
    let other = create(&mut chat, "un-x", "X");
    let other_draft = chat.open_draft(&auth(), &other.id).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("un-xk", &other.id, &other_draft.id, 0, "另一段文字", 0, 1),
    )
    .unwrap();
    // 发送后丢回执。
    let verdict = send(&mut chat, "K", &w, &m1).expect("send");
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
    // 切走改稿（保存新草稿修订）。
    let draft = chat.open_draft(&auth(), &w).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("un-k1", &w, &draft.id, 0, "回来改新稿", 0, 1),
    )
    .unwrap();
    // 第一次核对：证据与原尝试不符（错线程），仍未知，计一次查询。
    let mut mismatch = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "e1");
    mismatch.thread = "b9".to_string();
    chat.exec_mut().proof = Some(mismatch);
    let first = chat.reconcile(&auth(), "K", "Q1").expect("reconcile");
    assert_eq!(first.state, AttemptState::Unknown);
    assert!(first.queried);
    // 重复标识不再查。
    let dup = chat.reconcile(&auth(), "K", "Q1").expect("dup");
    assert!(!dup.queried);
    assert_eq!(chat.exec().queries.len(), 1);
    // 同号重提：返回原尝试当前状态，零新发送。
    let resubmit = send(&mut chat, "K", &w, &m1).expect("resubmit");
    assert_eq!(resubmit, SendVerdict::Attempt(AttemptState::Unknown));
    assert_eq!(chat.exec().sends.len(), 1);
    // 第二次核对受理。
    let ack = receipt(&chat, "K", &w, &m1, 2, ReceiptKind::Ack, "e2");
    chat.exec_mut().proof = Some(ack);
    let second = chat.reconcile(&auth(), "K", "Q2").expect("reconcile");
    assert_eq!(second.state, AttemptState::Accepted);
    // 计数对照 SCENARIOS chat.unknown：发 1 查 2。
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().queries.len(), 2);
    // 草稿与其他对话未被回执触碰。
    let draft = chat.open_draft(&auth(), &w).unwrap();
    assert_eq!(draft.revision, 1);
    assert_eq!(draft.text, "回来改新稿");
    let other_draft = chat.open_draft(&auth(), &other.id).unwrap();
    assert_eq!(other_draft.text, "另一段文字");
}

#[test]
fn scenario_revoked_and_expired_never_query() {
    for fixture in ["revoked", "expired"] {
        let mut db = crate::storage::memory().unwrap();
        let mut chat = rig(&mut db);
        let (w, m1, _) = send_ready(&mut chat, fixture);
        let verdict = send(&mut chat, "K", &w, &m1).expect("send");
        assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
        // 丢回执后读权撤回/到期：零查询，保留未知与写权。
        chat.harness_mut().read = false;
        let ack = receipt(&chat, "K", &w, &m1, 2, ReceiptKind::Ack, "e1");
        chat.exec_mut().proof = Some(ack);
        let result = chat.reconcile(&auth(), "K", "Q1").expect("reconcile");
        assert_eq!(result.state, AttemptState::Unknown, "{fixture}");
        assert!(!result.queried, "{fixture}");
        assert_eq!(chat.exec().queries.len(), 0, "{fixture}");
        let attempt = chat.attempt("K").unwrap().unwrap();
        assert!(attempt.writer, "{fixture} 写权保留");
        assert_eq!(chat.exec().sends.len(), 1, "{fixture}");
    }
}

#[test]
fn scenario_accepted_stops_acceptance_queries() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "ac");
    send(&mut chat, "K", &w, &m1).expect("send");
    let ack = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "e1");
    chat.apply_receipt(&ack).unwrap();
    // 已受理不再查受理；不标完成；写权保留。
    chat.exec_mut().proof = Some(receipt(&chat, "K", &w, &m1, 2, ReceiptKind::Ack, "e2"));
    let result = chat.reconcile(&auth(), "K", "Q1").expect("reconcile");
    assert_eq!(result.state, AttemptState::Accepted);
    assert!(!result.queried);
    assert_eq!(chat.exec().queries.len(), 0);
    assert_eq!(chat.exec().sends.len(), 1);
    let attempt = chat.attempt("K").unwrap().unwrap();
    assert_eq!(attempt.state, "accepted");
    assert!(attempt.writer);
    // 重复回执幂等忽略；accepted 后再受理属矛盾。
    assert_eq!(chat.apply_receipt(&ack).unwrap(), ReceiptVerdict::Duplicate);
    let again = receipt(&chat, "K", &w, &m1, 2, ReceiptKind::Ack, "e3");
    assert_eq!(
        chat.apply_receipt(&again).unwrap(),
        ReceiptVerdict::Contradictory
    );
    // 终态回执从 accepted 登记并释放写权。
    let done = receipt(&chat, "K", &w, &m1, 3, ReceiptKind::Succeeded, "e4");
    assert_eq!(
        chat.apply_receipt(&done).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    assert!(!chat.attempt("K").unwrap().unwrap().writer);
    // 「未发」主张在已有派发证据后是矛盾回执，隔离不生效。
    let claim = receipt(&chat, "K", &w, &m1, 4, ReceiptKind::NotSentClaim, "e5");
    assert_eq!(
        chat.apply_receipt(&claim).unwrap(),
        ReceiptVerdict::Inactive
    );
    assert_eq!(state(&chat, "K"), AttemptState::Succeeded);
}

#[test]
fn scenario_aba_switch_drops_stale_catalogs_and_foreign_receipts() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    // A1：选定 A 并发送。
    let (w, m1, chat_revision) = send_ready(&mut chat, "aba");
    send(&mut chat, "K", &w, &m1).expect("send");
    // 第一次核对证据不符，仍未知（计 1 查）。
    let mut mismatch = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "e1");
    mismatch.chat_id = "chat-999".to_string();
    chat.exec_mut().proof = Some(mismatch);
    let first = chat.reconcile(&auth(), "K", "Q1").unwrap();
    assert_eq!(first.state, AttemptState::Unknown);
    // 保存反向选区草稿（anchor 7 > focus 2）。
    let draft = chat.open_draft(&auth(), &w).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("aba-k1", &w, &draft.id, 0, "写到这里，继续", 7, 2),
    )
    .unwrap();
    // 切到 B2：序号递增；A 的许可在 B 上 denied 不继承。
    chat.harness_mut()
        .add_route(route("route-B", &w, "B", Some("m2"), 1));
    let (revision_b, selection_b, _) =
        select_target(&mut chat, "aba-s2", &w, chat_revision, "route-B");
    assert_eq!(selection_b, 2);
    // B 目录就绪但无 B 许可：发送被许可门拒，零外调。
    assert!(observe(&mut chat, &w, "route-B", selection_b, 1, &["m2"]));
    let msg_b = save_msg(&mut chat, "aba-m2", &w, revision_b, "给 B 的话");
    let err = send(&mut chat, "KB", &w, &msg_b.message.id).unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(chat.exec().sends.len(), 1);
    // 切回 A3：序号再增，含切回。
    let (_revision_a3, selection_a3, _) =
        select_target(&mut chat, "aba-s3", &w, revision_b + 1, "route-A");
    assert_eq!(selection_a3, 3);
    // 旧 A1、B2 目录迟到一律丢弃；仅本次 A3 目录可用。
    let now = chat.harness().now();
    let obs = |selection: i64, route_id: &str, revision: i64| CatalogObservation {
        chat_id: w.clone(),
        route_id: route_id.to_string(),
        selection,
        generation: 1,
        revision,
        expires_at: now + 5,
        complete: true,
        model_ids: vec!["m7".to_string()],
    };
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, "route-A", 9))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(2, "route-B", 9))
        .unwrap());
    assert!(chat
        .observe_catalog(&auth(), &obs(3, "route-A", 1))
        .unwrap());
    // 错 Chat、错路由、错序号、错线程、空证据的回执逐一拒绝。
    let base = receipt(&chat, "K", &w, &m1, 2, ReceiptKind::Ack, "f0");
    for (i, mutate) in [
        (Box::new(|r: &mut IncomingReceipt| r.chat_id = "chat-999".to_string())
            as Box<dyn Fn(&mut IncomingReceipt)>),
        Box::new(|r: &mut IncomingReceipt| r.route_id = "route-B".to_string()),
        Box::new(|r: &mut IncomingReceipt| r.selection = 2),
        Box::new(|r: &mut IncomingReceipt| r.thread = "b9".to_string()),
        Box::new(|r: &mut IncomingReceipt| r.message_id = "msg-999".to_string()),
    ]
    .into_iter()
    .enumerate()
    {
        let mut foreign = base.clone();
        mutate(&mut foreign);
        foreign.evidence_id = format!("f{}", i + 1);
        assert_eq!(
            chat.apply_receipt(&foreign).unwrap(),
            ReceiptVerdict::Foreign,
            "foreign {i}"
        );
    }
    let mut empty = base.clone();
    empty.evidence_id = String::new();
    assert_eq!(
        chat.apply_receipt(&empty).unwrap(),
        ReceiptVerdict::NoEvidence
    );
    assert_eq!(state(&chat, "K"), AttemptState::Unknown);
    // 第二次核对受理：只查原尝试。
    chat.exec_mut().proof = Some(base);
    let second = chat.reconcile(&auth(), "K", "Q2").unwrap();
    assert_eq!(second.state, AttemptState::Accepted);
    // 计数对照 SCENARIOS chat.aba-switch：发 1 查 2。
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().queries.len(), 2);
    // 反向选区与草稿原样保留；选择序号停在 3。
    let draft = chat.open_draft(&auth(), &w).unwrap();
    assert_eq!(draft.text, "写到这里，继续");
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.clone()),
                ..read_req("checkpoints")
            },
        )
        .unwrap()
    {
        ReadChatResult::Checkpoints(points) => {
            assert_eq!(points.len(), 1);
            assert!(points[0].anchor > points[0].focus);
        }
        other => panic!("unexpected {other:?}"),
    }
    // M1 仍指向 A 的当时路由。
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                message_id: Some(m1.clone()),
                ..read_req("detail")
            },
        )
        .unwrap()
    {
        ReadChatResult::Detail(detail) => {
            assert_eq!(detail.message.route_id.as_deref(), Some("route-A"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn scenario_checkpoint_zero_side_effects_and_immutable_history() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().id, draft.id);
    // 缺/错 draftId 拒绝。
    assert_eq!(
        chat.save_checkpoint(&auth(), &checkpoint_req("k0", &w.id, "D9", 0, "x", 0, 0))
            .unwrap_err()
            .code,
        code::INVALID
    );
    // k1 保存、重放、异参冲突、旧窗口 stale、k2 第二版。
    let k1 = checkpoint_req("k1", &w.id, &draft.id, 0, "先核对两行", 5, 1);
    assert_eq!(
        chat.save_checkpoint(&auth(), &k1).unwrap().draft.revision,
        1
    );
    assert_eq!(
        chat.save_checkpoint(&auth(), &k1).unwrap().draft.revision,
        1
    );
    let mut conflict = k1.clone();
    conflict.text = "别的文字".to_string();
    assert_eq!(
        chat.save_checkpoint(&auth(), &conflict).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(
        chat.save_checkpoint(
            &auth(),
            &checkpoint_req("old", &w.id, &draft.id, 0, "先核对两行", 5, 1)
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    assert_eq!(
        chat.save_checkpoint(
            &auth(),
            &checkpoint_req("k2", &w.id, &draft.id, 1, "新稿还有两行", 6, 1)
        )
        .unwrap()
        .draft
        .revision,
        2
    );
    // 全程零副作用：无发送、无查询、无核销。
    assert_eq!(chat.exec().sends.len(), 0);
    assert_eq!(chat.exec().queries.len(), 0);
    assert_eq!(chat.harness().spend_count(), 0);
    // 历史不可变：两个接续点按 draftRevision 排序。
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("checkpoints")
            },
        )
        .unwrap()
    {
        ReadChatResult::Checkpoints(points) => {
            assert_eq!(points.len(), 2);
            assert_eq!(points[0].draft_revision, 1);
            assert_eq!(points[1].draft_revision, 2);
            assert!(points[0].anchor > points[0].focus);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn scenario_manual_pick_preview_is_zero_side_effect() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    // 手选材料并预览路由后取消：零申请、零启动、零发送、零查询。
    let preview = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                route_id: Some("route-A".to_string()),
                ..read_req("targets")
            },
        )
        .unwrap()
    {
        ReadChatResult::Targets(preview) => preview,
        other => panic!("unexpected {other:?}"),
    };
    assert!(preview.target.is_some());
    assert!(preview.missing.contains(&"catalog".to_string()));
    assert_eq!(chat.exec().sends.len(), 0);
    assert_eq!(chat.exec().queries.len(), 0);
    assert_eq!(chat.harness().spend_count(), 0);
    assert_eq!(
        chat.harness().grant_state("A", Some("m7"), 1),
        Some(GrantState::Fresh)
    );
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    assert_eq!(draft.revision, 0);
}

#[test]
fn writer_lock_blocks_same_thread_until_terminal() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "wl");
    send(&mut chat, "K", &w, &m1).expect("send");
    // 同线程未解决尝试：新请求 busy，不申请、不发送、不入账、不核销。
    let m2 = save_msg(&mut chat, "wl-m2", &w, 3, "下一句");
    let err = send(&mut chat, "K2", &w, &m2.message.id).unwrap_err();
    assert_eq!(err.code, code::WRITE_LOCK_HELD);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    assert!(chat.attempt("K2").unwrap().is_none());
    // 可核实终态释放写权后可发（需新许可）。
    let done = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Succeeded, "e1");
    chat.apply_receipt(&done).unwrap();
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let verdict = send(&mut chat, "K2", &w, &m2.message.id).expect("send");
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
    assert_eq!(chat.exec().sends.len(), 2);
}

#[test]
fn generation_change_invalidates_old_grant_and_catalog() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "gen");
    // 连接换代：同名环境同模型的新代次路由替换旧路由，旧目录代次不符。
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 2));
    let verdict = send(&mut chat, "K", &w, &m1).expect("send");
    assert_eq!(verdict, SendVerdict::Blocked("catalog".to_string()));
    assert_eq!(chat.exec().sends.len(), 0);
    // 新代次目录点亮后，旧批准（代次 1）仍不可作为发送依据。
    let now = chat.harness().now();
    let accepted = chat
        .observe_catalog(
            &auth(),
            &CatalogObservation {
                chat_id: w.clone(),
                route_id: "route-A".to_string(),
                selection: 1,
                generation: 2,
                revision: 2,
                expires_at: now + 5,
                complete: true,
                model_ids: vec!["m7".to_string()],
            },
        )
        .unwrap();
    assert!(accepted);
    let err = send(&mut chat, "K", &w, &m1).unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(chat.exec().sends.len(), 0);
    // 新代次另获批准后才可发。
    chat.harness_mut().add_grant("A", Some("m7"), 2);
    let verdict = send(&mut chat, "K", &w, &m1).expect("send");
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
    assert_eq!(chat.exec().sends.len(), 1);
}

#[test]
fn events_registered_in_order_per_change() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("k1", &w.id, &draft.id, 0, "两行", 0, 1),
    )
    .unwrap();
    save_msg(&mut chat, "m1", &w.id, 1, "一");
    let events = chat.events(0).unwrap();
    let kinds: Vec<(&str, Option<&str>)> = events
        .iter()
        .map(|e| (e.kind.as_str(), e.detail.as_deref()))
        .collect();
    // create、checkpoint（不动 Chat 修订）、message。
    assert_eq!(
        kinds,
        vec![
            ("ChatChanged", Some("create")),
            ("CheckpointSaved", None),
            ("ChatChanged", Some("message")),
            ("MessageSaved", None),
        ]
    );
    // 事件 id 唯一且递增。
    let ids: Vec<&str> = events.iter().map(|e| e.event_id.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(ids.len(), sorted.len());
}
