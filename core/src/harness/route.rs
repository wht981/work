use super::access::{hidden, invalid, parse_now, require_grant, stale, unsupported};
use super::catalog;
use super::read::route_to_public;
use super::store::{registry, sessions};
use super::{store, RoutePreview};
use handoff::api::harness::PreviewSessionRoute;
use handoff::api::ApiError;
use rusqlite::{Transaction, TransactionBehavior};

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
        let preview = preview(&tx, now_ms, req)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(preview)
    }
}

/// Both legacy previews and verified selections publish the same route.
/// The owner commits only after all additional evidence checks succeed.
pub(super) fn preview(
    tx: &Transaction<'_>,
    now_ms: i64,
    req: &PreviewSessionRoute,
) -> Result<RoutePreview, ApiError> {
    store::ensure(tx).map_err(|e| invalid(e.to_string()))?;
    let Some(env) = registry::env(tx, &req.harness_id).map_err(|e| invalid(e.to_string()))? else {
        return Err(hidden());
    };

    require_grant(tx, &env, now_ms)?;
    let mode = super::mode::Mode::parse(req)?;
    let scope = catalog::current_scope(tx, &env, &req.chat_id, &req.scope_id)?;
    if scope.selection != req.selection {
        return Err(stale("预览依据或选择序号已过期，重读或重定位。"));
    }
    let facts = catalog::online(&scope)?;
    let caps = catalog::preview_catalog(tx, &scope)?;
    catalog::fresh(&caps, now_ms)?;

    let mut missing: Vec<String> = Vec::new();

    let super::mode::Assessment {
        differences,
        allowed,
    } = mode.assess(tx, req, &env, &caps, &facts, now_ms)?;
    // Model: never inferred; an absent model degrades observably.
    match &req.model_id {
        Some(model) => {
            if !caps.model_ids.contains(model) {
                return Err(unsupported("模型不在当前有效集合内，同名环境不继承批准。"));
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
        id: store::next_id(tx, "route", "hroute").map_err(|e| invalid(e.to_string()))?,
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
    sessions::route_insert(tx, &route).map_err(|e| invalid(e.to_string()))?;
    Ok(RoutePreview {
        route: Some(route_to_public(&route)),
        verdict: "ready".to_string(),
        missing,
        allowed,
    })
}
