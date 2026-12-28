use super::{db_err, DResult, EventsDomain, Failure, Reader, RowFact};
use handoff::api::events::{ViewQuery, ViewRow};
use rusqlite::Connection;

fn row_matches_mode(row: &RowFact, query: &ViewQuery) -> bool {
    if !row.modes.is_empty() && !row.modes.iter().any(|m| m == &query.mode) {
        return false;
    }
    match query.mode.as_str() {
        "search" => query
            .term
            .as_deref()
            .map(|term| row.summary_visible && row.summary.contains(term))
            .unwrap_or(false),
        "today" => {
            // 按查询日期与端口预计算的本地日界匹配；modes 含 today 不能
            // 绕过日期条件。
            row.due_day.is_some() && row.due_day.as_deref() == query.day.as_deref()
        }
        "links" => row.modes.iter().any(|m| m == "links") || row.source_kind == "TaskLink",
        "unresolved" => row.modes.iter().any(|m| m == "unresolved") || row.source_kind == "Run",
        "progress" => row.modes.iter().any(|m| m == "progress") || row.source_kind == "Task",
        "members" => row.modes.iter().any(|m| m == "members") || row.source_kind == "Membership",
        _ => false,
    }
}

pub(super) fn public_row(row: &RowFact) -> ViewRow {
    ViewRow {
        id: row.row_id.clone(),
        source_kind: row.source_kind.clone(),
        source_id: row.source_id.clone(),
        revision: row.revision,
        updated_at: row.updated_at.clone().unwrap_or_default(),
        summary: if row.summary_visible {
            row.summary.clone()
        } else {
            String::new()
        },
        provenance: row.provenance.clone(),
        gaps: row.gaps.clone(),
        allowed: row.allowed.clone(),
        version: row.version.clone(),
        source_revision: row.source_revision,
    }
}

impl EventsDomain<'_> {
    pub(crate) fn view_visible(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
    ) -> bool {
        if row.deleted {
            return false;
        }
        self.view_visible_with(reader, archive, query, row, false)
    }

    pub(super) fn view_visible_for_removal_old(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
    ) -> bool {
        if row.deleted {
            return false;
        }
        self.view_visible_with(reader, archive, query, row, true)
    }

    fn view_visible_with(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
        removal_old: bool,
    ) -> bool {
        if !row.audience.iter().any(|entry| entry == &query.entry) {
            return false;
        }
        // anchor_id 与 scope_id 必须显式匹配查询条件：None 绝不作为任意 anchor/scope 通配。
        if row.anchor_id.as_deref() != Some(query.anchor_id.as_str())
            || row.scope_id.as_deref() != Some(query.scope_id.as_str())
        {
            return false;
        }
        // 权限过滤先于搜索/匹配/计数，隐藏对象不泄露存在性。
        let permitted = if removal_old {
            self.access.row_permitted_for_removal(reader, archive, row)
        } else {
            self.access.row_permitted(reader, archive, row)
        };
        if !permitted {
            return false;
        }
        row_matches_mode(row, query)
    }

    pub(super) fn collect_visible_facts(
        &self,
        conn: &Connection,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        rebuilt: bool,
    ) -> DResult<Vec<RowFact>> {
        let texts: Vec<String> = if rebuilt {
            let mut stmt = conn
                .prepare(
                    "SELECT fact FROM events_query_snapshots
                     WHERE archive=?1 AND query_id=?2",
                )
                .map_err(db_err)?;
            let iter = stmt
                .query_map(rusqlite::params![archive, query.id], |r| r.get(0))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(db_err)?);
            }
            out
        } else {
            let mut stmt = conn
                .prepare("SELECT fact FROM events_projection WHERE archive=?1")
                .map_err(db_err)?;
            let iter = stmt.query_map([archive], |r| r.get(0)).map_err(db_err)?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(db_err)?);
            }
            out
        };
        let mut facts: Vec<RowFact> = Vec::new();
        for text in texts {
            let fact: RowFact = serde_json::from_str(&text)
                .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}")))?;
            if self.view_visible(reader, archive, query, &fact) {
                facts.push(fact);
            }
        }
        facts.sort_by(|a, b| {
            // 普通对话消息以 Chat 的持久序号排序，同秒和两位数 ID 也不乱序。
            if query.entry == "Chat" && query.mode == "progress" {
                let order = a.message_sequence().cmp(&b.message_sequence());
                if !order.is_eq() {
                    return order;
                }
            }
            b.updated_at
                .as_deref()
                .unwrap_or("")
                .cmp(a.updated_at.as_deref().unwrap_or(""))
                .then_with(|| a.row_id.cmp(&b.row_id))
        });
        // 通用摄入仍按通知到达次序入账。仅在本次已获准的对话快照标出断点，
        // 不能修改共享行，否则补齐后同修订会被误判为冲突。
        if query.entry == "Chat" && query.mode == "progress" {
            let mut expected = 1;
            for fact in &mut facts {
                if let Some(sequence) = fact.message_sequence() {
                    if sequence > expected {
                        fact.gaps.push(format!("消息缺口：{expected}"));
                    }
                    expected = sequence.saturating_add(1);
                }
            }
        }
        Ok(facts)
    }
}
