//! External-crate public-only tests for N4 `Core::compose_materials_*` facade and
//! default `ProjectFactPort` wiring; external IO ports are pure in-memory counters.

use std::cell::Cell;

use handoff::api::files::{BrowseMaterials, InspectLocation, RegisterMaterial, RevokeSource};
use handoff::api::project::{CreateProject, SetProjectLink};
use records::compose::{ScopeGrantFact, SessionPrincipal};
use records::materials::{
    AccessPort, AccessRequest, AccessVerdict, DirFact, Failure, InspectReply, InspectRequest,
    PortResult, ReadReply, ReadRequest, SelectionPort, SelectionSnapshot, SourceReadPort,
};
use records::Core;

const NOW_S: i64 = 1_798_156_800;

struct ExtSelections {
    snap: SelectionSnapshot,
}
impl SelectionPort for ExtSelections {
    fn resolve(&self, _actor: &str, id: &str) -> Option<SelectionSnapshot> {
        if id == self.snap.selection_id {
            Some(self.snap.clone())
        } else {
            None
        }
    }
}

struct ExtSource {
    inspect_calls: Cell<usize>,
    repo: Option<String>,
}
impl SourceReadPort for ExtSource {
    fn inspect(&self, req: &InspectRequest) -> PortResult<InspectReply> {
        self.inspect_calls.set(self.inspect_calls.get() + 1);
        Ok(InspectReply::Resolved(DirFact {
            host_id: req.host_id.clone(),
            root_id: req.root_id.clone(),
            directory_id: req.candidate_id.clone(),
            root_path: "/r".into(),
            resolved_path: "/r/d".into(),
            link_escaped: false,
            repository_id: self.repo.clone(),
            worktree_id: None,
            worktree_fact: None,
        }))
    }
    fn read(&self, _: &ReadRequest) -> PortResult<ReadReply> {
        Err(Failure::Unavailable("unused".into()))
    }
}

fn session_all() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "scope-main",
        &["read", "write", "external_read", "disclose"],
    )
}

fn make_sel(session: &SessionPrincipal, sel_id: &str, origin: &str) -> SelectionSnapshot {
    SelectionSnapshot {
        selection_id: sel_id.into(),
        origin_id: origin.into(),
        account_id: session.account_id().into(),
        root_id: "root-1".into(),
        host_id: Some("host-1".into()),
        object_id: format!("obj-{sel_id}"),
        content_id: format!("cont-{sel_id}"),
        kind: "text".into(),
        content: Some("material text".into()),
        seq: 1,
        observed_at: "2026-12-25T00:00:00Z".into(),
    }
}

#[test]
fn external_materials_facade_register_browse_revoke_and_permission_denial() {
    let path = std::env::temp_dir().join(format!("ext-mat-facade-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let core = Core::open(&path).unwrap();
    let s = session_all();
    let sels = ExtSelections {
        snap: make_sel(&s, "sel-ext-1", "orig-ext-1"),
    };
    let out = core
        .compose_materials_register_material(
            &s,
            NOW_S,
            &RegisterMaterial {
                request_id: "ext-reg-1".into(),
                selection_id: "sel-ext-1".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels,
        )
        .expect("external register through Core facade");
    assert!(out.changed);

    let browse = core.compose_materials_browse_materials(
        &s,
        NOW_S,
        &BrowseMaterials {
            source_id: out.source.id.clone(),
            material_id: Some(out.material.id.clone()),
            version_ids: None,
        },
    );
    assert!(browse.is_ok(), "browse works via public facade: {browse:?}");

    // Revoked read session permission -> browse denied via facade.
    let no_read = s.clone().without_permission("read");
    let denied_browse = core.compose_materials_browse_materials(
        &no_read,
        NOW_S,
        &BrowseMaterials {
            source_id: out.source.id.clone(),
            material_id: None,
            version_ids: None,
        },
    );
    assert!(matches!(denied_browse, Err(Failure::Denied)));

    // Revoke source via facade -> subsequent browse / read refused.
    let revoked = core.compose_materials_revoke_source(
        &s,
        NOW_S,
        &RevokeSource {
            request_id: "ext-revoke-src".into(),
            source_id: out.source.id.clone(),
            expected_revision: out.source.revision,
        },
    );
    assert!(revoked.is_ok(), "revoke_source facade ok: {revoked:?}");
    let revoked_out = revoked.unwrap();
    assert_eq!(revoked_out.source.state, "revoked");
    let src_after = ExtSource {
        inspect_calls: Cell::new(0),
        repo: None,
    };
    let after_inspect = core.compose_materials_inspect_location(
        &s,
        NOW_S,
        "lk-ext-revoked",
        &InspectLocation {
            source_id: out.source.id.clone(),
            source_revision: revoked_out.source.revision,
            candidate_id: "dir-c1".into(),
            scope_id: "scope-loc-ext".into(),
            project_id: None,
            harness_id: None,
        },
        &[],
        Some(&src_after),
    );
    assert!(
        matches!(after_inspect, Err(Failure::Revoked)),
        "revoked source inspect rejected before external read: {after_inspect:?}"
    );
    assert_eq!(src_after.inspect_calls.get(), 0);

    drop(core);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn external_materials_inspect_location_uses_real_project_fact_port_and_zero_calls_on_revoke() {
    let path = std::env::temp_dir().join(format!("ext-mat-proj-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let core = Core::open(&path).unwrap();
    let s = session_all();
    let sels = ExtSelections {
        snap: make_sel(&s, "sel-ext-2", "orig-ext-2"),
    };
    let reg = core
        .compose_materials_register_material(
            &s,
            NOW_S,
            &RegisterMaterial {
                request_id: "ext-reg-2".into(),
                selection_id: "sel-ext-2".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels,
        )
        .unwrap();
    let src_rev = reg.source.revision;

    let p1 = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "ext-p1".into(),
                name: "linked proj".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let p2 = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "ext-p2".into(),
                name: "unlinked proj".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    core.compose_set_project_link(
        &s,
        &SetProjectLink {
            request_id: "ext-plink".into(),
            project_id: p1.id.clone(),
            expected_revision: p1.revision,
            target_kind: "Source".into(),
            target_id: reg.source.id.clone(),
            target_revision: src_rev,
            linked: true,
        },
    )
    .unwrap();

    let scope_grants = [ScopeGrantFact {
        scope_id: "scope-loc-ext".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: None,
        revision: 1,
    }];
    let src = ExtSource {
        inspect_calls: Cell::new(0),
        repo: None,
    };

    // Linked project P1: ProjectFactPort returns Linked -> location inspection proceeds (no Unavailable missing project port).
    let ok = core.compose_materials_inspect_location(
        &s,
        NOW_S,
        "lk-ext-p1",
        &InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: src_rev,
            candidate_id: "dir-c1".into(),
            scope_id: "scope-loc-ext".into(),
            project_id: Some(p1.id.clone()),
            harness_id: None,
        },
        &scope_grants,
        Some(&src),
    );
    assert!(
        ok.is_ok(),
        "inspect_location on linked project must succeed: {ok:?}"
    );
    assert_eq!(src.inspect_calls.get(), 1);

    // Unlinked project P2: real ProjectFactPort returns NotLinked -> Range, NOT Unavailable("缺少项目事实端口").
    let not_linked = core.compose_materials_inspect_location(
        &s,
        NOW_S,
        "lk-ext-p2",
        &InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: src_rev,
            candidate_id: "dir-c1".into(),
            scope_id: "scope-loc-ext".into(),
            project_id: Some(p2.id.clone()),
            harness_id: None,
        },
        &scope_grants,
        Some(&src),
    );
    assert!(
        matches!(not_linked, Err(Failure::Range(_))),
        "unlinked project rejected by real link fact: {not_linked:?}"
    );
    assert_eq!(
        src.inspect_calls.get(),
        1,
        "unlinked project rejected before external inspect"
    );

    // Revoke session external_read -> zero external calls, Denied.
    let revoked_session = s.clone().without_permission("external_read");
    let denied = core.compose_materials_inspect_location(
        &revoked_session,
        NOW_S,
        "lk-ext-p1-rev",
        &InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: src_rev,
            candidate_id: "dir-c1".into(),
            scope_id: "scope-loc-ext".into(),
            project_id: Some(p1.id.clone()),
            harness_id: None,
        },
        &scope_grants,
        Some(&src),
    );
    assert!(matches!(denied, Err(Failure::Denied)));
    assert_eq!(
        src.inspect_calls.get(),
        1,
        "revoked external_read produces zero external source reads"
    );

    // Public MaterialsAccessAdapter directly reachable from external crate and actor-bound.
    let mac = records::compose::MaterialsAccessAdapter::for_core(&core, &s, NOW_S);
    assert!(matches!(
        mac.authorize(&AccessRequest {
            actor: s.actor_id().into(),
            action: "BrowseMaterials".into(),
            permission: "read".into(),
            source_id: Some(reg.source.id.clone()),
            scope_id: None,
            object_id: None,
            destination_id: None,
            purpose_id: None,
        }),
        AccessVerdict::Granted { .. }
    ));
    drop(core);
    let _ = std::fs::remove_file(&path);
}
