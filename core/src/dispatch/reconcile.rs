use super::access::{
    begin, db_err, hidden, invalid, parse_now, request_mismatch, require_perm, stale, unavailable,
    uncertain, withdrawn,
};
use super::events::stream_current;
use super::read_grant::authorize_lookup;
use super::receipt::apply_observation;
use super::request::{
    check_request, fingerprint, insert_request, ok_outcome, pending_reconcile, replay_id, Dedup,
};
use super::runs::run_to_public;
use super::{store, DispatchCaller, ReconcilePort, ReconcileRequest, ReconcileView, RUN_UNKNOWN};
use handoff::api::execution::{ReconcileRun, Run};
use handoff::api::ApiError;
use rusqlite::Transaction;

type TaskReadCheck<'a> = dyn Fn(&Transaction<'_>, &Run) -> Result<i64, ApiError> + 'a;

impl<P, W> crate::Core<P, W> {
    /// ReconcileRun (query/external_read). One registered Q can cause at most
    /// one external lookup; revoked/expired/no-path/ownership failures zero it.
    pub fn execution_reconcile_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
    ) -> Result<ReconcileView, ApiError> {
        self.reconcile_run(caller, now, req, port, None)
    }

    /// Coordination owns the binding and pause rules. It checks both in
    /// each transaction and returns the live task revision, so even a pause
    /// followed by a resume cannot revive an in-flight observation.
    pub(crate) fn reconcile_checked_task(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
        check: &TaskReadCheck<'_>,
    ) -> Result<ReconcileView, ApiError> {
        self.reconcile_run(caller, now, req, port, Some(check))
    }

    fn reconcile_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
        task: Option<&TaskReadCheck<'_>>,
    ) -> Result<ReconcileView, ApiError> {
        let now_ms = parse_now(now)?;
        let (lookup, read_id, revision) =
            match register_query(&self.db, caller, now_ms, req, port, task)? {
                Query::Local(view) => return Ok(view),
                Query::Registered(request, read_id, revision) => (request, read_id, revision),
            };
        let observation = port.lookup(&lookup);

        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        // Lookup runs outside the transaction. Close Q even on revocation:
        // a new grant permits a fresh Q, never the old in-flight reply.
        store::request_finish(&tx, &req.request_id, &ok_outcome("run", &lookup.run_id))
            .map_err(db_err)?;
        let current = store::run(&tx, &lookup.run_id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        let original = store::read_grant(&tx, &read_id).map_err(db_err)?;
        let authority = if original.is_some_and(|grant| !grant.revoked) {
            authorize_query(&tx, caller, &current, now_ms, task).and_then(|live| {
                if live != revision {
                    return Err(stale("核对期间任务修订已变化，丢弃在途结果。"));
                }
                Ok(())
            })
        } else {
            Err(withdrawn("本次核对读权已撤回，丢弃在途结果。"))
        };
        if let Err(err) = authority {
            tx.commit().map_err(db_err)?;
            return Err(err);
        }
        // The directed lookup belongs to one revision and one live stream.
        // Consume Q even if a concurrent receipt or replacement won the race.
        if current.revision != req.expected_revision
            || !stream_current(&tx, &current)?
            || store::target_version(&tx, &lookup.target_id)
                .map_err(db_err)?
                .as_deref()
                != Some(lookup.target_version.as_str())
        {
            tx.commit().map_err(db_err)?;
            return Ok(ReconcileView {
                run: run_to_public(&current),
                queried: true,
                replayed: false,
                reason: Some("核对期间尝试、目标版本或服务代次已变化，忽略在途结果。".into()),
            });
        }
        let updated = match observation {
            Some(obs) if obs.matches_run_id(&lookup.run_id) => {
                apply_observation(&tx, now, &obs)?.run
            }
            _ => None,
        };
        tx.commit().map_err(db_err)?;
        Ok(ReconcileView {
            run: updated.unwrap_or_else(|| run_to_public(&current)),
            queried: true,
            replayed: false,
            reason: None,
        })
    }
}

enum Query {
    Local(ReconcileView),
    Registered(ReconcileRequest, String, Option<i64>),
}

fn authorize_query(
    tx: &Transaction<'_>,
    caller: &DispatchCaller,
    run: &store::RunRow,
    now_ms: i64,
    task: Option<&TaskReadCheck<'_>>,
) -> Result<Option<i64>, ApiError> {
    authorize_lookup(tx, caller, run, now_ms)?;
    match (run.action.as_str(), task) {
        ("task.execute", Some(check)) => check(tx, &run_to_public(run)).map(Some),
        ("task.execute", None) | (_, Some(_)) => Err(hidden()),
        (_, None) => Ok(None),
    }
}

/// A lookup can escape only after its pending request has committed.
fn register_query(
    db: &rusqlite::Connection,
    caller: &DispatchCaller,
    now_ms: i64,
    req: &ReconcileRun,
    port: &dyn ReconcilePort,
    task: Option<&TaskReadCheck<'_>>,
) -> Result<Query, ApiError> {
    require_perm(caller, "read")?;
    require_perm(caller, "external_read")?;
    if req.request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    let tx = begin(db)?;
    store::ensure(&tx).map_err(db_err)?;
    let run = store::run(&tx, &req.run_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;

    let revision = authorize_query(&tx, caller, &run, now_ms, task)?;
    let params = fingerprint(&serde_json::json!({
        "runId": req.run_id,
        "expectedRevision": req.expected_revision,
    }))?;
    match check_request(&tx, &req.request_id, "ReconcileRun", caller, &params)? {
        Dedup::Pending => return Err(uncertain("上次同标识核对中断，结果未知，禁止重复外调。")),
        Dedup::Replay(outcome) => {
            if replay_id(&outcome)? != run.id {
                return Err(request_mismatch());
            }
            tx.commit().map_err(db_err)?;
            return Ok(Query::Local(ReconcileView {
                run: run_to_public(&run),
                queried: false,
                replayed: true,
                reason: Some("重复核对标识只重读本地结果。".to_string()),
            }));
        }
        Dedup::None => {}
    }

    if !needs_lookup(&run, req.expected_revision)? {
        insert_request(
            &tx,
            &req.request_id,
            "ReconcileRun",
            caller,
            &params,
            &ok_outcome("run", &run.id),
        )?;
        tx.commit().map_err(db_err)?;
        return Ok(Query::Local(ReconcileView {
            run: run_to_public(&run),
            queried: false,
            replayed: false,
            reason: Some("已受理或终态不再核对受理。".to_string()),
        }));
    }

    let lookup = original_attempt(&tx, &run)?;
    if !port.supports_reconcile(&lookup) {
        tx.commit().map_err(db_err)?;
        return Ok(Query::Local(ReconcileView {
            run: run_to_public(&run),
            queried: false,
            replayed: false,
            reason: Some("适配器不能证明无副作用核对路径，零查询。".to_string()),
        }));
    }
    let read_id = store::read_grant_effective(
        &tx,
        &run.source_id,
        &run.account_id,
        &run.profile_id,
        now_ms,
    )
    .map_err(db_err)?
    .ok_or_else(hidden)?
    .id;
    insert_request(
        &tx,
        &req.request_id,
        "ReconcileRun",
        caller,
        &params,
        "pending",
    )?;
    tx.commit().map_err(db_err)?;

    Ok(Query::Registered(lookup, read_id, revision))
}

fn needs_lookup(run: &store::RunRow, expected_revision: i64) -> Result<bool, ApiError> {
    if expected_revision != run.revision {
        return Err(stale("预期修订与当前尝试修订不符，零查询。"));
    }
    // Accepted or terminal attempts are never queried again.
    Ok(run.state == RUN_UNKNOWN)
}

/// Reconstruct only the original route, subject and frozen content.
fn original_attempt(
    tx: &Transaction<'_>,
    run: &store::RunRow,
) -> Result<ReconcileRequest, ApiError> {
    let scope = store::scope(tx, &run.scope_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    let current = store::target_version(tx, &scope.target_id).map_err(db_err)?;
    if current.as_deref() != Some(scope.target_version.as_str()) {
        return Err(stale("冻结目标版本已变化，零查询。"));
    }
    if !stream_current(tx, run)? {
        return Err(stale("连接或实例代次已变化，零查询。"));
    }
    if pending_reconcile(tx, "ReconcileRun", "runId", &run.id)? {
        return Err(uncertain("该尝试已有核对在途，合并或拒绝重复查询。"));
    }
    let lookup = ReconcileRequest {
        run_id: run.id.clone(),
        scope_id: scope.id.clone(),
        grant_id: run.grant_id.clone(),
        source_id: run.source_id.clone(),
        account_id: run.account_id.clone(),
        profile_id: run.profile_id.clone(),
        route_ref: run.route_ref.clone(),
        generation: run.generation,
        target_id: scope.target_id.clone(),
        target_version: scope.target_version.clone(),
        content_ref: scope.content_ref.clone(),
        origin_id: scope.origin_id.clone(),
    };
    Ok(lookup)
}

#[cfg(test)]
mod task_tests {
    use super::*;
    use crate::dispatch::{ReceiptObservation, ReturnProof, ReturnReconcileRequest};
    use crate::Core;
    use handoff::api::{code, execution::ExecutionScope};
    use std::cell::Cell;

    const NOW: &str = "2026-12-25T00:00:00Z";
    const EXP: &str = "2026-12-26T00:00:00Z";

    // Start from a persisted unknown attempt. Only dispatch records are
    // needed here; the task owner supplies its verdict in the callback.
    fn attempt(action: &str) -> (Core, DispatchCaller, ReconcileRun) {
        let core = Core::memory().unwrap();
        let who = DispatchCaller::new(
            "src",
            "actor",
            "acct",
            "prof",
            &["read", "write", "external_read"],
        );
        let scope = ExecutionScope {
            id: "scope".into(),
            revision: 1,
            actor_id: who.actor_id.clone(),
            origin_id: "origin".into(),
            action: action.into(),
            account_id: who.account_id.clone(),
            profile_id: who.profile_id.clone(),
            target_id: "target".into(),
            target_version: "v1".into(),
            content_ref: "body".into(),
            route_ref: "route".into(),
            capability_revision: 1,
            limits_ref: "limit".into(),
            expires_at: EXP.into(),
        };
        core.execution_set_target_version(&scope.target_id, &scope.target_version)
            .unwrap();
        core.execution_freeze_scope(&who, &scope, 1).unwrap();
        core.execution_register_read_grant("read", "src", "acct", "prof", EXP)
            .unwrap();
        store::grant_insert(
            &core.db,
            &store::GrantRow {
                id: "grant".into(),
                revision: 2,
                scope_id: scope.id.clone(),
                scope_revision: 1,
                authority_id: who.actor_id.clone(),
                permission: "execute".into(),
                expires_at: EXP.into(),
                expires_at_ms: parse_now(EXP).unwrap(),
                revoked: false,
                spent_by: Some("run".into()),
            },
        )
        .unwrap();
        store::run_insert(
            &core.db,
            &store::RunRow {
                id: "run".into(),
                request_id: "submit".into(),
                revision: 1,
                state: RUN_UNKNOWN.into(),
                actor_id: scope.actor_id,
                scope_id: scope.id,
                grant_id: "grant".into(),
                target_version: scope.target_version,
                origin_id: scope.origin_id,
                message_id: None,
                chat_id: None,
                session_id: None,
                harness_id: None,
                bot_id: None,
                parent_run_id: None,
                retry_of: None,
                delivery_ids: None,
                native_run_id: None,
                checked_at: None,
                source_id: who.source_id.clone(),
                account_id: scope.account_id,
                profile_id: scope.profile_id,
                route_ref: scope.route_ref,
                generation: 1,
                action: scope.action,
                created_at: NOW.into(),
                writer_held: true,
            },
        )
        .unwrap();
        (
            core,
            who,
            ReconcileRun {
                request_id: "q".into(),
                run_id: "run".into(),
                expected_revision: 1,
            },
        )
    }

    struct Lookup<'a> {
        calls: usize,
        during: &'a Cell<Option<i64>>,
        after: Option<i64>,
    }

    impl ReconcilePort for Lookup<'_> {
        fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
            true
        }

        fn lookup(&mut self, req: &ReconcileRequest) -> Option<ReceiptObservation> {
            self.calls += 1;
            self.during.set(self.after);
            Some(ReceiptObservation {
                source_id: req.source_id.clone(),
                account_id: req.account_id.clone(),
                profile_id: req.profile_id.clone(),
                route_id: req.route_ref.clone(),
                run_id: req.run_id.clone(),
                generation: req.generation,
                native_object_id: "object".into(),
                native_run_id: Some("turn".into()),
                event_id: "event".into(),
                target_version: req.target_version.clone(),
                kind: "accepted".into(),
                evidence_id: "proof".into(),
                observed_at: NOW.into(),
                run_revision: Some(1),
            })
        }

        fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
            false
        }
        fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
            panic!("unexpected tool lookup")
        }
    }

    #[test]
    fn task_check_precedes_registration_and_cached_reads() {
        let (core, who, q) = attempt("task.execute");
        let revision = Cell::new(None);
        let mut port = Lookup {
            calls: 0,
            during: &revision,
            after: Some(2),
        };
        let check = |_: &Transaction<'_>, _: &Run| revision.get().ok_or_else(hidden);
        assert_eq!(
            core.execution_reconcile_run(&who, NOW, &q, &mut port)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert!(core
            .reconcile_checked_task(&who, NOW, &q, &mut port, &check)
            .is_err());
        assert_eq!(port.calls, 0);
        revision.set(Some(2));
        assert!(
            core.reconcile_checked_task(&who, NOW, &q, &mut port, &check)
                .unwrap()
                .queried
        );
        revision.set(None);
        assert!(core
            .reconcile_checked_task(&who, NOW, &q, &mut port, &check)
            .is_err());
        assert!(core
            .execution_reconcile_run(&who, NOW, &q, &mut port)
            .is_err());
        let (ordinary, who, q) = attempt("send");
        assert!(ordinary
            .reconcile_checked_task(&who, NOW, &q, &mut port, &|_, _| panic!())
            .is_err());
        assert_eq!(port.calls, 1);
    }

    #[test]
    fn task_pause_or_pause_resume_during_lookup_consumes_query_without_receipt() {
        for after in [None, Some(3)] {
            let (core, who, mut q) = attempt("task.execute");
            let revision = Cell::new(Some(1));
            let mut port = Lookup {
                calls: 0,
                during: &revision,
                after,
            };
            let check = |tx: &Transaction<'_>, run: &Run| {
                assert!(!tx.is_autocommit());
                assert_eq!(run.request_id, "submit");
                revision.get().ok_or_else(|| stale("paused"))
            };
            let error = core
                .reconcile_checked_task(&who, NOW, &q, &mut port, &check)
                .unwrap_err();
            assert_eq!(error.code, code::REVISION_MISMATCH);
            assert!(core.execution_receipts("run").unwrap().is_empty());
            revision.set(Some(3));
            let replay = core
                .reconcile_checked_task(&who, NOW, &q, &mut port, &check)
                .unwrap();
            assert!(replay.replayed && !replay.queried);
            assert_eq!(replay.run.state, RUN_UNKNOWN);
            assert_eq!(port.calls, 1);
            q.request_id = "fresh".into();
            port.after = Some(3);
            let result = core
                .reconcile_checked_task(&who, NOW, &q, &mut port, &check)
                .unwrap();
            assert_eq!(result.run.state, "accepted");
            assert_eq!(core.execution_receipts("run").unwrap().len(), 1);
            assert_eq!(port.calls, 2);
        }
    }
}
