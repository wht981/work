use super::{err_code, facts_full, fresh, harness};
use crate::harness::{MODE_FORK, MODE_NEW};
use handoff::api::code;

#[test]
fn bound_replay_is_pinned_to_the_original_thread_in_the_same_chat() {
    let mut w = fresh();
    let core = &mut w.core;
    let a = core
        .harness_register_intent(
            "W",
            "A",
            MODE_NEW,
            None,
            None,
            &w.scope.scope_id,
            Some("one"),
        )
        .unwrap();
    let b = core
        .harness_register_intent(
            "W",
            "A",
            MODE_NEW,
            None,
            None,
            &w.scope.scope_id,
            Some("two"),
        )
        .unwrap();
    let first = core
        .harness_bind_session(&a, "thread-one", "one", true)
        .unwrap();
    let second = core
        .harness_bind_session(&b, "thread-two", "two", true)
        .unwrap();
    assert_ne!(first.id, second.id);
    let writes = core.db.total_changes();
    for (intent, thread, run, expected, other) in [
        (&a, "thread-one", "one", &first, "thread-two"),
        (&b, "thread-two", "two", &second, "thread-one"),
    ] {
        assert_eq!(
            &core
                .harness_bind_session(intent, thread, run, true)
                .unwrap(),
            expected
        );
        assert_eq!(
            err_code(core.harness_bind_session(intent, other, run, true)),
            code::REQUEST_MISMATCH
        );
        assert_eq!(core.db.total_changes(), writes);
    }
}

#[test]
fn bound_replay_requires_unambiguous_durable_proof_on_reopen() {
    let path = std::env::temp_dir().join(format!(
        "work-binding-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let (a, first, scope) = {
        let mut core = crate::Core::open(&path).unwrap();
        core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
            .unwrap();
        let scope = core
            .harness_select_scope("W", "A", None, facts_full())
            .unwrap();
        let a = core
            .harness_register_intent("W", "A", MODE_NEW, None, None, &scope.scope_id, None)
            .unwrap();
        let first = core.harness_bind_session(&a, "one", "run", true).unwrap();
        (a, first, scope)
    };
    {
        let mut core = crate::Core::open(&path).unwrap();
        let writes = core.db.total_changes();
        assert_eq!(
            core.harness_bind_session(&a, "one", "run", true).unwrap(),
            first
        );
        assert_eq!(core.db.total_changes(), writes);
        let b = core
            .harness_register_intent("W", "A", MODE_NEW, None, None, &scope.scope_id, None)
            .unwrap();
        core.harness_bind_session(&b, "two", "run", true).unwrap();
    }
    {
        let mut core = crate::Core::open(&path).unwrap();
        let writes = core.db.total_changes();
        for thread in ["one", "two"] {
            assert_eq!(
                err_code(core.harness_bind_session(&a, thread, "run", true)),
                code::SESSION_UNAVAILABLE
            );
        }
        assert_eq!(core.db.total_changes(), writes);
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn bound_replay_rejects_missing_or_conflicting_events_without_writes() {
    for fault in [
        "UPDATE harness_intent SET mode='fork' WHERE state='bound'",
        "UPDATE harness_intent SET mode='fork',source_session_id=' ',cutoff_id='x';
         UPDATE harness_session SET source_session_id=' ',cutoff_id='x'",
        "UPDATE harness_intent SET mode='fork',source_session_id='x',cutoff_id='';
         UPDATE harness_session SET source_session_id='x',cutoff_id=''",
        "UPDATE harness_event SET payload=json_set(payload,'$.eventId','wrong') WHERE kind='SessionBound'",
        "UPDATE harness_event SET payload='malformed' WHERE kind='SessionBound'",
        "UPDATE harness_event SET payload=json_set(payload,'$.sessionId','gone') WHERE kind='SessionBound'",
        "DELETE FROM harness_event WHERE kind='SessionBound'",
        "UPDATE harness_event SET revision=2 WHERE kind='SessionBound'",
        "UPDATE harness_intent SET run_id=NULL WHERE state='bound'",
        "INSERT INTO harness_event SELECT 'extra',revision,kind,json_set(payload,'$.eventId','extra') FROM harness_event WHERE kind='SessionBound'",
        "INSERT INTO harness_event SELECT 'extra',revision,kind,json_set(payload,'$.eventId','extra','$.runId','other') FROM harness_event WHERE kind='SessionBound'",
    ] {
        let mut w = fresh();
        let core = &mut w.core;
        let a = core.harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, None).unwrap();
        core.harness_bind_session(&a, "one", "run", true).unwrap();
        core.db.execute_batch(fault).unwrap();
        let writes = core.db.total_changes();
        assert_eq!(err_code(core.harness_bind_session(&a, "one", "run", true)), code::SESSION_UNAVAILABLE, "{fault}");
        assert_eq!(core.db.total_changes(), writes);
    }
}

#[test]
fn bound_replay_requires_the_callers_evidence() {
    let mut w = fresh();
    let core = &mut w.core;
    let a = core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, None)
        .unwrap();
    core.harness_bind_session(&a, "one", "run", true).unwrap();
    let writes = core.db.total_changes();
    assert_eq!(
        err_code(core.harness_bind_session(&a, "one", "run", false)),
        code::TARGET_MISMATCH
    );
    assert_eq!(core.db.total_changes(), writes);
}

#[test]
fn bound_replay_separates_same_run_by_fork_origin_and_cutoff() {
    let mut w = fresh();
    let core = &mut w.core;
    let root = core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, None)
        .unwrap();
    let first = core
        .harness_bind_session(&root, "zero", "run", true)
        .unwrap();
    let mut cases = vec![(root, "zero", first.clone())];
    for cutoff in ["one", "two"] {
        let id = core
            .harness_register_intent(
                "W",
                "A",
                MODE_FORK,
                Some(&first.id),
                Some(cutoff),
                &w.scope.scope_id,
                Some("run"),
            )
            .unwrap();
        let session = core.harness_bind_session(&id, cutoff, "run", true).unwrap();
        cases.push((id, cutoff, session));
    }
    let writes = core.db.total_changes();
    for (id, original, session) in &cases {
        for (_, thread, _) in &cases {
            let replay = core.harness_bind_session(id, thread, "run", true);
            if original == thread {
                assert_eq!(replay.unwrap(), *session);
            } else {
                assert_eq!(err_code(replay), code::REQUEST_MISMATCH);
            }
        }
    }
    assert_eq!(core.db.total_changes(), writes);
}

#[test]
fn bound_replay_separates_same_cutoff_with_different_source_sessions() {
    let mut w = fresh();
    let core = &mut w.core;
    let mut branches = Vec::new();
    for (run, thread) in [("root-a", "fork-a"), ("root-b", "fork-b")] {
        let root = core
            .harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, Some(run))
            .unwrap();
        let source = core.harness_bind_session(&root, run, run, true).unwrap();
        let id = core
            .harness_register_intent(
                "W",
                "A",
                MODE_FORK,
                Some(&source.id),
                Some("same-cutoff"),
                &w.scope.scope_id,
                Some("shared"),
            )
            .unwrap();
        let bound = core
            .harness_bind_session(&id, thread, "shared", true)
            .unwrap();
        branches.push((id, thread, bound));
    }
    let writes = core.db.total_changes();
    for (intent, own, session) in &branches {
        assert_eq!(
            &core
                .harness_bind_session(intent, own, "shared", true)
                .unwrap(),
            session
        );
        for (_, foreign, _) in &branches {
            if own != foreign {
                assert_eq!(
                    err_code(core.harness_bind_session(intent, foreign, "shared", true)),
                    code::REQUEST_MISMATCH
                );
            }
        }
    }
    assert_eq!(core.db.total_changes(), writes);
}

#[test]
fn bound_replay_does_not_restore_conflicting_ownership_or_unknown_intents() {
    use crate::harness::AvailabilitySignal;
    let mut w = fresh();
    let core = &mut w.core;
    let a = core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, None)
        .unwrap();
    let original = core.harness_bind_session(&a, "one", "run", true).unwrap();
    let lost = core
        .harness_note_availability(&original.id, AvailabilitySignal::Lost, false)
        .unwrap();
    let writes = core.db.total_changes();
    assert_eq!(
        core.harness_bind_session(&a, "one", "run", true).unwrap(),
        lost
    );
    assert_eq!(
        err_code(core.harness_bind_session("missing", "one", "run", true)),
        code::INVALID
    );
    assert_eq!(core.db.total_changes(), writes);
    core.harness_note_availability(&original.id, AvailabilitySignal::Contradictory, false)
        .unwrap();
    let writes = core.db.total_changes();
    assert_eq!(
        err_code(core.harness_bind_session(&a, "one", "run", true)),
        code::SESSION_UNAVAILABLE
    );
    assert_eq!(core.db.total_changes(), writes);
}

#[test]
fn bound_replay_keeps_same_thread_and_run_separate_across_harnesses() {
    let mut w = fresh();
    let core = &mut w.core;
    let a = core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &w.scope.scope_id, None)
        .unwrap();
    let first = core.harness_bind_session(&a, "same", "run", true).unwrap();
    core.harness_register(&harness("B", "vendorB", "account1", "profile1"), None)
        .unwrap();
    let b_scope = core
        .harness_select_scope("W", "B", None, facts_full())
        .unwrap();
    let b = core
        .harness_register_intent("W", "B", MODE_NEW, None, None, &b_scope.scope_id, None)
        .unwrap();
    let second = core.harness_bind_session(&b, "same", "run", true).unwrap();
    assert_ne!(first.id, second.id);
    let writes = core.db.total_changes();
    for (intent, original) in [(a, first), (b, second)] {
        assert_eq!(
            core.harness_bind_session(&intent, "same", "run", true)
                .unwrap(),
            original
        );
        assert_eq!(
            err_code(core.harness_bind_session(&intent, "same", "wrong", true)),
            code::REQUEST_MISMATCH
        );
    }
    assert_eq!(core.db.total_changes(), writes);
}
