# OpenCode 离线适配

[#142](https://github.com/wht981/work/issues/142) 基于 [#141 公共层](../../README.md) 的合入版本 `6f4f48a`。仅解释固定的合成帧。使用者在可信核心选定账号、档案、工作目录和单次操作后调用 [Client::start](mod.rs)，并注入具名 MockPipe。一个客户端仅开一个会话。切换账号、配置、客户端或连接时由上层另配来源及新代次，原生线程没有随之迁移。

## 只读历史核对

在已协商的合成连接上调用 `check_history`，由核心按当前来源和会话提供 `HistoryGrant`。无读权、撤权或过期时传 `None`。来源、会话和读权均匹配仍返回 `Error::Unsupported`。本版没有已验证的无副作用读页方法，不能从加载能力或重放消息推断可读。检查不调用 `open`，不新建、不加载、不订阅。见[跨账号与非请求页反例](../../tests/native_history.rs)。

## 模块边界

- 稳定约束　可信来源、实例与连接代次、Chat 和原生会话共同确定归属。模型只表示服务当前声明的候选。授权、尝试和写权由核心持有，服务归进程池。
- 当前实现　[Client](mod.rs) 负责控制调用顺序，[extensions](extensions.rs) 只核对 OpenCode 扩展。沿用 ACP 协商、模型发现、请求号占位和单次拒绝。[Timing](timing.rs) 只观察一次尝试的时序。断线保留未知，不能重开同一实例或补送。
- 演化条件　需要多层子会话时须验证完整祖先链。接入真实取消、提示发送、同意或持久恢复前先评审公共能力和核心许可。
- 入口　[Client::receive](mod.rs)
- 反例　[子会话模型覆盖](../../tests/opencode/main.rs)、[审批错号与重放](../../tests/opencode/routing.rs)、[首帧迟到与错源终态](../../tests/opencode/timing.rs)

## #319 在同一条流上核对从启动到终态的时序

[Bridge](handshake/bridge.rs) 沿用下文的 Handshake、公共 Stream 与 Timing。一个实例只观察一条连接、一个会话和一次尝试。池持有进程，可信调用方核实安装、配置引用、Scope 和许可，提供单调毫秒数。诊断只保留连接状态与相对时间。不要把 sent、Notice、路径或原始字节写入日志。

1. 用 `Bridge::start` 提供与安装对应的 Launch、配置引用和两段正预算。取出一次 `Initialize::into_bytes`。按来源调用 `observe`，握手与打开阶段传 `None`。初始化前退出可见 `Failed(Exited(...))`，握手时间为空。收到 Ready 后方可显式 `open` 一次，返回绑定操作的 LF 字节。取出字节只证明本地交接。
2. 收到 Opened 后用 `record_write` 登记外部写证。公共 `watch_prompt` 只观察已有请求。零字节证明不登记响应，写出不明不启动首帧预算。业务写入、授权、模型调用和重发均不在本入口。
3. 此后每段非空字节都传 `Some(&原尝试)`。调用方必须能独立确认无编号更新的归属。仅有同号会话时不能绑定。回调逐帧交出已路由的 Notice 或错误，子会话不推进父时序。公共层先消费帧，若随后方言校验失败，关闭该连接，丢弃余下通知，避免暴露失效的会话或模型。
4. 无数据也要送 Tick。明确写出后达到预算仍未见首个有效更新或终态，诊断为 `FirstUpdateTimeout`，结果未知。迟到帧保留超时记录。只有匹配的 end_turn、cancelled 或远端错误可给出终态候选。撤权、断流及退出终止观察，原尝试交核心只读核对。

在仓库根运行 `CARGO_BUILD_JOBS=2 python3 -EsB tools/git_guard/client_wave.py --line A4`。见[合成回放与反例](../../tests/wave_a4.rs)。本线未连接真实进程池、账号或模型。回退时停用 Bridge，保留旧的独立握手和单帧入口，不向它们重放在途尝试。

## #274 只核对启动与握手

同为 OpenCode 1.19.6，[#261 的记录](../../../../engineering/tasks/chore/261-bot-project-plan.json)有 ACP v1 握手成功，#252 在 `40a0615` 的隔离探测则无响应退出 1。两次环境和原始帧未在本单复验。退出码不能定位参数、账号或权限问题。[离线测试](../../tests/opencode_handshake.rs)用无继承环境的 Unix 子进程读一行后退出 1，只复现可观察现象。

从 [Handshake::start](handshake.rs) 注入已授权的 MockPipe，沿用 Client 的来源和目录校验及公共 [Stream](../transport/README.md)。传入可信端核实的版本、工作目录、参数、单调时钟起点及正的毫秒预算。只覆盖 `1.19.6` 和参数列表 `["acp"]`，其他组合注入前拒绝。`opencode2` 仅是来源别名。既有单帧 Client 入口不变，不能把同一次握手再送入 Client。

`Handshake::start` 返回的第二项为本模块的 `Initialize`，内部持有公共 Outbound。调用方沿用 `wire.into_bytes(&scope)`，显式标注 Outbound 类型的代码需改用 Initialize。只有本次握手按绑定来源成功取出初始化帧后，才能接收回复。`sent()` 只记录编码次数，成功取出也不能证明已写入对端。未取、丢弃或错档案取出失败时，本来源首个非空片段即触发 Negotiation，关闭连接并作废尚未取出的帧。即使来源相同，另一条连接的取帧结果也无效。

按同一来源调用 `observe`，传入字节片段、时钟、撤权、EOF 或退出事件。等待期间即使无字节也须由调用方推进时钟。每行[合成样例](../../tests/opencode/initialize.jsonl)独立使用一条新连接。

| 输入 | 可保留的诊断 |
| --- | --- |
| 第 1 行 | 数字响应号 1、ACP v1、agentInfo 的 opencode 和版本均相符，且明确给出能力对象。Ready 只证明握手。加载另须 loadSession 为真，缺失时不改为新建 |
| 第 2 行或第 4 行 | 错协议或普通远端拒绝记 Negotiation，不猜测报错文字 |
| 第 3 行 | 核对响应归属后，结构化错误 -32602 记 InvalidParams。启动参数本地不匹配记 Arguments |
| 无响应退出 1 | Exited(Some(1))。先见完整行边界上的 EOF 可再补退出码。仅有 EOF 不能断言退出码 |
| 坏帧、截断、超时 | 非法格式记 Format，未收 LF 就断流记 Truncated。仍待握手时，到达预算的时钟或响应记 Timeout |

错来源不能推进时钟或拼接片段。撤权、断流、提前退出后就绪失效，迟到回复不能恢复。只记录失败类别和可用的退出码，不保留输入、路径、账号或 stderr。失败时停止该配置的接线，原尝试交核心只读核对。换代须重新授权，探测不创建或加载会话，不推断模型能力，不切换账号，不重发。

## #153 怎样定位首个更新

在 `Client::start` 时记下虚拟时钟起点，收到第一帧前调用 `Timing::new`，显式给出正的首更新预算。每次输入相同单调时钟的读数，倒退的读数不改记录。每个观察器只跟踪一个已绑定连接上的一次父会话尝试。

| 调用 | 可以确认的事实 |
| --- | --- |
| `setup` | 依次采用 `Client::receive` 返回的握手成功和建会话成功通知。等待建会话时不计首帧超时。 |
| `record_write` | 可信调用方提供原尝试、配置引用、完整 Scope、实际收件会话和带类型的请求号。只有明确写出才记提交时间。仅有零字节证明时标未发，写出不确定时保留未知。三种证据都不能重复登记。 |
| `update` | 仅记录已归属原尝试的首个实时消息、思考片段、工具事件或计划。历史重放、子会话、审批、模型配置和限流通知均不推进该阶段。模型列表按原有来源和目录规则独立更新。 |
| `terminal` | 只接受与原绑定完全相同的已核对终态，首次记录后封存。可以没有首帧。结束、取消和失败各自只产生候选，核心负责最终回执。 |
| `snapshot` | 仅输出相对时间、阶段、超时标记与结果类别。`durations` 计算相邻已证阶段的间隔，`last_stage` 和 `since_last` 定位停留点，`unresolved` 给出未决原因。不要记录原始帧、Notice、票据或尝试引用。 |

从提交到首更新的间隔达到预算就记超时。先收到终态时计时到终态为止。首帧迟到仍保留超时标记，即使期间没有轮询。仅凭静默无法判断账号、模型、服务或网络发生了什么。观察器没有发送、切换模型或重试入口。

[离线回放](../../tests/opencode/timing.rs) 固定了 #151 的 `dbb4928` 六行合成输入。第 2、8、11、14、63 毫秒依次确认五个阶段。公共基线只处理协商、打开、更新及拒绝，测试替身单独记录一帧业务提交并提供已归属终态。计数时合看替身和 MockPipe，只数 `session/prompt`。T4 用 30 秒预算，提交后 85 秒无更新，此时发送 1、重发 0、成功 0。改用 90 秒预算时同样的间隔未超时。

接线时由 #151 交付已归属事件，#165 协调公共入口，#166 复验跨域场景。不得用当前窗口、相同会话号或最后一次发送猜测归属。若无法确认归属，停用 OpenCode 新派发，保留脱敏时序，只核对原尝试。此处没有接入真实回执或恢复通道。

### 为什么先判断方言

在基线只使用 Protocol 时，带子会话标记的配置通知把父目录的模型从 `mock/one` 换成了 `mock/other`。因此先核对来源并用公共 RPC 解析器检查原帧，分离子会话后才允许 Protocol 更新模型。公共接收仍校验同一份字节，当前多一次解析。方言校验失败的审批也要封存其请求号，否则早先的同号票据仍可能被误答。外来连接不得封存本连接的票据。

响应也要先过归属检查。新建和加载只接收父会话的结果，外层、结果或错误数据中的子会话标记和显式冲突均在模型、状态写入前拒绝。加载失败时仅将明确的无效参数目录提示用于说明，不把相互矛盾的目录与限流字段归到当前会话。错帧不占用合法父响应的编号。参见[响应回归](../../tests/opencode/signals.rs)。

收到 Notice 后按 scope、parent 和 session 一起分发。子会话的 session 是实际收件方，parent 是外层 ACP 会话。审批原票据仍保留外层会话与完整工具编号。只能在正确子会话用原票据明确拒绝一次。重放通知不得改变实时限流提示。作废或已回答的票据不可复用。

## 兼容对照与限制

| 场景 | 支持与拒绝 |
| --- | --- |
| 版本和模型 | opencode 与 opencode2 复用入口，来源标识不混用。只协商 ACP v1，缺加载能力不改为新建。按当前账号、档案与目录读模型选项，能替换目录，缺选项返回未知。 |
| 目录 | 只接受与配置精确匹配的绝对路径，不访问文件系统判断工作树等价。加载时识别结构化目录错误，不改目录、不自动重试。 |
| 子会话 | 支持直属子会话，检查 id、parentID、depth。工具事件取 update._meta，审批取 toolCall._meta，工具编号前缀必须与子会话一致。无证明的前缀、无前缀的子工具、错位或冲突的标记、子配置更新及更深层级均拒绝。 |
| 限流 | [合成探针](../../tests/opencode/signals.rs) 核对实时重试提示、清除提示和明确的供应商错误名。未知错误不根据文字猜限流。不调度重试，未处理提示结束后的应用状态。 |
| 取消和失联 | 定向校验后仍返回 Unsupported，零取消帧。断线后拒绝迟到回复和旧票据。没有批准、执行、自动恢复或补发。 |

依据 [OpenCode ACP](https://opencode.ai/docs/cli/acp/) 的目录归属、选项、子会话与重试格式。另对照 [Orca 固定版本方言](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/acp/acp-dialects/opencode-dialect.ts) 的目录拒绝与供应商限流分类。兼容当前目录提示和旧式 sessionId、cwd 精确匹配。该版本的[独立子会话通知](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/acp/acp-dialects/opencode-child-sessions.ts) 要另行协商，本次未启用。

## 在任务树根目录复跑

```sh
export CARGO_BUILD_JOBS=1
sh app/cargo.sh test --locked --offline -p mock-acp --test opencode_handshake
sh app/cargo.sh test --locked --offline -p mock-acp --test opencode timing::
sh app/cargo.sh test --locked --offline -p mock-acp
sh app/cargo.sh clippy --locked --offline -p mock-acp --all-targets -- -D warnings
```

同名 Kimi Code 会话对照使用另一条合成 ACP 连接。未验证任何真实客户端版本、登录状态、模型可用性、进程、界面或跨端接线。
