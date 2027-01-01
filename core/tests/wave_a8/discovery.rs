//! Synthetic host evidence. Pin before the first catalog read.
use crate::{fixture::*, ports::Catalog};
use handoff::api::harness::{Harness, RefreshHarnessCapabilities};
use records::{compose::SessionPrincipal, harness::*, Core};
use std::path::Path;

struct Pinned<'a>(&'a str, Catalog);

impl HarnessPort for Pinned<'_> {
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage> {
        let mut page = self.1.read_catalog(request)?;
        page.evidence_id = self.0.into();
        page.model_ids = vec!["A".into()];
        Some(page)
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected history")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected release")
    }
}

pub fn discover(core: &mut Core, s: &SessionPrincipal, chat: &str, client: &str) -> Directory {
    let id = s.profile_id();
    core.harness_register(
        &Harness {
            id: id.into(),
            revision: 1,
            display_name: client.into(),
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
                source_read_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
                ..Default::default()
            },
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: format!("read-{id}"),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: id.into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    let path = Path::new("/synthetic").join(client);
    let allowed = [(s.source_id(), path.as_path())];
    let observation = ClientObservation {
        source_id: s.source_id(),
        executable: Some(&path),
        client_version: "1",
        protocol_version: "1",
        account_id: Some(s.account_id()),
        profile_id: id,
        generation: choice.generation,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: None,
    };
    let missing = ClientObservation {
        executable: None,
        model: None,
        ..observation
    };
    let absent = ClientObservation::installation_candidates(
        &allowed,
        &[missing.at_location(&path, id, "manifest")],
    );
    assert!(absent[0].missing());
    assert!(core
        .harness_pin_installation(NOW, &choice, &absent[0])
        .is_err());
    let found = ClientObservation::installation_candidates(
        &allowed,
        &[observation.at_location(&path, id, "manifest")],
    );
    let mut pin = core
        .harness_pin_installation(NOW, &choice, &found[0])
        .unwrap();
    let mut port = Pinned(pin.evidence_id(), Catalog::default());
    let caps = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "catalog".into(),
                harness_id: id.into(),
                scope_id: choice.scope_id.clone(),
                selection: choice.selection,
            },
        )
        .unwrap()
        .capabilities;
    let [read] = port.1.reads.as_slice() else {
        panic!("expected one catalog read")
    };
    assert_eq!(read.source_id, s.source_id());
    assert_eq!(read.profile_id, id);
    assert_eq!(read.account_id, s.account_id());
    assert_eq!(read.generation, choice.generation);
    assert_eq!(caps.model_ids, ["A"]);
    let selected = ClientObservation {
        model: Some(ModelObservation {
            capabilities_id: &caps.id,
            revision: caps.revision,
            model_id: "A",
            actions: &["send", "new"],
        }),
        ..observation
    };
    let verified = ClientObservation::installation_candidates(
        &allowed,
        &[selected.at_location(&path, id, "manifest")],
    );
    let view = core
        .harness_discover_installation(NOW, &mut pin, &verified[0], None)
        .unwrap();
    assert!(view.installed && view.authenticated && view.readable && !view.executable);
    assert_eq!(view.model_id.as_deref(), Some("A"));
    assert!(view.actions.iter().any(|a| a == "send"));
    assert_eq!(view.scope, choice);
    Directory {
        caps,
        selection: choice.selection,
        generation: choice.generation,
    }
}
