use super::{Catalog, Directory, SessionPrincipal, NOW};
use handoff::api::harness::RefreshHarnessCapabilities;
use records::{harness::*, Core};

const UNTIL: &str = "2090-01-01T00:00:00Z";

struct Verified;

impl HarnessPort for Verified {
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage> {
        Some(CatalogPage {
            revision: 2,
            evidence_id: "synthetic-b4".into(),
            observed_at: "2020-01-01T00:00:00Z".into(),
            expires_at: UNTIL.into(),
            ..Catalog::default().read_catalog(request)?
        })
    }

    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("no native history")
    }

    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("no native subscription")
    }

    fn unsubscribe(&mut self, _: &str) {
        panic!("no native subscription")
    }
}

// The model lookup on SaveBot has no clock argument. Use current evidence
// for that lookup as well as the fixed test clock for chat and dispatch.
pub(super) fn verify(
    core: &mut Core,
    s: &SessionPrincipal,
    dir: &mut Directory,
) -> SessionPrincipal {
    core.harness_register_read_grant(&ReadGrantInput {
        id: "b4-read".into(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        expires_at: UNTIL.into(),
    })
    .unwrap();
    dir.caps = core
        .harness_refresh_capabilities(
            &mut Verified,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "verify-b4".into(),
                harness_id: dir.caps.harness_id.clone(),
                scope_id: dir.caps.scope_id.clone(),
                selection: dir.selection,
            },
        )
        .unwrap()
        .capabilities;
    SessionPrincipal::for_user(
        s.user_id(),
        s.source_id(),
        s.account_id(),
        s.profile_id(),
        "archive",
        &dir.caps.scope_id,
        &[
            "read",
            "write",
            "external_read",
            "execute",
            "approve",
            "disclose",
        ],
    )
}
