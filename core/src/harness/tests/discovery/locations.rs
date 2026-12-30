//! H4. All file operations belong to the synthetic host, never to Core.
use super::{
    authority, code, facts_full, fresh, new_req, observation, page, Counter, MockPort, NOW,
};
use crate::harness::ClientObservation;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[test]
fn an_unresolved_or_ambiguous_allowlist_cannot_reuse_a_route() {
    let mut w = fresh();
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, grant) = authority(route.id);
    let core = w.core.with_ports(Counter::default(), Counter::default());
    let check = |path: &Path, second: &Path| {
        let mut client = observation();
        client.executable = Some(path);
        core.harness_discover(
            NOW,
            &w.scope,
            &[("vendorA", path), ("vendorA", second)],
            &client,
            Some((&scope, &grant)),
        )
        .unwrap()
    };
    let a = Path::new("/one/client");
    assert!(check(a, a).executable);
    let b = Path::new("/two/client");
    for result in [check(a, b), check(b, a)] {
        assert!(!result.executable && result.actions.is_empty());
    }
    for name in [
        "/bin/./client",
        "/bin/client/",
        "/bin//client",
        "/bin/../client",
        "/bin/x\0client",
        "client",
    ] {
        let path = Path::new(name);
        assert!(!check(path, path).installed, "{name}");
    }
    assert_eq!((core.pool.0, core.wire.0), (0, 0));
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "h4-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        for name in ["one", "two"] {
            fs::create_dir(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("client"), b"synthetic data only").unwrap();
        }
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn inventory_groups_aliases_by_verified_installation_and_profile_only() {
    let dir = Fixture::new();
    let a = dir.0.join("one/client");
    let b = dir.0.join("two/client");
    let first = ClientObservation {
        executable: Some(&a),
        ..observation()
    };
    let second = ClientObservation {
        executable: Some(&b),
        ..observation()
    };
    let profile = ClientObservation {
        profile_id: "profile2",
        executable: Some(&a),
        ..observation()
    };
    let allowed = [("vendorA", a.as_path()), ("vendorA", b.as_path())];
    let input = [
        first.at_location(&a, "file1", "package"),
        first.at_location(&a, "file1", "package"),
        second.at_location(&b, "file2", "manifest"),
        profile.at_location(&a, "file1", "package"),
    ];
    let entries = ClientObservation::installation_candidates(&allowed, &input);
    assert_eq!(entries.len(), 4);
    assert_eq!(
        entries.iter().map(|e| e.duplicate_of()).collect::<Vec<_>>(),
        [None, Some(0), None, None]
    );
    assert_eq!(entries[0].installation_id(), Some("file1"));
    assert_eq!(entries[2].installation_id(), Some("file2"));
    assert_eq!(entries[2].version_source(), Some("manifest"));
    // Even an exact match under another source grants no trust.
    let outside = [("vendorB", a.as_path()), ("vendorA", b.as_path())];
    let entries = ClientObservation::installation_candidates(&outside, &input);
    assert!(!entries[0].missing() && entries[0].installation_id().is_none());
    assert_eq!(entries[2].installation_id(), Some("file2"));
}

#[test]
fn conflicting_observations_do_not_leave_a_usable_alias() {
    let dir = Fixture::new();
    let a = dir.0.join("one/client");
    let b = dir.0.join("two/client");
    let alias = dir.0.join("alias");
    let first = ClientObservation {
        executable: Some(&a),
        ..observation()
    };
    let second = ClientObservation {
        executable: Some(&b),
        ..observation()
    };
    let allowed = [("vendorA", a.as_path()), ("vendorA", b.as_path())];
    let drift = [
        first.at_location(&alias, "file1", "package"),
        first.at_location(&a, "file1", "package"),
        second.at_location(&alias, "file2", "package"),
    ];
    for rows in [drift, [drift[2], drift[1], drift[0]]] {
        let entries = ClientObservation::installation_candidates(&allowed, &rows);
        assert!(entries
            .iter()
            .all(|e| e.installation_id().is_none() && e.duplicate_of().is_none()));
    }
    let conflict = [
        first.at_location(&a, "file1", "package"),
        first.at_location(&a, "file2", "package"),
    ];
    let entries = ClientObservation::installation_candidates(&allowed, &conflict);
    assert!(entries.iter().all(|e| e.installation_id().is_none()));
    for (id, source) in [("", "package"), ("file1", ""), ("file1", "/private/path")] {
        let input = [first.at_location(&a, id, source)];
        assert_eq!(
            ClientObservation::installation_candidates(&allowed, &input)[0].installation_id(),
            None
        );
    }
}

#[test]
fn only_the_installation_behind_the_catalog_can_report_actions() {
    let dir = Fixture::new();
    let a = dir.0.join("one/client");
    let b = dir.0.join("two/client");
    let allowed = [("vendorA", a.as_path()), ("vendorA", b.as_path())];
    let mut w = fresh();
    w.scope = w
        .core
        .harness_select_scope("W", "A", None, facts_full())
        .unwrap();
    let first = model_for(Some(&a), "hcaps-2");
    let second = model_for(Some(&b), "hcaps-2");
    let entries = ClientObservation::installation_candidates(
        &allowed,
        &[
            first.at_location(&a, "file1", "manifest"),
            second.at_location(&b, "file2", "manifest"),
        ],
    );
    let changes = w.core.db.total_changes();
    let mut selected = w
        .core
        .harness_pin_installation(NOW, &w.scope, &entries[0])
        .unwrap();
    let mut other = w
        .core
        .harness_pin_installation(NOW, &w.scope, &entries[1])
        .unwrap();
    assert_eq!(w.core.db.total_changes(), changes);
    let mut reply = page(&w.scope, &facts_full(), 1, 1);
    reply.evidence_id = selected.evidence_id().into();
    let mut port = MockPort {
        page: Some(reply),
        ..Default::default()
    };
    let caps = w.refresh(&mut port, "first").unwrap().capabilities;
    assert_eq!(caps.id, "hcaps-2");
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, grant) = authority(route.id);
    let permit = Some((&scope, &grant));
    let mut core = w.core.with_ports(Counter::default(), Counter::default());
    let changes = core.db.total_changes();
    let ready = core
        .harness_discover_installation(NOW, &mut selected, &entries[0], permit)
        .unwrap();
    assert!(ready.executable);
    assert_eq!(ready.actions, ["new", "send"]);
    assert!(!format!("{ready:?}").contains(dir.0.to_str().unwrap()));
    assert!(core
        .harness_discover_installation(NOW, &mut other, &entries[1], permit)
        .is_err());
    let legacy = core
        .harness_discover(NOW, &w.scope, &allowed[1..], &second, permit)
        .unwrap();
    assert!(!legacy.executable && legacy.actions.is_empty());
    assert!(core
        .harness_pin_installation(NOW, &w.scope, &entries[1])
        .is_err());
    let read = core
        .harness_discover_installation(NOW, &mut selected, &entries[0], None)
        .unwrap();
    assert!(read.readable && !read.executable);
    assert_eq!(core.db.total_changes(), changes);
    core.harness_revoke_read_grant("g1").unwrap();
    let denied = core.harness_discover_installation(NOW, &mut selected, &entries[0], permit);
    assert_eq!(denied.unwrap_err().code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!((core.pool.0, core.wire.0, port.catalog_calls), (0, 0, 1));
}

#[test]
fn changes_require_reselection_even_if_the_original_file_returns() {
    let dir = Fixture::new();
    let a = dir.0.join("one/client");
    let b = dir.0.join("two/client");
    let allowed = [
        ("vendorA", a.as_path()),
        ("vendorA", b.as_path()),
        ("vendorB", a.as_path()),
    ];
    let mut w = fresh();
    w.scope = w
        .core
        .harness_select_scope("W", "A", None, facts_full())
        .unwrap();
    let client = ClientObservation {
        executable: Some(&a),
        ..observation()
    };
    let original = ClientObservation::installation_candidates(
        &allowed,
        &[client.at_location(&a, "file1", "package")],
    );
    let changes = w.core.db.total_changes();
    for field in [
        "source",
        "account",
        "profile",
        "version",
        "protocol",
        "origin",
        "id",
        "missing",
        "moved",
        "generation",
    ] {
        let mut pin = w
            .core
            .harness_pin_installation(NOW, &w.scope, &original[0])
            .unwrap();
        let mut changed = ClientObservation {
            executable: Some(&a),
            ..observation()
        };
        let mut id = "file1";
        let mut source = "package";
        match field {
            "source" => changed.source_id = "vendorB",
            "account" => changed.account_id = Some("account2"),
            "profile" => changed.profile_id = "profile2",
            "version" => changed.client_version = "c2",
            "protocol" => changed.protocol_version = "v2",
            "origin" => source = "manifest",
            "id" => id = "replacement",
            "missing" => changed.executable = None,
            "moved" => changed.executable = Some(&b),
            _ => changed.generation += 1,
        }
        let entry = ClientObservation::installation_candidates(
            &allowed,
            &[changed.at_location(&a, id, source)],
        );
        let result = w
            .core
            .harness_discover_installation(NOW, &mut pin, &entry[0], None);
        if let Ok(view) = result {
            assert!(
                !view.authenticated
                    && !view.readable
                    && !view.executable
                    && view.actions.is_empty(),
                "{field}"
            );
        }
        assert!(
            w.core
                .harness_discover_installation(NOW, &mut pin, &original[0], None)
                .is_err(),
            "{field}"
        );
    }
    assert_eq!(w.core.db.total_changes(), changes);
}

#[cfg(unix)]
fn observe_link(link: &Path) -> (Option<PathBuf>, String) {
    use std::os::unix::fs::MetadataExt;
    let resolved = link.canonicalize().ok();
    let id = fs::metadata(link)
        .map(|m| format!("file-{}", m.ino()))
        .unwrap_or_default();
    (resolved, id)
}

fn model_for<'a>(real: Option<&'a Path>, caps: &'a str) -> ClientObservation<'a> {
    let mut client = ClientObservation {
        executable: real,
        ..observation()
    };
    client.model.as_mut().unwrap().capabilities_id = caps;
    client
}

#[cfg(unix)]
#[test]
fn dangling_link_and_same_version_replacement_lose_old_capabilities_and_grant() {
    use std::os::unix::fs::symlink;
    let dir = Fixture::new();
    let target = dir.0.join("one/client");
    let link = dir.0.join("explicit-client");
    symlink(&target, &link).unwrap();
    let allowed = [("vendorA", target.as_path())];
    let mut w = fresh();
    let mut port = MockPort::default();
    let mut old = None;
    for step in ["broken", "replacement", "recovered"] {
        w.scope = w
            .core
            .harness_select_scope("W", "A", None, facts_full())
            .unwrap();
        let (real, id) = observe_link(&link);
        let real = real.unwrap();
        let client = ClientObservation {
            executable: Some(&real),
            model: None,
            ..observation()
        };
        let entries = ClientObservation::installation_candidates(
            &allowed,
            &[
                client.at_location(&link, &id, "manifest"),
                client.at_location(&target, &id, "manifest"),
            ],
        );
        assert_eq!(entries[1].duplicate_of(), Some(0));
        let mut pin = w
            .core
            .harness_pin_installation(NOW, &w.scope, &entries[0])
            .unwrap();
        let mut reply = page(&w.scope, &facts_full(), 1, 1);
        reply.evidence_id = pin.evidence_id().into();
        port.page = Some(reply);
        let caps = w.refresh(&mut port, step).unwrap().capabilities;
        let current = model_for(Some(&real), &caps.id);
        let entries = ClientObservation::installation_candidates(
            &allowed,
            &[current.at_location(&link, &id, "manifest")],
        );
        let route = w
            .preview(&new_req(&w.scope, Some("m7")))
            .unwrap()
            .route
            .unwrap();
        let (mut scope, mut grant) = authority(route.id);
        scope.id = format!("scope-{step}");
        grant.scope_id = scope.id.clone();
        grant.id = format!("grant-{step}");
        let changes = w.core.db.total_changes();
        if let Some((prior, permission)) = &old {
            let check = w
                .core
                .harness_discover_installation(
                    NOW,
                    &mut pin,
                    &entries[0],
                    Some((prior, permission)),
                )
                .unwrap();
            assert!(check.readable && !check.executable);
        }
        let permit = Some((&scope, &grant));
        let check = w
            .core
            .harness_discover_installation(NOW, &mut pin, &entries[0], permit)
            .unwrap();
        assert!(check.executable && check.readable);
        assert_eq!(check.capabilities_id.as_deref(), Some(caps.id.as_str()));
        if step != "recovered" {
            // Hold the original inode so the fixture can't accidentally reuse it.
            fs::rename(&target, dir.0.join(step)).unwrap();
            if step == "replacement" {
                fs::write(&target, b"replacement, same version").unwrap();
            }
            let (resolved, next_id) = observe_link(&link);
            let changed = model_for(resolved.as_deref(), &caps.id);
            assert_ne!(next_id, id);
            let input = [changed.at_location(&link, &next_id, "manifest")];
            let rejected = ClientObservation::installation_candidates(&allowed, &input);
            assert_eq!(rejected[0].missing(), step == "broken");
            let err = w
                .core
                .harness_discover_installation(NOW, &mut pin, &rejected[0], permit)
                .unwrap_err();
            assert_eq!(
                err.code,
                if step == "broken" {
                    code::CAPABILITY_MISSING
                } else {
                    code::REVISION_MISMATCH
                }
            );
            assert!(!format!("{err:?}").contains(dir.0.to_str().unwrap()));
            if step == "broken" {
                fs::rename(dir.0.join(step), &target).unwrap();
            }
            assert!(w
                .core
                .harness_discover_installation(NOW, &mut pin, &entries[0], permit)
                .is_err());
        }
        old = Some((scope, grant));
        assert_eq!(w.core.db.total_changes(), changes);
    }
    assert_eq!(
        (port.catalog_calls, port.inspect_calls, port.subscribe_calls),
        (3, 0, 0)
    );
}
