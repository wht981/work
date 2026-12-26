use super::{
    assert_failure, ingest_one, query, task_event, task_row, with_test_anchor_scope, CancelView,
    Reader, Rig, RowFact, ARCHIVE,
};

#[test]
fn subscribe_request_id_is_idempotent_and_conflicts_on_different_input() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "req-1").unwrap();
    assert_eq!(sub1.state, "live");
    let sub2 = rig.subscribe("q1", &cursor, "req-1").unwrap();
    assert_eq!(sub1, sub2, "同号同冻结输入返回原订阅");
    assert_eq!(rig.table_count("events_subscriptions"), 1);
    // 同号换游标 → conflict（即使游标不同也先于新建）。
    let q2 = query("q2", "progress", 10);
    let other_cursor = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    assert_failure(rig.subscribe("q2", &other_cursor, "req-1"), "conflict");
    assert_eq!(rig.table_count("events_subscriptions"), 1);
    // 不同请求号可各有独立订阅进度。
    let sub3 = rig.subscribe("q1", &cursor, "req-2").unwrap();
    assert_ne!(sub1.id, sub3.id);
    // 已关闭：同请求号重放返回 closed，不能恢复旧句柄。
    rig.cancel(&sub1.id).unwrap();
    assert_failure(rig.subscribe("q1", &cursor, "req-1"), "closed");
}

#[test]
fn cancel_is_idempotent_unknown_and_other_handles_no_content() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.cancel(&sub.id).unwrap();
    rig.cancel(&sub.id).unwrap();
    rig.cancel("unknown").unwrap();
    // 他人取消本人句柄：同样无内容，不影响本人。
    let sub2 = rig.subscribe("q1", &cursor, "second").unwrap();
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    rig.domain()
        .cancel_view(
            &other,
            &CancelView {
                subscription_id: sub2.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live")
    );
    // 本人取消后旧句柄 closed。
    rig.cancel(&sub2.id).unwrap();
    assert_failure(rig.read(&sub2.id, &cursor), "closed");
    // 空标识非法。
    assert_failure(rig.cancel(""), "invalid");
}

#[test]
fn cancel_still_cleans_own_handle_after_read_right_loss() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.access.allowed = false;
    rig.cancel(&sub.id).unwrap();
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    // 身份无法验证时拒绝。
    let q = query("q2", "progress", 10);
    rig.access.allowed = true;
    let cursor2 = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "open2").unwrap();
    rig.access.identity_verified = false;
    assert_failure(rig.cancel(&sub2.id), "denied");
}

#[test]
fn disconnect_pauses_and_resumes_from_last_persisted_cursor() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d1",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d1",
            "Task",
            "d1",
            1,
            "2026-12-25T00:00:01Z",
            "D1",
        ))],
    );
    rig.ingest(vec![task_event("local", "d1", 1)]).unwrap();
    let first = rig.read(&sub.id, &cursor).unwrap();
    // 断线：暂停期间读取失败（尚未应用）。
    rig.domain()
        .pause_view(&rig.reader.clone(), &sub.id)
        .unwrap();
    assert_failure(rig.read(&sub.id, &cursor), "paused");
    // 离线期间还有新提交。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d2",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d2",
            "Task",
            "d2",
            1,
            "2026-12-25T00:00:02Z",
            "D2",
        ))],
    );
    rig.ingest(vec![task_event("local", "d2", 1)]).unwrap();
    // 重连保持同一订阅句柄，重放旧批相同，再补读后续。
    let resumed = rig
        .domain()
        .resume_view(&rig.reader.clone(), &sub.id)
        .unwrap();
    assert_eq!(resumed.id, sub.id);
    assert_eq!(resumed.state, "live");
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay, first);
    let next = rig.read(&sub.id, &replay.batch.next_cursor_id).unwrap();
    assert_eq!(next.changes.len(), 1);
    assert_eq!(next.changes[0].row_id, "Task:d2");
    let after = rig.read(&sub.id, &next.batch.next_cursor_id).unwrap();
    assert!(after.changes.is_empty());
}

#[test]
fn permission_and_cursor_expiry_have_distinct_results() {
    let mut rig = Rig::new();
    rig.access.expires_at = 100;
    rig.cursor_ttl = 10;
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    // 等于期限即失效：游标过期而读权有效 → reset（可重建）。
    rig.now = 10;
    assert_failure(rig.subscribe("q1", &cursor, "s1"), "reset");
    assert!(rig.query(&q, None).is_ok(), "读权仍有效时可重取新快照");
    let fresh_cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &fresh_cursor, "fresh").unwrap();
    let batch_cursor = fresh_cursor;
    // 订阅期限到 20（now=10+10? subscription_ttl 120 capped by grant 100; use cursor/sub expiry check separately)
    // 读权到期边界：now=100 即失效 → denied，且订阅转 closed。
    rig.now = 100;
    assert_failure(rig.read(&sub.id, &batch_cursor), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.query(&q, None), "denied");
}

#[test]
fn subscription_expiry_and_cursor_retention_floor_close_or_reset() {
    let mut rig = Rig::new();
    rig.access.expires_at = 1_000;
    rig.sub_ttl = 5;
    rig.cursor_ttl = 50;
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.now = 5;
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );

    let q2 = query("q2", "progress", 10);
    rig.now = 0;
    let cursor2 = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    rig.prune_before(1).unwrap();
    rig.now = 1;
    assert_failure(rig.subscribe("q2", &cursor2, "s"), "reset");
}

#[test]
fn read_with_expired_cursor_while_subscription_still_live_resets() {
    let mut rig = Rig::new();
    rig.access.expires_at = 1_000;
    rig.cursor_ttl = 10;
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.now = 10;
    assert_failure(rig.read(&sub.id, &cursor), "reset");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 重建快照后新订阅恢复。
    let fresh_cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q1", &fresh_cursor, "fresh").unwrap();
    assert!(rig
        .read(&fresh_sub.id, &fresh_cursor)
        .unwrap()
        .changes
        .is_empty());
}

#[test]
fn reopened_database_replays_only_authorized_rows_then_resumes_from_durable_cursor() {
    use rusqlite::Connection;
    use std::{
        env, fs, process,
        time::{SystemTime, UNIX_EPOCH},
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = env::temp_dir().join(format!("events-{}-{nonce}.sqlite", process::id()));
    fs::File::create_new(&path).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(path.clone());
    let open = || {
        let mut rig = Rig::new();
        rig.db = Connection::open(&path).unwrap();
        super::init(&rig.db).unwrap();
        rig
    };
    let mut rig = open();
    let start = rig
        .query(&query("q", "progress", 10), None)
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let sub = rig.subscribe("q", &start, "subscribe").unwrap();
    ingest_one(
        &mut rig,
        &task_event("local", "first", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let first = rig.read(&sub.id, &start).unwrap();
    assert_eq!(first.rows[0].summary, "A");
    let next = &first.batch.next_cursor_id;
    rig.domain().pause_view(&rig.reader, &sub.id).unwrap();
    drop(rig);

    let mut rig = open();
    assert_failure(rig.read(&sub.id, next), "paused");
    ingest_one(
        &mut rig,
        &task_event("local", "second", 2),
        task_row(2, "2026-12-25T00:00:02Z", "B"),
    );
    rig.domain().resume_view(&rig.reader, &sub.id).unwrap();
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let action = super::ReadViewChanges {
        subscription_id: sub.id.clone(),
        change_cursor_id: next.clone(),
    };
    assert_failure(rig.domain().read_view_changes(&other, &action), "denied");
    rig.access.hidden.insert("Task:t1".into());
    let replay = rig.read(&sub.id, &start).unwrap();
    assert!(
        replay.rows.is_empty() && replay.changes.is_empty() && replay.batch.change_ids.is_empty()
    );
    assert_eq!(replay.batch.next_cursor_id, *next);
    rig.access.hidden.clear();
    let second = rig.read(&sub.id, next).unwrap();
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].summary, "B");
    assert!(rig
        .read(&sub.id, &second.batch.next_cursor_id)
        .unwrap()
        .changes
        .is_empty());
    drop(rig);
    drop(_cleanup);
    assert!(!path.exists());
}
