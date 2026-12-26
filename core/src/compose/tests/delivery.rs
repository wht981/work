use super::full_session;
use super::now_iso;
use super::open_core;
use super::sql_count;
use super::FixedClock;
use super::OkEvidenceSource;
use crate::delivery::DeliveryApi;
use handoff::api::code;
use handoff::api::delivery::LinkEvidence;
use handoff::api::delivery::MarkReportUnavailable;
use handoff::api::delivery::RecordDecision;
use handoff::api::delivery::RegisterDelivery;

#[test]
fn delivery_superseded_actions_closed_and_report_unavailable_semantics() {
    let mut core = open_core();
    let session = full_session();
    let api = DeliveryApi::new("user-1");
    let mut av_ids = Vec::new();
    for (i, aid) in ["art-A", "art-B"].iter().enumerate() {
        api.ingest_artifact(&mut core.db, aid).unwrap();
        api.ingest_artifact_version(&mut core.db, &format!("av-{i}"), aid, "C", None, None)
            .unwrap();
        api.confirm_current_version(&mut core.db, aid, "C").unwrap();
        av_ids.push(format!("av-{i}"));
    }
    let report = api
        .ingest_report(
            &mut core.db,
            &handoff::api::delivery::Report {
                id: "rep-1".into(),
                source_id: "src-rep".into(),
                account_id: "acctR".into(),
                external_id: "ext-r1".into(),
                event_id: "ev-r1".into(),
                observed_at: now_iso(),
                recorded_at: now_iso(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    let d1 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "d1-reg".into(),
                report_ids: vec![report.id.clone()],
                artifact_version_ids: av_ids.clone(),
                recipient_id: "user-1".into(),
                criteria: "c1".into(),
                task_ids: vec!["task-X".into()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(d1.points.len(), 2);
    let le_input = LinkEvidence {
        request_id: "le-before-sup".into(),
        delivery_id: d1.delivery.id.clone(),
        expected_revision: d1.delivery.revision,
        report_id: report.id.clone(),
        target_id: d1.points[0].target_id.clone(),
        version: d1.points[0].version.clone(),
        criterion: "c1".into(),
        method: "manual".into(),
        finding: "pass".into(),
        supersedes_id: None,
        reason: None,
    };
    let le_first = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_input)
        .unwrap();

    let d1_cur_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let d2 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "d2-reg-sup".into(),
                report_ids: vec![report.id.clone()],
                artifact_version_ids: av_ids,
                recipient_id: "user-1".into(),
                criteria: "c1".into(),
                task_ids: vec!["task-X".into()],
                supersedes_id: Some(d1.delivery.id.clone()),
                expected_revision: Some(d1_cur_rev),
            },
        )
        .unwrap();
    assert_eq!(
        d2.delivery.supersedes_id.as_deref(),
        Some(d1.delivery.id.as_str())
    );

    let d1_now_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let ev_before = sql_count(&core.db, "SELECT count(*) FROM dapi_evidence");
    // Same-requestId pre-supersede replay still returns original result.
    let le_replay = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_input)
        .unwrap();
    assert_eq!(le_replay.evidence.id, le_first.evidence.id);
    // New requestId link on superseded delivery rejected Closed->invalid, zero writes.
    let mut le_new = le_input.clone();
    le_new.request_id = "le-after-sup".into();
    le_new.expected_revision = d1_now_rev;
    let err = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_new)
        .unwrap_err();
    assert_eq!(err.code, code::INVALID);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM dapi_evidence"),
        ev_before
    );

    // Regroup on superseded delivery points rejected Closed->invalid, group_id unchanged.
    let pids: Vec<(String, i64)> = {
        let mut s = core
            .db
            .prepare("SELECT id, revision FROM dapi_points WHERE delivery_id=?1 ORDER BY id")
            .unwrap();
        s.query_map([&d1.delivery.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
    };
    let g_before: String = core
        .db
        .query_row(
            "SELECT group_id FROM dapi_points WHERE id=?1",
            [&pids[0].0],
            |r| r.get(0),
        )
        .unwrap();
    let api_dec = DeliveryApi::new("user-1");
    let reg_err = api_dec
        .regroup_decision_points(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &handoff::api::delivery::RegroupDecisionPoints {
                request_id: "reg-sup-1".into(),
                point_ids: vec![pids[0].0.clone(), pids[1].0.clone()],
                expected_revisions: vec![pids[0].1, pids[1].1],
                operation: "merge".into(),
            },
        )
        .unwrap_err();
    assert_eq!(reg_err.code, code::INVALID);
    let g_after: String = core
        .db
        .query_row(
            "SELECT group_id FROM dapi_points WHERE id=?1",
            [&pids[0].0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(g_after, g_before);

    // RecordDecision on superseded delivery also Closed->invalid.
    let dec_err = core
        .compose_delivery_decision(
            &session,
            &FixedClock,
            &RecordDecision {
                request_id: "dec-sup-1".into(),
                point_ids: vec![pids[0].0.clone()],
                expected_revisions: vec![pids[0].1],
                delivery_ids: vec![d1.delivery.id.clone()],
                target_ids: vec![d1.points[0].target_id.clone()],
                versions: vec![d1.points[0].version.clone()],
                criterion: "c1".into(),
                action: "return".into(),
                evidence_ids: vec![le_first.evidence.id.clone()],
                reason: "退回".into(),
                supersedes_ids: None,
            },
        )
        .unwrap_err();
    assert_eq!(dec_err.code, code::INVALID);

    // MarkReportUnavailable: missing <-> withdrawn source states switchable, idempotent same-state no-op.
    let r_cur = core
        .db
        .query_row(
            "SELECT revision FROM dapi_reports WHERE id='rep-1'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let m1 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-missing".into(),
                report_id: "rep-1".into(),
                expected_revision: r_cur,
                state: "missing".into(),
            },
        )
        .unwrap();
    assert_eq!(m1.report.state, "missing");
    let m2 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-withdrawn".into(),
                report_id: "rep-1".into(),
                expected_revision: m1.report.revision,
                state: "withdrawn".into(),
            },
        )
        .unwrap();
    assert_eq!(m2.report.state, "withdrawn");
    let m3 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-withdrawn-again".into(),
                report_id: "rep-1".into(),
                expected_revision: m2.report.revision,
                state: "withdrawn".into(),
            },
        )
        .unwrap();
    assert_eq!(m3.report.revision, m2.report.revision);
    assert!(m3.affected_deliveries.is_empty());
}
