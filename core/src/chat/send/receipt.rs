use super::ReceiptVerdict;
use crate::chat::{
    begin_immediate, persist_err, AttemptState, Chat, ChatExecutionPort, ChatHarnessPort,
    ChatResult, FrozenSend, IncomingReceipt, ReceiptKind,
};
use rusqlite::{params, OptionalExtension};

/// 只从冻结事实和当前状态推导新状态与写权。拒绝时不占用证据。
fn transition(
    frozen: &FrozenSend,
    state: AttemptState,
    revision: i64,
    receipt: &IncomingReceipt,
    queried: Option<&FrozenSend>,
) -> Result<(AttemptState, bool), ReceiptVerdict> {
    // 归属逐字段比对原尝试冻结输入，含来源环境、来源账户与档案。
    if queried.is_some_and(|original| original != frozen)
        || frozen.request_id != receipt.request_id
        || frozen.message_id != receipt.message_id
        || frozen.chat_id != receipt.chat_id
        || frozen.route_id != receipt.route_id
        || frozen.selection != receipt.selection
        || frozen.generation != receipt.generation
        || frozen.thread != receipt.thread
        || frozen.harness_id != receipt.harness_id
        || frozen.source_id != receipt.source_id
        || frozen.account_id != receipt.account_id
        || frozen.profile_id != receipt.profile_id
    {
        return Err(ReceiptVerdict::Foreign);
    }
    if receipt.revision <= revision {
        return Err(ReceiptVerdict::OldRevision);
    }
    if !state.live() {
        return Err(ReceiptVerdict::Inactive);
    }
    let (new_state, writer) = match receipt.kind {
        ReceiptKind::Ack => {
            if state != AttemptState::Unknown {
                return Err(ReceiptVerdict::Contradictory);
            }
            (AttemptState::Accepted, true)
        }
        // 仅受信核对端口可转交已落账的未发证明。事务内重读状态，不能覆盖抢先到达的受理。
        ReceiptKind::NotSentClaim if queried.is_some() && state == AttemptState::Unknown => {
            (AttemptState::NotSent, false)
        }
        ReceiptKind::NotSentClaim => return Err(ReceiptVerdict::Contradictory),
        kind => {
            let terminal = kind.terminal_state().expect("terminal kind");
            (AttemptState::parse(terminal).expect("valid state"), false)
        }
    };

    Ok((new_state, writer))
}

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    /// 迟到回执入账：逐字段核对原尝试冻结归属，只更新该尝试的状态与
    /// 写权；任何不匹配、重复、过旧、矛盾一律零副作用忽略。回执无权
    /// 清稿、换焦点或恢复许可。
    pub fn apply_receipt(&mut self, receipt: &IncomingReceipt) -> ChatResult<ReceiptVerdict> {
        self.record_receipt(receipt, None)
    }

    pub(super) fn record_receipt(
        &mut self,
        receipt: &IncomingReceipt,
        queried: Option<&FrozenSend>,
    ) -> ChatResult<ReceiptVerdict> {
        if receipt.evidence_id.trim().is_empty() {
            return Ok(ReceiptVerdict::NoEvidence);
        }
        let tx = begin_immediate(self.db)?;
        let seen: bool = tx
            .prepare("SELECT 1 FROM chat_receipts WHERE source_id=? AND evidence_id=?")
            .and_then(|mut s| s.exists(params![receipt.source_id, receipt.evidence_id]))
            .map_err(persist_err)?;
        if seen {
            return Ok(ReceiptVerdict::Duplicate);
        }
        let row: Option<(String, i64, String)> = tx
            .query_row(
                "SELECT state,revision,frozen FROM chat_attempts WHERE request_id=?",
                [&receipt.request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persist_err)?;
        let Some((state, revision, frozen_json)) = row else {
            return Ok(ReceiptVerdict::NoAttempt);
        };
        let Some(state) = AttemptState::parse(&state) else {
            return Err(persist_err("未知尝试状态"));
        };
        let frozen: FrozenSend = serde_json::from_str(&frozen_json).map_err(persist_err)?;

        let (new_state, writer) = match transition(&frozen, state, revision, receipt, queried) {
            Ok(change) => change,
            Err(rejected) => return Ok(rejected),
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
}
