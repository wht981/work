//! P3 · 只给 Core 注入手选端口，关闭后只读核对同一临时库。
use handoff::api::files::{BrowseMaterials, RegisterMaterial, RevokeSource};
use records::compose::SessionPrincipal;
use records::materials::{
    events, Failure, RegisterOutcome, SelectionPort, SelectionSnapshot, KIND_BINARY, KIND_TEXT,
};
use records::Core;
use rusqlite::{Connection, OpenFlags};
use std::{cell::Cell, fs, path::PathBuf};

const NOW: i64 = 1_798_156_800;

struct Fixture {
    dir: PathBuf,
    user: SessionPrincipal,
    resolutions: Cell<usize>,
}

impl Fixture {
    fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-p3-{case}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            user: SessionPrincipal::for_user(
                "reader",
                "local",
                "account",
                "profile",
                "archive",
                "scope",
                &["read", "write"],
            ),
            resolutions: Cell::new(0),
        }
    }

    fn open(&self) -> Core {
        Core::open(&self.dir.join("records.sqlite")).unwrap()
    }

    fn inspect(&self, expected_versions: i64, expected_requests: i64, retained: i64) {
        let db = Connection::open_with_flags(
            self.dir.join("records.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        for (table, expected) in [
            ("files_sources", 1),
            ("files_materials", 1),
            ("files_versions", expected_versions),
            ("files_requests", expected_requests),
            ("files_lookups", 0),
            ("files_disclosures", 0),
        ] {
            let count: i64 = db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, expected, "{table}");
        }
        let bodies: i64 = db
            .query_row("SELECT count(content) FROM files_versions", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(bodies, retained);
        let history = events(&db).unwrap();
        assert_eq!(history.len() as i64, expected_versions + 1);
        assert_eq!(history[0].kind, "SourceChanged");
        for (i, event) in history[1..].iter().enumerate() {
            assert_eq!(event.kind, "MaterialVersionObserved");
            let owner: (String, String) = db.query_row(
                "SELECT m.id, v.id FROM files_versions v JOIN files_materials m ON v.material_id=m.id
                 WHERE m.source_id=?1 AND v.seq=?2",
                (&history[0].object_id, i as i64 + 1),
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).unwrap();
            assert_eq!(event.object_id, owner.0);
            assert_eq!(event.payload["versionId"], owner.1);
            assert_eq!(event.revision, i as i64 + 1);
        }
    }

    fn register(&self, core: &Core, req: &RegisterMaterial) -> RegisterOutcome {
        core.compose_materials_register_material(&self.user, NOW, req, self)
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

impl SelectionPort for Fixture {
    fn resolve(&self, actor: &str, id: &str) -> Option<SelectionSnapshot> {
        assert_eq!(actor, self.user.actor_id());
        self.resolutions.set(self.resolutions.get() + 1);
        let (seq, kind, content) = match id {
            "first" => (1, KIND_TEXT, Some("甲😀尾".into())),
            "second" => (2, KIND_TEXT, Some("甲乙丙尾".into())),
            "binary" => (1, KIND_BINARY, None),
            "unreadable" => (2, KIND_TEXT, None),
            "large" => (3, KIND_TEXT, Some("😀".repeat(262_144) + "!")),
            "unknown" => return None,
            _ => panic!("unexpected selection"),
        };
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "picked".into(),
            account_id: self.user.account_id().into(),
            host_id: Some("host".into()),
            root_id: "root".into(),
            object_id: "doc".into(),
            content_id: format!("content-{id}"),
            kind: kind.into(),
            content,
            seq,
            observed_at: format!("2026-12-25T00:00:0{seq}Z"),
        })
    }
}

fn request(id: &str) -> RegisterMaterial {
    RegisterMaterial {
        request_id: format!("register-{id}"),
        selection_id: id.into(),
        source_id: None,
        expected_revision: None,
    }
}

#[test]
fn p3_c03_normal() {
    let f = Fixture::new("normal");
    let core = f.open();
    let first = f.register(&core, &request("first"));
    let mut req = request("second");
    req.source_id = Some(first.source.id.clone());
    req.expected_revision = Some(first.source.revision);
    let second = f.register(&core, &req);
    assert_eq!(first.material.id, second.material.id);
    assert_eq!(second.material.revision, 2);
    assert_ne!(first.version.id, second.version.id);
    drop(core);

    let core = f.open();
    let replay = f.register(&core, &request("first"));
    assert!(replay.replayed && !replay.changed);
    assert_eq!(replay.version, first.version);
    assert_eq!(replay.source, first.source);
    let mut repeat = req.clone();
    repeat.request_id = "same-fact".into();
    let duplicate = f.register(&core, &repeat);
    assert!(!duplicate.replayed && !duplicate.changed);
    assert_eq!(duplicate.version, second.version);
    req.selection_id = "first".into();
    assert!(matches!(
        core.compose_materials_register_material(&f.user, NOW, &req, &f),
        Err(Failure::Conflict(_))
    ));
    let query = BrowseMaterials {
        source_id: first.source.id.clone(),
        material_id: None,
        version_ids: Some(vec![second.version.id.clone(), first.version.id.clone()]),
    };
    let view = core
        .compose_materials_browse_materials(&f.user, NOW, &query)
        .unwrap();
    assert_eq!(view.source, first.source);
    assert_eq!(view.materials.len(), 1);
    assert_eq!(view.materials[0].material, second.material);
    assert!(view.materials[0].retained && view.missing.is_empty());
    let diff = view.diff.unwrap();
    assert_eq!(diff.from_version_id, second.version.id);
    assert_eq!(diff.to_version_id, first.version.id);
    assert_eq!((diff.added, diff.removed, diff.equal), (1, 2, false));
    assert_eq!(f.resolutions.get(), 3);
    drop(core);
    f.inspect(2, 3, 2);
}

#[test]
fn p3_c03_reject() {
    let f = Fixture::new("reject");
    let core = f.open();
    let denied = f.user.clone().without_permission("write");
    assert!(matches!(
        core.compose_materials_register_material(&denied, NOW, &request("first"), &f),
        Err(Failure::Denied)
    ));
    assert_eq!(f.resolutions.get(), 0);
    assert!(matches!(
        core.compose_materials_register_material(&f.user, NOW, &request("unknown"), &f),
        Err(Failure::Missing(_))
    ));
    let binary = f.register(&core, &request("binary"));
    let unreadable = f.register(&core, &request("unreadable"));
    let large = f.register(&core, &request("large"));
    drop(core);
    f.inspect(3, 3, 0);

    let core = f.open();
    let mut query = BrowseMaterials {
        source_id: binary.source.id.clone(),
        material_id: Some(binary.material.id.clone()),
        version_ids: None,
    };
    for (version, reason) in [
        (&binary.version, "二进制"),
        (&unreadable.version, "未留存"),
        (&large.version, "超限"),
    ] {
        query.version_ids = Some(vec![version.id.clone(), "absent".into()]);
        let view = core
            .compose_materials_browse_materials(&f.user, NOW, &query)
            .unwrap();
        assert_eq!(view.source, binary.source);
        assert_eq!(view.materials[0].versions, std::slice::from_ref(version));
        assert!(!view.materials[0].retained && view.diff.is_none());
        assert_eq!(view.missing.len(), 2);
        assert!(view.missing[0].contains(&version.id) && view.missing[0].contains(reason));
        assert_eq!(view.missing[1], "absent");
    }
    let denied = f.user.clone().without_permission("read");
    assert!(matches!(
        core.compose_materials_browse_materials(&denied, NOW, &query),
        Err(Failure::Denied)
    ));
    let revoke = RevokeSource {
        request_id: "revoke".into(),
        source_id: binary.source.id,
        expected_revision: 1,
    };
    core.compose_materials_revoke_source(&f.user, NOW, &revoke)
        .unwrap();
    drop(core);
    let core = f.open();
    assert!(matches!(
        core.compose_materials_register_material(&f.user, NOW, &request("binary"), &f),
        Err(Failure::Revoked)
    ));
    let view = core
        .compose_materials_browse_materials(&f.user, NOW, &query)
        .unwrap();
    assert_eq!(view.source.state, "revoked");
    assert!(view.diff.is_none() && view.missing[0].contains("撤回"));
    assert_eq!(f.resolutions.get(), 4);
}
