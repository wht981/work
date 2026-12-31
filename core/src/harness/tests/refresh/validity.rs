use super::super::{err_code, facts_full, fresh, grant, new_req, page, MockPort, World, EXPIRES};
use crate::harness::CatalogPage;
use handoff::api::code;

struct Database(std::path::PathBuf);

impl Database {
    fn reopen(world: &mut World) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let file = Self(std::env::temp_dir().join(format!(
            "work277-{}-{nonce}-{:?}.sqlite",
            std::process::id(),
            std::thread::current().id()
        )));
        world
            .core
            .db
            .backup(rusqlite::MAIN_DB, &file.0, None)
            .unwrap();
        world.core = crate::Core::open(&file.0).unwrap();
        file
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

fn counts(world: &World) -> (i64, i64, i64, i64, i64) {
    world
        .core
        .db
        .query_row(
            "SELECT (SELECT count(*) FROM harness_caps), (SELECT count(*) FROM harness_event),
                (SELECT count(*) FROM harness_route), (SELECT count(*) FROM dispatch_run),
                (SELECT count(*) FROM harness_read_log)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap()
}

#[test]
fn h5_reject_unrelated_or_skipped_supplements() {
    for (revision, evidence) in [(3, "another-source"), (4, "ev-1")] {
        let mut w = fresh();
        let req = new_req(&w.scope, Some("m7"));
        let mut port = MockPort {
            page: Some(CatalogPage {
                complete: false,
                ..page(&w.scope, &facts_full(), 1, 2)
            }),
            ..Default::default()
        };
        w.refresh(&mut port, "partial").unwrap();
        assert_eq!(err_code(w.preview(&req)), code::CAPABILITY_MISSING);
        port.page = Some(CatalogPage {
            evidence_id: evidence.into(),
            model_ids: vec!["m8".into()],
            ..page(&w.scope, &facts_full(), 1, revision)
        });
        for _ in 0..2 {
            assert_eq!(
                err_code(w.refresh(&mut port, "wrong")),
                code::REVISION_MISMATCH
            );
        }
        assert!(w.preview(&req).is_err());
        assert_eq!(counts(&w), (2, 2, 0, 0, 3));
        port.page = Some(page(&w.scope, &facts_full(), 1, 3));
        assert!(w.refresh(&mut port, "next").unwrap().capabilities.complete);
        assert_eq!(port.catalog_calls, 3);
        assert_eq!(counts(&w), (3, 3, 0, 0, 4));
    }
}

#[test]
fn h5_same_revision_after_conflict_cannot_restore_an_old_route() {
    let mut w = fresh();
    let req = new_req(&w.scope, Some("m7"));
    let (chat, pin) = super::super::catalog::pins(w.preview(&req).unwrap().route.unwrap().id);
    let good = page(&w.scope, &facts_full(), 1, 1);
    let mut port = MockPort {
        page: Some(CatalogPage {
            model_ids: vec!["m8".into()],
            ..good.clone()
        }),
        ..Default::default()
    };
    assert_eq!(
        err_code(w.refresh(&mut port, "removed")),
        code::REVISION_MISMATCH
    );
    port.page = None;
    assert_eq!(
        err_code(w.refresh(&mut port, "lost")),
        code::TEMPORARILY_UNAVAILABLE
    );
    let _db = Database::reopen(&mut w);
    port.page = Some(good);
    for _ in 0..2 {
        assert_eq!(
            err_code(w.refresh(&mut port, "late")),
            code::REVISION_MISMATCH
        );
    }
    assert!(w.refresh(&mut port, "r-catalog").unwrap().replayed);
    assert!(w.core.harness_resolve_target(&chat, &pin).is_err());
    assert_eq!(counts(&w), (1, 1, 1, 0, 4));
    port.page = Some(page(&w.scope, &facts_full(), 1, 2));
    w.refresh(&mut port, "verified").unwrap();
    assert!(w.core.harness_resolve_target(&chat, &pin).is_err());
    assert!(w.preview(&req).unwrap().route.is_some());
    assert_eq!(port.catalog_calls, 4);
    assert_eq!(counts(&w), (2, 2, 2, 0, 5));
}

#[test]
fn h5_replacement_grant_cannot_approve_an_inflight_read() {
    let mut w = fresh();
    let db = Database::reopen(&mut w);
    let mut other = crate::Core::open(&db.0).unwrap();
    let mut port = MockPort {
        page: Some(page(&w.scope, &facts_full(), 1, 2)),
        before_catalog_reply: Some(Box::new(move || {
            other.harness_revoke_read_grant("g1").unwrap();
            other
                .harness_register_read_grant(&grant(
                    "replacement",
                    "vendorA",
                    "account1",
                    "profile1",
                    EXPIRES,
                ))
                .unwrap();
        })),
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(
            err_code(w.refresh(&mut port, "swapped")),
            code::REVISION_MISMATCH
        );
    }
    assert_eq!(port.catalog_calls, 1);
    assert_eq!(counts(&w), (1, 1, 0, 0, 2));
    w.refresh(&mut port, "renew").unwrap();
    assert_eq!(port.catalog_calls, 2);
    assert_eq!(counts(&w), (2, 2, 0, 0, 3));
}

#[test]
fn h5_late_reply_cannot_overwrite_a_newer_read_of_the_same_revision() {
    let mut w = fresh();
    let req = new_req(&w.scope, Some("m7"));
    let (chat, pin) = super::super::catalog::pins(w.preview(&req).unwrap().route.unwrap().id);
    let db = Database::reopen(&mut w);
    let mut concurrent = World {
        core: crate::Core::open(&db.0).unwrap(),
        scope: w.scope.clone(),
    };
    let mut port = MockPort {
        page: Some(page(&w.scope, &facts_full(), 1, 1)),
        before_catalog_reply: Some(Box::new(move || {
            let mut newer = MockPort {
                page: Some(CatalogPage {
                    complete: false,
                    missing: Some("page2".into()),
                    ..page(&concurrent.scope, &facts_full(), 1, 1)
                }),
                ..Default::default()
            };
            assert_eq!(
                err_code(concurrent.refresh(&mut newer, "missing")),
                code::REVISION_MISMATCH
            );
            assert_eq!(newer.catalog_calls, 1);
        })),
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(
            err_code(w.refresh(&mut port, "slow")),
            code::REVISION_MISMATCH
        );
    }
    assert_eq!(port.catalog_calls, 1);
    assert!(w.core.harness_resolve_target(&chat, &pin).is_err());
    assert!(w.preview(&req).is_err());
    assert_eq!(counts(&w), (1, 1, 1, 0, 3));
}

#[test]
fn h5_withdrawal_blocks_new_reads_and_replays_before_the_port() {
    let mut w = fresh();
    let mut port = MockPort {
        page: Some(page(&w.scope, &facts_full(), 1, 2)),
        ..Default::default()
    };
    w.core.harness_revoke_read_grant("g1").unwrap();
    let changes = w.core.db.total_changes();
    for id in ["r-catalog", "fresh"] {
        assert_eq!(
            err_code(w.refresh(&mut port, id)),
            code::AUTHORIZATION_WITHDRAWN
        );
    }
    assert_eq!(port.catalog_calls, 0);
    assert_eq!(w.core.db.total_changes(), changes);
    assert_eq!(counts(&w), (1, 1, 0, 0, 1));
}
