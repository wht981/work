use super::fixture::*;
use handoff::api::{files::*, project::Project};
use records::{compose::ScopeGrantFact, materials::*};
use std::cell::Cell;

#[test]
fn p8_c03_normal() {
    let f = Case::new();
    let a = f.register("v1").unwrap();
    let replay = f.register("v1").unwrap();
    assert!(replay.replayed && !replay.changed);
    assert_eq!(replay.version, a.version);
    let b = f.register("v2").unwrap();
    assert_eq!(a.source.id, b.source.id);
    assert_eq!(a.material.id, b.material.id);
    assert_ne!(a.version.id, b.version.id);
    assert_eq!(f.picks.get(), 2);
    let f = f.reopen();
    let view = f
        .core
        .compose_materials_browse_materials(
            &f.user,
            NOW,
            &BrowseMaterials {
                source_id: a.source.id.clone(),
                material_id: Some(a.material.id.clone()),
                version_ids: Some(vec![a.version.id.clone(), b.version.id.clone()]),
            },
        )
        .unwrap();
    assert_eq!(view.source.origin_id, "a");
    assert_eq!(view.materials.len(), 1);
    assert_eq!(view.materials[0].material, b.material);
    let diff = view.diff.unwrap();
    assert!(!diff.equal);
    assert_eq!(diff.from_version_id, a.version.id);
    assert_eq!(diff.to_version_id, b.version.id);
    for m in [a, b] {
        f.event(
            "MaterialVersionObserved",
            &m.material.id,
            m.material.revision,
        );
    }
    assert_eq!(f.count("SELECT count(*) FROM files_versions"), 2);
}

#[test]
fn p8_c03_reject() {
    let f = Case::new();
    assert!(matches!(f.register("missing"), Err(Failure::Missing(_))));
    let r = f.register("binary").unwrap();
    let f = f.reopen();
    let view = f
        .core
        .compose_materials_browse_materials(
            &f.user,
            NOW,
            &BrowseMaterials {
                source_id: r.source.id.clone(),
                material_id: Some(r.material.id.clone()),
                version_ids: Some(vec![r.version.id.clone(), "absent".into()]),
            },
        )
        .unwrap();
    assert!(view.diff.is_none());
    assert!(!view.materials[0].retained);
    assert!(view.missing.iter().any(|s| s.contains("absent")));
    assert!(matches!(
        f.core
            .compose_materials_select_reference(&f.user, NOW, &f.selection(&r)),
        Err(Failure::Range(_))
    ));
    assert_eq!(
        f.count("SELECT count(*) FROM files_versions WHERE content IS NOT NULL"),
        0
    );
    assert_eq!(
        f.count("SELECT count(*) FROM files_events WHERE kind='MaterialVersionObserved'"),
        1
    );
    assert_eq!(f.picks.get(), 2);
}

#[test]
fn p8_c04_normal() {
    let f = Case::new();
    let r = f.register("v1").unwrap();
    let a = f.select(&r);
    let f = f.reopen();
    let PreviewOutcome::Excerpt(e) = f.preview(&a) else {
        panic!("lost selection")
    };
    assert_eq!(e.reference.direction, "backward");
    assert_eq!(e.reference.reference, a);
    assert_eq!(e.text.as_deref(), Some(PIECE));
    assert_eq!(e.destination_id.as_deref(), Some(DEST));
    assert_eq!(e.version_id, r.version.id);
    let removed = f
        .core
        .compose_materials_remove_reference(
            &f.user,
            NOW,
            &RemoveReference {
                request_id: "remove".into(),
                reference_id: a.id.clone(),
                expected_revision: a.revision,
            },
        )
        .unwrap();
    assert_eq!(removed.reference.state, "removed");
    f.event("ReferenceChanged", &a.id, a.revision + 1);
    assert!(matches!(f.preview(&a), PreviewOutcome::Missing(_)));
    assert_eq!(f.count("SELECT count(*) FROM files_disclosures"), 0);
    assert_eq!(f.picks.get(), 1);
}

#[test]
fn p8_c04_reject() {
    let f = Case::new();
    let r = f.register("v1").unwrap();
    for start in [2, 99] {
        let bad = SelectReference {
            start: Some(start),
            request_id: format!("bad-{start}"),
            ..f.selection(&r)
        };
        assert!(matches!(
            f.core
                .compose_materials_select_reference(&f.user, NOW, &bad),
            Err(Failure::Range(_))
        ));
    }
    let a = f.select(&r);
    assert!(matches!(f.preview(&a), PreviewOutcome::Excerpt(_)));
    let new = f.register("v2").unwrap();
    let PreviewOutcome::Stale(s) = f.preview(&a) else {
        panic!("old offsets reused")
    };
    assert!(!s.relocate);
    assert_eq!(s.reference, a);
    assert_eq!(s.current_version_id, Some(new.version.id));
    assert_eq!(f.count("SELECT count(*) FROM files_references"), 1);
    assert_eq!(f.picks.get(), 2);
}

#[derive(Default)]
pub struct Host<'a> {
    inspections: Cell<usize>,
    reads: Cell<usize>,
    revoke: Option<(&'a Case, &'a RegisterOutcome)>,
}
impl SourceReadPort for Host<'_> {
    fn inspect(&self, q: &InspectRequest) -> PortResult<InspectReply> {
        self.inspections.set(self.inspections.get() + 1);
        assert_eq!(q.host_id, "host");
        assert_eq!(q.root_id, "root");
        assert_eq!(q.candidate_id, "notes");
        Ok(InspectReply::Resolved(DirFact {
            host_id: q.host_id.clone(),
            root_id: q.root_id.clone(),
            directory_id: q.candidate_id.clone(),
            root_path: "/fake".into(),
            resolved_path: "/fake/notes".into(),
            link_escaped: false,
            repository_id: None,
            worktree_id: None,
            worktree_fact: None,
        }))
    }
    fn read(&self, q: &ReadRequest) -> PortResult<ReadReply> {
        self.reads.set(self.reads.get() + 1);
        assert_eq!(q.host_id, "host");
        assert_eq!(q.root_id, "root");
        assert_eq!(q.directory_id, "notes");
        assert_eq!(q.relative_id, "note.txt");
        assert_eq!(q.content_id, "content-v1");
        assert_eq!((q.start, q.end), (Some(1), Some(5)));
        if let Some((f, r)) = self.revoke {
            f.revoke(r);
        }
        Ok(ReadReply {
            text: PIECE.into(),
            content_id: q.content_id.clone(),
        })
    }
}
fn grant(host: &str) -> ScopeGrantFact {
    ScopeGrantFact {
        scope_id: "read-only".into(),
        host_id: host.into(),
        root_id: "root".into(),
        directory_id: Some("notes".into()),
        revision: 1,
    }
}
impl Host<'_> {
    pub fn calls(&self) -> (usize, usize) {
        (self.inspections.get(), self.reads.get())
    }
    pub fn locate(
        &self,
        f: &Case,
        p: &Project,
        r: &RegisterOutcome,
        key: &str,
    ) -> PortResult<LocationOutcome> {
        f.core.compose_materials_inspect_location(
            &f.user,
            NOW,
            key,
            &InspectLocation {
                source_id: r.source.id.clone(),
                source_revision: r.source.revision,
                candidate_id: "notes".into(),
                scope_id: "read-only".into(),
                project_id: Some(p.id.clone()),
                harness_id: None,
            },
            &[grant("host")],
            Some(self),
        )
    }
    pub fn read_at(
        &self,
        f: &Case,
        l: &WorkLocation,
        a: &Reference,
        key: &str,
        host: &str,
    ) -> PortResult<ReadOutcome> {
        f.core.compose_materials_read_material(
            &f.user,
            NOW,
            key,
            &ReadMaterial {
                location_id: l.id.clone(),
                location_revision: l.revision,
                reference_id: a.id.clone(),
                expected_revision: a.revision,
            },
            &[grant(host)],
            Some(self),
        )
    }
    pub fn verified(&self, f: &Case, p: &Project, r: &RegisterOutcome) -> WorkLocation {
        let LocationOutcome::Verified(l) = self.locate(f, p, r, "locate").unwrap() else {
            panic!("expected verified directory")
        };
        assert_eq!(l.project_id.as_ref(), Some(&p.id));
        assert_eq!(l.project_revision, Some(p.revision));
        f.event("LocationChanged", &l.id, l.revision);
        l
    }
}
pub fn linked(f: &Case) -> (Project, RegisterOutcome, Reference) {
    let mut p = f.create("first");
    let r = f.register("v1").unwrap();
    f.link(
        &mut p,
        "a-src",
        "Source",
        &r.source.id,
        r.source.revision,
        true,
    );
    let a = f.select(&r);
    (p, r, a)
}

#[test]
fn p8_c05_normal() {
    let f = Case::new();
    let (p, r, a) = linked(&f);
    let h = Host::default();
    let l = h.verified(&f, &p, &r);
    let f = f.reopen();
    let ReadOutcome::Content(c) = h.read_at(&f, &l, &a, "read", "host").unwrap() else {
        panic!("expected excerpt")
    };
    assert_eq!(c.text, PIECE);
    assert_eq!(c.version, r.version);
    assert_eq!(c.reference.reference, a);
    assert_eq!(h.calls(), (1, 1));
    assert_eq!(f.count("SELECT count(*) FROM files_disclosures"), 0);
}

#[test]
fn p8_c05_reject() {
    let f = Case::new();
    let (p, r, a) = linked(&f);
    let b = f.create("second");
    let h = Host {
        revoke: Some((&f, &r)),
        ..Default::default()
    };
    assert!(matches!(
        h.locate(&f, &b, &r, "wrong-project"),
        Err(Failure::Range(_) | Failure::Denied)
    ));
    assert_eq!(h.calls(), (0, 0));
    let l = h.verified(&f, &p, &r);
    assert!(matches!(
        h.read_at(&f, &l, &a, "moved", "other-host"),
        Err(Failure::Denied)
    ));
    assert_eq!(h.calls(), (1, 0));
    assert!(matches!(
        h.read_at(&f, &l, &a, "revoke", "host"),
        Ok(ReadOutcome::Revoked(_)) | Err(Failure::Revoked)
    ));
    assert!(matches!(
        h.read_at(&f, &l, &a, "after", "host"),
        Ok(ReadOutcome::Revoked(_)) | Err(Failure::Revoked)
    ));
    assert_eq!(h.calls(), (1, 1));
    assert_eq!(
        f.count("SELECT count(*) FROM files_versions WHERE content IS NOT NULL"),
        0
    );
}
