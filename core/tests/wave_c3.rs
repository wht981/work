//! C3 uses P8's isolated Core without execution ports. The shared fixture
//! also has disclosure helpers unrelated to this benchmark.
#[path = "wave_c3/budget.rs"]
mod budget;
#[allow(dead_code)]
#[path = "project_journey/fixture.rs"]
mod fixture;
#[path = "wave_c3/seed.rs"]
mod seed;

use fixture::{Case, NOW};
use handoff::api::events::{QueryView, RebuildView, ViewQuery};
use records::events::{Failure, ViewPageResult};

fn query(f: &Case, anchor: &str, entry: &str, limit: i64) -> ViewQuery {
    ViewQuery {
        id: format!("c3-{entry}"),
        entry: entry.into(),
        anchor_id: anchor.into(),
        scope_id: f.user.scope().into(),
        mode: if entry == "Chat" {
            "progress"
        } else {
            "unresolved"
        }
        .into(),
        term: None,
        day: None,
        zone: None,
        limit,
    }
}

fn page(f: &Case, q: &ViewQuery, cursor: Option<String>) -> Result<ViewPageResult, Failure> {
    f.core.compose_query_view(
        &f.user,
        NOW,
        &QueryView {
            query_id: q.id.clone(),
            page_cursor_id: cursor,
        },
        q,
    )
}

fn rebuild(f: &Case, q: &ViewQuery) -> Result<ViewPageResult, Failure> {
    f.core.compose_rebuild_view(
        &f.user,
        NOW,
        &RebuildView {
            query_id: q.id.clone(),
        },
    )
}

fn register_empty(f: &Case, q: &ViewQuery) {
    let empty = page(f, q, None).unwrap();
    assert!(empty.rows.is_empty() && empty.page.row_ids.is_empty());
    assert!(empty.page.page_cursor_id.is_none());
    assert!(empty.page.change_cursor_id.is_some());
}

#[test]
fn wave_c3_normal() {
    budget::run();
}

#[test]
fn wave_c3_reject() {
    let f = Case::new();
    let (mut project, ids) = seed::tasks(&f, 7);
    let q = query(&f, &project.id, "Task", 2);
    register_empty(&f, &q);
    let first = rebuild(&f, &q).unwrap();
    let tied = &first.rows[0].updated_at;
    assert!(!tied.is_empty());
    let check = |p: &ViewPageResult, expected: &[String]| {
        assert_eq!(
            p.rows
                .iter()
                .map(|r| r.source_id.clone())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            p.page.row_ids,
            p.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
        );
        assert!(p.rows.iter().all(|r| r.updated_at == *tied));
        assert_eq!(p.page.as_of, first.page.as_of);
        assert_ne!(
            p.page.page_cursor_id.is_some(),
            p.page.change_cursor_id.is_some()
        );
    };
    check(&first, &ids[..2]);
    // Remove a full middle page and one more row from the following page.
    for id in &ids[2..5] {
        f.link(&mut project, &format!("remove-{id}"), "Task", id, 1, false);
    }
    let empty = page(&f, &q, Some(first.page.page_cursor_id.clone().unwrap())).unwrap();
    check(&empty, &[]);
    let partial = page(&f, &q, Some(empty.page.page_cursor_id.unwrap())).unwrap();
    check(&partial, &ids[5..6]);
    let tail = page(&f, &q, Some(partial.page.page_cursor_id.unwrap())).unwrap();
    check(&tail, &ids[6..]);
    assert!(tail.page.page_cursor_id.is_none());

    let grant = |id| {
        f.core
            .execution_register_read_grant(
                id,
                f.user.source_id(),
                f.user.account_id(),
                f.user.profile_id(),
                "2027-01-02T00:00:00Z",
            )
            .unwrap()
    };
    grant("before");
    let fresh = rebuild(&f, &q).unwrap();
    check(&fresh, &ids[..2]);
    let cursor = fresh.page.page_cursor_id.unwrap();
    let count = || f.count("SELECT count(*) FROM events_cursors");
    let before = count();
    assert!(f.core.execution_revoke_read_grant("before").unwrap());
    assert_eq!(page(&f, &q, Some(cursor.clone())), Err(Failure::Denied));
    assert_eq!(rebuild(&f, &q), Err(Failure::Denied));
    grant("after");
    assert!(matches!(page(&f, &q, Some(cursor)), Err(Failure::Reset(_))));
    assert_eq!(count(), before);
    let again = rebuild(&f, &q).unwrap();
    check(&again, &ids[..2]);
    let end = page(&f, &q, Some(again.page.page_cursor_id.unwrap())).unwrap();
    check(&end, &ids[5..]);
    assert!(end.page.page_cursor_id.is_none());
    assert_eq!(count(), before + 2);
}

#[test]
fn withdrawn_materials_keep_only_the_version_index() {
    use handoff::api::files::RevokeSource;
    use records::materials::Failure as MaterialFailure;

    let f = Case::new();
    let picks = seed::Picks::default();
    let (request, expected) = seed::materials(&f, &picks, 33);
    let browse = |user| {
        f.core
            .compose_materials_browse_materials(user, NOW, &request)
    };
    let before = browse(&f.user).unwrap();
    assert_eq!(before.materials.len(), expected.len());
    assert!(before.materials.iter().all(|item| item.retained));
    let denied = f.user.clone().without_permission("read");
    assert_eq!(browse(&denied), Err(MaterialFailure::Denied));
    let outcome = f
        .core
        .compose_materials_revoke_source(
            &f.user,
            NOW,
            &RevokeSource {
                request_id: "withdraw".into(),
                source_id: request.source_id.clone(),
                expected_revision: before.source.revision,
            },
        )
        .unwrap();
    assert_eq!(outcome.cache_cleared, expected.len());
    let after = browse(&f.user).unwrap();
    assert_eq!(after.source.state, "revoked");
    assert_eq!(after.materials.len(), expected.len());
    for (item, (id, version)) in after.materials.iter().zip(&expected) {
        assert_eq!(&item.material.id, id);
        assert!(!item.retained);
        assert_eq!(item.versions.len(), 1);
        assert_eq!(&item.versions[0].id, version);
    }
    assert_eq!(picks.0.get(), expected.len());
}
