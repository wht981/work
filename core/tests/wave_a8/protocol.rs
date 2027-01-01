use super::pipe::{wait, Pipe};
use handoff::{Config, Lease};
use mock_codex::{Capabilities, ExecutionPayload, Gate, NativeSession, Notice, Permit, Scope};
use records::dispatch::{AcquireRequest, SendRequest};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};

// Supplemental candidate check. The common baseline has no native delta
// decoder. offline.py explicitly requires it on a candidate containing A3.
fn require_delta() -> bool {
    std::env::var_os("A8_REQUIRE_NATIVE_DELTA").is_some()
}

pub fn replies(client: &str) -> [String; 4] {
    if client == "codex" {
        let mut progress =
            json!({"id":"1-2","result":{"turn":{"id":"3","status":"inProgress"}}}).to_string();
        if require_delta() {
            progress.push('\n');
            progress.push_str(
                &json!({"method":"item/agentMessage/delta","params":{
                    "threadId":"thread-7","turnId":"3","itemId":"part","delta":" ok "
                }})
                .to_string(),
            );
        }
        return [
            json!({"id":"1-1","result":{"userAgent":"fixture","codexHome":"/a8"}}).to_string(),
            String::new(),
            progress,
            json!({"method":"turn/completed","params":{"threadId":"thread-7","turn":{"id":"3","status":"completed"}}}).to_string()
        ];
    }
    let (product, version) = match client {
        "opencode" => ("opencode", "1.19.6"),
        "kimi-code" => ("Kimi Code CLI", "1.0.0"),
        _ => panic!("unexpected client"),
    };
    [
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":product,"version":version},"agentCapabilities":{"loadSession":false}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"thread-7"}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-7","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"}}}}),
        json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}})
    ].map(|v|v.to_string())
}

pub fn native(pipe: Pipe, lease: &Lease, r: &AcquireRequest, lost: bool) {
    let cfg = Config {
        account: r.account_id.clone(),
        profile: r.profile_id.clone(),
        launch: "fixture".into(),
    };
    let mut s = NativeSession::new(
        pipe,
        Gate::at(1),
        lease,
        1,
        &cfg,
        "/a8",
        Capabilities::simulated("fixture"),
    )
    .unwrap();
    s.handshake().unwrap();
    let mut notices = Vec::new();
    wait(|| {
        notices.extend(s.poll());
        !notices.is_empty()
    });
    assert!(matches!(notices.as_slice(), [Notice::Ready(_)]));
    let permit = Permit {
        id: r.grant_id.clone(),
        account: cfg.account,
        profile: cfg.profile,
        thread: "thread-7".into(),
        scope: Scope::Execute {
            turn: r.run_id.clone(),
        },
        expires: 10,
        revision: 1,
    };
    s.gate_mut().issue(&permit);
    let id = s
        .start_turn(
            &permit,
            &ExecutionPayload {
                instruction: "ok".into(),
                material_ref: r.content_ref.clone(),
            },
        )
        .unwrap();
    notices.clear();
    wait(|| {
        notices.extend(s.poll());
        notices.len()
            >= if lost {
                1
            } else {
                2 + usize::from(require_delta())
            }
    });
    if lost {
        assert_eq!(notices, [Notice::Disconnected]);
        assert!(s.unknown_attempts().contains(&r.run_id));
    } else {
        if require_delta() {
            let Notice::Response { id, result } = notices.remove(1) else {
                panic!("missing native delta")
            };
            assert_eq!(id, "3");
            for (field, expected) in [
                ("threadId", "thread-7"),
                ("turnId", "3"),
                ("itemId", "part"),
                ("delta", " ok "),
            ] {
                assert_eq!(result.get(field).and_then(|v| v.as_str()), Some(expected));
            }
            println!("A8 codex native_delta=1");
        }
        let [Notice::Response {
            id: ack,
            result: start,
        }, Notice::Response {
            id: turn,
            result: end,
        }] = notices.as_slice()
        else {
            panic!("unexpected notices {notices:?}")
        };
        assert_eq!(ack, &id);
        assert_eq!(start.get("turnId").unwrap().as_str(), Some("3"));
        assert_eq!(turn, "3");
        assert_eq!(end.get("threadId").unwrap().as_str(), Some("thread-7"));
        assert_eq!(end.get("status").unwrap().as_str(), Some("completed"));
        assert!(s.unknown_attempts().is_empty());
    }
}

// ADR 0011: records cannot link mock-acp. Collect the actual pooled transcript
// for independent adapter replay. The third line is a fixture trigger only.
pub fn acp_fixture(mut pipe: Pipe, r: &SendRequest, lost: bool) -> Vec<Value> {
    let mut data = Vec::new();
    for (request, target) in [
        (
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}),
            1,
        ),
        (
            json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/a8","mcpServers":[]}}),
            2,
        ),
        (
            json!({"method":"fixture/observe","run":r.run_id,"request":3}),
            4,
        ),
    ] {
        writeln!(pipe, "{request}").unwrap();
        let mut eof = false;
        wait(|| {
            let mut buf = [0; 4096];
            match pipe.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return false,
                Err(e) => panic!("read: {e}"),
            }
            assert!(data.len() < 8192);
            eof || data.iter().filter(|&&b| b == b'\n').count() >= target
        });
        assert_eq!(eof, lost && target == 4);
    }
    let rows: Vec<_> = serde_json::Deserializer::from_slice(&data)
        .into_iter::<Value>()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows[0]["id"], 1);
    assert_eq!(rows[1]["result"]["sessionId"], "thread-7");
    if !lost {
        assert_eq!(rows[2]["params"]["update"]["content"]["text"], "ok");
        assert_eq!(rows[3]["id"], 3);
        assert_eq!(rows[3]["result"]["stopReason"], "end_turn");
    }
    rows
}
