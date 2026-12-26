use super::{
    err_code, facts_full, fresh, grant, harness, new_req, page, world_with_catalog_expiry,
    MockPort, EXPIRES, NOW,
};
use crate::harness::{CatalogPage, NativeObservation};
use crate::Core;
use handoff::api::code;
use handoff::api::harness::{
    InspectNativeSession, ReadHarness, RefreshHarnessCapabilities, SubscribeNativeSession,
};

#[test]
fn rfc3339_parsing_strict_and_fail_closed() {
    use crate::harness::time::parse_rfc3339_millis as p;
    // The same instant written with different offsets compares equal.
    assert_eq!(p("2026-12-25T08:00:00+08:00"), p("2026-12-25T00:00:00Z"));
    // Offsets can push the local date across a day boundary.
    assert_eq!(p("2026-12-26T01:00:00+02:00"), p("2026-12-25T23:00:00Z"));
    // Fractional seconds truncate to milliseconds.
    assert_eq!(
        p("2026-12-25T00:00:00.5Z"),
        p("2026-12-25T00:00:00Z").map(|v| v + 500)
    );
    assert_eq!(p("2026-12-25T00:00:00.5009Z"), p("2026-12-25T00:00:00.5Z"));
    // Leap years and month lengths are validated.
    assert!(p("2024-02-29T00:00:00Z").is_some());
    assert_eq!(p("2026-02-29T00:00:00Z"), None);
    assert_eq!(p("2026-02-30T00:00:00Z"), None);
    assert_eq!(p("2026-13-01T00:00:00Z"), None);
    assert_eq!(p("2026-12-25T24:00:00Z"), None);
    assert_eq!(p("2026-12-25T00:00:60Z"), None);
    assert_eq!(p("2026-12-25T00:00:00+99:99"), None);
    assert_eq!(p("2026-12-25T00:00:00+08:60"), None);
    // Malformed input, a missing offset and trailing garbage fail closed.
    assert_eq!(p("not-a-time"), None);
    assert_eq!(p(""), None);
    assert_eq!(p("2026-12-25T00:00:00"), None);
    assert_eq!(p("2026-12-25 00:00:00Z"), None);
    assert_eq!(p("2026-12-25T00:00:00Zjunk"), None);
}

#[test]
fn refresh_time_gate_compares_instants_not_text() {
    // Review probe P1: the grant deadline "+08:00" is the same instant as
    // 00:00Z; five hours later the grant is long expired even though the
    // text still compares as later.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant(
        "g1",
        "vendorA",
        "account1",
        "profile1",
        "2026-12-25T08:00:00+08:00",
    ))
    .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = RefreshHarnessCapabilities {
        request_id: "r-tz".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
    };
    let mut port = MockPort {
        page: Some(page(&scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "2026-12-25T05:00:00Z", &req)),
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.catalog_calls, 0, "过期读权下禁止外调");
    // At the exact deadline the grant is already expired.
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "2026-12-25T08:00:00+08:00", &req)),
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.catalog_calls, 0, "截止时刻起即过期");
    // Thirty minutes before the deadline the same request is admitted.
    assert!(core
        .harness_refresh_capabilities(&mut port, "2026-12-24T23:30:00Z", &req)
        .is_ok());
    assert_eq!(port.catalog_calls, 1);
}

#[test]
fn preview_time_gate_handles_fractional_seconds() {
    // Review probe P2: half a second past the deadline is expired even
    // though the text compares as earlier (`.` sorts before `Z`).
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00Z");
    let req = new_req(&world.scope, Some("m7"));
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route("2026-12-25T01:00:00.5Z", &req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    // The refusal persisted nothing: the next route is still the first.
    let ready = world
        .core
        .harness_preview_route("2026-12-25T00:30:00Z", &req)
        .unwrap();
    assert_eq!(ready.route.map(|r| r.id).as_deref(), Some("hroute-1"));
    // The deadline instant itself is already expired (截止时刻前生效).
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00Z");
    let req = new_req(&world.scope, Some("m7"));
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route("2026-12-25T01:00:00Z", &req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    // Review probe P3: a deadline with fractional seconds stays valid up
    // to the real instant; no false refusal.
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00.5Z");
    let req = new_req(&world.scope, Some("m7"));
    let ok = world
        .core
        .harness_preview_route("2026-12-25T01:00:00Z", &req)
        .unwrap();
    assert_eq!(ok.verdict, "ready");
}

#[test]
fn unparseable_times_fail_closed_everywhere() {
    let mut core = Core::memory().unwrap();
    // Grant registration rejects an unparseable deadline.
    assert_eq!(
        err_code(
            core.harness_register_read_grant(&grant(
                "g1", "vendorA", "account1", "profile1", "明年"
            ))
        ),
        code::INVALID
    );
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    // An unparseable caller `now` refuses the refresh before any port call.
    let req = RefreshHarnessCapabilities {
        request_id: "r-bad-now".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
    };
    let mut port = MockPort {
        page: Some(page(&scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "现在", &req)),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 0);
    assert!(core
        .harness_refresh_capabilities(&mut port, NOW, &req)
        .is_ok());
    // An unparseable subscribe deadline refuses before dedup and any call.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let bad_until = SubscribeNativeSession {
        request_id: "r-bad-until".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "later".to_string(),
    };
    let mut port = MockPort::default();
    assert_eq!(
        err_code(
            world
                .core
                .harness_subscribe_session(&mut port, NOW, &bad_until)
        ),
        code::INVALID
    );
    assert_eq!(port.subscribe_calls, 0);
    // Poll and sweep reject an unparseable caller `now`.
    assert_eq!(
        err_code(
            world
                .core
                .harness_poll_subscription(&mut port, "hsub-1", "soon")
        ),
        code::INVALID
    );
    assert_eq!(
        err_code(world.core.harness_sweep("soon", None)),
        code::INVALID
    );
    // A catalog page with an unparseable deadline is dropped; the accepted
    // catalog stays and the recorded failure replays without a new call.
    let mut world = fresh();
    let mut port = MockPort {
        page: Some(CatalogPage {
            expires_at: "unknown".to_string(),
            revision: 2,
            ..page(&world.scope, &facts_full(), 1, 2)
        }),
        ..Default::default()
    };
    let req = RefreshHarnessCapabilities {
        request_id: "r-bad-page".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: world.scope.selection,
    };
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 1, "读取合法，坏响应被丢弃");
    let req_new = new_req(&world.scope, Some("m7"));
    assert!(
        world.core.harness_preview_route(NOW, &req_new).is_ok(),
        "修订 1 的目录保持不变"
    );
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 1, "失败结果重放不重复外调");
}

#[test]
fn malformed_time_samples_fail_closed_at_every_entry() {
    let bad = [
        "2026-02-30T00:00:00Z",
        "2026-12-25T00:00:00+99:99",
        "2026-12-25T24:00:00Z",
        "2026-12-25T00:00:60Z",
        "not-a-time",
        "",
    ];
    for (i, sample) in bad.iter().enumerate() {
        let mut core = Core::memory().unwrap();
        assert_eq!(
            err_code(core.harness_register_read_grant(&grant(
                "g-bad", "vendorA", "account1", "profile1", sample
            ))),
            code::INVALID,
            "grant 有效期样本 {sample:?}"
        );
        let mut world = fresh();
        let session = world.bind_session("W", "a7");
        let read = ReadHarness {
            chat_id: "W".to_string(),
            harness_id: None,
            session_id: None,
        };
        assert_eq!(
            err_code(world.core.harness_read(sample, &read)),
            code::INVALID
        );
        let preview = new_req(&world.scope, Some("m7"));
        assert_eq!(
            err_code(world.core.harness_preview_route(sample, &preview)),
            code::INVALID
        );
        let mut port = MockPort {
            page: Some(page(&world.scope, &facts_full(), 1, 2)),
            observation: Some(NativeObservation {
                native_thread: "a7".to_string(),
                reachable: true,
                history: vec![],
                verified_at: NOW.to_string(),
            }),
            handle: Some("h".to_string()),
            ..Default::default()
        };
        let refresh = RefreshHarnessCapabilities {
            request_id: format!("r-r-{i}"),
            harness_id: "A".to_string(),
            scope_id: world.scope.scope_id.clone(),
            selection: world.scope.selection,
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut port, sample, &refresh)
            ),
            code::INVALID
        );
        let inspect = InspectNativeSession {
            request_id: format!("r-i-{i}"),
            session_id: session.id.clone(),
            scope_id: world.scope.scope_id.clone(),
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_inspect_session(&mut port, sample, &inspect)
            ),
            code::INVALID
        );
        let subscribe = SubscribeNativeSession {
            request_id: format!("r-s-{i}"),
            session_id: session.id.clone(),
            scope_id: world.scope.scope_id.clone(),
            until: EXPIRES.to_string(),
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_subscribe_session(&mut port, sample, &subscribe)
            ),
            code::INVALID
        );
        let bad_until = SubscribeNativeSession {
            request_id: format!("r-u-{i}"),
            until: sample.to_string(),
            ..subscribe.clone()
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_subscribe_session(&mut port, NOW, &bad_until)
            ),
            code::INVALID
        );
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_poll_subscription(&mut port, "hsub-1", sample)
            ),
            code::INVALID
        );
        assert_eq!(
            err_code(world.core.harness_sweep(sample, Some(&mut port))),
            code::INVALID
        );
        assert_eq!(
            (port.catalog_calls, port.inspect_calls, port.subscribe_calls),
            (0, 0, 0),
            "非法时间样本 {sample:?} 必须零外部调用"
        );
        assert!(port.unsubscribed.is_empty());

        // A catalog page carrying a malformed deadline is dropped and never
        // replaces the already accepted catalog.
        let mut bad_port = MockPort {
            page: Some(CatalogPage {
                expires_at: sample.to_string(),
                revision: 2,
                ..page(&world.scope, &facts_full(), 1, 2)
            }),
            ..Default::default()
        };
        let bad_refresh = RefreshHarnessCapabilities {
            request_id: format!("r-bad-page-{i}"),
            ..refresh.clone()
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut bad_port, NOW, &bad_refresh)
            ),
            code::INVALID
        );
        assert_eq!(bad_port.catalog_calls, 1);
        let still = world.core.harness_preview_route(NOW, &preview).unwrap();
        assert_eq!(still.verdict, "ready", "坏目录页 {sample:?} 不得污染目录");
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut bad_port, NOW, &bad_refresh)
            ),
            code::INVALID
        );
        assert_eq!(bad_port.catalog_calls, 1, "失败结果重放不重复外调");
    }
}
