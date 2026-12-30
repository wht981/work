//! Only local domain reads. No native handle, history query or execution port.
use super::{Choice, Error, Live, Preview, Scope};
use crate::chat::iso8601;
use crate::compose::EventsAccessAdapter;
use crate::events::ViewAccessPort;
use crate::materials::{PreviewOutcome, STATE_AVAILABLE, STATE_SELECTED};
use handoff::api::files::{BrowseMaterials, PreviewReference};
use handoff::api::harness::{Harness, ReadHarness};
use handoff::api::project::ReadProject;

impl<P, W> Live<'_, P, W> {
    pub(super) fn read(&self) -> Result<Preview, Error> {
        let reader = self.who.reader();
        let grant = EventsAccessAdapter::for_core(self.core, self.who, self.now)
            .grant(&reader, self.now, None);
        if !grant.allowed
            || !grant.identity_verified
            || grant.revision < 1
            || grant.expires_at <= self.now
            || [
                &reader.archive,
                &reader.principal,
                &reader.scope,
                &reader.purpose,
                self.who.user_id(),
            ]
            .iter()
            .any(|id| id.trim().is_empty())
        {
            return Err(Error::Denied);
        }
        let choice = self
            .authority
            .current(self.who, self.now)
            .ok_or(Error::Denied)?;
        if choice.selection < 1
            || choice.read_revision < 1
            || choice.request_id.trim().is_empty()
            || choice.request_id.trim() != choice.request_id
            || choice.project_id.trim().is_empty()
            || choice
                .bot
                .as_ref()
                .is_some_and(|(id, v)| id.trim().is_empty() || *v < 1)
        {
            return Err(Error::Stale);
        }
        let project_revision = self.project_revision(&choice)?;
        let (source, from) = self.endpoint(&choice.chat_id, &choice.source_session)?;
        let (target, to) = self.endpoint(&choice.chat_id, &choice.target_session)?;
        if source.id == target.id
            || source.source_id != self.who.source_id()
            || source.account_id != self.who.account_id()
            || source.profile_id != self.who.profile_id()
        {
            return Err(Error::Stale);
        }
        let (source_revision, material_revision, content_id) = self.material(&choice)?;
        let text = self.excerpt(&choice, &content_id)?;
        Ok(Preview {
            scope: Scope {
                chat_id: choice.chat_id.clone(),
                project_id: choice.project_id.clone(),
                project_revision,
                reference: choice.reference.clone(),
                content_id,
                text,
                target,
                target_session: choice.target_session.clone(),
                bot: choice.bot.clone(),
                purpose: reader.purpose.clone(),
            },
            choice,
            reader,
            user: self.who.user_id().into(),
            actor_kind: self.who.actor_context().actor_kind,
            grant,
            source,
            source_revision,
            material_revision,
            session_revisions: (from, to),
        })
    }

    fn project_revision(&self, choice: &Choice) -> Result<i64, Error> {
        let views = self
            .core
            .compose_read_project(
                self.who,
                &ReadProject {
                    project_id: Some(choice.project_id.clone()),
                    name: None,
                    include_archived: false,
                },
            )
            .map_err(|_| Error::Denied)?;
        let [view] = views.as_slice() else {
            return Err(Error::Denied);
        };
        let linked = |kind: &str, id: &str| {
            view.links.iter().any(|link| {
                link.project_id == choice.project_id
                    && link.target_kind == kind
                    && link.target_id == id
                    && link.revision > 0
            })
        };
        if view.project.id != choice.project_id
            || view.project.archived
            || !linked("Chat", &choice.chat_id)
            || !linked("Source", &choice.reference.source_id)
        {
            return Err(Error::Denied);
        }
        Ok(view.project.revision)
    }

    fn endpoint(&self, chat_id: &str, id: &str) -> Result<(Harness, i64), Error> {
        let view = self
            .core
            .harness_read(
                &iso8601(self.now),
                &ReadHarness {
                    chat_id: chat_id.into(),
                    session_id: Some(id.into()),
                    harness_id: None,
                },
            )
            .map_err(|_| Error::Stale)?;
        let ([session], [env]) = (view.sessions.as_slice(), view.harnesses.as_slice()) else {
            return Err(Error::Stale);
        };
        if session.id != id
            || session.chat_id != chat_id
            || session.state != "bound"
            || session.harness_id != env.id
        {
            return Err(Error::Stale);
        }
        Ok((env.clone(), session.revision))
    }

    fn material(&self, choice: &Choice) -> Result<(i64, i64, String), Error> {
        let r = &choice.reference;
        let view = self
            .core
            .compose_materials_browse_materials(
                self.who,
                self.now,
                &BrowseMaterials {
                    source_id: r.source_id.clone(),
                    material_id: Some(r.material_id.clone()),
                    version_ids: Some(vec![r.version_id.clone()]),
                },
            )
            .map_err(|_| Error::Denied)?;
        let [item] = view.materials.as_slice() else {
            return Err(Error::Stale);
        };
        let [version] = item.versions.as_slice() else {
            return Err(Error::Stale);
        };
        if view.source.id != r.source_id
            || view.source.state != STATE_AVAILABLE
            || view.source.account_id != self.who.account_id()
            || item.material.id != r.material_id
            || item.material.source_id != r.source_id
            || item.material.version_id.as_ref() != Some(&r.version_id)
            || version.id != r.version_id
            || version.material_id != r.material_id
            || !view.missing.is_empty()
        {
            return Err(Error::Stale);
        }
        Ok((
            view.source.revision,
            item.material.revision,
            version.content_id.clone(),
        ))
    }

    fn excerpt(&self, choice: &Choice, content_id: &str) -> Result<String, Error> {
        let r = &choice.reference;
        let req = PreviewReference {
            reference_id: r.id.clone(),
            destination_id: Some(choice.target_session.clone()),
        };
        let result = self
            .core
            .compose_materials_preview_reference(self.who, self.now, &req)
            .map_err(|_| Error::Denied)?;
        let PreviewOutcome::Excerpt(item) = result else {
            return Err(Error::Stale);
        };
        if &item.reference.reference != r
            || r.state != STATE_SELECTED
            || item.destination_id != req.destination_id
            || item.version_id != r.version_id
            || item.content_id != content_id
            || (item.start, item.end) != (r.start, r.end)
        {
            return Err(Error::Stale);
        }
        item.text.filter(|t| !t.is_empty()).ok_or(Error::Stale)
    }
}
