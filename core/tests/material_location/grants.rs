use super::{grants, owner, select, Database, Files, NOW};
use handoff::api::files::{
    BrowseMaterials, DiscloseReference, PreviewReference, RegisterMaterial, SelectReference,
};
use records::compose::MaterialsAccessAdapter;
use records::materials::{
    AccessPort, AccessRequest, AccessVerdict, DisclosePort, DiscloseReply, DiscloseRequest,
    DiscloseVerdict, Failure, PortResult, PreviewOutcome, ReadOutcome,
};
use rusqlite::Connection;
use std::cell::Cell;

#[test]
fn invalid_session_revision_cannot_read_or_replay_a_selected_fragment() {
    let db = Database::new("revision");
    let core = db.open();
    let files = Files::default();
    let selected = select(&core, &files);
    let read = |key, revision| {
        let reader = owner()
            .without_permission("write")
            .with_grant_expiry(revision, NOW + 500);
        core.compose_materials_read_material(
            &reader,
            NOW,
            key,
            &selected.read,
            &grants(),
            Some(&files),
        )
    };
    for revision in [0, -1] {
        let result = read("new", revision);
        assert_eq!(files.reads.get(), 0);
        assert_eq!(result, Err(Failure::Denied));
    }
    assert!(matches!(read("new", 7), Ok(ReadOutcome::Content(c)) if c.text == "😀"));
    assert_eq!(read("new", 0), Err(Failure::Denied));
    assert_eq!(files.reads.get(), 1);
}

#[test]
fn expiry_blocks_registration_and_browse_at_the_boundary() {
    let db = Database::new("expiry");
    let core = db.open();
    let selected = select(&core, &Files::default());
    let session = owner().with_grant_expiry(3, NOW);
    let browse = |now| {
        core.compose_materials_browse_materials(
            &session,
            now,
            &BrowseMaterials {
                source_id: selected.inspect.source_id.clone(),
                material_id: Some(selected.material.clone()),
                version_ids: Some(vec![selected.version.clone(), selected.version.clone()]),
            },
        )
    };
    let diff = browse(NOW - 1).unwrap().diff.unwrap();
    assert_eq!((diff.equal, diff.added, diff.removed), (true, 0, 0));
    for now in [NOW, NOW + 1] {
        assert_eq!(browse(now), Err(Failure::Expired));

        let replay = core.compose_materials_register_material(
            &session,
            now,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "pick".into(),
                source_id: None,
                expected_revision: None,
            },
            &Files::default(),
        );
        assert_eq!(replay, Err(Failure::Expired));
    }
}

#[test]
fn expiry_blocks_preview_and_reference_replay() {
    let db = Database::new("preview");
    let core = db.open();
    let selected = select(&core, &Files::default());
    let req = SelectReference {
        request_id: "reverse".into(),
        material_id: selected.material,
        version_id: selected.version,
        expected_revision: 1,
        start: Some(3),
        end: Some(1),
    };
    let reference = core
        .compose_materials_select_reference(&owner(), NOW - 2, &req)
        .unwrap()
        .reference;
    drop(core);
    let core = db.open();
    let session = owner().with_grant_expiry(1, NOW);
    for destination_id in [None, Some("receiver".into())] {
        let query = PreviewReference {
            reference_id: reference.id.clone(),
            destination_id,
        };
        let preview = |who: &records::compose::SessionPrincipal, now| {
            core.compose_materials_preview_reference(who, now, &query)
        };
        let PreviewOutcome::Excerpt(excerpt) = preview(&session, NOW - 1).unwrap() else {
            panic!("未返回有效片段")
        };
        assert_eq!(excerpt.text.as_deref(), Some("😀"));
        for now in [NOW, NOW + 1] {
            assert_eq!(preview(&session, now), Err(Failure::Expired));
        }
        let renewed = owner().with_grant_expiry(2, NOW + 2);
        assert!(matches!(
            preview(&renewed, NOW + 1),
            Ok(PreviewOutcome::Excerpt(_))
        ));
        assert_eq!(
            preview(&renewed.without_permission("read"), NOW + 1),
            Err(Failure::Denied)
        );
    }
    assert_eq!(
        core.compose_materials_select_reference(&session, NOW, &req),
        Err(Failure::Expired)
    );
}

struct Recipient {
    confirmed: DiscloseRequest,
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
        Ok(DiscloseReply::Delivered {
            receipt: "receipt".into(),
        })
    }
}

#[test]
fn expiry_precedes_recipient_permission_and_cached_disclosure() {
    let db = Database::new("disclosure");
    let core = db.open();
    let selected = select(&core, &Files::default());
    let sender = owner().with_permission("disclose");
    let request = DiscloseReference {
        request_id: "send".into(),
        reference_id: selected.read.reference_id,
        expected_revision: selected.read.expected_revision,
        destination_id: "receiver".into(),
        purpose_id: "review".into(),
        run_id: None,
    };
    let recipient = Recipient {
        confirmed: DiscloseRequest {
            actor: sender.actor_id().into(),
            reference_id: request.reference_id.clone(),
            destination_id: "receiver".into(),
            purpose_id: "review".into(),
            run_id: None,
            version_id: selected.version,
            content_id: "content-a".into(),
            text: "😀".into(),
        },
        checks: Cell::new(0),
        deliveries: Cell::new(0),
    };
    let send = |expires| {
        core.compose_materials_disclose_reference(
            &sender.clone().with_grant_expiry(1, expires),
            NOW,
            &request,
            &recipient,
        )
    };
    let counts = || (recipient.checks.get(), recipient.deliveries.get());
    let expired = send(NOW);
    assert_eq!(counts(), (0, 0));
    assert_eq!(expired, Err(Failure::Expired));
    assert_eq!(send(NOW + 1).unwrap().receipt, "receipt");
    assert_eq!(send(NOW), Err(Failure::Expired));
    assert_eq!(counts(), (1, 1));
}

#[test]
fn matching_grant_never_repairs_invalid_authority_or_renumbers_a_revision() {
    let db = Database::new("scoped");
    let req = AccessRequest {
        actor: "alice".into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: Some("src".into()),
        scope_id: Some("scope".into()),
        object_id: Some("src".into()),
        destination_id: None,
        purpose_id: None,
    };
    let check = |revision, expires| {
        let session = owner().with_grant_expiry(revision, expires);
        MaterialsAccessAdapter::for_core(&db.open(), &session, NOW).authorize(&req)
    };
    let allowed = |revision| AccessVerdict::Granted {
        account_id: "account".into(),
        revision,
    };
    assert_eq!(check(7, NOW + 1), allowed(7));
    // 只在关库后构造隔离的授权记录，模拟损坏的修订及正常的正值。
    let conn = Connection::open(&db.0).unwrap();
    conn.execute_batch(
        "INSERT INTO dispatch_scope(id,revision,actor_id,origin_id,action,account_id,profile_id,
            target_id,target_version,content_ref,route_ref,capability_revision,limits_ref,
            expires_at,expires_at_ms,source_id,generation,approval_state)
         VALUES ('scope',1,'alice','origin','read','account','profile','src','v','c','route',
             1,'limits','2027-01-01T00:00:00Z',1798761600000,'source',1,'approved');
         INSERT INTO dispatch_grant(id,revision,scope_id,scope_revision,authority_id,permission,
            expires_at,expires_at_ms,revoked)
         VALUES ('grant',0,'scope',1,'alice','read','2027-01-01T00:00:00Z',1798761600000,0);",
    )
    .unwrap();
    drop(conn);
    assert_eq!(check(7, NOW + 1), AccessVerdict::Denied);
    Connection::open(&db.0)
        .unwrap()
        .execute("UPDATE dispatch_grant SET revision=11 WHERE id='grant'", [])
        .unwrap();
    assert_eq!(check(7, NOW + 1), allowed(11));
    assert_eq!(check(0, NOW + 1), AccessVerdict::Denied);
    assert_eq!(check(7, NOW), AccessVerdict::Expired);
}
