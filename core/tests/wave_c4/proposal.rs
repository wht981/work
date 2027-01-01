//! Exercise all three readers of the same versioned input through public APIs.
use crate::fixture::{user, Scratch, CLOCK, EXP, NOW};
use handoff::api::{
    code,
    coordination::{ProposeCoordination, ReadCoordination, SelectCoordination},
    files::{RegisterMaterial, RevokeSource, SelectReference},
};
use records::{
    compose::{CoordFactsAdapter, CoordHostInputs},
    coordination::{CoordinationDomain, LimitFact, ProposalDraft, StepDraft, TargetRefFact},
    materials::{SelectionPort, SelectionSnapshot},
};

struct Material;
impl SelectionPort for Material {
    fn resolve(&self, actor: &str, id: &str) -> Option<SelectionSnapshot> {
        assert_eq!((actor, id), ("owner", "selection"));
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "manual".into(),
            account_id: "account-local".into(),
            root_id: "root".into(),
            host_id: Some("local".into()),
            object_id: "file".into(),
            content_id: "v1".into(),
            kind: "text".into(),
            content: Some("synthetic".into()),
            seq: 1,
            observed_at: NOW.into(),
        })
    }
}

fn inputs(reference: String) -> CoordHostInputs {
    let mut host = CoordHostInputs::default();
    host.targets.insert(
        "report".into(),
        TargetRefFact {
            valid: true,
            version: Some("v1".into()),
        },
    );
    host.limits.insert(
        "one".into(),
        LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: 1,
        },
    );
    host.proposal_drafts.insert(
        "draft".into(),
        ProposalDraft {
            user_id: "owner".into(),
            scope_ref: "local".into(),
            origin_ref: "question".into(),
            origin_kind: "local".into(),
            bot_id: None,
            config_version: None,
            director_revision: None,
            chat_id: None,
            task_id: None,
            reason: "check".into(),
            impact: "read".into(),
            uncertainty: None,
            evidence_refs: vec![],
            as_of: NOW.into(),
            expires_at: EXP.into(),
            steps: vec![StepDraft {
                key: "inspect".into(),
                purpose: "review".into(),
                target_ref: "report".into(),
                input_refs: vec![reference],
                after: vec![],
                return_scope_ref: "local".into(),
                limit_ref: "one".into(),
                expires_at: EXP.into(),
            }],
        },
    );
    host
}

pub fn selection(revoke: bool) {
    let scratch = Scratch::new();
    let core = scratch.open();
    let owner = user("local");
    let actor = owner.actor_context();
    let material = core
        .compose_materials_register_material(
            &owner,
            CLOCK,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "selection".into(),
                source_id: None,
                expected_revision: None,
            },
            &Material,
        )
        .unwrap();
    let reference = core
        .compose_materials_select_reference(
            &owner,
            CLOCK,
            &SelectReference {
                request_id: "ref".into(),
                material_id: material.material.id,
                version_id: material.version.id,
                expected_revision: material.material.revision,
                start: Some(0),
                end: Some(4),
            },
        )
        .unwrap()
        .reference;
    let host = inputs(reference.id.clone());
    let facts = CoordFactsAdapter::for_core(&core, &owner, &host);
    let domain = CoordinationDomain::new(&facts);
    let db = rusqlite::Connection::open(&scratch.0).unwrap();
    let propose = |id: &str| {
        domain.propose_coordination(
            &db,
            &actor,
            NOW,
            &ProposeCoordination {
                request_id: id.into(),
                draft_ref: "draft".into(),
                expected_revision: 0,
                supersedes_id: None,
            },
        )
    };
    let original = propose("first").unwrap();
    let replay = propose("first").unwrap();
    assert!(replay.replayed);
    assert_eq!(original.proposal.id, replay.proposal.id);
    if revoke {
        core.compose_materials_revoke_source(
            &owner,
            CLOCK,
            &RevokeSource {
                request_id: "revoke".into(),
                source_id: material.source.id,
                expected_revision: material.source.revision,
            },
        )
        .unwrap();
        assert_eq!(propose("after").unwrap_err().code, code::TARGET_MISMATCH);
    }
    let selected = domain.select_coordination(
        &db,
        &actor,
        NOW,
        &SelectCoordination {
            request_id: "choose".into(),
            proposal_id: original.proposal.id.clone(),
            expected_revision: original.proposal.revision,
            choice: "select".into(),
        },
    );
    let view = core
        .compose_read_coordination(
            &owner,
            &host,
            NOW,
            &ReadCoordination {
                view: "proposals".into(),
                scope_ref: "local".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(view.proposals.len(), 1);
    assert_eq!(view.steps.len(), 1);
    if revoke {
        assert_eq!(selected.unwrap_err().code, code::TARGET_MISMATCH);
        assert_eq!(view.proposals[0], original.proposal);
        assert!(view.steps[0].input_refs.is_empty());
        assert!(view.gaps.iter().any(|g| g == "input-refs-trimmed"));
    } else {
        let result = selected.unwrap();
        assert!(!result.dispatched);
        assert_eq!(view.proposals[0].state, "selected");
        assert_eq!(view.steps[0].input_refs, [reference.id]);
    }
    assert!(core.execution_events().unwrap().is_empty());
}
