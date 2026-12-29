use super::access::{hidden, invalid, parse_now, require_grant, stale, unsupported};
use super::catalog;
use super::read::route_to_public;
use super::store::{registry, sessions};
use super::{store, RoutePreview};
use handoff::api::harness::{PreviewSessionRoute, SessionRoute};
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
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let candidate = evaluate(&tx, now_ms, req)?;
        let route = req
            .model_id
            .as_ref()
            .map(|_| candidate.publish(&tx, req))
            .transpose()?;
        let preview = RoutePreview {
            verdict: if route.is_some() { "ready" } else { "degraded" }.into(),
            missing: if route.is_some() {
                vec![]
            } else {
                vec!["modelId".into()]
            },
            route,
            allowed: candidate.assessment.allowed,
        };
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(preview)
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Candidate {
    pub capabilities_id: String,
    pub generation: i64,
    pub assessment: super::mode::Assessment,
}

/// A pending choice must not allocate a route ID or become visible to Chat.
pub(super) fn evaluate(
    tx: &Transaction<'_>,
    now_ms: i64,
    req: &PreviewSessionRoute,
) -> Result<Candidate, ApiError> {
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

    let assessment = mode.assess(tx, req, &env, &caps, &facts, now_ms)?;
    if req
        .model_id
        .as_ref()
        .is_some_and(|model| !caps.model_ids.contains(model))
    {
        return Err(unsupported("模型不在当前有效集合内，同名环境不继承批准。"));
    }
    Ok(Candidate {
        capabilities_id: caps.id,
        generation: env.generation,
        assessment,
    })
}

impl Candidate {
    pub(super) fn publish(
        &self,
        tx: &Transaction<'_>,
        req: &PreviewSessionRoute,
    ) -> Result<SessionRoute, ApiError> {
        let route = sessions::RouteRow {
            id: store::next_id(tx, "route", "hroute").map_err(|e| invalid(e.to_string()))?,
            chat_id: req.chat_id.clone(),
            harness_id: req.harness_id.clone(),
            mode: req.mode.clone(),
            selection: req.selection,
            scope_id: req.scope_id.clone(),
            capabilities_id: self.capabilities_id.clone(),
            generation: self.generation,
            model_id: req.model_id.clone(),
            session_id: req.session_id.clone(),
            source_session_id: req.source_session_id.clone(),
            cutoff_id: req.cutoff_id.clone(),
            material_ids: req.material_ids.clone(),
            differences: self.assessment.differences.clone(),
        };
        sessions::route_insert(tx, &route).map_err(|e| invalid(e.to_string()))?;
        Ok(route_to_public(&route))
    }
}

impl sessions::RouteRow {
    pub(super) fn into_request(self) -> PreviewSessionRoute {
        PreviewSessionRoute {
            chat_id: self.chat_id,
            harness_id: self.harness_id,
            selection: self.selection,
            scope_id: self.scope_id,
            model_id: self.model_id,
            mode: self.mode,
            session_id: self.session_id,
            source_session_id: self.source_session_id,
            cutoff_id: self.cutoff_id,
            material_ids: self.material_ids,
        }
    }
}
