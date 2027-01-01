use super::*;
use mock_acp::kimi_code::{Bridge, Candidate, CommandStatus, Probe};

#[test]
fn pooled_kimi_bridge() {
    for lost in [false, true] {
        let (s, row) = sample("kimi-code", lost);
        let probe = Probe {
            origin: &s,
            product: "Kimi Code CLI",
            version: Some("1.0.0"),
            args: &["acp"],
            status: CommandStatus::Supported,
        };
        let (mut b, init) = Bridge::start(
            admission(&s),
            "1.0.0",
            || Some(Candidate::Cli(probe)),
            |_| MockPipe::new(s.clone()),
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&init).unwrap(),
            row["writes"][0]
        );
        let mut events = vec![];
        let mut chunks = vec![];
        // The CLI bridge covers setup and session updates, not prompt results.
        for i in 0..if lost { 2 } else { 3 } {
            if i == 1 {
                let open = b.open(&admission(&s)).unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&open).unwrap(),
                    row["writes"][1]
                );
            }
            let line = format!("{}\n", row["replies"][i as usize]);
            b.feed(
                &s,
                line.as_bytes(),
                |d| events.push(d.event),
                |t| {
                    assert_eq!(t.scope, &s);
                    assert_eq!(t.session, "thread-7");
                    chunks.push(t.text.to_owned());
                },
            )
            .unwrap();
        }
        assert_eq!(events[1], Event::Opened);
        if lost {
            assert!(chunks.is_empty());
            assert_eq!(b.eof(&s), Error::Unknown);
        } else {
            assert_eq!(chunks, ["ok"]);
            assert_eq!(
                events[2],
                Event::Live {
                    kind: "agent_message_chunk".into()
                }
            );
        }
        assert_eq!(b.sent(), &row["writes"].as_array().unwrap()[..2]);
    }
}
