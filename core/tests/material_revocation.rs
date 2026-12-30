//! P6 · 经 Core 门面登记、选择、披露和撤回。数据库仅在关库后只读取证。
use handoff::api::files::{
    DiscloseReference, PreviewReference, RegisterMaterial, RevokeSource, SelectReference,
};
use records::compose::SessionPrincipal;
use records::materials::{
    DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, Failure, PortResult,
    PreviewOutcome, SelectionPort, SelectionSnapshot, STATE_REVOKED,
};
use records::Core;
use rusqlite::{Connection, OpenFlags};
use std::cell::Cell;
use std::path::PathBuf;

#[path = "material_revocation/binding.rs"]
mod binding;

const NOW: i64 = 1_798_156_800;

struct TempDb(PathBuf);
impl TempDb {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("p6-{name}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir.join("records.sqlite"))
    }

    fn open(&self) -> Core {
        Core::open(&self.0).unwrap()
    }

    fn check(&self, send: &DiscloseReference, revoke: &RevokeSource, state: &str) {
        let db = Connection::open_with_flags(&self.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT count(*) FROM files_disclosures"), 1);
        assert_eq!(
            count("SELECT count(*) FROM files_requests WHERE action='DiscloseReference'"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM files_versions WHERE content IS NOT NULL"),
            0
        );
        let (reference, destination, status, receipt): (String, String, String, Option<String>) =
            db.query_row(
                "SELECT reference_id,destination_id,state,receipt FROM files_disclosures",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(reference, send.reference_id);
        assert_eq!(destination, send.destination_id);
        assert_eq!(status, state);
        assert_eq!(
            receipt.as_deref(),
            (state == "delivered").then_some("receipt-1")
        );
        let events = records::materials::events(&db).unwrap();
        let mut revoked = events
            .iter()
            .filter(|e| e.kind == "SourceChanged" && e.payload["state"] == STATE_REVOKED);
        let event = revoked.next().unwrap();
        assert_eq!(event.payload["sourceId"], revoke.source_id);
        assert_eq!(event.payload["revision"], revoke.expected_revision + 1);
        assert!(revoked.next().is_none());
        assert!(events.iter().all(|e| !e.payload.to_string().contains('😀')));
    }
}
impl Drop for TempDb {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

struct Snapshot;
impl SelectionPort for Snapshot {
    fn resolve(&self, actor: &str, id: &str) -> Option<SelectionSnapshot> {
        assert_eq!((actor, id), ("reader", "selection"));
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "origin".into(),
            account_id: "account".into(),
            root_id: "root".into(),
            host_id: Some("host".into()),
            object_id: "file".into(),
            content_id: "content-c".into(),
            kind: "text".into(),
            content: Some("甲😀乙".into()),
            seq: 1,
            observed_at: "2026-12-25T00:00:00Z".into(),
        })
    }
}

struct Recipient {
    confirmed: DiscloseRequest,
    reply: PortResult<DiscloseReply>,
    checks: Cell<usize>,
    deliveries: Cell<usize>,
}
impl DisclosePort for Recipient {
    fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
        self.checks.set(self.checks.get() + 1);
        if req == &self.confirmed {
            DiscloseVerdict::Approved
        } else {
            DiscloseVerdict::Denied
        }
    }
    fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        assert_eq!(req, &self.confirmed);
        self.deliveries.set(self.deliveries.get() + 1);
        self.reply.clone()
    }
}

fn select(
    core: &Core,
    reply: PortResult<DiscloseReply>,
) -> (SessionPrincipal, DiscloseReference, RevokeSource, Recipient) {
    let session = SessionPrincipal::for_user(
        "reader",
        "origin",
        "account",
        "profile",
        "archive",
        "scope",
        &["read", "write", "disclose"],
    );
    let material = core
        .compose_materials_register_material(
            &session,
            NOW,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "selection".into(),
                source_id: None,
                expected_revision: None,
            },
            &Snapshot,
        )
        .unwrap();
    let reference = core
        .compose_materials_select_reference(
            &session,
            NOW,
            &SelectReference {
                request_id: "select".into(),
                material_id: material.material.id,
                version_id: material.version.id.clone(),
                expected_revision: material.material.revision,
                start: Some(3),
                end: Some(1),
            },
        )
        .unwrap()
        .reference;
    let send = DiscloseReference {
        request_id: "disclose".into(),
        reference_id: reference.id.clone(),
        expected_revision: reference.revision,
        destination_id: "receiver".into(),
        purpose_id: "review".into(),
        run_id: Some("run-1".into()),
    };
    let revoke = RevokeSource {
        request_id: "revoke".into(),
        source_id: material.source.id,
        expected_revision: material.source.revision,
    };
    let port = Recipient {
        confirmed: DiscloseRequest {
            actor: "reader".into(),
            reference_id: reference.id,
            destination_id: "receiver".into(),
            purpose_id: "review".into(),
            run_id: Some("run-1".into()),
            version_id: material.version.id,
            content_id: "content-c".into(),
            text: "😀".into(),
        },
        reply,
        checks: Cell::new(0),
        deliveries: Cell::new(0),
    };
    (session, send, revoke, port)
}

#[test]
fn p6_c06_normal() {
    let db = TempDb::new("normal");
    let core = db.open();
    let (session, send, revoke, port) = select(
        &core,
        Ok(DiscloseReply::Delivered {
            receipt: "receipt-1".into(),
        }),
    );
    let result = core
        .compose_materials_disclose_reference(&session, NOW, &send, &port)
        .unwrap();
    assert_eq!(result.receipt, "receipt-1");
    assert_eq!(
        core.compose_materials_disclose_reference(&session, NOW, &send, &port)
            .unwrap(),
        result
    );
    assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
    let revoked = core
        .compose_materials_revoke_source(&session, NOW, &revoke)
        .unwrap();
    assert_eq!(revoked.source.state, STATE_REVOKED);
    assert_eq!(revoked.affected_references, [send.reference_id.clone()]);
    assert_eq!(revoked.cache_cleared, 1);
    assert_eq!(
        revoked.retained,
        [format!("{}:receiver", result.disclosure_id)]
    );
    assert!(revoked.pending_cleanup.is_empty());
    drop(core);
    db.check(&send, &revoke, "delivered");
}

#[test]
fn p6_c06_reject() {
    let db = TempDb::new("lost");
    let core = db.open();
    let (session, send, revoke, port) = select(&core, Err(Failure::Unknown));
    let attempt = |core: &Core, req: &DiscloseReference| {
        core.compose_materials_disclose_reference(&session, NOW, req, &port)
    };
    for changed in [
        DiscloseReference {
            destination_id: "other".into(),
            ..send.clone()
        },
        DiscloseReference {
            purpose_id: "other".into(),
            ..send.clone()
        },
        DiscloseReference {
            run_id: Some("other".into()),
            ..send.clone()
        },
    ] {
        assert_eq!(attempt(&core, &changed), Err(Failure::Denied));
    }
    assert_eq!(port.deliveries.get(), 0);
    assert_eq!(attempt(&core, &send), Err(Failure::Unknown));
    assert_eq!(attempt(&core, &send), Err(Failure::Unknown));
    let changed_id = DiscloseReference {
        request_id: "other".into(),
        ..send.clone()
    };
    assert!(matches!(attempt(&core, &changed_id), Err(Failure::Busy(_))));
    let revoked = core
        .compose_materials_revoke_source(&session, NOW, &revoke)
        .unwrap();
    assert_eq!(
        revoked.retained,
        ["disclosure-1:receiver（回执未知，可能留存）"]
    );
    drop(core);
    let reopened = db.open();
    assert_eq!(
        reopened
            .compose_materials_revoke_source(&session, NOW, &revoke)
            .unwrap(),
        revoked
    );
    assert_eq!(attempt(&reopened, &send), Err(Failure::Revoked));
    assert_eq!(attempt(&reopened, &changed_id), Err(Failure::Revoked));
    let preview = PreviewReference {
        reference_id: send.reference_id.clone(),
        destination_id: Some(send.destination_id.clone()),
    };
    assert!(matches!(
        reopened.compose_materials_preview_reference(&session, NOW, &preview),
        Ok(PreviewOutcome::Revoked(_))
    ));
    assert_eq!((port.checks.get(), port.deliveries.get()), (4, 1));
    drop(reopened);
    db.check(&send, &revoke, "unknown");
}

#[test]
fn revoke_during_delivery_keeps_possible_copy_and_late_receipt() {
    struct InFlight<'a> {
        port: &'a Recipient,
        before_reply: &'a dyn Fn(),
    }

    impl DisclosePort for InFlight<'_> {
        fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
            self.port.authorize(req)
        }

        fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply> {
            let reply = self.port.deliver(req);
            (self.before_reply)();
            reply
        }
    }

    let db = TempDb::new("inflight");
    let core = db.open();
    let (session, send, revoke, port) = select(
        &core,
        Ok(DiscloseReply::Delivered {
            receipt: "receipt-1".into(),
        }),
    );
    let before_reply = || {
        let changed_id = DiscloseReference {
            request_id: "second".into(),
            ..send.clone()
        };
        assert!(matches!(
            core.compose_materials_disclose_reference(&session, NOW, &changed_id, &port),
            Err(Failure::Busy(_))
        ));
        let revoked = core
            .compose_materials_revoke_source(&session, NOW, &revoke)
            .unwrap();
        assert_eq!(
            revoked.retained,
            ["disclosure-1:receiver（回执未知，可能留存）"]
        );
    };
    let late = core
        .compose_materials_disclose_reference(
            &session,
            NOW,
            &send,
            &InFlight {
                port: &port,
                before_reply: &before_reply,
            },
        )
        .unwrap();
    assert_eq!(late.receipt, "receipt-1");
    assert_eq!(
        core.compose_materials_disclose_reference(&session, NOW, &send, &port),
        Err(Failure::Revoked)
    );
    assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
    drop(core);
    db.check(&send, &revoke, "delivered");
}

#[test]
fn empty_receipt_is_unknown_even_after_reopen() {
    let db = TempDb::new("empty");
    let core = db.open();
    let (session, send, revoke, port) = select(
        &core,
        Ok(DiscloseReply::Delivered {
            receipt: "  ".into(),
        }),
    );
    assert_eq!(
        core.compose_materials_disclose_reference(&session, NOW, &send, &port),
        Err(Failure::Unknown)
    );
    drop(core);
    let reopened = db.open();
    assert_eq!(
        reopened.compose_materials_disclose_reference(&session, NOW, &send, &port),
        Err(Failure::Unknown)
    );
    assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
    let revoked = reopened
        .compose_materials_revoke_source(&session, NOW, &revoke)
        .unwrap();
    assert_eq!(
        revoked.retained,
        ["disclosure-1:receiver（回执未知，可能留存）"]
    );
    drop(reopened);
    db.check(&send, &revoke, "unknown");
}

/// 与 #257 同版运行 cargo test -p records --test material_revocation -- --include-ignored。
#[test]
#[ignore = "组合回归，依赖 #257 的 MaterialsAccessAdapter 到期检查"]
fn expired_grant_blocks_preview_delivery_and_receipt_replay() {
    let db = TempDb::new("expiry");
    let core = db.open();
    let (session, send, revoke, port) = select(
        &core,
        Ok(DiscloseReply::Delivered {
            receipt: "receipt-1".into(),
        }),
    );
    let expired = session.clone().with_grant_expiry(1, NOW);
    let preview = PreviewReference {
        reference_id: send.reference_id.clone(),
        destination_id: Some(send.destination_id.clone()),
    };
    let shown = core.compose_materials_preview_reference(&expired, NOW, &preview);
    let sent = core.compose_materials_disclose_reference(&expired, NOW, &send, &port);
    let bound = core.compose_materials_disclose_reference_bound(
        &expired,
        NOW,
        &send,
        binding::ORIGINAL,
        &port,
    );
    assert_eq!(
        (shown, sent, port.checks.get(), port.deliveries.get()),
        (Err(Failure::Expired), Err(Failure::Expired), 0, 0)
    );

    assert_eq!(bound, Err(Failure::Expired));

    // 未过期的同一范围构造原回执。重开后到期不能借原请求号读回。
    let delivered = core
        .compose_materials_disclose_reference(&session, NOW, &send, &port)
        .unwrap();
    drop(core);
    let reopened = db.open();
    assert_eq!(
        reopened.compose_materials_disclose_reference(&expired, NOW, &send, &port),
        Err(Failure::Expired)
    );
    assert_eq!(
        reopened
            .compose_materials_disclose_reference(&session, NOW, &send, &port)
            .unwrap(),
        delivered
    );
    assert_eq!((port.checks.get(), port.deliveries.get()), (1, 1));
    reopened
        .compose_materials_revoke_source(&session, NOW, &revoke)
        .unwrap();
    drop(reopened);
    db.check(&send, &revoke, "delivered");
}
