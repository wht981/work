use super::fixtures::DiscloseMock;
use super::{open_db, register_one, snapshot, TestAccess};
use crate::materials::{DiscloseReply, DiscloseVerdict, Failure, MaterialsDomain};
use handoff::api::files::{DiscloseReference, SelectReference};

#[test]
fn disclose_approval_idempotency_unknown_and_errors() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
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
    let req = DiscloseReference {
        request_id: "disc-1".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
        destination_id: "dest-1".into(),
        purpose_id: "purpose-1".into(),
        run_id: None,
    };
    let port = DiscloseMock::new(
        DiscloseVerdict::Denied,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Denied)
    ));
    assert_eq!(port.calls(), 0);
    port.set_verdict(DiscloseVerdict::PurposeChanged);
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Range(_))
    ));
    port.set_verdict(DiscloseVerdict::Expired);
    assert!(matches!(
        domain.disclose_reference(&req, &port),
        Err(Failure::Expired)
    ));
    assert_eq!(port.calls(), 0);
    let count_disclosures = || -> i64 {
        db.query_row("SELECT count(*) FROM files_disclosures", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(count_disclosures(), 0);
    // 批准后交付一次；同请求重放零新交付；同号异参 conflict。
    port.set_verdict(DiscloseVerdict::Approved);
    port.set_reply(Ok(DiscloseReply::Delivered {
        receipt: "receipt-1".into(),
    }));
    let delivered = domain.disclose_reference(&req, &port).unwrap();
    assert_eq!(delivered.receipt, "receipt-1");
    assert_eq!(delivered.run_id, None);
    assert_eq!(port.calls(), 1);
    let replay = domain.disclose_reference(&req, &port).unwrap();
    assert_eq!(replay, delivered);
    assert_eq!(port.calls(), 1);
    let mut diff = req.clone();
    diff.destination_id = "dest-2".into();
    assert!(matches!(
        domain.disclose_reference(&diff, &port),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(port.calls(), 1);
    // 披露请求的版本漂移、引用修订不符均在外部端口前拒绝。
    let mut stale = req.clone();
    stale.request_id = "disc-stale".into();
    stale.expected_revision = 9;
    assert!(matches!(
        domain.disclose_reference(&stale, &port),
        Err(Failure::Stale(_))
    ));
    assert_eq!(port.calls(), 1);

    // 交付途中发现撤回：记录撤回，不重试。
    let mut revoked_req = req.clone();
    revoked_req.request_id = "disc-revoked".into();
    port.set_reply(Ok(DiscloseReply::Revoked));
    assert!(matches!(
        domain.disclose_reference(&revoked_req, &port),
        Err(Failure::Revoked)
    ));
    assert_eq!(port.calls(), 2);
    // 结果未知：保留原尝试，重复请求不再交付，只按原尝试核对。
    let mut unknown_req = req.clone();
    unknown_req.request_id = "disc-unknown".into();
    port.set_reply(Ok(DiscloseReply::Unknown));
    assert!(matches!(
        domain.disclose_reference(&unknown_req, &port),
        Err(Failure::Unknown)
    ));
    assert_eq!(port.calls(), 3);
    assert!(matches!(
        domain.disclose_reference(&unknown_req, &port),
        Err(Failure::Unknown)
    ));
    assert_eq!(port.calls(), 3);
    let state: String = db
        .query_row(
            "SELECT state FROM files_disclosures ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "unknown");
    // 目的、接收方为空非法。
    let mut bad = revoked_req.clone();
    bad.request_id = "disc-bad".into();
    bad.purpose_id = "  ".into();
    assert!(matches!(
        domain.disclose_reference(&bad, &port),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(port.calls(), 3);
}

#[test]
fn damaged_selection_never_reaches_disclosure_approval() {
    use crate::materials::{DisclosePort, DiscloseRequest, PortResult};

    struct NoDisclosure;
    impl DisclosePort for NoDisclosure {
        fn authorize(&self, _: &DiscloseRequest) -> DiscloseVerdict {
            panic!("失效选段不能送交许可核对")
        }
        fn deliver(&self, _: &DiscloseRequest) -> PortResult<DiscloseReply> {
            panic!("失效选段不能交付")
        }
    }

    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", snapshot("s", "obj", "C", Some("甲😀乙")));
    let selected = domain
        .select_reference(&SelectReference {
            request_id: "select".into(),
            material_id: reg.material.id,
            version_id: reg.version.id,
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let req = DiscloseReference {
        request_id: "send".into(),
        reference_id: selected.reference.id,
        expected_revision: 1,
        destination_id: "dest".into(),
        purpose_id: "purpose".into(),
        run_id: None,
    };
    for bounds in [
        (Some(1), None),
        (None, Some(3)),
        (Some(1), Some(1)),
        (Some(1), Some(2)),
        (Some(3), Some(1)),
        (Some(1), Some(5)),
    ] {
        db.execute("UPDATE files_references SET start=?1,end=?2", bounds)
            .unwrap();
        assert!(matches!(
            domain.disclose_reference(&req, &NoDisclosure),
            Err(Failure::Range(_))
        ));
    }
    db.execute("UPDATE files_references SET start=1,end=3", [])
        .unwrap();
    db.execute("UPDATE files_versions SET material_id='other'", [])
        .unwrap();
    assert!(matches!(
        domain.disclose_reference(&req, &NoDisclosure),
        Err(Failure::Range(_))
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_disclosures", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
