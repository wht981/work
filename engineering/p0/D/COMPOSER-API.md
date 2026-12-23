# 普通会话输入框与后端接口

D30 · #9 · 2026-12-23 · [试用](workspace/composer.html) · [组件契约](components/ChatComposer.md) · [对照检查](workspace/check-bridge.cjs)

## 输入框试点 · 发送后还能否放心接着写

[直接选择情景](workspace/scenarios.html) · [情景与预期次数](collab/chat.js) · [协作方法](collab/README.md) · [登记及版本](collab/registry.json)

**候选需求**　#9 的普通会话需要知道当前对话与环境允许的模型和动作、是否可以提交、哪个原请求可以核对、能否继续读取回执。只依据对话、执行环境、权限与版本均匹配的结果显示可用操作。切换后重查，迟到的目录不能覆盖新选择。原型仅按会话隔离本地演练，未验证真实目录刷新。

**后端确认**　#13 在 `9-13-ui-contract-pilot` 第 2 版确认协作方法和核心模拟语义，依据见下方 Work 侧证据。以下次数是单次合成演练里模拟传输的计数，所有场景的真实外部调用均为零。读取能力列表与查回执分开计。真实联调均待接入。

| 情景 ID | 如何操作 | 界面反馈 | 模拟发送 / 查回执 |
| --- | --- | --- | --- |
| chat.ready | 输入并发送 | 生成本页样例回复 | 1 / 0 |
| chat.loading、chat.empty、chat.denied | 读取中、无模型、权限不足时编辑 | 显示原因，发送禁用，保留选区 | 各 0 / 0 |
| chat.offline | 提交前断线，再恢复 | 继续输入，不自动发出。提交后断线另看 chat.unknown | 0 / 0 |
| chat.not-sent | 申请执行环境失败 | 明确未发，不能复用旧许可。重新授权属于后续接入 | 0 / 0 |
| chat.unknown | 发送后丢回执，切走再回来，主动核对两次 | 第一次仍未知，第二次已受理。始终只查原尝试，不覆盖后来编辑的文字 | 1 / 2 |
| chat.revoked、chat.expired | 发送后丢回执，读取权限被撤销或过期 | 仍属未知，隐藏核对入口 | 各 1 / 0 |
| chat.accepted | 发出后直接取得受理回执 | 展示已受理，无完成回复和验收动作 | 1 / 0 |

核对两次后成功是固定试验条件，实际查询没有次数承诺。打开底部「模拟情景」查看计数。选择新情景或重置只会重设本页演练，不具有解除真实写权或恢复授权的作用。回执情景保留草稿供对照，真实产品何时清空或转入历史仍待确认。

**验证边界**　[行为测试](collab/chat.check.cjs)直接跑本地替身，核对查询对象和次数。[无头测试](workspace/check-scenarios.cjs)跨会话验证输入、失联和禁发。按 #13 的 `core/src/boundary.rs` 标出相关用例，没有运行对方的代码。公共命令和端到端证据留空。待 #16 提供依据、#17 评估后按获批契约复测。旧版继续使用「对照 Work v1」的本页编辑路径。

### D31 · 同一 Chat 回到 A 后，哪份响应还有效？

[打开离线演练](workspace/same-chat.html) · [模拟逻辑](workspace/same-chat.js) · [复测](workspace/check-same-chat.cjs)

这是 `chat.unknown` 的补充路径。原有十个 ID 和 D30 入口保持不变。复用 D30 的合成消息、发送和查询记录，单独演练目录与原消息的归属。A、B 是执行环境，消息中的 B 版指材料版本。演练中始终只有一个 Chat W。

1. A 第一次选中 m7，模拟发送 M1 后回执丢失。切到 B，核对原消息一次，仍未知。修改 M2，反向选中几个字。
2. 切回 A，再核对原消息。模拟在同一次操作中收到第一次 A 的旧目录和原尝试的回执。自动检查也颠倒两者顺序。
3. 界面应显示 M1 已受理，当前模型未选择，不能再次发送。M2 的文字、选区方向、焦点和滚动位置保持。最终模拟发送 1 次、查询原尝试 2 次，没有对外请求。

| 返回内容 | 归属依据 | 反例与正向对照 |
| --- | --- | --- |
| 模型目录 | 当前 Chat、环境、线程和选择序号均相同，有读取权限且未到期 | A1 与 A3 同名、同线程，序号不同。B2、旧序号、无权或到期均拒绝。接纳有效的 A3 目录 m9 后，迟到的 m7 仍不能覆盖，也不能替人选模型或授权 |
| 原消息回执 | 原 Chat、环境、线程、消息、尝试、材料版本与非空回执 | 错位或空回执不生效。重复回执不再更新。切换只改变下一条目标，不能改写 M1 的原尝试。受理没有完成或验收含义 |

在 #9 工作树根执行 `node engineering/p0/D/workspace/check-same-chat.cjs`。浏览器复测沿用[隔离说明](collab/README.md)的环境，在子 shell 内执行 `node engineering/p0/D/workspace/check-same-chat.cjs --browser`。对照 #38 的 `9560bc3` 中 CAPABILITIES.md 及 checks/check.py 的 switch_back。固定时钟为第 4 分钟。此处只验证合成事件和独立输入区，不证明完整工作台已有异步目录或真实授权能力。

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

`adapters/codex/src/lib.rs` 的 Wire 将请求放入内存，可模拟丢回执与查询，返回模拟编号。这里的发送测试无法证明桌面已有聊天通路。本原型不调用该适配器，不访问本机客户端。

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

1. **打开和切换**　由受信宿主确认当前对话、项目目录、连接和可用模型。界面显示名称，实际选择绑定稳定标识。切换后丢弃迟到的旧目录，重新验证模型、档位、工具和授权。缺失时保留输入，不静默换目标。当前原型可验证缺失、断线及本地切换，未接入真实能力。
2. **上下文**　Work 的可见历史和各 Harness 自己的执行上下文分开。Codex 的 `thread/resume` 只用于相应原生线程。切到别的 Harness 不能假定原始历史、附件或权限已转移。明确传递的引用也要校验范围。
3. **提交与回执**　[Codex 的 turn/start](https://developers.openai.com/codex/app-server/) 和 [OpenCode 的 POST /api/session/{sessionID}/prompt](https://opencode.ai/docs/build/api) 都还需要跟踪后续进展。受理、完成与结果未知分别呈现。无法确认时保留原输入及请求关联，先核对回执，避免重复执行。不得用模拟回复掩盖真实失败。
4. **持续复核**　换后端版本后，在此目录运行 `node workspace/check-bridge.cjs`。默认读取本地 #13 分支最新提交，也可在命令末尾传完整提交 SHA。只核对静态命令签名和现场结构。差异需要重查原始契约、实现和调用处，检查通过也不能代替运行时联调。

已登记协作反馈 `9-13-composer-capabilities`，供普通会话后续设计使用，不阻塞 #13 的本地交接。不增加产品协议或新的持久化格式。
