//! Synthetic App Server subset. A page contains only references, never items.
//! Page cursors belong to the exact grant and channel that returned them.
use super::{inbound::conflicts, mismatch, NativeSession, Pending};
use crate::{Notice, Permit, Scope, SessionError, Value};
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

#[derive(Clone, PartialEq)]
pub struct HistoryPage {
    origin: Origin,
    grant: Permit,
    turns: Vec<String>,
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
    ) -> Result<(), SessionError> {
        if permit.scope != Scope::ReadHistory {
            return Err(SessionError::WrongScope);
        }
        self.authorize(permit, LIST, self.allowed.read)?;
        if page.is_some_and(|p| p.origin != self.history_origin || p.grant != *permit) {
            return Err(mismatch());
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
        self.check_history(permit, previous)?;
        let mut params = vec![
            ("threadId", permit.thread.clone().into()),
            ("itemsView", "notLoaded".into()),
            ("limit", (LIMIT as i64).into()),
        ];
        let cursor = match previous {
            None => None,
            Some(page) => {
                let next = page.next.as_ref().ok_or_else(mismatch)?;
                params.push(("cursor", next.clone().into()));
                Some(next.clone())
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
        self.check_history(permit, Some(page))?;
        Ok(&page.turns)
    }

    /// Even a continuation hint belongs to the reader of the original page.
    pub fn history_has_more(
        &self,
        permit: &Permit,
        page: &HistoryPage,
    ) -> Result<bool, SessionError> {
        self.check_history(permit, Some(page))?;
        Ok(page.next.is_some())
    }

    pub(super) fn page_result(
        &self,
        id: String,
        grant: Permit,
        cursor: Option<&str>,
        frame: &Value,
        result: &Value,
    ) -> Option<Notice> {
        self.check_history(&grant, None).ok()?;
        let belongs = |value| self.history_owner(value, &grant.thread, &id);
        // Require an explicit page owner even for empty pages. Request ids
        // alone cannot establish the thread represented by the returned data.
        if !belongs(frame) || !belongs(result) || result.get("threadId")?.as_str()? != grant.thread
        {
            return None;
        }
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
        let mut seen = BTreeSet::new();
        let mut turns = Vec::with_capacity(rows.len());
        for row in rows {
            let turn = identifier(row.get("id")?)?;
            if !belongs(row) || conflicts(row, "turnId", turn) || !seen.insert(turn) {
                return None;
            }
            turns.push(turn.to_owned());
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
        Some(Notice::HistoryPage {
            id,
            page: Box::new(HistoryPage {
                origin: self.history_origin.clone(),
                grant,
                turns,
                next,
            }),
        })
    }
}
