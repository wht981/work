use super::access::{ambiguous, hidden, invalid, session_unavailable};
use super::read::session_to_public;
use super::store::{registry, sessions};
use super::NativeKey;
use handoff::api::harness::Session;
use handoff::api::{code, ApiError};

/// Only a conflicting claim changes the losing intent. An unverified claim
/// leaves it pending and a replay never mutates a session.
pub(super) enum Claim {
    Replay(Session),
    Conflict(&'static str),
    New(String),
}

/// Check the run before consulting alias and ownership state. The caller
/// holds the same immediate transaction from this read through registration.
pub(super) fn check(
    tx: &rusqlite::Transaction<'_>,
    intent: &sessions::IntentRow,
    native_thread: &str,
    run_id: &str,
    evidence_ok: bool,
) -> Result<Claim, ApiError> {
    let Some(env) = registry::env(tx, &intent.harness_id).map_err(|e| invalid(e.to_string()))?
    else {
        return Err(hidden());
    };
    let key = NativeKey {
        source_id: env.source_id.clone(),
        account_id: env.account_id.clone(),
        profile_id: env.profile_id.clone(),
        native_thread: native_thread.to_string(),
    }
    .encode();
    match intent.state.as_str() {
        "bound" => {
            // Replay: identical evidence returns the recorded session.
            if intent.run_id.as_deref().is_some_and(|r| r != run_id) {
                return Err(ApiError::new(
                    code::REQUEST_MISMATCH,
                    "原生绑定回报的 Run 与意图登记 Run 不一致。",
                    None,
                    &["沿用原 Run", "人工核清"],
                ));
            }
            let existing =
                sessions::session_by_native_key(tx, &key).map_err(|e| invalid(e.to_string()))?;
            return match existing {
                Some(row) if row.chat_id == intent.chat_id => {
                    Ok(Claim::Replay(session_to_public(&row)))
                }
                _ => Err(ApiError::new(
                    code::REQUEST_MISMATCH,
                    "同一意图回报了不同的原生身份。",
                    None,
                    &["沿用原证据", "人工核清"],
                )),
            };
        }
        "conflict" => {
            return Err(session_unavailable("该意图的归属证据已冲突，隔离待核实。"));
        }
        "pending" => {
            if intent
                .run_id
                .as_deref()
                .is_some_and(|expected| expected != run_id)
            {
                return Err(ApiError::new(
                    code::TARGET_MISMATCH,
                    "原生绑定回报的 Run 与登记意图冻结的 Run 不一致。",
                    None,
                    &["核对原 Run", "不覆盖意图归属"],
                ));
            }
        }
        other => return Err(invalid(format!("意图状态 {other} 不可绑定。"))),
    }
    // Aliases of one (source, account, profile) key must be normalized
    // before binding; independence cannot be assumed from a label.
    let canonical = registry::env_canonical(tx, &env.source_id, &env.account_id, &env.profile_id)
        .map_err(|e| invalid(e.to_string()))?;
    if canonical.map(|c| c.id) != Some(env.id.clone()) {
        return Ok(Claim::Conflict(
            "同一来源的别名登记不能证明来源独立，禁止绑定。",
        ));
    }
    if !evidence_ok || native_thread.trim().is_empty() {
        return Err(ambiguous("原生回报无法证明对应创建意图且确为独立新线程。"));
    }
    if let Some(_taken) =
        sessions::session_by_native_key(tx, &key).map_err(|e| invalid(e.to_string()))?
    {
        return Ok(Claim::Conflict(
            "该原生线程已有归属，新申请撞键不夺走已知归属。",
        ));
    }
    Ok(Claim::New(key))
}
