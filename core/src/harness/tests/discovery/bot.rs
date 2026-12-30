//! B2 uses one isolated in-memory Core, real SaveBot and a synthetic host.
use super::super::{grant, World};
use super::{allowed, facts_full, fresh, new_req, observation, page, Counter, MockPort, NOW};
use crate::compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal};
use crate::coordination::{BotConfigDraft, CoordinationDomain, CoordinationFactsPort};
use crate::harness::{BotEnvironment, ClientObservation, ModelSelection};
use crate::Core;
use handoff::api::coordination::{Bot, SaveBot};
use handoff::api::{code, ApiError};

const UNTIL: &str = "2090-01-01T00:00:00Z";
const END: &str = "2026-12-25T00:00:03.250Z";

fn session(scope: &str, account: &str, profile: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "vendorA",
        account,
        profile,
        "archive",
        scope,
        &["read", "write"],
    )
}

fn client() -> ClientObservation<'static> {
    let mut client = observation();
    client.expires_at = END;
    let proof = client.model.as_mut().unwrap();
    proof.capabilities_id = "hcaps-2";
    proof.revision = 2;
    proof.actions = &["new", "send", "search", "not-in-catalog"];
    client
}

fn save(w: &World, user: &SessionPrincipal, previous: Option<&Bot>, tool: &str) -> Bot {
    let mut inputs = CoordHostInputs::default();
    inputs.config_drafts.insert(
        "draft".into(),
        BotConfigDraft {
            duty: "review".into(),
            tools: vec![tool.into()],
            skill_refs: vec![],
            harness_id: Some("A".into()),
            model_ref: Some("m7".into()),
        },
    );
    let facts = CoordFactsAdapter::for_core(&w.core, user, &inputs);
    CoordinationDomain::new(&facts)
        .save_bot(
            &w.core.db,
            &user.actor_context(),
            NOW,
            &SaveBot {
                request_id: format!("save-{tool}"),
                bot_id: previous.map(|b| b.id.clone()),
                expected_revision: previous.map_or(0, |b| b.revision),
                name: "同名".into(),
                config_ref: "draft".into(),
            },
        )
        .unwrap()
        .bot
}

struct Fixture {
    core: Core<Counter, Counter>,
    user: SessionPrincipal,
    bot: Bot,
    selection: ModelSelection,
    catalog: MockPort,
}

impl Fixture {
    fn new() -> Self {
        let mut w = fresh();
        // The legacy model_in_harness port has no clock input. Span both
        // the test instant and wall clock for the two real saves.
        w.core
            .harness_register_read_grant(&grant("live", "vendorA", "account1", "profile1", UNTIL))
            .unwrap();
        let mut next = page(&w.scope, &facts_full(), 1, 2);
        next.observed_at = "2020-01-01T00:00:00Z".into();
        next.expires_at = UNTIL.into();
        next.model_ids.push("m8".into());
        next.actions.extend(["search".into(), "write".into()]);
        let mut catalog = MockPort {
            page: Some(next),
            ..Default::default()
        };
        w.refresh(&mut catalog, "update").unwrap();
        let user = session(&w.scope.scope_id, "account1", "profile1");
        let first = save(&w, &user, None, "search");
        let selection = w
            .core
            .harness_preview_model(NOW, &new_req(&w.scope, Some("m7")), &allowed(), &client())
            .unwrap();
        let bot = save(&w, &user, Some(&first), "write");
        assert_eq!(bot.id, first.id);
        assert_eq!(bot.config_version, 2);
        Self {
            core: w.core.with_ports(Counter::default(), Counter::default()),
            user,
            bot,
            selection,
            catalog,
        }
    }

    fn check(
        &self,
        user: &SessionPrincipal,
        now: &str,
        version: i64,
        obs: &ClientObservation<'_>,
    ) -> Result<BotEnvironment, ApiError> {
        let before = self.core.db.total_changes();
        let result = self.core.compose_bot_environment(
            user,
            now,
            (&self.bot.id, version),
            &self.selection,
            &allowed(),
            obs,
        );
        assert_eq!(self.core.db.total_changes(), before);
        assert_eq!((self.core.pool.0, self.core.wire.0), (0, 0));
        assert_eq!(self.catalog.catalog_calls, 1);
        assert_eq!(
            (self.catalog.inspect_calls, self.catalog.subscribe_calls),
            (0, 0)
        );
        result
    }
}

#[test]
fn b2_c02_normal() {
    let f = Fixture::new();
    let view = f.check(&f.user, NOW, 1, &client()).unwrap();
    assert_eq!(view.bot_id, f.bot.id);
    assert_eq!(view.config_version, 1);
    assert_eq!(view.route_id, f.selection.route().id);
    let basis = view.basis;
    assert_eq!(basis.harness.id, "A");
    assert_eq!(basis.harness.source_id, "vendorA");
    assert_eq!(basis.harness.account_id, "account1");
    assert_eq!(basis.harness.profile_id, "profile1");
    assert_eq!(basis.scope.scope_id, f.user.scope());
    assert_eq!(basis.scope.chat_id, "W");
    assert_eq!(basis.scope.generation, 1);
    assert_eq!(basis.capabilities_id.as_deref(), Some("hcaps-2"));
    assert_eq!(basis.capability_revision, Some(2));
    assert_eq!(basis.model_id.as_deref(), Some("m7"));
    assert_eq!(basis.actions, ["new", "send", "search"]);
    assert_eq!(basis.expires_at, END);
    assert!(basis.readable && !basis.executable);
    let short = f.user.clone().with_grant_expiry(2, 1798156801);
    let checked = f.check(&short, NOW, 1, &client()).unwrap();
    assert_eq!(checked.basis.expires_at, super::CUTOFF);
    assert_eq!(
        f.check(&short, super::CUTOFF, 1, &client())
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
}

#[test]
fn b2_c02_reject() {
    let f = Fixture::new();
    let scope = f.user.scope();
    for wrong in [
        session(scope, "account2", "profile1"),
        session(scope, "account1", "profile2"),
        session("another-scope", "account1", "profile1"),
        f.user.clone().without_permission("read"),
        f.user.clone().offline(),
    ] {
        assert_eq!(
            f.check(&wrong, NOW, 1, &client()).unwrap_err().code,
            code::NOT_PERMITTED
        );
        let inputs = CoordHostInputs::default();
        let facts = CoordFactsAdapter::for_core(&f.core, &wrong, &inputs);
        assert!(!facts.model_in_harness("A", "m7"));
    }
    // m8 may support write. m7 has no such per-model proof.
    assert_eq!(
        f.check(&f.user, NOW, 2, &client()).unwrap_err().code,
        code::CAPABILITY_MISSING
    );
    assert_eq!(
        f.check(&f.user, NOW, 3, &client()).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    for change in [
        "account", "profile", "model", "catalog", "revision", "send", "tool", "missing",
    ] {
        let mut obs = client();
        let model = obs.model.as_mut().unwrap();
        match change {
            "account" => obs.account_id = Some("account2"),
            "profile" => obs.profile_id = "profile2",
            "model" => model.model_id = "m8",
            "catalog" => model.capabilities_id = "hcaps-1",
            "revision" => model.revision = 1,
            "send" => model.actions = &["new", "search"],
            "tool" => model.actions = &["new", "send"],
            _ => obs.model = None,
        }
        assert_eq!(
            f.check(&f.user, NOW, 1, &obs).unwrap_err().code,
            code::CAPABILITY_MISSING,
            "{change}"
        );
    }
    assert_eq!(
        f.check(&f.user, END, 1, &client()).unwrap_err().code,
        code::AUTHORIZATION_EXPIRED
    );
    let inputs = CoordHostInputs::default();
    let facts = CoordFactsAdapter::for_core(&f.core, &f.user, &inputs);
    assert!(f.core.execution_revoke_read_grant("g1").unwrap());
    assert!(facts.model_in_harness("A", "m7"));
    assert!(f.core.execution_revoke_read_grant("live").unwrap());
    assert!(!facts.model_in_harness("A", "m7"));
    assert_eq!(
        f.check(&f.user, NOW, 1, &client()).unwrap_err().code,
        code::AUTHORIZATION_WITHDRAWN
    );
}

#[test]
fn bot_does_not_follow_a_different_model_or_same_named_account() {
    let mut f = Fixture::new();
    let original = f.selection.basis().scope.clone();
    let mut obs = client();
    obs.model.as_mut().unwrap().model_id = "m8";
    f.selection = f
        .core
        .harness_preview_model(NOW, &new_req(&original, Some("m8")), &allowed(), &obs)
        .unwrap();
    assert_eq!(
        f.check(&f.user, NOW, 1, &obs).unwrap_err().code,
        code::TARGET_MISMATCH
    );

    // Even a valid route and fully verified m7 for the second account
    // cannot satisfy the original configuration.
    f.core
        .harness_register(
            &super::harness("B", "vendorA", "account2", "profile1"),
            None,
        )
        .unwrap();
    f.core
        .harness_register_read_grant(&grant("other", "vendorA", "account2", "profile1", UNTIL))
        .unwrap();
    let other = f
        .core
        .harness_select_scope("W", "B", Some("loc1".into()), facts_full())
        .unwrap();
    let mut catalog = MockPort {
        page: Some(page(&other, &facts_full(), 1, 1)),
        ..Default::default()
    };
    let caps = f
        .core
        .harness_refresh_capabilities(&mut catalog, NOW, &super::super::refresh(&other, "other"))
        .unwrap()
        .capabilities;
    assert_eq!(catalog.catalog_calls, 1);
    let mut req = new_req(&other, Some("m7"));
    req.harness_id = "B".into();
    let mut obs = observation();
    obs.account_id = Some("account2");
    obs.model.as_mut().unwrap().capabilities_id = &caps.id;
    f.selection = f
        .core
        .harness_preview_model(NOW, &req, &allowed(), &obs)
        .unwrap();
    let user = session(&other.scope_id, "account2", "profile1");
    assert_eq!(
        f.check(&user, NOW, 1, &obs).unwrap_err().code,
        code::TARGET_MISMATCH
    );
}

#[test]
fn bot_requires_new_evidence_after_refresh_even_at_equal_revision() {
    let mut f = Fixture::new();
    let scope = &f.selection.basis().scope;
    let mut same = MockPort {
        page: f.catalog.page.clone(),
        ..Default::default()
    };
    f.core
        .harness_refresh_capabilities(&mut same, NOW, &super::super::refresh(scope, "again"))
        .unwrap();
    assert_eq!(same.catalog_calls, 1);
    assert_eq!(
        f.check(&f.user, NOW, 1, &client()).unwrap_err().code,
        code::REVISION_MISMATCH
    );
}
