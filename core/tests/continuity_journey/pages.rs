//! Additional W3 probe. Only the injected peer can supply the history page.
use super::codex::connect;
use mock_codex::{Notice, Permit};
use serde_json::json;

#[test]
fn codex_pages_remain_bound_to_their_original_reader() {
    let (mut session, peer, permit) = connect(true);
    let other = Permit {
        account: "stranger".into(),
        id: "wrong".into(),
        ..permit.clone()
    };
    session.gate_mut().issue(&other);
    assert!(session.read_history_page(&other, None).is_err());
    assert!(peer.sent.borrow().is_empty());
    let id = session.read_history_page(&permit, None).unwrap();
    let frame = peer.one("thread/turns/list");
    assert_eq!(frame["id"], id);
    assert_eq!(frame["params"]["threadId"], "thread");
    peer.feed(json!({"id":id,"result":{"threadId":"thread","data":[{"id":"turn-1","threadId":"thread","status":"completed","items":[]}],"nextCursor":null}}));
    let notices = session.poll();
    let [Notice::HistoryPage { id: actual, page }] = notices.as_slice() else {
        panic!("expected a verified page: {notices:?}")
    };
    assert_eq!(actual, &id);
    assert_eq!(session.history_refs(&permit, page).unwrap().len(), 1);
    assert!(session.history_refs(&other, page).is_err());
    let next = session.read_history_page(&permit, None).unwrap();
    peer.one("thread/turns/list");
    peer.feed(json!({"id":next,"result":{"threadId":"thread","data":[{"id":"turn-2","threadId":"other","status":"completed","items":[]}],"nextCursor":null}}));
    assert!(matches!(session.poll().as_slice(), [Notice::Rejected(_)]));
    session.gate_mut().revoke(&permit.id);
    assert!(session.history_refs(&permit, page).is_err());
    assert!(peer.sent.borrow().is_empty());
}
