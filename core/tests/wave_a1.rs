//! Passive installation discovery through the public Harness entry points.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

use fixture::{Scratch, EXP, NOW};
use handoff::api::harness::Harness;
use records::{
    harness::{ClientObservation, ReadGrantInput, ScopeFacts, ScopeSnapshot},
    Core,
};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};

fn client(target: Option<&Path>) -> ClientObservation<'_> {
    ClientObservation {
        source_id: "kimi-code",
        executable: target,
        client_version: "1",
        protocol_version: "1",
        account_id: Some("account"),
        profile_id: "profile",
        generation: 1,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: None,
    }
}

#[test]
fn a_final_target_cannot_also_be_an_alias_for_another_installation() {
    let a = Path::new("/fixture/first");
    let b = Path::new("/fixture/second");
    let alias = Path::new("/fixture/link");
    let first = client(Some(a));
    let second = client(Some(b));
    let allowed = [("kimi-code", a), ("kimi-code", b)];
    let rows = [
        first.at_location(alias, "one", "manifest"),
        second.at_location(a, "two", "manifest"),
    ];
    for input in [rows, [rows[1], rows[0]]] {
        let entries = ClientObservation::installation_candidates(&allowed, &input);
        assert!(entries
            .iter()
            .all(|entry| entry.installation_id().is_none()));
    }
}

fn select(core: &mut Core) -> ScopeSnapshot {
    core.harness_select_scope(
        "chat",
        "env",
        None,
        ScopeFacts {
            online: true,
            compatible: true,
            bounded: true,
            ..Default::default()
        },
    )
    .unwrap()
}

fn setup(db: &Scratch) -> (Core, ScopeSnapshot) {
    let mut core = db.open();
    core.harness_register(
        &Harness {
            id: "env".into(),
            revision: 1,
            display_name: "same".into(),
            source_id: "kimi-code".into(),
            account_id: "account".into(),
            profile_id: "profile".into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read".into(),
        source_id: "kimi-code".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    let scope = select(&mut core);
    (core, scope)
}

fn executable(path: &Path) {
    fs::write(path, b"#!/bin/sh\necho started >> \"${0%/*}/starts\"\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn assert_passive(db: &Scratch) {
    let root = db.0.parent().unwrap();
    assert!(!root.join("starts").try_exists().unwrap());
    assert!(!root
        .join("Kimi.app/Contents/MacOS/starts")
        .try_exists()
        .unwrap());
    assert_eq!(db.count("SELECT count(*) FROM harness_read_log"), 0);
    assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}

#[test]
fn wave_a1_normal() {
    let db = Scratch::new();
    let root = db.0.parent().unwrap().canonicalize().unwrap();
    let app = root.join("Kimi.app");
    let launcher = app.join("Contents/MacOS/Kimi");
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    executable(&launcher);
    let link = root.join("kimi");
    symlink("Kimi.app/Contents/MacOS/Kimi", &link).unwrap();
    let allowed = [
        ("kimi-code", app.as_path()),
        ("kimi-code", launcher.as_path()),
    ];
    let (core, scope) = setup(&db);
    for path in [&app, &link] {
        let found = ClientObservation::resolve_installation(path, &allowed);
        assert!(found.is_application() && found.cli_path().is_none());
        assert!(found.installation_id().is_some());
        let claimed = client(Some(&launcher));
        let rows = [found.locate(&claimed, "manifest")];
        let entries = ClientObservation::installation_candidates(&allowed, &rows);
        assert!(core
            .harness_pin_installation(NOW, &scope, &entries[0])
            .is_err());
    }

    for source in ["codex", "opencode", "kimi-code"] {
        let path = root.join(source);
        executable(&path);
        let alias = root.join(format!("{source}-alias"));
        symlink(source, &alias).unwrap();
        let allowed = [(source, path.as_path())];
        let direct = ClientObservation::resolve_installation(&path, &allowed);
        let found = ClientObservation::resolve_installation(&alias, &allowed);
        assert_eq!(found.source_id(), Some(source));
        assert_eq!(found.cli_path(), Some(path.as_path()));
        assert!(!found.is_application());
        assert_eq!(direct.installation_id(), found.installation_id());
        let id = found.installation_id().unwrap();
        assert!(!id.contains(source) && !id.contains('/'));
        let observed = ClientObservation {
            source_id: source,
            ..client(found.cli_path())
        };
        let rows = [
            found.locate(&observed, "manifest"),
            direct.locate(&observed, "manifest"),
        ];
        let entries = ClientObservation::installation_candidates(&allowed, &rows);
        assert_eq!(entries[0].installation_id(), Some(id));
        assert_eq!(entries[1].duplicate_of(), Some(0));
        if source == "kimi-code" {
            let mut pin = core
                .harness_pin_installation(NOW, &scope, &entries[0])
                .unwrap();
            let view = core
                .harness_discover_installation(NOW, &mut pin, &entries[0], None)
                .unwrap();
            assert!(view.installed && view.authenticated && view.readable);
            assert!(!view.executable && view.actions.is_empty());
            assert!(!format!("{view:?}").contains(root.to_str().unwrap()));
        }
    }
    assert_passive(&db);
}

#[test]
fn wave_a1_reject() {
    let db = Scratch::new();
    let root = db.0.parent().unwrap().canonicalize().unwrap();
    let path = root.join("client");
    let alias = root.join("alias");
    let other = root.join("other");
    executable(&path);
    executable(&other);
    symlink(&path, &alias).unwrap();
    let allowed = [
        ("kimi-code", path.as_path()),
        ("kimi-code", other.as_path()),
    ];
    let first = ClientObservation::resolve_installation(&alias, &allowed);
    let observed = client(first.cli_path());
    let entries = ClientObservation::installation_candidates(
        &allowed,
        &[first.locate(&observed, "manifest")],
    );
    let (mut core, scope) = setup(&db);
    let pin = || {
        core.harness_pin_installation(NOW, &scope, &entries[0])
            .unwrap()
    };
    let mut moved = pin();
    let mut cached = pin();
    let mut replaced = pin();
    let mut downgraded = pin();
    let legacy = observed.at_location(&alias, first.installation_id().unwrap(), "manifest");
    let legacy = ClientObservation::installation_candidates(&allowed, &[legacy]);
    assert!(core
        .harness_discover_installation(NOW, &mut downgraded, &legacy[0], None)
        .is_err());

    fs::remove_file(&alias).unwrap();
    symlink(&other, &alias).unwrap();
    let changed = ClientObservation::resolve_installation(&alias, &allowed);
    let second = client(changed.cli_path());
    let rows = ClientObservation::installation_candidates(
        &allowed,
        &[changed.locate(&second, "manifest")],
    );
    assert!(rows[0].installation_id().is_some());
    assert!(core
        .harness_discover_installation(NOW, &mut moved, &rows[0], None)
        .is_err());
    fs::remove_file(&alias).unwrap();
    symlink(&path, &alias).unwrap();
    assert!(core
        .harness_discover_installation(NOW, &mut moved, &entries[0], None)
        .is_err());

    let replacement = root.join("replacement");
    executable(&replacement);
    fs::rename(replacement, &path).unwrap();
    let fresh = ClientObservation::resolve_installation(&alias, &allowed);
    assert_ne!(first.installation_id(), fresh.installation_id());
    assert_eq!(first.cli_path(), fresh.cli_path());
    let rows = ClientObservation::installation_candidates(
        &allowed,
        &[fresh.locate(&observed, "manifest")],
    );
    assert!(core
        .harness_pin_installation(NOW, &scope, &entries[0])
        .is_err());
    assert!(core
        .harness_discover_installation(NOW, &mut cached, &entries[0], None)
        .is_err());
    let err = core
        .harness_discover_installation(NOW, &mut replaced, &rows[0], None)
        .unwrap_err();
    assert_eq!(err.code, handoff::api::code::REVISION_MISMATCH);
    assert!(!format!("{err:?}").contains(root.to_str().unwrap()));
    let scope = select(&mut core);
    let mut new_pin = core
        .harness_pin_installation(NOW, &scope, &rows[0])
        .unwrap();
    assert!(
        core.harness_discover_installation(NOW, &mut new_pin, &rows[0], None)
            .unwrap()
            .readable
    );
    // In-place update: same inode and length, with a deterministic mtime change.
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    assert!(core
        .harness_discover_installation(NOW, &mut new_pin, &rows[0], None)
        .is_err());
    assert_passive(&db);
}

#[test]
fn unknown_ambiguous_or_unusable_paths_cannot_supply_a_cli() {
    let db = Scratch::new();
    let root = db.0.parent().unwrap().canonicalize().unwrap();
    let path = root.join("client");
    let alias = root.join("alias");
    symlink(&path, &alias).unwrap();
    let allowed = [("kimi-code", path.as_path())];
    let unavailable = |p: &Path, list: &[(&str, &Path)]| {
        let found = ClientObservation::resolve_installation(p, list);
        assert!(found.source_id().is_none() && found.installation_id().is_none());
        assert!(!found.is_application() && found.cli_path().is_none());
    };
    unavailable(&alias, &allowed);
    fs::write(&path, b"inert").unwrap();
    unavailable(&path, &allowed);
    unavailable(&root, &[("kimi-code", &root)]);
    executable(&path);
    unavailable(&alias, &[]);
    unavailable(&alias, &[allowed[0], ("codex", &path)]);
    unavailable(&alias, &[allowed[0], ("codex", &alias)]);
    unavailable(Path::new("client"), &allowed);
    unavailable(&root.join("./client"), &allowed);
    let wrong = ClientObservation::resolve_installation(&alias, &[("codex", &path)]);
    let observed = client(Some(&path));
    let rows = ClientObservation::installation_candidates(
        &allowed,
        &[wrong.locate(&observed, "manifest")],
    );
    assert!(rows[0].installation_id().is_none());
    let found = ClientObservation::resolve_installation(&alias, &allowed);
    let rows = ClientObservation::installation_candidates(
        &[allowed[0], ("codex", &path)],
        &[found.locate(&observed, "manifest")],
    );
    assert!(rows[0].installation_id().is_none());
    assert!(!root.join("starts").try_exists().unwrap());
}
