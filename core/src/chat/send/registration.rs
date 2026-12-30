use super::{AttemptInput, ACTION};
use crate::chat::{
    catalog, err, iso8601, persist_err, store, AttemptState, ChatAuth, ChatHarnessPort, ChatResult,
    FrozenSend, GrantKey, GrantState, SendVerdict,
};
use handoff::api::code;
use rusqlite::{params, Connection, Transaction};

// 发送和主动核对沿用同一份冻结身份。
impl FrozenSend {
    pub(super) fn grant_key(&self) -> GrantKey {
        GrantKey {
            harness_id: self.harness_id.clone(),
            model_id: self.model_id.clone(),
            generation: self.generation,
        }
    }

    fn require_writer(&self, db: &Connection, reason: &str) -> ChatResult<()> {
        if crate::ledger::cross_writer_busy(
            db,
            &self.source_id,
            &self.account_id,
            &self.profile_id,
            &self.thread,
            Some(&self.route_id),
        )
        .map_err(persist_err)?
        {
            return Err(err(
                code::WRITE_LOCK_HELD,
                reason,
                Some(ACTION.to_string()),
                &["等待或另选目标", "不重发"],
            ));
        }
        Ok(())
    }
}

fn require_grant(harness: &impl ChatHarnessPort, key: &GrantKey) -> ChatResult<()> {
    match harness.grant(key) {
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

    Ok(())
}

pub(super) enum Registration<'a> {
    Blocked(&'static str),
    Committed(&'a FrozenSend),
}

/// 登记阶段拿不到派发端口。事务提交后才允许调用方传递已冻结的尝试。
pub(super) fn register<'a>(
    tx: Transaction<'_>,
    harness: &impl ChatHarnessPort,
    auth: &ChatAuth,
    principal: &str,
    input: &'a AttemptInput,
    link: impl FnOnce(&Transaction<'_>) -> ChatResult<()>,
) -> ChatResult<Registration<'a>> {
    let frozen = &input.frozen;
    let frozen_json = serde_json::to_string(input).map_err(persist_err)?;
    // 线程单写：同一逻辑线程存在未解决尝试则 busy，不申请、不发送、
    // 不入账、不核销。
    let writer_key = serde_json::to_string(&(
        &frozen.source_id,
        &frozen.account_id,
        &frozen.profile_id,
        &frozen.thread,
    ))
    .map_err(persist_err)?;

    frozen.require_writer(&tx, "目标线程写权被占用。")?;
    if !harness.online() {
        return Ok(Registration::Blocked("offline"));
    }
    let now = harness.now();
    if !catalog::permits(&tx, auth, frozen, input.bot.as_ref(), now)? {
        return Ok(Registration::Blocked("catalog"));
    }
    let key = frozen.grant_key();
    require_grant(harness, &key)?;

    tx.execute(
        "INSERT INTO chat_attempts VALUES(?,?,?,?,?,?,?,?,?, 'unknown', 0, 1, ?)",
        params![
            frozen.request_id,
            principal,
            frozen.message_id,
            frozen.chat_id,
            frozen.route_id,
            frozen.selection,
            frozen.generation,
            writer_key,
            frozen_json,
            iso8601(now)
        ],
    )
    .map_err(persist_err)?;
    // 组合层用本连接的 last_insert_rowid 核对本次冻结输入。两者之间不能插入
    // 其他写入，且在登记成功前不得写去重结果。任一步失败均回滚整笔事务。
    if !harness.spend_grant(&tx, &key) {
        return Err(persist_err("许可核销与尝试登记未同事务完成"));
    }
    link(&tx)?;
    store::dedup_record(
        &tx,
        &frozen.request_id,
        principal,
        ACTION,
        &frozen_json,
        &serde_json::to_string(&SendVerdict::Attempt(AttemptState::Unknown))
            .map_err(persist_err)?,
    )?;
    tx.commit().map_err(persist_err)?;

    Ok(Registration::Committed(frozen))
}
