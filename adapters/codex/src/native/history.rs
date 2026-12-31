//! Synthetic App Server subset. Reference pages never contain item data.
//! Page cursors belong to the exact grant and channel that returned them.
mod content;
use super::{inbound::conflicts, mismatch, NativeSession, Pending};
use crate::{Notice, Permit, Scope, SessionError, Value};
use content::Content;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::sync::Arc;

const LIST: &str = "thread/turns/list";
const LIMIT: usize = 32;

// Distinct injected channels may reuse every numeric identifier, including
// their lease and connection epoch. Neither can inherit the other's pages.
#[derive(Clone, Default)]
pub(super) struct Origin(Arc<()>);

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

// Cursor history is scoped to one explicit traversal. The server must
// not send us back to any earlier page, even after intervening pages.
#[derive(Default)]
pub(super) struct Selection {
    request: String,
    cursors: BTreeSet<String>,
}

impl Selection {
    fn accepts(&mut self, id: &str, next: Option<&str>) -> bool {
        if self.request != id {
            return false;
        }
        match next {
            Some(token) => self.cursors.insert(token.to_owned()),
            None => {
                self.cursors.clear();
                true
            }
        }
    }
}

// None in Pending::Page is always the first reference page.
pub(super) enum Query {
    References(String),
    Items {
        turn: String,
        cursor: Option<String>,
    },
}

#[derive(Clone, PartialEq)]
enum Rows {
    References(Vec<String>),
    Items(Content),
}

#[derive(Clone, PartialEq)]
pub struct HistoryPage {
    origin: Origin,
    grant: Permit,
    rows: Rows,
    next: Option<String>,
}

impl std::fmt::Debug for HistoryPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryPage").finish_non_exhaustive()
    }
}

fn identifier(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty() && s.len() <= 1024 && s.trim() == *s && !s.chars().any(char::is_control)
    })
}

impl<S: Read + Write> NativeSession<S> {
    fn check_history(
        &self,
        permit: &Permit,
        page: Option<&HistoryPage>,
        method: &'static str,
    ) -> Result<(), SessionError> {
        if permit.scope != Scope::ReadHistory {
            return Err(SessionError::WrongScope);
        }
        self.authorize(permit, method, self.allowed.read)?;
        if let Some(page) = page {
            if page.origin != self.history_origin || page.grant != *permit {
                return Err(mismatch());
            }
            if let Rows::Items(content) = &page.rows {
                if self.content_requests.get(&permit.id).map(|s| &s.request)
                    != Some(&content.request)
                {
                    return Err(mismatch());
                }
            }
        }
        Ok(())
    }

    /// Request exactly one bounded page. The trusted simulated read ceiling
    /// covers the same itemsView=notLoaded operation used by reconciliation.
    /// A failed or unsupported read never falls back to resume or execution.
    pub fn read_history_page(
        &mut self,
        permit: &Permit,
        previous: Option<&HistoryPage>,
    ) -> Result<String, SessionError> {
        self.check_history(permit, previous, LIST)?;
        let mut params = vec![
            ("threadId", permit.thread.clone().into()),
            ("itemsView", "notLoaded".into()),
            ("limit", (LIMIT as i64).into()),
        ];
        let cursor = match previous {
            None => None,
            Some(page) => {
                if !matches!(page.rows, Rows::References(_)) {
                    return Err(mismatch());
                }
                let next = page.next.as_ref().ok_or_else(mismatch)?;
                params.push(("cursor", next.clone().into()));
                Some(Box::new(Query::References(next.clone())))
            }
        };
        self.request(
            LIST,
            Value::from(params),
            Pending::Page(permit.clone(), cursor),
        )
    }

    /// The host supplies its *current* selection's read grant on every view.
    pub fn history_refs<'a>(
        &'a self,
        permit: &Permit,
        page: &'a HistoryPage,
    ) -> Result<&'a [String], SessionError> {
        self.check_history(permit, Some(page), LIST)?;
        match &page.rows {
            Rows::References(turns) => Ok(turns),
            Rows::Items(_) => Err(mismatch()),
        }
    }

    /// Even a continuation hint belongs to the reader of the original page.
    pub fn history_has_more(
        &self,
        permit: &Permit,
        page: &HistoryPage,
    ) -> Result<bool, SessionError> {
        self.check_history(permit, Some(page), LIST)?;
        Ok(page.next.is_some())
    }

    pub(super) fn page_result(
        &mut self,
        id: String,
        grant: Permit,
        query: Option<&Query>,
        frame: &Value,
        result: &Value,
    ) -> Option<Notice> {
        self.check_history(&grant, None, LIST).ok()?;
        let belongs = |value: &Value| self.history_owner(value, &grant.thread, &id);
        // Require an explicit page owner even for empty pages. Request ids
        // alone cannot establish the thread represented by the returned data.
        if !belongs(frame) || !belongs(result) || result.get("threadId")?.as_str()? != grant.thread
        {
            return None;
        }
        let cursor = match query {
            None => None,
            Some(Query::References(token)) => Some(token.as_str()),
            Some(Query::Items { cursor, .. }) => cursor.as_deref(),
        };
        if let Some(echo) = result.get("cursor") {
            if echo != &cursor.map_or(Value::Null, Value::from) {
                return None;
            }
        }
        let Value::Arr(rows) = result.get("data")? else {
            return None;
        };
        if rows.len() > LIMIT {
            return None;
        }
        let next = match result.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let token = identifier(value)?;
                if Some(token) == cursor {
                    return None;
                }
                Some(token.to_owned())
            }
        };
        let rows = if let Some(Query::Items { turn, .. }) = query {
            let selection = self.content_requests.get_mut(&grant.id)?;
            if !selection.accepts(&id, next.as_deref()) {
                return None;
            }
            Rows::Items(self.decode_content(&id, &grant, turn, frame, result, rows)?)
        } else {
            Rows::References(reference_ids(rows, belongs)?)
        };
        Some(Notice::HistoryPage {
            id,
            page: Box::new(HistoryPage {
                origin: self.history_origin.clone(),
                grant,
                rows,
                next,
            }),
        })
    }
}

fn reference_ids(rows: &[Value], belongs: impl Fn(&Value) -> bool) -> Option<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut turns = Vec::with_capacity(rows.len());
    for row in rows {
        let turn = identifier(row.get("id")?)?;
        if !belongs(row) || conflicts(row, "turnId", turn) || !seen.insert(turn) {
            return None;
        }
        turns.push(turn.to_owned());
    }
    Some(turns)
}
