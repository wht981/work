//! UTF-16 端点校验、方向规范化与片段读取。
use super::catalog::VersionRow;
use crate::materials::{
    invalid, Failure, PortResult, DIRECTION_BACKWARD, DIRECTION_FORWARD, KIND_BINARY,
};
use handoff::api::files::SelectReference;

/// UTF-16 码元长度（与桌面 v1 Anchor 及 chat 域一致）。
pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 将码元偏移换成 UTF-8 边界。落在代理对中间或超出正文时拒绝。
fn byte_offset(text: &str, units: i64) -> Option<usize> {
    let mut remaining = usize::try_from(units).ok()?;
    for (index, ch) in text.char_indices() {
        if remaining == 0 {
            return Some(index);
        }
        remaining = remaining.checked_sub(ch.len_utf16())?;
    }
    (remaining == 0).then_some(text.len())
}

/// 持久化范围必须已经规范化。仅选择入口接受反向端点。
fn selected_text(text: &str, start: i64, end: i64) -> Option<&str> {
    if start < 0 || end <= start {
        return None;
    }
    let suffix = &text[byte_offset(text, start)?..];
    Some(&suffix[..byte_offset(suffix, end - start)?])
}

pub(super) fn slice_utf16(text: &str, start: i64, end: i64) -> Option<String> {
    selected_text(text, start, end).map(str::to_owned)
}

pub(super) struct Selection {
    pub(super) start: Option<i64>,
    pub(super) end: Option<i64>,
    pub(super) direction: String,
}

pub(super) fn normalize_selection(
    req: &SelectReference,
    row: &VersionRow,
) -> PortResult<Selection> {
    let (start, end, direction) = match (req.start, req.end) {
        (None, None) => {
            if row.kind == KIND_BINARY {
                (None, None, DIRECTION_FORWARD.to_string())
            } else {
                let content = row
                    .content
                    .as_deref()
                    .ok_or_else(|| Failure::Missing("内容未留存，无法确定整件范围".into()))?;
                if content.is_empty() {
                    return Err(Failure::Range("空内容不能作为非空选段".into()));
                }
                (None, None, DIRECTION_FORWARD.to_string())
            }
        }
        (Some(a), Some(b)) => {
            if row.kind == KIND_BINARY {
                return Err(Failure::Range("二进制不接受文本偏移".into()));
            }
            let content = row
                .content
                .as_deref()
                .ok_or_else(|| Failure::Missing("内容未留存".into()))?;
            if selected_text(content, a.min(b), a.max(b)).is_none() {
                return Err(Failure::Range("选区为空、越界或切开代理对".into()));
            }
            if a < b {
                (Some(a), Some(b), DIRECTION_FORWARD.to_string())
            } else {
                (Some(b), Some(a), DIRECTION_BACKWARD.to_string())
            }
        }
        _ => return invalid("start 与 end 必须同有同无"),
    };

    Ok(Selection {
        start,
        end,
        direction,
    })
}
