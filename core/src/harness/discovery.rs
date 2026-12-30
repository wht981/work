//! Passive discovery. The trusted host supplies facts, never client output,
//! credentials, or a path for Work to open. Nothing here enumerates files,
//! invokes an adapter, selects an account or issues an execution permission.
use super::access::{hidden, invalid, parse_now, require_grant};
use super::catalog;
use super::mode::{supported_by_host, Mode};
use super::read::env_to_public;
use super::store::{grants::GrantRow, registry, sessions};
use super::time::parse_rfc3339_millis;
use super::{ScopeFacts, ScopeSnapshot};
use handoff::api::execution::{ExecutionGrant, ExecutionScope};
use handoff::api::harness::Harness;
use handoff::api::ApiError;
use rusqlite::Transaction;
use std::path::Path;

mod locations;

/// Local, non-deserializable adapter evidence for a single trusted source.
/// The host must resolve the actual executable (including symlinks) before
/// reporting it. Absence of a verified account reference means signed out.
pub struct ClientObservation<'a> {
    pub source_id: &'a str,
    pub executable: Option<&'a Path>,
    pub client_version: &'a str,
    pub protocol_version: &'a str,
    pub account_id: Option<&'a str>,
    pub profile_id: &'a str,
    pub generation: i64,
    pub online: bool,
    pub verified_at: &'a str,
    pub expires_at: &'a str,
    pub model: Option<ModelObservation<'a>>,
}

/// Actions observed for exactly one model in one immutable snapshot.
/// Two independent indexes in HarnessCapabilities do not prove a pair.
pub struct ModelObservation<'a> {
    pub capabilities_id: &'a str,
    pub revision: i64,
    pub model_id: &'a str,
    pub actions: &'a [&'a str],
}

/// Local projection for one explicit choice. No executable path, native
/// handle, authority or raw diagnostic escapes through this result.
#[derive(Debug, PartialEq)]
pub struct EnvironmentSnapshot {
    pub harness: Harness,
    pub scope: ScopeSnapshot,
    pub installed: bool,
    pub authenticated: bool,
    pub readable: bool,
    pub executable: bool,
    pub verified_at: String,
    pub expires_at: String,
    pub capabilities_id: Option<String>,
    pub capability_revision: Option<i64>,
    pub model_id: Option<String>,
    pub actions: Vec<String>,
}

fn live(deadline: &str, now_ms: i64) -> bool {
    parse_rfc3339_millis(deadline).is_some_and(|t| now_ms < t)
}

impl<P, W> crate::Core<P, W> {
    /// Local display only. Supply an execution scope/grant pair only if
    /// freshly verified by the single authority for this caller. Dispatch
    /// must still recheck and spend it in its own transaction.
    pub fn harness_discover(
        &self,
        now: &str,
        choice: &ScopeSnapshot,
        allowed: &[(&str, &Path)],
        observation: &ClientObservation<'_>,
        authority: Option<(&ExecutionScope, &ExecutionGrant)>,
    ) -> Result<EnvironmentSnapshot, ApiError> {
        self.with_discovery(now, choice, |context, tx, now_ms| {
            let legacy = authority.filter(|(scope, _)| scope.action == "execute-chat");
            context.observe(tx, now_ms, allowed, observation, legacy)
        })
    }

    fn with_discovery<T>(
        &self,
        now: &str,
        choice: &ScopeSnapshot,
        read: impl FnOnce(Discovery, &Transaction<'_>, i64) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|e| invalid(e.to_string()))?;
        let context = Discovery::current(
            &tx,
            now_ms,
            &choice.chat_id,
            &choice.harness_id,
            &choice.scope_id,
        )?;
        if choice != &context.snapshot() {
            return Err(hidden());
        }
        let snapshot = read(context, &tx, now_ms)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(snapshot)
    }
}

/// A historical profile may be listed, but only the current selection
/// may be checked with execution authority.
pub(super) struct Discovery {
    env: registry::EnvRow,
    scope: registry::ScopeRow,
    pub(super) grant: GrantRow,
    installation_evidence: Option<String>,
}

impl Discovery {
    pub(super) fn current(
        tx: &Transaction<'_>,
        now_ms: i64,
        chat: &str,
        harness: &str,
        scope: &str,
    ) -> Result<Self, ApiError> {
        let env = registry::env(tx, harness)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)?;
        let scope = catalog::current_scope(tx, &env, chat, scope)?;
        let grant = require_grant(tx, &env, now_ms)?;
        if !catalog::canonical(tx, &env)? {
            return Err(hidden());
        }
        Ok(Self {
            env,
            scope,
            grant,
            installation_evidence: None,
        })
    }

    fn snapshot(&self) -> ScopeSnapshot {
        ScopeSnapshot {
            scope_id: self.scope.id.clone(),
            chat_id: self.scope.chat_id.clone(),
            harness_id: self.scope.harness_id.clone(),
            selection: self.scope.selection,
            generation: self.scope.generation,
            location_id: self.scope.location_id.clone(),
        }
    }

    pub(super) fn observe(
        &self,
        tx: &Transaction<'_>,
        now_ms: i64,
        allowed: &[(&str, &Path)],
        observation: &ClientObservation<'_>,
        authority: Option<(&ExecutionScope, &ExecutionGrant)>,
    ) -> Result<EnvironmentSnapshot, ApiError> {
        let Self {
            env, scope, grant, ..
        } = self;
        let start = parse_now(observation.verified_at)?;
        let end = parse_now(observation.expires_at)?;
        if start >= end {
            return Err(invalid("客户端核实时间必须早于截止时间。"));
        }
        let installed = observation.source_id == env.source_id
            && locations::installation_matches(allowed, observation)
            && observation.client_version == env.client_version
            && observation.protocol_version == env.protocol_version;
        let authenticated = installed
            && observation.generation == env.generation
            && observation.account_id == Some(env.account_id.as_str())
            && observation.profile_id == env.profile_id
            && start <= now_ms
            && now_ms < end;
        let facts = catalog::online(scope).ok();
        let readable = authenticated && observation.online && facts.is_some();
        let mut snapshot = EnvironmentSnapshot {
            harness: env_to_public(env),
            scope: self.snapshot(),
            installed,
            authenticated,
            readable,
            executable: false,
            verified_at: observation.verified_at.into(),
            expires_at: observation.expires_at.into(),
            capabilities_id: None,
            capability_revision: None,
            model_id: None,
            actions: Vec::new(),
        };
        if grant.expires_at_ms < end {
            snapshot.expires_at = grant.expires_at.clone();
        }
        if let (Some(facts), Some(model)) = (facts.filter(|_| readable), &observation.model) {
            let current = catalog::current_catalog(tx, scope).ok().filter(|caps| {
                catalog::fresh(caps, now_ms).is_ok()
                    && model.capabilities_id == caps.id
                    && model.revision == caps.revision
                    && caps.model_ids.iter().any(|id| id == model.model_id)
            });
            if let Some(caps) = current {
                // A host using installation-bound evidence must present the
                // original pin. A bare path cannot consume that catalog.
                match &self.installation_evidence {
                    Some(id) if id != &caps.evidence_id => {
                        return Err(super::access::stale("目录依据来自另一份安装核实。"));
                    }
                    None if locations::is_pinned(&caps.evidence_id) => return Ok(snapshot),
                    _ => {}
                }
                snapshot.apply_model(&caps, model, &facts)?;
                if let Some(pair) = authority {
                    snapshot.executable =
                        snapshot.can_send(tx, env, &caps, &facts, pair, now_ms)?;
                }
            }
        }
        if let Some((scope, permission)) = authority.filter(|_| snapshot.executable) {
            snapshot.limit_expiry(&scope.expires_at)?;
            snapshot.limit_expiry(&permission.expires_at)?;
        }
        Ok(snapshot)
    }
}

impl EnvironmentSnapshot {
    pub(super) fn limit_expiry(&mut self, deadline: &str) -> Result<(), ApiError> {
        if parse_now(deadline)? < parse_now(&self.expires_at)? {
            self.expires_at = deadline.to_string();
        }
        Ok(())
    }

    fn apply_model(
        &mut self,
        caps: &registry::CapsRow,
        model: &ModelObservation<'_>,
        facts: &ScopeFacts,
    ) -> Result<(), ApiError> {
        self.capabilities_id = Some(caps.id.clone());
        self.capability_revision = Some(caps.revision);
        self.model_id = Some(model.model_id.into());
        if parse_now(&caps.observed_at)? > parse_now(&self.verified_at)? {
            self.verified_at = caps.observed_at.clone();
        }
        self.limit_expiry(&caps.expires_at)?;
        self.actions = caps
            .actions
            .iter()
            .filter(|action| {
                model.actions.contains(&action.as_str()) && supported_by_host(action, facts)
            })
            .cloned()
            .collect();
        Ok(())
    }

    fn can_send(
        &self,
        tx: &Transaction<'_>,
        env: &registry::EnvRow,
        caps: &registry::CapsRow,
        facts: &ScopeFacts,
        authority: (&ExecutionScope, &ExecutionGrant),
        now_ms: i64,
    ) -> Result<bool, ApiError> {
        let (execution, grant) = authority;
        if grant.id.is_empty()
            || grant.revoked
            || grant.spent_by.is_some()
            || grant.permission != "execute"
            || execution.id.is_empty()
            || execution.revision < 1
            || grant.scope_id != execution.id
            || grant.scope_revision != execution.revision
            || execution.account_id != env.account_id
            || execution.profile_id != env.profile_id
            || execution.capability_revision != caps.revision
            || !live(&execution.expires_at, now_ms)
            || !live(&grant.expires_at, now_ms)
            || !self.actions.iter().any(|a| a == "send")
        {
            return Ok(false);
        }
        let Some(route) =
            sessions::route(tx, &execution.route_ref).map_err(|e| invalid(e.to_string()))?
        else {
            return Ok(false);
        };
        if route.harness_id != env.id
            || route.chat_id != self.scope.chat_id
            || route.scope_id != self.scope.scope_id
            || route.selection != self.scope.selection
            || route.generation != env.generation
            || route.capabilities_id != caps.id
            || route.model_id != self.model_id
            || !self.actions.contains(&route.mode)
        {
            return Ok(false);
        }
        // Reuse preview's native ownership, host constraints and busy checks
        // without creating a new route or consuming a grant.
        let req = route.into_request();
        Ok(Mode::parse(&req)?
            .assess(tx, &req, env, caps, facts, now_ms)
            .is_ok())
    }
}

impl<P, W> crate::Core<P, W> {
    /// One passive projection per host observation, in input order. A
    /// previous profile can be inspected without selecting it. Hidden
    /// profiles are omitted and missing evidence never implies a model.
    pub fn harness_model_catalog(
        &self,
        now: &str,
        chat_id: &str,
        allowed: &[(&str, &Path)],
        observations: &[(&str, &ClientObservation<'_>)],
    ) -> Result<Vec<EnvironmentSnapshot>, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|e| invalid(e.to_string()))?;
        super::store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let mut entries = Vec::new();
        for &(id, observation) in observations {
            let Some(scope) = registry::latest_choice(&tx, chat_id, Some(id))
                .map_err(|e| invalid(e.to_string()))?
            else {
                continue;
            };
            let Some(env) = registry::env(&tx, id).map_err(|e| invalid(e.to_string()))? else {
                continue;
            };
            if scope.generation != env.generation || !catalog::canonical(&tx, &env)? {
                continue;
            }
            let Some(grant) = super::store::grants::grant_for(
                &tx,
                &env.source_id,
                &env.account_id,
                &env.profile_id,
                now_ms,
            )
            .map_err(|e| invalid(e.to_string()))?
            else {
                continue;
            };
            let context = Discovery {
                env,
                scope,
                grant,
                installation_evidence: None,
            };
            entries.push(context.observe(&tx, now_ms, allowed, observation, None)?);
        }
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(entries)
    }
}
