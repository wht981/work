# 桌面交接 IPC v1

由 [Rust 契约](src/desktop.rs) 自动生成。修改源定义后运行 `npm run web`。请勿手改本文件。

只有内置主页面可以调用。参数列是交给 Tauri invoke 的整个对象，返回列是 Promise 的成功值。错误列列出该命令可返回的业务错误码，传输异常另行处理。隐藏测试探针不属于产品协议。

## 命令

| 命令 | 参数 | 返回 | 行为 | 错误码 |
| --- | --- | --- | --- | --- |
| `finish` | `FinishArgs` | `void` | 先完成输入并等保存队列清空。保存失败时保留窗口。 | `sender`、`invalid`、`hide` |
| `read` | `undefined` | `Reading` | 打开时先读。协议不支持时禁止写入。 | `sender`、`invalid`、`unavailable`、`locked` |
| `save` | `SaveArgs` | `number` | 现场与可选决定同一事务写入。成功返回加一后的修订号，冲突整笔拒绝。 | `sender`、`invalid`、`conflict or invalid change`、`locked` |
| `select_report` | `Selection` | `Snapshot` | 在受信目录换选报告。修订加一，返回该报告的有效决定。 | `sender`、`invalid`、`stale selection`、`locked` |

## 数据结构

Option 表示可为 null，作为输入字段时还可省略。Protocol 固定为 1。数值须符合对应整数范围，修订号受 JavaScript 安全整数范围约束。

| 类型 | 字段 | 含义与约束 |
| --- | --- | --- |
| `Anchor` | `direction: String`、`end: u32`、`scroll: u32`、`start: u32` | 起止为非递减 UTF-16 偏移，不能切开代理对。方向为 forward、backward 或 none，滚动为 0 到 1000000 的整数像素。 |
| `Change` | `decision: Option<Decision>`、`expected: i64`、`scene: Scene` | expected 为上次成功的修订号。decision 为 null 或省略时只保存现场。 |
| `Decision` | `action: String`、`event: String`、`reason: String`、`target: String`、`version: String` | 决定绑定所选任务、版本和事件。defer 暂缓，return 退回，resume 仅恢复已暂缓项且意见须为空。意见上限 500 个 UTF-16 码元。仅可提交核心在 review 中允许的动作，已退回不可重复处理。 |
| `FinishArgs` | `quit: bool` | false 隐藏，true 完全退出。 |
| `NoArgs` | 无 | 无参数。 |
| `Reading` | `current_version: String`、`decision: Option<Decision>`、`paper: String`、`protocol: Protocol`、`report: Report`、`review: Review`、`revision: i64`、`scene: Scene` | 首次读取时附加协议版本及论文原文。 |
| `Report` | `account: String`、`attempt: Option<String>`、`event: String`、`evidence: String`、`source: String`、`target: String`、`time: String`、`title: String`、`version: String` | 手选报告由核心提供。按来源、身份和事件去重，不能用迟到的旧版证明当前版本通过。 |
| `Review` | `all_returned: bool`、`first: ReviewItem`、`history: Option<Report>`、`pending: bool`、`queue_pending: bool`、`second: ReviewItem` | 两份建议按目录顺序独立恢复。pending 表示仍有建议待验收。queue_pending 表示当前交付入口应列入验收队列。history 仅为所选对象实际导入的历史证据，缺失时为 null。 |
| `ReviewItem` | `can_defer: bool`、`can_resume: bool`、`can_return: bool`、`current_version: String`、`decision: Option<Decision>`、`event: String`、`pending: bool`、`stale: bool`、`target: String`、`version: String` | 单份建议的身份、现行版本、有效决定、待验收状态和允许的动作。过时或已退回时禁止处理。 |
| `SaveArgs` | `change: Change` | 完整写入请求。页面没有授予执行许可的字段。 |
| `Scene` | `draft: String`、`focus: String`、`material: String`、`note: Anchor`、`paper: Anchor`、`version: String` | paper:scale 第 1 版。草稿用 LF 换行，最多 8192 个 UTF-16 码元。焦点为 paper 或 draft。 |
| `Selection` | `event: String`、`expected: i64` | 只可选 design-c（WK-42）或 ime-c（WK-43）。test-b 只属历史版本。 |
| `Snapshot` | `current_version: String`、`decision: Option<Decision>`、`report: Report`、`review: Review`、`revision: i64`、`scene: Scene` | current_version 是目标现行版本。与 report.version 不同时报告仅供查阅，decision 为 null，仍可保存现场。恢复处理后有效决定也为 null。 |

[TypeScript 声明](desktop.d.ts) · [调用示例与失败恢复](GUIDE.md) · [开发职责](../engineering/decisions/README.md)
