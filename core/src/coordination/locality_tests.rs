use super::{
    actor_disclose, add_participation, create_bot, link_tool_child, make_run, propose_req,
    return_req, Env, MockExec, NOW,
};
use crate::coordination::{CoordinationDomain, ReturnOriginPlan, BOT_DISABLED};
use handoff::api::code;
use handoff::api::coordination::{ChangeBotState, ReadCoordination};
use handoff::api::execution::ToolReturn;

#[test]
fn disabled_bot_remains_eligible_for_membership_only() {
    let env = Env::new();
    let d = env.domain();
    let actor = env.actor();
    let bot = create_bot(&env, &actor, "暂停中", "cfg-v1").bot;
    d.change_bot_state(
        &actor,
        NOW,
        &ChangeBotState {
            request_id: "disable".into(),
            bot_id: bot.id.clone(),
            expected_revision: bot.revision,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();

    let join = || {
        add_participation(
            &d, &actor, "join", "Bot", &bot.id, "Project", "P1", 7, true, 0,
        )
    };
    let edge = join().expect("停用后仍可登记参与关系").participation;
    assert!(join().unwrap().replayed);
    let page = d
        .read_coordination(
            &actor,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "participants".into(),
                target_ref: Some("P1".into()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(page.participations, [edge.clone()]);
    assert_eq!(page.bots.len(), 1);
    assert_eq!(page.bots[0].state, BOT_DISABLED);
    assert_eq!(
        d.project_participation_projection(&actor, "P1").unwrap(),
        [edge]
    );
    env.facts.s.borrow_mut().part_manage_ok = false;
    assert_eq!(join().unwrap_err().code, code::NOT_PERMITTED);
}

#[test]
fn version_alone_invalidates_bridge_and_commit() {
    let env = Env::new();
    let d = env.domain();
    let dom = CoordinationDomain::new(&env.facts);
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("p", "pd-tool", None, 0))
        .unwrap();
    let step = &p.steps[0].id;
    link_tool_child(&d, &a, &mut exec, &p.proposal.id, step, "run-B2");
    let req = return_req("v");
    let plan = || {
        dom.return_to_origin_precheck(&env.db, &a, NOW, step, &req)
            .unwrap()
    };
    let ReturnOriginPlan::Ready(ready) = plan() else {
        panic!("unexpected replay")
    };
    let mut tr = ToolReturn {
        id: "result".into(),
        run_id: req.run_id.clone(),
        call_id: req.call_id.clone(),
        review_run_id: req.review_run_id.clone(),
        delivery_id: req.delivery_id.clone(),
        version: "B".into(),
        route_id: "route-1".into(),
        state: "received".into(),
        revision: 1,
    };
    exec.return_queue.borrow_mut().push_back(Ok(tr.clone()));
    assert_eq!(
        ready.run_bridge(&a, NOW, &mut exec).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    let commit =
        |result: &ToolReturn| dom.return_to_origin_commit(&env.db, &a, NOW, &ready, result);
    assert_eq!(commit(&tr).unwrap_err().code, code::TARGET_MISMATCH);
    assert!(matches!(plan(), ReturnOriginPlan::Ready(_)));
    tr.version = req.version.clone();
    assert!(!commit(&tr).unwrap().replayed);
    assert!(matches!(plan(), ReturnOriginPlan::Replay(_)));
    assert_eq!(exec.external_sends.get(), 1);
}

#[test]
fn unauthorized_delegation_creates_no_link_or_event() {
    let env = Env::new();
    let dom = CoordinationDomain::new(&env.facts);
    let mut a = env.actor();
    a.permissions.retain(|p| p == "read");
    let req = propose_req("denied", "pd-tool", None, 0);
    assert_eq!(
        dom.propose_coordination(&env.db, &a, NOW, &req)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    let p = dom
        .propose_coordination(&env.db, &env.actor(), NOW, &req)
        .unwrap();
    assert!(!p.replayed);
    let exec = MockExec::new(&env.db);
    let before = dom.events(&env.db).unwrap();
    assert_eq!(
        dom.link_step_run_precheck(
            &env.db,
            &a,
            NOW,
            &p.proposal.id,
            &p.steps[0].id,
            "run-B2",
            &exec
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    assert_eq!(dom.events(&env.db).unwrap(), before);
    assert_eq!(exec.port_entries.get(), 0);
    assert_eq!(exec.external_sends.get(), 0);
}
