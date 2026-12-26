use super::participation::{part_key_ref, remove_member};
use super::{check_id, fingerprint, now_millis};
use crate::coordination::store::{members, previews};
use crate::coordination::time::iso8601_millis;
use crate::coordination::{
    clarify, db_err, hidden, stale, store, ActorContext, ContainerImpactView, CoordResult,
    CoordinationDomain,
};
use rusqlite::Connection;

impl CoordinationDomain<'_> {
    pub fn preview_container_cleanup(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        container_kind: &str,
        container_id: &str,
    ) -> CoordResult<ContainerImpactView> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        check_id(container_kind, "containerKind")?;
        check_id(container_id, "containerId")?;
        let parts = members::participations_for_container(db, container_kind, container_id)
            .map_err(db_err)?;
        for p in &parts {
            if !self.facts.can_manage_participation(
                actor,
                &p.part.subject_kind,
                &p.part.subject_id,
                container_kind,
                container_id,
            ) {
                return Err(hidden());
            }
        }
        let mut active: Vec<String> = parts
            .into_iter()
            .filter(|p| p.part.present)
            .map(|p| {
                part_key_ref(
                    &p.part.subject_kind,
                    &p.part.subject_id,
                    &p.part.container_kind,
                    &p.part.container_id,
                )
            })
            .collect();
        active.sort();
        let fp = fingerprint(&(container_kind, container_id, &active))?;
        let expires_at = iso8601_millis(now_ms + self.impact_ttl_ms);
        let tx = self.begin_tx(db)?;
        let impact_ref = store::next_id(&tx, "imp").map_err(db_err)?;
        previews::impact_insert(
            &tx,
            &previews::ImpactPreviewRow {
                impact_ref: impact_ref.clone(),
                kind: "container".to_string(),
                bot_id: None,
                container_kind: Some(container_kind.to_string()),
                container_id: Some(container_id.to_string()),
                revision: 0,
                fingerprint: fp,
                expires_at: expires_at.clone(),
                expires_ms: now_ms + self.impact_ttl_ms,
            },
            now,
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ContainerImpactView {
            impact_ref,
            container_kind: container_kind.to_string(),
            container_id: container_id.to_string(),
            active_participations: active,
            expires_at,
        })
    }

    pub fn cleanup_deleted_container(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        container_kind: &str,
        container_id: &str,
        impact_ref: &str,
    ) -> CoordResult<usize> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(impact_ref, "impactRef")?;
        let container_gone = match container_kind {
            "Team" => members::team(db, container_id).map_err(db_err)?.is_none(),
            "Chat" | "Project" => self
                .facts
                .container_fact(container_kind, container_id)
                .map_or(true, |f| f.deleted),
            _ => false,
        };
        if !container_gone {
            return Err(clarify("容器尚未删除，不能执行删除清理。"));
        }
        let tx = self.begin_tx(db)?;
        let preview = previews::impact_get(&tx, impact_ref)
            .map_err(db_err)?
            .filter(|p| {
                p.kind == "container"
                    && p.container_kind.as_deref() == Some(container_kind)
                    && p.container_id.as_deref() == Some(container_id)
            })
            .ok_or_else(|| clarify("容器清理 impactRef 不匹配。"))?;
        if now_ms >= preview.expires_ms {
            return Err(stale("容器清理预览已过期，请重新预览。"));
        }
        let rows = members::participations_for_container(&tx, container_kind, container_id)
            .map_err(db_err)?;
        let mut current_active: Vec<String> = rows
            .iter()
            .filter(|p| p.part.present)
            .map(|p| {
                part_key_ref(
                    &p.part.subject_kind,
                    &p.part.subject_id,
                    &p.part.container_kind,
                    &p.part.container_id,
                )
            })
            .collect();
        current_active.sort();
        if fingerprint(&(container_kind, container_id, &current_active))? != preview.fingerprint {
            return Err(stale("参与关系在预览后已变化，请重新预览。"));
        }
        let mut cleaned = 0usize;
        for row in rows {
            if !row.part.present {
                continue;
            }
            if !self.facts.can_manage_participation(
                actor,
                &row.part.subject_kind,
                &row.part.subject_id,
                container_kind,
                container_id,
            ) {
                return Err(hidden());
            }

            remove_member(&tx, row.part, now, now_ms)?;
            cleaned += 1;
        }
        tx.commit().map_err(db_err)?;
        Ok(cleaned)
    }
}
