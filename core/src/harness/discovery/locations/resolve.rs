//! Host-side static lookup for one explicit local path. No PATH search,
//! bundle traversal, executable reads, version probes or account inference.
use super::{catalog, clean, ClientObservation, LocatedClient};
use std::path::{Path, PathBuf};

/// Process-local only. Keep paths and filesystem identifiers out of wire
/// records and diagnostics. A match establishes neither authorship nor login.
pub struct ResolvedInstallation<'a> {
    candidate: &'a Path,
    found: Option<Found<'a>>,
}

struct Found<'a> {
    source: &'a str,
    target: PathBuf,
    id: String,
    application: bool,
}

impl ClientObservation<'_> {
    /// The trusted host names exact canonical targets and their sources.
    /// A configured alias may point to one of those targets, but never
    /// establishes a source by its spelling. A missing ID means unavailable.
    pub fn resolve_installation<'a>(
        candidate: &'a Path,
        allowed: &[(&'a str, &Path)],
    ) -> ResolvedInstallation<'a> {
        ResolvedInstallation {
            candidate,
            found: resolve(candidate, allowed),
        }
    }
}

impl<'a> ResolvedInstallation<'a> {
    pub fn source_id(&self) -> Option<&'a str> {
        self.found.as_ref().map(|f| f.source)
    }

    pub fn installation_id(&self) -> Option<&str> {
        self.found.as_ref().map(|f| f.id.as_str())
    }

    pub fn is_application(&self) -> bool {
        self.found.as_ref().is_some_and(|f| f.application)
    }

    pub fn cli_path(&self) -> Option<&Path> {
        self.found
            .as_ref()
            .filter(|f| !f.application)
            .map(|f| f.target.as_path())
    }

    /// Join independent version/account evidence to this observation for
    /// installation_candidates. Keep unavailable rows so a lost selection
    /// can be invalidated through harness_discover_installation.
    pub fn locate<'b>(
        &'b self,
        client: &'b ClientObservation<'b>,
        version_source: &'b str,
    ) -> LocatedClient<'b> {
        LocatedClient {
            client,
            candidate: self.candidate,
            installation_id: self.installation_id().unwrap_or_default(),
            version_source,
            resolved: Some(self),
        }
    }

    pub(super) fn matches(&self, source: &str, target: &Path, allowed: &[(&str, &Path)]) -> bool {
        self.source_id() == Some(source)
            && self.cli_path() == Some(target)
            && source_for(self.candidate, target, allowed) == Some(source)
    }

    pub(super) fn current(&self) -> bool {
        let Some(f) = &self.found else { return false };
        resolve(self.candidate, &[(f.source, &f.target)])
            .is_some_and(|now| !now.application && now.id == f.id)
    }
}

fn source_for<'a>(
    candidate: &Path,
    target: &Path,
    allowed: &[(&'a str, &Path)],
) -> Option<&'a str> {
    if !clean(target) || (candidate != target && allowed.iter().any(|(_, path)| *path == candidate))
    {
        return None;
    }
    let mut sources = allowed
        .iter()
        .filter_map(|&(source, path)| (path.as_os_str() == target.as_os_str()).then_some(source));
    let source = sources.next()?;
    if !catalog::reference(source) || sources.any(|other| other != source) {
        return None;
    }
    Some(source)
}

fn resolve<'a>(candidate: &Path, allowed: &[(&'a str, &Path)]) -> Option<Found<'a>> {
    if !clean(candidate) {
        return None;
    }
    let target = candidate.canonicalize().ok()?;
    let source = source_for(candidate, &target, allowed)?;
    let meta = target.symlink_metadata().ok()?;
    let application = if meta.is_dir() {
        if !bundle(&target) {
            return None;
        }
        true
    } else {
        // A desktop launcher must not become a CLI through a renamed link.
        // Bundled tools outside Contents/MacOS may be allowlisted separately.
        if !meta.is_file() || meta.len() == 0 || bundle(&target) {
            return None;
        }
        target.ancestors().any(|dir| {
            dir.ends_with("Contents/MacOS") && dir.ancestors().nth(2).is_some_and(bundle)
        })
    };
    let id = identity(&meta)?;
    if candidate.canonicalize().ok()? != target || identity(&candidate.metadata().ok()?)? != id {
        return None;
    }
    Some(Found {
        source,
        target,
        id,
        application,
    })
}

fn bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

#[cfg(unix)]
fn identity(meta: &std::fs::Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if meta.mode() & 0o111 == 0 {
        return None;
    }
    // Device and inode catch rename-over. Include nanosecond change and
    // modification times for in-place updates, even at the same version.
    Some(format!(
        "unix:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}:{:x}",
        meta.dev(),
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.len()
    ))
}

#[cfg(not(unix))]
fn identity(_: &std::fs::Metadata) -> Option<String> {
    // Do not substitute path, file length or version for a file identity.
    None
}
