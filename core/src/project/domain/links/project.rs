//! Scope the composed project view and receipts to current endpoint facts.
//! The original set_project_link transaction remains the only link writer.
use super::super::{db_err, Failure, PortResult, ProjectDomain, MARK_ASSIGNED};
use handoff::api::project::{SetProjectLink, TaskLink};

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

// 负责关系只按本次选择的端点判断。其他相关对话和历史负责人仍可保留。
impl ProjectDomain<'_> {
    pub(crate) fn binding_links(
        &self,
        project: (&str, i64),
        task: (&str, i64),
        chat: &str,
        bot: Option<&str>,
    ) -> PortResult<(TaskLink, Option<TaskLink>)> {
        let current = Self::live_project(self.db, project.0)?;
        if current.archived || current.revision != project.1 {
            return Err(Failure::Conflict("项目已变化".into()));
        }
        for (kind, id) in [("Task", task.0), ("Chat", chat)] {
            let linked: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_links WHERE project_id=?1
                 AND target_kind=?2 AND target_id=?3 AND linked=1)",
                    (project.0, kind, id),
                    |row| row.get(0),
                )
                .map_err(db_err)?;
            if !linked {
                return Err(Failure::Denied);
            }
        }
        if Self::live_task(self.db, task.0)?.task.revision != task.1 {
            return Err(Failure::Conflict("任务已变化".into()));
        }
        let chat = self.binding_endpoint(task.0, "Chat", chat, bot.is_none())?;
        let bot = bot
            .map(|id| self.binding_endpoint(task.0, "Bot", id, true))
            .transpose()?;
        Ok((chat, bot))
    }

    fn binding_endpoint(
        &self,
        task: &str,
        kind: &str,
        id: &str,
        assigned: bool,
    ) -> PortResult<TaskLink> {
        if !self.access.visible(kind, id) {
            return Err(Failure::Denied);
        }
        let (mark, revision) = Self::link_pair(self.db, task, kind, id)?;
        Self::check_mark_known(&mark)?;
        let mark = mark.ok_or(Failure::Denied)?;
        if assigned && mark != MARK_ASSIGNED {
            return Err(Failure::Denied);
        }
        Ok(TaskLink {
            task_id: task.into(),
            target_kind: kind.into(),
            target_id: id.into(),
            mark,
            revision,
        })
    }
}
