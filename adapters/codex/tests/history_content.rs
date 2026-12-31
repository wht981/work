//! H1. Exercise the public driver and count actual bytes, including failures.
#[path = "history_content/peer.rs"]
mod peer;
use mock_codex::{GateError, HistoryPage, Notice, Permit, SessionError};
use peer::*;

const MESSAGE: &str = r#"{"turnId":"t","item":{"id":"m","type":"agentMessage","text":"private"}}"#;
const FIRST: &str = r#"{"threadId":"same","data":[{"turnId":"t","item":{"id":"u","type":"userMessage","content":[{"type":"text","text":"问"},{"type":"text","text":"题"}]}},{"turnId":"t","item":{"id":"m","type":"agentMessage","text":"private","extra":"hidden"}}],"nextCursor":"next"}"#;

fn view(
    driver: &Driver,
    grant: &Permit,
    page: &HistoryPage,
) -> Result<(Vec<String>, bool), SessionError> {
    let mut messages = vec![];
    let truncated = driver.take_history_content(grant, page, "t", |id, role, text| {
        messages.push(format!("{id}/{role}/{text}"));
    })?;
    Ok((messages, truncated))
}

#[test]
fn h1_one_request_per_page_and_one_projection_across_notice_clones() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    assert!(driver
        .read_history_content(&grant, &refs, "absent")
        .is_err());
    assert!(view(&driver, &grant, &refs).is_err());
    assert_eq!(peer.sent(), "");
    let id = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &id, FIRST);
    let copy = page.clone();
    assert!(driver.history_has_more(&grant, &page).unwrap());
    assert!(driver.history_refs(&grant, &page).is_err());
    assert!(driver.read_history_page(&grant, Some(&page)).is_err());
    assert_eq!(
        view(&driver, &grant, &page).unwrap(),
        (
            vec!["u/user/问题".into(), "m/assistant/private".into()],
            false
        )
    );
    assert!(view(&driver, &grant, &copy).is_err());
    let next = peer.request(&mut driver, &grant, &page, r#","cursor":"next""#);
    assert!(driver.read_history_content(&grant, &page, "t").is_err());
    let second = r#"{"threadId":"same","cursor":"next","data":[{"turnId":"t","item":{"id":"m2","type":"agentMessage","text":"continued"}}],"nextCursor":"end"}"#;
    let middle = peer.page(&mut driver, &next, second);
    assert_eq!(
        view(&driver, &grant, &middle).unwrap(),
        (vec!["m2/assistant/continued".into()], false)
    );
    let end = peer.request(&mut driver, &grant, &middle, r#","cursor":"end""#);
    let last = peer.page(
        &mut driver,
        &end,
        r#"{"threadId":"same","cursor":"end","data":[],"nextCursor":null}"#,
    );
    assert_eq!(view(&driver, &grant, &last).unwrap(), (vec![], false));
    assert!(!driver.history_has_more(&grant, &last).unwrap());
    assert!(driver.read_history_content(&grant, &last, "t").is_err());
    assert_eq!(peer.sent(), "");
}

#[test]
fn h1_revoke_after_response_before_projection() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let id = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &id, FIRST);
    driver.gate_mut().revoke(&grant.id);
    assert_eq!(
        view(&driver, &grant, &page),
        Err(SessionError::Gate(GateError::Revoked))
    );
    assert!(driver.read_history_content(&grant, &page, "t").is_err());
    assert_eq!(peer.sent(), "");
}

fn rejected(notices: &[Notice]) {
    assert!(matches!(notices, [Notice::Rejected(_)]));
    assert!(!format!("{notices:?}").contains("private"));
}

#[test]
fn conflicting_owners_or_unknown_items_reject_the_entire_page() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let oversized = (0..33)
        .map(|i| MESSAGE.replace("\"m\"", &format!("\"m{i}\"")))
        .collect::<Vec<_>>()
        .join(",");
    for body in [
        FIRST.replace("same", "other"),
        FIRST.replace("\"threadId\":\"same\",", ""),
        FIRST.replace("\"data\"", r#""turnId":"other","data""#),
        FIRST.replace("\"data\"", r#""cursor":"old","data""#),
        FIRST.replace("\"data\"", r#""truncated":1,"data""#),
        FIRST.replace("\"data\"", r#""thread":{"id":"other"},"data""#),
        FIRST.replace(
            "\"data\"",
            r#""thread":{"id":"same","turnId":"other"},"data""#,
        ),
        FIRST.replace("\"next\"", "true"),
        FIRST.replace("\"m\"", "\"u\""),
        FIRST.replace("\"m\"", "\" \""),
        FIRST.replace("\"t\"", "\"other\""),
        FIRST.replace("\"turnId\":\"t\",", ""),
        FIRST.replace("\"m\"", r#""m","threadId":"other""#),
        FIRST.replace("\"m\"", r#""m","turn":{"id":"other"}"#),
        FIRST.replace("\"m\"", r#""m","profileId":"other""#),
        FIRST.replace("\"m\"", r#""m","requestId":"other""#),
        FIRST.replace("\"m\"", r#""m","itemId":"other""#),
        FIRST.replace("\"题\"", r#""题","accountId":"other""#),
        FIRST.replace("\"题\"", r#""题","threadId":"other""#),
        FIRST.replace("\"题\"", r#""题","turnId":"other""#),
        FIRST.replace("\"题\"", r#""题","truncated":"false""#),
        FIRST.replace("\"type\":\"text\"", "\"type\":\"image\""),
        FIRST.replace("agentMessage", "commandExecution"),
        FIRST.replace("agentMessage", "reasoning"),
        FIRST.replace("agentMessage", "futureItem"),
        FIRST.replace("\"private\"", "null"),
        format!(r#"{{"threadId":"same","data":[{oversized}]}}"#),
    ] {
        let id = peer.request(&mut driver, &grant, &refs, "");
        rejected(&peer.reply(&mut driver, &id, &body));
        rejected(&peer.reply(&mut driver, &id, FIRST));
        assert_eq!(peer.sent(), "");
    }
    let id = peer.request(&mut driver, &grant, &refs, "");
    let frame = format!(r#"{{"id":"{id}","threadId":"other","result":{FIRST}}}"#);
    rejected(&peer.frame(&mut driver, &frame));
    assert_eq!(peer.sent(), "");
}

#[test]
fn truncated_page_or_text_is_distinct_from_a_complete_empty_page() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let id = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(
        &mut driver,
        &id,
        r#"{"threadId":"same","data":[],"truncated":true}"#,
    );
    assert_eq!(view(&driver, &grant, &page).unwrap(), (vec![], true));
    let id = peer.request(&mut driver, &grant, &refs, "");
    let item = MESSAGE.replace("\"private\"", r#""private","truncated":true"#);
    let page = peer.page(
        &mut driver,
        &id,
        &format!(r#"{{"threadId":"same","data":[{item}]}}"#),
    );
    assert_eq!(
        view(&driver, &grant, &page).unwrap(),
        (vec!["m/assistant/private".into()], true)
    );
    let id = peer.request(&mut driver, &grant, &refs, "");
    let item = MESSAGE.replace("private", &"字".repeat(6000));
    let page = peer.page(
        &mut driver,
        &id,
        &format!(r#"{{"threadId":"same","data":[{item}]}}"#),
    );
    let (messages, cut) = view(&driver, &grant, &page).unwrap();
    assert!(cut);
    assert_eq!(
        messages,
        [format!("m/assistant/{}", "字".repeat(16384 / 3))]
    );
    assert!(!driver.history_has_more(&grant, &page).unwrap());
    assert_eq!(peer.sent(), "");
}

#[test]
fn unsupported_is_not_empty_or_permission_denied_and_never_falls_back() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let (mut disabled, silent, permit) = setup("a", false);
    assert!(matches!(
        disabled.read_history_content(&permit, &refs, "t"),
        Err(SessionError::Capability("thread/items/list"))
    ));
    assert_eq!(silent.sent(), "");
    let missing = Permit {
        id: "missing".into(),
        ..grant.clone()
    };
    assert_eq!(
        driver.read_history_content(&missing, &refs, "t"),
        Err(SessionError::Gate(GateError::NotPermitted))
    );
    assert_eq!(peer.sent(), "");
    let id = peer.request(&mut driver, &grant, &refs, "");
    let failure = format!(r#"{{"id":"{id}","error":{{"code":-32601,"message":"private"}}}}"#);
    let notices = peer.frame(&mut driver, &failure);
    assert!(
        matches!(notices.as_slice(),[Notice::Failed{id:actual,code:-32601,..}] if actual == &id)
    );
    assert!(!format!("{notices:?}").contains("private"));
    rejected(&peer.reply(&mut driver, &id, FIRST));
    assert_eq!(peer.sent(), "");

    // Explicit retry is a read only. Neither approval nor completion can be
    // attributed to a page, even when thread and turn match.
    let retry = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &retry, FIRST);
    assert_eq!(view(&driver, &grant, &page).unwrap().0.len(), 2);
    for frame in [
        r#"{"method":"turn/completed","params":{"threadId":"same","turn":{"id":"t","status":"completed"}}}"#,
        r#"{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"same","turnId":"t","itemId":"m","approvalId":"a"}}"#,
    ] {
        rejected(&peer.frame(&mut driver, frame));
    }
    assert!(driver.unknown_attempts().is_empty());
    assert_eq!(peer.sent(), "");
}

#[test]
fn superseded_reads_and_stale_cursors_cannot_deliver_or_advance() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let old = peer.request(&mut driver, &grant, &refs, "");
    let current = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &current, FIRST);
    rejected(&peer.reply(&mut driver, &old, FIRST));
    assert!(driver.read_history_content(&grant, &page, "other").is_err());
    assert!(driver
        .take_history_content(&grant, &page, "other", |_, _, _| panic!())
        .is_err());
    let next = peer.request(&mut driver, &grant, &page, r#","cursor":"next""#);
    assert!(view(&driver, &grant, &page).is_err());
    assert!(driver.history_has_more(&grant, &page).is_err());
    let stale = FIRST.replace("\"next\"", "\"new\",\"cursor\":\"old\"");
    rejected(&peer.reply(&mut driver, &next, &stale));
    assert!(driver.read_history_content(&grant, &page, "t").is_err());
    let fresh = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &fresh, FIRST);
    let next = peer.request(&mut driver, &grant, &page, r#","cursor":"next""#);
    rejected(&peer.reply(&mut driver, &next, FIRST));
    assert_eq!(peer.sent(), "");
}

#[test]
fn changed_selection_or_channel_cannot_consume_the_original_body() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let id = peer.request(&mut driver, &grant, &refs, "");
    let page = peer.page(&mut driver, &id, FIRST);
    for account in ["a", "b"] {
        let (mut other, silent, permit) = setup(account, true);
        let other_refs = silent.refs(&mut other, &permit);
        assert_eq!(silent.request(&mut other, &permit, &other_refs, ""), id);
        assert!(view(&other, &permit, &page).is_err());
        assert!(other.read_history_content(&permit, &page, "t").is_err());
        assert_eq!(silent.sent(), "");
    }
    let other = Permit {
        id: "other".into(),
        thread: "else".into(),
        ..grant.clone()
    };
    driver.gate_mut().issue(&other);
    assert!(view(&driver, &other, &page).is_err());
    assert!(driver.read_history_content(&other, &refs, "t").is_err());
    assert!(driver.read_history_content(&other, &page, "t").is_err());
    assert_eq!(peer.sent(), "");
    let fresh = Peer::default();
    driver.reconnect(fresh.clone(), &lease(), 4).unwrap();
    ready(&mut driver, &fresh);
    assert!(view(&driver, &grant, &page).is_err());
    assert!(driver.read_history_content(&grant, &page, "t").is_err());
    assert_eq!(fresh.sent(), "");
    let refs = fresh.refs(&mut driver, &grant);
    let late = fresh.request(&mut driver, &grant, &refs, "");
    let third = Peer::default();
    driver.reconnect(third.clone(), &lease(), 5).unwrap();
    ready(&mut driver, &third);
    rejected(&third.reply(&mut driver, &late, FIRST));
    let refs = third.refs(&mut driver, &grant);
    let id = third.request(&mut driver, &grant, &refs, "");
    let page = third.page(&mut driver, &id, FIRST);
    assert_eq!(view(&driver, &grant, &page).unwrap().0.len(), 2);
    assert_eq!(third.sent(), "");
}

#[test]
fn expiry_revision_and_revocation_fence_in_flight_responses_and_cursors() {
    for change in ["expire", "replace", "revoke"] {
        let (mut driver, peer, grant) = setup("a", true);
        let refs = peer.refs(&mut driver, &grant);
        let id = peer.request(&mut driver, &grant, &refs, "");
        let page = peer.page(&mut driver, &id, FIRST);
        let pending = peer.request(&mut driver, &grant, &page, r#","cursor":"next""#);
        let renewed = Permit {
            revision: 3,
            ..grant.clone()
        };
        match change {
            "expire" => driver.gate_mut().advance(grant.expires),
            "replace" => driver.gate_mut().issue(&renewed),
            _ => driver.gate_mut().revoke(&grant.id),
        }
        rejected(&peer.reply(&mut driver, &pending, &FIRST.replace("\"next\"", "null")));
        assert!(driver.read_history_content(&grant, &refs, "t").is_err());
        assert!(driver.read_history_content(&renewed, &page, "t").is_err());
        assert_eq!(peer.sent(), "");
    }
}

#[test]
fn a_cursor_cannot_return_after_an_intervening_page() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let id = peer.request(&mut driver, &grant, &refs, "");
    let first = peer.page(&mut driver, &id, FIRST);
    let second = peer.request(&mut driver, &grant, &first, r#","cursor":"next""#);
    let middle = r#"{"threadId":"same","cursor":"next","data":[],"nextCursor":"later"}"#;
    let page = peer.page(&mut driver, &second, middle);
    let third = peer.request(&mut driver, &grant, &page, r#","cursor":"later""#);
    rejected(&peer.reply(&mut driver, &third, FIRST));
    assert_eq!(peer.sent(), "");
}

#[test]
fn nested_ownership_is_checked_before_any_message_is_delivered() {
    let (mut driver, peer, grant) = setup("a", true);
    let refs = peer.refs(&mut driver, &grant);
    let conflict = r#""turn":{"id":"t","thread":{"id":"same","turnId":"other"}}"#;
    for hint in [
        conflict,
        r#""thread":{"id":"same","turn":{"id":"other"}}"#,
        r#""turn":{"id":"t","thread":{"id":"same","turn":{"id":"t","profileId":"other"}}}"#,
        r#""thread":{"id":"same","thread":{"id":"other"}}"#,
        r#""turn":{"id":"t","turn":{"id":"t","requestId":"other"}}"#,
        r#""turn":{"id":"t","thread":{"id":"same","itemId":"u"}}"#,
        r#""thread":{"id":"same","turn":null}"#,
    ] {
        let id = peer.request(&mut driver, &grant, &refs, "");
        // The first row is valid. A conflict on the second must suppress both.
        let body = FIRST.replace(r#""id":"m""#, &format!(r#""id":"m",{hint}"#));
        let notices = peer.reply(&mut driver, &id, &body);
        let mut callbacks = 0;
        for notice in &notices {
            if let Notice::HistoryPage { page, .. } = notice {
                let _ = driver.take_history_content(&grant, page, "t", |_, _, _| callbacks += 1);
            }
        }
        assert_eq!(callbacks, 0);
        rejected(&notices);
        assert_eq!(peer.sent(), "");
    }

    // The same ownership rules apply outside the item, down to text parts.
    for field in [
        r#""threadId":"same""#,
        r#""text":"题""#,
        r#""item":{"id":"m""#,
    ] {
        let id = peer.request(&mut driver, &grant, &refs, "");
        let body = FIRST.replace(field, &format!("{conflict},{field}"));
        rejected(&peer.reply(&mut driver, &id, &body));
    }
    let id = peer.request(&mut driver, &grant, &refs, "");
    let frame = format!(r#"{{"id":"{id}",{conflict},"result":{FIRST}}}"#);
    rejected(&peer.frame(&mut driver, &frame));

    let id = peer.request(&mut driver, &grant, &refs, "");
    let valid = r#""id":"m","turn":{"id":"t","thread":{"id":"same","turnId":"t","itemId":"m"}},"thread":{"id":"same","turn":{"id":"t","accountId":"a"}}"#;
    let page = peer.page(&mut driver, &id, &FIRST.replace(r#""id":"m""#, valid));
    assert_eq!(
        view(&driver, &grant, &page).unwrap(),
        (
            vec!["u/user/问题".into(), "m/assistant/private".into()],
            false
        )
    );
    assert_eq!(peer.sent(), "");
}
