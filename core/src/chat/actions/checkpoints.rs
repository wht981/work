use super::{missing_target, replay, stale, RelocateCheckpointResult, SaveCheckpointResult};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, dedup_ids, err, iso8601, need_write, non_empty, persist_err, principal_key,
    store, utf16_len, valid_offset, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult,
    MaterialState,
};
use handoff::api::chat::{RelocateCheckpoint, SaveCheckpoint};
use handoff::api::code;
use rusqlite::params;

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    fn check_scene(
        action: &str,
        text: &str,
        anchor: i64,
        focus: i64,
        scroll_top: f64,
        focus_area: &str,
        material: (&Option<String>, &Option<String>, &Option<String>),
    ) -> ChatResult<()> {
        let invalid = |reason: String| {
            err(
                code::INVALID,
                reason,
                Some(action.to_string()),
                &["按描述符修正报文", "保留输入"],
            )
        };
        // UTF-16 码元偏移：拒绝负偏移、越界、切开代理对；anchor > focus 的
        // 反向选区合法，全程不排序、不丢方向。
        if !valid_offset(text, anchor) || !valid_offset(text, focus) {
            return Err(invalid(format!(
                "选区端点越界或切开 UTF-16 代理对（长度 {}）。",
                utf16_len(text)
            )));
        }
        if !scroll_top.is_finite() || scroll_top < 0.0 {
            return Err(invalid("scrollTop 须为非负有限逻辑像素。".to_string()));
        }
        if !matches!(focus_area, "draft" | "material") {
            return Err(invalid(format!("未知 focusArea {focus_area}。")));
        }
        // 材料、版本、位置同时有或同时无；材料焦点须有位置。
        let triple = (
            material.0.is_some(),
            material.1.is_some(),
            material.2.is_some(),
        );
        if triple != (true, true, true) && triple != (false, false, false) {
            return Err(invalid("材料、版本、位置须同时有或同时无。".to_string()));
        }
        if focus_area == "material" && triple != (true, true, true) {
            return Err(invalid("材料焦点须有材料位置。".to_string()));
        }
        Ok(())
    }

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
        // 缺/错 draftId 拒绝。
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?
            .filter(|d| d.id == req.draft_id)
            .ok_or_else(|| {
                err(
                    code::INVALID,
                    "draftId 缺失或不属于该对话的当前草稿。",
                    Some(ACTION.to_string()),
                    &["重新打开对话取得稳定 draftId", "保留输入"],
                )
            })?;
        // 旧窗口整笔拒绝，返回可见的新修订，不自动重放、不强盖。
        if draft.revision != req.expected_revision {
            return Err(stale(ACTION, "预期草稿修订"));
        }
        let reference_ids = dedup_ids(&req.reference_ids);
        Self::check_scene(
            ACTION,
            &req.text,
            req.anchor,
            req.focus,
            req.scroll_top,
            &req.focus_area,
            (&req.material_id, &req.material_version_id, &req.position_id),
        )?;
        if let (Some(material_id), Some(version_id)) = (&req.material_id, &req.material_version_id)
        {
            check_material(&self.harness, ACTION, material_id, Some(version_id))?;
        }
        let revision = draft.revision + 1;
        let refs_json = serde_json::to_string(&reference_ids).map_err(persist_err)?;
        tx.execute(
            "UPDATE chat_drafts SET revision=?, text=?, reference_ids=? WHERE id=?",
            params![revision, req.text, refs_json, draft.id],
        )
        .map_err(persist_err)?;
        let checkpoint_id = store::next_id(&tx, "ckpt")?;
        tx.execute(
            "INSERT INTO chat_checkpoints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                checkpoint_id,
                req.chat_id,
                draft.id,
                revision,
                req.anchor,
                req.focus,
                req.scroll_top,
                req.focus_area,
                req.material_id,
                req.material_version_id,
                req.position_id,
                req.text,
                refs_json,
                now
            ],
        )
        .map_err(persist_err)?;
        // 保存仅产生 CheckpointSaved，按 draftRevision 排序；不动 Chat 修订。
        store::event(
            &tx,
            "CheckpointSaved",
            &req.chat_id,
            0,
            None,
            None,
            Some(&checkpoint_id),
            Some(&draft.id),
            Some(revision),
        )?;
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?.expect("just updated");
        let checkpoint = store::get_checkpoint(&tx, &checkpoint_id)?.expect("just inserted");
        let result = SaveCheckpointResult { draft, checkpoint };
        store::dedup_record(
            &tx,
            &req.request_id,
            &principal,
            ACTION,
            &input,
            &serde_json::to_string(&result).map_err(persist_err)?,
        )?;
        tx.commit().map_err(persist_err)?;
        Ok(result)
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
        // 确认期间换版即拒绝；原点必须就是当前草稿修订，旧原点不得覆盖新稿。
        if draft.revision != req.expected_revision {
            return Err(stale(ACTION, "预期草稿修订"));
        }
        if origin.draft_revision != draft.revision {
            return Err(stale(ACTION, "接续点原点"));
        }
        // 换了材料拒绝；来源撤回拒绝。
        if origin.material_id.as_deref() != Some(req.material_id.as_str()) {
            return Err(err(
                code::TARGET_MISMATCH,
                "重定位不能更换材料。",
                Some(ACTION.to_string()),
                &["先核实来源", "旧选区不自动投射"],
            ));
        }
        check_material(
            &self.harness,
            ACTION,
            &req.material_id,
            Some(&req.material_version_id),
        )?;
        let revision = draft.revision + 1;
        let scene: (String, String) = tx
            .query_row(
                "SELECT text,reference_ids FROM chat_checkpoints WHERE id=?",
                [&origin.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persist_err)?;
        // 重定位把原点正文与引用写回草稿（恢复旧稿到新材料位置）。
        tx.execute(
            "UPDATE chat_drafts SET revision=?, text=?, reference_ids=? WHERE id=?",
            params![revision, scene.0, scene.1, draft.id],
        )
        .map_err(persist_err)?;
        let checkpoint_id = store::next_id(&tx, "ckpt")?;
        tx.execute(
            "INSERT INTO chat_checkpoints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                checkpoint_id,
                req.chat_id,
                draft.id,
                revision,
                origin.anchor,
                origin.focus,
                origin.scroll_top,
                origin.focus_area,
                req.material_id,
                req.material_version_id,
                req.position_id,
                scene.0,
                scene.1,
                now
            ],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "CheckpointSaved",
            &req.chat_id,
            0,
            None,
            None,
            Some(&checkpoint_id),
            Some(&draft.id),
            Some(revision),
        )?;
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?.expect("just updated");
        let checkpoint = store::get_checkpoint(&tx, &checkpoint_id)?.expect("just inserted");
        let result = SaveCheckpointResult { draft, checkpoint };
        store::dedup_record(
            &tx,
            &req.request_id,
            &principal,
            ACTION,
            &input,
            &serde_json::to_string(&result).map_err(persist_err)?,
        )?;
        tx.commit().map_err(persist_err)?;
        Ok(result)
    }
}

/// 材料存在性与版本可用性校验（撤回即拒绝读写）。
fn check_material<H: ChatHarnessPort>(
    harness: &H,
    action: &str,
    material_id: &str,
    version_id: Option<&String>,
) -> ChatResult<()> {
    match harness.material(material_id) {
        None => Err(missing_target(action, "materialId")),
        Some(info) if info.state == MaterialState::Withdrawn => Err(err(
            code::AUTHORIZATION_WITHDRAWN,
            "材料来源已被撤回。",
            Some(action.to_string()),
            &["停止相关读写", "仅保留可合法显示的事实"],
        )),
        Some(info) if info.state == MaterialState::Missing => {
            Err(missing_target(action, "materialId"))
        }
        Some(_) => {
            if let Some(version_id) = version_id {
                if harness.material_version(material_id, version_id) != MaterialState::Available {
                    return Err(err(
                        code::TARGET_MISMATCH,
                        "材料版本与材料不符或不可用。",
                        Some(action.to_string()),
                        &["重读当前目标", "澄清后重选"],
                    ));
                }
            }
            Ok(())
        }
    }
}
