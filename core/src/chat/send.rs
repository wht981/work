//! 发送门控、尝试账本、迟到回执与主动核对。
//!
//! 派发与许可核销由 #70 决定。本模块在路由/目标/目录/许可/写权
//! 门控全部通过后才调用 [`ChatExecutionPort`]，任一前置失败零外调。
//! 尝试先持久登记（崩溃恢复只查原尝试），确证未发才释放写权；Unknown
//! 绝不自动重发。迟到回执逐字段核对原尝试冻结归属，只更新该尝试，
//! 绝不触碰草稿、选区、其他聊天或其他尝试。
mod freeze;
mod inbound;
mod receipt;
mod reconcile;
mod registration;
mod retry;
use crate::chat::{
    err, need_execute, non_empty, persist_err, principal_key, AttemptState, Chat, ChatAuth,
    ChatExecutionPort, ChatHarnessPort, ChatResult, DispatchResult, FrozenSend, SendVerdict,
};
use handoff::api::code;
use registration::Registration;
use retry::{AttemptInput, Retry};
use rusqlite::{Connection, OptionalExtension};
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
    /// 归属与冻结输入不符（错 Chat/错消息/错路由/错序号/错代次/错线程/
    /// 错来源环境/错账户/错档案），隔离拒绝且不生效。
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

const ACTION: &str = "SendMessage";

fn replay(
    db: &Connection,
    principal: &str,
    req: &SendRequest,
    retry: Option<&Retry>,
) -> ChatResult<Option<AttemptState>> {
    let conflict = || {
        err(
            code::REQUEST_MISMATCH,
            format!(
                "请求标识 {} 已登记过不匹配的请求或无权披露。",
                req.request_id
            ),
            Some(ACTION.to_string()),
            &["沿用原主体原标识与原内容", "换新标识另获批准"],
        )
    };
    // 同号重放：只比较首次登记的主体与请求绑定（chat/message/thread）及
    // 冻结语义，不比较消息当前修订/选择/代次/路由是否存在。消息被纠正、
    // 选择切换、连接换代、路由移除后仍返回原尝试状态，零核销零发送。
    let existing: Option<(String, String, String)> = db
        .query_row(
            "SELECT principal,frozen,state FROM chat_attempts WHERE request_id=?",
            [&req.request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(persist_err)?;
    if let Some((old_principal, old_frozen, state)) = existing {
        let input: AttemptInput = serde_json::from_str(&old_frozen).map_err(persist_err)?;
        let old = input.frozen;
        if old_principal != principal
            || old.request_id != req.request_id
            || input.retry.as_ref() != retry
            || old.chat_id != req.chat_id
            || old.message_id != req.message_id
            || old.thread != req.thread
        {
            return Err(conflict());
        }
        let state = AttemptState::parse(&state).ok_or_else(|| persist_err("未知尝试状态"))?;
        return Ok(Some(state));
    }
    // 跨动作共用一个 requestId 账本：已被其他动作占用即冲突。
    let seen_request: bool = db
        .prepare("SELECT 1 FROM chat_requests WHERE request_id=?")
        .and_then(|mut s| s.exists([&req.request_id]))
        .map_err(persist_err)?;
    if seen_request {
        return Err(conflict());
    }
    Ok(None)
}

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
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

    /// 同号重放只读原尝试。新请求必须先冻结并提交，才允许派发。
    pub fn send_message(&mut self, auth: &ChatAuth, req: &SendRequest) -> ChatResult<SendVerdict> {
        self.submit_message(auth, req, None, |_| Ok(()))
    }

    /// Only the trusted composition layer can supply the retry binding and
    /// attach its verified Run before the registration transaction commits.
    pub(crate) fn submit_message(
        &mut self,
        auth: &ChatAuth,
        req: &SendRequest,
        retry: Option<(&str, &str, &str)>,
        link: impl FnOnce(&rusqlite::Transaction<'_>) -> ChatResult<()>,
    ) -> ChatResult<SendVerdict> {
        need_execute(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.message_id, "messageId", ACTION)?;
        let principal = principal_key(auth);

        let tx = super::begin_immediate(self.db)?;
        let retry = retry.map(|(original, grant, source)| Retry::new(original, grant, source));
        if let Some(state) = replay(&tx, &principal, req, retry.as_ref())? {
            return Ok(SendVerdict::Attempt(state));
        }
        let (frozen, bot) = freeze::resolve(&tx, req, |id| self.harness.route(id))?;
        if let Some(origin) = &retry {
            origin.check(&tx, &principal, &frozen)?;
        }
        let input = AttemptInput { frozen, bot, retry };
        let registered =
            match registration::register(tx, &self.harness, auth, &principal, &input, link)? {
                Registration::Blocked(reason) => {
                    return Ok(SendVerdict::Blocked(reason.to_string()))
                }
                Registration::Committed(attempt) => attempt,
            };
        match self.exec.submit(registered) {
            DispatchResult::Sent => Ok(SendVerdict::Attempt(AttemptState::Unknown)),
            DispatchResult::NotSent => {
                // 确证未发：释放写权，保留已耗许可；崩溃留在此前的 unknown
                // 是正确行为，绝不自动重发。
                let changed = self
                    .db
                    .execute(
                        "UPDATE chat_attempts SET state='not_sent', writer=0
                         WHERE request_id=? AND state='unknown'",
                        [&registered.request_id],
                    )
                    .map_err(persist_err)?;
                if changed != 1 {
                    return Err(persist_err("尝试状态竞争"));
                }
                Ok(SendVerdict::Attempt(AttemptState::NotSent))
            }
        }
    }
}
