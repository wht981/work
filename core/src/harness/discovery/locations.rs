//! Host evidence remains passive. Only rows from the explicit local resolver
//! opt into fresh metadata checks at pinning and subsequent use.
mod resolve;
use super::super::access::{stale, unsupported};
use super::{
    catalog, invalid, registry, ApiError, ClientObservation, EnvironmentSnapshot, ExecutionGrant,
    ExecutionScope, ScopeSnapshot,
};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

fn clean(path: &Path) -> bool {
    path.is_absolute()
        && path.file_name().is_some()
        && !path.as_os_str().as_encoded_bytes().contains(&0)
        && !path.components().any(|c| c == Component::ParentDir)
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
}

// Legacy observations carry no installation ID. A list of alternatives
// cannot establish which one owns a snapshot. Repeated identical entries
// are harmless. For multiple installations use the pinned entry below.
pub(super) fn installation_matches(
    allowed: &[(&str, &Path)],
    client: &ClientObservation<'_>,
) -> bool {
    let Some(path) = client.executable.filter(|p| clean(p)) else {
        return false;
    };
    let mut matches = allowed
        .iter()
        .filter(|(source, _)| *source == client.source_id)
        .peekable();
    matches.peek().is_some() && matches.all(|(_, target)| target.as_os_str() == path.as_os_str())
}

#[derive(Clone, Copy)]
pub struct LocatedClient<'a> {
    client: &'a ClientObservation<'a>,
    candidate: &'a Path,
    installation_id: &'a str,
    version_source: &'a str,
    resolved: Option<&'a resolve::ResolvedInstallation<'a>>,
}

impl ClientObservation<'_> {
    /// The candidate is the explicit configured path. `executable` is the
    /// host-verified final target, None for missing or dangling candidates.
    /// Supply opaque host references, never a filename as installation ID.
    /// The ID must change on replacement even if the version is identical.
    pub fn at_location<'a>(
        &'a self,
        candidate: &'a Path,
        installation_id: &'a str,
        version_source: &'a str,
    ) -> LocatedClient<'a> {
        LocatedClient {
            client: self,
            candidate,
            installation_id,
            version_source,
            resolved: None,
        }
    }

    /// One entry per input in order. The allowlist names resolved targets
    /// by source. This pass neither consults accounts nor chooses a default.
    pub fn installation_candidates<'a>(
        allowed: &[(&str, &Path)],
        observations: &[LocatedClient<'a>],
    ) -> Vec<InstallationCandidate<'a>> {
        // Reject all aliases of either identity if a candidate was
        // retargeted in this batch, regardless of enumeration order.
        let mut conflicts = HashSet::new();
        // A final target cannot simultaneously be a link to another file.
        let mut paths = HashMap::new();
        let mut identities = HashMap::new();
        for row in observations {
            let subject = row.subject();
            let prior = [
                paths.insert((subject, row.candidate), row),
                row.client
                    .executable
                    .and_then(|p| paths.insert((subject, p), row)),
                identities.insert(row.key(), row),
            ];
            for other in prior.into_iter().flatten() {
                if !row.same_installation(other) {
                    conflicts.insert(row.key());
                    conflicts.insert(other.key());
                }
            }
        }
        let mut first = HashMap::new();
        observations
            .iter()
            .enumerate()
            .map(|(index, &location)| {
                let verified = !conflicts.contains(&location.key()) && location.allowed(allowed);
                let duplicate_of = if verified {
                    let original = *first.entry(location.key()).or_insert(index);
                    (original != index).then_some(original)
                } else {
                    None
                };
                InstallationCandidate {
                    location,
                    verified,
                    duplicate_of,
                }
            })
            .collect()
    }
}

type Subject<'a> = (&'a str, Option<&'a str>, &'a str);

impl<'a> LocatedClient<'a> {
    fn subject(&self) -> Subject<'a> {
        (
            self.client.source_id,
            self.client.account_id,
            self.client.profile_id,
        )
    }

    fn key(&self) -> (Subject<'a>, &'a str) {
        (self.subject(), self.installation_id)
    }

    fn allowed(&self, allowed: &[(&str, &Path)]) -> bool {
        let c = self.client;
        let Some(target) = c.executable else {
            return false;
        };
        clean(self.candidate)
            && clean(target)
            && [
                self.installation_id,
                self.version_source,
                c.source_id,
                c.profile_id,
                c.client_version,
                c.protocol_version,
            ]
            .into_iter()
            .all(catalog::reference)
            && c.account_id.is_none_or(catalog::reference)
            && match self.resolved {
                Some(file) => file.matches(c.source_id, target, allowed),
                None => allowed
                    .iter()
                    .any(|(s, p)| *s == c.source_id && p.as_os_str() == target.as_os_str()),
            }
    }

    fn same_installation(&self, other: &Self) -> bool {
        self.installation_id == other.installation_id
            && self.client.executable == other.client.executable
            && self.client.client_version == other.client.client_version
            && self.client.protocol_version == other.client.protocol_version
            && self.version_source == other.version_source
    }
}

/// Only local, validated references and input positions are exposed.
/// Duplicate aliases remain identifiable without emitting filesystem paths.
pub struct InstallationCandidate<'a> {
    location: LocatedClient<'a>,
    verified: bool,
    duplicate_of: Option<usize>,
}

impl<'a> InstallationCandidate<'a> {
    pub fn installation_id(&self) -> Option<&'a str> {
        self.verified.then_some(self.location.installation_id)
    }

    pub fn version_source(&self) -> Option<&'a str> {
        self.verified.then_some(self.location.version_source)
    }

    pub fn duplicate_of(&self) -> Option<usize> {
        self.duplicate_of
    }

    pub fn missing(&self) -> bool {
        self.location.client.executable.is_none()
    }

    fn target(&self) -> Result<&'a Path, ApiError> {
        self.location
            .client
            .executable
            .filter(|_| self.verified && self.location.resolved.is_none_or(|file| file.current()))
            .ok_or_else(|| unsupported("安装目标缺失、未经核实或存在冲突。"))
    }
}

/// Keep this process-local binding with the explicit selection, never in a
/// global cache. It is neither a read grant nor an execution permission.
pub struct InstallationPin {
    choice: ScopeSnapshot,
    candidate: PathBuf,
    target: PathBuf,
    installation_id: String,
    version_source: String,
    from_path: bool,
    read_grant: String,
    evidence: String,
    invalidated: bool,
}

const PIN_PREFIX: &str = "work-install:";

pub(super) fn is_pinned(id: &str) -> bool {
    id.strip_prefix(PIN_PREFIX)
        .is_some_and(|suffix| suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl InstallationPin {
    /// Reference for the host's CatalogPage.evidence_id from this specific
    /// observation. The host retains the evidence, not the raw path in Core.
    pub fn evidence_id(&self) -> &str {
        &self.evidence
    }
}

impl<P, W> crate::Core<P, W> {
    /// Pin exactly one host-verified candidate after explicit selection and
    /// before the first catalog request. This order prevents reassigning a
    /// pre-existing catalog or route to a newly seen file after a restart.
    pub fn harness_pin_installation(
        &self,
        now: &str,
        choice: &ScopeSnapshot,
        entry: &InstallationCandidate<'_>,
    ) -> Result<InstallationPin, ApiError> {
        // Resolve outside the database transaction; preserve grant error precedence.
        let checked = entry.target();
        self.with_discovery(now, choice, |context, tx, now_ms| {
            let target = checked?;
            let location = entry.location;
            let client = location.client;
            if registry::latest_refresh(tx, &choice.scope_id, None)
                .map_err(|e| invalid(e.to_string()))?
                .is_some()
            {
                return Err(stale("已有目录请求，须重新选择后核实安装。"));
            }
            let allowed = [(client.source_id, target)];
            let view = context.observe(tx, now_ms, &allowed, client, None)?;
            if !view.authenticated {
                return Err(unsupported("当前安装、版本或账号档案未经核实。"));
            }
            // Independent pins made before the same refresh must not share
            // its result. Generate an opaque correlation ID without a write.
            let id: String = tx
                .query_row("SELECT hex(randomblob(16))", [], |row| row.get(0))
                .map_err(|e| invalid(e.to_string()))?;
            Ok(InstallationPin {
                evidence: format!("{PIN_PREFIX}{id}"),
                choice: choice.clone(),
                candidate: location.candidate.to_owned(),
                target: target.to_owned(),
                installation_id: location.installation_id.into(),
                version_source: location.version_source.into(),
                from_path: location.resolved.is_some(),
                read_grant: context.grant.id.clone(),
                invalidated: false,
            })
        })
    }

    /// Re-observe the selected candidate, never a fallback. Once identity
    /// is lost even a return to the old path requires explicit reselection,
    /// a new pin, refresh and preview. All of those actions are external.
    pub fn harness_discover_installation(
        &self,
        now: &str,
        pin: &mut InstallationPin,
        entry: &InstallationCandidate<'_>,
        authority: Option<(&ExecutionScope, &ExecutionGrant)>,
    ) -> Result<EnvironmentSnapshot, ApiError> {
        let checked = entry.target();
        let result = self.with_discovery(now, &pin.choice, |mut context, tx, now_ms| {
            let target = checked?;
            let location = entry.location;
            let client = location.client;
            if pin.invalidated
                || context.grant.id != pin.read_grant
                || pin.from_path != location.resolved.is_some()
                || pin.candidate != location.candidate
                || pin.target != target
                || pin.installation_id != location.installation_id
                || pin.version_source != location.version_source
            {
                return Err(stale("安装位置、身份、版本来源或读权已变化，须重新选择。"));
            }
            let allowed = [(client.source_id, target)];
            context.installation_evidence = Some(pin.evidence.clone());
            let legacy = authority.filter(|(scope, _)| scope.action == "execute-chat");
            context.observe(tx, now_ms, &allowed, client, legacy)
        });
        if !result.as_ref().is_ok_and(|view| view.authenticated) {
            pin.invalidated = true;
        }
        result
    }
}
