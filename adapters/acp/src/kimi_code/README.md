# Kimi Code 的离线 ACP 适配

[#143](https://github.com/wht981/work/issues/143) 在 [ACP 公共层](../../README.md) 的 `6f4f48a` 上验证合成消息。测试中的 `0.0.0-fixture` 仅用于精确比对，不代表已支持某个真实发行版。工作区只有一个 mock-acp 包。这里不读取用户目录，不连接账号，也不涉及仓库开发聊天使用的 Kimi 工具。

## #320 命令行与会话隔离

[Bridge](bridge.rs) 连接带外安装观测与[公共 ACP 字节流](../transport/README.md)。它使用同一条 Stream 处理初始化、打开和后续通知。没有进程句柄、登录动作、提示发送或重试。测试中的字节仅在内存传递。

1. 调用方将已经核实的安装结果交给 `Bridge::start`。缺程序传 `None`，只有桌面应用传 `Candidate::Desktop`，分别得到 `Missing`、`DesktopOnly`。只有 `Candidate::Cli` 进入 #275 的命令核对。未获准不取观测。匹配后返回当前连接和一帧以 LF 结尾的初始化字节。
2. 按原连接的 Scope 调用 `feed`，允许分片和多帧。只在公共层检查通过后核对 Kimi 身份和允许的字段。`Initialized` 只证明协议匹配。命令要求登录或握手、打开收到匹配的 -32000 时返回 `LoginRequired`，不猜测账号状态。
3. 调用 `open` 前，由可信调用方按所选会话的来源重新解析当前 Admission。保留来源绑定，不能把旧会话号套在新档案上或直接重用缓存授权。客户端、账号、档案、实例、代次、连接、Chat、工作目录和打开动作必须与启动时完全一致。撤权或目标变化会停用原流。只有明确协商了加载能力才可发出一次加载帧。
4. 仅在匹配的 `Opened` 后使用会话。回放与实时事件分开，回放不投递正文。外来分片不进入原流。同源协议错误使此流失效，忽略同批后续内容。断线调用 `eof`，保留未知，交还上层核对。返回字节代表本地交接，不能证明已向客户端写入。故障后须重新核对来源和许可，不自动换命令或加载。

[离线验证](../../tests/wave_a5.rs) 固定 `0.0.0-fixture.2`。A1 的安装识别、A2 的池租约及真实通信由组合验收独立验证。本入口未接工具、提示或模型选择。停用时保留原会话与尝试，不回退到旧入口加载。

```sh
CARGO_BUILD_JOBS=2 python3 -EsB tools/git_guard/client_wave.py --line A5
```

## #275 启动与握手

[探测入口](negotiation.rs)只接收调用方注入的合成记录。外层固定来源、实例、连接代次、目标版本和打开动作。旧调用方仍可使用 `Kimi::start` 和 `receive`。需要核对命令时走以下路径。

1. `Kimi::probe` 在拒绝、手选报告或来源无效时跳过记录和连接。记录缺席返回 `Missing`。来源不一致返回 `Protocol(Origin)`。产品名须精确为 `Kimi Code CLI`，版本须与外层指定值相同。只认[子命令](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-acp) `acp` 和[旧参数](https://github.com/MoonshotAI/kimi-cli/blob/main/docs/en/reference/kimi-command.md) `--acp` 两种独立记录，不试另一条命令。身份、版本或命令不符返回 `Incompatible`。明确需要登录返回 `LoginRequired`。这些路径均不取模拟连接。
2. 记录匹配后只发送一次合成 `initialize`。`Pending::negotiate` 消费当前连接的一个应答。公共层核对来源、请求号、帧结构和 ACP v1。匹配的 [ACP 认证错误](https://agentclientprotocol.com/protocol/v1/authentication)（-32000）返回 `LoginRequired`，不解析错误文案，不登录。失败时丢弃本次连接，无回退或重发。
3. 成功后 `Kimi::negotiated` 只提供当前来源、版本和加载能力。合成握手仅接受身份、协议版本、可选的能力表与认证方法列表。能力表只识别布尔 `loadSession`，缺省为假。额外权限声明或未知能力直接拒绝。这一范围可能拒绝带扩展的真实版本。认证方法不能证明已登录，模型仍未知。调用方显式 `open` 才会新建或加载，未协商加载时零加载帧。断线后握手信息失效，原尝试由核心只读核对。

只有通过 `probe` 和 `Pending::negotiate` 的连接能从 `negotiated()` 取得握手证据。旧入口 `start` 与 `receive` 沿用原有 ACP 事件，可能对带有额外字段的响应返回 `Initialized`。这些字段不授予权限。#320 起，带未知扩展的旧握手仍返回原摘要，但 `open` 拒绝加载旧会话。旧入口即使已打开会话，`negotiated()` 也始终返回 `None`，已有的会话级 `compatibility()` 仍可使用。

复跑[启动反例与调用计数](../../tests/kimi_negotiation.rs)。其中 `neither_entry_proves_a_handshake` 两项对照同一响应里的错误权限与未知能力，`only_the_probed_connection_exposes_evidence_even_after_open` 覆盖打开前后和断线。`0.0.0-fixture.1`、`0.0.0-fixture.2` 为合成版本。未执行程序、读写账号、操作真实模型或写业务记录。安装来源鉴别、实际权限与跨进程恢复仍由外层独立验证。

```sh
CARGO_BUILD_JOBS=1 sh app/cargo.sh test --locked --offline -p mock-acp --test kimi_negotiation
```

## 只读历史核对

在已协商的合成连接上调用 `check_history`，由核心按当前来源和会话提供 `HistoryGrant`。无读权、撤权或过期时传 `None`。来源、会话和读权均匹配仍返回 `Error::Unsupported`。本版没有已验证的无副作用读页方法，不能从加载能力或重放消息推断可读。检查不调用 `open`，不新建、不加载、不订阅。见[跨账号与非请求页反例](../../tests/native_history.rs)。

## 模块边界

- 稳定约束　可信核心决定来源、权限、写权与每次尝试。公共层验证来源与会话，区分加载重放和实时通知，解析模型目录并持有一次拒绝票据。适配器只解释 Kimi 的额外信息。
- 当前实现　[接收入口](mod.rs)核对版本，区分会话级更新和带原请求号的响应。[工具判断](tools.rs)核对先前的待审工具和请求内容。每次观察只处理一个带外绑定的来源、连接代次与会话。两条连接各持一个 `Kimi`，由调用方交错送帧。
- 演化条件　新版本改变审批结构、允许多个并发提示或提供更细的归属证据时，先取脱敏反例。跨客户端共用的校验回到公共层。真实接入另需评审传输、持久防重和授权。
- 入口 `mod.rs#receive`
- 启动入口 `negotiation.rs#probe` 和 `negotiation.rs#negotiate`，反例 `../../tests/kimi_negotiation.rs#stale_probe_pipe_and_late_handshake_never_transfer_between_connections`
- 文本入口 `mod.rs#receive_with_text`，反例 `../../tests/kimi_code/replay.rs#conflicting_session_in_message_cannot_expose_foreign_text`
- 反例 `../../tests/kimi_code/interactions.rs#same_id_but_different_bash_action_invalidates_the_first_ticket`

## 怎样判断一条消息

| 输入 | 离线处理 | 仍不确定或未开放 |
| --- | --- | --- |
| 启动和档案 | 核对 `Scope.client = kimi-code`、账号、隔离档案、实例与连接代次及 Chat。仅接受调用方指定的版本和 `Kimi Code CLI` 名称，协商 ACP v1 | 名称、版本和本机命令的存在都不能证明身份、登录或工具权限 |
| 打开与回放 | `loadSession` 明确为真且事先指定加载时才发模拟 load。响应前的更新只供暂存，加载失败须丢弃。回放不产生待审工具 | 未接 resume、真实历史或只读外查 |
| 模型与配置 | 从当前会话的 `configOptions` 取得模型选项，实时更新替换旧目录。缺失或歧义返回未知 | 不推断可用性，不切模型。Auto、YOLO 等模式不授予 Work 权限 |
| 通知与工具 | `Signal::Session` 始终只归会话。摘要含消息编号、工具编号与显式状态。调用方可在接收时取出实时文本 | 未渲染正文，未执行命令，工具完成不代表尝试完成 |
| 提示响应 | `watch_prompt` 只登记一条由调用方提供的既有合成提示编号，不发送提示。响应须匹配原来源、会话及带类型的编号。会话号可省略，响应或错误数据显式给出的 sessionId 或 session_id 须全部一致，冲突时不关闭原观察。收到 `end_turn` 后继续接收会话更新 | 仅将结构化 `-32603` 和 `data.code=turn.agent_busy` 组合报告为忙。其他错误保持未知。两者都不重发 |
| 断线 | 销毁待答资格，模型与结果未知，迟到帧不能复活旧连接 | 不自动恢复、不接管、不批准、不签发业务回执 |

只为先前观察到的待审 Bash 工具提供显式拒绝。合成请求需有一致的工具编号、执行种类、待审状态、单条明确动作以及语义与名称相符的一次允许和一次拒绝选项。只有 `reject` 能发出一次拒绝。问题、表单、模糊选项、未知结构均零答复。形态限定为本次样例，可能拒绝其他合法版本或本地化文案。

原样重放不增加票据。同号换动作、换会话或票据冲突时不可再答。待审工具通知和审批请求共享动作校验。声明的动作一旦矛盾或不明，只封存该工具，缺省内容也不能覆盖先前动作。精确比较只在内存保留待审动作正文与允许选项编号，动作超过 4096 字节拒绝，不截断。撤销、工具结束、提示响应或断线后清除。单连接最多记录 256 个工具标识，拒绝复活已关闭工具。无法可靠识别编号的损坏或超限消息须由调用方关闭连接。

## #152 合成版本对照

两个版本号只用于[回放](../../tests/kimi_code/replay.rs)。`compatibility()` 在会话打开后返回当前来源、会话、核对过的版本、协商得到的加载能力与模型目录，断线后返回空。每项能力看对端声明，不能按版本号大小推断。

| 回放样本 | 协商和模型 | 同号提示 3 |
| --- | --- | --- |
| `0.0.0-fixture.1` | 未声明加载，未给目录，模型未知 | 文本可无消息编号，结果显式带原会话号 |
| `0.0.0-fixture.2` | 声明加载，打开时无模型。可用配置更新给出分组选择，未知选项类型清空目录 | 结果可省略会话号，仍须匹配原连接及请求号。未知结束原因只报 `Unknown` |

每帧只调用一次 `receive` 或 `receive_with_text`。前者沿用 #143 的摘要，后者在相同校验后将借用的 `TextDelta` 交给回调，包含来源、原生会话、可选消息号及原样文本。仅接受实时 `agent_message_chunk` 中只有 `type: "text"` 和非空字符串 `text` 的内容块。显式会话号互相矛盾时两个入口都拒绝。历史重放、思考、工具输出以及含未知限制的内容不交出文本。结束后的消息仍归会话，不能据此续写已结束的轮次。

同一 Chat、`thread-7` 和请求 3 在两条连接上复用。新样本对照 #151 的 `dbb4928` 六帧，握手补入 Kimi 身份。重复请求 7 只凭原票显式拒绝一次。缺失原结束帧时，即使模型已选中、工具已完成或异源同号响应到达，仍无成功信号。断流调用 `disconnect`，保留未知，不补发。

新建会话只从响应的 `result.sessionId` 取号，加载沿用请求指定的会话。`session_id` 只能用于核对。响应、历史和实时通知中任一显式会话号矛盾时，保留原来的打开请求、模型、待审工具和结束观察。权限请求仍交公共层登记。原样重放保留一次拒绝资格，同源同号的矛盾或损坏请求会封存原票。其他请求号携带冲突别名时，只封存该请求号，即使工具编号相同也保留原票。

本分支基线 `600d0da` 的公共层在返回前就会更新会话和模型。Kimi 先用公共解析器检查同一帧中的会话号，再由公共接收入口处理一次。接入 #151 的 `BoundFrame` 时由公共层统一校验，去掉临时的重复解析。若文本投影不兼容，调用方可继续用摘要入口。停用 Kimi 路由时保留既有会话、历史和尝试，其他客户端不变。

## 对照与复跑

[Kimi 官方 ACP 参考](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-acp)说明加载回放、会话配置、提示结束后的后台通知，以及表单失败时提问与工具审批共用通道。[档案位置](https://www.kimi.com/code/docs/en/kimi-code-cli/configuration/data-locations.html)说明 `KIMI_CODE_HOME` 控制配置与凭据存放位置。测试只用独立的逻辑档案标识，不证明实际文件系统隔离。

[Orca 固定版本的 Kimi 适配](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/acp/acp-dialects/kimi-dialect.ts)会从内容中提取审批动作，区分运行中的参数与最终输出，并声明表单支持。本次只对照协议差异，不声明表单能力，不解析命令退出码。

从仓库根执行以下命令。[会话样例](../../tests/kimi_code/main.rs)对照两个同名会话，OpenCode 一侧只使用带来源标签的公共模拟器。[交互样例](../../tests/kimi_code/interactions.rs)覆盖错配、审批冲突、结束及失联。[冲突样例](../../tests/kimi_code/conflicts.rs)检查待审工具变更、正常结果及错误体中的会话归属。真实客户端、账号、模型、进程、桌面与跨进程恢复均未验证。

```sh
sh app/cargo.sh test --locked --offline -p mock-acp --test kimi_code replay::
sh app/cargo.sh test --locked --offline -p mock-acp --test kimi_code
sh app/cargo.sh test --locked --offline -p mock-acp
sh app/cargo.sh clippy --locked --offline -p mock-acp --all-targets -- -D warnings
```
