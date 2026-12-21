# 验收时，点开的是哪一次执行？

P0-E · [工单 #10](https://github.com/wht981/work/issues/10) · 2026-12-21 · 修订 1

**“看这份报告”和“去找现在的执行者”需要两个入口。** 同一任务从 B 重试到 C 后，Orca 的任务链接会查到 C。Claude Squad 的列表能快速切到差异，但后台连未选中实例的摘要都可能改变 Git 索引。对正在写草稿的人，最省事的路径是先看已交付的版本和分歧，只有追问时才离开草稿。

快速核对可从 [Orca 取最新一次的查询](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/dispatch-context-store.ts#L131-L151) 和 [Claude Squad 计算摘要前的操作](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/diff.go#L54-L74) 开始。后者可用 [本地反例](check_preview.py) 复现。

## 范围和证据

- **文档**　[Orca v1.4.291](https://github.com/stablyai/orca/tree/98bb6c116ee9f2844960515b787a1bfa1e281056) 沿用 [Work 接入调研](../../HARNESS.md) 的版本。[工作树指南](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/model/worktrees.mdx#L10-L27)讲日常组织，[编排指南](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L8-L15)将受监督的多代理编排列为实验功能。两条路径可以独立存在。
- **文档**　[Claude Squad v1.0.20](https://github.com/smtg-ai/claude-squad/tree/ce1ffb4392b01f38e2c4599c7c84d2a93973b138) 的 [README](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/README.md#L3-L12) 描述用一个终端管理多份独立工作区。选择它是为了看清只靠 Git、tmux 和实例列表能判断到哪一步。
- **代码推断**　下表、图和操作路径均按固定提交静态追踪，单列的文档与实测除外。只讨论所列入口，未据此判断整个产品或其他版本。未启动任一应用，未接触原生聊天或测试模型协议。
- **局部实测**　只运行了 Orca 的一条只读查询和 Git 子命令，均用合成数据。两处实验分别验证查找目标和索引变化，不能证明应用的完整界面行为。

## 沿同一组问题比较

后续追加项目时按这两张表逐行补列，保留版本、证据类型和失败条件。没有查到的行为写未知。

| 问题 | Orca | Claude Squad |
| --- | --- | --- |
| 项目、工作树、分支怎样对应？ | 文档按 [projectId 找到目标主机上的 repoId](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L103-L105)。本地可用现有工作区，也能[从调用者解析仓库与父树](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-worktree-creation.ts#L30-L82)。新树将仓库、名称和起始分支[交给创建服务](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-worktree-creation.ts#L150-L174)。 | [实例保存绝对路径](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L163-L183)。从该处找仓库根，前缀与标题形成分支名，目录另加[时间后缀](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/worktree.go#L49-L90)。分支已存在会走[复用路径](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/worktree_ops.go#L24-L35)。 |
| 任务和会话由谁关联？ | [Run 是协调范围，Dispatch 是一次尝试](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L27-L37)。父任务及依赖须[同属 Run](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/tasks/task-store.ts#L32-L72)。启动记录[任务、Run、来源窗格及重试关系](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start-dispatch.ts#L113-L136)，执行阶段再关联工作树和终端或结构化会话。 | [InstanceData](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/storage.go#L10-L42) 保存标题、目录、分支、程序、状态、基线提交和差异。此处没有单独的任务或尝试编号。一个标题串起的工作可以跨多次输入，列表本身解释不了每次委托。 |
| 怎样创建和恢复？ | [启动前检查目标并建立 Dispatch](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start.ts#L111-L154)，再[放置执行者](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start.ts#L187-L218)、[绑定并确认启动](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start.ts#L245-L273)。文档称后续发送可能[复用、重开或新建任务](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L201-L207)，须看回执。 | [从记录重建实例](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L110-L146)。重开时 tmux 丢失会[转入 Paused](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L248-L263)。手动暂停通常会[先提交脏改动再移除工作树](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L460-L500)。恢复时[保留有效树并尝试重连或新起进程](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L510-L566)。相同标签可能对应不同的磁盘状态。 |
| 谁在等谁？ | [展示逻辑](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/lib/orchestration-session-worker-status.ts#L61-L123)区分权限、问协调者、等后台任务。`unverifiable` 显示为未确认，但被分入 `idle`。只读分组会丢掉区别。[决策门](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/decision-gates/decision-gate-store.ts#L58-L96)绑定一项任务，仍有活动的受监督执行者时拒绝开门。 | [捕获画面并匹配程序特定提示](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/tmux/tmux.go#L244-L267)。画面变动优先记 Running，静止命中提示时调用 [TapEnter](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L358-L366)，未开 AutoYes 时不发送。否则可能进入 [Ready](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L238-L250)，含义是[可交互](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L18-L29)。 |
| 谁判定完成？ | [校验任务归属、重复和冲突尝试](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/worker-report-settlement.ts#L79-L154)后，[更新尝试与任务](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/worker-report-settlement.ts#L169-L204)。成功会[推进依赖](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/attempt-task-settlement.ts#L34-L48)。按[文档](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L59-L72)，测试跑完且发现缺陷也可报告成功。 | [列表图标](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/ui/list.go#L129-L165)反映运行、可交互、暂停等状态和行数。所查路径没有携带特定版本测试结论或人的验收记录。 |
| 什么先处理？ | 文档的[默认收件顺序](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L133-L136)是先到先取。[提醒策略](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/attention/agent-attention-policy.ts#L64-L96)另行过滤静音、只给协调者、机器人负责的消息。队列顺序与是否打扰人是两个判断。 | [J/K 移动实例](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/keys/keys.go#L42-L56)并[保存顺序](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L754-L769)。用户可手排，所查入口没有按阻塞人数自动排序。 |

| 问题 | Orca | Claude Squad |
| --- | --- | --- |
| 结果与差异怎么读？ | [按 Dispatch 查看输出](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L74-L86)是文档路径。另一路[分支差异](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/git/source-control/comparisons/branch-diff.ts#L13-L74)用 merge base、head OID 和新旧路径读两个文件版本。异常分支可返回两侧空文本，单看空白无法证明无改动。 | 列表看增删，选中看[差异面板](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/ui/diff.go#L43-L95)。工作树与基线提交比较，[全文和摘要](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/diff.go#L25-L74)均对新文件做意向添加，看到的是当前工作树。 |
| 怎样回到现场？ | 任务链接走下图的最新尝试。另一个[执行者入口](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/lib/open-orchestration-worker.ts#L57-L104)可按聊天或 Dispatch 打开，终端消失时尝试[本地只读日志](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/lib/open-orchestration-worker.ts#L106-L137)，再退至能确认主机的工作区或提示不可用。 | [Enter 检查存活并连接](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L779-L811)，在差异页经[当前选中项](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/ui/list.go#L306-L309)进入原终端，[Ctrl-Q 脱离](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/tmux/tmux.go#L330-L343)。两项目的这些入口都不能证明可还原外部草稿的选区与焦点。 |
| 已受理后断线怎么办？ | [文档区分失联、退出和资源销毁](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/docs/site/content/docs/cli/orchestration.mdx#L201-L207)。旧终端恢复分支在[确认缺失时结束该尝试](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/worker-dispatch/worker-terminal-recovery.ts#L40-L97)。无其他活动尝试才可能[重新可派或失败](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/task-dispatch-reconciliation.ts#L57-L81)。重新可派仍缺少原进程已停止的证明。 | 捕获错误与静止且未识别提示都给出两个假值。运行中[轮询回写](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L238-L260)可能显示 Ready，Enter 却[因终端已死直接返回](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L779-L786)。重开时另走 Paused 路径。此处为推断。 |
| 重发与新尝试如何区分？ | [回执表](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/mutation-receipts/mutation-receipt-store.ts#L51-L95)按调用方指纹和请求号查重，方法或内容摘要变化则拒绝。只许回放时缺记录也拒绝。[主动重试](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/tasks/task-start-claim.ts#L70-L108)还要核对上次尝试、终态和失败次数。 | 带提示词创建时先[保存实例再尝试发送](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L304-L335)。[写入文本和回车分两步](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L631-L650)。回调在发送报错后也会清空内存中的提示词，该段看不到用请求号核对是否受理的逻辑。 |
| 并发争用怎么办？ | [终端占用检查](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/worker-dispatch/worker-terminal-claim.ts#L40-L57)挡住另一份派发占用同一终端。决策门[只接受首个回答](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/decision-gates/decision-gate-store.ts#L105-L131)，相同答案可重放，不同答案冲突。解除后仍检查依赖。 | [tmux 名称](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/tmux/tmux.go#L66-L102)从标题去掉空白并把点改为下划线。在同一 tmux 服务上，即使仓库不同，`a.b` 与 `a_b` 也可能撞名，已有同名会拒绝启动。 |
| 扩大规模要维护什么？ | [按主机和会话共享数据](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/lib/orchestration-session-workers.ts#L14-L45)，有可见订阅者和运行中执行者才[定时轮询并合并在途读取](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/lib/orchestration-session-workers.ts#L88-L130)。回执有[一万行、三十天等阈值](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/mutation-receipts/mutation-receipt-capacity.ts#L4-L12)，[清理已完成项后仍满则拒绝写入](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/mutation-receipts/mutation-receipt-capacity.ts#L53-L78)。长期维护要处理旧记录淘汰和悬而未决的请求。 | [普通新建入口](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L641-L660)限制 [10 个实例](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L24)。每轮[睡眠 500 毫秒再并发采集](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L932-L981)，等最慢一项后才排下一轮。活跃 N 项约有 N 次画面采集和 N 组 Git 操作。摘要减少正文量，未消除每树的访问。此为代码估算，未跑压测。 |

## 从界面追到实现

### Orca · 在旧输出里点任务编号

```text
终端里的 task_demo → Open task terminal → 选择本地或指定运行环境
    → orchestration.dispatchShow(task_demo) → 查该任务最后插入的 Dispatch
        ├─ 没有执行者句柄 → 抛错 → 此链接处理器只写警告
        └─ 有句柄 → 渲染进程能定位 → 显示工作树，激活标签页和窗格
                   └─ 无法定位 → 请求宿主 terminal.focus → 核对连接与导航结果
```

1. [识别并激活任务链接](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/components/terminal-pane/links/handles/terminal-handle-links.ts#L183-L229)。处理器按[点击当时的运行环境](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/components/terminal-pane/links/handles/terminal-handle-links.ts#L250-L268)调用 [focusRuntimeOrchestrationTask](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/components/terminal-pane/links/handles/terminal-orchestration-task-links.ts#L50-L71)，传的是任务号。
2. [dispatchShow](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/runs/dispatch-methods.ts#L254-L266) 从运行时数据库[取该任务最后插入的一条记录](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/dispatch-context-store.ts#L131-L151)，没有过滤状态。旁边按 Dispatch ID 取记录的函数才指定某一次。两者也不同于[只查活动尝试](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/orchestration/db/dispatch-context/task-dispatch-reconciliation.ts#L5-L14)。
3. [渲染端定位成功](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/renderer/src/components/terminal-pane/links/handles/terminal-handle-links.ts#L136-L155)就切换工作树、标签页和窗格。否则走宿主路径。在有 PTY 的分支，[断开会报错，并发导航会合并](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/terminal/focus/focus-terminal.ts#L46-L70)，[宿主还需确认已显示](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/terminal/focus/focus-terminal.ts#L86-L104)。这条链接失败时不能假设自动打开日志，另一个执行者入口才有前表的回退逻辑。

**局部实测 · SQLite 3.51.0。** 从固定提交的 `getDispatchContext` 取出查询，直接对内存表 `dispatch_contexts(task_id, id, assignee_handle, status)` 执行。按下表顺序改变数据，每步用 `task_demo` 查一次。未运行 TypeScript 包装、RPC、导航或完整迁移。

| 合成操作 | 实际返回 |
| --- | --- |
| 空表 | 无记录 |
| 插入 task_demo 的 B，句柄 term-b，状态 failed | B |
| 再插入同任务 C，句柄 term-c，状态 dispatched，随后给另一任务插入 D | C |
| 将 C 改为 completed | 仍是 C |

这里用 B、C 简记两次尝试，分别检查版本 B、C。实际一次尝试可能产出多个版本。这个跳转符合“找当前执行者”的意图。若用它回看 B 的结论，重试就会改变落点。

**创建方向的交叉核对。** [CLI 解析工作树和重试选项](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/cli/orchestration/workers/worker-launch-handler.ts#L54-L103) → [运行时区分本地与跨机启动](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/worker-start-method.ts#L86-L125) → [本地建立派发](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start.ts#L129-L154) → 新树分支[传入任务与 Run](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-start-agent-placement.ts#L179-L202) → [记录创建结果、工作树 ID 和残留资源](https://github.com/stablyai/orca/blob/98bb6c116ee9f2844960515b787a1bfa1e281056/src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-worktree-creation.ts#L201-L224)。这里先有派发，再出现工作树和终端，所以启动中断也有值得保留的事实。

### Claude Squad · 新建一项，查看差异后回到终端

```text
n → 当前目录的新实例 → 输入标题并回车 → Loading → 后台 Start(true)
    → 选择或创建分支与工作树 → 在工作树启动 tmux → 回调选中、保存实例
    → 后台采集画面和差异 → 列表增删数 → Tab 切到 Diff
        └─ Enter → 检查选中项与 tmux → 连接原终端 → Ctrl-Q 脱离
```

1. [按键映射](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/keys/keys.go#L42-L56)把 `n` 交给[创建入口](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L641-L660)。普通命名[回车后后台启动](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L415-L447)，[Start 选择分支](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L212-L234)。走新分支时[记录当时 HEAD 并创建工作树](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/worktree_ops.go#L92-L112)。
2. [先准备树再启动 tmux](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L264-L283)，命令把[工作目录设为新树](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/tmux/tmux.go#L93-L104)。成功[回调重新选中该实例](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L304-L335)并[序列化已启动项](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/storage.go#L56-L73)。推断上，启动期间若用户已换行，回调可能改变其选择。
3. [后台按选中与否计算全文或摘要](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L954-L980)，经[实例方法](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L600-L618)调用 Git。`Tab` 触发[切页](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L673-L676)和[选中项刷新](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L817-L835)，[仅 Diff 页接收差异](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/ui/tabbed_window.go#L102-L119)。在该页按 Enter 经前表路径[接入实例](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/instance.go#L368-L373)。连接的是工作现场，无法据此证明原任务已完成。

## 可复现的失败反例 · 只想扫一眼，却改了写入者的索引

**假设**　后台汇总另一个会话的增删行数，索引应保持原样。Claude Squad 的[未选中实例路径](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/app/app.go#L964-L978)也会调用[意向添加](https://github.com/smtg-ai/claude-squad/blob/ce1ffb4392b01f38e2c4599c7c84d2a93973b138/session/git/diff.go#L57-L70)。它让新文件进入差异统计。如果照搬到 Work，用户即使没有打开这一项，写入者观察到的文件状态也会改变。

在本工作树根目录运行，脚本只操作自建临时仓库，无网络、无第三方依赖。

```sh
python3 engineering/p0/E/check_preview.py
```

| 步骤 | 实测结果（Git 2.50.1） |
| --- | --- |
| 新建一行未跟踪文件，只查差异和未跟踪清单 | 普通差异为空，清单能找到文件。索引为零项。 |
| 执行 `git add -N .` 后再取摘要 | 计入 +1 / -0。状态从 `?? draft.txt` 变为 ` A draft.txt`，索引新增一个意向条目，文件内容未暂存。 |
| 重复意向添加 | 条目仍在，HEAD 与文件内容未变。重复没有撤销首次写入。 |

脚本退出零表示**成功复现风险**。Work 若提供只读预览，同一场景应像对照组，能列出新文件，前后索引条目一致。未测并发写锁或真实客户端刷新时序。

## 对 Work 的三项取舍

1. **把“看报告”和“去现场”分开（00、01、02）。** 前者固定项目标识、委托、尝试、产物版本和证据，后者按执行环境、会话与当前可用位置重新定位。借用 Orca 的按需定位和 Claude Squad 的摘要先行，舍弃依赖标题或当前分支反推历史。代价是额外保存锚点和处理失效。两个“前端”须先辨认，旧现场消失时保留获准的报告，临时查看结束要能回到“如果两个会话都在等……”的原选区。
2. **按谁能解除阻塞组织提醒（01、02）。** 借用 Orca 对协调者、权限和后台等待的区分。把同版 C、同一选择的两份相反意见放在一个问题下，各自保留来源和退回入口。只合并确认属于同一问题的记录，不按标题、未读数或终端静止合并。代价是记录问题与多份报告的关系，并允许拆开误合并。退回一份不能抹掉另一份，采纳 C 后迟到的 B 测试只归 B。
3. **让核对和预览保持只读（00、02、03）。** 受理后断线保留“未知”、原请求号和最近一次证据，先查原回执。查不到时允许手选报告，不自动派发第二次。参考 Orca 的请求查重和显式重试，舍弃靠画面推断成功、用意向添加补齐差异的做法。未跟踪文件单列，读取失败明确显示。代价是须保留查重记录，有时还要人确认是否另开一次。验收时应同时看到新增执行次数为零、原索引无变化。

以上是对[共同场景](../../FIRST-WAVE.md)和[返回草稿要求](../../../design/EXPERIENCE.md)的建议。Work 的 [Run](../../../design/CONTEXT.md) 指一次执行尝试，语义更接近 Orca 的 Dispatch。这里不引入新的公共契约，也不推断任何客户端协议权限。
