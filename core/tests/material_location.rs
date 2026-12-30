//! P5 通过公开门面重开同一临时库。只有核实端和片段读取端使用合成替身。
use handoff::api::files::{
    InspectLocation, ReadMaterial, RegisterMaterial, RemoveReference, SelectReference, WorkLocation,
};
use handoff::api::project::{CreateProject, SetProjectLink};
use records::compose::{ScopeGrantFact, SessionPrincipal};
use records::materials::{
    DirFact, Failure, InspectReply, InspectRequest, LocationOutcome, PortResult, ReadOutcome,
    ReadReply, ReadRequest, SelectionPort, SelectionSnapshot, SourceReadPort,
};
use records::Core;
use rusqlite::Connection;
use std::cell::Cell;
use std::path::PathBuf;

#[path = "material_location/grants.rs"]
mod grant_tests;
#[path = "material_location/participation.rs"]
mod participation;

const NOW: i64 = 1_798_156_800;

struct Database(PathBuf);
impl Database {
    fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-p5-{}-{case}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir.join("work.sqlite"))
    }

    fn open(&self) -> Core {
        Core::open(&self.0).unwrap()
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

#[derive(Default)]
struct Files<'a> {
    inspections: Cell<usize>,
    reads: Cell<usize>,
    during_inspect: Option<&'a dyn Fn()>,
    during_read: Option<&'a dyn Fn()>,
}

impl SelectionPort for Files<'_> {
    fn resolve(&self, actor: &str, id: &str) -> Option<SelectionSnapshot> {
        assert_eq!((actor, id), ("alice", "pick"));
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "manual".into(),
            account_id: "account".into(),
            root_id: "root".into(),
            host_id: Some("host-a".into()),
            object_id: "notes/a.txt".into(),
            content_id: "content-a".into(),
            kind: "text".into(),
            content: Some("甲😀乙".into()),
            seq: 1,
            observed_at: "2026-12-25T00:00:00Z".into(),
        })
    }
}

impl SourceReadPort for Files<'_> {
    fn inspect(&self, req: &InspectRequest) -> PortResult<InspectReply> {
        self.inspections.set(self.inspections.get() + 1);
        assert_eq!(req.actor, "alice");
        assert_eq!(req.host_id, "host-a");
        assert_eq!(req.root_id, "root");
        assert_eq!(req.candidate_id, "docs");
        assert_eq!(req.scope_id, "scope");
        if let Some(change) = self.during_inspect {
            change();
        }
        Ok(InspectReply::Resolved(DirFact {
            host_id: req.host_id.clone(),
            root_id: req.root_id.clone(),
            directory_id: "docs".into(),
            root_path: "/work".into(),
            resolved_path: "/work/docs".into(),
            link_escaped: false,
            repository_id: None,
            worktree_id: None,
            worktree_fact: None,
        }))
    }

    fn read(&self, req: &ReadRequest) -> PortResult<ReadReply> {
        self.reads.set(self.reads.get() + 1);
        assert_eq!(req.actor, "alice");
        assert_eq!(req.host_id, "host-a");
        assert_eq!(req.root_id, "root");
        assert_eq!(req.directory_id, "docs");
        assert_eq!(req.relative_id, "notes/a.txt");
        assert_eq!(req.content_id, "content-a");
        assert_eq!((req.start, req.end), (Some(1), Some(3)));
        if let Some(change) = self.during_read {
            change();
        }
        Ok(ReadReply {
            text: "😀".into(),
            content_id: "content-a".into(),
        })
    }
}

fn owner() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "alice",
        "source",
        "account",
        "profile",
        "archive",
        "scope",
        &["read", "write", "external_read"],
    )
}

fn grants() -> [ScopeGrantFact; 1] {
    [ScopeGrantFact {
        scope_id: "scope".into(),
        host_id: "host-a".into(),
        root_id: "root".into(),
        directory_id: Some("docs".into()),
        revision: 1,
    }]
}

struct Selection {
    inspect: InspectLocation,
    read: ReadMaterial,
    material: String,
    version: String,
    location: WorkLocation,
}

fn select(core: &Core, files: &Files<'_>) -> Selection {
    select_with_project(core, files, |source, revision| {
        let project = core
            .compose_create_project(
                &owner(),
                &CreateProject {
                    request_id: "create".into(),
                    name: "项目".into(),
                    source_id: Some(source.into()),
                    source_revision: Some(revision),
                },
            )
            .unwrap();
        Some((project.id, project.revision))
    })
}

fn select_with_project(
    core: &Core,
    files: &Files<'_>,
    bind: impl FnOnce(&str, i64) -> Option<(String, i64)>,
) -> Selection {
    let writer = owner();
    let reg = core
        .compose_materials_register_material(
            &writer,
            NOW,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "pick".into(),
                source_id: None,
                expected_revision: None,
            },
            files,
        )
        .unwrap();
    let (project_id, project_revision) = bind(&reg.source.id, reg.source.revision).unzip();
    let selected = core
        .compose_materials_select_reference(
            &writer,
            NOW,
            &SelectReference {
                request_id: "select".into(),
                material_id: reg.material.id.clone(),
                version_id: reg.version.id.clone(),
                expected_revision: reg.material.revision,
                start: Some(1),
                end: Some(3),
            },
        )
        .unwrap();
    let inspect = InspectLocation {
        source_id: reg.source.id,
        source_revision: reg.source.revision,
        candidate_id: "docs".into(),
        scope_id: "scope".into(),
        project_id,
        harness_id: None,
    };
    let reader = writer.without_permission("write");
    let LocationOutcome::Verified(location) = core
        .compose_materials_inspect_location(
            &reader,
            NOW,
            "inspect",
            &inspect,
            &grants(),
            Some(files),
        )
        .unwrap()
    else {
        panic!("未核实位置")
    };
    assert_eq!(location.project_id, inspect.project_id);
    assert_eq!(location.project_revision, project_revision);
    let read = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: location.revision,
        reference_id: selected.reference.id,
        expected_revision: selected.reference.revision,
    };
    Selection {
        inspect,
        read,
        material: reg.material.id,
        version: reg.version.id,
        location,
    }
}

#[test]
fn p5_c05_normal() {
    let db = Database::new("normal");
    let files = Files::default();
    let selected = select(&db.open(), &files);
    let reader = owner().without_permission("write");
    for key in ["read", "read", "fresh"] {
        let core = db.open();
        let result = core
            .compose_materials_read_material(
                &reader,
                NOW,
                key,
                &selected.read,
                &grants(),
                Some(&files),
            )
            .unwrap();
        let ReadOutcome::Content(c) = result else {
            panic!("未返回获准片段")
        };
        assert_eq!(c.text, "😀");
        assert_eq!((c.start, c.end), (Some(1), Some(3)));
        assert_eq!(c.version.id, selected.version);
        assert_eq!(c.reference.reference.id, selected.read.reference_id);
        assert_eq!(c.content_id, "content-a");
        assert_eq!(
            core.compose_materials_remove_reference(
                &reader,
                NOW,
                &RemoveReference {
                    request_id: "remove".into(),
                    reference_id: selected.read.reference_id.clone(),
                    expected_revision: selected.read.expected_revision,
                }
            ),
            Err(Failure::Denied)
        );
    }
    assert_eq!((files.inspections.get(), files.reads.get()), (1, 2));
    let probe = Connection::open(&db.0).unwrap();
    let event: (String, i64) = probe
        .query_row(
            "SELECT object_id,revision FROM files_events WHERE kind='LocationChanged'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(event, (selected.location.id, selected.location.revision));
    let counts: (i64, i64, i64, i64) = probe
        .query_row(
            "SELECT (SELECT count(*) FROM files_lookups
                        WHERE action='ReadMaterial' AND result IS NOT NULL),
                    (SELECT count(*) FROM dispatch_grant),
                    (SELECT count(*) FROM files_disclosures),
                    (SELECT count(*) FROM files_events WHERE kind='LocationChanged')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(counts, (2, 0, 0, 1));
}

#[test]
fn p5_c05_reject() {
    revoke_while_reading();
    let db = Database::new("reject");
    let mut files = Files::default();
    let selected = select(&db.open(), &files);
    let reader = owner().without_permission("write");
    let core = db.open();
    let read = |key: &str,
                session: &SessionPrincipal,
                scope: &[ScopeGrantFact],
                port: &Files<'_>| {
        core.compose_materials_read_material(session, NOW, key, &selected.read, scope, Some(port))
    };
    assert!(matches!(
        read("saved", &reader, &grants(), &files),
        Ok(ReadOutcome::Content(_))
    ));
    let mut other = grants();
    other[0].host_id = "host-b".into();
    let expired = reader.clone().with_grant_expiry(1, NOW);
    let no_project_read = reader.clone().without_permission("read");
    for key in ["saved", "new"] {
        assert_eq!(
            read(key, &expired, &grants(), &files),
            Err(Failure::Expired)
        );
        assert_eq!(
            read(key, &no_project_read, &grants(), &files),
            Err(Failure::Denied)
        );
        assert_eq!(read(key, &reader, &other, &files), Err(Failure::Denied));
        assert_eq!(read(key, &reader, &[], &files), Err(Failure::Denied));
    }
    let mut outside = selected.inspect.clone();
    outside.candidate_id = "../docs".into();
    assert_eq!(
        core.compose_materials_inspect_location(
            &reader,
            NOW,
            "outside",
            &outside,
            &grants(),
            Some(&files)
        ),
        Err(Failure::Denied)
    );
    assert_eq!((files.inspections.get(), files.reads.get()), (1, 1));
    let unlink = || {
        let change = core
            .compose_set_project_link(
                &owner(),
                &SetProjectLink {
                    request_id: "unlink".into(),
                    project_id: selected.inspect.project_id.clone().unwrap(),
                    expected_revision: selected.location.project_revision.unwrap(),
                    target_kind: "Source".into(),
                    target_id: selected.inspect.source_id.clone(),
                    target_revision: selected.inspect.source_revision,
                    linked: false,
                },
            )
            .unwrap();
        assert!(change.changed);
    };
    files.during_read = Some(&unlink);
    assert_eq!(
        read("pending", &reader, &grants(), &files),
        Err(Failure::Denied)
    );
    assert_eq!(files.reads.get(), 2);
    drop(core);
    let reopened = db.open();
    let files = Files::default();
    for key in ["pending", "saved", "new"] {
        assert_eq!(
            reopened.compose_materials_read_material(
                &reader,
                NOW,
                key,
                &selected.read,
                &grants(),
                Some(&files)
            ),
            Err(Failure::Denied)
        );
    }
    assert_eq!(files.reads.get(), 0);
    let probe = Connection::open(&db.0).unwrap();
    let pending: (i64, Option<String>) = probe
        .query_row(
            "SELECT external,result FROM files_lookups WHERE request_key='pending'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(pending, (1, None));
}

fn revoke_while_reading() {
    use handoff::api::files::RevokeSource;
    let db = Database::new("revoke");
    let core = db.open();
    let reader = owner().without_permission("write");
    let mut files = Files::default();
    let selected = select(&core, &files);
    let revoke = || {
        let outcome = core
            .compose_materials_revoke_source(
                &owner(),
                NOW,
                &RevokeSource {
                    request_id: "revoke".into(),
                    source_id: selected.inspect.source_id.clone(),
                    expected_revision: selected.inspect.source_revision,
                },
            )
            .unwrap();
        assert_eq!(outcome.source.state, "revoked");
    };
    files.during_read = Some(&revoke);
    let read = |core: &Core, key: &str, files: &Files<'_>| {
        core.compose_materials_read_material(
            &reader,
            NOW,
            key,
            &selected.read,
            &grants(),
            Some(files),
        )
    };
    assert!(matches!(
        read(&core, "pending", &files),
        Ok(ReadOutcome::Revoked(_))
    ));
    assert_eq!(files.reads.get(), 1);
    drop(core);
    let files = Files::default();
    let reopened = db.open();
    for key in ["pending", "new"] {
        assert!(matches!(
            read(&reopened, key, &files),
            Ok(ReadOutcome::Revoked(_))
        ));
    }
    assert_eq!(files.reads.get(), 0);
    let probe = Connection::open(&db.0).unwrap();
    let retained: i64 = probe
        .query_row(
            "SELECT count(*) FROM files_lookups WHERE source_id=?1 AND result IS NOT NULL",
            [&selected.inspect.source_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retained, 0);
}
