use super::{missing_target, replay, stale, SelectChatTargetResult};
use crate::chat::catalog::{BotPin, Identity, Models};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, err, iso8601, need_external_read, need_write, non_empty, persist_err,
    principal_key, store, CatalogObservation, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort,
    ChatResult,
};
use handoff::api::chat::{Chat as ChatRecord, ChatTarget, SelectChatTarget};
use handoff::api::code;
use rusqlite::params;

pub(super) fn current_target(
    db: &rusqlite::Connection,
    chat: &ChatRecord,
) -> ChatResult<Option<ChatTarget>> {
    let Some(id) = &chat.target_id else {
        return Ok(None);
    };
    store::get_target(db, id)?
        .filter(|target| target.chat_id == chat.id)
        .map(Some)
        .ok_or_else(|| missing_target("ReadChat", "targetId"))
}

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    /// 只读本地已选目标。即使环境不可达，也不以最新配置替换原版本。
    pub fn selected_target(
        &self,
        auth: &ChatAuth,
        chat_id: &str,
    ) -> ChatResult<Option<ChatTarget>> {
        crate::chat::need_read(auth)?;
        current_target(self.db, &self.chat_or_missing("ReadChat", chat_id)?)
    }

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
        if self.now() >= obs.expires_at || !obs.complete || obs.revision <= 0 {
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
        let Some(identity) = Identity::for_route(&route, auth) else {
            return Ok(false);
        };
        let previous = Models::load(&tx, &chat.id, current)?;
        let bot = BotPin::from_target(&target)?;
        if previous.as_ref().is_some_and(|m| m.identity != identity)
            || previous.as_ref().and_then(|m| m.bot.as_ref()) != bot.as_ref()
        {
            return Ok(false);
        }
        let models = Models {
            local_history: previous.as_ref().is_some_and(|m| m.local_history),
            bot,
            identity,
            ids: obs.model_ids.clone(),
            after_sequence: previous.and_then(|m| m.after_sequence),
        };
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
                    serde_json::to_string(&models).map_err(persist_err)?,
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
        self.select(auth, req, false)
    }

    /// 普通对话仅在已选环境内换模型。保留原选择入口的清除、跨环境等已有语义。
    pub fn switch_model(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
    ) -> ChatResult<SelectChatTargetResult> {
        self.select(auth, req, true)
    }

    fn selection_route(
        &self,
        tx: &rusqlite::Transaction<'_>,
        chat: &ChatRecord,
        target_id: &str,
        location_id: Option<&String>,
    ) -> ChatResult<(ChatTarget, crate::chat::RouteSnapshot)> {
        const ACTION: &str = "SelectChatTarget";
        let target =
            store::get_target(tx, target_id)?.ok_or_else(|| missing_target(ACTION, "targetId"))?;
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
        let effective_location = location_id.or(target.location_id.as_ref());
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
        Ok((target, route))
    }

    fn select(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
        switching: bool,
    ) -> ChatResult<SelectChatTargetResult> {
        const ACTION: &str = "SelectChatTarget";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        let principal = principal_key(auth);
        let input = if switching {
            serde_json::to_string(&("switch_model", req))
        } else {
            serde_json::to_string(req)
        }
        .map_err(persist_err)?;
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
        let current = store::selection(&tx, &chat.id)?;
        let selection = current + 1;
        if switching && req.target_id.is_none() {
            return Err(missing_target(ACTION, "targetId"));
        }
        // 提交完整下一条选择：缺省 targetId/locationId 分别表示清除。
        if let Some(target_id) = &req.target_id {
            let (target, route) =
                self.selection_route(&tx, &chat, target_id, req.location_id.as_ref())?;
            if switching {
                pin_model_switch(&tx, auth, &chat, &target, &route, current)?;
            } else {
                pin_bot_selection(&tx, auth, &chat, &target, &route, selection)?;
            }
        } else if let Some(old) = current_target(&tx, &chat)?.filter(|t| t.bot_id.is_some()) {
            Models::record_bot_exit(&tx, &old, selection)?;
        }
        let revision = chat.revision + 1;
        let now_iso = iso8601(now_ts);
        tx.execute(
            "UPDATE chat_chats SET target_id=?, location_id=?, revision=?, target_revision=?, updated_at=? WHERE id=?",
            params![req.target_id, req.location_id, revision, revision, now_iso, chat.id],
        )
        .map_err(persist_err)?;
        // 每次选择切换（含切回原环境）序号单调递增、不复用。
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
        // 新序号没有已核实的目录。切回同一路由也必须重新接纳。
        let missing = if req.target_id.is_some() {
            vec!["catalog".to_string()]
        } else {
            vec![]
        };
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

// SelectChatTarget 是选用、升级与切回普通对话的明确确认。预览或配置编辑
// 都不能改变选择。进入或离开 Bot 时从空目录开始，只允许之后的新消息。
fn pin_bot_selection(
    tx: &rusqlite::Transaction<'_>,
    auth: &ChatAuth,
    chat: &ChatRecord,
    target: &ChatTarget,
    route: &crate::chat::RouteSnapshot,
    selection: i64,
) -> ChatResult<()> {
    let bot = BotPin::from_target(target)?;
    // 清除、重复选择或再换模型都不构成对历史的披露确认。
    if bot.is_none()
        && !current_target(tx, chat)?.is_some_and(|old| old.bot_id.is_some())
        && !Models::keeps_history_local(tx, &chat.id)?
    {
        return Ok(());
    }
    let identity = Identity::for_route(route, auth)
        .filter(|_| chat.state == "active")
        .ok_or_else(|| {
            err(
                code::TARGET_MISMATCH,
                "当前对话或目标环境不可用，请重新选择。",
                Some("SelectChatTarget".into()),
                &["重新选择", "保留草稿"],
            )
        })?;
    Models::pin_switch(tx, route, selection, identity, bot, true)
}

fn pin_model_switch(
    tx: &rusqlite::Transaction<'_>,
    auth: &ChatAuth,
    chat: &ChatRecord,
    target: &ChatTarget,
    route: &crate::chat::RouteSnapshot,
    current: i64,
) -> ChatResult<()> {
    let mismatch = || {
        err(
            code::TARGET_MISMATCH,
            "换模型须保留当前普通对话的环境、来源、账号和档案。",
            Some("SelectChatTarget".into()),
            &["重读当前目标", "保留草稿"],
        )
    };
    let old_id = chat.target_id.as_deref().ok_or_else(mismatch)?;
    let old = store::get_target(tx, old_id)?.ok_or_else(mismatch)?;
    let prior = Models::load(tx, &chat.id, current)?.ok_or_else(mismatch)?;
    let next = Identity::for_route(route, auth).ok_or_else(mismatch)?;
    if chat.state != "active"
        || old.chat_id != chat.id
        || old.bot_id.is_some()
        || target.bot_id.is_some()
        || !prior.identity.same_environment(&next)
    {
        return Err(mismatch());
    }
    let local_history = prior.local_history || Models::keeps_history_local(tx, &chat.id)?;
    Models::pin_switch(tx, route, current + 1, next, None, local_history)
}
