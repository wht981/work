//! Compiled in the isolated mock-acp test target for a W3 commit.
use super::*;
use mock_acp::HistoryGrant;

fn permit(s: &Scope) -> Option<HistoryGrant<'_>> {
    Some(HistoryGrant {
        scope: s,
        session: "thread",
    })
}

#[test]
fn opencode_history_is_unavailable() {
    let s = scope("opencode");
    let mut c = opencode(&s);
    c.receive(&s, &init(&s, true)).unwrap();
    assert_eq!(
        c.check_history(&s, "thread", permit(&s)),
        Err(Error::Unsupported)
    );
    assert_eq!(
        c.check_history(&s, "thread", None),
        Err(Error::Unauthorized)
    );
    assert!(c.check_history(&s, "other", permit(&s)).is_err());
    assert!(c.check_history(&other(&s), "thread", permit(&s)).is_err());
    only_negotiation(c.sent());
}

#[test]
fn kimi_history_is_unavailable() {
    let s = scope(CLIENT);
    let mut c = kimi(&s);
    c.receive(&s, &init(&s, true)).unwrap();
    assert_eq!(
        c.check_history(&s, "thread", permit(&s)),
        Err(Error::Unsupported)
    );
    assert_eq!(
        c.check_history(&s, "thread", None),
        Err(Error::Unauthorized)
    );
    assert!(c.check_history(&s, "other", permit(&s)).is_err());
    assert!(c.check_history(&other(&s), "thread", permit(&s)).is_err());
    only_negotiation(c.sent());
}
