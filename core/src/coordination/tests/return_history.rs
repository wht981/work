//! Reopen the same on-disk journal that a previous build would leave.
use super::*;

fn pending(env: &Env) -> (String, ToolReturn, ReconcileToolReturn) {
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let domain = env.domain();
    let p = domain
        .propose_coordination(&a, NOW, &propose_req("old-p", "pd-tool", None, 0))
        .unwrap();
    let step = &p.steps[0].id;
    link_tool_child(&domain, &a, &mut exec, &p.proposal.id, step, "run-B2");
    let ret = domain
        .return_to_origin(&a, NOW, step, &return_req("old-return"), &mut exec)
        .unwrap()
        .tool_return;
    assert_eq!(exec.external_sends.get(), 1);
    assert_eq!(ret.state, "unknown");
    let q = ReconcileToolReturn {
        request_id: "old-q".into(),
        return_id: ret.id.clone(),
        expected_revision: ret.revision,
    };
    (step.clone(), ret, q)
}

#[test]
fn reconcile_rejects_each_wrong_target_and_keeps_the_request_reusable() {
    let env = Env::new();
    let a = actor_disclose();
    let (step, tr, qreq) = pending(&env);
    let mut exec = MockExec::new(&env.db);
    let d = env.domain();
    let dom = &d.inner;
    let ReconcileReturnPlan::Query(qplan) = dom
        .reconcile_tool_return_precheck(&env.db, &a, NOW, &qreq)
        .unwrap()
    else {
        panic!()
    };

    // 每次只换一个目标字段。错版不得把原 C 的 unknown 误记为收到。
    let received = ToolReturn {
        state: "received".into(),
        revision: tr.revision + 1,
        ..tr.clone()
    };
    let before = env.db.total_changes();
    for forged in [
        ToolReturn {
            version: "D".into(),
            ..received.clone()
        },
        ToolReturn {
            delivery_id: "deliv-2".into(),
            ..received.clone()
        },
        ToolReturn {
            review_run_id: "run-B3".into(),
            ..received.clone()
        },
        ToolReturn {
            call_id: "call-2".into(),
            ..received.clone()
        },
        ToolReturn {
            run_id: "run-C1".into(),
            ..received.clone()
        },
        ToolReturn {
            id: "other-return".into(),
            ..received.clone()
        },
    ] {
        exec.tool_returns
            .borrow_mut()
            .insert(tr.id.clone(), forged.clone());
        let bridge = qplan.run_bridge(&a, NOW, &mut exec);
        let direct = dom.reconcile_tool_return_commit(
            &env.db,
            &a,
            NOW,
            &qplan,
            &ReturnReconcileOutcome {
                tool_return: forged,
                queried: true,
            },
        );
        assert_eq!(env.db.total_changes(), before);
        assert_eq!(bridge.unwrap_err().code, code::TARGET_MISMATCH);
        assert_eq!(direct.unwrap_err().code, code::TARGET_MISMATCH);
    }
    assert!(super::super::store::request(&env.db, &qreq.request_id)
        .unwrap()
        .is_none());
    let original = d
        .return_to_origin(&a, NOW, &step, &return_req("old-return"), &mut exec)
        .unwrap();
    assert!(original.replayed);
    assert_eq!(original.tool_return, tr);
    assert_eq!(exec.external_sends.get(), 0);

    // 拒绝不消耗核对请求号。合法证明只核对一次，重复提交和原交还重放都不再调用端口。
    exec.tool_returns
        .borrow_mut()
        .insert(tr.id.clone(), tr.clone());
    exec.reconcile_proofs
        .borrow_mut()
        .push_back(Some(ToolReturn {
            state: "received".into(),
            ..tr.clone()
        }));
    let outcome = qplan.run_bridge(&a, NOW, &mut exec).unwrap();
    let committed = dom
        .reconcile_tool_return_commit(&env.db, &a, NOW, &qplan, &outcome)
        .unwrap();
    assert!(committed.queried && !committed.replayed);
    assert_eq!(committed.tool_return, received);
    let after = env.db.total_changes();
    let entries = exec.port_entries.get();
    let repeat = dom
        .reconcile_tool_return_commit(&env.db, &a, NOW, &qplan, &outcome)
        .unwrap();
    assert!(repeat.replayed && !repeat.queried);
    assert_eq!(repeat.tool_return, received);
    assert_eq!(env.db.total_changes(), after);
    assert!(matches!(
        dom.reconcile_tool_return_precheck(&env.db, &a, NOW, &qreq)
            .unwrap(),
        ReconcileReturnPlan::Replay(_)
    ));
    let replay = d
        .return_to_origin(&a, NOW, &step, &return_req("old-return"), &mut exec)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.tool_return, received);
    assert_eq!(exec.port_entries.get(), entries);
    assert_eq!(exec.reconcile_lookups.get(), 1);
    assert_eq!(exec.external_sends.get(), 0);
}

#[test]
fn reopen_preserves_pending_and_verified_results_but_quarantines_legacy_conflicts() {
    for case in ["pending", "received", "wrong-version", "missing-proof"] {
        let path = std::env::temp_dir().join(format!(
            "coord-history-{}-{}-{case}.sqlite",
            std::process::id(),
            rand_suffix()
        ));
        let mut env = Env::new();
        let a = actor_disclose();
        let (step, ret, q) = pending(&env);
        let plan = env
            .domain()
            .inner
            .reconcile_tool_return_precheck(&env.db, &a, NOW, &q)
            .unwrap();
        let ReconcileReturnPlan::Query(plan) = plan else {
            panic!()
        };
        let result = if case == "pending" {
            ret.clone()
        } else {
            ToolReturn {
                state: "received".into(),
                revision: ret.revision + 1,
                ..ret.clone()
            }
        };
        env.domain()
            .inner
            .reconcile_tool_return_commit(
                &env.db,
                &a,
                NOW,
                &plan,
                &ReturnReconcileOutcome {
                    tool_return: result.clone(),
                    queried: true,
                },
            )
            .unwrap();
        // Pre-fix the mirror kept C but the query journal could say D.
        if case == "wrong-version" {
            env.db.execute("UPDATE coordination_request SET result_json=json_set(result_json,'$.tool_return.version','D') WHERE request_id='old-q'",[]).unwrap();
        } else if case == "missing-proof" {
            env.db
                .execute(
                    "DELETE FROM coordination_request WHERE request_id='old-q'",
                    [],
                )
                .unwrap();
        }
        env.db
            .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        env.db = Connection::open(&path).unwrap();
        init(&env.db).unwrap();
        {
            let domain = env.domain();
            let mut exec = MockExec::new(&env.db);
            let before = env.db.total_changes();
            let orig =
                domain.return_to_origin(&a, NOW, &step, &return_req("old-return"), &mut exec);
            let query = domain.reconcile_tool_return(&a, NOW, &q, &mut exec);
            if matches!(case, "pending" | "received") {
                let orig = orig.unwrap();
                let query = query.unwrap();
                assert!(orig.replayed && query.replayed && !query.queried);
                assert_eq!(orig.tool_return, result);
                assert_eq!(query.tool_return, result);
            } else {
                assert_eq!(orig.unwrap_err().code, code::OUTCOME_UNCERTAIN);
                assert!(matches!(
                    query.unwrap_err().code.as_str(),
                    code::OUTCOME_UNCERTAIN | code::TARGET_MISMATCH
                ));
                let fresh = ReconcileToolReturn {
                    request_id: "new-q".into(),
                    ..q.clone()
                };
                assert_eq!(
                    domain
                        .reconcile_tool_return(&a, NOW, &fresh, &mut exec)
                        .unwrap_err()
                        .code,
                    code::OUTCOME_UNCERTAIN
                );
                let next = domain
                    .evaluate_followup(
                        &a,
                        NOW,
                        &step,
                        "deliv-1",
                        "C",
                        "user",
                        "try-followup",
                        &exec,
                    )
                    .unwrap();
                assert!(next.unknown_blocked && !next.allowed && !next.takeover_allowed);
            }
            assert_eq!(exec.port_entries.get(), 0);
            assert_eq!(exec.external_sends.get(), 0);
            assert_eq!(env.db.total_changes(), before);
        }
        drop(env);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn commit_rechecks_the_mirror_after_precheck() {
    let env = Env::new();
    let a = actor_disclose();
    let (_, ret, q) = pending(&env);
    let domain = env.domain();
    let ReconcileReturnPlan::Query(plan) = domain
        .inner
        .reconcile_tool_return_precheck(&env.db, &a, NOW, &q)
        .unwrap()
    else {
        panic!()
    };
    let proof = ReturnReconcileOutcome {
        tool_return: ToolReturn {
            state: "received".into(),
            revision: ret.revision + 1,
            ..ret
        },
        queried: true,
    };
    env.db
        .execute("UPDATE coordination_return SET version='D'", [])
        .unwrap();
    let before = env.db.total_changes();
    assert_eq!(
        domain
            .inner
            .reconcile_tool_return_commit(&env.db, &a, NOW, &plan, &proof)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(env.db.total_changes(), before);
    assert!(super::super::store::request(&env.db, &q.request_id)
        .unwrap()
        .is_none());
}

#[test]
fn large_journal_skips_unrelated_results_but_checks_conflicts_after_a_valid_proof() {
    let env = Env::new();
    let a = actor_disclose();
    let (step, ret, q) = pending(&env);
    let domain = env.domain();
    // Unrelated results are intentionally unreadable. Decoding the entire
    // journal would reject the current return or retain unrelated history.
    let inserted = env.db.execute(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<8192)
         INSERT INTO coordination_request(request_id,action,principal_key,params,result_json,created_at)
         SELECT 'unrelated-'||i,
                CASE i%2 WHEN 0 THEN 'CoordinationStepReturn' ELSE 'CoordinationReconcileReturn' END,
                'elsewhere',
                CASE i%2 WHEN 0 THEN json_array('other-step-'||i, json_object())
                         ELSE json_object('returnId','other-return-'||i) END,
                'unreadable', ?1 FROM n",
        [NOW],
    ).unwrap();
    assert_eq!(inserted, 8192);
    let ReconcileReturnPlan::Query(plan) = domain
        .inner
        .reconcile_tool_return_precheck(&env.db, &a, NOW, &q)
        .unwrap()
    else {
        panic!()
    };
    let received = ToolReturn {
        state: "received".into(),
        revision: ret.revision + 1,
        ..ret
    };
    domain
        .inner
        .reconcile_tool_return_commit(
            &env.db,
            &a,
            NOW,
            &plan,
            &ReturnReconcileOutcome {
                tool_return: received.clone(),
                queried: true,
            },
        )
        .unwrap();
    let mut exec = MockExec::new(&env.db);
    let before = env.db.total_changes();
    let replay = domain
        .return_to_origin(&a, NOW, &step, &return_req("old-return"), &mut exec)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.tool_return, received);
    let cached = domain
        .reconcile_tool_return(&a, NOW, &q, &mut exec)
        .unwrap();
    assert!(cached.replayed && !cached.queried);
    assert_eq!(cached.tool_return, received);
    assert_eq!(env.db.total_changes(), before);

    // A second record for *this* return cannot hide behind an earlier match.
    env.db.execute(
        "INSERT INTO coordination_request(request_id,action,principal_key,params,result_json,created_at)
         SELECT 'late-q', action,principal_key,json_set(params,'$.requestId','late-q'),
                json_set(result_json,'$.tool_return.version','D'),created_at
         FROM coordination_request WHERE request_id='old-q'",[]).unwrap();
    let before = env.db.total_changes();
    assert_eq!(
        domain
            .reconcile_tool_return(&a, NOW, &q, &mut exec)
            .unwrap_err()
            .code,
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(env.db.total_changes(), before);
    assert_eq!(exec.port_entries.get(), 0);
    assert_eq!(exec.external_sends.get(), 0);
}

#[test]
fn original_request_and_ownership_also_constrain_old_proofs() {
    for mutate in [
        "UPDATE coordination_request SET params=json_set(params,'$[1].version','D') WHERE request_id='old-return'",
        "UPDATE coordination_request SET result_json=json_set(result_json,'$.proposal_id','other') WHERE request_id='old-return'",
    ] {
        let env=Env::new();
        let (_, _, q)=pending(&env);
        assert_eq!(env.db.execute(mutate,[]).unwrap(),1);
        let before=env.db.total_changes();
        let mut exec=MockExec::new(&env.db);
        let response=env.domain().reconcile_tool_return(&actor_disclose(),NOW,&q,&mut exec);
        assert_eq!(exec.port_entries.get(),0);
        assert_eq!(response.unwrap_err().code,code::OUTCOME_UNCERTAIN);
        assert_eq!(env.db.total_changes(),before);
    }
}
