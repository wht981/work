//! SubmitGit 在同一事务内复核、去重并登记尝试，提交后才派发。
use super::super::access::{require_repository_active, require_repository_owner, AccessTarget};
use super::super::events::emit_event;
use super::super::git_read::{fetch_branch, fetch_repository, fetch_worktree};
use super::super::requests::{
    decode_result, encode_result, frozen_value, load_request, peek_request_actor,
    request_identity_check,
};
use super::super::{begin, check_id, check_revision, db_err};
use super::{
    create, dedup_strings, deletion_risks, find_branch, removal_risks, worktree_dir_exists,
};
use crate::materials::{
    conflict, stale, store, ApprovalVerdict, Failure, GitRunPort, MaterialsDomain, PortResult,
    RunReply, SubmitOutcome,
};
use handoff::api::files::{GitPlan, SubmitGit};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

impl MaterialsDomain<'_> {
    pub fn submit_git(&self, req: &SubmitGit, run: &dyn GitRunPort) -> PortResult<SubmitOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let plan_id = check_id(&req.plan_id, "planId")?;
        let approval_id = check_id(&req.approval_id, "approvalId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = self.authorize(
            "SubmitGit",
            "execute",
            AccessTarget {
                object_id: Some(&plan_id),
                purpose_id: Some(&approval_id),
                ..Default::default()
            },
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SubmitGit",
            &frozen,
        )?;
        let plan =
            fetch_plan(&tx, &plan_id)?.ok_or_else(|| Failure::Missing("冻结计划不存在".into()))?;
        let repo = fetch_repository(&tx, &plan.repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(&tx, &repo.id, &self.actor, &account_id)?;
        require_repository_active(&tx, &repo.id)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SubmitGit",
            &frozen,
        )? {
            if json.is_empty() {
                let run_id: Option<String> = tx
                    .query_row(
                        "SELECT run_id FROM files_runs
                         WHERE request_id=?1 AND actor=?2 AND account_id=?3 LIMIT 1",
                        params![request_id, self.actor, account_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?
                    .flatten();
                return Ok(SubmitOutcome::Unknown { run_id });
            }
            return decode_result(&json);
        }
        if plan.revision != req.expected_revision {
            return stale("计划修订已变化，请重新预览");
        }
        let now = store::now_epoch();
        if store::rfc3339(now) >= plan.expires_at {
            return Err(Failure::Expired);
        }
        let blockers = self.submit_blockers(&tx, &plan)?;
        if !blockers.is_empty() {
            return Ok(SubmitOutcome::Blocked { reasons: blockers });
        }
        // B4：同计划或同批准的已登记尝试（含已派发/未知）一律拒绝换号重发。
        let plan_used: i64 = tx
            .query_row(
                "SELECT count(*) FROM files_runs WHERE plan_id=?1",
                [&plan.id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        let approval_used: i64 = tx
            .query_row(
                "SELECT count(*) FROM files_runs WHERE approval_id=?1",
                [&approval_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if plan_used > 0 || approval_used > 0 {
            return Err(Failure::Conflict(
                "该计划或批准已登记执行尝试，换号不能绕过".into(),
            ));
        }
        if plan.operation == "create" {
            create::require_free_slot(&tx, &plan)?;
        }
        match run.authorize(&self.actor, &plan, &approval_id) {
            ApprovalVerdict::Approved => {}
            ApprovalVerdict::NeedsApproval => return Ok(SubmitOutcome::NeedsApproval),
            ApprovalVerdict::Denied => return Err(Failure::Denied),
            ApprovalVerdict::Expired => return Err(Failure::Expired),
        }
        if plan.operation == "create" {
            let approved_slot = run.approved_create_slot(&self.actor, &plan, &approval_id)?;
            let (live, slot) = run.prepare_create(&self.actor, &plan, &approval_id, &request_id)?;
            create::verify_create(&tx, &repo, &plan, &approved_slot, &live, &slot)?;
            let current = self.authorize(
                "SubmitGit",
                "execute",
                AccessTarget {
                    object_id: Some(&plan.id),
                    scope_id: Some(&plan.scope_id),
                    purpose_id: Some(&approval_id),
                    ..Default::default()
                },
            )?;
            if current != account_id {
                return Err(Failure::Denied);
            }
            if store::rfc3339(store::now_epoch()) >= plan.expires_at {
                return Err(Failure::Expired);
            }
        }
        // 持久登记在途尝试与请求号后才派发一次。
        let attempt_id = store::next_id(&tx, "attempt").map_err(db_err)?;
        let now_text = store::rfc3339(now);
        tx.execute(
            "INSERT INTO files_runs(id,plan_id,approval_id,request_id,actor,account_id,
                run_id,state,receipt,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,NULL,'pending',NULL,?7)",
            params![
                attempt_id,
                plan.id,
                approval_id,
                request_id,
                self.actor,
                account_id,
                now_text
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'SubmitGit',?4,'')",
            params![request_id, self.actor, account_id, frozen.to_string()],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;

        let reply = run.submit(&self.actor, &plan, &approval_id, &request_id);
        let outcome: PortResult<SubmitOutcome> = match reply {
            Ok(RunReply::Dispatched { run_id, receipt }) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET run_id=?1,state='dispatched',receipt=?2 WHERE id=?3",
                    params![run_id, receipt, attempt_id],
                )
                .map_err(db_err)?;
                let outcome = SubmitOutcome::Dispatched {
                    run_id: run_id.clone(),
                    receipt: receipt.clone(),
                    plan_id: plan.id.clone(),
                };
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                let mut payload = json!({
                    "repositoryId": plan.repository_id,
                    "revision": plan.repository_revision,
                    "at": store::rfc3339(store::now_epoch()),
                });
                if let Some(worktree_id) = &plan.worktree_id {
                    payload["worktreeId"] = json!(worktree_id);
                }
                payload["runId"] = json!(run_id);
                emit_event(
                    &tx,
                    "GitObserved",
                    &plan.repository_id,
                    plan.repository_revision,
                    payload,
                )?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Ok(RunReply::NeedsApproval) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                    [&attempt_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM files_requests WHERE request_id=?1",
                    [&request_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(SubmitOutcome::NeedsApproval)
            }
            Ok(RunReply::Rejected(reason)) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                    [&attempt_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM files_requests WHERE request_id=?1",
                    [&request_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Err(Failure::Invalid(format!("执行域拒绝：{reason}")))
            }
            Ok(RunReply::Unknown { run_id }) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET run_id=?1,state='unknown' WHERE id=?2",
                    params![run_id, attempt_id],
                )
                .map_err(db_err)?;
                let outcome = SubmitOutcome::Unknown {
                    run_id: run_id.clone(),
                };
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Err(e) => match e {
                Failure::Denied | Failure::Expired | Failure::Invalid(_) => {
                    let tx = begin(self.db)?;
                    tx.execute(
                        "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                        [&attempt_id],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "DELETE FROM files_requests WHERE request_id=?1",
                        [&request_id],
                    )
                    .map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                    Err(e)
                }
                _ => {
                    let tx = begin(self.db)?;
                    tx.execute(
                        "UPDATE files_runs SET state='unknown' WHERE id=?1",
                        [&attempt_id],
                    )
                    .map_err(db_err)?;
                    let outcome = SubmitOutcome::Unknown { run_id: None };
                    tx.execute(
                        "UPDATE files_requests SET result=?1
                         WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                        params![
                            encode_result(&Ok(outcome.clone())),
                            request_id,
                            self.actor,
                            account_id
                        ],
                    )
                    .map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                    Ok(outcome)
                }
            },
        };
        outcome
    }

    fn submit_blockers(&self, db: &Connection, plan: &GitPlan) -> PortResult<Vec<String>> {
        let repo = fetch_repository(db, &plan.repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        if repo.revision != plan.repository_revision {
            return stale("仓库已变化，请重新预览");
        }
        if !plan.risks.is_empty() {
            return Ok(plan.risks.clone());
        }
        let mut reasons: Vec<String> = Vec::new();
        match plan.operation.as_str() {
            "remove" => {
                let wt = fetch_worktree(db, &plan.target_id)?;
                let Some(wt) = wt else {
                    return Ok(vec!["target_missing".into()]);
                };
                if wt.worktree.repository_id != plan.repository_id {
                    return Ok(vec!["target_mismatch".into()]);
                }
                if plan.worktree_revision != Some(wt.worktree.revision) {
                    return stale("工作树已变化，请重新预览");
                }
                removal_risks(&wt.worktree, &mut reasons);
                reasons.extend(wt.worktree.risks.clone());
                reasons.extend(wt.unknown.clone());
            }
            "create" => {
                create::check_intent(
                    &plan.target_id,
                    plan.branch_id.as_deref().unwrap_or_default(),
                    plan.remote_id.as_deref(),
                )?;
                if worktree_dir_exists(db, &plan.repository_id, &plan.target_id)? {
                    reasons.push("occupied_path".into());
                }
                if let Some(bid) = &plan.branch_id {
                    if find_branch(db, &plan.repository_id, bid)?.is_some() {
                        reasons.push("occupied_branch".into());
                    }
                }
            }
            "deleteBranch" => {
                let Some(bid) = &plan.branch_id else {
                    reasons.push("branch_missing".into());
                    return Ok(reasons);
                };
                let Some(branch) = fetch_branch(db, bid)? else {
                    reasons.push("branch_missing".into());
                    return Ok(reasons);
                };
                if branch.repository_id != plan.repository_id {
                    reasons.push("branch_missing".into());
                }
                deletion_risks(db, &branch.id, &mut reasons)?;
            }
            "switch" | "commit" | "pull" | "push" => {
                if let Some(wid) = &plan.worktree_id {
                    let Some(wt) = fetch_worktree(db, wid)? else {
                        reasons.push("target_missing".into());
                        return Ok(reasons);
                    };
                    if wt.worktree.repository_id != plan.repository_id {
                        reasons.push("target_mismatch".into());
                    }
                    if plan.worktree_revision != Some(wt.worktree.revision) {
                        return stale("工作树已变化，请重新预览");
                    }
                    reasons.extend(wt.worktree.risks.clone());
                    reasons.extend(wt.unknown.clone());
                }
            }
            "fetch" => {}
            _ => return Err(Failure::Invalid("未知 Git 操作意图".into())),
        }
        dedup_strings(&mut reasons);
        Ok(reasons)
    }
}

fn fetch_plan(db: &Connection, id: &str) -> PortResult<Option<GitPlan>> {
    db.query_row(
        "SELECT id,revision,operation,repository_id,repository_revision,target_id,scope_id,
                worktree_id,worktree_revision,branch_id,base_id,remote_id,risks,expires_at
         FROM files_plans WHERE id=?1",
        [id],
        |r| {
            let risks: String = r.get(12)?;
            Ok(GitPlan {
                id: r.get(0)?,
                revision: r.get(1)?,
                operation: r.get(2)?,
                repository_id: r.get(3)?,
                repository_revision: r.get(4)?,
                target_id: r.get(5)?,
                scope_id: r.get(6)?,
                worktree_id: r.get(7)?,
                worktree_revision: r.get(8)?,
                branch_id: r.get(9)?,
                base_id: r.get(10)?,
                remote_id: r.get(11)?,
                risks: serde_json::from_str(&risks)
                    .unwrap_or_else(|_| vec!["unknown_risks".into()]),
                expires_at: r.get(13)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}
