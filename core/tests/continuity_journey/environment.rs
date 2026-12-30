use super::{fixture::*, ports::Wire};
use handoff::api::harness::*;
use records::{harness::*, Core};
use std::path::Path;

pub const ENV: &str = "same-name";
pub const SOURCE: &str = "source-local";
pub const HOST: &str = "/w8/fixture";
const ACTIONS: &[&str] = &["new", "resume", "fork", "send", "inspect", "subscribe"];

#[derive(Default)]
pub struct Probe {
    pub catalogs: usize,
    pub inspections: Vec<InspectRequest>,
    pub subscriptions: Vec<SubscribeRequest>,
    pub closed: Vec<String>,
}
impl HarnessPort for Probe {
    fn read_catalog(&mut self, r: &CatalogRequest) -> Option<CatalogPage> {
        assert_eq!(
            (&*r.source_id, &*r.account_id, &*r.profile_id),
            (SOURCE, "account-local", "profile-local")
        );
        self.catalogs += 1;
        Some(CatalogPage {
            scope_key: r.scope_key.clone(),
            generation: r.generation,
            revision: self.catalogs as i64,
            observed_at: NOW.into(),
            expires_at: EXP.into(),
            complete: true,
            missing: None,
            model_ids: vec!["m".into()],
            actions: ACTIONS.iter().map(|a| a.to_string()).collect(),
            evidence_id: format!("catalog-{}", self.catalogs),
        })
    }
    fn inspect(&mut self, r: &InspectRequest) -> Option<NativeObservation> {
        self.inspections.push(r.clone());
        Some(NativeObservation {
            native_thread: r.key.native_thread.clone(),
            reachable: true,
            history: vec!["turn-ref".into()],
            verified_at: NOW.into(),
        })
    }
    fn subscribe(&mut self, r: &SubscribeRequest) -> Option<String> {
        self.subscriptions.push(r.clone());
        Some(format!("handle-{}", self.subscriptions.len()))
    }
    fn unsubscribe(&mut self, handle: &str) {
        self.closed.push(handle.into())
    }
}
pub fn register(core: &mut Core) {
    core.harness_register(
        &Harness {
            id: ENV.into(),
            display_name: "same".into(),
            revision: 1,
            source_id: SOURCE.into(),
            account_id: "account-local".into(),
            profile_id: "profile-local".into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read".into(),
        source_id: SOURCE.into(),
        account_id: "account-local".into(),
        profile_id: "profile-local".into(),
        expires_at: EXP.into(),
    })
    .unwrap();
}
pub fn select(
    core: &mut Core,
    p: &mut Probe,
    chat_id: &str,
) -> (PreviewSessionRoute, HarnessCapabilities) {
    let scope = core
        .harness_select_scope(
            chat_id,
            ENV,
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                inspect_side_effect_free: true,
                subscribe_side_effect_free: true,
                disclose_ok: true,
                source_read_ok: true,
                fork_independent_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
            },
        )
        .unwrap();
    let caps = core
        .harness_refresh_capabilities(
            p,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: format!("refresh-{}", scope.scope_id),
                scope_id: scope.scope_id.clone(),
                harness_id: ENV.into(),
                selection: scope.selection,
            },
        )
        .unwrap()
        .capabilities;
    (
        PreviewSessionRoute {
            chat_id: chat_id.into(),
            scope_id: scope.scope_id,
            selection: scope.selection,
            harness_id: ENV.into(),
            mode: "new".into(),
            model_id: Some("m".into()),
            session_id: None,
            source_session_id: None,
            cutoff_id: None,
            material_ids: vec![],
        },
        caps,
    )
}
pub fn bound(
    core: &mut Core,
    p: &mut Probe,
    name: &str,
) -> (PreviewSessionRoute, HarnessCapabilities) {
    let chat = create(core, &user("local"), &mut Wire::default(), name);
    let (mut req, caps) = select(core, p, &chat.id);
    let intent = core
        .harness_register_intent(&chat.id, ENV, "new", None, None, &req.scope_id, None)
        .unwrap();
    let session = core
        .harness_bind_session(&intent, name, &format!("run-{name}"), true)
        .unwrap();
    req.mode = "resume".into();
    req.session_id = Some(session.id);
    (req, caps)
}
pub fn client(caps: &HarnessCapabilities) -> ClientObservation<'_> {
    ClientObservation {
        source_id: SOURCE,
        executable: Some(Path::new(HOST)),
        client_version: "1",
        protocol_version: "1",
        account_id: Some("account-local"),
        profile_id: "profile-local",
        generation: 1,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: Some(ModelObservation {
            capabilities_id: &caps.id,
            revision: caps.revision,
            model_id: "m",
            actions: ACTIONS,
        }),
    }
}
