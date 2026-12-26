# OpenCode 离线适配

[#142](https://github.com/wht981/work/issues/142) 基于 [#141 公共层](../../README.md) 的合入版本 `6f4f48a`。仅解释固定的合成帧。使用者在可信核心选定账号、档案、工作目录和单次操作后调用 [Client::start](mod.rs)，并注入具名 MockPipe。一个客户端仅开一个会话。切换账号、配置、客户端或连接时由上层另配来源及新代次，原生线程没有随之迁移。

## 模块边界

- 稳定约束　可信来源、实例与连接代次、Chat 和原生会话共同确定归属。模型只表示服务当前声明的候选。授权、尝试和写权由核心持有，服务归进程池。
- 当前实现　[Client](mod.rs) 负责控制调用顺序，[extensions](extensions.rs) 只核对 OpenCode 扩展。沿用 ACP 协商、模型发现、请求号占位和单次拒绝。断线保留未知，不能重开同一实例或补送。
- 演化条件　需要多层子会话时须验证完整祖先链。接入真实取消、提示发送、同意或持久恢复前先评审公共能力和核心许可。
- 入口　[Client::receive](mod.rs)
- 反例　[子会话模型覆盖](../../tests/opencode/main.rs) 和 [审批错号与重放](../../tests/opencode/routing.rs)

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
sh app/cargo.sh test --locked --offline -p mock-acp
sh app/cargo.sh clippy --locked --offline -p mock-acp --all-targets -- -D warnings
```

同名 Kimi Code 会话对照使用另一条合成 ACP 连接。未验证任何真实客户端版本、登录状态、模型可用性、进程、界面或跨端接线。
