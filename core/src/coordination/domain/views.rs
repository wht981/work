use super::{check_id, now_millis};
use crate::coordination::store::{bots, journal};
use crate::coordination::{
    db_err, hidden, init, invalid, stale, store, target_missing, ActorContext, CoordResult,
    CoordinationDomain, ImpactView, ReadCoordinationResult, BOT_DELETED,
};
use handoff::api::coordination::{Bot, ReadCoordination};
use rusqlite::Connection;

mod catalog;
mod participants;
mod proposals;

type Position = (i64, String);
struct Page<'a> {
    db: &'a Connection,
    actor: &'a ActorContext,
    req: &'a ReadCoordination,
    now_ms: i64,
    watermark: i64,
    last: Option<&'a Position>,
}

fn paginate_items<T>(
    mut rows: Vec<(i64, String, T)>,
    last: Option<&(i64, String)>,
    page_size: usize,
) -> (Vec<T>, Option<(i64, String)>) {
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let filtered: Vec<(i64, String, T)> = rows
        .into_iter()
        .filter(|(ms, key, _)| {
            last.is_none_or(|(lms, lkey)| (ms, key.as_str()) > (lms, lkey.as_str()))
        })
        .collect();
    let more = filtered.len() > page_size;
    let taken: Vec<(i64, String, T)> = filtered.into_iter().take(page_size).collect();
    let next_pos = if more {
        taken.last().map(|(ms, key, _)| (*ms, key.clone()))
    } else {
        None
    };
    (taken.into_iter().map(|(_, _, t)| t).collect(), next_pos)
}

impl CoordinationDomain<'_> {
    pub fn read_coordination(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReadCoordination,
    ) -> CoordResult<ReadCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        check_id(&req.scope_ref, "scopeRef")?;
        if !self.facts.can_read_scope(actor, &req.scope_ref) {
            return Err(hidden());
        }
        if let Some(t) = req.target_ref.as_deref() {
            check_id(t, "targetRef")?;
        }
        const VIEWS: [&str; 7] = [
            "participants",
            "config",
            "memory",
            "impact",
            "director",
            "proposals",
            "invitations",
        ];
        if !VIEWS.contains(&req.view.as_str()) {
            return Err(invalid(format!("未知 ReadCoordination view {}", req.view)));
        }

        init(db).map_err(db_err)?;
        let cursor = match req.page_ref.as_deref() {
            Some(token) => {
                let c = journal::cursor_get(db, token)
                    .map_err(db_err)?
                    .ok_or_else(|| stale("分页游标不存在或已被替换，请从头重读。"))?;
                if c.view != req.view
                    || c.scope_ref != req.scope_ref
                    || c.target_ref != req.target_ref
                {
                    return Err(stale("分页游标与当前视图条件不匹配，请从头重读。"));
                }
                if now_ms >= c.expires_ms {
                    return Err(stale("分页游标已过期，请从头重读。"));
                }
                Some(c)
            }
            None => None,
        };

        let snapshot_seq = store::current_seq(db).map_err(db_err)?;
        let watermark = cursor.as_ref().map_or(snapshot_seq, |c| c.watermark_seq);
        let last_pos = cursor.as_ref().map(|c| (c.last_ms, c.last_key.clone()));
        let mut out = ReadCoordinationResult {
            view: req.view.clone(),
            scope_ref: req.scope_ref.clone(),
            as_of: now.to_string(),
            snapshot_seq,
            users: vec![],
            teams: vec![],
            participations: vec![],
            bots: vec![],
            configs: vec![],
            memories: vec![],
            directors: vec![],
            proposals: vec![],
            steps: vec![],
            invitations: vec![],
            impact: None,
            notices: vec![],
            sources: vec![],
            gaps: vec![],
            allowed: vec!["ReadCoordination".to_string()],
            next_page_ref: None,
        };

        let page = Page {
            db,
            actor,
            req,
            now_ms,
            watermark,
            last: last_pos.as_ref(),
        };
        let next_key_pos = match req.view.as_str() {
            "participants" => self.participants(&page, &mut out)?,
            "config" => self.configs(&page, &mut out)?,
            "memory" => self.memories(&page, &mut out)?,
            "proposals" => self.proposals(&page, &mut out)?,
            "invitations" => self.invitations(&page, &mut out)?,
            "director" => self.directors(&page, &mut out)?,
            "impact" => {
                let target = req
                    .target_ref
                    .as_deref()
                    .ok_or_else(|| target_missing("impact 视图需要 targetRef 指定 Bot 或容器。"))?;
                if bots::bot(db, target).map_err(db_err)?.is_some() {
                    let view = self.preview_bot_impact(db, actor, now, target)?;
                    if view.bot_revision < 0 || view.bot_id.is_empty() {
                        return Err(invalid("影响预览异常。"));
                    }
                    out.impact = Some(ImpactView::Bot(view));
                } else if let Some((ck, cid)) = target.split_once(':') {
                    let view = self.preview_container_cleanup(db, actor, now, ck, cid)?;
                    out.impact = Some(ImpactView::Container(view));
                } else {
                    return Err(hidden());
                }

                None
            }
            _ => unreachable!(),
        };
        if let Some((last_ms, last_key)) = next_key_pos {
            let tx = self.begin_tx(db)?;
            journal::cursor_prune_expired(&tx, now_ms).map_err(db_err)?;
            let token = journal::cursor_insert(
                &tx,
                &journal::CursorRow {
                    view: req.view.clone(),
                    scope_ref: req.scope_ref.clone(),
                    target_ref: req.target_ref.clone(),
                    watermark_seq: watermark,
                    last_ms,
                    last_key,
                    expires_ms: now_ms + self.page_ttl_ms,
                },
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            out.next_page_ref = Some(token);
        }
        out.allowed = self.compute_allowed(db, actor, req, &out.bots)?;
        Ok(out)
    }

    fn compute_allowed(
        &self,
        db: &Connection,
        actor: &ActorContext,
        req: &ReadCoordination,
        visible_bots: &[Bot],
    ) -> CoordResult<Vec<String>> {
        let mut allowed = vec!["ReadCoordination".to_string()];
        if !actor.has("write") {
            return Ok(allowed);
        }
        let write_scope = self.facts.can_write_scope(actor, &req.scope_ref);
        let human =
            actor.actor_kind == "user" && self.facts.verified_user(&actor.user_id).is_some();
        let push = |list: &mut Vec<String>, item: &str| {
            if !list.iter().any(|x| x == item) {
                list.push(item.to_string());
            }
        };
        match req.view.as_str() {
            "config" => {
                if self.facts.can_create_bot(actor) {
                    push(&mut allowed, "SaveBot");
                }
                let any_manageable = if let Some(t) = req.target_ref.as_deref() {
                    bots::bot(db, t)
                        .map_err(db_err)?
                        .is_some_and(|b| self.facts.can_manage_bot(actor, &b.bot.owner_id))
                } else {
                    visible_bots
                        .iter()
                        .any(|b| self.facts.can_manage_bot(actor, &b.owner_id))
                };
                if any_manageable {
                    push(&mut allowed, "ChangeBotState");
                }
            }
            "participants" => {
                push(&mut allowed, "SaveTeam");
                if write_scope {
                    push(&mut allowed, "SetParticipation");
                }
            }
            "memory" => {
                let can_write_any = if let Some(t) = req.target_ref.as_deref() {
                    bots::bot(db, t).map_err(db_err)?.is_some_and(|b| {
                        self.facts
                            .can_write_memory(actor, &b.bot.id, &b.bot.owner_id)
                    })
                } else {
                    bots::bots_all(db).map_err(db_err)?.into_iter().any(|b| {
                        b.bot.state != BOT_DELETED
                            && self
                                .facts
                                .can_write_memory(actor, &b.bot.id, &b.bot.owner_id)
                    })
                };
                if can_write_any {
                    push(&mut allowed, "ChangeBotMemory");
                }
            }
            "director" => {
                if human && write_scope {
                    push(&mut allowed, "SetDirector");
                }
            }
            "proposals" => {
                if write_scope {
                    push(&mut allowed, "ProposeCoordination");
                }
                if human {
                    push(&mut allowed, "SelectCoordination");
                    push(&mut allowed, "SetInvitation");
                }
            }
            "impact" => {
                if let Some(t) = req.target_ref.as_deref() {
                    if bots::bot(db, t)
                        .map_err(db_err)?
                        .is_some_and(|b| self.facts.can_manage_bot(actor, &b.bot.owner_id))
                    {
                        push(&mut allowed, "ChangeBotState");
                    }
                }
            }
            "invitations" => {
                if human {
                    push(&mut allowed, "SetInvitation");
                }
            }
            _ => {}
        }
        Ok(allowed)
    }
}
