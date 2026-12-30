//! Scope the composed project view and receipts to current endpoint facts.
//! The original set_project_link transaction remains the only link writer.
use super::super::{Failure, PortResult, ProjectDomain};
use handoff::api::project::SetProjectLink;

impl ProjectDomain<'_> {
    pub(crate) fn project_target_visible(&self, kind: &str, id: &str) -> bool {
        match kind {
            "Chat" => self.access.visible(kind, id),
            "Task" => Self::live_task(self.db, id).is_ok(),
            "Source" => self
                .catalog
                .target(kind, id)
                .is_some_and(|f| f.state == "available"),
            _ => false,
        }
    }

    pub(crate) fn project_reference_visible(&self, reference: &str) -> bool {
        reference
            .split_once(':')
            .is_some_and(|(kind, id)| self.project_target_visible(kind, id))
    }

    // Check before the request journal can replay an earlier success. The
    // transaction still compares revisions and rechecks the catalog on writes.
    pub(crate) fn check_link_target(&self, req: &SetProjectLink) -> PortResult<()> {
        let id = req.target_id.trim();
        match req.target_kind.as_str() {
            "Source" if req.linked => self.check_source_link(id),
            "Chat" if req.linked => self.check_endpoint("Chat", id),
            _ => Ok(()),
        }
    }

    pub(crate) fn check_source_link(&self, id: &str) -> PortResult<()> {
        let fact = self.catalog.target("Source", id).ok_or(Failure::Denied)?;
        if fact.state != "available" {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        Ok(())
    }
}
