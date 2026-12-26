use super::{err_code, facts_full, fresh, grant, harness, new_req, page, MockPort, EXPIRES, NOW};
use crate::harness::store::registry;
use crate::harness::CatalogPage;
use crate::Core;
use handoff::api::code;
use handoff::api::harness::RefreshHarnessCapabilities;

#[test]
fn refresh_merges_supplementary_pages_within_scope() {
    // Review probe P4: page 1 (incomplete, mA) and page 2 (complete, mB)
    // of one scope's series merge into one catalog holding both.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut first = page(&scope, &facts_full(), 1, 1);
    first.complete = false;
    first.missing = Some("第二页缺失".to_string());
    first.model_ids = vec!["mA".to_string()];
    let mut port = MockPort {
        page: Some(first),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-p1".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap();
    assert!(!outcome.capabilities.complete);
    assert_eq!(outcome.capabilities.model_ids, vec!["mA".to_string()]);
    // While incomplete the catalog backs no preview (fail-closed kept).
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &new_req(&scope, Some("mA")))),
        code::CAPABILITY_MISSING
    );
    let mut second = page(&scope, &facts_full(), 1, 2);
    second.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(second),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-p2".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap();
    assert!(outcome.capabilities.complete);
    assert_eq!(
        outcome.capabilities.model_ids,
        vec!["mA".to_string(), "mB".to_string()],
        "补页与首页在范围内合并"
    );
    // A model carried by the first page backs a preview after the merge.
    let preview = core
        .harness_preview_route(NOW, &new_req(&scope, Some("mA")))
        .unwrap();
    assert_eq!(preview.verdict, "ready");
}

#[test]
fn refresh_new_series_replaces_complete_catalog() {
    // A page arriving over a complete catalog starts a new series and
    // replaces it wholesale, so withdrawn capabilities do not survive.
    let mut world = fresh();
    let mut replacement = page(&world.scope, &facts_full(), 1, 2);
    replacement.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(replacement),
        ..Default::default()
    };
    let outcome = world
        .core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-new-series".to_string(),
                harness_id: "A".to_string(),
                scope_id: world.scope.scope_id.clone(),
                selection: world.scope.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mB".to_string()]);
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route(NOW, &new_req(&world.scope, Some("m7")))
        ),
        code::CAPABILITY_MISSING
    );
    assert!(world
        .core
        .harness_preview_route(NOW, &new_req(&world.scope, Some("mB")))
        .is_ok());
}

#[test]
fn refresh_multi_page_merges_only_same_scope_and_revision_chain() {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope1 = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut first = page(&scope1, &facts_full(), 1, 1);
    first.complete = false;
    first.missing = Some("待补页".to_string());
    first.model_ids = vec!["mA".to_string()];
    let mut port = MockPort {
        page: Some(first),
        ..Default::default()
    };
    core.harness_refresh_capabilities(
        &mut port,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "r-s1-p1".to_string(),
            harness_id: "A".to_string(),
            scope_id: scope1.scope_id.clone(),
            selection: scope1.selection,
        },
    )
    .unwrap();

    // A different refresh operation (another chat's selection/scope) stays
    // isolated: its complete page neither inherits mA nor completes scope1.
    let scope2 = core
        .harness_select_scope("V", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    assert_ne!(scope2.scope_id, scope1.scope_id);
    let mut other = page(&scope2, &facts_full(), 1, 2);
    other.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(other.clone()),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s2-p1".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope2.scope_id.clone(),
                selection: scope2.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mB".to_string()]);
    let scope1_caps = registry::caps_current(&core.db, "A", &scope1.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(scope1_caps.model_ids, vec!["mA".to_string()]);
    assert!(!scope1_caps.complete);

    // A page from another scope drifting into scope1 is dropped, as is an
    // old revision; neither pollutes the open series.
    let mut drifted = other.clone();
    drifted.revision = 3;
    drifted.model_ids = vec!["mDrift".to_string()];
    let mut port = MockPort {
        page: Some(drifted),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-drift".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )),
        code::REVISION_MISMATCH
    );
    let mut port = MockPort {
        page: Some(page(&scope1, &facts_full(), 1, 0)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-old".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )),
        code::REVISION_MISMATCH
    );
    let mut port = MockPort {
        page: Some(CatalogPage {
            complete: false,
            model_ids: vec!["mOld".to_string()],
            ..page(&scope1, &facts_full(), 1, 1)
        }),
        ..Default::default()
    };
    let replay = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-same-rev".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.capabilities.model_ids, vec!["mA".to_string()]);
    let scope1_caps = registry::caps_current(&core.db, "A", &scope1.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(scope1_caps.model_ids, vec!["mA".to_string()]);
    assert!(!scope1_caps.complete);

    // Only the higher revision of the same scope completes and merges the
    // open series, keeping both pages' capabilities.
    let mut second = page(&scope1, &facts_full(), 1, 2);
    second.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(second),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-p2".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert!(outcome.capabilities.complete);
    assert_eq!(
        outcome.capabilities.model_ids,
        vec!["mA".to_string(), "mB".to_string()]
    );
    assert!(core
        .harness_preview_route(NOW, &new_req(&scope1, Some("mA")))
        .is_ok());
    assert!(core
        .harness_preview_route(NOW, &new_req(&scope1, Some("mB")))
        .is_ok());

    // A further refresh operation over the complete catalog replaces it
    // wholesale: old capabilities do not survive the new series.
    let mut third = page(&scope1, &facts_full(), 1, 3);
    third.model_ids = vec!["mC".to_string()];
    let mut port = MockPort {
        page: Some(third),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-p3".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mC".to_string()]);
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &new_req(&scope1, Some("mA")))),
        code::CAPABILITY_MISSING
    );
}
