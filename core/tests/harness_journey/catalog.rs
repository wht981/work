//! The host supplies a synthetic resolved path. No PATH, home or binary probes.
use super::{
    fixture::*,
    ports::{Catalog, Wire},
};
use handoff::api::harness::{PreviewSessionRoute, RefreshHarnessCapabilities};
use records::{harness::*, Core};
use std::{fs, path::Path};

fn each(mut check: impl FnMut(&mut Core, &Scratch, &ScopeSnapshot, &ClientObservation<'_>, &Path)) {
    for name in ["codex", "opencode", "kimi-code"] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut wire = Wire::default();
        let s = user(name);
        let chat = create(&core, &s, &mut wire, "same");
        let dir = directory(&mut core, &s, &chat, &mut Catalog::default());
        let scope = ScopeSnapshot {
            scope_id: dir.caps.scope_id.clone(),
            chat_id: chat.id,
            harness_id: dir.caps.harness_id.clone(),
            selection: dir.selection,
            generation: dir.generation,
            location_id: None,
        };
        let root = db.0.parent().unwrap();
        let path = root.join(name);
        fs::write(&path, b"inert").unwrap();
        let client = ClientObservation {
            source_id: s.source_id(),
            executable: Some(&path),
            client_version: "1",
            protocol_version: "1",
            account_id: Some(s.account_id()),
            profile_id: s.profile_id(),
            generation: scope.generation,
            online: true,
            verified_at: NOW,
            expires_at: EXP,
            model: Some(ModelObservation {
                capabilities_id: &dir.caps.id,
                revision: dir.caps.revision,
                model_id: "A",
                actions: &["new", "send"],
            }),
        };
        check(&mut core, &db, &scope, &client, &path);
        assert_eq!(wire.counts(), [0; 4]);
        assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
        assert_eq!(db.count("SELECT count(*) FROM dispatch_grant"), 0);
    }
}

#[test]
fn h4_normal() {
    each(|core, db, scope, client, path| {
        let allowed = [(client.source_id, path)];
        let found = core
            .harness_discover(NOW, scope, &allowed, client, None)
            .unwrap();
        assert!(found.installed && found.authenticated && found.readable && !found.executable);
        assert_eq!(found.harness.source_id, client.source_id);
        assert_eq!(found.harness.profile_id, client.profile_id);
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
    });
}

#[test]
fn h4_reject() {
    each(|core, db, scope, c, path| {
        let other = path.parent().unwrap().join("second");
        fs::create_dir(&other).unwrap();
        let duplicate = other.join(path.file_name().unwrap());
        fs::write(&duplicate, b"inert").unwrap();
        let allowed = [(c.source_id, path), ("other", &duplicate)];
        for (exe, source, version) in [
            (Some(duplicate.as_path()), c.source_id, "1"),
            (Some(path), "other", "1"),
            (Some(path), c.source_id, "2"),
            (None, c.source_id, "1"),
        ] {
            let wrong = ClientObservation {
                executable: exe,
                source_id: source,
                client_version: version,
                model: None,
                ..*c
            };
            let found = core
                .harness_discover(NOW, scope, &allowed, &wrong, None)
                .unwrap();
            assert!(
                !found.installed && !found.authenticated && !found.readable && !found.executable
            );
            assert!(found.actions.is_empty());
        }
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
    });
}

fn request(s: &ScopeSnapshot) -> PreviewSessionRoute {
    PreviewSessionRoute {
        chat_id: s.chat_id.clone(),
        harness_id: s.harness_id.clone(),
        scope_id: s.scope_id.clone(),
        selection: s.selection,
        mode: "new".into(),
        model_id: Some("A".into()),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    }
}

#[test]
fn h5_normal() {
    each(|core, db, s, c, path| {
        let allowed = [(c.source_id, path)];
        let entries = core
            .harness_model_catalog(NOW, &s.chat_id, &allowed, &[(&s.harness_id, c)])
            .unwrap();
        assert_eq!(entries.len(), 1);
        let pick = core
            .harness_preview_model(NOW, &request(s), &allowed, c)
            .unwrap();
        let current = core
            .harness_check_model(NOW, &pick, &allowed, c, None)
            .unwrap();
        assert_eq!(entries[0], current);
        assert_eq!(current.model_id.as_deref(), Some("A"));
        assert_eq!(current.capability_revision, Some(1));
        assert!(!current.executable);
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 1);
    });
}

struct Update {
    revision: i64,
    complete: bool,
    reads: usize,
}
impl HarnessPort for Update {
    fn read_catalog(&mut self, r: &CatalogRequest) -> Option<CatalogPage> {
        self.reads += 1;
        Some(CatalogPage {
            scope_key: r.scope_key.clone(),
            generation: r.generation,
            revision: self.revision,
            complete: self.complete,
            missing: (!self.complete).then(|| "page".into()),
            model_ids: vec!["B".into()],
            actions: vec!["new".into(), "send".into()],
            evidence_id: "changed".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspect")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscribe")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected release")
    }
}

#[test]
fn h5_reject() {
    for (revision, complete) in [(1, true), (2, false), (2, true)] {
        each(|core, db, s, c, path| {
            let allowed = [(c.source_id, path)];
            let pick = core
                .harness_preview_model(NOW, &request(s), &allowed, c)
                .unwrap();
            let wrong = ClientObservation {
                account_id: Some("other"),
                model: c.model.as_ref().map(|m| ModelObservation { ..*m }),
                ..*c
            };
            assert!(core
                .harness_check_model(NOW, &pick, &allowed, &wrong, None)
                .is_err());
            assert!(core
                .harness_check_model(EXP, &pick, &allowed, c, None)
                .is_err());
            let req = RefreshHarnessCapabilities {
                request_id: "late".into(),
                scope_id: s.scope_id.clone(),
                selection: s.selection,
                harness_id: s.harness_id.clone(),
            };
            let mut port = Update {
                revision,
                complete,
                reads: 0,
            };
            for _ in 0..2 {
                let result = core.harness_refresh_capabilities(&mut port, NOW, &req);
                if revision == 1 {
                    assert_eq!(
                        result.unwrap_err().code,
                        handoff::api::code::REVISION_MISMATCH
                    );
                } else {
                    let caps = result.unwrap().capabilities;
                    assert_eq!(caps.complete, complete);
                    assert_eq!(caps.model_ids, ["B"]);
                }
                assert!(core
                    .harness_check_model(NOW, &pick, &allowed, c, None)
                    .is_err());
                assert!(core
                    .harness_preview_model(NOW, &request(s), &allowed, c)
                    .is_err());
            }
            assert_eq!(port.reads, 1);
            assert_eq!(db.count("SELECT count(*) FROM harness_route"), 1);
            assert_eq!(db.count("SELECT count(*) FROM harness_caps"), revision);
        });
    }
}
