//! 以外部消费方的可见性核对项目入口。绑定由调用方依据已确认的范围生成。
use super::*;

pub(super) const ORIGINAL: &str = r#"["project-A","bot-A",1]"#;

#[test]
fn project_binding_survives_reopen_and_cannot_be_omitted_or_replaced() {
    for (name, reply) in [
        (
            "bound-success",
            DiscloseReply::Delivered {
                receipt: "receipt-1".into(),
            },
        ),
        ("bound-unknown", DiscloseReply::Unknown),
    ] {
        let db = TempDb::new(name);
        let core = db.open();
        let (session, mut send, revoke, mut port) = select(&core, Ok(reply));
        // 项目交接不绑定工具 Run。请求号、用途和目的地沿用原值。
        send.run_id = None;
        port.confirmed.run_id = None;
        let disclose = |core: &Core, input: &str| {
            core.compose_materials_disclose_reference_bound(&session, NOW, &send, input, &port)
        };
        let first = disclose(&core, ORIGINAL);
        let state = if name == "bound-unknown" {
            assert_eq!(first, Err(Failure::Unknown));
            "unknown"
        } else {
            assert_eq!(first.as_ref().unwrap().receipt, "receipt-1");
            "delivered"
        };
        drop(core);
        let reopened = db.open();
        assert_eq!(disclose(&reopened, ORIGINAL), first);
        for different in [
            r#"["project-B","bot-A",1]"#,
            r#"["project-A","bot-B",1]"#,
            r#"["project-A","bot-A",2]"#,
            r#"["project-A",null,null]"#,
        ] {
            assert!(matches!(
                disclose(&reopened, different),
                Err(Failure::Conflict(_))
            ));
        }
        assert!(matches!(
            reopened.compose_materials_disclose_reference(&session, NOW, &send, &port),
            Err(Failure::Conflict(_))
        ));
        reopened
            .compose_materials_revoke_source(&session, NOW, &revoke)
            .unwrap();
        assert_eq!(disclose(&reopened, ORIGINAL), Err(Failure::Revoked));
        assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
        drop(reopened);
        db.check(&send, &revoke, state);
        let conn = Connection::open_with_flags(&db.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let frozen: String = conn.query_row(
            "SELECT frozen FROM files_requests WHERE request_id=?1 AND action='DiscloseReference'",
            [&send.request_id], |r| r.get(0)
        ).unwrap();
        let mut expected = serde_json::to_value(&send).unwrap();
        expected["projectInput"] = ORIGINAL.into();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&frozen).unwrap(),
            expected
        );
    }
}

#[test]
fn ordinary_disclosure_does_not_accept_a_project_binding_on_replay() {
    let db = TempDb::new("unbound");
    let core = db.open();
    let (session, send, _, port) = select(
        &core,
        Ok(DiscloseReply::Delivered {
            receipt: "ordinary".into(),
        }),
    );
    let bound =
        |input| core.compose_materials_disclose_reference_bound(&session, NOW, &send, input, &port);
    assert!(matches!(bound("  "), Err(Failure::Invalid(_))));
    assert_eq!((port.checks.get(), port.deliveries.get()), (0, 0));
    let original = core
        .compose_materials_disclose_reference(&session, NOW, &send, &port)
        .unwrap();
    assert!(matches!(bound(ORIGINAL), Err(Failure::Conflict(_))));
    assert_eq!(
        core.compose_materials_disclose_reference(&session, NOW + 1, &send, &port)
            .unwrap(),
        original
    );
    assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
    drop(core);
    let conn = Connection::open_with_flags(&db.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let frozen: String = conn
        .query_row(
            "SELECT frozen FROM files_requests WHERE request_id=?1",
            [&send.request_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(frozen, serde_json::to_value(&send).unwrap().to_string());
}
