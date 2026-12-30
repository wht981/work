use super::fixtures::{DiscloseMock, SourceMock, TestScope};
use super::{inspect_plain, open_db, register_one, snapshot, TestAccess};
use crate::materials::{
    DiscloseReply, DiscloseVerdict, Failure, MaterialsDomain, PreviewOutcome, ReadOutcome,
    ReadReply, ScopeVerdict, VersionObservation, KIND_TEXT,
};
use handoff::api::files::{
    DiscloseReference, PreviewReference, ReadMaterial, RevokeSource, SelectReference,
};
use std::rc::Rc;

#[test]
fn plain_material_reads_only_the_bound_location_and_relative_file() {
    for (relative, bound, repository, allowed) in [
        ("notes/chapter.txt", "location-1", None, true),
        ("../outside.txt", "location-1", None, false),
        ("/outside.txt", "location-1", None, false),
        ("notes/chapter.txt", "other", None, false),
        ("notes/chapter.txt", "location-1", Some("repo"), false),
    ] {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(&db, "reg", snapshot("sel", "obj", "v1", Some("旧版")));
        let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
        let source = SourceMock::new();
        let location = inspect_plain(&db, &scope, &source, &reg.source.id, 1, "loc");
        assert!(location.repository_id.is_none() && location.worktree_id.is_none());
        let version = VersionObservation {
            version_id: "bound-file".into(),
            content_id: "v2".into(),
            kind: KIND_TEXT.into(),
            content: Some("新版".into()),
            seq: 2,
            observed_at: "2026-12-25T00:01:00Z".into(),
            location_id: Some(bound.into()),
            repository_id: repository.map(str::to_owned),
            commit_id: None,
            relative_id: Some(relative.into()),
        };
        domain
            .observe_material_version(&reg.material.id, &version)
            .unwrap();
        let selected = super::select_whole_text(&db, &reg.material.id, &version.version_id);
        source.set_read(ReadReply {
            text: "新版".into(),
            content_id: "v2".into(),
        });
        let request = ReadMaterial {
            location_id: location.id,
            location_revision: location.revision,
            reference_id: selected.reference.id,
            expected_revision: selected.reference.revision,
        };
        let result = domain.read_material("read", &request, &scope, Some(&source));
        if allowed {
            assert!(matches!(result, Ok(ReadOutcome::Content(c)) if c.text == "新版"));
        } else {
            assert_eq!(result, Err(Failure::Denied));
        }
        assert_eq!(source.read_calls(), usize::from(allowed));
    }
}

#[test]
fn read_material_scope_revision_replay_and_fragment() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key-1");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    // 范围拒绝 -> 零外调。
    let denied_scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied_scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-denied", &read_req, &denied_scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 位置或引用修订不符 -> 零外调。
    let mut stale_loc = read_req.clone();
    stale_loc.location_revision = 9;
    assert!(matches!(
        domain.read_material("read-stale-loc", &stale_loc, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    let mut stale_ref = read_req.clone();
    stale_ref.expected_revision = 9;
    assert!(matches!(
        domain.read_material("read-stale-ref", &stale_ref, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_read.read_calls(), 0);
    // 成功读取仅返回受限片段与版本证据。
    match domain
        .read_material("read-ok", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => {
            assert_eq!(content.text, "😀");
            assert_eq!(content.start, Some(1));
            assert_eq!(content.end, Some(3));
            assert_eq!(content.content_id, "C");
            assert_eq!(content.version.id, reg.version.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    // 同键同参重放零新外调；异参 conflict 零外调。
    match domain
        .read_material("read-ok", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    let mut diff = read_req.clone();
    diff.location_revision = 1;
    diff.reference_id = ref_view.reference.id.clone();
    let mut diff_scope = req_with_scope(&diff);
    diff_scope.expected_revision = 2;
    assert!(matches!(
        domain.read_material("read-ok", &diff_scope, &scope, Some(&source_read)),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(source_read.read_calls(), 1);

    // 端口返回内容版本不符 -> stale 且丢弃在途内容，结果也被登记。
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "OTHER".into(),
    });
    match domain
        .read_material("read-wrong-cid", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(notice) => assert!(notice.reason.contains("版本")),
        other => panic!("unexpected {other:?}"),
    }
    // 端口返回片段长度不符 -> unavailable。
    source_read.set_read(ReadReply {
        text: "甲😀乙".into(),
        content_id: "C".into(),
    });
    assert!(matches!(
        domain.read_material("read-wrong-len", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unavailable(_))
    ));
    // 端口错误传播。
    source_read.set_read_err(Failure::Unavailable("主机离线".into()));
    assert!(matches!(
        domain.read_material("read-port-err", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unavailable(_))
    ));
}

fn req_with_scope(req: &ReadMaterial) -> ReadMaterial {
    req.clone()
}

#[test]
fn read_material_version_drift_and_revoke_between_read_and_return() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key-1");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });

    // 读取途中断言：回调里让材料换版，结果应为 stale 且不返回旧/新内容。
    let callback_db = db.clone();
    let material_id = reg.material.id.clone();
    source_read.set_on_read(Rc::new(move || {
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&callback_db, "local", &access);
        domain
            .observe_material_version(
                &material_id,
                &VersionObservation {
                    version_id: "version-drift".into(),
                    content_id: "D".into(),
                    kind: KIND_TEXT.into(),
                    content: Some("新正文".into()),
                    seq: 2,
                    observed_at: "2026-12-25T00:05:00Z".into(),
                    location_id: None,
                    repository_id: None,
                    commit_id: None,
                    relative_id: None,
                },
            )
            .unwrap();
    }));
    match domain
        .read_material("read-drift", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(notice) => {
            assert_eq!(notice.current_version_id.as_deref(), Some("version-drift"));
            assert!(!notice.relocate);
            assert_eq!(notice.reference.version_id, reg.version.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    // 换版后新请求在外部调用前直接 stale，外调零增量。
    source_read.clear_on_read();
    match domain
        .read_material("read-after-drift", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Stale(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // 撤权发生在读取途中：丢弃在途内容，之后零读取、零披露，只保留原因。
    let reg2 = register_one(
        &db,
        "reg-2",
        snapshot("sel-2", "obj-2", "C2", Some("甲😀乙")),
    );
    let loc2 = inspect_plain(&db, &scope, &source_mock, &reg2.source.id, 1, "loc-key-2");
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "sel-2".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read2 = ReadMaterial {
        location_id: loc2.id.clone(),
        location_revision: 1,
        reference_id: ref2.reference.id.clone(),
        expected_revision: 1,
    };
    let source2 = SourceMock::new();
    source2.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C2".into(),
    });
    let cb_db = db.clone();
    let source_id = reg2.source.id.clone();
    source2.set_on_read(Rc::new(move || {
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&cb_db, "local", &access);
        domain
            .revoke_source(&RevokeSource {
                request_id: "revoke-during".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
    }));
    match domain
        .read_material("read2-1", &read2, &scope, Some(&source2))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source2.read_calls(), 1);
    match domain
        .read_material("read2-2", &read2, &scope, Some(&source2))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source2.read_calls(), 1);
    assert!(matches!(
        domain.preview_reference(&PreviewReference {
            reference_id: ref2.reference.id.clone(),
            destination_id: None,
        }),
        Ok(PreviewOutcome::Revoked(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "sel2-after".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Revoked)
    ));
    let disclose_port = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disclose-after".into(),
                reference_id: ref2.reference.id,
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &disclose_port
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(disclose_port.calls(), 0);
}

#[test]
fn invalid_stored_fragment_never_replays_or_calls_source() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", snapshot("sel", "obj", "v", Some("甲😀乙")));
    let scope = TestScope::granted("host-1", "root-1", None);
    let files = SourceMock::new();
    let location = inspect_plain(&db, &scope, &files, &reg.source.id, 1, "inspect");
    let reference = domain
        .select_reference(&SelectReference {
            request_id: "choose".into(),
            material_id: reg.material.id,
            version_id: reg.version.id,
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap()
        .reference;
    let req = ReadMaterial {
        location_id: location.id,
        location_revision: 1,
        reference_id: reference.id,
        expected_revision: 1,
    };
    files.set_read(ReadReply {
        text: "😀".into(),
        content_id: "v".into(),
    });
    assert!(matches!(
        domain.read_material("saved", &req, &scope, Some(&files)),
        Ok(ReadOutcome::Content(_))
    ));
    for (start, end) in [
        (Some(1_i64), None),
        (None, Some(3_i64)),
        (Some(1), Some(2)),
        (Some(2), Some(3)),
        (Some(3), Some(1)),
        (Some(1), Some(1)),
        (Some(-1), Some(1)),
        (Some(0), Some(i64::MAX)),
    ] {
        db.execute(
            "UPDATE files_references SET start=?1,end=?2 WHERE id=?3",
            rusqlite::params![start, end, req.reference_id],
        )
        .unwrap();
        for key in ["saved", "fresh"] {
            assert!(
                matches!(
                    domain.read_material(key, &req, &scope, Some(&files)),
                    Err(Failure::Range(_))
                ),
                "range {start:?}..{end:?} key {key}"
            );
        }
    }
    assert_eq!(files.read_calls(), 1);
}

#[test]
fn position_or_grant_changes_while_reading_leave_no_cached_result() {
    for change in ["host", "state", "scope", "access", "source"] {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(&db, "reg", snapshot("sel", "obj", "v", Some("正文")));
        let scope = TestScope::granted("host-1", "root-1", None);
        let files = SourceMock::new();
        let location = inspect_plain(&db, &scope, &files, &reg.source.id, 1, "inspect");
        let reference = super::select_whole_text(&db, &reg.material.id, &reg.version.id);
        let req = ReadMaterial {
            location_id: location.id,
            location_revision: 1,
            reference_id: reference.reference.id,
            expected_revision: 1,
        };
        files.set_read(ReadReply {
            text: "正文".into(),
            content_id: "v".into(),
        });
        let conn = db.clone();
        let grant = scope.clone();
        let user = access.clone();
        files.set_on_read(Rc::new(move || match change {
            "host" => {
                conn.execute("UPDATE files_sources SET host_id='host-2'", [])
                    .unwrap();
            }
            "state" => {
                conn.execute("UPDATE files_locations SET state='unavailable'", [])
                    .unwrap();
            }
            "scope" => grant.set(ScopeVerdict::Granted { revision: 2 }),
            "access" => user.set_verdict(crate::materials::AccessVerdict::Granted {
                account_id: "acct-local".into(),
                revision: 2,
            }),
            "source" => {
                let domain = MaterialsDomain::with_access(&conn, "local", &user);
                domain
                    .observe_source_state(&reg.source.id, 1, crate::materials::STATE_UNAVAILABLE)
                    .unwrap();
                domain
                    .observe_source_state(&reg.source.id, 2, crate::materials::STATE_AVAILABLE)
                    .unwrap();
            }
            _ => unreachable!(),
        }));
        let result = domain.read_material("pending", &req, &scope, Some(&files));
        assert!(
            matches!(
                result,
                Err(Failure::Stale(_) | Failure::Unavailable(_) | Failure::Denied)
            ),
            "{change}: {result:?}"
        );
        assert_eq!(files.read_calls(), 1);
        assert!(super::lookup_result(&db, "pending").is_none());
    }
}
