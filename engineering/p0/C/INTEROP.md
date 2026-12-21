# C2 · 两个客户端能看到同一次工作吗？

后续 [C3](C3.md) 已验证同服双连接、追加输入和短断线。以下保留 C2 的独立进程证据。

**结论供 00 和 #12 复核。** 同档案的两个 Codex 进程能读到同一批合成历史。即使两个进程都显示 `notLoaded`，仍无法判断另一个客户端有没有在执行。先把「看报告」「核对指定历史」「跟踪现场」「接手执行」做成独立权限。只具备第一项时，其余入口保持关闭。技术栈选择不改变这条边界。

## 本机证据 · 2026-12-21

运行 [交接命令](HANDOFF.md)。[interop.py](interop.py) 复用 [C1 的摘要和沙箱](blank.py)，macOS 26.6.2 arm64、Python 3.9.6、Codex CLI 0.178.0。每轮由空白临时目录生成四个[合成旧式 JSONL 文件](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/tests/common/rollout.rs#L256-L324)。每个文件仅含元数据、一条模拟用户输入和对应事件。没有助手输出、工具调用、模型执行或完成事件。样例名称与 ID 均为虚构。

A 和 B 是同时存活的独立 App Server，使用独立 stdio、工作目录和临时目录，只在本轮有意共用合成档案及其索引。X 另用独立空档案及系统沙箱。B 和 X 正常退出后，保持 A 存活，启动 B2 重读原合成档案。查询按顺序发出。未模拟并发写入真实存储。连续三轮结果一致。

| 观察 | A、B、B2 分别得到 | X |
| --- | --- | --- |
| `thread/list` 默认，limit 5，检查游标 | 仅 cli、vscode，无下一页 | 0 |
| 显式 `sourceKinds` | 单查 exec 或 appServer 各 1，四种合查 4，ID 和来源逐一比对 | 都为 0 |
| 对默认漏掉的两个 ID 调 `thread/read` | 各自预览匹配，turns 空，status 为 notLoaded | 两次 -32600 |
| `thread/turns/list`，`itemsView=notLoaded`，limit 1 | 各得一条轮次头，明细为空。两个线程都显示 completed，轮次 ID 相同 | 两次 -32600 |
| `thread/loaded/list` | 读取前后均为 0，B2 重开后又核对 A 为 0 | 0 → 0 |

**反例一**　默认列表缺失时，按 ID 仍可读取。过滤结果不能证明记录已删除、属于哪个客户端或可以接管。合成存储中的 `mcp` 在此版响应中显示为 `appServer`。[存储枚举](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/protocol/src/protocol.rs#L3315-L3331)和[列表枚举](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/thread.rs#L1660-L1677)需要分别处理。尤须注意，`codex app-server` 的[命令入口传入 VSCode](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/cli/src/main.rs#L1399-L1408)，不能凭启动程序名推断 Orca 创建的记录都能被 `sourceKinds=["appServer"]` 找到。未创建 Orca 原生线程，实际分布未知。

**反例二**　两个独立线程都投影出 `rollout-2` 和 `completed`，而本轮模型调用为 0。这是缺少原生运行标识的合成旧式记录，不能外推为所有 ID 都重复。Work 应使用来源、线程、轮次的组合定位，并另存本地尝试、授权、受理回执和产物版本。历史行无法单独证明一次派发或验收成功。

**观测边界**　每条管道只允许握手和表中读取，按连接匹配响应 ID，收到服务端请求或意外通知即停。只见 `configWarning` 和 `remoteControl/status/changed`，C1 的托管偏好告警限制仍在。无启动、审批或运行事件。四个文件复核字节相同，零新增记录，允许临时索引写入。四个子进程均以 0 退出，临时根已移除。命令行附加参数会在启动前被拒。本轮没有活动生产者，不能用“没收到事件”推断实时订阅的行为。没有实测桌面端互通、同一服务器的双连接、外部写入即时传播或异常退出。

## Orca 到底做了什么

以下按 [Orca v1.4.291](https://github.com/stablyai/orca/tree/98bb6c116ee9f2844960515b787a1bfa1e281056) 的结构化聊天路径静态追踪。未启动 Orca。引用的实现不代表所有配置默认开启。

1. **启动与归属。** [启动解析](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/launch/codex-structured-launch-resolution.ts#L142-L182)从已保存的 provider handle 链头取 nativeId，选中账户档案优先，否则沿用记录。计算路径还考虑环境与系统档案。切换账户可能迁移线程。[实际启动参数和环境](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/launch/codex-structured-launch-resolution.ts#L220-L258)追加 app-server，按账户覆盖 CODEX_HOME。[握手](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/codex-app-server-handshake.ts#L4-L22)使用 orca_desktop 和实验能力。C2 使用自有客户端名，未复制 Orca 的配置或插件。
2. **列表有多条来源。** [CLI 导入](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/history/journal-views/codex-cli-conversations.ts#L15-L34)可按 providerSessionId 在选中、托管、额外和系统档案的 sessions 目录寻找记录。[桥接逻辑](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/history/bridges/codex-session-bridge.ts#L68-L103)可将系统历史链接到托管档案，[共享索引配置](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/history/shared-store/codex-account-sqlite-home-config.ts#L18-L40)也可能改变可见集合。不能假定每个 home 都物理隔离。Work 不扫描、桥接、搬移或改写这些目录。
3. **共享服务内有独立路由。** [共享键](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/shared-servers/codex-shared-server-key.ts#L52-L109)纳入版本、命令、参数、环境、目录和技能根，版本不明不复用。[进程池](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/shared-servers/codex-shared-server-pool.ts#L112-L165)给聊天分配租约。[路由表](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/shared-servers/codex-shared-server-router.ts#L89-L119)按 threadId 绑定有效租约，[按归属分发事件和请求](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/shared-servers/codex-shared-server-router.ts#L232-L259)。这是 Orca 自身的约束，无法替其他进程保证单写。
4. **可见的子线程需再筛。** 重建时[枚举内存 ID、读取来源](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/threads/codex-kept-loaded-threads.ts#L33-L78)，[排除别的租约并检查派生来源和父线程](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/threads/codex-kept-helper-rebuild.ts#L280-L325)。[补历史](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/threads/codex-structured-thread-history-pages.ts#L33-L81)还会跳过已覆盖的轮次。这条路径没有把全局列表当作当前聊天的子树。未找到依据证明 Orca 所有入口统一使用某一组 sourceKinds。
5. **容易误用的副作用。** [共享请求包装器](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/app-server/shared-servers/codex-shared-server-lease-requests.ts#L78-L138)在 resume 前检查其他占用者。在处理含历史的读取响应时也可能认领未被持有的子线程用于路由。Work 的只读查询不得改动归属表。[打开线程](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/threads/codex-structured-thread-open.ts#L131-L207)可能等待关闭、重试写入冲突、解归档或报别处已打开。不可把这条路径当作历史查询。
6. **重连区分仍在运行与重新打开。** [保留进程的快照](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/codex/structured/threads/codex-kept-snapshot.ts#L289-L336)结合已保存行、代理和线程，读取失败时尽力保留原执行。对照 Codex [纯读分支](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L3380-L3450)与[恢复挂监听器](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L4723-L4738)。[重放](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/README.md#L57-L66)可能不完整。Work 在丢回执时只核对原尝试，不能自动发 resume 或新建一轮。

## 三种接口如何取舍

Codex 列的本机实测限上表，其他为文档或固定源码推断。OpenCode 和 Pi 均未运行。真实账户、跨进程写锁、并发上限和跨客户端实时互通三者均未知。

| 能力 | Codex App Server | OpenCode ACP | Pi RPC |
| --- | --- | --- | --- |
| 发现与只读 | 已实测同档案历史，优先核对明确 ID，列表另授权 | [先协商能力](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/service.ts#L143-L155)，[session/list](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/service.ts#L191-L217) 按可选目录分页，可能包含标题和额外目录 | [get_state](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L466-L482) 和 [get_messages](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L681-L683) 面向当前会话。未从这里确认任意历史列表 |
| 实时事件 | [官方指南](https://learn.chatgpt.com/docs/app-server)明确 read 不自动订阅。监听只在已验证的服务连接和线程范围内解释 | [已挂接会话的事件转发](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/sessions.ts#L65-L100)有筛选。[历史回放也走 session/update](https://agentclientprotocol.com/protocol/v1/session-setup)，不能当新进展 | [进程订阅当前会话](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L329-L336)，[多数事件无命令 ID](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/docs/rpc.md#L42-L48)，不推定其他进程也能收到 |
| 恢复接管 | resume 有监听副作用，禁止自动接手 | [load 会挂接再回放](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/service.ts#L174-L190)，[resume 会挂接但不回放，fork 会派生](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/service.ts#L241-L263)。都可能激活目录配置，见[官方说明](https://opencode.ai/docs/cli/acp/) | [switch_session](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L621-L624) 改变当前会话，不能作为后台读 |
| 并发写与取消 | Orca 在本池拦二次持有。Codex 原生竞争未测。只按匹配的 threadId、turnId 中断 | [同服务拒绝同会话第二个活动 prompt](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/turn.ts#L427-L445)。[cancel 与 close](https://github.com/anomalyco/opencode/blob/09e42afc4569c1654dce8f05c7e00364c59a8c8f/packages/cli/src/acp/turn.ts#L467-L477) 不同，关闭也可能中断 | [prompt 和 abort](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L409-L450) 针对当前进程会话。队列可能已受理，不能当空闲 |
| 断线对账 | 原作用域重握手，只核指定线程及轮次头。旧记录的完成状态须另证 | 按能力查询列表。授权重挂后先去重回放，缺相同尝试证据仍未知 | [prompt 成功可代表排队或已处理](https://github.com/earendil-works/pi/blob/3a5329b16c0c5390edc4ea122fd6861d433dbdd4/packages/coding-agent/docs/rpc.md#L58-L71)。handled 可能无运行，agent_end 后可能重试，agent_settled 才指自动延续停止。丢事件不补发 |

## 00 可直接采用的验收条件

[六项内存模拟](test_interop.py) 用假出站计数，既不启动客户端也不访问模型。它们约束未来的统一派发入口，尚未证明跨进程或重启后互斥。

| 反例 | 应保留的证据与调用次数 |
| --- | --- |
| 两个窗口同时拿同一线程，或旧窗口在重新交接后发送 | 在可信进程原子检查单写归属和代次，竞争者合计只发 1 次。旧代次、错线程、错版本各 0 次。外部写入者无法排除时先拒绝 |
| 历史被误当实时，缺失或归档被误当恢复指令 | 历史只更新获准快照。归属、等待提醒和审批保持不变，恢复、创建、解归档、审批回复均 0 次 |
| 第三项调查派发后丢回执，另一个窗口要求继续 | 发送前持久记录尝试和版本。受理未知时保留占用，累计 1 次，不重发。未获得 turnId，不以最近结果顶替 |
| 同名项目或相同轮次 ID，B 的测试迟到 | 对照执行环境、宿主、账户与工作区、档案、threadId、turnId、尝试和版本。只更新对应记录，命中也只标客户端报告，效果和本人验收另存 |
| 重放审批、两个等待标记同时出现、完成后旧事件迟到 | 合并重复等待，保留不同等待原因。拒绝过期回复，终态不回退。模型调用和审批回复均不因事件增加 |

下一步由 00 在持久化边界补进程崩溃、租约过期和恢复后重复派发测试。只在另获许可、可隔离且已核对配置的非敏感测试档案验证同一服务双连接、活动生产者与原生写冲突。若做不到，继续用 [C1 手选报告](README.md) 和原客户端定位线索。
