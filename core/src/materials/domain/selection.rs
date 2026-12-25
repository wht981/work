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

/// 校验选区端点：0..=UTF-16 长度、不切开代理对。
fn valid_offset(text: &str, offset: i64) -> bool {
    if offset < 0 {
        return false;
    }
    let offset = offset as usize;
    let mut n = 0usize;
    for ch in text.chars() {
        if n == offset {
            return true;
        }
        n += ch.len_utf16();
        if n > offset {
            return false;
        }
    }
    n == offset
}

/// 按 UTF-16 半开区间 [start, end) 截取。端点必须先经 valid_offset 校验。
pub(super) fn slice_utf16(text: &str, start: i64, end: i64) -> Option<String> {
    if start < 0 || end < start {
        return None;
    }
    let (start, end) = (start as usize, end as usize);
    if !valid_offset(text, start as i64) || !valid_offset(text, end as i64) {
        return None;
    }
    let mut out = String::new();
    let mut n = 0usize;
    for ch in text.chars() {
        if n >= end {
            break;
        }
        if n >= start {
            out.push(ch);
        }
        n += ch.len_utf16();
    }
    Some(out)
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
                if utf16_len(content) == 0 {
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
            if !valid_offset(content, a) || !valid_offset(content, b) {
                return Err(Failure::Range("偏移越界或切开代理对".into()));
            }
            if a == b {
                return Err(Failure::Range("空选区".into()));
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
