//! Resolve only selected records through the original domains. No SQL,
//! native history load, subscriptions, or execution-capable port.
use super::{Approval, ContextReader, Endpoint, Exclusion, Scope, Selection, Stale};
use crate::chat::{iso8601, ChatHarnessPort, MaterialState, ReadChatResult};
use crate::compose::{ChatHarnessAdapter, MaterialsAccessAdapter};
use crate::materials::{AccessPort, AccessRequest, AccessVerdict, PreviewOutcome};
use handoff::api::chat::ReadChat;
use handoff::api::files::{PreviewReference, Reference};
use handoff::api::harness::ReadHarness;

impl<P, W> ContextReader<'_, P, W> {
    fn endpoint(&self, chat_id: &str, session_id: &str) -> Result<Endpoint, Stale> {
        let view = self
            .core
            .harness_read(
                &iso8601(self.now),
                &ReadHarness {
                    chat_id: chat_id.into(),
                    harness_id: None,
                    session_id: Some(session_id.into()),
                },
            )
            .map_err(|_| Stale)?;
        let ([session], [env]) = (view.sessions.as_slice(), view.harnesses.as_slice()) else {
            return Err(Stale);
        };
        if session.chat_id != chat_id
            || session.id != session_id
            || session.state != "bound"
            || session.harness_id != env.id
        {
            return Err(Stale);
        }
        Ok(Endpoint {
            session_id: session.id.clone(),
            revision: session.revision,
            harness_id: env.id.clone(),
            harness_revision: env.revision,
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
        })
    }

    pub(super) fn scope(&self, chat_id: &str, disclose_ref: Option<&str>) -> Result<Scope, Stale> {
        let who = self.principal;
        if !who.has("read")
            || who.grant_expires_at <= self.now
            || who.grant_revision < 1
            || [
                chat_id,
                who.actor_id(),
                who.user_id(),
                &who.archive,
                who.scope(),
                &who.purpose,
            ]
            .iter()
            .any(|id| id.trim().is_empty())
        {
            return Err(Stale);
        }
        let current = self.authority.current(who, chat_id).ok_or(Stale)?;
        let source = self.endpoint(chat_id, &current.source_session_id)?;
        let target = self.endpoint(chat_id, &current.target_session_id)?;
        if current.selection < 1
            || source.harness_id == target.harness_id
            || source.source_id != who.source_id()
            || source.account_id != who.account_id()
            || source.profile_id != who.profile_id()
        {
            return Err(Stale);
        }
        Ok(Scope {
            chat_id: chat_id.into(),
            source,
            target,
            selection: current.selection,
            actor: who.actor_id().into(),
            actor_kind: who.actor_kind.clone(),
            user: who.user_id().into(),
            archive: who.archive.clone(),
            scope_id: who.scope().into(),
            purpose: who.purpose.clone(),
            grant_revision: who.grant_revision,
            disclose_ref: disclose_ref
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned),
        })
    }

    pub(super) fn check(
        &self,
        scope: &Scope,
        item: &Selection,
    ) -> Result<(Approval, String), Exclusion> {
        let (excerpt, material_access) = match item {
            Selection::Message {
                id,
                revision,
                start,
                end,
            } => (self.message(scope, id, *revision, *start, *end)?, None),
            Selection::Material(reference) => {
                let text = self.material(scope, reference)?;
                (text, Some(self.material_access(scope, reference)?))
            }
        };
        if !self.principal.has("disclose") || scope.disclose_ref.is_none() {
            return Err(Exclusion::NotApproved);
        }
        // Local read permission (and the materials adapter's coarse fallback)
        // alone is never evidence of permission to share with this recipient.
        let disclosure = self
            .authority
            .approval_revision(scope, item, self.now)
            .filter(|revision| *revision > 0)
            .ok_or(Exclusion::NotApproved)?;
        Ok((
            Approval {
                disclosure,
                material_access,
            },
            excerpt,
        ))
    }

    fn message(
        &self,
        scope: &Scope,
        id: &str,
        revision: i64,
        start: i64,
        end: i64,
    ) -> Result<String, Exclusion> {
        if self
            .authority
            .message_session(&scope.chat_id, id, revision)
            .as_deref()
            != Some(&scope.source.session_id)
        {
            return Err(Exclusion::Unavailable);
        }
        let req = ReadChat {
            view: "detail".into(),
            chat_id: Some(scope.chat_id.clone()),
            message_id: Some(id.into()),
            checkpoint_id: None,
            cursor_id: None,
            limit: None,
            route_id: None,
            options_id: None,
            bot_id: None,
            bot_config_version: None,
            location_id: None,
        };
        let result = self
            .core
            .with_chat(self.principal, self.now, None, None, |chat| {
                chat.read_chat(&self.principal.chat_auth(), &req)
            });
        let Ok(ReadChatResult::Detail(detail)) = result else {
            return Err(Exclusion::Unavailable);
        };
        let message = detail.message;
        // detail looks up by message id, so check chat membership explicitly.
        if message.chat_id != scope.chat_id || message.id != id {
            return Err(Exclusion::Unavailable);
        }
        if message.revision != revision {
            return Err(Exclusion::VersionChanged);
        }
        let text = message.text.ok_or(Exclusion::Unavailable)?;
        selected_text(&text, start, end).ok_or(Exclusion::InvalidRange)
    }

    fn material(&self, scope: &Scope, reference: &Reference) -> Result<String, Exclusion> {
        let result = self.core.compose_materials_preview_reference(
            self.principal,
            self.now,
            &PreviewReference {
                reference_id: reference.id.clone(),
                destination_id: Some(scope.target.session_id.clone()),
            },
        );
        let excerpt = match result {
            Ok(PreviewOutcome::Stale(_)) => return Err(Exclusion::VersionChanged),
            Ok(PreviewOutcome::Excerpt(excerpt)) => excerpt,
            _ => return Err(Exclusion::Unavailable),
        };
        if &excerpt.reference.reference != reference || excerpt.version_id != reference.version_id {
            return Err(Exclusion::VersionChanged);
        }
        // A local preview can survive temporary source unavailability.
        // Recheck live source state even if a cached excerpt is readable.
        let adapter = ChatHarnessAdapter {
            db: &self.core.db,
            session: self.principal,
            now: self.now,
        };
        if adapter.material_version(&reference.material_id, &reference.version_id)
            != MaterialState::Available
        {
            return Err(Exclusion::Unavailable);
        }
        excerpt
            .text
            .filter(|text| !text.is_empty())
            .ok_or(Exclusion::Unavailable)
    }

    fn material_access(&self, scope: &Scope, reference: &Reference) -> Result<i64, Exclusion> {
        let access = MaterialsAccessAdapter::for_core(self.core, self.principal, self.now);
        let verdict = access.authorize(&AccessRequest {
            actor: scope.actor.clone(),
            action: "DiscloseReference".into(),
            permission: "disclose".into(),
            source_id: None,
            scope_id: None,
            object_id: Some(reference.id.clone()),
            destination_id: Some(scope.target.session_id.clone()),
            purpose_id: Some(scope.purpose.clone()),
        });
        match verdict {
            AccessVerdict::Granted {
                account_id,
                revision,
            } if account_id == self.principal.account_id() && revision > 0 => Ok(revision),
            _ => Err(Exclusion::NotApproved),
        }
    }
}

fn selected_text(text: &str, start: i64, end: i64) -> Option<String> {
    if start < 0 || end <= start {
        return None;
    }
    let len = (end - start) as usize;
    let units: Vec<_> = text.encode_utf16().skip(start as usize).take(len).collect();
    if units.len() != len {
        return None;
    }
    // Reject a split surrogate pair rather than replacing a code point.
    String::from_utf16(&units).ok()
}
