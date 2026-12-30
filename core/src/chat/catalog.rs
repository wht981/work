//! Chat 只缓存已选择模型的身份和目录。Harness 判定实际能力，Dispatch 核销许可。
use super::{persist_err, ChatAuth, ChatResult, FrozenSend, RouteSnapshot};
use handoff::api::{chat::ChatTarget, code};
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

/// 本地选择与原尝试共用的不可变引用，不复制配置内容或许可。
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotPin {
    target_id: String,
    bot_id: String,
    bot_config_version: i64,
}

impl BotPin {
    pub fn from_target(target: &ChatTarget) -> ChatResult<Option<Self>> {
        match (&target.bot_id, target.bot_config_version) {
            (None, None) => Ok(None),
            (Some(id), Some(version)) if !id.trim().is_empty() && version > 0 => Ok(Some(Self {
                target_id: target.id.clone(),
                bot_id: id.clone(),
                bot_config_version: version,
            })),
            _ => Err(super::err(
                code::TARGET_MISMATCH,
                "Bot 版本不可用，请重新选择。",
                None,
                &["重新选择"],
            )),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Models {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<BotPin>,
    // 进入或退出 Bot 的目标都不继承前一环境的线程或引用。
    #[serde(default)]
    pub local_history: bool,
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

    // 旧版可能从未收到目录。清除时按已选目标在新序号只记限制，
    // 不依赖旧环境在线，也不为这个无目标的序号生成可用目录或身份。
    pub fn record_bot_exit(db: &Connection, old: &ChatTarget, selection: i64) -> ChatResult<()> {
        db.execute(
            "INSERT INTO chat_catalog VALUES(?,?,?,0,0,0,0,?)",
            params![
                old.chat_id,
                selection,
                old.route_id,
                r#"{"local_history":true}"#
            ],
        )
        .map_err(persist_err)?;
        Ok(())
    }

    pub fn keeps_history_local(db: &Connection, chat: &str) -> ChatResult<bool> {
        // 清除记录与完整目录共用这个标记。重复清除不覆盖前一条限制。
        let marked = db
            .query_row(
                "SELECT COALESCE(json_extract(model_ids,'$.local_history'),0)
                 FROM chat_catalog WHERE chat_id=? ORDER BY selection DESC LIMIT 1",
                [chat],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .map_err(persist_err)?;
        Ok(marked.unwrap_or(false) || has_bot_history(db, chat)?)
    }

    pub fn available(&self) -> bool {
        self.ids.contains(&self.identity.model)
    }

    pub fn pin_switch(
        db: &Connection,
        route: &RouteSnapshot,
        selection: i64,
        identity: Identity,
        bot: Option<BotPin>,
        local_history: bool,
    ) -> ChatResult<()> {
        let sequence = db
            .query_row(
                "SELECT COALESCE(MAX(sequence),0) FROM chat_messages WHERE chat_id=?",
                [&route.chat_id],
                |r| r.get(0),
            )
            .map_err(persist_err)?;
        let models = Self {
            local_history,
            bot,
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

// 旧版清空或切回普通目标时没有留下目录标记。候选也可能只是预览，
// 必须有同一对话的实际消息关联或成功选用回执。只查引用，不读取正文。
fn has_bot_history(db: &Connection, chat: &str) -> ChatResult<bool> {
    db.query_row(
        "WITH bots AS (SELECT id FROM chat_targets WHERE chat_id=?1 AND bot_id IS NOT NULL)
         SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM bots) THEN 0 ELSE EXISTS (
             SELECT 1 FROM chat_messages
              WHERE chat_id=?1 AND target_id IN bots
             UNION ALL
             SELECT 1 FROM chat_requests
              WHERE action='SelectChatTarget' AND json_extract(result,'$.chat.id')=?1
                AND json_extract(result,'$.chat.targetId') IN bots
             UNION ALL
             SELECT 1 FROM chat_requests
              WHERE action='SaveMessage' AND json_extract(result,'$.message.chatId')=?1
                AND json_extract(result,'$.message.targetId') IN bots
         ) END",
        [chat],
        |row| row.get(0),
    )
    .map_err(persist_err)
}

// 旧普通目录没有切换时的消息序号。目标可以重选，消息也可以纠正归属，
// 只有唯一的原始保存回执和当前选择回执能证明原话属于本次选择。
fn saved_after_selection(db: &Connection, send: &FrozenSend, sequence: i64) -> ChatResult<bool> {
    db.query_row(
        "WITH chosen AS (
             SELECT result FROM chat_requests WHERE action='SelectChatTarget'
               AND json_extract(result,'$.chat.id')=?1 AND json_extract(result,'$.selection')=?2
         ), saved AS (
             SELECT result FROM chat_requests WHERE action='SaveMessage'
               AND json_extract(result,'$.message.id')=?3
         )
         SELECT EXISTS (
             SELECT 1 FROM chat_chats h, chosen c, saved s
             WHERE h.id=?1 AND (SELECT COUNT(*) FROM chosen)=1 AND (SELECT COUNT(*) FROM saved)=1
               AND json_type(c.result,'$.selection')='integer'
               AND json_extract(c.result,'$.chat.targetId')=h.target_id
               AND json_type(c.result,'$.chat.targetRevision')='integer'
               AND json_type(c.result,'$.chat.revision')='integer'
               AND json_extract(c.result,'$.chat.targetRevision')=h.target_revision
               AND json_extract(c.result,'$.chat.revision')=h.target_revision
               AND json_extract(s.result,'$.message.chatId')=h.id
               AND json_extract(s.result,'$.message.targetId')=h.target_id
               AND json_extract(s.result,'$.message.routeId')=?4
               AND json_type(s.result,'$.message.sequence')='integer'
               AND json_extract(s.result,'$.message.sequence')=?5
               AND json_extract(s.result,'$.message.source')='user'
               AND json_type(s.result,'$.chat_revision')='integer'
               AND json_extract(s.result,'$.chat_revision') BETWEEN h.target_revision+1 AND h.revision
         )",
        params![send.chat_id, send.selection, send.message_id, send.route_id, sequence],
        |row| row.get(0),
    )
    .map_err(persist_err)
}

pub(super) fn permits(
    db: &Connection,
    auth: &ChatAuth,
    send: &FrozenSend,
    bot: Option<&BotPin>,
    now: i64,
) -> ChatResult<bool> {
    let row: Option<(String, i64, String, bool)> = db
        .query_row(
            "SELECT c.model_ids,m.sequence,m.source,m.route_id IS c.route_id FROM chat_catalog c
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
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(persist_err)?;
    let Some((json, sequence, source, original_route)) = row else {
        return Ok(false);
    };
    // 旧版模型名数组没有身份依据，重选或刷新后再发。
    let Ok(models) = serde_json::from_str::<Models>(&json) else {
        return Ok(false);
    };
    // 当前选择已绑定的不可变候选若变了，刷新目录也不能覆盖该冲突。
    if models.bot.is_some() && models.bot.as_ref() != bot {
        return Err(persist_err("目标和所选 Bot 版本的记录冲突，请重新选择"));
    }
    // 升级时可能已选普通目标，直接发送不会再经过选择入口。
    let carries_history =
        source != "user" || send.thread != send.route_id || !send.reference_ids.is_empty();
    let needs_evidence = models.after_sequence.is_none() || !original_route || carries_history;
    if models.local_history
        || bot.is_some()
        || (needs_evidence && has_bot_history(db, &send.chat_id)?)
    {
        if !original_route
            || (models.after_sequence.is_none() && !saved_after_selection(db, send, sequence)?)
        {
            return Ok(false);
        }
        if carries_history {
            return Err(super::err(
                code::NOT_PERMITTED,
                "切换 Bot 不授权交接历史、引用或原生线程。",
                Some("SendMessage".into()),
                &["仅发送新原话", "另行确认交接范围"],
            ));
        }
    }
    Ok(models.bot.as_ref() == bot
        && models.available()
        && models.identity.matches(send)
        && principal_matches(auth, &send.account_id, &send.profile_id)
        && models.after_sequence.is_none_or(|last| sequence > last))
}
