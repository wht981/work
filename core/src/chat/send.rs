//! 发送门控、尝试账本、迟到回执与主动核对。
//!
//! 派发与许可核销本身是 #70 的职责：本模块在路由/目标/目录/许可/写权
//! 门控全部通过后才调用 [`ChatExecutionPort`]，任一前置失败零外调。
//! 尝试先持久登记（崩溃恢复只查原尝试），确证未发才释放写权；Unknown
//! 绝不自动重发。迟到回执逐字段核对原尝试冻结归属，只更新该尝试，
//! 绝不触碰草稿、选区、其他聊天或其他尝试。
use super::store::{self, Dedup};
use super::{
    err, iso8601, need_execute, need_read, need_write, non_empty, persist_err, AttemptState, Chat,
    ChatAuth, ChatResult, DispatchResult, FrozenSend, GrantKey, GrantState, IncomingReceipt,
    ReceiptKind,
};
use handoff::api::code;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendRequest {
    pub request_id: String,
    pub chat_id: String,
    pub message_id: String,
    /// 逻辑线程键尾段；完整写权键为 (source, account, profile, thread)。
    pub thread: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptView {
    pub request_id: String,
    pub state: String,
    pub revision: i64,
    pub route_id: String,
    pub selection: i64,
    pub thread: String,
    /// 逻辑写权是否仍被该尝试持有。
    pub writer: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileResult {
    pub state: AttemptState,
    /// 本次是否真的对外核对了一次（撤权/到期/重复标识均为 false）。
    pub queried: bool,
}

/// 回执处理结论。所有忽略类别都是零副作用：不改状态、不登记事件、
/// 不动草稿与选择。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiptVerdict {
    Applied(AttemptState),
    /// 空证据。
    NoEvidence,
    /// 同来源同事件 id 已入账。
    Duplicate,
    /// 找不到原尝试。
    NoAttempt,
    /// 归属与冻结输入不符（错 Chat/错消息/错路由/错序号/错代次/错线程）。
    Foreign,
    /// 修订不更高。
    OldRevision,
    /// 尝试已不在 unknown/accepted。
    Inactive,
    /// 与已有证据矛盾（如派发后出现「未发」、accepted 后再受理）。
    Contradictory,
}

/// 可信接入登记原生/机器人回复（页面不能伪造 source）。按来源事件
/// （chatId + sourceRef）去重，重复登记返回原消息。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterInbound {
    pub request_id: String,
    pub chat_id: String,
    /// bot / native / local。
    pub source: String,
    pub author_id: Option<String>,
    pub source_run_id: Option<String>,
    /// 来源证据；bot/native 必填。
    pub source_ref: Option<String>,
    /// 正文仅在可见且允许保留时携带，否则 None（来源占位，最小留存）。
    pub text: Option<String>,
    pub reference_ids: Vec<String>,
}

impl<'a, H: super::ChatHarnessPort, E: super::ChatExecutionPort> Chat<'a, H, E> {
    fn attempt_state(&self, request_id: &str) -> ChatResult<Option<(AttemptState, i64, bool)>> {
        let row: Option<(String, i64, bool)> = self
            .db
            .query_row(
                "SELECT state,revision,writer FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persist_err)?;
        Ok(row.and_then(|(state, revision, writer)| {
            AttemptState::parse(&state).map(|s| (s, revision, writer))
        }))
    }

    pub fn attempt(&self, request_id: &str) -> ChatResult<Option<AttemptView>> {
        let row = self
            .db
            .query_row(
                "SELECT request_id,state,revision,route_id,selection,thread,writer FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| {
                    Ok(AttemptView {
                        request_id: r.get(0)?,
                        state: r.get(1)?,
                        revision: r.get(2)?,
                        route_id: r.get(3)?,
                        selection: r.get(4)?,
                        thread: r.get(5)?,
                        writer: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(persist_err)?;
        Ok(row)
    }

    /// 提交一次发送。门控顺序：能力 → 归属 → 账本去重 → 目标与路由 →
    /// 在线与目录就绪 → 许可快照 → 线程写权。任一失败零外调。
    /// 写权与许可只在尝试真正入账时占用/核销（同一事务）。
    pub fn send_message(
        &mut self,
        auth: &ChatAuth,
        req: &SendRequest,
    ) -> ChatResult<super::SendVerdict> {
        const ACTION: &str = "SendMessage";
        need_execute(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.message_id, "messageId", ACTION)?;
        // 账本去重：同号同冻结输入返回原尝试当前状态，零核销零发送；
        // 同号异参冲突。拒绝（blocked/denied）从不入账。
        let frozen_existing: Option<String> = self
            .db
            .query_row(
                "SELECT frozen FROM chat_attempts WHERE request_id=?",
                [&req.request_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(persist_err)?;
        let chat = store::get_chat(self.db, &req.chat_id)?
            .ok_or_else(|| super::actions::missing_target(ACTION, "chatId"))?;
        let message = store::get_message(self.db, &req.message_id)?
            .ok_or_else(|| super::actions::missing_target(ACTION, "messageId"))?;
        if message.chat_id != chat.id {
            return Err(err(
                code::TARGET_MISMATCH,
                "消息不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        // 冻结输入：消息修订、原路由、正文、引用、选择序号、代次与线程。
        let target_id = message.target_id.clone().or(chat.target_id.clone());
        let target = match &target_id {
            Some(id) => Some(
                store::get_target(self.db, id)?
                    .ok_or_else(|| super::actions::missing_target(ACTION, "targetId"))?,
            ),
            None => None,
        };
        let route_id = match (&message.route_id, &target) {
            (Some(route), _) => route.clone(),
            (None, Some(target)) => target.route_id.clone(),
            (None, None) => {
                return Err(err(
                    code::TARGET_MISSING,
                    "缺少必需的目标引用：先明确目标再提交。",
                    Some(ACTION.to_string()),
                    &["先明确目标再提交", "保留输入"],
                ))
            }
        };
        let selection = store::selection(self.db, &chat.id)?;
        let route = self.harness.route(&route_id);
        let generation = route.as_ref().map(|r| r.generation).unwrap_or(0);
        let frozen = FrozenSend {
            request_id: req.request_id.clone(),
            chat_id: chat.id.clone(),
            message_id: message.id.clone(),
            message_revision: message.revision,
            text: message.text.clone().unwrap_or_default(),
            reference_ids: message.reference_ids.clone(),
            route_id: route_id.clone(),
            selection,
            generation,
            thread: req.thread.clone(),
        };
        let frozen_json = serde_json::to_string(&frozen).map_err(persist_err)?;
        if let Some(old) = frozen_existing {
            if old != frozen_json {
                return Err(err(
                    code::REQUEST_MISMATCH,
                    format!("请求标识 {} 已登记过不同内容。", req.request_id),
                    Some(ACTION.to_string()),
                    &["沿用原标识与原内容", "换新标识另获批准"],
                ));
            }
            let (state, _, _) = self
                .attempt_state(&req.request_id)?
                .expect("attempt row exists");
            return Ok(super::SendVerdict::Attempt(state));
        }
        if chat.state != "active" {
            return Err(err(
                code::INVALID,
                "对话已归档，先恢复再发送。",
                Some(ACTION.to_string()),
                &["恢复对话", "保留草稿"],
            ));
        }
        // 路由必须仍解析到同一 Chat；断线换代后旧目录与旧批准不作依据。
        let Some(route) = route else {
            return Err(err(
                code::TARGET_MISMATCH,
                "目标路由已失效，请重新选择。",
                Some(ACTION.to_string()),
                &["重读当前目标", "澄清后重选"],
            ));
        };
        if route.chat_id != chat.id {
            return Err(err(
                code::TARGET_MISMATCH,
                "路由归属与该对话不符。",
                Some(ACTION.to_string()),
                &["重读当前目标", "澄清后重选"],
            ));
        }
        // 线程单写：同一逻辑线程存在未解决尝试则 busy，不申请、不发送、
        // 不入账、不核销。
        let writer_key = serde_json::to_string(&(
            &route.source_id,
            &route.account_id,
            &route.profile_id,
            &req.thread,
        ))
        .map_err(persist_err)?;
        let busy: bool = self
            .db
            .prepare("SELECT 1 FROM chat_attempts WHERE thread=? AND writer=1")
            .and_then(|mut s| s.exists([&writer_key]))
            .map_err(persist_err)?;
        if busy {
            return Err(err(
                code::WRITE_LOCK_HELD,
                "目标线程写权被占用。",
                Some(ACTION.to_string()),
                &["等待或另选目标", "不重发"],
            ));
        }
        if !self.harness.online() {
            return Ok(super::SendVerdict::Blocked("offline".to_string()));
        }
        // 目录就绪：当前选择序号的完整、未过期目录，且代次一致、模型在列。
        let catalog: Option<(String, i64, i64, String)> = self
            .db
            .query_row(
                "SELECT route_id,generation,expires_at,model_ids FROM chat_catalog
                 WHERE chat_id=? AND selection=? AND complete=1",
                params![chat.id, selection],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(persist_err)?;
        let now = self.harness.now();
        let ready = match &catalog {
            Some((catalog_route, catalog_generation, expires_at, model_ids)) => {
                catalog_route == &route_id
                    && *catalog_generation == route.generation
                    && now < *expires_at
                    && match &route.model_id {
                        Some(model) => serde_json::from_str::<Vec<String>>(model_ids)
                            .map(|ids| ids.contains(model))
                            .unwrap_or(false),
                        None => true,
                    }
            }
            None => false,
        };
        if !ready {
            return Ok(super::SendVerdict::Blocked("catalog".to_string()));
        }
        // 许可快照绑定环境、模型与连接代次：跨环境切换不继承，换代即失效。
        let key = GrantKey {
            harness_id: route.harness_id.clone(),
            model_id: route.model_id.clone(),
            generation: route.generation,
        };
        match self.harness.grant(&key) {
            None => {
                return Err(err(
                    code::NOT_PERMITTED,
                    "未获发送许可，零申请、零启动。",
                    Some(ACTION.to_string()),
                    &["申请授权"],
                ))
            }
            Some(GrantState::Spent) => {
                return Err(err(
                    code::AUTHORIZATION_SPENT,
                    "单次许可已被原尝试核销。",
                    Some(ACTION.to_string()),
                    &["新批准另建尝试", "查原尝试"],
                ))
            }
            Some(GrantState::Expired) => {
                return Err(err(
                    code::AUTHORIZATION_EXPIRED,
                    "许可已过有效期。",
                    Some(ACTION.to_string()),
                    &["重新核实并另获批准", "不恢复旧批准"],
                ))
            }
            Some(GrantState::Revoked) => {
                return Err(err(
                    code::AUTHORIZATION_WITHDRAWN,
                    "许可已被撤回。",
                    Some(ACTION.to_string()),
                    &["停止相关读写"],
                ))
            }
            Some(GrantState::Fresh) => {}
        }
        // 先持久登记尝试（同事务核销许可），崩溃后恢复只能查原尝试。
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        if !self.harness.spend_grant(&tx, &key) {
            return Err(persist_err("许可核销与尝试登记未同事务完成"));
        }
        tx.execute(
            "INSERT INTO chat_attempts VALUES(?,?,?,?,?,?,?,?, 'unknown', 0, 1, ?)",
            params![
                req.request_id,
                message.id,
                chat.id,
                route_id,
                selection,
                route.generation,
                writer_key,
                frozen_json,
                iso8601(now)
            ],
        )
        .map_err(persist_err)?;
        tx.commit().map_err(persist_err)?;
        match self.exec.submit(&frozen) {
            DispatchResult::Sent => Ok(super::SendVerdict::Attempt(AttemptState::Unknown)),
            DispatchResult::NotSent => {
                // 确证未发：释放写权，保留已耗许可；崩溃留在此前的 unknown
                // 是正确行为，绝不自动重发。
                let changed = self
                    .db
                    .execute(
                        "UPDATE chat_attempts SET state='not_sent', writer=0
                         WHERE request_id=? AND state='unknown'",
                        [&req.request_id],
                    )
                    .map_err(persist_err)?;
                if changed != 1 {
                    return Err(persist_err("尝试状态竞争"));
                }
                Ok(super::SendVerdict::Attempt(AttemptState::NotSent))
            }
        }
    }

    /// 迟到回执入账：逐字段核对原尝试冻结归属，只更新该尝试的状态与
    /// 写权；任何不匹配、重复、过旧、矛盾一律零副作用忽略。回执无权
    /// 清稿、换焦点或恢复许可。
    pub fn apply_receipt(&mut self, receipt: &IncomingReceipt) -> ChatResult<ReceiptVerdict> {
        if receipt.evidence_id.is_empty() {
            return Ok(ReceiptVerdict::NoEvidence);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        let seen: bool = tx
            .prepare("SELECT 1 FROM chat_receipts WHERE source_id=? AND evidence_id=?")
            .and_then(|mut s| s.exists(params![receipt.source_id, receipt.evidence_id]))
            .map_err(persist_err)?;
        if seen {
            return Ok(ReceiptVerdict::Duplicate);
        }
        let row: Option<(String, i64, String, String, i64, i64, String)> = tx
            .query_row(
                "SELECT state,revision,chat_id,route_id,selection,generation,thread FROM chat_attempts WHERE request_id=?",
                [&receipt.request_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(persist_err)?;
        let Some((state, revision, chat_id, route_id, selection, generation, thread)) = row else {
            return Ok(ReceiptVerdict::NoAttempt);
        };
        let Some(state) = AttemptState::parse(&state) else {
            return Err(persist_err("未知尝试状态"));
        };
        // 归属逐字段比对冻结输入（线程列为完整写权键 JSON，比尾段）。
        let message_ok: bool = tx
            .prepare("SELECT 1 FROM chat_attempts WHERE request_id=? AND message_id=?")
            .and_then(|mut s| s.exists(params![receipt.request_id, receipt.message_id]))
            .map_err(persist_err)?;
        let thread_ok = serde_json::from_str::<(String, String, String, String)>(&thread)
            .map(|key| key.3 == receipt.thread)
            .unwrap_or(false);
        if !message_ok
            || chat_id != receipt.chat_id
            || route_id != receipt.route_id
            || selection != receipt.selection
            || generation != receipt.generation
            || !thread_ok
        {
            return Ok(ReceiptVerdict::Foreign);
        }
        if receipt.revision <= revision {
            return Ok(ReceiptVerdict::OldRevision);
        }
        if !state.live() {
            return Ok(ReceiptVerdict::Inactive);
        }
        let (new_state, writer) = match receipt.kind {
            ReceiptKind::Ack => {
                if state != AttemptState::Unknown {
                    return Ok(ReceiptVerdict::Contradictory);
                }
                (AttemptState::Accepted, true)
            }
            // 「未发」出现在已有派发证据的尝试上：矛盾，隔离不生效。
            ReceiptKind::NotSentClaim => return Ok(ReceiptVerdict::Contradictory),
            kind => {
                let terminal = kind.terminal_state().expect("terminal kind");
                (AttemptState::parse(terminal).expect("valid state"), false)
            }
        };
        tx.execute(
            "UPDATE chat_attempts SET state=?, revision=?, writer=? WHERE request_id=?",
            params![
                new_state.as_str(),
                receipt.revision,
                writer as i64,
                receipt.request_id
            ],
        )
        .map_err(persist_err)?;
        tx.execute(
            "INSERT INTO chat_receipts VALUES(?,?,?,?,?)",
            params![
                receipt.source_id,
                receipt.evidence_id,
                receipt.request_id,
                format!("{:?}", receipt.kind),
                receipt.revision
            ],
        )
        .map_err(persist_err)?;
        tx.commit().map_err(persist_err)?;
        Ok(ReceiptVerdict::Applied(new_state))
    }

    /// 对未知尝试的一次主动只读核对：先登记操作标识（每标识至多查一次），
    /// 读取范围撤权或到期零查询；accepted 不再查受理（终态经事件通道入账）。
    pub fn reconcile(
        &mut self,
        auth: &ChatAuth,
        request_id: &str,
        query_id: &str,
    ) -> ChatResult<ReconcileResult> {
        const ACTION: &str = "ReconcileAttempt";
        need_read(auth)?;
        non_empty(request_id, "requestId", ACTION)?;
        non_empty(query_id, "queryId", ACTION)?;
        let (state, _, _) = self
            .attempt_state(request_id)?
            .ok_or_else(|| super::actions::missing_target(ACTION, "requestId"))?;
        if state != AttemptState::Unknown {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        let queried_before: bool = self
            .db
            .prepare("SELECT 1 FROM chat_queries WHERE query_id=?")
            .and_then(|mut s| s.exists([query_id]))
            .map_err(persist_err)?;
        if queried_before {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        let row: Option<(String, String, i64, String)> = self
            .db
            .query_row(
                "SELECT route_id,thread,generation,frozen FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(persist_err)?;
        let Some((route_id, _thread, _generation, frozen_json)) = row else {
            return Err(super::actions::missing_target(ACTION, "requestId"));
        };
        let route = self.harness.route(&route_id);
        let key = GrantKey {
            harness_id: route
                .as_ref()
                .map(|r| r.harness_id.clone())
                .unwrap_or_default(),
            model_id: route.as_ref().and_then(|r| r.model_id.clone()),
            generation: route.as_ref().map(|r| r.generation).unwrap_or(0),
        };
        // 撤权、到期或无安全读取路径时零查。
        if !self.harness.read_live(&key) {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        let frozen: FrozenSend = serde_json::from_str(&frozen_json).map_err(persist_err)?;
        self.db
            .execute(
                "INSERT INTO chat_queries VALUES(?,?,?)",
                params![query_id, request_id, iso8601(self.harness.now())],
            )
            .map_err(persist_err)?;
        if let Some(receipt) = self.exec.reconcile(&frozen, query_id) {
            self.apply_receipt(&receipt)?;
        }
        let (state, _, _) = self.attempt_state(request_id)?.expect("attempt exists");
        Ok(ReconcileResult {
            state,
            queried: true,
        })
    }

    /// 可信接入登记原生/机器人回复。user 来源只能由 SaveMessage 经绑定
    /// 作者写入；bot/native 须带来源证据。按 (chatId, sourceRef) 去重。
    pub fn register_inbound(
        &mut self,
        auth: &ChatAuth,
        req: &RegisterInbound,
    ) -> ChatResult<super::actions::SaveMessageResult> {
        const ACTION: &str = "RegisterInbound";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        if !matches!(req.source.as_str(), "bot" | "native" | "local") {
            return Err(err(
                code::INVALID,
                format!("入站登记不接受来源 {}。", req.source),
                Some(ACTION.to_string()),
                &["用户原话走 SaveMessage"],
            ));
        }
        if matches!(req.source.as_str(), "bot" | "native")
            && req.source_ref.as_deref().unwrap_or("").is_empty()
        {
            return Err(err(
                code::INVALID,
                "原生回复须有来源证据。",
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        if let Dedup::Replay(json) = store::dedup_check(&tx, &req.request_id, ACTION, &input)? {
            return serde_json::from_str(&json).map_err(persist_err);
        }
        let chat = store::get_chat(&tx, &req.chat_id)?
            .ok_or_else(|| super::actions::missing_target(ACTION, "chatId"))?;
        // 按来源事件去重：重复回执/事件不重复登记消息。
        if let Some(source_ref) = &req.source_ref {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM chat_messages WHERE chat_id=? AND source_ref=?",
                    params![chat.id, source_ref],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persist_err)?;
            if let Some(id) = existing {
                let message = store::get_message(&tx, &id)?.expect("row exists");
                let result = super::actions::SaveMessageResult {
                    message,
                    chat_revision: chat.revision,
                };
                store::dedup_record(
                    &tx,
                    &req.request_id,
                    ACTION,
                    &input,
                    &serde_json::to_string(&result).map_err(persist_err)?,
                )?;
                tx.commit().map_err(persist_err)?;
                return Ok(result);
            }
        }
        let id = store::next_id(&tx, "msg")?;
        let sequence: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sequence),0)+1 FROM chat_messages WHERE chat_id=?",
                [&chat.id],
                |r| r.get(0),
            )
            .map_err(persist_err)?;
        let reference_ids = super::dedup_ids(&req.reference_ids);
        let now = iso8601(self.harness.now());
        tx.execute(
            "INSERT INTO chat_messages VALUES(?,?,1,?,?,?,?,?,?,?,NULL,NULL,?)",
            params![
                id,
                chat.id,
                sequence,
                req.source,
                req.author_id,
                req.source_run_id,
                req.source_ref,
                req.text,
                serde_json::to_string(&reference_ids).map_err(persist_err)?,
                now
            ],
        )
        .map_err(persist_err)?;
        let revision = chat.revision + 1;
        tx.execute(
            "UPDATE chat_chats SET revision=?, updated_at=? WHERE id=?",
            params![revision, now, chat.id],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "ChatChanged",
            &chat.id,
            revision,
            Some("message"),
            None,
            None,
            None,
            None,
        )?;
        store::event(
            &tx,
            "MessageSaved",
            &chat.id,
            1,
            None,
            Some(&id),
            None,
            None,
            None,
        )?;
        let message = store::get_message(&tx, &id)?.expect("just inserted");
        let result = super::actions::SaveMessageResult {
            message,
            chat_revision: revision,
        };
        store::dedup_record(
            &tx,
            &req.request_id,
            ACTION,
            &input,
            &serde_json::to_string(&result).map_err(persist_err)?,
        )?;
        tx.commit().map_err(persist_err)?;
        Ok(result)
    }
}
