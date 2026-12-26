# Kimi Code 的离线 ACP 适配

[#143](https://github.com/wht981/work/issues/143) 在 [ACP 公共层](../../README.md) 的 `6f4f48a` 上验证合成消息。测试中的 `0.0.0-fixture` 仅用于精确比对，不代表已支持某个真实发行版。工作区只有一个 mock-acp 包。这里不读取用户目录，不连接账号，也不涉及仓库开发聊天使用的 Kimi 工具。

## 模块边界

- 稳定约束　可信核心决定来源、权限、写权与每次尝试。公共层验证来源与会话，区分加载重放和实时通知，解析模型目录并持有一次拒绝票据。适配器只解释 Kimi 的额外信息。
- 当前实现　[接收入口](mod.rs)核对版本，区分会话级更新和带原请求号的响应。[工具判断](tools.rs)核对先前的待审工具和请求内容。每次观察只处理一个带外绑定的来源、连接代次与会话。
- 演化条件　新版本改变审批结构、允许多个并发提示或提供更细的归属证据时，先取脱敏反例。跨客户端共用的校验回到公共层。真实接入另需评审传输、持久防重和授权。
- 入口 `mod.rs#receive`
- 反例 `../../tests/kimi_code/interactions.rs#same_id_but_different_bash_action_invalidates_the_first_ticket`

## 怎样判断一条消息

| 输入 | 离线处理 | 仍不确定或未开放 |
| --- | --- | --- |
| 启动和档案 | 核对 `Scope.client = kimi-code`、账号、隔离档案、实例与连接代次及 Chat。仅接受调用方指定的版本和 `Kimi Code CLI` 名称，协商 ACP v1 | 名称、版本和本机命令的存在都不能证明身份、登录或工具权限 |
| 打开与回放 | `loadSession` 明确为真且事先指定加载时才发模拟 load。响应前的更新只供暂存，加载失败须丢弃。回放不产生待审工具 | 未接 resume、真实历史或只读外查 |
| 模型与配置 | 从当前会话的 `configOptions` 取得模型选项，实时更新替换旧目录。缺失或歧义返回未知 | 不推断可用性，不切模型。Auto、YOLO 等模式不授予 Work 权限 |
| 通知与工具 | `Signal::Session` 始终只归会话。只读取消息编号、工具编号与显式状态，不用流式参数或输出文本推断成功 | 未渲染正文，未执行命令，工具完成不代表尝试完成 |
| 提示响应 | `watch_prompt` 只登记一条由调用方提供的既有合成提示编号，不发送提示。响应须匹配原来源、会话及带类型的编号。会话号可省略，响应或错误数据显式给出的 sessionId 或 session_id 须全部一致，冲突时不关闭原观察。收到 `end_turn` 后继续接收会话更新 | 仅将结构化 `-32603` 和 `data.code=turn.agent_busy` 组合报告为忙。其他错误保持未知。两者都不重发 |
| 断线 | 销毁待答资格，模型与结果未知，迟到帧不能复活旧连接 | 不自动恢复、不接管、不批准、不签发业务回执 |

只为先前观察到的待审 Bash 工具提供显式拒绝。合成请求需有一致的工具编号、执行种类、待审状态、单条明确动作以及语义与名称相符的一次允许和一次拒绝选项。只有 `reject` 能发出一次拒绝。问题、表单、模糊选项、未知结构均零答复。形态限定为本次样例，可能拒绝其他合法版本或本地化文案。

原样重放不增加票据。同号换动作、换会话或票据冲突时不可再答。待审工具通知和审批请求共享动作校验。声明的动作一旦矛盾或不明，只封存该工具，缺省内容也不能覆盖先前动作。精确比较只在内存保留待审动作正文与允许选项编号，动作超过 4096 字节拒绝，不截断。撤销、工具结束、提示响应或断线后清除。单连接最多记录 256 个工具标识，拒绝复活已关闭工具。无法可靠识别编号的损坏或超限消息须由调用方关闭连接。

## 对照与复跑

[Kimi 官方 ACP 参考](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-acp)说明加载回放、会话配置、提示结束后的后台通知，以及表单失败时提问与工具审批共用通道。[档案位置](https://www.kimi.com/code/docs/en/kimi-code-cli/configuration/data-locations.html)说明 `KIMI_CODE_HOME` 控制配置与凭据存放位置。测试只用独立的逻辑档案标识，不证明实际文件系统隔离。

[Orca 固定版本的 Kimi 适配](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/acp/acp-dialects/kimi-dialect.ts)会从内容中提取审批动作，区分运行中的参数与最终输出，并声明表单支持。本次只对照协议差异，不声明表单能力，不解析命令退出码。

从仓库根执行以下命令。[会话样例](../../tests/kimi_code/main.rs)对照两个同名会话，OpenCode 一侧只使用带来源标签的公共模拟器。[交互样例](../../tests/kimi_code/interactions.rs)覆盖错配、审批冲突、结束及失联。[冲突样例](../../tests/kimi_code/conflicts.rs)检查待审工具变更、正常结果及错误体中的会话归属。真实客户端、账号、模型、进程、桌面与跨进程恢复均未验证。

```sh
sh app/cargo.sh test --locked --offline -p mock-acp --test kimi_code
sh app/cargo.sh test --locked --offline -p mock-acp
sh app/cargo.sh clippy --locked --offline -p mock-acp --all-targets -- -D warnings
```
