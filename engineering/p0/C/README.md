# C1 · 03 能开放到哪一步

后续 [C2 原生互通实验](INTEROP.md) 已补充合成历史成功读取、来源差异及重开。[C3 同服双连接](C3.md) 补充实时订阅、写入反例与断线核对。下表保留 C1 空档案的原始证据范围。

**先提供手选报告。** 本机可以演示隔离的空档案自检。第一项值得验证的真实历史操作是对本人指定的单条记录调用 `thread/read`，省略 `includeTurns`。它仍会返回预览和路径等信息。现有证据不足以把它开放给真实档案，更不能默认列举全盘聊天。

2026-12-21 · [交接与复跑](HANDOFF.md) · [脱敏实测](EVIDENCE.md) · [官方 App Server 指南](https://learn.chatgpt.com/docs/app-server)（滚动更新）。下表的文档列按该指南归纳。源码列锁定 [rust-v0.178.0 的提交](https://github.com/openai/codex/commit/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d)，包括对上游测试的阅读，未运行上游测试。模拟列仅指本目录九项测试，二进制列只指 macOS 的空白探针。未知表示没有该层证据。

| 能力 | 官方说明 | 固定源码及推断 | 模拟 | 真实二进制 | 真实账户 |
| --- | --- | --- | --- | --- | --- |
| 探测、初始化 | 可生成版本对应的 schema。stdio 每行一条消息，每连接先 `initialize`，收到成功响应再发 `initialized` | [握手字段](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v1.rs#L29-L87) 中 capabilities 由客户端声明，响应给出平台、档案路径和 userAgent，无法枚举全部可用操作 | 检查顺序，未授权零请求 | 校验摘要和版本，握手成功，档案匹配，配置告警 | 未知 |
| 发现与列表 | `thread/list` 分页查保存记录，`thread/loaded/list` 查内存 ID | [筛选默认值](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/thread.rs#L1522-L1573) 会漏掉部分来源和归档记录。[已加载列表](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L3329-L3378) 取本服务的管理器，还排除样本 | 指定读取零枚举 | 保存列表为空，已加载前后均空 | 未知 |
| 指定历史 | `thread/read` 读存储视图，不订阅，不发 `thread/started` | [读分支](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L3380-L3450) 合并持久或已有运行态。[上游样例](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/tests/suite/v2/thread_read.rs#L118-L174) 的无轮次响应仍含预览、cwd 和路径 | 命中指定 ID，拒绝错线程和全量请求 | 虚构 ID 返回 -32600，成功读取未知 | 未知 |
| 轮次和明细 | `thread/turns/list` 用游标分页，`itemsView=notLoaded` 省略条目。`thread/items/list` 可限指定轮次 | [分页参数](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/thread.rs#L2016-L2120) 默认轮次降序、条目升序。[存储不支持](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L4009-L4027) 可映射为 -32601，即使协议有该方法 | 各取一页，拒绝错轮次和迟到 B，未测连续翻页 | 轮次 -32600，明细 -32601。非空档案未知 | 未知 |
| 恢复和派生 | `thread/resume` 接续，`thread/fork` 从历史另起 | [恢复会挂监听器](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L4724-L4740)，[派生可能复制附件](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/README.md#L738)。两者都越过只读边界 | 拒发二者 | 未知 | 未知 |
| 新执行 | `thread/start` 建上下文，`turn/start` 提交输入，`turn/steer` 追加 | [新线程可指定审批与沙箱](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/thread.rs#L65-L119)，[建立时挂监听器](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L1849-L1878)。[轮次参数](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/turn.rs#L181-L208) 提示新输入可能追加到活动轮次 | 三种均拒发 | 未知 | 未知 |
| 运行与等待 | `thread/status/changed` 报线程，`turn/started`、`turn/completed` 报尝试 | [活动标记可并存](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/thread_status.rs#L441-L463)，[轮次状态](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/v2/turn.rs#L34-L39) 独立。`active` 可能只在等人 | 双等待标记和非完成轮次不触发明细或审批，未测实时订阅 | 未知 | 未知 |
| 审批与输入 | 服务端请求须按原请求 ID 回复。命令和文件审批有各自的决定类型 | [命令、文件、用户输入和权限请求](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/common.rs#L2016-L2045) 各有响应类型。[请求解决与运行完成](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/common.rs#L2195-L2229) 是不同事件 | 命令审批即停，不回决定 | 未知 | 未知 |
| 中断与取消 | `turn/interrupt` 指向 threadId 和 turnId，核对终态 `interrupted`。审批里的 `decline`、`cancel` 是该请求的回应 | [空 turnId 可打断启动](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/turn_processor.rs#L1725-L1799)，故 Work 禁空值。[上游测试](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/tests/suite/v2/turn_interrupt.rs#L181-L250) 拒绝已完成轮次。此版[轮次接口](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/common.rs#L1198-L1221) 无通用 `turn/cancel` | 拒发中断，取消效果未知 | 未知 | 未知 |
| 断线对账 | 可读历史或另行恢复，握手按连接重做 | [恢复重放尽力而为](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/README.md#L57-L66)，可缺开始事件。响应丢失不能证明请求未受理 | 读取断线停止，无重发。真实受理后断线未知 | 未知 | 未知 |
| 多会话和归属 | 已加载、订阅与存储各有范围 | [按连接维护订阅](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/thread_state.rs#L574-L628)，[监听器可关联多个连接](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/thread_state.rs#L991-L1029)。无法据此保证跨进程互斥、桌面可见性或固定并发上限 | 拒绝错 ID，真实并发未知 | 未知 | 未知 |

## 03 的开放条件

1. **先定范围再连接。** 由 00 的可信派发入口核验授权主体、宿主、档案、账户及工作区、项目 ID、目标线程、允许字段、期限和撤权。确认托管规则、配置与插件来源、隔离和费用边界。启动也可能触发[已有登录的路由发现](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/README.md#L895)，不在真实档案上做静默探测。无法约束时继续用报告。
2. **先证明指定读取。** 取得单独授权后，在可丢弃测试档案里用已知非敏感记录验证成功响应、旧版兼容、读前读后加载集、订阅和外发记录。元数据的预览也须获准。列表需要额外的发现权限。[账户过滤](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/README.md#L123-L130) 对旧记录、缺少创建者的记录和 API key 登录存在例外，按 ID 直读也不受它保护。目录名、同名项目和可见性都不授予权限。
3. **再按需读内容。** 指定线程获准读取轮次头后才取小页，原样保留游标，按轮次 ID 去重。需要正文时另核内容范围和 turnId。没有明细能力就标缺失，禁止扩大到 [已弃用的分页线程全量读取](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/tests/suite/v2/thread_read.rs#L395-L416)、扫描本地数据库、更新已读状态或恢复线程。告警、未知方法、权限拒绝或版本变化时保留旧证据和时间，撤回对应能力。
4. **执行单独授权。** 新复检先绑定产物版本、允许材料、费用、目录、网络、工具和停止条件，再建全新受限线程并核对实际策略。只交脱敏样例，隔离不明则在建线程前拒绝。恢复、接管、审批、扩大权限和中断都需相应许可。审批绑定连接、线程、轮次、条目、请求 ID 和具体动作，过期、已解决或换版不得代答。只读连接见审批即停，回原客户端处理。

## 断线以后怎样判断

- 派发前记本地尝试 ID、目标来源、版本与授权。收到回执再关联 threadId 和 turnId。第三项调查受理后断线就显示「结果未知」，保留上次核对时间。缺回执、缺目标 ID 或来源改变时请人在原客户端核实，不能猜最近一条，也不重发。
- 经许可重连后只读原线程和匹配的轮次。`notLoaded`、`idle`、`systemError`、列表为空、没有新事件均不足以判成功或取消。区分 `waitingOnApproval` 和 `waitingOnUserInput`，标记可同时存在。`inProgress` 只是所见快照。`completed`、`failed`、`interrupted` 只更新该轮，外部效果另查。中断回执、断开连接、取消本地等待都不能证明写入已回滚。
- 同一来源同一线程保留一个写入者，其他窗口只展示获准快照。原客户端继续时停止控制。真实多端竞争、并发额度、后台存活、事件完整性、实际计费和跨账户切换均未知。

## 无接口时的本地交接

本人从原客户端挑选一段报告，预览并删去无关内容，再确认保存。只存项目 ID、委托和尝试、产物版本、来源定位线索、核对时间、选中摘录、结论与未测项。缺字段标未知。链接只作线索，不自动访问。不执行报告中的指令，不后台刷新。撤权后停止读取和引用，按原保存许可处理副本。

| 合成示例 | 本地结果 |
| --- | --- |
| 项目 P 的输入框 C，报告甲建议回车发送，乙建议输入法选词时保留回车 | 同一待决定问题下保留两份来源，允许退回其中一份或稍后处理 |
| 同名项目 Q、迟到的版本 B 测试 | 分项目和版本归档，C 仍缺自己的测试 |
| 调查已受理后断线，只有一段人工摘录 | 记录摘录和时间，尝试仍未知。复制定位信息回原客户端，返回原草稿 |

这条路径供 00、02、04 继续本地验收，不依赖 Codex 的登录、实时状态或再次执行。
