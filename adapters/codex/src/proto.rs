//! JSON-RPC 2.0 framing and the simulated Codex app-server method
//! vocabulary. The vocabulary mirrors native semantics (handshake, read-only
//! history and status queries, restricted turn start, approvals, targeted
//! interrupt) but every value here is synthetic: no real binary, account or
//! network is ever involved.
use crate::json::{self, Value};
use handoff::{Lease, Route};

pub const INITIALIZE: &str = "initialize";
pub const THREAD_READ: &str = "thread/read";
pub const REQUEST_STATUS: &str = "request/status";
pub const TURN_START: &str = "turn/start";
pub const ITEM_APPROVAL: &str = "item/approval";
pub const APPROVAL_RESOLVED: &str = "item/approvalResolved";
pub const TURN_INTERRUPT: &str = "turn/interrupt";
/// Resume-class methods must never be emitted by this adapter. Reconnect
/// reconciles read-only; it never restarts work.
pub const THREAD_RESUME: &str = "thread/resume";

/// Read-only business queries. Safe to send for observation; they must not
/// resume or start execution.
pub fn is_read_only(method: &str) -> bool {
    matches!(method, THREAD_READ | REQUEST_STATUS)
}
/// Execution-class methods the adapter never sends implicitly.
pub fn is_execution(method: &str) -> bool {
    matches!(method, TURN_START | THREAD_RESUME)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Request {
        id: String,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Result {
        id: String,
        result: Value,
    },
    Failure {
        id: String,
        code: i64,
        message: String,
    },
}

impl Message {
    pub fn id(&self) -> Option<&str> {
        match self {
            Message::Request { id, .. }
            | Message::Result { id, .. }
            | Message::Failure { id, .. } => Some(id),
            Message::Notification { .. } => None,
        }
    }
    pub fn method(&self) -> Option<&str> {
        match self {
            Message::Request { method, .. } | Message::Notification { method, .. } => Some(method),
            _ => None,
        }
    }
}

pub fn encode(message: &Message) -> String {
    let mut entries: Vec<(String, Value)> = vec![("jsonrpc".into(), "2.0".into())];
    match message {
        Message::Request { id, method, params } => {
            entries.push(("id".into(), id.clone().into()));
            entries.push(("method".into(), method.clone().into()));
            entries.push(("params".into(), params.clone()));
        }
        Message::Notification { method, params } => {
            entries.push(("method".into(), method.clone().into()));
            entries.push(("params".into(), params.clone()));
        }
        Message::Result { id, result } => {
            entries.push(("id".into(), id.clone().into()));
            entries.push(("result".into(), result.clone()));
        }
        Message::Failure { id, code, message } => {
            entries.push(("id".into(), id.clone().into()));
            entries.push((
                "error".into(),
                Value::from(vec![
                    ("code", (*code).into()),
                    ("message", message.clone().into()),
                ]),
            ));
        }
    }
    // Outbound frames are adapter-built and shallow by construction (never
    // nested beyond a few levels), so the depth cap cannot fire here.
    json::write(&Value::Obj(entries)).expect("outbound frames are shallow")
}

pub fn decode(text: &str) -> Result<Message, String> {
    let value = json::parse(text).map_err(|e| format!("json at {}: {}", e.offset, e.reason))?;
    Message::from_value(&value)
}

impl Message {
    pub fn from_value(value: &Value) -> Result<Message, String> {
        if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err("not jsonrpc 2.0".into());
        }
        let id = value.get("id").and_then(Value::as_str).map(str::to_string);
        let method = value.get("method").and_then(Value::as_str);
        match (id, method) {
            (Some(id), Some(method)) => Ok(Message::Request {
                id,
                method: method.to_string(),
                params: value.get("params").cloned().unwrap_or(Value::Null),
            }),
            (None, Some(method)) => Ok(Message::Notification {
                method: method.to_string(),
                params: value.get("params").cloned().unwrap_or(Value::Null),
            }),
            (Some(id), None) => {
                if let Some(error) = value.get("error") {
                    Ok(Message::Failure {
                        id,
                        code: error.get("code").and_then(Value::as_int).unwrap_or(-1),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                } else if let Some(result) = value.get("result") {
                    Ok(Message::Result {
                        id,
                        result: result.clone(),
                    })
                } else {
                    Err("response without result or error".into())
                }
            }
            (None, None) => Err("frame without id and method".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    Oversized,
}

/// Incremental NDJSON splitter. Frames may arrive split across reads or
/// several per chunk; malformed lines are reported and skipped so one bad
/// frame cannot wedge the connection.
#[derive(Default)]
pub struct Framer {
    buf: Vec<u8>,
}

pub const MAX_FRAME: usize = 1 << 20;

impl Framer {
    pub fn reset(&mut self) {
        self.buf.clear();
    }
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Result<Message, String>>, FrameError> {
        self.buf.extend_from_slice(bytes);
        if self.buf.len() > MAX_FRAME {
            self.buf.clear();
            return Err(FrameError::Oversized);
        }
        let mut out = Vec::new();
        while let Some(at) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=at).collect();
            let line = &line[..line.len() - 1];
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            out.push(match std::str::from_utf8(line) {
                Ok(text) => decode(text),
                Err(_) => Err("frame is not utf-8".into()),
            });
        }
        Ok(out)
    }
}

/// Where capability evidence came from. `Native` exists so call sites can
/// label real observations; this crate's tests only ever build `Simulated`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Simulated,
    Native,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capabilities {
    pub server: String,
    pub protocol: i64,
    pub read: bool,
    pub execute: bool,
    pub approvals: bool,
    pub interrupt: bool,
    pub models: Vec<String>,
    pub evidence: Evidence,
}

impl Capabilities {
    pub fn simulated(server: &str) -> Self {
        Capabilities {
            server: server.into(),
            protocol: 1,
            read: true,
            execute: true,
            approvals: true,
            interrupt: true,
            models: vec!["sim-model".into()],
            evidence: Evidence::Simulated,
        }
    }
    pub fn from_result(result: &Value, evidence: Evidence) -> Result<Capabilities, String> {
        let caps = result.get("capabilities").ok_or("missing capabilities")?;
        let flag = |key: &str| caps.get(key).and_then(Value::as_bool).unwrap_or(false);
        Ok(Capabilities {
            server: result
                .get("serverVersion")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
            protocol: result
                .get("protocolVersion")
                .and_then(Value::as_int)
                .unwrap_or(0),
            read: flag("read"),
            execute: flag("execute"),
            approvals: flag("approvals"),
            interrupt: flag("interrupt"),
            models: caps
                .get("models")
                .map(|v| match v {
                    Value::Arr(items) => items
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_string))
                        .collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default(),
            evidence,
        })
    }
}

/// Minimal restricted-execution content. The adapter wraps it in a fixed
/// envelope; nothing beyond these fields can leave the process.
#[derive(Clone, Debug, PartialEq)]
pub struct ExecutionPayload {
    pub material_ref: String,
    pub instruction: String,
}

pub fn initialize(id: &str) -> Message {
    Message::Request {
        id: id.into(),
        method: INITIALIZE.into(),
        params: Value::from(vec![
            ("client", Value::from(vec![("name", "work".into())])),
            ("protocolVersion", 1.into()),
        ]),
    }
}

pub fn read_history(id: &str, thread: &str, up_to: Option<&str>) -> Message {
    let mut params = vec![("threadId", thread.into())];
    if let Some(up_to) = up_to {
        params.push(("upTo", up_to.into()));
    }
    Message::Request {
        id: id.into(),
        method: THREAD_READ.into(),
        params: Value::from(params),
    }
}

pub fn status(id: &str, attempt: &str) -> Message {
    Message::Request {
        id: id.into(),
        method: REQUEST_STATUS.into(),
        params: Value::from(vec![("requestId", attempt.into())]),
    }
}

pub fn start_turn(id: &str, thread: &str, turn: &str, payload: &ExecutionPayload) -> Message {
    Message::Request {
        id: id.into(),
        method: TURN_START.into(),
        params: Value::from(vec![
            ("threadId", thread.into()),
            ("turnId", turn.into()),
            (
                "input",
                Value::from(vec![
                    ("materialRef", payload.material_ref.clone().into()),
                    ("instruction", payload.instruction.clone().into()),
                ]),
            ),
        ]),
    }
}

pub fn interrupt(thread: &str, turn: &str) -> Message {
    Message::Notification {
        method: TURN_INTERRUPT.into(),
        params: Value::from(vec![("threadId", thread.into()), ("turnId", turn.into())]),
    }
}

/// The approval answer carries the server request id and the decision only:
/// no thread content, no account data, no directories.
pub fn answer_approval(id: &str, approval: &str, decision: &str) -> Message {
    Message::Result {
        id: id.into(),
        result: Value::from(vec![
            ("approvalId", approval.into()),
            ("decision", decision.into()),
        ]),
    }
}

/// Route an incoming approval request to its full attribution tuple. Any
/// missing field makes the request unroutable.
pub fn approval_route(params: &Value, lease: &Lease, connection: u64) -> Result<Route, String> {
    let field = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("approval missing {key}"))
    };
    Ok(Route {
        lease: lease.clone(),
        connection,
        thread: field("threadId")?,
        turn: field("turnId")?,
        item: field("itemId")?,
        approval: field("approvalId")?,
    })
}

#[test]
fn codec_round_trip_and_partial_frames() {
    let message = start_turn(
        "req-9",
        "thread-1",
        "turn-1",
        &ExecutionPayload {
            material_ref: "mat-1".into(),
            instruction: "核对 C 版".into(),
        },
    );
    let line = format!("{}\n", encode(&message));
    let mut framer = Framer::default();
    let (head, tail) = line.as_bytes().split_at(7);
    assert!(framer.push(head).expect("head").is_empty());
    let decoded = framer.push(tail).expect("tail");
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].as_ref().expect("decoded"), &message);
}

#[test]
fn malformed_and_oversized_frames_do_not_wedge_the_connection() {
    let mut framer = Framer::default();
    let good = format!("{}\n", encode(&initialize("req-1")));
    let batch = format!("not json {{}}\n{good}\n{{\"jsonrpc\":\"2.0\"}}\n");
    let frames = framer.push(batch.as_bytes()).expect("frames");
    assert_eq!(frames.len(), 3);
    assert!(frames[0].is_err());
    assert!(frames[1].as_ref().expect("good").method() == Some(INITIALIZE));
    assert!(frames[2].is_err());
    let huge = vec![b'a'; MAX_FRAME + 1];
    assert_eq!(framer.push(&huge), Err(FrameError::Oversized));
    // The framer recovers: the next well-formed frame still parses.
    let recovered = framer.push(good.as_bytes()).expect("recovered");
    assert_eq!(recovered.len(), 1);
}

#[test]
fn approval_route_requires_full_attribution() {
    let lease = Lease {
        instance: 1,
        generation: 2,
        id: 3,
    };
    let full = Value::from(vec![
        ("threadId", "t".into()),
        ("turnId", "turn".into()),
        ("itemId", "item".into()),
        ("approvalId", "ap-1".into()),
    ]);
    let route = approval_route(&full, &lease, 4).expect("full");
    assert_eq!(
        (
            route.thread.as_str(),
            route.turn.as_str(),
            route.item.as_str(),
            route.approval.as_str(),
            route.connection
        ),
        ("t", "turn", "item", "ap-1", 4)
    );
    let missing = Value::from(vec![
        ("threadId", "t".into()),
        ("turnId", "turn".into()),
        ("itemId", "item".into()),
    ]);
    assert!(approval_route(&missing, &lease, 4).is_err());
    let empty = Value::from(vec![
        ("threadId", "t".into()),
        ("turnId", "turn".into()),
        ("itemId", "item".into()),
        ("approvalId", "".into()),
    ]);
    assert!(approval_route(&empty, &lease, 4).is_err());
}
