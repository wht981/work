# ACP v1 离线协议

按 [ADR 0011](../../engineering/decisions/0011-acp-boundary.md) 和 [#141](https://github.com/wht981/work/issues/141) 登记第六个工作区成员 [mock-acp](Cargo.toml)。仅依赖已有 serde 与 serde_json。其余五包不得依赖该模拟库，产品没有接线。工作区测试直接运行 [协议反例](tests/protocol.rs)，不再临时生成清单。

```sh
python3 -EsB -m unittest discover -s tools/git_guard -p test_backend.py
sh app/cargo.sh test --locked --offline -p mock-acp
sh app/cargo.sh clippy --locked --offline -p mock-acp --all-targets -- -D warnings
```

旧五包提交可独立复核。正式登记后，即使同时删除根成员、子清单和锁记录，暂存、提交与范围检查也须拒绝回退。若将来获准移除，须先评审回退规则和独立证据。

## 两条离线适配线

| 负责人 | 实现范围 | 独立测试入口 |
| --- | --- | --- |
| #142 OpenCode | [src/opencode/](src/opencode/mod.rs) | tests/opencode/main.rs |
| #143 Kimi Code | [src/kimi_code/](src/kimi_code/mod.rs) | tests/kimi_code/main.rs |

当前两个模块只有文档。后续各线从同一合入版本领取，测试按各自目录由 Cargo 自动发现。示例用例与核对记录各自保存。共享的 lib.rs、协议、清单、锁和兼容表由集成方协调，发现共同缺口先登记反馈。

Delivery 只标明事件种类和归属。RemoteError 不能证明限流。公共层没有批准、取消或发消息能力，适配器不得据此推断操作成功或补发请求。

## 模块边界

- 稳定约束　可信核心决定是否允许打开某个来源和某次操作，独占尝试、写权、授权与回执。池独占进程。适配器只解释绑定连接中的协议消息。手选报告及未授权入口连模拟传输都不取。断线后状态为未知，不重连、不重发、不恢复旧许可。
- 当前实现　[Protocol](src/lib.rs) 每个实例只接一个由外部标定的 MockPipe、一轮协商和一次明确的新建或加载。请求号 1、2 只在本连接的发出方向有效。外界须保证每次换连接都分配新代次，不能从来帧猜账号、目录或当前窗口。合成操作系统路径使用绝对形式，不访问文件系统。
- 演化条件　需要多路复用、流式内容、取消、恢复、审批同意、主动发消息或真实客户端时，先评审对应能力、身份、传输和核心许可。此处无对应动作，也未把模拟入参升级成生产凭据。
- 入口　`src/lib.rs#receive`
- 反例　`tests/protocol.rs#same_chat_and_native_ids_are_isolated_by_each_trusted_coordinate`

| 要改什么 | 先读哪部分 | 反例与应保持不变的邻域 |
| --- | --- | --- |
| 消息边界和协商 | [rpc.rs](src/rpc.rs)、[lib.rs](src/lib.rs) 中的 response | 重复字段、错误响应号、错误协议版本不可打开会话。池的分配与回收不变 |
| 新建、加载与通知 | [lib.rs](src/lib.rs) 中的 open、update | 缺 loadSession 禁发，加载完成前更新仅标为 Replay，拒收审批，不写模型目录。完成后仅同一会话标为 Live。核心不据此写业务终态 |
| 模型可见性 | [models.rs](src/models.rs) | 仅接受一个 model 类别的 select，平铺和分组均检查当前值与唯一性。缺失、歧义、断线时未知。历史重放不改当前模型 |
| 审批归属 | [permissions.rs](src/permissions.rs) | 待答标识绑定整个来源、原生会话、双向独立的请求号类型、工具调用和一次拒绝选项。只接受原对象或其克隆，同号重放不重复入队，工具或拒绝选项改变时封存原票据，改写字段不能冒领另一请求。没有同意、持久许可或自动回复路径 |

客户端、账号、档案、实例、实例代次、连接代次和 Chat 共同标记来源。相同 Chat 与 thread-7 不足以定位连接。会话建立前不把未知通知交给当前窗口。加载期间的更新只供上层暂存，加载失败不得提交这些历史。本版只提供通知类型、来源与会话归属，不解析正文。配置目录仅代表对端当时的声明，无法证明模型可调用。

每帧最多 1 MiB。单连接最多登记 256 个不同的入站请求号，包含校验失败的请求。先核对带外来源，接着占用可识别的请求号，最后判定方法、阶段、会话和选项。加载时见过的编号不能在实时阶段重新入队。同一编号若与待答请求冲突，旧票据失效。答复或失效后保留已用标记。达到上限拒绝新编号，仍封存已知冲突。对向的普通响应与其他连接不占用这些编号。超限帧、不可解析的 JSON 或不存在合法编号时无法定位请求，交由可信调用方终止不可靠的连接。详见[编号反例](tests/protocol/lifetime.rs)。配置更新错误时不把旧列表标为仍可用。收到远端明确错误终止当前打开操作，失联调用 disconnect，迟到应答不能复活连接。内存票据不跨进程，真实客户端仍须由可信核心持久登记尝试和核对结果。

## 客户端兼容清单

依据 [#141 的候选列表](https://github.com/wht981/work/issues/141) 与 [固定版 Orca 登记表](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/acp/launch/acp-launch-registry.ts#L176-L196) 分类。客户端名仅为候选标识。模型从客户端当前账号与配置发现，不为不同模型开独立适配。所有客户端列均未验证真实版本、登录或启动。

| 对象 | 启动条件与版本 | 模型来源 | 历史 | 审批 | 打断 | 子会话 | 断线 | 实测等级 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 公共模拟层 | 核心模拟许可，ACP v1 | 配置选项与更新 | 显式加载重放 | 仅一次拒绝 | 无 | 无 | 未知且不重发 | 合成帧 |
| [OpenCode #142](https://github.com/wht981/work/issues/142) | 待核二进制、目录与版本，opencode2 只作别名 | 待核账号与配置变化 | 待核目录差异 | 待核选项 | 未测 | 待核归属 | 待核旧连接 | 仅来源占位 |
| [Kimi Code #143](https://github.com/wht981/work/issues/143) | 待核档案与版本 | 待核会话内选项 | 待核重放 | 待核后台请求 | 未测 | 未测 | 待核迟到更新 | 仅来源占位 |
| 其余候选 | 未知 | 未知 | 未知 | 未知 | 未知 | 未知 | 未知 | 未接入 |

其余候选包括 Grok、OMP、Antigravity、Copilot、Cursor、Hermes、Kiro、Goose、Auggie、Kilo、MiMo、Droid、Qwen Code、Cline、Devin、CodeBuddy、DSH。只有取得单独证据后才拆出该客户端行，记录具体版本、复跑入口、限制与授权。非 ACP 协议单独评估。Codex 继续使用原生 App Server，既有实现不经过此层。

协议对照见 [协商](https://agentclientprotocol.com/protocol/v1/initialization)、[新建与加载](https://agentclientprotocol.com/protocol/v1/session-setup)、[会话配置](https://agentclientprotocol.com/protocol/v1/session-config-options) 和 [工具权限](https://agentclientprotocol.com/protocol/v1/tool-calls)。仅验证上述小范围行为，未证明完整 ACP 兼容。
