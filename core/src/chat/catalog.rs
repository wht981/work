//! Chat 只缓存已选择模型的身份和目录。Harness 判定实际能力，Dispatch 核销许可。
use super::{persist_err, ChatAuth, ChatResult, FrozenSend, RouteSnapshot};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Identity {
    harness: String,
    source: String,
    account: String,
    profile: String,
    model: String,
}

impl Identity {
    pub fn for_route(route: &RouteSnapshot, auth: &ChatAuth) -> Option<Self> {
        let model = route.model_id.as_ref()?;
        if [
            &route.harness_id,
            &route.source_id,
            &route.account_id,
            &route.profile_id,
            model,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || !principal_matches(auth, &route.account_id, &route.profile_id)
        {
            return None;
        }
        Some(Self {
            harness: route.harness_id.clone(),
            source: route.source_id.clone(),
            account: route.account_id.clone(),
            profile: route.profile_id.clone(),
            model: model.clone(),
        })
    }

    pub fn same_environment(&self, other: &Self) -> bool {
        self.harness == other.harness
            && self.source == other.source
            && self.account == other.account
            && self.profile == other.profile
    }

    fn matches(&self, send: &FrozenSend) -> bool {
        self.harness == send.harness_id
            && self.source == send.source_id
            && self.account == send.account_id
            && self.profile == send.profile_id
            && Some(&self.model) == send.model_id.as_ref()
    }
}

// 旧的独立端口未提供主体档案，仍须逐字段匹配已绑定的路由身份。
fn principal_matches(auth: &ChatAuth, account: &str, profile: &str) -> bool {
    (auth.account_id.is_empty() && auth.profile_id.is_empty())
        || (auth.account_id == account && auth.profile_id == profile)
}

#[derive(Serialize, Deserialize)]
pub(super) struct Models {
    pub identity: Identity,
    pub ids: Vec<String>,
    // 切换只授权后续新消息成为候选，即使旧 A 与新 A 复用了目标引用。
    pub after_sequence: Option<i64>,
}

impl Models {
    pub fn load(db: &Connection, chat: &str, selection: i64) -> ChatResult<Option<Self>> {
        let json: Option<String> = db
            .query_row(
                "SELECT model_ids FROM chat_catalog WHERE chat_id=? AND selection=?",
                params![chat, selection],
                |r| r.get(0),
            )
            .optional()
            .map_err(persist_err)?;
        // 旧版仅缓存模型名，待新目录补全身份。
        json.filter(|s| !s.trim_start().starts_with('['))
            .map(|s| serde_json::from_str(&s).map_err(persist_err))
            .transpose()
    }

    pub fn available(&self) -> bool {
        self.ids.contains(&self.identity.model)
    }

    pub fn pin_switch(
        db: &Connection,
        route: &RouteSnapshot,
        selection: i64,
        identity: Identity,
    ) -> ChatResult<()> {
        let sequence = db
            .query_row(
                "SELECT COALESCE(MAX(sequence),0) FROM chat_messages WHERE chat_id=?",
                [&route.chat_id],
                |r| r.get(0),
            )
            .map_err(persist_err)?;
        let models = Self {
            identity,
            ids: vec![],
            after_sequence: Some(sequence),
        };
        db.execute(
            "INSERT INTO chat_catalog VALUES(?,?,?,?,0,0,0,?)",
            params![
                route.chat_id,
                selection,
                route.route_id,
                route.generation,
                serde_json::to_string(&models).map_err(persist_err)?
            ],
        )
        .map_err(persist_err)?;
        Ok(())
    }
}

pub(super) fn permits(
    db: &Connection,
    auth: &ChatAuth,
    send: &FrozenSend,
    now: i64,
) -> ChatResult<bool> {
    let row: Option<(String, i64)> = db
        .query_row(
            "SELECT c.model_ids,m.sequence FROM chat_catalog c
         JOIN chat_chats h ON h.id=c.chat_id
         JOIN chat_messages m ON m.chat_id=h.id AND m.target_id=h.target_id
         WHERE c.chat_id=? AND c.selection=? AND c.route_id=? AND c.generation=?
           AND c.complete=1 AND c.expires_at>? AND m.id=? AND m.revision=?",
            params![
                send.chat_id,
                send.selection,
                send.route_id,
                send.generation,
                now,
                send.message_id,
                send.message_revision
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(persist_err)?;
    let Some((json, sequence)) = row else {
        return Ok(false);
    };
    // 旧版模型名数组没有身份依据，重选或刷新后再发。
    let Ok(models) = serde_json::from_str::<Models>(&json) else {
        return Ok(false);
    };
    Ok(models.available()
        && models.identity.matches(send)
        && principal_matches(auth, &send.account_id, &send.profile_id)
        && models.after_sequence.is_none_or(|last| sequence > last))
}
