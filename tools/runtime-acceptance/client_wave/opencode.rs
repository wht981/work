use super::*;
use mock_acp::opencode::{
    handshake::{Input, Launch, Status},
    timing::{AttemptRef, Outcome, Terminal, WriteEvidence},
    Bridge,
};

#[test]
fn pooled_opencode_bridge() {
    for lost in [false, true] {
        let (s, row) = sample("opencode", lost);
        let key = AttemptRef {
            scope: s.clone(),
            session: "thread-7".into(),
            config: "fixture".into(),
            attempt: row["run"].as_str().unwrap().into(),
            request: row["writes"][2]["request"].clone(),
        };
        let launch = Launch {
            cwd: "/a8",
            version: "1.19.6",
            args: &["acp"],
        };
        let (mut b, init) = Bridge::start(admission(&s), launch, &key.config, 100, 50, 30, || {
            MockPipe::new(s.clone())
        })
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&init.into_bytes(&s).unwrap()).unwrap(),
            row["writes"][0]
        );
        let line = |i| format!("{}\n", row["replies"][i]);
        let hello = b
            .observe(
                &s,
                101,
                Input::Bytes(line(0usize).as_bytes()),
                None,
                |_| panic!(),
            )
            .unwrap();
        assert_eq!(
            hello.status,
            Status::Ready {
                load_session: false
            }
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&b.open(&s).unwrap()).unwrap(),
            row["writes"][1]
        );
        let mut events = Vec::new();
        b.observe(&s, 102, Input::Bytes(line(1).as_bytes()), None, |n| {
            events.push(n.unwrap().event)
        })
        .unwrap();
        assert_eq!(events, [Event::Opened]);
        // Synthetic evidence from the test port. No ACP prompt is encoded.
        b.record_write(103, &key, WriteEvidence::Written).unwrap();
        if lost {
            let d = b
                .observe(&s, 104, Input::Eof, Some(&key), |_| panic!())
                .unwrap();
            assert_eq!(d.timing.outcome, Outcome::Unknown);
        } else {
            let mut output = vec![];
            let bytes = line(2) + &line(3);
            let d = b
                .observe(&s, 104, Input::Bytes(bytes.as_bytes()), Some(&key), |n| {
                    output.push(n.unwrap())
                })
                .unwrap();
            assert_eq!(output.len(), 2);
            assert_eq!(output[0].session.as_deref(), Some("thread-7"));
            assert!(d.timing.first_update.is_some());
            assert_eq!(d.timing.outcome, Outcome::Candidate(Terminal::EndTurn));
        }
        assert_eq!(b.sent(), &row["writes"].as_array().unwrap()[..2]);
    }
}
