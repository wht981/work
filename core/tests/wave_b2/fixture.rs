//! Synthetic host inputs for the baseline coordination and delivery APIs.
use super::OWNER;
use handoff::api::{
    coordination::{CoordinationProposal, ProposeCoordination, SelectCoordination},
    delivery::{Delivery, RegisterDelivery, Report},
};
use records::{
    compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal},
    coordination::{
        CoordinationDomain, LimitFact, ProposalDraft, StepDraft, TargetRefFact, PROP_SELECTED,
    },
    delivery::{Clock, DeliveryApi},
    Core,
};
use rusqlite::Connection;
use std::{fs, path::PathBuf};

const NOW: &str = "2026-12-26T10:00:00Z";
const END: &str = "2026-12-26T11:00:00Z";

pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!("work-wave-b2-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    pub fn open(&self) -> (Core, Connection) {
        let path = self.0.join("offline.db");
        (Core::open(&path).unwrap(), Connection::open(path).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub fn select(core: &Core, db: &Connection, session: &SessionPrincipal) -> CoordinationProposal {
    let mut inputs = CoordHostInputs::default();
    inputs.targets.insert(
        "report".into(),
        TargetRefFact {
            valid: true,
            version: Some("1".into()),
        },
    );
    inputs.limits.insert(
        "once".into(),
        LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: 1,
        },
    );
    inputs.proposal_drafts.insert(
        "draft".into(),
        ProposalDraft {
            user_id: OWNER.into(),
            scope_ref: "local".into(),
            origin_kind: "local".into(),
            origin_ref: "selected-message@1".into(),
            bot_id: None,
            config_version: None,
            director_revision: None,
            chat_id: None,
            task_id: None,
            reason: "核对报告".into(),
            impact: "只读".into(),
            uncertainty: None,
            evidence_refs: vec![],
            as_of: NOW.into(),
            expires_at: END.into(),
            steps: vec![StepDraft {
                key: "check".into(),
                purpose: "复核".into(),
                target_ref: "report".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "local".into(),
                limit_ref: "once".into(),
                expires_at: END.into(),
            }],
        },
    );
    let facts = CoordFactsAdapter::for_core(core, session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let actor = session.actor_context();
    assert!(!actor.has("execute"));
    let proposed = domain
        .propose_coordination(
            db,
            &actor,
            NOW,
            &ProposeCoordination {
                request_id: "propose".into(),
                draft_ref: "draft".into(),
                expected_revision: 0,
                supersedes_id: None,
            },
        )
        .unwrap()
        .proposal;
    let choice = domain
        .select_coordination(
            db,
            &actor,
            NOW,
            &SelectCoordination {
                request_id: "select".into(),
                proposal_id: proposed.id,
                expected_revision: proposed.revision,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert!(!choice.dispatched);
    assert_eq!(choice.proposal.state, PROP_SELECTED);
    choice.proposal
}

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> String {
        NOW.into()
    }
}

pub fn register(
    db: &mut Connection,
    session: &SessionPrincipal,
    task: &str,
    report: &str,
    previous: Option<&Delivery>,
) -> Delivery {
    let api = DeliveryApi::new(OWNER);
    let observed = api
        .ingest_report(
            db,
            &Report {
                id: report.into(),
                source_id: "local".into(),
                account_id: session.account_id().into(),
                external_id: report.into(),
                event_id: report.into(),
                observed_at: NOW.into(),
                recorded_at: NOW.into(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    api.register_delivery(
        db,
        &session.delivery_access(),
        &FixedClock,
        &RegisterDelivery {
            request_id: format!("register-{report}"),
            report_ids: vec![observed.id],
            artifact_version_ids: vec![],
            recipient_id: OWNER.into(),
            criteria: "verified report".into(),
            task_ids: vec![task.into()],
            supersedes_id: previous.map(|d| d.id.clone()),
            expected_revision: previous.map(|d| d.revision),
        },
    )
    .unwrap()
    .delivery
}
