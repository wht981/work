//! A dedicated, non-chat execution. The frozen origin, target and version
//! identify the Bot before the grant. Project that verified context at the
//! first dispatch callback, before the synthetic writer can start.
use super::{fixture::caller, Bot, Wire, BOT_ENABLED, EXP, NOW};
use handoff::api::execution::{
    DecideExecutionGrant, ExecutionScope, ReadRun, RequestExecutionApproval, Run, SubmitRun,
};
use records::{compose::SessionPrincipal, dispatch::*, Core};

pub fn read(core: &Core, session: &SessionPrincipal, id: &str) -> Run {
    let result = core
        .execution_read_run(
            &caller(session),
            &ReadRun {
                run_id: Some(id.into()),
                message_id: None,
                request_id: None,
            },
        )
        .unwrap();
    assert_eq!(result.runs.len(), 1);
    result.runs.into_iter().next().unwrap()
}

pub fn submit(core: &Core, session: &SessionPrincipal, bot: &Bot, wire: &mut Wire) -> Run {
    assert_eq!(bot.state, BOT_ENABLED);
    let who = caller(session);
    let scope = ExecutionScope {
        id: "b6-review".into(),
        revision: 1,
        actor_id: who.actor_id.clone(),
        origin_id: bot.id.clone(),
        action: "execute".into(),
        account_id: who.account_id.clone(),
        profile_id: who.profile_id.clone(),
        target_id: bot.id.clone(),
        target_version: bot.config_version.to_string(),
        content_ref: "synthetic".into(),
        route_ref: "local-review".into(),
        capability_revision: 1,
        limits_ref: "once".into(),
        expires_at: EXP.into(),
    };
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    core.execution_freeze_scope(&who, &scope, 1).unwrap();
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: "ask".into(),
            scope_id: scope.id.clone(),
            expected_revision: 1,
        },
    )
    .unwrap();
    let grant = core
        .execution_decide_grant(
            &who,
            NOW,
            &DecideExecutionGrant {
                request_id: "decide".into(),
                scope_id: scope.id.clone(),
                expected_revision: 1,
                decision: "allow".into(),
            },
        )
        .unwrap()
        .grant
        .unwrap();
    let result = core
        .execution_submit_run(
            &who,
            NOW,
            &SubmitRun {
                request_id: "submit".into(),
                scope_id: scope.id,
                expected_revision: 1,
            },
            &mut BotWriter { core, bot, wire },
        )
        .unwrap();
    assert!(!result.replayed);
    let run = result.run;
    assert_eq!(run.grant_id, grant.id);
    assert_eq!(run.bot_id.as_ref(), Some(&bot.id));
    assert_eq!(run.origin_id, bot.id);
    assert_eq!(run.target_version, scope.target_version);
    assert_eq!(wire.counts(), [1; 4]);
    run
}

struct BotWriter<'a> {
    core: &'a Core,
    bot: &'a Bot,
    wire: &'a mut Wire,
}

impl ExecutionPort for BotWriter<'_> {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        assert_eq!(req.target_id, self.bot.id);
        assert_eq!(req.target_version, self.bot.config_version.to_string());
        let registered = self
            .core
            .execution_bind_run_context(
                &req.run_id,
                &RunContext {
                    bot_id: Some(req.target_id.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(registered.origin_id, req.target_id);
        assert!(registered.chat_id.is_none());
        self.wire.acquire(req)
    }

    fn start(&mut self, lease: &Lease, req: &StartRequest) -> StartAck {
        self.wire.start(lease, req)
    }
    fn send(&mut self, lease: &Lease, req: &SendRequest) -> SendAck {
        self.wire.send(lease, req)
    }
    fn release(&mut self, lease: &Lease) {
        self.wire.release(lease)
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected answer")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected tool result")
    }
}
