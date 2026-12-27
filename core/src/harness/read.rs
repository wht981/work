use super::access::{ambiguous, hidden, invalid, parse_now, passed};
use super::store::{grants, registry, sessions};
use super::{catalog, store, HarnessEvent, HarnessView, SESSION_BOUND};
use handoff::api::harness::{Harness, HarnessCapabilities, ReadHarness, Session, SessionRoute};
use handoff::api::ApiError;

pub(super) fn env_to_public(row: &registry::EnvRow) -> Harness {
    Harness {
        id: row.id.clone(),
        revision: row.revision,
        display_name: row.display_name.clone(),
        source_id: row.source_id.clone(),
        account_id: row.account_id.clone(),
        profile_id: row.profile_id.clone(),
        client_version: row.client_version.clone(),
        protocol_version: row.protocol_version.clone(),
    }
}

pub(super) fn caps_to_public(row: &registry::CapsRow) -> HarnessCapabilities {
    HarnessCapabilities {
        id: row.id.clone(),
        revision: row.revision,
        harness_id: row.harness_id.clone(),
        scope_id: row.scope_id.clone(),
        observed_at: row.observed_at.clone(),
        expires_at: row.expires_at.clone(),
        complete: row.complete,
        model_ids: row.model_ids.clone(),
        actions: row.actions.clone(),
        evidence_id: row.evidence_id.clone(),
    }
}

pub(super) fn session_to_public(row: &sessions::SessionRow) -> Session {
    Session {
        id: row.id.clone(),
        chat_id: row.chat_id.clone(),
        harness_id: row.harness_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        source_session_id: row.source_session_id.clone(),
        cutoff_id: row.cutoff_id.clone(),
    }
}

pub(super) fn route_to_public(row: &sessions::RouteRow) -> SessionRoute {
    SessionRoute {
        id: row.id.clone(),
        chat_id: row.chat_id.clone(),
        harness_id: row.harness_id.clone(),
        mode: row.mode.clone(),
        selection: row.selection,
        scope_id: row.scope_id.clone(),
        capabilities_id: row.capabilities_id.clone(),
        model_id: row.model_id.clone(),
        session_id: row.session_id.clone(),
        source_session_id: row.source_session_id.clone(),
        cutoff_id: row.cutoff_id.clone(),
        material_ids: row.material_ids.clone(),
        differences: row.differences.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// ReadHarness (read/read): local view only, never a port call.
    pub fn harness_read(&self, now: &str, req: &ReadHarness) -> Result<HarnessView, ApiError> {
        let now_ms = parse_now(now)?;
        store::ensure(&self.db).map_err(|e| invalid(e.to_string()))?;
        let mut harnesses = Vec::new();
        let mut sessions = Vec::new();
        let mut limitations = Vec::new();

        let grant_for_env = |env: &registry::EnvRow| -> Result<bool, ApiError> {
            Ok(grants::grant_for(
                &self.db,
                &env.source_id,
                &env.account_id,
                &env.profile_id,
                now_ms,
            )
            .map_err(|e| invalid(e.to_string()))?
            .is_some())
        };

        if let Some(harness_id) = &req.harness_id {
            let Some(env) =
                registry::env(&self.db, harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("无法确认所指定的环境，留在原处消歧。"));
            };
            if !grant_for_env(&env)? {
                return Err(hidden());
            }
            if !catalog::canonical(&self.db, &env)? {
                return Err(ambiguous("同一来源存在多个登记，须先归一后才能辨认。"));
            }
        }

        let chat_sessions = sessions::sessions_for_chat(&self.db, &req.chat_id)
            .map_err(|e| invalid(e.to_string()))?;
        let mut visible: Vec<(sessions::SessionRow, registry::EnvRow)> = Vec::new();
        for session in chat_sessions {
            let Some(env) =
                registry::env(&self.db, &session.harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                continue;
            };
            if grant_for_env(&env)? {
                visible.push((session, env));
            }
        }

        if let Some(session_id) = &req.session_id {
            let found = visible.iter().any(|(s, env)| {
                &s.id == session_id && !req.harness_id.as_ref().is_some_and(|id| id != &env.id)
            });
            if !found {
                // 不揭示该 Session 不存在、属于其他 Chat 或未获读权。
                return Err(ambiguous("无法确认所指定的上下文，留在原处消歧。"));
            }
        }

        for (session, env) in &visible {
            if req.harness_id.as_ref().is_some_and(|h| h != &env.id)
                || req.session_id.as_ref().is_some_and(|s| s != &session.id)
            {
                continue;
            }
            if !harnesses.iter().any(|h: &registry::EnvRow| h.id == env.id) {
                harnesses.push(env.clone());
            }
            sessions.push(session_to_public(session));
            if session.state != SESSION_BOUND {
                limitations.push(format!(
                    "Session {} 当前为 {}，不可接续。",
                    session.id, session.state
                ));
            }
            if let Some(key) = &session.native_key {
                if sessions::writer_held(&self.db, key).map_err(|e| invalid(e.to_string()))? {
                    limitations.push(format!("Session {} 有写入未结束。", session.id));
                }
            }
        }
        // A user chooses a model before a native thread exists. Only
        // enumerate choices made in this Chat and covered by a live grant.
        if req.session_id.is_none() {
            for id in
                registry::choices(&self.db, &req.chat_id).map_err(|e| invalid(e.to_string()))?
            {
                if req.harness_id.as_ref().is_some_and(|wanted| wanted != &id)
                    || harnesses.iter().any(|h| h.id == id)
                {
                    continue;
                }
                let Some(env) = registry::env(&self.db, &id).map_err(|e| invalid(e.to_string()))?
                else {
                    continue;
                };
                if grant_for_env(&env)? && catalog::canonical(&self.db, &env)? {
                    harnesses.push(env);
                }
            }
        }
        let capabilities =
            visible_catalogs(&self.db, &req.chat_id, &harnesses, now_ms, &mut limitations)?;
        Ok(HarnessView {
            harnesses: harnesses.iter().map(env_to_public).collect(),
            capabilities,
            sessions,
            limitations,
        })
    }

    /// Recorded domain events in emission order (14 consumes by eventId
    /// dedup; no timestamps exist in this domain's design envelope).
    pub fn harness_events(&self) -> Result<Vec<HarnessEvent>, ApiError> {
        store::ensure(&self.db).map_err(|e| invalid(e.to_string()))?;
        let mut out = Vec::new();
        for row in store::events(&self.db).map_err(|e| invalid(e.to_string()))? {
            let event = match row.kind.as_str() {
                "HarnessCapabilitiesChanged" => HarnessEvent::CapabilitiesChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "SessionBound" => HarnessEvent::SessionBound(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "SessionAvailabilityChanged" => HarnessEvent::AvailabilityChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                other => return Err(invalid(format!("未知事件类别 {other}。"))),
            };
            out.push(event);
        }
        Ok(out)
    }
}

fn visible_catalogs(
    db: &rusqlite::Connection,
    chat_id: &str,
    harnesses: &[registry::EnvRow],
    now_ms: i64,
    limitations: &mut Vec<String>,
) -> Result<Vec<HarnessCapabilities>, ApiError> {
    let mut capabilities = Vec::new();
    let selected = registry::scope_latest(db, chat_id).map_err(|e| invalid(e.to_string()))?;
    for h in harnesses {
        let Some(caps) =
            registry::caps_for_chat(db, chat_id, &h.id).map_err(|e| invalid(e.to_string()))?
        else {
            limitations.push(format!("环境 {} 的能力目录未知，待核实。", h.id));
            continue;
        };
        if passed(now_ms, caps.expires_at_ms) {
            limitations.push(format!(
                "环境 {} 的能力目录已于 {} 过期，只可标时间查看。",
                h.id, caps.expires_at
            ));
        }
        if !caps.complete {
            limitations.push(format!("环境 {} 的能力目录不完整。", h.id));
        }
        if caps.generation != h.generation {
            limitations.push(format!("环境 {} 的能力目录属于旧代次，须重新核实。", h.id));
        }
        let live = registry::latest_refresh(db, &caps.scope_id, None)
            .map_err(|e| invalid(e.to_string()))?
            .is_some_and(|(_, id)| id.as_ref() == Some(&caps.id));
        if !live
            || selected.as_ref().map(|s| &s.id) != Some(&caps.scope_id)
            || catalog::fresh(&caps, now_ms).is_err()
        {
            limitations.push(format!(
                "环境 {} 仅显示上次核实的目录，时间为 {}。",
                h.id, caps.observed_at
            ));
        }
        capabilities.push(caps_to_public(&caps));
    }
    Ok(capabilities)
}
