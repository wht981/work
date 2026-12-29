use super::access::{ambiguous, hidden, invalid, session_unavailable, unsupported};
use super::store::{grants, registry, sessions};
use super::{catalog, NativeKey, ScopeFacts, MODE_FORK, MODE_NEW, MODE_RESUME, SESSION_BOUND};
use handoff::api::harness::PreviewSessionRoute;
use handoff::api::{code, ApiError};

/// Preview and its advertised alternatives must apply the same host limits.
pub(super) fn supported_by_host(action: &str, facts: &ScopeFacts) -> bool {
    match action {
        "inspect" => facts.inspect_side_effect_free,
        "subscribe" => facts.subscribe_side_effect_free,
        MODE_NEW => facts.can_create_independent,
        MODE_FORK => facts.source_read_ok && facts.disclose_ok && facts.fork_independent_ok,
        _ => true,
    }
}

/// Local comparison only. Keep the native handle out of routes and diagnostics.
#[derive(PartialEq)]
pub(super) struct Binding {
    chat: String,
    revision: i64,
    key: NativeKey,
}

impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Binding")
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Assessment {
    pub binding: Option<Binding>,
    pub differences: Vec<String>,
    pub allowed: Vec<String>,
}

pub(super) enum Mode<'a> {
    New,
    Resume(&'a str),
    Fork { source_id: &'a str, cutoff: &'a str },
}

impl<'a> Mode<'a> {
    /// Report malformed mode fields before reading selection or capability state.
    pub(super) fn parse(req: &'a PreviewSessionRoute) -> Result<Self, ApiError> {
        if !req.material_ids.iter().all(|id| catalog::reference(id)) {
            return Err(invalid("选材须使用有效的材料引用。"));
        }
        match req.mode.as_str() {
            MODE_NEW => {
                if req.session_id.is_some()
                    || req.source_session_id.is_some()
                    || req.cutoff_id.is_some()
                {
                    return Err(invalid("new 方式不带目标 Session、源 Session 或截止点。"));
                }
                Ok(Self::New)
            }
            MODE_RESUME => {
                let Some(id) = req.session_id.as_deref() else {
                    return Err(ApiError::new(
                        code::TARGET_MISSING,
                        "resume 方式必须给出目标 sessionId。",
                        None,
                        &["先明确目标再提交"],
                    ));
                };
                if req.source_session_id.is_some() || req.cutoff_id.is_some() {
                    return Err(invalid("resume 方式不带源 Session 或截止点。"));
                }
                Ok(Self::Resume(id))
            }
            MODE_FORK => {
                if req.session_id.is_some() {
                    return Err(invalid("fork 方式不带目标 sessionId。"));
                }
                let (Some(source_id), Some(cutoff)) =
                    (req.source_session_id.as_deref(), req.cutoff_id.as_deref())
                else {
                    return Err(ApiError::new(
                        code::TARGET_MISSING,
                        "fork 方式必须成对给出 sourceSessionId 与 cutoffId。",
                        None,
                        &["先明确目标再提交"],
                    ));
                };
                if !catalog::reference(cutoff) {
                    return Err(invalid("分叉须提供有效的截止点引用。"));
                }
                Ok(Self::Fork { source_id, cutoff })
            }
            other => Err(invalid(format!("未知预览方式 {other}。"))),
        }
    }

    pub(super) fn assess(
        self,
        tx: &rusqlite::Transaction<'_>,
        req: &PreviewSessionRoute,
        env: &registry::EnvRow,
        caps: &registry::CapsRow,
        facts: &ScopeFacts,
        now_ms: i64,
    ) -> Result<Assessment, ApiError> {
        let material_count = req.material_ids.len();
        let allowed: Vec<_> = caps
            .actions
            .iter()
            .filter(|a| supported_by_host(a, facts))
            .cloned()
            .collect();
        let supports = |action: &str| allowed.iter().any(|a| a == action);
        let mut differences: Vec<String> = vec![format!("recipient:{}", env.display_name)];
        let binding = match self {
            Self::New => {
                if !supports(MODE_NEW) {
                    return Err(unsupported("当前环境不能证明可独立新开原生线程。"));
                }
                differences.push("history:fresh".to_string());
                None
            }
            Self::Resume(session_id) => {
                let session = bound(tx, env, session_id, now_ms)?;
                if session.chat != req.chat_id {
                    return Err(session_unavailable(
                        "Session 归属其他 Chat，重查归属或另选方式。",
                    ));
                }
                if !supports(MODE_RESUME) {
                    return Err(unsupported("当前能力目录不支持接续。"));
                }
                if sessions::writer_held(tx, &session.key.encode())
                    .map_err(|e| invalid(e.to_string()))?
                {
                    return Err(ApiError::new(
                        code::WRITE_LOCK_HELD,
                        "目标线程有写入未结束。",
                        None,
                        &["等待或另选目标", "不重发"],
                    ));
                }
                differences.push(format!("history:continue:{session_id}"));
                Some(session)
            }
            Self::Fork { source_id, cutoff } => {
                let source = bound(tx, env, source_id, now_ms)?;
                if source.chat == req.chat_id {
                    return Err(ambiguous("分叉目标必须是另一个 Chat。"));
                }
                if !supports(MODE_FORK) {
                    return Err(unsupported(
                        "不能核实分叉前缀、披露或独立新身份，停止分叉，另选空白或最小交接。",
                    ));
                }
                differences.push(format!("history:prefix:{cutoff}"));
                differences.push("disclosure:approved-prefix".to_string());
                Some(source)
            }
        };
        if material_count != 0 {
            if !facts.disclose_ok {
                return Err(unsupported("带材料须先验证披露许可。"));
            }
            differences.push(format!("disclosure:materials:{material_count}"));
        }
        Ok(Assessment {
            differences,
            allowed,
            binding,
        })
    }
}

fn bound(
    tx: &rusqlite::Transaction<'_>,
    env: &registry::EnvRow,
    id: &str,
    now_ms: i64,
) -> Result<Binding, ApiError> {
    let session = sessions::session(tx, id)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(|| ambiguous("无法确认所指定的上下文，留在原处消歧。"))?;
    if session.harness_id != env.id {
        let other = registry::env(tx, &session.harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)?;
        if grants::grant_for(
            tx,
            &other.source_id,
            &other.account_id,
            &other.profile_id,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?
        .is_none()
        {
            return Err(hidden());
        }
        return Err(ambiguous(
            "Session 的环境身份与所选不符，不能跨环境接续或分叉。",
        ));
    }
    if session.state != SESSION_BOUND || session.revision < 1 {
        return Err(session_unavailable(
            "Session 不可用或归属冲突，请重新核实。",
        ));
    }
    let key = session
        .verified_key(env)
        .ok_or_else(|| session_unavailable("无法核实原生线程归属。"))?;
    Ok(Binding {
        chat: session.chat_id,
        revision: session.revision,
        key,
    })
}
