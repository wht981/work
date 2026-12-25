use super::approve_scope;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::sql_count;
use super::MockSelections;
use crate::compose::MaterialsAccessAdapter;
use crate::compose::MaterialsScopeAdapter;
use crate::compose::ScopeGrantFact;
use crate::compose::SessionPrincipal;
use crate::materials::AccessPort;
use crate::materials::MaterialsDomain;
use crate::materials::ObserveVerdict;
use crate::materials::SelectionSnapshot;
use crate::materials::VersionObservation;
use crate::materials::KIND_TEXT;
use crate::materials::STATE_UNAVAILABLE;

#[test]
fn materials_access_idempotency_events_auth_legacy_lookups_and_multi_source_repo() {
    let core = open_core();
    let session = full_session();
    let acc = MaterialsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    assert_eq!(
        acc.authorize(&crate::materials::AccessRequest {
            actor: "spoofed-actor".into(),
            action: "BrowseMaterials".into(),
            permission: "read".into(),
            source_id: None,
            scope_id: None,
            object_id: None,
            destination_id: None,
            purpose_id: None,
        }),
        crate::materials::AccessVerdict::Denied
    );

    let mk_sel = |sel_id: &str, orig: &str, obj: &str, cont: &str| SelectionSnapshot {
        selection_id: sel_id.into(),
        origin_id: orig.into(),
        account_id: session.account_id().to_string(),
        root_id: "root-1".into(),
        host_id: Some("host-1".into()),
        object_id: obj.into(),
        content_id: cont.into(),
        kind: KIND_TEXT.into(),
        content: Some("正文一".into()),
        seq: 1,
        observed_at: now_iso(),
    };
    let sels1 = MockSelections {
        snap: mk_sel("sel-m1", "orig-1", "obj-1", "cont-1"),
    };
    let dm = MaterialsDomain::with_access(&core.db, session.actor_id(), &acc);
    let out1 = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "mat-reg-1".into(),
                selection_id: "sel-m1".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels1,
        )
        .unwrap();
    let sels2 = MockSelections {
        snap: mk_sel("sel-m2", "orig-2", "obj-2", "cont-2"),
    };
    let out2 = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "mat-reg-2".into(),
                selection_id: "sel-m2".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels2,
        )
        .unwrap();
    assert_ne!(out1.source.id, out2.source.id);

    // Multi-source shared repo via real inspect_location.
    struct SrcRead;
    impl crate::materials::SourceReadPort for SrcRead {
        fn inspect(
            &self,
            req: &crate::materials::InspectRequest,
        ) -> crate::materials::PortResult<crate::materials::InspectReply> {
            Ok(crate::materials::InspectReply::Resolved(
                crate::materials::DirFact {
                    host_id: req.host_id.clone(),
                    root_id: req.root_id.clone(),
                    directory_id: req.candidate_id.clone(),
                    root_path: "/root".into(),
                    resolved_path: format!("/root/{}", req.candidate_id),
                    link_escaped: false,
                    repository_id: Some("shared-repo".into()),
                    worktree_id: None,
                    worktree_fact: None,
                },
            ))
        }
        fn read(
            &self,
            _: &crate::materials::ReadRequest,
        ) -> crate::materials::PortResult<crate::materials::ReadReply> {
            Err(crate::materials::Failure::Unavailable("not used".into()))
        }
    }
    let grants = [ScopeGrantFact {
        scope_id: "scope-dir-1".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: None,
        revision: 1,
    }];
    let scope_acc = MaterialsScopeAdapter {
        session: &session,
        grants: &grants,
    };
    let sr = SrcRead;
    for (src, cand, key) in [
        (&out1.source, "dir-c1", "lk-s1"),
        (&out2.source, "dir-c2", "lk-s2"),
    ] {
        let r = dm.inspect_location(
            key,
            &handoff::api::files::InspectLocation {
                source_id: src.id.clone(),
                source_revision: src.revision,
                candidate_id: cand.into(),
                scope_id: "scope-dir-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope_acc,
            Some(&sr),
            None,
        );
        assert!(r.is_ok(), "inspect_location failed: {r:?}");
    }
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_repository_sources WHERE repo_id='shared-repo'"
        ),
        2
    );
    let primary_src: String = core
        .db
        .query_row(
            "SELECT source_id FROM files_repositories WHERE id='shared-repo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        primary_src, out1.source.id,
        "primary source column keeps first binding"
    );

    // observe_material_version seq idempotency.
    let obs_v = VersionObservation {
        version_id: "v-mat-2".into(),
        content_id: "cont-v2".into(),
        kind: KIND_TEXT.into(),
        content: Some("第二版".into()),
        seq: 2,
        observed_at: now_iso(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    let vcount_before = sql_count(&core.db, "SELECT count(*) FROM files_versions");
    assert_eq!(
        dm.observe_material_version(&out1.material.id, &obs_v)
            .unwrap(),
        ObserveVerdict::Updated
    );
    assert_eq!(
        dm.observe_material_version(&out1.material.id, &obs_v)
            .unwrap(),
        ObserveVerdict::Duplicate
    );
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM files_versions"),
        vcount_before + 1
    );

    // Legacy files_lookups source_id='' rows cleaned on source unavailable, and same-state observe idempotent.
    core.db.execute(
        "INSERT INTO files_lookups(request_key, actor, account_id, action, frozen, result, external, source_id)
         VALUES('legacy-lk-1', 'user-1', ?1, 'InspectLocation', '{}', '{\"cached\":1}', 1, '')",
        [session.account_id()],
    ).unwrap();
    let s1_cur = core
        .db
        .query_row(
            "SELECT revision FROM files_sources WHERE id=?1",
            [&out1.source.id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let s1_off = dm
        .observe_source_state(&out1.source.id, s1_cur, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(s1_off.revision, s1_cur + 1);
    let ev_count_after_change = sql_count(
        &core.db,
        "SELECT count(*) FROM files_events WHERE kind='SourceChanged'",
    );
    let s1_again = dm
        .observe_source_state(&out1.source.id, s1_off.revision, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(
        s1_again.revision, s1_off.revision,
        "same-state observe_source_state idempotent without requestId"
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_events WHERE kind='SourceChanged'"
        ),
        ev_count_after_change
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_lookups WHERE request_key='legacy-lk-1' AND result IS NULL"
        ),
        1
    );

    // events() trusted seam vs events_authorized() port-gated read.
    assert!(!dm.events().unwrap().is_empty());
    assert!(dm.events_authorized().is_ok());
    let ro_revoked = session.clone().without_permission("read");
    let acc_ro = MaterialsAccessAdapter {
        db: &core.db,
        session: &ro_revoked,
        now: now_s(),
    };
    let dm_ro = MaterialsDomain::with_access(&core.db, ro_revoked.actor_id(), &acc_ro);
    assert_eq!(
        dm_ro.events_authorized().unwrap_err(),
        crate::materials::Failure::Denied
    );

    // Real dispatch_grant revoke drives materials AccessPort verdict Revoked on a fresh subject.
    let ms = SessionPrincipal::for_user(
        "user-mat",
        "srcM",
        "acctM",
        "profM",
        "archive-1",
        "scope-main",
        &["read", "write", "external_read", "approve", "disclose"],
    );
    let rg = approve_scope(
        &core,
        &ms,
        "sc-mat-read",
        "read",
        "route-mat-read",
        "target-mat",
        "v1",
        1,
    );
    assert_eq!(rg.permission, "read");
    let macc = MaterialsAccessAdapter {
        db: &core.db,
        session: &ms,
        now: now_s(),
    };
    let pre_v = macc.authorize(&crate::materials::AccessRequest {
        actor: ms.actor_id().into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    });
    assert!(matches!(
        pre_v,
        crate::materials::AccessVerdict::Granted { .. }
    ));
    core.db
        .execute(
            "UPDATE dispatch_grant SET revoked=1, revision=revision+1 WHERE id=?1",
            [&rg.id],
        )
        .unwrap();
    let post_v = macc.authorize(&crate::materials::AccessRequest {
        actor: ms.actor_id().into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    });
    assert_eq!(post_v, crate::materials::AccessVerdict::Revoked);
}
