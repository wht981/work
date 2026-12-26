use super::access::{
    expired, hidden, invalid, parse_now, passed, require_grant, stale, unsupported,
};
use super::read::route_to_public;
use super::store::{registry, sessions};
use super::{store, RoutePreview, ScopeFacts};
use handoff::api::harness::PreviewSessionRoute;
use handoff::api::ApiError;
use rusqlite::TransactionBehavior;

impl<P, W> crate::Core<P, W> {
    /// PreviewSessionRoute (read/read): validate the frozen basis and
    /// persist an immutable route on success. Rejections change nothing
    /// and make no external call.
    pub fn harness_preview_route(
        &mut self,
        now: &str,
        req: &PreviewSessionRoute,
    ) -> Result<RoutePreview, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(env) = registry::env(&tx, &req.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };

        require_grant(&tx, &env, now_ms)?;
        let mode = super::mode::Mode::parse(req)?;
        // Scope and selection must be the current frozen basis.
        let Some(scope) =
            registry::scope(&tx, &req.scope_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(stale("预览依据不存在或已失效，重读或重定位。"));
        };
        let latest =
            registry::scope_latest(&tx, &req.chat_id).map_err(|e| invalid(e.to_string()))?;
        if scope.chat_id != req.chat_id
            || scope.harness_id != req.harness_id
            || scope.selection != req.selection
            || scope.generation != env.generation
            || latest.map(|l| l.selection) != Some(scope.selection)
        {
            return Err(stale("预览依据或选择序号已过期，重读或重定位。"));
        }
        let facts: ScopeFacts =
            serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;

        // Capability snapshot: current generation, complete and unexpired.
        let Some(caps) = registry::caps_current(&tx, &req.harness_id, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
        else {
            return Err(unsupported("能力目录未知，先刷新目录再预览。"));
        };
        if passed(now_ms, caps.expires_at_ms) {
            return Err(expired(format!(
                "能力目录已于 {} 过期，不能猜默认。",
                caps.expires_at
            )));
        }
        if !caps.complete {
            return Err(unsupported(format!(
                "能力目录不完整：{}。",
                caps.missing.clone().unwrap_or_else(|| "缺页".to_string())
            )));
        }
        if !facts.compatible || !facts.bounded {
            return Err(unsupported("环境实例与登记不兼容或宿主不可约束。"));
        }

        let mut missing: Vec<String> = Vec::new();

        let super::mode::Assessment {
            differences,
            allowed,
        } = mode.assess(&tx, req, &env, &caps, &facts, now_ms)?;
        // Model: never inferred; an absent model degrades observably.
        match &req.model_id {
            Some(model) => {
                if !caps.model_ids.contains(model) {
                    return Err(unsupported(format!(
                        "模型 {model} 不在当前有效集合内，同名环境不继承批准。"
                    )));
                }
            }
            None => {
                missing.push("modelId".to_string());
                return Ok(RoutePreview {
                    route: None,
                    verdict: "degraded".to_string(),
                    missing,
                    allowed,
                });
            }
        }

        let route = sessions::RouteRow {
            id: store::next_id(&tx, "route", "hroute").map_err(|e| invalid(e.to_string()))?,
            chat_id: req.chat_id.clone(),
            harness_id: req.harness_id.clone(),
            mode: req.mode.clone(),
            selection: req.selection,
            scope_id: req.scope_id.clone(),
            capabilities_id: caps.id.clone(),
            generation: env.generation,
            model_id: req.model_id.clone(),
            session_id: req.session_id.clone(),
            source_session_id: req.source_session_id.clone(),
            cutoff_id: req.cutoff_id.clone(),
            material_ids: req.material_ids.clone(),
            differences,
        };
        sessions::route_insert(&tx, &route).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(RoutePreview {
            route: Some(route_to_public(&route)),
            verdict: "ready".to_string(),
            missing,
            allowed,
        })
    }
}
