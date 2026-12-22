//! Authoritative wire records and commands for the embedded desktop.
//! Only records listed here are exposed to the renderer.
use super::*;
use serde_json::{json, Value};

pub const PROTOCOL: u32 = 1;
type Protocol = u32;

// Preserve the v1 error strings on the wire. These variants are also serialized
// into the public descriptor, so the host and generated clients share codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum IpcError {
    #[serde(rename = "sender")]
    Sender,
    #[serde(rename = "invalid")]
    Invalid,
    #[serde(rename = "locked")]
    Locked,
    #[serde(rename = "unavailable")]
    Unavailable,
    #[serde(rename = "stale selection")]
    StaleSelection,
    #[serde(rename = "conflict or invalid change")]
    InvalidChange,
    #[serde(rename = "hide")]
    Hide,
}

macro_rules! desktop_records {
    ($( $name:ident { $($key:ident : $ty:ty),* $(,)? } => $doc:literal; )*) => {
        $(record!($name { $($key: $ty),* });)*
        fn records() -> Value {
            json!({ $(stringify!($name): {
                "description": $doc,
                "fields": { $(stringify!($key): stringify!($ty).replace(' ', "")),* }
            }),* })
        }
    };
}

desktop_records! {
    NoArgs {} => "无参数。";
    Anchor { start: u32, end: u32, direction: String, scroll: u32 } =>
        "起止为非递减 UTF-16 偏移，不能切开代理对。方向为 forward、backward 或 none，滚动为 0 到 1000000 的整数像素。";
    Scene { material: String, version: String, paper: Anchor, draft: String, note: Anchor, focus: String } =>
        "paper:scale 第 1 版。草稿用 LF 换行，最多 8192 个 UTF-16 码元。焦点为 paper 或 draft。";
    Report { source: String, account: String, event: String, target: String, version: String,
        time: String, title: String, evidence: String, attempt: Option<String> } =>
        "手选报告由核心提供。按来源、身份和事件去重，不能用迟到的旧版证明当前版本通过。";
    Decision { target: String, version: String, event: String, action: String, reason: String } =>
        "决定绑定所选任务、版本和事件。defer 暂缓，return 退回，resume 仅恢复已暂缓项且意见须为空。意见上限 500 个 UTF-16 码元。仅可提交核心在 review 中允许的动作，已退回不可重复处理。";
    ReviewItem { event: String, target: String, version: String, current_version: String,
        stale: bool, decision: Option<Decision>, pending: bool,
        can_defer: bool, can_resume: bool, can_return: bool } =>
        "单份建议的身份、现行版本、有效决定、待验收状态和允许的动作。过时或已退回时禁止处理。";
    Review { first: ReviewItem, second: ReviewItem, pending: bool, queue_pending: bool, all_returned: bool, history: Option<Report> } =>
        "两份建议按目录顺序独立恢复。pending 表示仍有建议待验收。queue_pending 表示当前交付入口应列入验收队列。history 仅为所选对象实际导入的历史证据，缺失时为 null。";
    Snapshot { revision: i64, scene: Scene, report: Report, current_version: String, decision: Option<Decision>, review: Review } =>
        "current_version 是目标现行版本。与 report.version 不同时报告仅供查阅，decision 为 null，仍可保存现场。恢复处理后有效决定也为 null。";
    Change { expected: i64, scene: Scene, decision: Option<Decision> } =>
        "expected 为上次成功的修订号。decision 为 null 或省略时只保存现场。";
    Selection { expected: i64, event: String } =>
        "只可选 design-c（WK-42）或 ime-c（WK-43）。test-b 只属历史版本。";
    SaveArgs { change: Change } => "完整写入请求。页面没有授予执行许可的字段。";
    FinishArgs { quit: bool } => "false 隐藏，true 完全退出。";
}

// Preserve the flat read response while sharing Snapshot's actual fields.
macro_rules! extend_record {
    ($name:ident($field:ident: $base:ident) { $($key:ident: $ty:ty),* } => $doc:literal) => {
        #[derive(Serialize)]
        pub struct $name {
            #[serde(flatten)]
            pub $field: $base,
            $(pub $key: $ty),*
        }
        pub fn descriptor() -> Value {
            let mut types = records();
            let mut fields = types[stringify!($base)]["fields"].clone();
            $(fields[stringify!($key)] = json!(stringify!($ty).replace(' ', ""));)*
            types[stringify!($name)] = json!({"fields": fields, "description": $doc});
            json!({"protocol": PROTOCOL, "types": types, "commands": desktop_commands!(describe)})
        }
    }
}

// Both the descriptor and the Tauri handler set expand this list. The private
// test probe is intentionally not part of the renderer protocol.
#[macro_export]
macro_rules! desktop_commands {
    ($emit:ident) => {
        $emit! {
            read(NoArgs) -> Reading, "打开时先读。协议不支持时禁止写入。", [Unavailable, Locked];
            select_report(Selection) -> Snapshot, "在受信目录换选报告。修订加一，返回该报告的有效决定。", [StaleSelection, Locked];
            save(SaveArgs) -> i64, "现场与可选决定同一事务写入。成功返回加一后的修订号，冲突整笔拒绝。", [InvalidChange, Locked];
            finish(FinishArgs) -> (), "先完成输入并等保存队列清空。保存失败时保留窗口。", [Hide];
        }
    };
}

macro_rules! describe {
    ($( $cmd:ident($input:ident) -> $output:ty, $doc:literal, [$($error:ident),*]; )*) => {
        json!({ $(stringify!($cmd): {
            "input": stringify!($input), "output": stringify!($output),
            "description": $doc, "errors": [IpcError::Sender, IpcError::Invalid, $(IpcError::$error),*]
        }),* })
    }
}
extend_record!(Reading(snapshot: Snapshot) { protocol: Protocol, paper: String } =>
    "首次读取时附加协议版本及论文原文。");
