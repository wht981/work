use super::{SendRequest, ACTION};
use crate::chat::{catalog::BotPin, err, store, ChatResult, FrozenSend, RouteSnapshot};
use handoff::api::code;
use rusqlite::Connection;

/// 只接收一次路由解析，不掌握许可、写权与派发端口。
pub(super) fn resolve(
    db: &Connection,
    req: &SendRequest,
    resolve_route: impl FnOnce(&str) -> Option<RouteSnapshot>,
) -> ChatResult<(FrozenSend, Option<BotPin>)> {
    let chat = store::get_chat(db, &req.chat_id)?
        .ok_or_else(|| crate::chat::actions::missing_target(ACTION, "chatId"))?;
    let message = store::get_message(db, &req.message_id)?
        .ok_or_else(|| crate::chat::actions::missing_target(ACTION, "messageId"))?;
    if message.chat_id != chat.id {
        return Err(err(
            code::TARGET_MISMATCH,
            "消息不属于该对话。",
            Some(ACTION.to_string()),
            &["重读当前目标"],
        ));
    }
    if chat.state != "active" {
        return Err(err(
            code::INVALID,
            "对话已归档，先恢复再发送。",
            Some(ACTION.to_string()),
            &["恢复对话", "保留草稿"],
        ));
    }
    // 原生回复保留历史路由供定位。仅凭它的消息号不能把回复正文发给下一环境。
    if message.source == "native" {
        return Err(err(
            code::NOT_PERMITTED,
            "原生回复不能作为用户原话直接发送。",
            Some(ACTION.to_string()),
            &["另存获准的引用"],
        ));
    }
    // 目标：消息当前 targetId 优先；纠正后新尝试按纠正后的 target 路由，
    // 历史 message.route_id 保留原归属不参与新路由解析。
    let target_id = message.target_id.clone().or(chat.target_id.clone());
    let target = match &target_id {
        Some(id) => Some(
            store::get_target(db, id)?
                .ok_or_else(|| crate::chat::actions::missing_target(ACTION, "targetId"))?,
        ),
        None => None,
    };
    let (route_id, bot) = match (&target, &message.route_id) {
        (Some(target), _) => (target.route_id.clone(), BotPin::from_target(target)?),
        (None, Some(route)) => (route.clone(), None),
        (None, None) => {
            return Err(err(
                code::TARGET_MISSING,
                "缺少必需的目标引用：先明确目标再提交。",
                Some(ACTION.to_string()),
                &["先明确目标再提交", "保留输入"],
            ))
        }
    };
    let selection = store::selection(db, &chat.id)?;
    // 路由必须仍解析到同一 Chat；断线换代后旧目录与旧批准不作依据。
    let Some(route) = resolve_route(&route_id) else {
        return Err(err(
            code::TARGET_MISMATCH,
            "目标路由已失效，请重新选择。",
            Some(ACTION.to_string()),
            &["重读当前目标", "澄清后重选"],
        ));
    };
    if !route.belongs_to(&chat.id, &route_id) {
        return Err(err(
            code::TARGET_MISMATCH,
            "路由归属与该对话不符。",
            Some(ACTION.to_string()),
            &["重读当前目标", "澄清后重选"],
        ));
    }
    // 冻结输入：消息修订、原路由身份、正文、引用、选择序号、代次与线程。
    let frozen = FrozenSend {
        request_id: req.request_id.clone(),
        chat_id: chat.id,
        message_id: message.id,
        message_revision: message.revision,
        text: message.text.unwrap_or_default(),
        reference_ids: message.reference_ids,
        route_id,
        harness_id: route.harness_id,
        source_id: route.source_id,
        account_id: route.account_id,
        profile_id: route.profile_id,
        model_id: route.model_id,
        selection,
        generation: route.generation,
        thread: req.thread.clone(),
    };
    Ok((frozen, bot))
}
