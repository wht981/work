use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_director, emit_proposal, fingerprint,
    now_millis, Dedup,
};
use crate::coordination::store::{bots, directors, proposals};
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    clarify, db_err, expired, hidden, invalid, not_permitted, stale, store, ActorContext,
    CoordResult, CoordinationDomain, SetDirectorResult, BOT_ENABLED, PROP_OPEN, PROP_SELECTED,
    PROP_STALE,
};
use handoff::api::coordination::{CoordinationProposal, Director, SetDirector};
use rusqlite::{Connection, Transaction};

// Draft validation, selection and Run linking must agree on the same seat.
// Never infer it from the Bot alone: one Bot can serve several scopes.
pub(super) fn check_seat(
    db: &Connection,
    user: &str,
    scope: &str,
    bot: Option<&str>,
    revision: Option<i64>,
    now_ms: i64,
) -> CoordResult<()> {
    let revision =
        revision.ok_or_else(|| invalid("依赖 Director 的提议必须提供 directorRevision。"))?;
    check_nonnegative(revision, "directorRevision")?;
    let bot = bot.ok_or_else(|| invalid("携带 directorRevision 的提议必须同时指定 botId。"))?;
    let seat = directors::director(db, user, scope)
        .map_err(db_err)?
        .ok_or_else(|| clarify("指定服务对象与范围下不存在 Director 角色记录。"))?;
    if seat.dir.bot_id.as_deref() != Some(bot) {
        return Err(clarify(
            "directorRevision 对应的 Bot 与提议 botId 或服务对象不匹配。",
        ));
    }
    if seat.dir.revision != revision {
        return Err(stale("directorRevision 已失效，旧角色修订不可继续协调。"));
    }
    if !seat.expires_ms.is_some_and(|exp| now_ms < exp) {
        return Err(expired("Director 角色已超过截止时间。"));
    }
    Ok(())
}

impl CoordinationDomain<'_> {
    pub(super) fn role_snapshot_stale(
        &self,
        tx: &Connection,
        p: &CoordinationProposal,
        now_ms: i64,
    ) -> bool {
        if (p.director_revision.is_some() || p.origin_kind == "director")
            && check_seat(
                tx,
                &p.user_id,
                &p.scope_ref,
                p.bot_id.as_deref(),
                p.director_revision,
                now_ms,
            )
            .is_err()
        {
            return true;
        }
        if let Some(bot_id) = &p.bot_id {
            let ok = match bots::bot(tx, bot_id).map_err(db_err) {
                Ok(Some(b)) => {
                    b.bot.state == BOT_ENABLED && p.config_version == Some(b.bot.config_version)
                }
                _ => false,
            };
            if !ok {
                return true;
            }
        }
        self.director_content_stale(tx, p)
    }

    pub fn set_director(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SetDirector,
    ) -> CoordResult<SetDirectorResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        if req.user_id != actor.user_id {
            return Err(hidden());
        }
        check_id(&req.user_id, "userId")?;
        check_id(&req.scope_ref, "scopeRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        if self.facts.verified_user(&req.user_id).is_none()
            || !self.facts.can_write_scope(actor, &req.scope_ref)
        {
            return Err(hidden());
        }
        if req.bot_id.is_none() && req.expires_at.is_some() {
            return Err(invalid("退出 Director 必须同时清空 botId 与 expiresAt。"));
        }
        if req.bot_id.is_some() && req.expires_at.is_none() {
            return Err(invalid("任命 Director 必须提供有效截止时间 expiresAt。"));
        }
        if let Some(bid) = req.bot_id.as_deref() {
            check_id(bid, "botId")?;
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SetDirectorResult>(&tx, actor, "SetDirector", &req.request_id, &params)?
        {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        let current = directors::director(&tx, &req.user_id, &req.scope_ref).map_err(db_err)?;
        let old_rev = current.as_ref().map_or(0, |d| d.dir.revision);
        if old_rev != req.expected_revision {
            return Err(stale("Director expectedRevision 已过期。"));
        }
        if current.is_none() && req.bot_id.is_none() {
            let dir = Director {
                user_id: req.user_id.clone(),
                scope_ref: req.scope_ref.clone(),
                bot_id: None,
                revision: 0,
                expires_at: None,
            };
            let result = SetDirectorResult {
                director: dir,
                affected_proposals: vec![],
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "SetDirector",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }
        let expires_ms = match req.expires_at.as_deref() {
            Some(exp) => {
                let ms = parse_rfc3339_millis(exp)
                    .ok_or_else(|| invalid("Director expiresAt 必须是合法 RFC3339 时间戳。"))?;
                if now_ms >= ms {
                    return Err(expired("Director 任命截止时间必须晚于当前时间。"));
                }
                Some(ms)
            }
            None => None,
        };
        if let Some(bid) = req.bot_id.as_deref() {
            let bot = bots::bot(&tx, bid)
                .map_err(db_err)?
                .ok_or_else(|| not_permitted("Director 任命的 Bot 不存在或未启用。"))?;
            if bot.bot.state != BOT_ENABLED {
                return Err(not_permitted("只能任命已启用状态的 Bot 担任 Director。"));
            }
        }

        let same = current
            .as_ref()
            .is_some_and(|d| d.dir.bot_id == req.bot_id && d.dir.expires_at == req.expires_at);
        let mut affected = Vec::new();
        let dir = if same {
            current.as_ref().map(|d| d.dir.clone()).ok_or_else(hidden)?
        } else {
            let next_rev = old_rev + 1;
            let dir = Director {
                user_id: req.user_id.clone(),
                scope_ref: req.scope_ref.clone(),
                bot_id: req.bot_id.clone(),
                revision: next_rev,
                expires_at: req.expires_at.clone(),
            };
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            directors::director_upsert(
                &tx,
                &directors::DirRow {
                    dir: dir.clone(),
                    expires_ms,
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_director(&tx, &dir.user_id, &dir.scope_ref, dir.revision, now)?;

            for row in proposals::proposals_all(&tx).map_err(db_err)? {
                if !matches!(row.prop.state.as_str(), PROP_OPEN | PROP_SELECTED) {
                    continue;
                }
                if row.prop.user_id != req.user_id || row.prop.scope_ref != req.scope_ref {
                    continue;
                }
                let depends_on_role =
                    row.prop.director_revision.is_some() || row.prop.origin_kind == "director";
                if depends_on_role {
                    let next_p_rev = row.prop.revision + 1;
                    let seq2 = store::bump_seq(&tx).map_err(db_err)?;
                    proposals::proposal_update_state(
                        &tx,
                        &row.prop.id,
                        PROP_STALE,
                        next_p_rev,
                        now_ms,
                        seq2,
                        now,
                    )
                    .map_err(db_err)?;
                    emit_proposal(&tx, &row.prop.id, next_p_rev, PROP_STALE, now)?;
                    affected.push(row.prop.id);
                }
            }
            dir
        };

        let result = SetDirectorResult {
            director: dir,
            affected_proposals: affected,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SetDirector",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}

// Suspension and reactivation invalidate the old role snapshot without
// vacating the seat. Keep this in the Bot transition's transaction.
pub(super) fn invalidate_seats(
    tx: &Transaction<'_>,
    bot_id: &str,
    now: &str,
    now_ms: i64,
) -> CoordResult<()> {
    for mut seat in directors::directors_for_bot(tx, bot_id).map_err(db_err)? {
        seat.updated_seq = store::bump_seq(tx).map_err(db_err)?;
        seat.updated_ms = now_ms;
        seat.dir.revision += 1;
        directors::director_upsert(tx, &seat, now).map_err(db_err)?;
        emit_director(
            tx,
            &seat.dir.user_id,
            &seat.dir.scope_ref,
            seat.dir.revision,
            now,
        )?;
    }
    Ok(())
}
