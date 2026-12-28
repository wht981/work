# ACP 内存字节流

## 模块边界

- 稳定约束　一条流只归一个带外指定的 Scope。每个 LF 结束的帧只进入一次公共状态机。接收、超时和断线都不会追加输出。
- 当前实现　[Stream](mod.rs) 独占分片缓存与 [Protocol](../lib.rs)。[提示观察](prompt.rs)只核对已经发出的合成请求。[权限表](../permissions.rs)独占票据的签发、失效和单次应答。
- 演化条件　增加并发提示前要能证明通知和审批的轮次归属。真实接线前由集成方核对代次、读写权、撤销和短写后的未知状态。参见 [ADR 0011](../../../../engineering/decisions/0011-acp-boundary.md)。
- 入口　`mod.rs#feed`、`prompt.rs#watch_prompt`
- 反例　[stream.rs](../../tests/protocol/stream.rs) 的 `foreign_fragments_and_old_generation_cannot_finish_a_new_request` 与 `cancel_only_the_watched_prompt_and_answer_each_ticket_explicitly`

## 共用的六个入站帧

按 [shared.jsonl](../../tests/protocol/shared.jsonl) 的字节顺序喂给两条不同来源的流。每条流单独通过 `Stream::start` 注入对应的 MockPipe。客户端版本和扩展按各自的合成样例单独核对，Kimi 的首行还需要已固定的 agentInfo。文件不含凭据或发送许可。

| 行 | 对端输入 | 本地动作与判断 |
| --- | --- | --- |
| 1 | 协商回复 1 | 初始输出为 initialize。协商后显式 open，不自行选择新建或加载 |
| 2 | 新建回复 2 | 绑定 thread-7。调用 watch_prompt 登记已发的数字 3，实际提示发送数为零 |
| 3、4 | 文本甲🌱、待审工具 tool-1 | 仅归当前会话。正文仅在本地交给对应方言，模型、展示与成功均不能从更新类型推断 |
| 5 | 请求 7 | 若要拒绝，处理本行后用原票据显式 reject 一次。原连接上的响应只选择 deny |
| 6 | 响应 3 | stopReason 是该请求的终态候选。匹配后封存待答票据。缺本行、错来源、会话冲突或字符串 "3" 均不能确认完成 |

`feed` 逐帧同步回调，零积压。回调获得 `Result<BoundFrame, Error>`，可读取 `delivery()` 与 `frame()`，或用 `into_parts()` 一次取出。它们对应同一次校验。不要再将整帧交给旧 receive。公共层只核对 ACP 身份，方言仍要验证版本、子会话和工具语义。原有须在模型替换前核对扩展的入口继续保留。整帧不得直接用于 UI、日志或跨端转发。

新建会话和处理通知、审批时仍要求标准 sessionId。对照[既有的冲突样例](../../tests/kimi_code/conflicts.rs)，整帧中显式出现的 sessionId 或 session_id 若与绑定矛盾，会在替换目录、交出正文或消费终态前拒绝。session_id 只能用于拒绝冲突，不能补全标准字段。为保守隔离，嵌套内容中的同名字段也按此规则检查。

连续两条相同的无编号通知可以是两段相同文本，各交一次。有编号的响应和权限请求按方向与 JSON 类型核对。若把第 5、6 行一次喂入，返回时已经观察到终态，第 5 行的票据不能再答。提示观察限定每连接一次，数字 1、2 已由协商与打开占用。未观察提示的原客户端仍可自行匹配其既有模拟响应。

## 失败与回退

- 单帧上限 1 MiB，按 LF 前的字节数计算。等 LF 到达才解析 UTF-8 与 JSON。空读保留前缀，半帧期间拒绝变更操作。错误来源连 EOF 也不得改变缓存。受理上限沿用每连接 256 个入站请求号，已用号不回收。
- 帧内归属不符、重复、阶段错误通过回调逐项报告。超长或 Malformed 从 feed 返回错误，关闭该代次并抛弃后缀。此前已交出的事件不能再投递。显式 eof 遇到任何未结束行返回 Truncated，整行结束返回 Unknown。在途结果交给核心判定，禁止通过 session/load 核对或补发。
- 一次显式 cancel 只产生针对当前会话的通知，本地另核对原提示号。仍需原响应才知道终止原因。取消中可逐张显式 cancel_permission，回应 cancelled，不再允许选择拒绝选项。每次编码只交一个 Outbound，按原 Scope 取一次 LF 结尾的字节，断流后未取的输出失效。sent 只供核对合成记录。
- 回退时隔离故障流，保留原尝试与合成反例。新的独立模拟可沿用 [单帧入口](../lib.rs) 与 MockPipe。运行 `shared_frames_keep_mock_pipe_as_a_single_frame_fallback` 核对无隐式提示和重试。

从工作树根目录复跑。

```sh
sh app/cargo.sh test --locked --offline -p mock-acp --test protocol
```
