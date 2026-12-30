use super::fixture::*;
use handoff::api::files::{DiscloseReference, Reference};
use records::materials::*;
use std::cell::{Cell, RefCell};

/// A synthetic recipient. Only an explicitly supplied, exact permit can
/// match. Count actual delivery independently of the authorization decision.
#[derive(Default)]
pub struct Recipient {
    pub permit: Option<DiscloseRequest>,
    pub checks: Cell<usize>,
    pub seen: RefCell<Vec<DiscloseRequest>>,
    pub lost: bool,
}

pub fn permit(r: &Reference, dest: &str) -> DiscloseRequest {
    DiscloseRequest {
        actor: "owner".into(),
        reference_id: r.id.clone(),
        destination_id: dest.into(),
        purpose_id: "work".into(),
        version_id: r.version_id.clone(),
        content_id: "content-v1".into(),
        text: PIECE.into(),
        run_id: None,
    }
}
pub fn request(r: &Reference, dest: &str) -> DiscloseReference {
    DiscloseReference {
        request_id: "single-intent".into(),
        reference_id: r.id.clone(),
        expected_revision: r.revision,
        destination_id: dest.into(),
        purpose_id: "work".into(),
        run_id: None,
    }
}
impl DisclosePort for Recipient {
    fn authorize(&self, r: &DiscloseRequest) -> DiscloseVerdict {
        self.checks.set(self.checks.get() + 1);
        if self.permit.as_ref() == Some(r) {
            DiscloseVerdict::Approved
        } else {
            DiscloseVerdict::Denied
        }
    }
    fn deliver(&self, r: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.seen.borrow_mut().push(r.clone());
        if self.lost {
            Ok(DiscloseReply::Unknown)
        } else {
            Ok(DiscloseReply::Delivered {
                receipt: "received-once".into(),
            })
        }
    }
}
impl Recipient {
    pub fn send(&self, f: &Case, q: &DiscloseReference) -> PortResult<DiscloseOutcome> {
        f.core
            .compose_materials_disclose_reference(&f.user, NOW, q, self)
    }
    pub fn once(&self, f: &Case, r: &Reference, dest: &str, state: &str) {
        assert_eq!(*self.seen.borrow(), [permit(r, dest)]);
        assert_eq!(f.count("SELECT count(*) FROM files_disclosures"), 1);
        let n: i64 = f
            .observer()
            .query_row(
                "SELECT count(*) FROM files_disclosures
             WHERE reference_id=?1 AND reference_revision=?2 AND destination_id=?3
             AND purpose_id='work' AND run_id IS NULL AND state=?4",
                rusqlite::params![r.id, r.revision, dest, state],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }
}

#[test]
fn p8_c06_normal() {
    let f = Case::new();
    let r = f.register("v1").unwrap();
    let a = f.select(&r);
    let sink = Recipient {
        permit: Some(permit(&a, DEST)),
        ..Default::default()
    };
    let q = request(&a, DEST);
    let result = sink.send(&f, &q).unwrap();
    assert_eq!(result.receipt, "received-once");
    let f = f.reopen();
    assert_eq!(sink.send(&f, &q).unwrap(), result);
    assert_eq!(sink.checks.get(), 1);
    let rev = f.revoke(&r);
    assert!(rev.cache_cleared > 0 && rev.pending_cleanup.is_empty());
    assert!(rev.affected_references.contains(&a.id));
    assert!(rev
        .retained
        .iter()
        .any(|s| s.contains(&result.disclosure_id) && s.contains(DEST)));
    let f = f.reopen();
    assert!(matches!(f.preview(&a), PreviewOutcome::Revoked(_)));
    assert_eq!(
        f.count("SELECT count(*) FROM files_versions WHERE content IS NOT NULL"),
        0
    );
    sink.once(&f, &a, DEST, "delivered");
}

#[test]
fn p8_c06_reject() {
    let f = Case::new();
    let r = f.register("v1").unwrap();
    let a = f.select(&r);
    let sink = Recipient {
        permit: Some(permit(&a, DEST)),
        lost: true,
        ..Default::default()
    };
    let wrong = DiscloseReference {
        request_id: "different".into(),
        ..request(&a, "bot-red/v2@env-b")
    };
    assert_eq!(sink.send(&f, &wrong), Err(Failure::Denied));
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(f.count("SELECT count(*) FROM files_disclosures"), 0);
    let q = request(&a, DEST);
    assert_eq!(sink.send(&f, &q), Err(Failure::Unknown));
    let f = f.reopen();
    assert_eq!(sink.send(&f, &q), Err(Failure::Unknown));
    let rev = f.revoke(&r);
    assert_eq!(rev.retained.len(), 1);
    assert!(rev.retained[0].contains(DEST));
    let f = f.reopen();
    assert_eq!(sink.send(&f, &q), Err(Failure::Revoked));
    assert_eq!(
        f.count("SELECT count(*) FROM files_disclosures WHERE receipt IS NOT NULL"),
        0
    );
    assert_eq!(sink.checks.get(), 2);
    sink.once(&f, &a, DEST, "unknown");
}
