# 普通会话输入框与后端接口

D29 · #9 · 2026-12-23 · [试用](workspace/composer.html) · [组件契约](components/ChatComposer.md) · [对照检查](workspace/check-bridge.cjs)

## 现在什么能用

在输入框下点「对照 Work v1」。本页仍可起草、选择文字、换行和放大。刷新会丢失草稿。普通会话没有接通保存、发送、客户端发现或语音服务。「返回模拟」恢复合成的控件与原选区。两个视图都只在本地运行，对照只覆盖普通会话输入和新建弹窗。页面上已有的列表、历史和任务仍是样例。

## Work 侧证据

核对 #13 的本地开发提交 `aee9452f84f7c0d8e9968096660c258853b4c0bc`，检查时尚未合入 main。以该提交的 `contracts/src/desktop.rs` 为准，比较生成的 `contracts/desktop.d.ts`、`contracts/desktop.schema.json`、`contracts/API.md`、调用侧 `ui/main.ts` 和 `app/src/mac.rs`。仅内置页面可调用桌面命令。测试探针不属于产品协议。

| v1 命令 | 已有语义 | 对普通会话的限制 |
| --- | --- | --- |
| `read` → `Reading` | 恢复阅读现场及本地交接 | 无模型目录或普通会话历史 |
| `select_report(Selection)` → `Snapshot` | 按事件和修订号换选报告 | 不能用来切换 Harness 或原生线程 |
| `save(SaveArgs)` → 修订号 | 同一事务保存现场及可选验收决定，修订冲突会拒绝写入 | 不授予执行权限，不能当作消息发送或普通聊天草稿库 |
| `finish(FinishArgs)` → 空 | 保存队列清空后隐藏或退出窗口 | 不报告执行完成，也不取消模型请求 |

特别容易混淆的是 `Change.scene.draft`。当前 `Scene` 绑定 `paper:scale` 第 1 版，草稿用 LF 换行，上限 8192 个 UTF-16 码元。焦点为 paper 或 draft。两处 Anchor 含选区、方向和滚动位置。聊天可以借鉴这种返回体验，不能把聊天草稿写入阅读现场。

`adapters/codex/src/lib.rs` 的 Wire 将请求放入内存，可模拟丢回执与查询，返回模拟编号。这里的发送测试无法证明桌面已有聊天通路。D29 不调用该适配器，不访问本机客户端。

### 核心层已有的发送判断

`core/src/execution.rs` 中的 `mock_approve` 只接受指定的模拟快照检查。`dispatch` 校验授权、版本和线程写权，`reconcile` 只在结果未知且仍获授权时查回执。两者均未注册成页面命令。以后若开放普通会话，以下反馈要由核心结果驱动，不能根据按钮点击或等待时长推断。

| 当前核心的模拟结果 | 对将来界面的约束 |
| --- | --- |
| Denied、Revoked、Expired | 保留草稿，解释授权状态 |
| Conflict、Stale、Busy | 区分请求冲突、版本过期和线程占用，不私自另开线程 |
| NotSent | 明确未发出，原许可已消耗，不自动重试 |
| Unknown | 可能已经发出，只能在允许时查回执，不能提示直接重发 |
| Accepted(id) | 已受理，等待后续结果。不能显示为已完成 |

另核对 #8 `72d4545` 的 `engineering/p0/C/HANDOFF.md`。该线记录了真实 App Server 配合本地模拟模型的审批与定向中断验证。这份证据限于原生协议，未覆盖本输入框到 Work 核心的调用。本轮未重跑 #8。

## 控件按什么显示

下表是供应方公开文档与[合成样例](workspace/composer-samples.js)的对应关系。供应方提供某个方法，只说明将来可能通过适配器接入。样例使用部分字段，名称和可选组合均为演示，不能当作运行时目录或 Work 协议。

| 来源 | 供应方可查的依据 | 输入框的处理 |
| --- | --- | --- |
| [Codex App Server](https://developers.openai.com/codex/app-server/) | `model/list` 返回分页模型，区分 `model`、`displayName`、`supportedReasoningEfforts[].reasoningEffort` 和 `defaultReasoningEffort`。按目录查 `skills/list`，收到 `skills/changed` 重新读取 | 跳过隐藏模型和停用 Skill。默认值须在有效列表里。仅在有档位时显示 Effort。插件目录不能直接当作可执行按钮 |
| [OpenCode API](https://opencode.ai/docs/build/api) 与[模型变体](https://opencode.ai/docs/models/#variants) | 实验接口有 `GET /api/model`、`/api/command` 和 `/api/skill`。模型配置的 variants 可表达不同预设，具体结构需按版本核对 | ＋ 区分命令和 Skill。单独显示「变体」，不折算成通用推理强度。fast、deep 仅为样例名 |
| [Claude Agent SDK · TypeScript](https://code.claude.com/docs/en/agent-sdk/typescript) | `supportedModels()` 中的 `value`、`displayName`、可选的 `supportsEffort` 和 `supportedEffortLevels`。命令来自 `supportedCommands()` | 明确支持且有选项才显示 Effort。没有指定值时显示「默认」，不替用户选中某一档。运行中切换仍要核对输入模式和实际生效时点 |
| 输入设备与转写 | 三种 Harness 的名称都不能证明桌面有转写服务、设备授权和可用输入 | 模拟听写是独立样例，取消不改文字，确认后插入选区。v1 对照隐藏麦克风。没有真实采集或转写 |

## 接通前应验证的行为

1. **打开和切换**　由受信宿主确认当前对话、项目目录、连接和可用模型。界面显示名称，实际选择绑定稳定标识。切换后丢弃迟到的旧目录，重新验证模型、档位、工具和授权。缺失时保留输入，不静默换目标。当前原型只验证了样例缺失和本地切换。
2. **上下文**　Work 的可见历史和各 Harness 自己的执行上下文分开。Codex 的 `thread/resume` 只用于相应原生线程。切到别的 Harness 不能假定原始历史、附件或权限已转移。明确传递的引用也要校验范围。
3. **提交与回执**　[Codex 的 turn/start](https://developers.openai.com/codex/app-server/) 和 [OpenCode 的 POST /api/session/{sessionID}/prompt](https://opencode.ai/docs/build/api) 都还需要跟踪后续进展。受理、完成与结果未知分别呈现。无法确认时保留原输入及请求关联，先核对回执，避免重复执行。不得用模拟回复掩盖真实失败。
4. **持续复核**　换后端版本后，在此目录运行 `node workspace/check-bridge.cjs`。默认读取本地 #13 分支最新提交，也可在命令末尾传完整提交 SHA。只核对静态命令签名和现场结构。差异需要重查原始契约、实现和调用处，检查通过也不能代替运行时联调。

已登记协作反馈 `9-13-composer-capabilities`，供普通会话后续设计使用，不阻塞 #13 的本地交接。不增加产品协议或新的持久化格式。
