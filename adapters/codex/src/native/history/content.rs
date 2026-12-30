//! Per-turn read on the existing simulated channel. Only the host can select
//! a turn, using a verified reference page under its current ReadHistory grant.
use super::{
    conflicts, identifier, mismatch, HistoryPage, NativeSession, Pending, Permit, Query, Rows,
    SessionError, Value, LIMIT,
};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

const ITEMS: &str = "thread/items/list";
const MAX_TEXT_BYTES: usize = 16 * 1024;

struct Message {
    id: String,
    role: &'static str,
    text: String,
}

// Cloning a Notice must not grant a second projection or copy its plaintext.
#[derive(Clone)]
pub(super) struct Content {
    pub(super) request: String,
    turn: String,
    truncated: bool,
    messages: Arc<Mutex<Option<Vec<Message>>>>,
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.messages, &other.messages)
    }
}

impl<S: Read + Write> NativeSession<S> {
    /// Start from a reference page or continue the last content page for
    /// this turn. A new request supersedes prior item reads on this grant,
    /// including their cursors, even if the server fails. Restart explicitly
    /// from the references after failure. No fallback to loading all turns.
    /// As in the reference path the simulated peer must attest result.threadId.
    /// Each row supplies turnId and item. Failed(-32601) is unsupported.
    /// Only text userMessage and agentMessage items are accepted. One unknown
    /// item rejects the whole page before any callback can see a partial result.
    pub fn read_history_content(
        &mut self,
        permit: &Permit,
        page: &HistoryPage,
        turn: &str,
    ) -> Result<String, SessionError> {
        self.check_history(permit, Some(page), ITEMS)?;
        let cursor = match &page.rows {
            Rows::References(turns) if turns.iter().any(|id| id == turn) => None,
            Rows::Items(content) if content.turn == turn => {
                Some(page.next.clone().ok_or_else(mismatch)?)
            }
            _ => return Err(mismatch()),
        };
        let mut params = vec![
            ("threadId", permit.thread.clone().into()),
            ("turnId", turn.into()),
            ("limit", (LIMIT as i64).into()),
        ];
        if let Some(token) = &cursor {
            params.push(("cursor", token.clone().into()));
        }
        let query = Query::Items {
            turn: turn.into(),
            cursor,
        };
        let id = self.request(
            ITEMS,
            Value::from(params),
            Pending::Page(permit.clone(), Some(Box::new(query))),
        )?;
        let selection = self.content_requests.entry(permit.id.clone()).or_default();
        if matches!(page.rows, Rows::References(_)) {
            selection.cursors.clear();
        }
        selection.request.clone_from(&id);
        Ok(id)
    }

    /// Deliver each (item id, role, text) once, after validating the current
    /// selection. Ok(true) means truncated, independent of history_has_more.
    /// The text limit is 16 KiB per item, cut on a UTF-8 boundary.
    /// An empty complete page invokes no callback and returns Ok(false).
    /// No raw frames, tool results, reasoning, or error details are exposed.
    pub fn take_history_content(
        &self,
        permit: &Permit,
        page: &HistoryPage,
        turn: &str,
        mut receive: impl FnMut(&str, &str, &str),
    ) -> Result<bool, SessionError> {
        self.check_history(permit, Some(page), ITEMS)?;
        let Rows::Items(content) = &page.rows else {
            return Err(mismatch());
        };
        if content.turn != turn {
            return Err(mismatch());
        }
        let messages = content
            .messages
            .lock()
            .map_err(|_| mismatch())?
            .take()
            .ok_or_else(mismatch)?;
        for message in messages {
            receive(&message.id, message.role, &message.text);
        }
        Ok(content.truncated)
    }

    // Follow only explicit ownership hints. The native JSON parser bounds
    // nesting. Every hint must agree with the original selection, even when
    // thread and turn alternate or the same kind of hint appears twice.
    fn content_owner(
        &self,
        value: &Value,
        thread: &str,
        turn: &str,
        request: &str,
        item: Option<&str>,
    ) -> bool {
        self.history_owner(value, thread, request)
            && !conflicts(value, "turnId", turn)
            && !item.is_some_and(|id| conflicts(value, "itemId", id))
            && [("thread", thread), ("turn", turn)]
                .into_iter()
                .all(|(key, expected)| {
                    value.get(key).is_none_or(|hint| {
                        hint.get("id").and_then(Value::as_str) == Some(expected)
                            && self.content_owner(hint, thread, turn, request, item)
                    })
                })
    }

    pub(super) fn decode_content(
        &self,
        request: &str,
        grant: &Permit,
        turn: &str,
        frame: &Value,
        result: &Value,
        rows: &[Value],
    ) -> Option<Content> {
        let belongs = |value: &Value, item: Option<&str>| {
            self.content_owner(value, &grant.thread, turn, request, item)
        };
        if !belongs(frame, None) || !belongs(result, None) {
            return None;
        }
        let mut truncated = truncation(result)?;
        let mut seen = BTreeSet::new();
        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            let item = row.get("item")?;
            let id = identifier(item.get("id")?)?;
            if row.get("turnId")?.as_str()? != turn
                || !belongs(row, Some(id))
                || !belongs(item, Some(id))
                || !seen.insert(id)
            {
                return None;
            }
            truncated |= truncation(row)? | truncation(item)?;
            let (role, mut text) = match item.get("type")?.as_str()? {
                "agentMessage" => ("assistant", item.get("text")?.as_str()?.to_owned()),
                "userMessage" => (
                    "user",
                    user_text(item, |part| belongs(part, Some(id)), &mut truncated)?,
                ),
                _ => return None,
            };
            if text.len() > MAX_TEXT_BYTES {
                text.truncate(text.floor_char_boundary(MAX_TEXT_BYTES));
                truncated = true;
            }
            messages.push(Message {
                id: id.to_owned(),
                role,
                text,
            });
        }
        Some(Content {
            request: request.to_owned(),
            turn: turn.to_owned(),
            truncated,
            messages: Arc::new(Mutex::new(Some(messages))),
        })
    }
}

fn truncation(value: &Value) -> Option<bool> {
    value.get("truncated").map_or(Some(false), Value::as_bool)
}

fn user_text(
    item: &Value,
    belongs: impl Fn(&Value) -> bool,
    truncated: &mut bool,
) -> Option<String> {
    let Value::Arr(parts) = item.get("content")? else {
        return None;
    };
    if parts.is_empty() {
        return None;
    }
    let mut text = String::new();
    for part in parts {
        if !belongs(part) || part.get("type")?.as_str()? != "text" {
            return None;
        }
        *truncated |= truncation(part)?;
        text.push_str(part.get("text")?.as_str()?);
    }
    Some(text)
}
