use super::{missing_target, replay, stale, SelectChatTargetResult};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, err, iso8601, need_external_read, need_write, non_empty, persist_err,
    principal_key, store, CatalogObservation, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort,
    ChatResult,
};
use handoff::api::chat::SelectChatTarget;
use handoff::api::code;
use rusqlite::params;

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    /// 目录响应接纳（F1）：错选择序号、过期、不完整、修订不更高一律丢弃，
    /// 零副作用，从不清空或覆盖当前有效目录。expiry 只是单次响应 TTL，
    /// 不参与新旧排序；只比较同一选择、路由和连接代次内的 revision。
    pub fn observe_catalog(
        &mut self,
        auth: &ChatAuth,
        obs: &CatalogObservation,
    ) -> ChatResult<bool> {
        need_write(auth)?;
        need_external_read(auth)?;
        let tx = begin_immediate(self.db)?;
        let chat = self.chat_or_missing("ObserveCatalog", &obs.chat_id)?;
        let current = store::selection(&tx, &obs.chat_id)?;
        if current == 0 || obs.selection != current {
            return Ok(false);
        }
        if self.now() >= obs.expires_at || !obs.complete {
            return Ok(false);
        }
        // 选择序号不证明来源。先核对所选目标与当前绑定，再在同一代次内比较修订。
        let Some(target_id) = chat.target_id else {
            return Ok(false);
        };
        let Some(target) = store::get_target(&tx, &target_id)? else {
            return Ok(false);
        };
        if target.chat_id != chat.id || target.route_id != obs.route_id {
            return Ok(false);
        }
        let Some(route) = self.harness.route(&target.route_id) else {
            return Ok(false);
        };
        if !route.belongs_to(&chat.id, &target.route_id) || route.generation != obs.generation {
            return Ok(false);
        }
        let changed = tx
            .execute(
                "INSERT INTO chat_catalog VALUES(?,?,?,?,?,?,?,?)
                 ON CONFLICT(chat_id,selection) DO UPDATE SET
                 route_id=excluded.route_id, generation=excluded.generation,
                 revision=excluded.revision, expires_at=excluded.expires_at,
                 complete=excluded.complete, model_ids=excluded.model_ids
                 WHERE chat_catalog.route_id<>excluded.route_id
                    OR chat_catalog.generation<>excluded.generation
                    OR chat_catalog.revision<excluded.revision",
                params![
                    obs.chat_id,
                    obs.selection,
                    obs.route_id,
                    obs.generation,
                    obs.revision,
                    obs.expires_at,
                    obs.complete as i64,
                    serde_json::to_string(&obs.model_ids).map_err(persist_err)?,
                ],
            )
            .map_err(persist_err)?;
        tx.commit().map_err(persist_err)?;
        Ok(changed == 1)
    }

    pub fn select_chat_target(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
    ) -> ChatResult<SelectChatTargetResult> {
        const ACTION: &str = "SelectChatTarget";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now_ts = self.now();
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        let chat =
            store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        if chat.revision != req.expected_revision {
            return Err(stale(ACTION, "预期修订"));
        }
        // 提交完整下一条选择：缺省 targetId/locationId 分别表示清除。
        if let Some(target_id) = &req.target_id {
            let target = store::get_target(&tx, target_id)?
                .ok_or_else(|| missing_target(ACTION, "targetId"))?;
            if target.chat_id != chat.id {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "目标不属于该对话。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            // 核心复核候选：routeId 必须仍解析到同一 Chat 的 SessionRoute，
            // 位置须与路由范围相符（F5）。目标过期不回退到最近活跃项。
            let route = self.harness.route(&target.route_id).ok_or_else(|| {
                err(
                    code::TARGET_MISMATCH,
                    "目标路由已失效，请重新选择。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                )
            })?;
            if !route.belongs_to(&chat.id, &target.route_id) {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "路由归属与该对话不符。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            let effective_location = req.location_id.as_ref().or(target.location_id.as_ref());
            if let Some(location) = effective_location {
                if !route.locations.contains(location) {
                    return Err(err(
                        code::TARGET_MISMATCH,
                        "位置与路由范围不相符。",
                        Some(ACTION.to_string()),
                        &["更换或清除不相容目标", "重读当前目标"],
                    ));
                }
            }
        }
        let revision = chat.revision + 1;
        let now_iso = iso8601(now_ts);
        tx.execute(
            "UPDATE chat_chats SET target_id=?, location_id=?, revision=?, target_revision=?, updated_at=? WHERE id=?",
            params![req.target_id, req.location_id, revision, revision, now_iso, chat.id],
        )
        .map_err(persist_err)?;
        // 每次选择切换（含切回原环境）序号单调递增、不复用。
        let selection = store::selection(&tx, &chat.id)? + 1;
        tx.execute(
            "INSERT INTO chat_selection VALUES(?,?) ON CONFLICT(chat_id) DO UPDATE SET selection=excluded.selection",
            params![chat.id, selection],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "ChatChanged",
            &chat.id,
            revision,
            Some("select"),
            None,
            None,
            None,
            None,
        )?;
        // 缺失条件：新选择尚无可用目录时告知调用方，不写默认值。
        let mut missing = Vec::new();
        if req.target_id.is_some() {
            let ready: bool = tx
                .prepare(
                    "SELECT 1 FROM chat_catalog WHERE chat_id=? AND selection=? AND complete=1 AND expires_at>?",
                )
                .and_then(|mut s| s.exists(params![chat.id, selection, now_ts]))
                .map_err(persist_err)?;
            if !ready {
                missing.push("catalog".to_string());
            }
        }
        let chat = store::get_chat(&tx, &chat.id)?.expect("just updated");
        let result = SelectChatTargetResult {
            chat,
            selection,
            differences: vec![],
            missing,
        };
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
