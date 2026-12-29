use super::{missing_target, replay, stale, RelocateCheckpointResult, SaveCheckpointResult};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, dedup_ids, err, iso8601, need_write, non_empty, persist_err, principal_key,
    store, utf16_len, valid_offset, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult,
    MaterialState,
};
use handoff::api::chat::{Checkpoint, Draft, RelocateCheckpoint, SaveCheckpoint};
use handoff::api::code;
use rusqlite::{params, Transaction};

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    pub fn save_checkpoint(
        &mut self,
        auth: &ChatAuth,
        req: &SaveCheckpoint,
    ) -> ChatResult<SaveCheckpointResult> {
        const ACTION: &str = "SaveCheckpoint";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.draft_id, "draftId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let mut draft = store::get_draft_by_chat(&tx, &req.chat_id)?
            .filter(|d| d.id == req.draft_id)
            .ok_or_else(|| {
                err(
                    code::INVALID,
                    "draftId 缺失或不属于该对话的当前草稿。",
                    Some(ACTION.to_string()),
                    &["重新打开对话取得稳定 draftId", "保留输入"],
                )
            })?;
        let revision = next_revision(ACTION, &draft, req.expected_revision)?;
        draft.text.clone_from(&req.text);
        draft.reference_ids = dedup_ids(&req.reference_ids);
        let checkpoint = Checkpoint {
            id: store::next_id(&tx, "ckpt")?,
            chat_id: draft.chat_id.clone(),
            draft_id: draft.id.clone(),
            draft_revision: revision,
            anchor: req.anchor,
            focus: req.focus,
            scroll_top: req.scroll_top,
            focus_area: req.focus_area.clone(),
            material_id: req.material_id.clone(),
            material_version_id: req.material_version_id.clone(),
            position_id: req.position_id.clone(),
            saved_at: now,
        };
        check_scene(ACTION, &draft.text, &checkpoint)?;
        if let (Some(material), Some(version)) = (&req.material_id, &req.material_version_id) {
            check_material(&self.harness, ACTION, material, version)?;
        }
        commit_checkpoint(
            tx,
            ACTION,
            &req.request_id,
            &principal,
            &input,
            draft,
            checkpoint,
        )
    }

    pub fn relocate_checkpoint(
        &mut self,
        auth: &ChatAuth,
        req: &RelocateCheckpoint,
    ) -> ChatResult<RelocateCheckpointResult> {
        const ACTION: &str = "RelocateCheckpoint";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.checkpoint_id, "checkpointId", ACTION)?;
        non_empty(&req.material_id, "materialId", ACTION)?;
        non_empty(&req.material_version_id, "materialVersionId", ACTION)?;
        non_empty(&req.position_id, "positionId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let origin = store::get_checkpoint(&tx, &req.checkpoint_id)?
            .ok_or_else(|| missing_target(ACTION, "checkpointId"))?;
        if origin.chat_id != req.chat_id {
            return Err(err(
                code::TARGET_MISMATCH,
                "接续点不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?
            .filter(|d| d.id == origin.draft_id)
            .ok_or_else(|| stale(ACTION, "草稿"))?;
        let revision = next_revision(ACTION, &draft, req.expected_revision)?;
        if origin.draft_revision != draft.revision {
            return Err(stale(ACTION, "接续点原点"));
        }
        if origin.material_id.as_deref() != Some(req.material_id.as_str()) {
            return Err(err(
                code::TARGET_MISMATCH,
                "重定位不能更换材料。",
                Some(ACTION.to_string()),
                &["先核实来源", "旧选区不自动投射"],
            ));
        }
        // 旧材料版本仍可读，也可能已在确认期间被新版取代。
        let current = check_material(
            &self.harness,
            ACTION,
            &req.material_id,
            &req.material_version_id,
        )?;
        if current.as_ref() != Some(&req.material_version_id) {
            return Err(stale(ACTION, "材料版本"));
        }
        // 重定位只更新材料位置。正文与引用沿用事务中的当前稿，不从历史点拷回。
        let checkpoint = Checkpoint {
            id: store::next_id(&tx, "ckpt")?,
            draft_revision: revision,
            material_version_id: Some(req.material_version_id.clone()),
            position_id: Some(req.position_id.clone()),
            saved_at: now,
            ..origin
        };
        check_scene(ACTION, &draft.text, &checkpoint)?;
        commit_checkpoint(
            tx,
            ACTION,
            &req.request_id,
            &principal,
            &input,
            draft,
            checkpoint,
        )
    }
}

fn next_revision(action: &str, draft: &Draft, expected: i64) -> ChatResult<i64> {
    if expected != draft.revision {
        return Err(err(
            code::REVISION_MISMATCH,
            format!("草稿修订不符，当前修订为 {}。", draft.revision),
            Some(action.to_string()),
            &["保留本地输入", "重读并比较后再保存"],
        ));
    }
    draft
        .revision
        .checked_add(1)
        .ok_or_else(|| persist_err("草稿修订已达上限"))
}

fn check_scene(action: &str, text: &str, point: &Checkpoint) -> ChatResult<()> {
    let invalid = |reason: String| {
        err(
            code::INVALID,
            reason,
            Some(action.to_string()),
            &["按描述符修正报文", "保留输入"],
        )
    };
    // UTF-16 码元偏移，允许反向选区，不排序。
    if !valid_offset(text, point.anchor) || !valid_offset(text, point.focus) {
        return Err(invalid(format!(
            "选区端点越界或切开 UTF-16 代理对（长度 {}）。",
            utf16_len(text)
        )));
    }
    if !point.scroll_top.is_finite() || point.scroll_top < 0.0 {
        return Err(invalid("scrollTop 须为非负有限逻辑像素。".to_string()));
    }
    if !matches!(point.focus_area.as_str(), "draft" | "material") {
        return Err(invalid(format!("未知 focusArea {}。", point.focus_area)));
    }
    match (
        &point.material_id,
        &point.material_version_id,
        &point.position_id,
    ) {
        (Some(id), Some(version), Some(position)) => {
            non_empty(id, "materialId", action)?;
            non_empty(version, "materialVersionId", action)?;
            non_empty(position, "positionId", action)
        }
        (None, None, None) if point.focus_area == "draft" => Ok(()),
        _ => Err(invalid(
            "材料焦点须有位置，材料、版本、位置须同时有或同时无。".into(),
        )),
    }
}

/// 核实来源与指定版本的归属，返回当前版本供确认重定位时比较。
fn check_material<H: ChatHarnessPort>(
    harness: &H,
    action: &str,
    material_id: &str,
    version_id: &str,
) -> ChatResult<Option<String>> {
    let info = harness
        .material(material_id)
        .ok_or_else(|| missing_target(action, "materialId"))?;
    match info.state {
        MaterialState::Withdrawn => Err(err(
            code::AUTHORIZATION_WITHDRAWN,
            "材料来源已被撤回。",
            Some(action.to_string()),
            &["停止相关读写", "仅保留可合法显示的事实"],
        )),
        MaterialState::Missing => Err(missing_target(action, "materialId")),
        MaterialState::Available => {
            if harness.material_version(material_id, version_id) != MaterialState::Available {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "材料版本与材料不符或不可用。",
                    Some(action.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            Ok(info.current_version_id)
        }
    }
}

/// 保存和重定位共用一笔条件更新。草稿、不可变接续点、事件和请求结果一起提交。
fn commit_checkpoint(
    tx: Transaction<'_>,
    action: &str,
    request_id: &str,
    principal: &str,
    input: &str,
    mut draft: Draft,
    checkpoint: Checkpoint,
) -> ChatResult<SaveCheckpointResult> {
    let refs_json = serde_json::to_string(&draft.reference_ids).map_err(persist_err)?;
    let updated = tx
        .execute(
            "UPDATE chat_drafts SET revision=?, text=?, reference_ids=?
             WHERE id=? AND chat_id=? AND revision=?",
            params![
                checkpoint.draft_revision,
                draft.text,
                refs_json,
                draft.id,
                draft.chat_id,
                draft.revision
            ],
        )
        .map_err(persist_err)?;
    if updated != 1 {
        return Err(stale(action, "草稿修订"));
    }
    draft.revision = checkpoint.draft_revision;
    tx.execute(
        "INSERT INTO chat_checkpoints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            checkpoint.id,
            draft.chat_id,
            draft.id,
            draft.revision,
            checkpoint.anchor,
            checkpoint.focus,
            checkpoint.scroll_top,
            checkpoint.focus_area,
            checkpoint.material_id,
            checkpoint.material_version_id,
            checkpoint.position_id,
            draft.text,
            refs_json,
            checkpoint.saved_at
        ],
    )
    .map_err(persist_err)?;
    store::event(
        &tx,
        "CheckpointSaved",
        &draft.chat_id,
        0,
        None,
        None,
        Some(&checkpoint.id),
        Some(&draft.id),
        Some(draft.revision),
    )?;
    let result = SaveCheckpointResult { draft, checkpoint };
    store::dedup_record(
        &tx,
        request_id,
        principal,
        action,
        input,
        &serde_json::to_string(&result).map_err(persist_err)?,
    )?;
    tx.commit().map_err(persist_err)?;
    Ok(result)
}
