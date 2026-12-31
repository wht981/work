use crate::{
    availability::{client, resolve, selected},
    fixture::*,
    ports::Catalog,
    support::Lab,
};
use handoff::api::harness::{Harness, RefreshHarnessCapabilities};
use records::{
    compose::{CoordFactsAdapter, SessionPrincipal},
    coordination::CoordinationFactsPort,
    harness::*,
    Core,
};

// Model membership also gets checked at host time. The synthetic directory
// spans the fixture clock and the host clock. Execution grants still expire at EXP.
const END: &str = "2090-01-01T00:00:00Z";
struct Models(Catalog);
impl HarnessPort for Models {
    fn read_catalog(&mut self, r: &CatalogRequest) -> Option<CatalogPage> {
        let mut p = self.0.read_catalog(r)?;
        p.expires_at = END.into();
        Some(p)
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspect")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected unsubscribe")
    }
}
pub fn session(s: &SessionPrincipal, account: &str, scope: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        s.source_id(),
        account,
        s.profile_id(),
        "archive",
        scope,
        &[
            "read",
            "write",
            "execute",
            "external_read",
            "disclose",
            "approve",
        ],
    )
}

pub fn setup(core: &mut Core, s: &SessionPrincipal, chat: &str) -> (Directory, SessionPrincipal) {
    let id = s.profile_id();
    core.harness_register(
        &Harness {
            id: id.into(),
            revision: 1,
            display_name: "same".into(),
            source_id: s.source_id().into(),
            account_id: s.account_id().into(),
            profile_id: id.into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    let choice = core
        .harness_select_scope(
            chat,
            id,
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                disclose_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
                ..Default::default()
            },
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read-one".into(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: id.into(),
        expires_at: END.into(),
    })
    .unwrap();
    let mut port = Models(Catalog::default());
    let caps = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "directory".into(),
                harness_id: id.into(),
                scope_id: choice.scope_id.clone(),
                selection: choice.selection,
            },
        )
        .unwrap()
        .capabilities;
    assert_eq!(port.0.reads.len(), 1);
    assert_eq!(port.0.reads[0].account_id, s.account_id());
    assert_eq!(caps.scope_id, choice.scope_id);
    assert!(caps.complete);
    (
        Directory {
            caps,
            selection: choice.selection,
            generation: choice.generation,
        },
        session(s, s.account_id(), &choice.scope_id),
    )
}

fn member(l: &Lab, s: &SessionPrincipal) -> bool {
    CoordFactsAdapter::for_core(&l.core, s, &l.inputs).model_in_harness(&l.dir.caps.harness_id, "A")
}

#[test]
fn b8_c02_normal() {
    let (l, bot, selection) = selected();
    let env = resolve(&l, &l.s, &bot, NOW, &selection, &client(&l.s, &l.dir)).unwrap();
    assert_eq!(env.bot_id, bot.id);
    assert_eq!(env.config_version, bot.config_version);
    assert_eq!(env.route_id, selection.route().id);
    let proof = env.basis;
    assert_eq!(proof.model_id.as_deref(), Some("A"));
    assert!(proof.readable && proof.authenticated && proof.actions.iter().any(|a| a == "send"));
    assert_eq!(proof.capabilities_id.as_ref(), Some(&l.dir.caps.id));
    l.quiet();
}

#[test]
fn b8_c02_reject() {
    let (l, bot, selection) = selected();
    let check = |s| resolve(&l, s, &bot, NOW, &selection, &client(&l.s, &l.dir));
    check(&l.s).unwrap();
    assert!(member(&l, &l.s));
    let other = session(&l.s, "another", l.s.scope());
    assert!(check(&other).is_err());
    assert!(!member(&l, &other));
    assert!(l.core.execution_revoke_read_grant("read-one").unwrap());
    assert!(check(&l.s).is_err());
    assert!(!member(&l, &l.s));
    l.quiet();
}
