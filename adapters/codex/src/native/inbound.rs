//! Decode the supported App Server subset. Never forward raw error detail,
//! approval bodies, paths or history from a mismatched response.
use super::{ApprovalKey, NativeSession, Pending};
use crate::{json, Notice, Permit, RejectReason, Scope, Value};
use std::io::{ErrorKind, Read, Write};

fn rejected() -> Notice {
    Notice::Rejected(RejectReason::Unroutable(
        "native identity or shape mismatch".into(),
    ))
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name)?.as_str().filter(|v| !v.trim().is_empty())
}

pub(super) fn conflicts(value: &Value, name: &str, expected: &str) -> bool {
    value
        .get(name)
        .is_some_and(|v| v.as_str() != Some(expected))
}

// Encode the id itself as the internal key. Integer 7 and string "7" must
// not alias, and the original type must survive the round trip.
fn server_key(id: &Value) -> Option<String> {
    match id {
        Value::Int(_) => json::write(id).ok(),
        Value::Str(s) if !s.trim().is_empty() => json::write(id).ok(),
        _ => None,
    }
}

impl<S: Read + Write> NativeSession<S> {
    /// One bounded, non-blocking read. No writes except the second half of
    /// an explicitly requested handshake.
    pub fn poll(&mut self) -> Vec<Notice> {
        let Some(channel) = &mut self.channel else {
            return Vec::new();
        };
        let frames = match channel.receive() {
            Ok(frames) => frames,
            Err(error) => {
                self.fence();
                let mut out = Vec::new();
                if error.kind() == ErrorKind::InvalidData {
                    out.push(Notice::Rejected(RejectReason::Malformed(
                        "invalid native frame".into(),
                    )));
                }
                out.push(Notice::Disconnected);
                return out;
            }
        };
        let mut notices = Vec::new();
        for frame in frames {
            notices.push(self.route(frame).unwrap_or_else(rejected));
            if self.channel.is_none() {
                break;
            }
        }
        notices
    }

    fn route(&mut self, frame: Value) -> Option<Notice> {
        if conflicts(&frame, "jsonrpc", "2.0") || self.routing.wrong_origin(&frame) {
            return None;
        }
        let result = frame.get("result");
        let error = frame.get("error");
        if let Some(method) = frame.get("method") {
            if !self.ready || result.is_some() || error.is_some() {
                return None;
            }
            if method.as_str().is_some_and(crate::is_execution) {
                self.tainted = true;
            }
            let params = frame.get("params").unwrap_or(&Value::Null);
            if let Some(id) = frame.get("id") {
                let key = server_key(id)?;
                let route = match self.approval(method.as_str()?, &frame, params) {
                    Some(r) if self.closed_approvals.contains(&ApprovalKey::from(&r)) => {
                        Err(RejectReason::Replay)
                    }
                    Some(r) => Ok(r),
                    None => Err(RejectReason::Unroutable("unsupported approval".into())),
                };
                // Even a replay must reserve its id on this connection.
                return Some(self.routing.request(key, route));
            }
            if self.routing.wrong_origin(params) {
                return None;
            }
            return match method.as_str()? {
                "serverRequest/resolved" => self.resolved(&frame, params),
                "turn/started" => self.turn_event(&frame, params, false),
                "turn/completed" => self.turn_event(&frame, params, true),
                "item/agentMessage/delta" => self.delta(&frame, params),
                _ => None,
            };
        }
        let id = field(&frame, "id")?.to_owned();
        if frame.get("params").is_some() || result.is_some() == error.is_some() {
            return None;
        }
        let pending = self.pending.remove(&id)?;
        if let Some(error) = error {
            return Some(Notice::Failed {
                id,
                code: error.get("code")?.as_int()?,
                message: "native request failed".into(),
            });
        }
        let result = result?;
        if self.routing.wrong_origin(result) {
            return None;
        }
        match pending {
            Pending::Hello => self.initialized(result),
            Pending::Read(permit, expected) => {
                if permit.scope == Scope::ReadHistory
                    && !self.history_owner(&frame, &permit.thread, &id)
                {
                    return None;
                }
                self.read_result(id, &permit, expected.as_deref(), &frame, result)
            }
            Pending::Page(permit, cursor) => {
                self.page_result(id, permit, cursor.as_deref(), &frame, result)
            }
            Pending::Start(attempt) => self.started(id, &attempt, &frame, result),
            Pending::Stop(thread, turn) => {
                if !matches!(result, Value::Obj(_))
                    || !self.turn_owner(&[&frame, result], &thread, &turn, Some(&id), None)
                {
                    return None;
                }
                // Acknowledgement is not a terminal turn status.
                Some(Notice::Response {
                    id,
                    result: Value::Obj(vec![]),
                })
            }
        }
    }

    fn initialized(&mut self, result: &Value) -> Option<Notice> {
        if field(result, "userAgent")? != self.allowed.server
            || field(result, "codexHome")? != self.home
        {
            return None;
        }
        if self
            .write(Value::from(vec![("method", "initialized".into())]))
            .is_err()
        {
            return Some(Notice::Disconnected);
        }
        self.ready = true;
        Some(Notice::Ready(self.allowed.clone()))
    }

    fn approval(&self, method: &str, frame: &Value, params: &Value) -> Option<handoff::Route> {
        if method != "item/commandExecution/requestApproval" || !self.allowed.approvals {
            return None;
        }
        let mut params = params.clone();
        // A command without a separate approval id is keyed by its item.
        if matches!(params.get("approvalId"), None | Some(Value::Null)) {
            let item = field(&params, "itemId")?.to_owned();
            let Value::Obj(entries) = &mut params else {
                return None;
            };
            entries.retain(|(k, _)| k != "approvalId");
            entries.push(("approvalId".into(), item.into()));
        }
        let route = self.routing.route(&params).ok()?;
        (self.watches(&route.thread, &route.turn)
            && self.turn_owner(
                &[frame, &params],
                &route.thread,
                &route.turn,
                None,
                Some(&route.item),
            )
            && !conflicts(frame, "approvalId", &route.approval))
        .then_some(route)
    }

    fn resolved(&mut self, frame: &Value, params: &Value) -> Option<Notice> {
        let request = params.get("requestId")?;
        let thread = field(params, "threadId")?;
        // Even an early resolution reserves its id. Reject conflicting echoes
        // before touching the ledger, comparing JSON types as well as values.
        if frame.get("requestId").is_some_and(|echo| echo != request)
            || conflicts(frame, "threadId", thread)
        {
            return None;
        }
        let key = server_key(request)?;
        let route = self.routing.observed_resolution(&key)?;
        if thread != route.thread
            || !self.turn_owner(
                &[frame, params],
                &route.thread,
                &route.turn,
                None,
                Some(&route.item),
            )
            || conflicts(frame, "approvalId", &route.approval)
            || conflicts(params, "approvalId", &route.approval)
        {
            return None;
        }
        self.closed_approvals.insert(ApprovalKey::from(&route));
        Some(self.routing.resolve(route))
    }

    // Nested thread and turn hints can disqualify a frame, never establish
    // a watch. Share this check with history content. The codec bounds depth.
    pub(super) fn turn_owner(
        &self,
        values: &[&Value],
        thread: &str,
        turn: &str,
        request: Option<&str>,
        item: Option<&str>,
    ) -> bool {
        values.iter().all(|value| {
            !self.routing.wrong_origin(value)
                && !conflicts(value, "threadId", thread)
                && !conflicts(value, "turnId", turn)
                && !request.is_some_and(|id| conflicts(value, "requestId", id))
                && !item.is_some_and(|id| conflicts(value, "itemId", id))
                && [("thread", thread), ("turn", turn)]
                    .into_iter()
                    .all(|(key, expected)| {
                        value.get(key).is_none_or(|hint| {
                            field(hint, "id") == Some(expected)
                                && self.turn_owner(&[hint], thread, turn, request, item)
                        })
                    })
        })
    }

    fn started(
        &mut self,
        id: String,
        attempt: &str,
        frame: &Value,
        result: &Value,
    ) -> Option<Notice> {
        let turn = result.get("turn")?;
        let native = field(turn, "id")?;
        let thread = &self.attempts.get(attempt)?.thread;
        if !self.turn_owner(&[frame, result], thread, native, Some(&id), None)
            || field(turn, "status")? != "inProgress"
            || self.closed.contains(&(thread.clone(), native.into()))
            || self.watching.get(thread).is_some_and(|t| t != native)
        {
            return None;
        }
        let thread = thread.clone();
        self.watching.insert(thread.clone(), native.into());
        self.attempts.get_mut(attempt)?.native_turn = Some(native.into());
        Some(Notice::Response {
            id,
            result: Value::from(vec![("threadId", thread.into()), ("turnId", native.into())]),
        })
    }

    fn delta(&self, frame: &Value, params: &Value) -> Option<Notice> {
        let thread = field(params, "threadId")?;
        let native = field(params, "turnId")?;
        let item = field(params, "itemId")?;
        let delta = params.get("delta")?.as_str()?;
        if !self.watches(thread, native)
            || !self.turn_owner(&[frame, params], thread, native, None, Some(item))
        {
            return None;
        }
        // Preserve whitespace, but never project an entire item or its metadata.
        Some(Notice::Response {
            id: native.into(),
            result: Value::from(vec![
                ("threadId", thread.into()),
                ("turnId", native.into()),
                ("itemId", item.into()),
                ("delta", delta.into()),
            ]),
        })
    }

    fn turn_event(&mut self, frame: &Value, params: &Value, terminal: bool) -> Option<Notice> {
        let thread = field(params, "threadId")?;
        let turn = params.get("turn")?;
        let native = field(turn, "id")?;
        let status = field(turn, "status")?;
        if !self.watches(thread, native)
            || !self.turn_owner(&[frame, params], thread, native, None, None)
        {
            return None;
        }
        match (terminal, status) {
            (true, "completed" | "interrupted" | "failed") => self.finish_turn(thread, native),
            (false, "inProgress") => (),
            _ => return None,
        }
        Some(Notice::Response {
            id: native.into(),
            result: Value::from(vec![
                ("threadId", thread.into()),
                ("turnId", native.into()),
                ("status", status.into()),
            ]),
        })
    }

    fn finish_turn(&mut self, thread: &str, native: &str) {
        self.closed.insert((thread.into(), native.into()));
        self.closed_approvals
            .retain(|key| key.thread != thread || key.turn != native);
        if self.watches(thread, native) {
            self.watching.remove(thread);
            self.stopping.remove(thread);
            self.routing.retire_turn(thread, native);
        }
        self.unknown.retain(|id| {
            let attempt = &self.attempts[id];
            attempt.thread != thread || attempt.native_turn.as_deref() != Some(native)
        });
    }

    fn read_result(
        &mut self,
        id: String,
        permit: &Permit,
        expected: Option<&str>,
        frame: &Value,
        result: &Value,
    ) -> Option<Notice> {
        let thread = &permit.thread;
        self.routing.check(permit, thread).ok()?;
        if conflicts(result, "threadId", thread) {
            return None;
        }
        let checked = match &permit.scope {
            Scope::ReadHistory if self.history_owner(result, thread, &id) => {
                self.snapshot(result, thread)?
            }
            Scope::Reconcile { attempt } => {
                if conflicts(result, "requestId", attempt) || conflicts(result, "attempt", attempt)
                {
                    return None;
                }
                if let Some(turn) = expected {
                    let Value::Arr(rows) = result.get("data")? else {
                        return None;
                    };
                    let [row] = rows.as_slice() else { return None };
                    if field(row, "id")? != turn
                        || !self.turn_owner(
                            &[frame, result, row],
                            thread,
                            turn,
                            Some(attempt),
                            None,
                        )
                    {
                        return None;
                    }
                    let status = field(row, "status")?;
                    if matches!(status, "completed" | "interrupted" | "failed") {
                        self.finish_turn(thread, turn);
                    }
                    Value::from(vec![
                        ("attempt", attempt.clone().into()),
                        ("threadId", thread.clone().into()),
                        ("turnId", turn.into()),
                        ("status", status.into()),
                    ])
                } else {
                    self.snapshot(result, thread)?;
                    Value::from(vec![
                        ("attempt", attempt.clone().into()),
                        ("status", "unknown".into()),
                    ])
                }
            }
            _ => return None,
        };
        Some(Notice::Response {
            id,
            result: checked,
        })
    }

    fn matches_thread(&self, thread: &Value, expected: &str) -> bool {
        field(thread, "id") == Some(expected)
            && !conflicts(thread, "threadId", expected)
            && !self.routing.wrong_origin(thread)
    }

    // An explicit nested thread can contradict, but never substitute for,
    // the owner required by the particular history response.
    pub(super) fn history_owner(&self, value: &Value, thread: &str, id: &str) -> bool {
        !self.routing.wrong_origin(value)
            && !conflicts(value, "threadId", thread)
            && !conflicts(value, "requestId", id)
            && value.get("thread").is_none_or(|hint| {
                self.matches_thread(hint, thread) && !conflicts(hint, "requestId", id)
            })
    }

    fn snapshot(&self, result: &Value, expected: &str) -> Option<Value> {
        let thread = result.get("thread")?;
        if !self.matches_thread(thread, expected) {
            return None;
        }
        let mut fields = vec![("threadId", expected.into())];
        if let Some(preview) = thread.get("preview").and_then(Value::as_str) {
            fields.push(("preview", preview.into()));
        }
        if let Some(status) = thread.get("status").and_then(|v| field(v, "type")) {
            fields.push(("status", status.into()));
        }
        Some(Value::from(fields))
    }
}
