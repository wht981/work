use super::{
    assert_failure, json, query, with_test_anchor_scope, Failure, IncomingEvent, IngestOutcome,
    Rig, RowFact, RowsRead, ViewQuery, ARCHIVE,
};

fn chat_query() -> ViewQuery {
    ViewQuery {
        entry: "Chat".into(),
        ..query("messages", "progress", 10)
    }
}

// 每条消息都是第 1 版。序号与事件号、行修订和时间戳无关。
fn message(n: u64) -> IncomingEvent {
    IncomingEvent::new(
        ARCHIVE,
        "chat",
        "local",
        "MessageSaved",
        json!({
            "eventId": format!("saved-{n}"), "messageId": format!("m{n}"),
            "chatId": "anchor", "revision": 1,
        }),
    )
    .with_epoch(1)
}

fn row(n: u64) -> RowFact {
    with_test_anchor_scope(
        RowFact::new(
            format!("Message:m{n}"),
            "Message",
            format!("m{n}"),
            1,
            "2026-12-25T00:00:01Z",
            format!("message {n}"),
        )
        .with_modes(&["progress"]),
    )
}

fn setup() -> (Rig, String, String) {
    let mut rig = Rig::new();
    for n in 1..=4 {
        rig.snap.set_rows(
            ARCHIVE,
            "chat",
            "local",
            &format!("saved-{n}"),
            vec![row(n)],
        );
    }
    let start = rig
        .query(&chat_query(), None)
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let sub = rig.subscribe("messages", &start, "open").unwrap();
    (rig, sub.id, start)
}

#[test]
fn reordered_messages_fill_gap_once_then_resubscribe_at_snapshot() {
    let (mut rig, sub, mut cursor) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    // 输入序号、当前批可见行、首个缺号和累计快照读取次数。
    let replay: [(u64, &[&str], Option<u64>, usize); 4] = [
        (1, &["m1"], None, 1),
        (3, &[], Some(2), 1),
        (2, &["m2", "m3"], None, 3),
        (2, &[], None, 3),
    ];
    for (n, expected, gap, calls) in replay {
        let outcomes = stream
            .ingest(&rig.domain(), &rig.reader, "run", n, message(n))
            .unwrap();
        let batch = rig.read(&sub, &cursor).unwrap();
        assert_eq!(rig.read(&sub, &cursor).unwrap(), batch);
        let ids: Vec<_> = batch.rows.iter().map(|r| r.source_id.as_str()).collect();
        assert_eq!(ids, expected);
        assert_eq!(batch.changes.len(), expected.len());
        assert_eq!(batch.batch.next_cursor_id == cursor, expected.is_empty());
        assert_eq!(stream.gap(), gap);
        assert_eq!(rig.snap.total_calls(), calls);
        match (n, expected.len()) {
            (3, 0) => assert!(outcomes.is_empty()),
            (2, 0) => assert_eq!(outcomes, [IngestOutcome::Replayed]),
            (2, 2) => assert!(matches!(&outcomes[..], [
                IngestOutcome::Applied { txn: a, .. }, IngestOutcome::Applied { txn: b, .. }
            ] if a == b && *a > 0)),
            _ => assert!(matches!(&outcomes[..], [IngestOutcome::Applied { .. }])),
        }
        cursor = batch.batch.next_cursor_id;
    }
    assert_eq!(rig.log_count(), 3);
    assert_eq!(rig.table_count("events_seen"), 3);
    rig.cancel(&sub).unwrap();
    let page = rig.query(&chat_query(), None).unwrap();
    assert_eq!(
        page.page.row_ids,
        ["Message:m1", "Message:m2", "Message:m3"]
    );
    let start = page.page.change_cursor_id.unwrap();
    let fresh = rig.subscribe("messages", &start, "again").unwrap();
    assert_failure(rig.read(&sub, &cursor), "closed");
    assert!(rig.read(&fresh.id, &start).unwrap().rows.is_empty());
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 4, message(4))
        .unwrap();
    let next = rig.read(&fresh.id, &start).unwrap();
    assert_eq!(next.rows.len(), 1);
    assert_eq!(next.rows[0].source_id, "m4");
}

#[test]
fn missing_cached_log_resets_instead_of_skipping_a_visible_message() {
    let (mut rig, sub, start) = setup();
    rig.ingest(vec![message(1), message(2)]).unwrap();
    let first = rig.read(&sub, &start).unwrap();
    assert_eq!(first.rows.len(), 2);
    rig.db
        .execute("DELETE FROM events_log WHERE row_id='Message:m1'", [])
        .unwrap();
    assert_failure(rig.read(&sub, &start), "reset");
}

#[test]
fn cached_replay_rejects_a_missing_member_even_when_all_references_agree() {
    let (mut rig, sub, start) = setup();
    rig.ingest(vec![message(1), message(2)]).unwrap();
    let first = rig.read(&sub, &start).unwrap();
    assert_eq!(first.rows.len(), 2);
    // 同时删掉首行和两处引用，缓存内部仍然自洽，原事务保留两行。
    rig.db
        .execute(
            "UPDATE events_batches SET batch_json=json_remove(
                 batch_json,'$.rows[0]','$.changes[0]','$.batch.changeIds[0]')",
            [],
        )
        .unwrap();
    assert_eq!(rig.log_count(), 2);
    assert_failure(rig.read(&sub, &start), "reset");
    assert_eq!(rig.table_count("events_batches"), 1);
    assert_eq!(rig.table_count("events_subscription_progress"), 2);
    rig.access.allowed = false;
    assert_failure(rig.read(&sub, &start), "denied");
    assert_eq!(rig.snap.total_calls(), 2);
}

#[test]
fn cached_replay_cannot_skip_a_restored_row_before_the_next_cursor() {
    for same_txn in [true, false] {
        let (mut rig, sub, start) = setup();
        if same_txn {
            rig.ingest(vec![message(1), message(2)]).unwrap();
        } else {
            rig.ingest(vec![message(1)]).unwrap();
            rig.ingest(vec![message(2)]).unwrap();
        }
        rig.access.hidden.insert("Message:m1".into());
        let first = rig.read(&sub, &start).unwrap();
        assert_eq!(first.rows.len(), 1);
        assert_eq!(first.rows[0].source_id, "m2");
        assert_eq!(rig.read(&sub, &start).unwrap(), first);
        // m1 已在原末游标以前。不能把它追加到旧批，也不能沿用旧游标跳过它。
        rig.access.hidden.clear();
        assert_failure(rig.read(&sub, &start), "reset");
    }
}

#[test]
fn cached_replay_restores_more_only_for_changes_at_the_original_cutoff() {
    let (mut rig, sub, start) = setup();
    rig.ingest(vec![message(1)]).unwrap();
    rig.ingest(vec![message(2)]).unwrap();
    rig.access.hidden.insert("Message:m2".into());
    let first = rig.read(&sub, &start).unwrap();
    assert!(!first.batch.more);
    rig.access.hidden.clear();
    let replay = rig.read(&sub, &start).unwrap();
    assert!(replay.batch.more);
    assert_eq!(replay.batch.next_cursor_id, first.batch.next_cursor_id);
    assert_eq!(replay.rows, first.rows);
    let second = rig.read(&sub, &replay.batch.next_cursor_id).unwrap();
    assert_eq!(second.batch.change_ids.len(), 1);
    assert_eq!(second.rows[0].source_id, "m2");
    assert!(!second.batch.more);
    // 首读之后新增的消息可以从下一游标取得，不改变原截点的 more。
    rig.ingest(vec![message(3)]).unwrap();
    rig.access.hidden.insert("Message:m2".into());
    assert_eq!(rig.read(&sub, &start).unwrap(), first);
    let third = rig.read(&sub, &second.batch.next_cursor_id).unwrap();
    assert_eq!(third.rows[0].source_id, "m3");
}

#[test]
fn changed_visible_log_cannot_replace_an_already_delivered_batch() {
    let (mut rig, sub, start) = setup();
    rig.ingest(vec![message(1), message(2)]).unwrap();
    let first = rig.read(&sub, &start).unwrap();
    assert_eq!(first.rows.len(), 2);
    // 第一行已隐藏。仍要按原位置核对第二行，不能用相同行键和修订掩盖摘要变化。
    rig.access.hidden.insert("Message:m1".into());
    let replay = rig.read(&sub, &start).unwrap();
    assert_eq!(replay.rows, first.rows[1..]);
    assert_eq!(replay.batch.next_cursor_id, first.batch.next_cursor_id);
    rig.db
        .execute(
            "UPDATE events_log SET new_fact=json_set(new_fact,'$.summary','changed')
             WHERE row_id='Message:m2'",
            [],
        )
        .unwrap();
    assert_failure(rig.read(&sub, &start), "reset");
    assert_eq!(rig.table_count("events_batches"), 1);
    assert_eq!(rig.table_count("events_subscription_progress"), 2);
    rig.access.allowed = false;
    assert_failure(rig.read(&sub, &start), "denied");
    assert_eq!(rig.snap.total_calls(), 2);
}

#[test]
fn cached_batch_requires_matching_change_metadata_and_exact_row_references() {
    for mutation in [
        "json_remove(batch_json,'$.read_through')",
        "json_set(batch_json,'$.read_through',0)",
        "json_set(batch_json,'$.read_through',999)",
        "json_set(batch_json,'$.batch.asOf','2000-01-01T00:00:00Z')",
        "json_set(batch_json,'$.changes[0].revision',2)",
        "json_set(batch_json,'$.changes[0].valueId','Message:m2')",
        "json_set(batch_json,'$.rows[0].summary','changed')",
        "json_remove(batch_json,'$.rows[0]')",
        "json_insert(batch_json,'$.rows[#]',json_extract(batch_json,'$.rows[0]'))",
    ] {
        let (mut rig, sub, start) = setup();
        rig.ingest(vec![message(1)]).unwrap();
        let first = rig.read(&sub, &start).unwrap();
        assert_eq!(first.rows.len(), 1);
        rig.db
            .execute(
                &format!("UPDATE events_batches SET batch_json={mutation}"),
                [],
            )
            .unwrap();
        assert_failure(rig.read(&sub, &start), "reset");
        assert_eq!(rig.table_count("events_batches"), 1);
        assert_eq!(rig.table_count("events_subscription_progress"), 2);
    }
}

#[test]
fn old_epoch_wrong_owner_and_revoked_gap_fill_never_reach_snapshot_port() {
    let (mut rig, sub, start) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    let mut other = rig.reader.clone();
    other.principal = "other".into();
    let mut wrong_account = message(1);
    wrong_account.account = "other".into();
    let mut wrong_chat = message(1);
    wrong_chat.payload["chatId"] = json!("other");
    for (reader, run, event) in [
        (&other, "run", message(1)),
        (&rig.reader, "other", message(1)),
        (&rig.reader, "run", wrong_account),
        (&rig.reader, "run", wrong_chat),
    ] {
        assert_eq!(
            stream.ingest(&rig.domain(), reader, run, 1, event),
            Err(Failure::Denied)
        );
    }
    assert_eq!(
        stream
            .ingest(
                &rig.domain(),
                &rig.reader,
                "run",
                1,
                message(1).with_epoch(0)
            )
            .unwrap(),
        [IngestOutcome::IgnoredOldEpoch]
    );
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 2, message(2))
        .unwrap();
    assert_eq!(stream.gap(), Some(1));
    rig.access.allowed = false;
    assert_eq!(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        Err(Failure::Denied)
    );
    assert_eq!(stream.gap(), None);
    assert_failure(rig.read(&sub, &start), "denied");
    assert_failure(rig.rebuild("messages"), "denied");
    rig.access.allowed = true;
    rig.access.revision += 1;
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "closed",
    );
    assert_failure(rig.read(&sub, &start), "closed");
    assert!(rig.query(&chat_query(), None).unwrap().rows.is_empty());
    assert_eq!(rig.log_count(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.snap.total_calls(), 0);
}

#[test]
fn expired_cursor_rebuilds_filtered_snapshot_and_rejects_delayed_old_stream() {
    let (mut rig, sub, start) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 1, message(1))
        .unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 3, message(3))
        .unwrap();
    rig.now = 60;
    assert_failure(rig.read(&sub, &start), "reset");
    rig.snap.projection = RowsRead::Rows(vec![row(1), row(2), row(3)]);
    rig.access.hidden.insert("Message:m2".into());
    let rebuilt = rig.rebuild("messages").unwrap();
    assert_eq!(rebuilt.page.row_ids, ["Message:m1", "Message:m3"]);
    let cursor = rebuilt.page.change_cursor_id.unwrap();
    let fresh = rig.subscribe("messages", &cursor, "after-reset").unwrap();
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 2, message(2)),
        "reset",
    );
    assert_eq!(rig.snap.total_calls(), 2);
    assert!(rig.read(&fresh.id, &cursor).unwrap().rows.is_empty());
    assert_failure(rig.read(&sub, &start), "closed");
    let mut resumed = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 3)
        .unwrap();
    resumed
        .ingest(&rig.domain(), &rig.reader, "run", 4, message(4))
        .unwrap();
    assert_eq!(
        rig.read(&fresh.id, &cursor).unwrap().rows[0].source_id,
        "m4"
    );
}

#[test]
fn pending_conflict_and_failed_flush_keep_the_original_gap_for_retry() {
    let (mut rig, sub, start) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    let mut changed = message(2);
    changed.payload["messageId"] = json!("m4");
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 2, message(2))
        .unwrap();
    assert_eq!(
        stream
            .ingest(&rig.domain(), &rig.reader, "run", 2, message(2))
            .unwrap(),
        [IngestOutcome::Replayed]
    );
    for wrong in [changed.clone(), message(4)] {
        let result = stream
            .ingest(&rig.domain(), &rig.reader, "run", 2, wrong)
            .unwrap();
        assert!(matches!(&result[..], [IngestOutcome::Quarantined { .. }]));
    }
    assert_eq!(rig.quarantine_entries().unwrap().len(), 2);
    assert_eq!(rig.snap.total_calls(), 0);
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER reject_second BEFORE INSERT ON events_log
         WHEN NEW.row_id='Message:m2' BEGIN SELECT RAISE(ABORT,'retry'); END;",
        )
        .unwrap();
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "unavailable",
    );
    assert_eq!(stream.gap(), Some(1));
    assert_eq!(rig.log_count(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert!(rig.projection_ids().is_empty());
    assert_eq!(rig.read(&sub, &start).unwrap().batch.next_cursor_id, start);
    rig.db.execute_batch("DROP TRIGGER reject_second").unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 1, message(1))
        .unwrap();
    let result = stream
        .ingest(&rig.domain(), &rig.reader, "run", 2, changed)
        .unwrap();
    assert!(matches!(&result[..], [IngestOutcome::Quarantined { .. }]));
    assert_eq!(stream.gap(), None);
    assert_eq!(rig.log_count(), 2);
    let batch = rig.read(&sub, &start).unwrap();
    assert_eq!(
        batch.rows.iter().map(|r| &*r.source_id).collect::<Vec<_>>(),
        ["m1", "m2"]
    );
}

#[test]
fn cached_more_is_rechecked_even_when_the_first_row_stays_visible() {
    let (mut rig, sub, start) = setup();
    rig.ingest(vec![message(1)]).unwrap();
    rig.ingest(vec![message(2)]).unwrap();
    let first = rig.read(&sub, &start).unwrap();
    assert!(first.batch.more);
    rig.access.hidden.insert("Message:m2".into());
    let replay = rig.read(&sub, &start).unwrap();
    assert_eq!(replay.rows, first.rows);
    assert!(!replay.batch.more);
    assert!(rig
        .read(&sub, &replay.batch.next_cursor_id)
        .unwrap()
        .changes
        .is_empty());
    rig.access.allowed = false;
    assert_failure(rig.read(&sub, &start), "denied");
    assert_eq!(rig.snap.total_calls(), 2);
}

#[test]
fn foreign_snapshot_and_missing_next_progress_cannot_advance_a_stream() {
    let (mut rig, sub, start) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    rig.snap
        .set_rows(ARCHIVE, "chat", "local", "saved-1", vec![row(3)]);
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "reset",
    );
    assert_eq!(rig.log_count(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
    rig.snap
        .set_rows(ARCHIVE, "chat", "local", "saved-1", vec![row(1)]);
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 1, message(1))
        .unwrap();
    let first = rig.read(&sub, &start).unwrap();
    rig.db
        .execute(
            "DELETE FROM events_subscription_progress WHERE cursor_id=?1",
            [&first.batch.next_cursor_id],
        )
        .unwrap();
    assert_failure(rig.read(&sub, &start), "reset");
    assert_eq!(rig.table_count("events_batches"), 1);
    assert_eq!(rig.table_count("events_subscription_progress"), 1);
}

#[test]
fn oversized_gap_and_generation_change_require_fresh_binding_without_reads() {
    let (rig, _, _) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 65, message(65))
        .unwrap();
    assert_eq!(stream.gap(), Some(1));
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 66, message(66)),
        "reset",
    );
    assert_eq!(stream.gap(), None);
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "closed",
    );
    let mut current = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    current
        .ingest(&rig.domain(), &rig.reader, "run", 2, message(2))
        .unwrap();
    rig.domain().rotate_epoch("connection").unwrap();
    assert_failure(
        current.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "reset",
    );
    assert_eq!(current.gap(), None);
    assert_eq!(rig.snap.total_calls(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
}

#[test]
fn hidden_pending_row_prevents_partial_flush_and_regrant_needs_a_new_stream() {
    let (mut rig, _, _) = setup();
    let mut stream = rig
        .domain()
        .message_stream(&rig.reader, "messages", "run", 0)
        .unwrap();
    stream
        .ingest(&rig.domain(), &rig.reader, "run", 2, message(2))
        .unwrap();
    rig.access.hidden.insert("Message:m2".into());
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "denied",
    );
    assert!(rig.projection_ids().is_empty());
    assert_eq!(rig.table_count("events_seen"), 0);
    rig.access.hidden.clear();
    assert_failure(
        stream.ingest(&rig.domain(), &rig.reader, "run", 1, message(1)),
        "closed",
    );
    assert_eq!(rig.snap.projection_calls.get(), 0);
    assert_eq!(rig.log_count(), 0);
}
