//! The registered API must use Materials' actual transaction and wire fields.
use super::fixture::{Fixture, Sink};
use super::project::ProjectContext;

#[test]
fn one_original_request_and_no_body_in_binding() {
    let f = Fixture::new("registered");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let p = f.confirmed(&mut slot);
    slot.handoff(&f.live(), &p, &sink).unwrap();
    f.assert_local(Some("delivered"));
    let frozen: String =
        f.db.query_row(
            "SELECT frozen FROM files_requests WHERE request_id=?1",
            [&f.choice.request_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(frozen.contains("project-context-v1"));
    for private in [
        "选🌱段",
        "不披露的历史",
        "未发送的草稿",
        "同名",
        "native-thread",
    ] {
        assert!(!frozen.contains(private));
    }
    let count: i64 =
        f.db.query_row(
            "SELECT count(*) FROM files_disclosures WHERE purpose_id='work'
             AND destination_id=?1 AND run_id IS NULL AND receipt='received'",
            [&f.choice.target_session],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}
