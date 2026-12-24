//! 单元测试：正常/失败路径、边界、错误分类与零副作用计数。
//! 共享模拟端口（MockHarness/MockExec）供 scenario_tests 复跑十情景对照。
use super::*;
use handoff::api::chat::{
    ChangeChat, CorrectMessageTarget, CreateChat, ReadChat, RelocateCheckpoint, SaveCheckpoint,
    SaveMessage, SelectChatTarget,
};
use handoff::api::{code, ApiError};
use rusqlite::Connection;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct MockHarness {
    pub routes: HashMap<String, RouteSnapshot>,
    pub grants: std::cell::RefCell<HashMap<(String, Option<String>, i64), GrantState>>,
    pub spends: std::cell::RefCell<Vec<GrantKey>>,
    pub now: i64,
    pub online: bool,
    pub read: bool,
    pub materials: HashMap<String, MaterialInfo>,
    pub versions: HashMap<(String, String), MaterialState>,
}

impl MockHarness {
    pub(crate) fn new() -> Self {
        Self {
            now: 1_000,
            online: true,
            read: true,
            ..Default::default()
        }
    }
    pub(crate) fn add_route(&mut self, route: RouteSnapshot) {
        self.routes.insert(route.route_id.clone(), route);
    }
    pub(crate) fn add_grant(&mut self, harness: &str, model: Option<&str>, generation: i64) {
        self.grants.borrow_mut().insert(
            (harness.to_string(), model.map(str::to_string), generation),
            GrantState::Fresh,
        );
    }
    pub(crate) fn grant_state(
        &self,
        harness: &str,
        model: Option<&str>,
        generation: i64,
    ) -> Option<GrantState> {
        self.grants
            .borrow()
            .get(&(harness.to_string(), model.map(str::to_string), generation))
            .copied()
    }
    pub(crate) fn spend_count(&self) -> usize {
        self.spends.borrow().len()
    }
}

impl ChatHarnessPort for MockHarness {
    fn route(&self, route_id: &str) -> Option<RouteSnapshot> {
        self.routes.get(route_id).cloned()
    }
    fn grant(&self, key: &GrantKey) -> Option<GrantState> {
        self.grants
            .borrow()
            .get(&(key.harness_id.clone(), key.model_id.clone(), key.generation))
            .copied()
    }
    fn spend_grant(&self, _tx: &rusqlite::Transaction<'_>, key: &GrantKey) -> bool {
        // 生产实现由 #70 在同一 SQLite 事务内核销；替身用 RefCell 演示语义。
        let mut grants = self.grants.borrow_mut();
        let slot = grants.get_mut(&(key.harness_id.clone(), key.model_id.clone(), key.generation));
        match slot {
            Some(state) if *state == GrantState::Fresh => {
                *state = GrantState::Spent;
                drop(grants);
                self.spends.borrow_mut().push(key.clone());
                true
            }
            _ => false,
        }
    }
    fn now(&self) -> i64 {
        self.now
    }
    fn online(&self) -> bool {
        self.online
    }
    fn read_live(&self, _key: &GrantKey) -> bool {
        self.read && self.online
    }
    fn material(&self, material_id: &str) -> Option<MaterialInfo> {
        self.materials.get(material_id).cloned()
    }
    fn material_version(&self, material_id: &str, version_id: &str) -> MaterialState {
        self.versions
            .get(&(material_id.to_string(), version_id.to_string()))
            .copied()
            .unwrap_or(MaterialState::Missing)
    }
}

#[derive(Default)]
pub(crate) struct MockExec {
    pub sends: Vec<FrozenSend>,
    pub queries: Vec<String>,
    pub next: Option<DispatchResult>,
    pub proof: Option<IncomingReceipt>,
}

impl ChatExecutionPort for MockExec {
    fn submit(&mut self, frozen: &FrozenSend) -> DispatchResult {
        self.sends.push(frozen.clone());
        self.next.unwrap_or(DispatchResult::Sent)
    }
    fn reconcile(&mut self, _frozen: &FrozenSend, query_id: &str) -> Option<IncomingReceipt> {
        self.queries.push(query_id.to_string());
        self.proof.clone()
    }
}

pub(crate) type TestChat<'a> = Chat<'a, MockHarness, MockExec>;

pub(crate) fn auth() -> ChatAuth {
    ChatAuth::full("user-1")
}

pub(crate) fn custom_auth(
    actor: &str,
    read: bool,
    write: bool,
    execute: bool,
    dispose: bool,
    external_read: bool,
) -> ChatAuth {
    ChatAuth {
        actor: actor.to_string(),
        account_id: String::new(),
        profile_id: String::new(),
        read,
        write,
        execute,
        dispose,
        external_read,
    }
}

pub(crate) fn rig(db: &mut Connection) -> TestChat<'_> {
    Chat::new(db, MockHarness::new(), MockExec::default()).expect("init")
}

pub(crate) fn route(
    id: &str,
    chat_id: &str,
    harness: &str,
    model: Option<&str>,
    generation: i64,
) -> RouteSnapshot {
    RouteSnapshot {
        route_id: id.to_string(),
        chat_id: chat_id.to_string(),
        harness_id: harness.to_string(),
        source_id: format!("vendor-{harness}"),
        account_id: "acct1".to_string(),
        profile_id: "prof1".to_string(),
        model_id: model.map(str::to_string),
        generation,
        locations: vec!["loc-1".to_string()],
    }
}

pub(crate) fn create(
    chat: &mut TestChat<'_>,
    request_id: &str,
    title: &str,
) -> handoff::api::chat::Chat {
    chat.create_chat(
        &auth(),
        &CreateChat {
            request_id: request_id.to_string(),
            title: title.to_string(),
            source_chat_id: None,
            expected_revision: None,
            cutoff_message_id: None,
            cutoff_revision: None,
            reference_ids: vec![],
        },
    )
    .expect("create chat")
    .chat
}

pub(crate) fn create_req(request_id: &str, title: &str) -> CreateChat {
    CreateChat {
        request_id: request_id.to_string(),
        title: title.to_string(),
        source_chat_id: None,
        expected_revision: None,
        cutoff_message_id: None,
        cutoff_revision: None,
        reference_ids: vec![],
    }
}

pub(crate) fn read_req(view: &str) -> ReadChat {
    ReadChat {
        view: view.to_string(),
        chat_id: None,
        message_id: None,
        checkpoint_id: None,
        cursor_id: None,
        limit: None,
        route_id: None,
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: None,
    }
}

/// 预览并选定目标，返回 (chat 新修订, selection, target_id)。
pub(crate) fn select_target(
    chat: &mut TestChat<'_>,
    request_id: &str,
    chat_id: &str,
    expected: i64,
    route_id: &str,
) -> (i64, i64, String) {
    let preview = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(chat_id.to_string()),
                route_id: Some(route_id.to_string()),
                ..read_req("targets")
            },
        )
        .expect("preview")
    {
        ReadChatResult::Targets(preview) => preview,
        other => panic!("unexpected {other:?}"),
    };
    let target = preview.target.expect("candidate");
    let result = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: request_id.to_string(),
                chat_id: chat_id.to_string(),
                expected_revision: expected,
                target_id: Some(target.id.clone()),
                location_id: None,
            },
        )
        .expect("select");
    (result.chat.revision, result.selection, target.id)
}

pub(crate) fn observe(
    chat: &mut TestChat<'_>,
    chat_id: &str,
    route_id: &str,
    selection: i64,
    revision: i64,
    models: &[&str],
) -> bool {
    chat.observe_catalog(
        &auth(),
        &CatalogObservation {
            chat_id: chat_id.to_string(),
            route_id: route_id.to_string(),
            selection,
            generation: 1,
            revision,
            expires_at: chat.harness().now() + 5,
            complete: true,
            model_ids: models.iter().map(|s| s.to_string()).collect(),
        },
    )
    .expect("observe")
}

pub(crate) fn save_msg(
    chat: &mut TestChat<'_>,
    request_id: &str,
    chat_id: &str,
    expected: i64,
    text: &str,
) -> SaveMessageResult {
    chat.save_message(
        &auth(),
        &SaveMessage {
            request_id: request_id.to_string(),
            chat_id: chat_id.to_string(),
            expected_revision: expected,
            text: text.to_string(),
            reference_ids: vec![],
            target_id: None,
            draft_revision: None,
        },
    )
    .expect("save message")
}

/// 标准可发送场景：A 环境、m7、代次 1、许可 fresh、目录就绪、消息已存。
/// 返回 (chat_id, message_id, chat_revision)。
pub(crate) fn send_ready(chat: &mut TestChat<'_>, prefix: &str) -> (String, String, i64) {
    let w = create(chat, &format!("{prefix}-c"), "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (revision, selection, _) = select_target(chat, &format!("{prefix}-s"), &w.id, 1, "route-A");
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    assert!(observe(chat, &w.id, "route-A", selection, 1, &["m7"]));
    let message = save_msg(chat, &format!("{prefix}-m"), &w.id, revision, "先核对两行");
    (w.id, message.message.id, message.chat_revision)
}

pub(crate) fn send(
    chat: &mut TestChat<'_>,
    request_id: &str,
    chat_id: &str,
    message_id: &str,
) -> ChatResult<SendVerdict> {
    chat.send_message(
        &auth(),
        &SendRequest {
            request_id: request_id.to_string(),
            chat_id: chat_id.to_string(),
            message_id: message_id.to_string(),
            thread: "a7".to_string(),
        },
    )
}

/// 构造一条与尝试逐字段匹配的回执；各字段可再改错以构造外来回执。
pub(crate) fn receipt(
    chat: &TestChat<'_>,
    request_id: &str,
    chat_id: &str,
    message_id: &str,
    revision: i64,
    kind: ReceiptKind,
    evidence: &str,
) -> IncomingReceipt {
    let attempt = chat.attempt(request_id).expect("attempt").expect("exists");
    IncomingReceipt {
        request_id: request_id.to_string(),
        chat_id: chat_id.to_string(),
        message_id: message_id.to_string(),
        route_id: attempt.route_id,
        selection: attempt.selection,
        generation: 1,
        thread: "a7".to_string(),
        revision,
        kind,
        harness_id: "A".to_string(),
        source_id: "vendor-A".to_string(),
        account_id: "acct1".to_string(),
        profile_id: "prof1".to_string(),
        evidence_id: evidence.to_string(),
    }
}

pub(crate) fn checkpoint_req(
    request_id: &str,
    chat_id: &str,
    draft_id: &str,
    expected: i64,
    text: &str,
    anchor: i64,
    focus: i64,
) -> SaveCheckpoint {
    SaveCheckpoint {
        request_id: request_id.to_string(),
        chat_id: chat_id.to_string(),
        draft_id: draft_id.to_string(),
        expected_revision: expected,
        text: text.to_string(),
        reference_ids: vec![],
        anchor,
        focus,
        scroll_top: 63.0,
        focus_area: "draft".to_string(),
        material_id: None,
        material_version_id: None,
        position_id: None,
    }
}

#[test]
fn utf16_offsets_validate_and_reverse_selection_survives() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).expect("open draft");
    // 失败零副作用：草稿修订不动、无新事件。
    let events_before = chat.events(0).unwrap().len();
    for bad in [(-1, 0), (2, 0), (0, 5), (0, -1)] {
        let err = chat
            .save_checkpoint(
                &auth(),
                &checkpoint_req("bad", &w.id, &draft.id, 0, "a🪴b", bad.0, bad.1),
            )
            .unwrap_err();
        assert_eq!(err.code, code::INVALID, "bad offsets {bad:?}");
    }
    let draft_now = chat.open_draft(&auth(), &w.id).unwrap();
    assert_eq!(draft_now.revision, 0);
    assert_eq!(chat.events(0).unwrap().len(), events_before);
    // 反向选区 anchor 7 > focus 2 合法且原样保留。
    let saved = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("k1", &w.id, &draft.id, 0, "写到这里，继续", 7, 2),
        )
        .expect("save");
    assert_eq!(saved.draft.revision, 1);
    assert!(saved.checkpoint.anchor > saved.checkpoint.focus);
    let restored = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                checkpoint_id: Some(saved.checkpoint.id.clone()),
                ..read_req("restore")
            },
        )
        .expect("restore")
    {
        ReadChatResult::Restore(view) => *view,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(restored.mode, "restore");
    assert_eq!(restored.anchor, 7);
    assert_eq!(restored.focus, 2);
    assert_eq!(restored.text, "写到这里，继续");
}

#[test]
fn scene_validation_rejects_bad_scroll_area_and_material_triple() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    let mut req = checkpoint_req("k1", &w.id, &draft.id, 0, "两行", 0, 0);
    for bad_scroll in [f64::NAN, f64::INFINITY, -1.0] {
        req.scroll_top = bad_scroll;
        req.request_id = format!("scroll-{bad_scroll}");
        let err = chat.save_checkpoint(&auth(), &req).unwrap_err();
        assert_eq!(err.code, code::INVALID);
    }
    req.scroll_top = 0.0;
    req.focus_area = "window".to_string();
    req.request_id = "area".to_string();
    assert_eq!(
        chat.save_checkpoint(&auth(), &req).unwrap_err().code,
        code::INVALID
    );
    // 材料三元组必须同时有或同时无。
    req.focus_area = "draft".to_string();
    req.material_id = Some("paper".to_string());
    req.request_id = "triple".to_string();
    assert_eq!(
        chat.save_checkpoint(&auth(), &req).unwrap_err().code,
        code::INVALID
    );
    // 材料焦点须有位置。
    req.focus_area = "material".to_string();
    req.material_version_id = Some("v1".to_string());
    req.position_id = None;
    req.request_id = "focus".to_string();
    assert_eq!(
        chat.save_checkpoint(&auth(), &req).unwrap_err().code,
        code::INVALID
    );
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().revision, 0);
}

#[test]
fn draft_id_stable_and_required_for_save() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    // 首次打开幂等分配稳定 draftId，分配本身不产生修订与事件。
    let first = chat.open_draft(&auth(), &w.id).unwrap();
    let second = chat.open_draft(&auth(), &w.id).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.revision, 0);
    assert_eq!(chat.events(0).unwrap().len(), 1); // 仅 CreateChat 事件
                                                  // 缺/错 draftId 拒绝。
    for bad_id in ["", "draft-999"] {
        let err = chat
            .save_checkpoint(
                &auth(),
                &checkpoint_req("k1", &w.id, bad_id, 0, "两行", 0, 1),
            )
            .unwrap_err();
        assert_eq!(err.code, code::INVALID);
    }
    // 错 Chat 的 draftId 拒绝。
    let other = create(&mut chat, "c2", "X");
    let other_draft = chat.open_draft(&auth(), &other.id).unwrap();
    let err = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("k2", &w.id, &other_draft.id, 0, "两行", 0, 1),
        )
        .unwrap_err();
    assert_eq!(err.code, code::INVALID);
}

#[test]
fn request_ledger_replay_and_conflict() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    let req = checkpoint_req("k1", &w.id, &draft.id, 0, "两行", 0, 1);
    let first = chat.save_checkpoint(&auth(), &req).expect("save");
    let events = chat.events(0).unwrap().len();
    // 同号同参重放：返回原结果，不二次写、不递增修订、不产生事件。
    let replayed = chat.save_checkpoint(&auth(), &req).expect("replay");
    assert_eq!(first, replayed);
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().revision, 1);
    assert_eq!(chat.events(0).unwrap().len(), events);
    // 同号异参冲突，零副作用。
    let mut changed = req.clone();
    changed.text = "别的文字".to_string();
    let err = chat.save_checkpoint(&auth(), &changed).unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().revision, 1);
    // 旧窗口 stale：整笔拒绝，可见新修订。
    let stale_req = checkpoint_req("old", &w.id, &draft.id, 0, "两行", 0, 1);
    let err = chat.save_checkpoint(&auth(), &stale_req).unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().revision, 1);
    // 基于新修订的第二稿成功。
    let second = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("k2", &w.id, &draft.id, 1, "新稿还有两行", 6, 1),
        )
        .expect("second save");
    assert_eq!(second.draft.revision, 2);
}

#[test]
fn restore_old_revision_preview_and_relocate_on_material_change() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut().materials.insert(
        "paper".to_string(),
        MaterialInfo {
            state: MaterialState::Available,
            current_version_id: Some("vC".to_string()),
        },
    );
    chat.harness_mut().versions.insert(
        ("paper".to_string(), "vC".to_string()),
        MaterialState::Available,
    );
    chat.harness_mut().versions.insert(
        ("paper".to_string(), "vD".to_string()),
        MaterialState::Available,
    );
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    let mut req = checkpoint_req("k1", &w.id, &draft.id, 0, "先核对两行", 5, 1);
    req.focus_area = "material".to_string();
    req.material_id = Some("paper".to_string());
    req.material_version_id = Some("vC".to_string());
    req.position_id = Some("p7".to_string());
    let first = chat.save_checkpoint(&auth(), &req).expect("save");
    let mut second_req = checkpoint_req("k2", &w.id, &draft.id, 1, "新稿", 0, 1);
    second_req.focus_area = "material".to_string();
    second_req.material_id = Some("paper".to_string());
    second_req.material_version_id = Some("vC".to_string());
    second_req.position_id = Some("p8".to_string());
    let second = chat.save_checkpoint(&auth(), &second_req).expect("second");
    let restore = |chat: &TestChat<'_>, id: &str| match chat.read_chat(
        &auth(),
        &ReadChat {
            chat_id: Some(w.id.clone()),
            checkpoint_id: Some(id.to_string()),
            ..read_req("restore")
        },
    ) {
        Ok(ReadChatResult::Restore(view)) => *view,
        other => panic!("unexpected {other:?}"),
    };
    let old = restore(&chat, &first.checkpoint.id);
    assert_eq!(old.mode, "preview");
    assert_eq!(old.text, "先核对两行");
    chat.harness_mut()
        .materials
        .get_mut("paper")
        .unwrap()
        .current_version_id = Some("vD".to_string());
    let moved = restore(&chat, &first.checkpoint.id);
    assert_eq!(moved.mode, "relocate");
    assert_eq!(moved.position_id, None);
    assert_eq!(moved.focus_area, "draft");
    assert_eq!(moved.notice.as_deref(), Some("原版本不可用，请重新定位。"));
    let err = chat
        .relocate_checkpoint(
            &auth(),
            &RelocateCheckpoint {
                request_id: "k3-old".to_string(),
                chat_id: w.id.clone(),
                checkpoint_id: first.checkpoint.id.clone(),
                expected_revision: 2,
                material_id: "paper".to_string(),
                material_version_id: "vD".to_string(),
                position_id: "p9".to_string(),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().text, "新稿");
    let relocated = chat
        .relocate_checkpoint(
            &auth(),
            &RelocateCheckpoint {
                request_id: "k3".to_string(),
                chat_id: w.id.clone(),
                checkpoint_id: second.checkpoint.id.clone(),
                expected_revision: 2,
                material_id: "paper".to_string(),
                material_version_id: "vD".to_string(),
                position_id: "p9".to_string(),
            },
        )
        .expect("relocate");
    assert_eq!(relocated.draft.revision, 3);
    assert_eq!(relocated.draft.text, "新稿");
    assert_eq!(
        relocated.checkpoint.material_version_id.as_deref(),
        Some("vD")
    );
    let origin = restore(&chat, &first.checkpoint.id);
    assert_eq!(origin.mode, "relocate");
    assert_eq!(origin.checkpoint.material_version_id.as_deref(), Some("vC"));
    assert_eq!(origin.text, "先核对两行");
    let current = restore(&chat, &relocated.checkpoint.id);
    assert_eq!(current.mode, "restore");
    assert_eq!(current.text, "新稿");
}

#[test]
fn relocate_rejects_wrong_material_and_stale_confirmation() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut().materials.insert(
        "paper".to_string(),
        MaterialInfo {
            state: MaterialState::Available,
            current_version_id: Some("vC".to_string()),
        },
    );
    for v in ["vC", "vD"] {
        chat.harness_mut().versions.insert(
            ("paper".to_string(), v.to_string()),
            MaterialState::Available,
        );
    }
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    let material_req = |request_id: &str, expected: i64, text: &str, version: &str| {
        let mut req = checkpoint_req(request_id, &w.id, &draft.id, expected, text, 5, 1);
        req.focus_area = "material".to_string();
        req.material_id = Some("paper".to_string());
        req.material_version_id = Some(version.to_string());
        req.position_id = Some("p7".to_string());
        req
    };
    let first = chat
        .save_checkpoint(&auth(), &material_req("k1", 0, "先核对两行", "vC"))
        .unwrap();
    let relocate = |chat: &mut TestChat<'_>,
                    request_id: &str,
                    checkpoint_id: &str,
                    expected: i64,
                    material: &str,
                    version: &str| {
        chat.relocate_checkpoint(
            &auth(),
            &RelocateCheckpoint {
                request_id: request_id.to_string(),
                chat_id: w.id.clone(),
                checkpoint_id: checkpoint_id.to_string(),
                expected_revision: expected,
                material_id: material.to_string(),
                material_version_id: version.to_string(),
                position_id: "p9".to_string(),
            },
        )
    };
    assert_eq!(
        relocate(&mut chat, "r1", &first.checkpoint.id, 1, "other", "vD")
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        relocate(&mut chat, "r2", &first.checkpoint.id, 1, "paper", "vX")
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    chat.save_checkpoint(&auth(), &material_req("k2", 1, "新稿内容够长", "vC"))
        .unwrap();
    let events_before = chat.events(0).unwrap().len();
    let err = relocate(&mut chat, "r3-old", &first.checkpoint.id, 2, "paper", "vD").unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    let after_reject = chat.open_draft(&auth(), &w.id).unwrap();
    assert_eq!(after_reject.revision, 2);
    assert_eq!(after_reject.text, "新稿内容够长");
    assert_eq!(chat.events(0).unwrap().len(), events_before);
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
        ReadChatResult::Checkpoints(points) => assert_eq!(points.len(), 2),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        relocate(&mut chat, "r3", &first.checkpoint.id, 1, "paper", "vD")
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    let current = chat
        .save_checkpoint(&auth(), &material_req("k3", 2, "当前材料稿够长", "vC"))
        .unwrap();
    chat.harness_mut()
        .materials
        .get_mut("paper")
        .unwrap()
        .current_version_id = Some("vD".to_string());
    let relocated =
        relocate(&mut chat, "r4", &current.checkpoint.id, 3, "paper", "vD").expect("relocate");
    assert_eq!(relocated.draft.revision, 4);
    assert_eq!(relocated.draft.text, "当前材料稿够长");
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap().revision, 4);
    let latest = chat
        .save_checkpoint(&auth(), &material_req("k4", 4, "撤权前草稿够长", "vD"))
        .unwrap();
    chat.harness_mut().materials.get_mut("paper").unwrap().state = MaterialState::Withdrawn;
    assert_eq!(
        relocate(&mut chat, "r5", &latest.checkpoint.id, 5, "paper", "vD")
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(
        chat.open_draft(&auth(), &w.id).unwrap().revision,
        5,
        "撤回后零写入"
    );
    match chat.read_chat(
        &auth(),
        &ReadChat {
            chat_id: Some(w.id.clone()),
            checkpoint_id: Some(first.checkpoint.id.clone()),
            ..read_req("restore")
        },
    ) {
        Err(e) => assert_eq!(e.code, code::AUTHORIZATION_WITHDRAWN),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn fork_validates_source_cutoff_and_keeps_fresh_draft() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("k1", &w.id, &draft.id, 0, "原稿", 0, 1),
    )
    .unwrap();
    let message = save_msg(&mut chat, "m1", &w.id, 1, " cutoff 前的一句");
    let fork = |chat: &mut TestChat<'_>,
                request_id: &str,
                expected: Option<i64>,
                cutoff: Option<&str>,
                cutoff_rev: Option<i64>| {
        chat.create_chat(
            &auth(),
            &CreateChat {
                request_id: request_id.to_string(),
                title: "分叉".to_string(),
                source_chat_id: Some(w.id.clone()),
                expected_revision: expected,
                cutoff_message_id: cutoff.map(str::to_string),
                cutoff_revision: cutoff_rev,
                reference_ids: vec![],
            },
        )
    };
    // 分叉字段须成组。
    let mut incomplete = create_req("f0", "分叉");
    incomplete.source_chat_id = Some(w.id.clone());
    assert_eq!(
        chat.create_chat(&auth(), &incomplete).unwrap_err().code,
        code::INVALID
    );
    // 源修订不符。
    assert_eq!(
        fork(&mut chat, "f1", Some(1), Some(&message.message.id), Some(1))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    // 截止消息修订不符。
    assert_eq!(
        fork(&mut chat, "f2", Some(2), Some(&message.message.id), Some(9))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    // 截止消息错属。
    let other = create(&mut chat, "c2", "X");
    let other_msg = save_msg(&mut chat, "m2", &other.id, 1, "别的对话");
    assert_eq!(
        fork(
            &mut chat,
            "f3",
            Some(2),
            Some(&other_msg.message.id),
            Some(1)
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    // 成功分叉：带来源与截止点，不带走草稿。
    let forked = fork(&mut chat, "f4", Some(2), Some(&message.message.id), Some(1)).expect("fork");
    assert_eq!(forked.chat.source_chat_id.as_deref(), Some(w.id.as_str()));
    assert_eq!(
        forked.chat.cutoff_message_id.as_deref(),
        Some(message.message.id.as_str())
    );
    let fork_draft = chat.open_draft(&auth(), &forked.chat.id).unwrap();
    assert_ne!(fork_draft.id, draft.id);
    assert_eq!(fork_draft.revision, 0);
    assert_eq!(fork_draft.text, "");
}

#[test]
fn archive_restore_delete_and_impact() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let change = |chat: &mut TestChat<'_>,
                  request_id: &str,
                  expected: i64,
                  change: &str,
                  impact: Option<String>| {
        chat.change_chat(
            &auth(),
            &ChangeChat {
                request_id: request_id.to_string(),
                chat_id: w.id.clone(),
                expected_revision: expected,
                change: change.to_string(),
                impact_id: impact,
            },
        )
    };
    // 重复归档拒绝；归档后再发言拒绝。
    let archived = change(&mut chat, "a1", 1, "archive", None).expect("archive");
    assert_eq!(archived.chat.as_ref().unwrap().state, "archived");
    assert_eq!(
        change(&mut chat, "a2", 2, "archive", None)
            .unwrap_err()
            .code,
        code::INVALID
    );
    let err = save_msg_err(&mut chat, "m1", &w.id, 2, "归档后");
    assert_eq!(err.code, code::INVALID);
    // 恢复后可发言。
    let restored = change(&mut chat, "a3", 2, "restore", None).expect("restore");
    assert_eq!(restored.chat.as_ref().unwrap().state, "active");
    let msg = save_msg(&mut chat, "m1", &w.id, 3, "恢复后发言");
    assert_eq!(msg.chat_revision, 4);
    // 删除须有效 impactId；影响有变化拒绝。
    let impact = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("impact")
            },
        )
        .expect("impact")
    {
        ReadChatResult::Impact(impact) => impact,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(impact.messages, 1);
    save_msg(&mut chat, "m2", &w.id, 4, "影响已变化");
    assert_eq!(
        change(&mut chat, "d1", 5, "delete", Some(impact.impact_id.clone()))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    // 重新预览后删除成功；旧 id 不再可见、不可复用。
    let impact2 = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("impact")
            },
        )
        .unwrap()
    {
        ReadChatResult::Impact(impact) => impact,
        other => panic!("unexpected {other:?}"),
    };
    let deleted = change(&mut chat, "d2", 5, "delete", Some(impact2.impact_id)).expect("delete");
    assert!(deleted.chat.is_none());
    assert!(deleted.delete_receipt.is_some());
    assert_eq!(
        chat.open_draft(&auth(), &w.id).unwrap_err().code,
        code::TARGET_MISSING
    );
    let again = create(&mut chat, "c3", "W");
    assert_ne!(again.id, w.id);
}

pub(crate) fn save_msg_err(
    chat: &mut TestChat<'_>,
    request_id: &str,
    chat_id: &str,
    expected: i64,
    text: &str,
) -> ApiError {
    chat.save_message(
        &auth(),
        &SaveMessage {
            request_id: request_id.to_string(),
            chat_id: chat_id.to_string(),
            expected_revision: expected,
            text: text.to_string(),
            reference_ids: vec![],
            target_id: None,
            draft_revision: None,
        },
    )
    .unwrap_err()
}

#[test]
fn list_and_messages_paginate_with_cursors() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let mut ids = Vec::new();
    for i in 0..3 {
        // 逐个推进时钟，保证 updatedAt 有序。
        chat.harness_mut().now += 1;
        ids.push(create(&mut chat, &format!("c{i}"), &format!("W{i}")).id);
    }
    let page = |cursor: Option<String>, limit: i64| match chat.read_chat(
        &auth(),
        &ReadChat {
            cursor_id: cursor,
            limit: Some(limit),
            ..read_req("list")
        },
    ) {
        Ok(ReadChatResult::List(page)) => page,
        other => panic!("unexpected {other:?}"),
    };
    let first = page(None, 2);
    assert_eq!(first.chats.len(), 2);
    assert_eq!(first.chats[0].id, ids[2]);
    let cursor = first.cursor.clone().expect("cursor");
    let second = page(Some(cursor.id.clone()), 2);
    assert_eq!(second.chats.len(), 1);
    assert!(second.cursor.is_none());
    // 过期游标重取快照。
    chat.harness_mut().now += CURSOR_TTL_FOR_TEST + 1;
    let err = chat
        .read_chat(
            &auth(),
            &ReadChat {
                cursor_id: Some(cursor.id),
                limit: Some(2),
                ..read_req("list")
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::INVALID);
    // limit 边界。
    for bad in [0, 101] {
        let err = chat
            .read_chat(
                &auth(),
                &ReadChat {
                    limit: Some(bad),
                    ..read_req("list")
                },
            )
            .unwrap_err();
        assert_eq!(err.code, code::INVALID);
    }
    // 消息按 sequence 正序分页。
    let w = &ids[0];
    save_msg(&mut chat, "m1", w, 1, "一");
    save_msg(&mut chat, "m2", w, 2, "二");
    let messages = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.clone()),
                ..read_req("messages")
            },
        )
        .unwrap()
    {
        ReadChatResult::Messages(page) => page,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(messages.messages.len(), 2);
    assert!(messages.messages[0].sequence < messages.messages[1].sequence);
}

// 与 actions.rs 的 CURSOR_TTL 保持一致（逻辑秒）。
const CURSOR_TTL_FOR_TEST: i64 = 3600;

#[test]
fn select_target_checks_revision_ownership_route_and_location() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    // 修订不符。
    let err = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "s0".to_string(),
                chat_id: w.id.clone(),
                expected_revision: 9,
                target_id: None,
                location_id: None,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    let (revision, selection, target) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    assert_eq!((revision, selection), (2, 1));
    // 其他 Chat 的候选不能选。
    let other = create(&mut chat, "c2", "X");
    chat.harness_mut()
        .add_route(route("route-X", &other.id, "A", Some("m7"), 1));
    let foreign = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(other.id.clone()),
                route_id: Some("route-X".to_string()),
                ..read_req("targets")
            },
        )
        .unwrap()
    {
        ReadChatResult::Targets(preview) => preview.target.unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    let err = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "s2".to_string(),
                chat_id: w.id.clone(),
                expected_revision: revision,
                target_id: Some(foreign.id),
                location_id: None,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    // 路由失效：选择时复核拒绝，不回退旧目标。
    chat.harness_mut().routes.remove("route-A");
    let err = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "s3".to_string(),
                chat_id: w.id.clone(),
                expected_revision: revision,
                target_id: Some(target.clone()),
                location_id: None,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    // 位置与路由范围不符拒绝。
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let err = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "s4".to_string(),
                chat_id: w.id.clone(),
                expected_revision: revision,
                target_id: Some(target),
                location_id: Some("loc-999".to_string()),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    // 清除目标：target_revision 前进、选择序号递增。
    let cleared = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "s5".to_string(),
                chat_id: w.id.clone(),
                expected_revision: revision,
                target_id: None,
                location_id: None,
            },
        )
        .expect("clear");
    assert!(cleared.chat.target_id.is_none());
    assert_eq!(cleared.selection, 2);
    assert_eq!(cleared.chat.target_revision, cleared.chat.revision);
}

#[test]
fn catalog_admission_drops_stale_expired_incomplete_and_older() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (_, selection, _) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    assert_eq!(selection, 1);
    let obs = |selection: i64, revision: i64, expires: i64, complete: bool| CatalogObservation {
        chat_id: w.id.clone(),
        route_id: "route-A".to_string(),
        selection,
        generation: 1,
        revision,
        expires_at: expires,
        complete,
        model_ids: vec!["m7".to_string()],
    };
    let now = chat.harness().now();
    // 错序号、过期、不完整一律丢弃。
    assert!(!chat
        .observe_catalog(&auth(), &obs(9, 1, now + 5, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, 1, now, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, 1, now + 5, false))
        .unwrap());
    // 接纳后再到的不更高修订丢弃；更高修订替换。
    assert!(chat
        .observe_catalog(&auth(), &obs(1, 2, now + 5, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, 2, now + 5, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, 1, now + 9, true))
        .unwrap());
    assert!(chat
        .observe_catalog(&auth(), &obs(1, 3, now + 1, true))
        .unwrap());
    // 切换选择后旧序号目录丢弃，且不清空现状。
    chat.harness_mut()
        .add_route(route("route-B", &w.id, "B", Some("m2"), 1));
    select_target(&mut chat, "s2", &w.id, 2, "route-B");
    assert!(!chat
        .observe_catalog(&auth(), &obs(1, 9, now + 9, true))
        .unwrap());
}

#[test]
fn save_message_checks_and_correction_appends() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (revision, _, target) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    // 空原话且无引用拒绝。
    let err = save_msg_err(&mut chat, "m0", &w.id, revision, "");
    assert_eq!(err.code, code::INVALID);
    let saved = chat
        .save_message(
            &auth(),
            &SaveMessage {
                request_id: "m1".to_string(),
                chat_id: w.id.clone(),
                expected_revision: revision,
                text: "原话".to_string(),
                reference_ids: vec![],
                target_id: Some(target.clone()),
                draft_revision: None,
            },
        )
        .expect("save");
    // 冻结当时 routeId；作者由宿主绑定。
    assert_eq!(saved.message.route_id.as_deref(), Some("route-A"));
    assert_eq!(saved.message.author_id.as_deref(), Some("user-1"));
    assert_eq!(saved.message.sequence, 1);
    // 事件：ChatChanged(message) + MessageSaved。
    let events = chat.events(0).unwrap();
    let kinds: Vec<_> = events
        .iter()
        .map(|e| (e.kind.as_str(), e.detail.as_deref()))
        .collect();
    assert!(kinds.contains(&("ChatChanged", Some("message"))));
    assert!(kinds.contains(&("MessageSaved", None)));
    // 纠正只追加修订：原话、原路由、时间不变。
    chat.harness_mut()
        .add_route(route("route-B", &w.id, "B", Some("m2"), 1));
    let target_b = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                route_id: Some("route-B".to_string()),
                ..read_req("targets")
            },
        )
        .unwrap()
    {
        ReadChatResult::Targets(preview) => preview.target.unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    let corrected = chat
        .correct_message_target(
            &auth(),
            &CorrectMessageTarget {
                request_id: "cm1".to_string(),
                chat_id: w.id.clone(),
                message_id: saved.message.id.clone(),
                expected_revision: 1,
                target_id: target_b.id.clone(),
            },
        )
        .expect("correct");
    assert_eq!(corrected.message.revision, 2);
    assert_eq!(corrected.message.target_id, Some(target_b.id));
    assert_eq!(corrected.message.route_id.as_deref(), Some("route-A"));
    assert_eq!(corrected.message.text.as_deref(), Some("原话"));
    assert_eq!(corrected.message.created_at, saved.message.created_at);
    // 旧消息修订纠正 stale。
    let err = chat
        .correct_message_target(
            &auth(),
            &CorrectMessageTarget {
                request_id: "cm2".to_string(),
                chat_id: w.id.clone(),
                message_id: saved.message.id.clone(),
                expected_revision: 1,
                target_id: target.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    // detail 视图返回纠正历史。
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                message_id: Some(saved.message.id.clone()),
                ..read_req("detail")
            },
        )
        .unwrap()
    {
        ReadChatResult::Detail(detail) => {
            assert_eq!(detail.corrections.len(), 1);
            assert_eq!(detail.corrections[0].revision, 2);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn draft_revision_must_match_saved_content() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    chat.save_checkpoint(
        &auth(),
        &checkpoint_req("k1", &w.id, &draft.id, 0, "已存稿", 0, 1),
    )
    .unwrap();
    let mut with_draft = |request_id: &str, text: &str, draft_revision: i64| {
        chat.save_message(
            &auth(),
            &SaveMessage {
                request_id: request_id.to_string(),
                chat_id: w.id.clone(),
                expected_revision: 1,
                text: text.to_string(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: Some(draft_revision),
            },
        )
    };
    // 原文与已存稿一致才放行。
    with_draft("m1", "已存稿", 1).expect("from saved draft");
    assert_eq!(
        with_draft("m2", "改过的话", 1).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    assert_eq!(
        with_draft("m3", "已存稿", 9).unwrap_err().code,
        code::REVISION_MISMATCH
    );
}

#[test]
fn authorization_gates_hide_and_refuse() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let read_only = ChatAuth {
        actor: "user-1".to_string(),
        account_id: String::new(),
        profile_id: String::new(),
        read: true,
        write: false,
        execute: false,
        dispose: false,
        external_read: false,
    };
    let none = ChatAuth {
        actor: "user-2".to_string(),
        account_id: String::new(),
        profile_id: String::new(),
        read: false,
        write: false,
        execute: false,
        dispose: false,
        external_read: false,
    };
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    // 无写权：写入拒绝。
    let err = chat
        .save_checkpoint(
            &read_only,
            &checkpoint_req("k1", &w.id, &draft.id, 0, "两行", 0, 1),
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    // 无读权：读取拒绝且不泄露对象是否存在。
    let err = chat.read_chat(&none, &read_req("list")).unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    let err = chat.open_draft(&none, &w.id).unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    let err = chat.open_draft(&none, "chat-999").unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
}

#[test]
fn reopen_recovers_saved_revisions_only() {
    let dir = std::env::temp_dir().join(format!(
        "work-chat-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("work.sqlite");
    let (chat_id, draft_id) = {
        let mut db = crate::storage::open(&path).unwrap();
        let mut chat = rig(&mut db);
        let w = create(&mut chat, "c1", "W");
        let draft = chat.open_draft(&auth(), &w.id).unwrap();
        chat.save_checkpoint(
            &auth(),
            &checkpoint_req("k1", &w.id, &draft.id, 0, "跨重开稿", 4, 1),
        )
        .unwrap();
        (w.id, draft.id)
    };
    {
        let mut db = crate::storage::open(&path).unwrap();
        let mut chat = rig(&mut db);
        // 重开：draftId 稳定，已保存修订恢复。
        let draft = chat.open_draft(&auth(), &chat_id).unwrap();
        assert_eq!(draft.id, draft_id);
        assert_eq!(draft.revision, 1);
        assert_eq!(draft.text, "跨重开稿");
        match chat
            .read_chat(
                &auth(),
                &ReadChat {
                    chat_id: Some(chat_id.clone()),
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
        // 重放旧 requestId 仍读账本原结果，不二次写。
        let replayed = chat
            .save_checkpoint(
                &auth(),
                &checkpoint_req("k1", &chat_id, &draft_id, 0, "跨重开稿", 4, 1),
            )
            .unwrap();
        assert_eq!(replayed.draft.revision, 1);
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn inbound_register_dedups_by_source_ref() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let inbound = |request_id: &str, source: &str, source_ref: Option<&str>| RegisterInbound {
        request_id: request_id.to_string(),
        chat_id: w.id.clone(),
        source: source.to_string(),
        author_id: None,
        source_run_id: Some("K".to_string()),
        source_ref: source_ref.map(str::to_string),
        text: Some("样例回复".to_string()),
        reference_ids: vec![],
    };
    // 页面不能伪造 user 来源。
    assert_eq!(
        chat.register_inbound(&auth(), &inbound("i0", "user", Some("e0")))
            .unwrap_err()
            .code,
        code::INVALID
    );
    // 原生回复须有来源证据。
    assert_eq!(
        chat.register_inbound(&auth(), &inbound("i1", "native", None))
            .unwrap_err()
            .code,
        code::INVALID
    );
    let first = chat
        .register_inbound(&auth(), &inbound("i1", "bot", Some("evt-1")))
        .expect("inbound");
    assert_eq!(first.message.source, "bot");
    assert_eq!(first.message.source_run_id.as_deref(), Some("K"));
    // 同来源事件去重：不重复登记。
    let dup = chat
        .register_inbound(&auth(), &inbound("i2", "bot", Some("evt-1")))
        .expect("dup");
    assert_eq!(dup.message.id, first.message.id);
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("messages")
            },
        )
        .unwrap()
    {
        ReadChatResult::Messages(page) => assert_eq!(page.messages.len(), 1),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn send_replay_is_idempotent_across_correction_selection_generation_and_route_removal() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, chat_rev) = send_ready(&mut chat, "rep");
    chat.harness_mut()
        .add_route(route("route-B", &w, "B", Some("m2"), 1));
    let target_b = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.clone()),
                route_id: Some("route-B".to_string()),
                ..read_req("targets")
            },
        )
        .unwrap()
    {
        ReadChatResult::Targets(preview) => preview.target.unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    let corrected = chat
        .correct_message_target(
            &auth(),
            &CorrectMessageTarget {
                request_id: "rep-cm".to_string(),
                chat_id: w.clone(),
                message_id: m1.clone(),
                expected_revision: 1,
                target_id: target_b.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(corrected.message.revision, 2);
    assert_eq!(corrected.message.route_id.as_deref(), Some("route-A"));
    // 纠正后同号重放仍返回原尝试状态。
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    // 选择切换后同号重放仍返回原尝试状态。
    let selected = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "rep-sel2".to_string(),
                chat_id: w.clone(),
                expected_revision: chat_rev + 1,
                target_id: Some(target_b.id.clone()),
                location_id: None,
            },
        )
        .unwrap();
    assert_eq!(selected.selection, 2);
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    // 连接换代后同号重放仍返回原尝试状态。
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 2));
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    // 原路由移除后同号重放仍返回原尝试状态。
    chat.harness_mut().routes.remove("route-A");
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    // 原尝试已 Accepted 时重放仍返回 Accepted，不新增派发/核销。
    let ack = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "rep-e1");
    assert_eq!(
        chat.apply_receipt(&ack).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Accepted)
    );
    assert_eq!(
        send(&mut chat, "K", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Accepted)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    // 同号异参仍冲突。
    let wrong = SendRequest {
        request_id: "K".to_string(),
        chat_id: w.clone(),
        message_id: m1.clone(),
        thread: "b9".to_string(),
    };
    assert_eq!(
        chat.send_message(&auth(), &wrong).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(chat.exec().sends.len(), 1);
}

#[test]
fn corrected_target_routes_new_attempts_while_preserving_history() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, chat_rev) = send_ready(&mut chat, "ct");
    assert_eq!(
        send(&mut chat, "K1", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    let done = receipt(&chat, "K1", &w, &m1, 1, ReceiptKind::Succeeded, "ct-e1");
    assert_eq!(
        chat.apply_receipt(&done).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    chat.harness_mut()
        .add_route(route("route-B", &w, "B", Some("m2"), 1));
    let target_b = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.clone()),
                route_id: Some("route-B".to_string()),
                ..read_req("targets")
            },
        )
        .unwrap()
    {
        ReadChatResult::Targets(preview) => preview.target.unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    let corrected = chat
        .correct_message_target(
            &auth(),
            &CorrectMessageTarget {
                request_id: "ct-cm".to_string(),
                chat_id: w.clone(),
                message_id: m1.clone(),
                expected_revision: 1,
                target_id: target_b.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(corrected.message.route_id.as_deref(), Some("route-A"));
    let selected = chat
        .select_chat_target(
            &auth(),
            &SelectChatTarget {
                request_id: "ct-sel2".to_string(),
                chat_id: w.clone(),
                expected_revision: chat_rev + 1,
                target_id: Some(target_b.id.clone()),
                location_id: None,
            },
        )
        .unwrap();
    chat.harness_mut().add_grant("B", Some("m2"), 1);
    assert!(observe(
        &mut chat,
        &w,
        "route-B",
        selected.selection,
        1,
        &["m2"]
    ));
    assert_eq!(
        send(&mut chat, "K2", &w, &m1).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 2);
    assert_eq!(chat.exec().sends[1].route_id, "route-B");
    assert_eq!(chat.exec().sends[1].message_revision, 2);
    assert_eq!(
        chat.attempt("K1").unwrap().unwrap().route_id.as_str(),
        "route-A"
    );
    assert_eq!(
        chat.attempt("K2").unwrap().unwrap().route_id.as_str(),
        "route-B"
    );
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
            assert_eq!(detail.message.target_id, Some(target_b.id.clone()));
        }
        other => panic!("unexpected {other:?}"),
    }
    // 新目标路由消失后新尝试拒绝，不退回旧路由。
    chat.harness_mut().routes.remove("route-B");
    assert_eq!(
        send(&mut chat, "K3", &w, &m1).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert_eq!(chat.exec().sends.len(), 2);
}

#[test]
fn receipt_source_matrix_requires_matching_frozen_identity() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "rs");
    send(&mut chat, "K", &w, &m1).expect("send");
    let base = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "base");
    let mutations: Vec<(&str, Box<dyn Fn(&mut IncomingReceipt)>)> = vec![
        (
            "harness",
            Box::new(|r: &mut IncomingReceipt| r.harness_id = "B".to_string()),
        ),
        (
            "source",
            Box::new(|r: &mut IncomingReceipt| r.source_id = "vendor-EVIL".to_string()),
        ),
        (
            "account",
            Box::new(|r: &mut IncomingReceipt| r.account_id = "acct2".to_string()),
        ),
        (
            "profile",
            Box::new(|r: &mut IncomingReceipt| r.profile_id = "prof2".to_string()),
        ),
    ];
    for (i, (name, mutate)) in mutations.iter().enumerate() {
        let mut foreign = base.clone();
        mutate(&mut foreign);
        foreign.evidence_id = format!("foreign-{i}");
        assert_eq!(
            chat.apply_receipt(&foreign).unwrap(),
            ReceiptVerdict::Foreign,
            "{name}"
        );
        assert_eq!(
            chat.attempt("K").unwrap().unwrap().state,
            "unknown",
            "{name}"
        );
    }
    let accepted = receipt(&chat, "K", &w, &m1, 1, ReceiptKind::Ack, "ok");
    assert_eq!(
        chat.apply_receipt(&accepted).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Accepted)
    );
}

#[test]
fn reconcile_validates_route_ownership_generation_and_registers_query_first() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (w, m1, _) = send_ready(&mut chat, "rc");
    send(&mut chat, "K", &w, &m1).expect("send");
    // 原路由改属本 Chat 之外：零外调降级。
    chat.harness_mut()
        .add_route(route("route-A", "chat-other", "A", Some("m7"), 1));
    let r = chat.reconcile(&auth(), "K", "Q1").unwrap();
    assert!(!r.queried);
    assert_eq!(r.state, AttemptState::Unknown);
    assert_eq!(chat.exec().queries.len(), 0);
    // 恢复归属后 Q1 已登记，同号不再查。
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 1));
    let r = chat.reconcile(&auth(), "K", "Q1").unwrap();
    assert!(!r.queried);
    assert_eq!(chat.exec().queries.len(), 0);
    let r = chat.reconcile(&auth(), "K", "Q2").unwrap();
    assert!(r.queried);
    assert_eq!(chat.exec().queries.len(), 1);
    // 连接换代：与冻结代次不符，零外调。
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 2));
    let r = chat.reconcile(&auth(), "K", "Q3").unwrap();
    assert!(!r.queried);
    assert_eq!(r.state, AttemptState::Unknown);
    assert_eq!(chat.exec().queries.len(), 1);
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 1));
    let r = chat.reconcile(&auth(), "K", "Q4").unwrap();
    assert!(r.queried);
    assert_eq!(chat.exec().queries.len(), 2);
    // 路由移除：零外调。
    chat.harness_mut().routes.remove("route-A");
    let r = chat.reconcile(&auth(), "K", "Q5").unwrap();
    assert!(!r.queried);
    assert_eq!(chat.exec().queries.len(), 2);
    // 撤权：Q6 先登记后零查；恢复读权后同号不再查，新号才查一次。
    chat.harness_mut()
        .add_route(route("route-A", &w, "A", Some("m7"), 1));
    chat.harness_mut().read = false;
    let r = chat.reconcile(&auth(), "K", "Q6").unwrap();
    assert!(!r.queried);
    assert_eq!(chat.exec().queries.len(), 2);
    chat.harness_mut().read = true;
    let r = chat.reconcile(&auth(), "K", "Q6").unwrap();
    assert!(!r.queried);
    assert_eq!(chat.exec().queries.len(), 2);
    let r = chat.reconcile(&auth(), "K", "Q7").unwrap();
    assert!(r.queried);
    assert_eq!(chat.exec().queries.len(), 3);
}

#[test]
fn write_requires_read_and_delete_requires_dispose() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let write_only = custom_auth("user-1", false, true, true, true, true);
    // 写权但无读权：创建与保存均拒绝且零写入。
    assert_eq!(
        chat.create_chat(&write_only, &create_req("c-ro", "W"))
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(chat.events(0).unwrap().len(), 0);
    let w = create(&mut chat, "c1", "W");
    let err = chat
        .save_message(
            &write_only,
            &SaveMessage {
                request_id: "m-ro".to_string(),
                chat_id: w.id.clone(),
                expected_revision: 1,
                text: "无权写入".to_string(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(chat.events(0).unwrap().len(), 1);
    // 删除缺处置权拒绝；归档不要求处置权。
    let impact = match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("impact")
            },
        )
        .unwrap()
    {
        ReadChatResult::Impact(impact) => impact,
        other => panic!("unexpected {other:?}"),
    };
    let no_dispose = custom_auth("user-1", true, true, true, false, true);
    let err = chat
        .change_chat(
            &no_dispose,
            &ChangeChat {
                request_id: "del-no".to_string(),
                chat_id: w.id.clone(),
                expected_revision: 1,
                change: "delete".to_string(),
                impact_id: Some(impact.impact_id),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert!(chat.open_draft(&auth(), &w.id).is_ok());
    let archived = chat
        .change_chat(
            &no_dispose,
            &ChangeChat {
                request_id: "arch-ok".to_string(),
                chat_id: w.id.clone(),
                expected_revision: 1,
                change: "archive".to_string(),
                impact_id: None,
            },
        )
        .unwrap();
    assert_eq!(archived.chat.unwrap().state, "archived");
}

#[test]
fn catalog_refresh_and_reconcile_require_external_read() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (_, selection, _) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    let no_ext = custom_auth("user-1", true, true, true, true, false);
    let now = chat.harness().now();
    let err = chat
        .observe_catalog(
            &no_ext,
            &CatalogObservation {
                chat_id: w.id.clone(),
                route_id: "route-A".to_string(),
                selection,
                generation: 1,
                revision: 1,
                expires_at: now + 5,
                complete: true,
                model_ids: vec!["m7".to_string()],
            },
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    let catalogs: i64 = chat
        .db
        .query_row("SELECT count(*) FROM chat_catalog", [], |r| r.get(0))
        .unwrap();
    assert_eq!(catalogs, 0);
    // 原尝试核对同样要求 external_read，零外调。
    let mut db2 = crate::storage::memory().unwrap();
    let mut chat2 = rig(&mut db2);
    let (w2, m2, _) = send_ready(&mut chat2, "ex");
    send(&mut chat2, "K", &w2, &m2).expect("send");
    let err = chat2.reconcile(&no_ext, "K", "Q1").unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(chat2.exec().queries.len(), 0);
    assert_eq!(chat2.attempt("K").unwrap().unwrap().state, "unknown");
}

#[test]
fn inbound_conflict_quarantine_and_archived_reject() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let inbound = |request_id: &str, source_ref: &str, text: &str| RegisterInbound {
        request_id: request_id.to_string(),
        chat_id: w.id.clone(),
        source: "bot".to_string(),
        author_id: None,
        source_run_id: Some("K".to_string()),
        source_ref: Some(source_ref.to_string()),
        text: Some(text.to_string()),
        reference_ids: vec![],
    };
    let first = chat
        .register_inbound(&auth(), &inbound("i1", "evt-1", "样例回复"))
        .expect("inbound");
    // 同来源事件同内容：幂等返回旧消息。
    let dup = chat
        .register_inbound(&auth(), &inbound("i2", "evt-1", "样例回复"))
        .expect("dup");
    assert_eq!(dup.message.id, first.message.id);
    // 同来源事件异内容：拒绝、隔离留痕、不覆盖原消息。
    let err = chat
        .register_inbound(&auth(), &inbound("i3", "evt-1", "不同内容"))
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    let conflicts: i64 = chat
        .db
        .query_row("SELECT count(*) FROM chat_inbound_conflicts", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(conflicts, 1);
    let detail: String = chat
        .db
        .query_row(
            "SELECT detail FROM chat_inbound_conflicts LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(detail.contains("text"), "{detail}");
    let mut diff_run = inbound("i4", "evt-1", "样例回复");
    diff_run.source_run_id = Some("K2".to_string());
    assert_eq!(
        chat.register_inbound(&auth(), &diff_run).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    let conflicts: i64 = chat
        .db
        .query_row("SELECT count(*) FROM chat_inbound_conflicts", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(conflicts, 2);
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("messages")
            },
        )
        .unwrap()
    {
        ReadChatResult::Messages(page) => {
            assert_eq!(page.messages.len(), 1);
            assert_eq!(page.messages[0].text.as_deref(), Some("样例回复"));
        }
        other => panic!("unexpected {other:?}"),
    }
    // 归档后不得再登记入站。
    chat.change_chat(
        &auth(),
        &ChangeChat {
            request_id: "arch".to_string(),
            chat_id: w.id.clone(),
            expected_revision: 2,
            change: "archive".to_string(),
            impact_id: None,
        },
    )
    .unwrap();
    assert_eq!(
        chat.register_inbound(&auth(), &inbound("i5", "evt-2", "归档后"))
            .unwrap_err()
            .code,
        code::INVALID
    );
    match chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(w.id.clone()),
                ..read_req("messages")
            },
        )
        .unwrap()
    {
        ReadChatResult::Messages(page) => assert_eq!(page.messages.len(), 1),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn catalog_rejections_preserve_valid_catalog_and_old_revision_receipts_rejected() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    chat.harness_mut()
        .add_route(route("route-A", &w.id, "A", Some("m7"), 1));
    let (revision, selection, _) = select_target(&mut chat, "s1", &w.id, 1, "route-A");
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    assert!(observe(&mut chat, &w.id, "route-A", selection, 1, &["m7"]));
    let message = save_msg(&mut chat, "m1", &w.id, revision, "先核对两行");
    let now = chat.harness().now();
    let obs = |selection: i64, revision: i64, expires: i64, complete: bool| CatalogObservation {
        chat_id: w.id.clone(),
        route_id: "route-A".to_string(),
        selection,
        generation: 1,
        revision,
        expires_at: expires,
        complete,
        model_ids: vec!["m7".to_string()],
    };
    // M3：错误选择序号、过期、不完整、修订不更高均拒绝且不清空有效目录。
    assert!(!chat
        .observe_catalog(&auth(), &obs(9, 9, now + 9, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(selection, 9, now, true))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(selection, 9, now + 9, false))
        .unwrap());
    assert!(!chat
        .observe_catalog(&auth(), &obs(selection, 1, now + 9, true))
        .unwrap());
    assert_eq!(
        send(&mut chat, "K", &w.id, &message.message.id).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    // M5：旧修订回执拒绝且不改状态。
    let old_ack = receipt(
        &chat,
        "K",
        &w.id,
        &message.message.id,
        0,
        ReceiptKind::Ack,
        "old0",
    );
    assert_eq!(
        chat.apply_receipt(&old_ack).unwrap(),
        ReceiptVerdict::OldRevision
    );
    let ack = receipt(
        &chat,
        "K",
        &w.id,
        &message.message.id,
        1,
        ReceiptKind::Ack,
        "ok1",
    );
    assert_eq!(
        chat.apply_receipt(&ack).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Accepted)
    );
    let old_done = receipt(
        &chat,
        "K",
        &w.id,
        &message.message.id,
        1,
        ReceiptKind::Succeeded,
        "old1",
    );
    assert_eq!(
        chat.apply_receipt(&old_done).unwrap(),
        ReceiptVerdict::OldRevision
    );
    assert_eq!(chat.attempt("K").unwrap().unwrap().state, "accepted");
}

#[test]
fn dedup_ledger_is_principal_scoped_and_no_disclosure() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let req = SaveMessage {
        request_id: "m1".to_string(),
        chat_id: w.id.clone(),
        expected_revision: 1,
        text: "私密原话".to_string(),
        reference_ids: vec![],
        target_id: None,
        draft_revision: None,
    };
    let user1 = auth();
    let user2 = ChatAuth::full("user-2");
    let first = chat.save_message(&user1, &req).unwrap();
    let events_after = chat.events(0).unwrap().len();
    // 跨主体同号同参：冲突拒绝，不泄露原结果。
    let err = chat.save_message(&user2, &req).unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert!(!err.reason.contains("私密"));
    assert_eq!(chat.events(0).unwrap().len(), events_after);
    // 同主体同参仍幂等。
    assert_eq!(chat.save_message(&user1, &req).unwrap(), first);
    assert_eq!(chat.events(0).unwrap().len(), events_after);
    // 跨动作复用 requestId 冲突。
    let draft = chat.open_draft(&user1, &w.id).unwrap();
    let err = chat
        .save_checkpoint(
            &user1,
            &checkpoint_req("m1", &w.id, &draft.id, 0, "跨动作", 0, 1),
        )
        .unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    // 发送路径同样按主体分区。
    let mut db2 = crate::storage::memory().unwrap();
    let mut chat2 = rig(&mut db2);
    let (w2, m2, _) = send_ready(&mut chat2, "pr");
    let send_req = SendRequest {
        request_id: "SK".to_string(),
        chat_id: w2.clone(),
        message_id: m2.clone(),
        thread: "a7".to_string(),
    };
    assert_eq!(
        chat2.send_message(&user1, &send_req).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    let err = chat2.send_message(&user2, &send_req).unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert_eq!(chat2.exec().sends.len(), 1);
    assert_eq!(chat2.harness().spend_count(), 1);
    assert_eq!(
        chat2.send_message(&user1, &send_req).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat2.exec().sends.len(), 1);
}

#[test]
fn revoked_permission_replay_refused_without_disclosure() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let w = create(&mut chat, "c1", "W");
    let draft = chat.open_draft(&auth(), &w.id).unwrap();
    let created = create_req("c1", "W");
    let k1 = checkpoint_req("k1", &w.id, &draft.id, 0, "两行字", 0, 1);
    chat.save_checkpoint(&auth(), &k1).unwrap();
    let msg_req = SaveMessage {
        request_id: "m1".to_string(),
        chat_id: w.id.clone(),
        expected_revision: 1,
        text: "原话".to_string(),
        reference_ids: vec![],
        target_id: None,
        draft_revision: None,
    };
    chat.save_message(&auth(), &msg_req).unwrap();
    let events_before = chat.events(0).unwrap().len();
    let draft_before = chat.open_draft(&auth(), &w.id).unwrap();
    let revoked = custom_auth("user-1", false, false, false, false, false);
    // 撤权后所有动作同号重放先被权限拒绝，不披露旧结果。
    assert_eq!(
        chat.save_checkpoint(&revoked, &k1).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        chat.save_message(&revoked, &msg_req).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        chat.create_chat(&revoked, &created).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(chat.events(0).unwrap().len(), events_before);
    assert_eq!(chat.open_draft(&auth(), &w.id).unwrap(), draft_before);
    // 发送同号重放同样先被权限拒绝。
    let mut db2 = crate::storage::memory().unwrap();
    let mut chat2 = rig(&mut db2);
    let (w2, m2, _) = send_ready(&mut chat2, "rv");
    let send_req = SendRequest {
        request_id: "K".to_string(),
        chat_id: w2.clone(),
        message_id: m2.clone(),
        thread: "a7".to_string(),
    };
    chat2.send_message(&auth(), &send_req).unwrap();
    assert_eq!(
        chat2.send_message(&revoked, &send_req).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(chat2.exec().sends.len(), 1);
}
