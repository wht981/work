use super::ACTION;
use crate::chat::{
    begin_immediate, err, iso8601, persist_err, store, AttemptState, ChatHarnessPort, ChatResult,
    FrozenSend, GrantKey, GrantState, SendVerdict,
};
use handoff::api::code;
use rusqlite::{params, Connection, OptionalExtension};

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

fn catalog_time(
    db: &Connection,
    harness: &impl ChatHarnessPort,
    frozen: &FrozenSend,
) -> ChatResult<Option<i64>> {
    // 目录就绪：当前选择序号的完整、未过期目录，且代次一致、模型在列。
    let catalog: Option<(String, i64, i64, String)> = db
        .query_row(
            "SELECT route_id,generation,expires_at,model_ids FROM chat_catalog
                 WHERE chat_id=? AND selection=? AND complete=1",
            params![frozen.chat_id, frozen.selection],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(persist_err)?;
    let now = harness.now();
    let ready = match &catalog {
        Some((catalog_route, catalog_generation, expires_at, model_ids)) => {
            catalog_route == &frozen.route_id
                && *catalog_generation == frozen.generation
                && now < *expires_at
                && match &frozen.model_id {
                    Some(model) => serde_json::from_str::<Vec<String>>(model_ids)
                        .map(|ids| ids.contains(model))
                        .unwrap_or(false),
                    None => true,
                }
        }
        None => false,
    };

    Ok(ready.then_some(now))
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
    db: &Connection,
    harness: &impl ChatHarnessPort,
    principal: &str,
    frozen: &'a FrozenSend,
) -> ChatResult<Registration<'a>> {
    let frozen_json = serde_json::to_string(frozen).map_err(persist_err)?;
    // 线程单写：同一逻辑线程存在未解决尝试则 busy，不申请、不发送、
    // 不入账、不核销。
    let writer_key = serde_json::to_string(&(
        &frozen.source_id,
        &frozen.account_id,
        &frozen.profile_id,
        &frozen.thread,
    ))
    .map_err(persist_err)?;

    frozen.require_writer(db, "目标线程写权被占用。")?;
    if !harness.online() {
        return Ok(Registration::Blocked("offline"));
    }
    let Some(now) = catalog_time(db, harness, frozen)? else {
        return Ok(Registration::Blocked("catalog"));
    };
    let key = frozen.grant_key();
    require_grant(harness, &key)?;

    let tx = begin_immediate(db)?;
    frozen.require_writer(&tx, "目标线程写权已被其他执行账本占用。")?;
    if !harness.spend_grant(&tx, &key) {
        return Err(persist_err("许可核销与尝试登记未同事务完成"));
    }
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
