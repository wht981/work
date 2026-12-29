# Work 功能地图

从要做的事开始读。[Chat](chat.md) 管对话和消息，[Session](session.md) 管可接续的执行上下文，[Bot](bot.md) 管可选身份、配置和协作。工作范围仍查[阶段分工](../../engineering/STAGES.md)和对应工单。试点属于 [#185](https://github.com/wht981/work/issues/185) 下的 [#186](https://github.com/wht981/work/issues/186)。

[扩展 #187](https://github.com/wht981/work/issues/187) 沿用相同格式，把八个 API 领域的动作映射到十份按用户行为组织的清单。Session 和 Bot 各有自己的清单，一个功能也可能组合多个接口。覆盖数量只描述索引。

| 想了解的行为 | 从这里开始 |
| --- | --- |
| 对话和消息、换环境接续、Bot 选择与配置 | [Chat](chat.md) · [Session](session.md) · [Bot](bot.md) |
| 组织项目、拆任务、交接负责人 | [Project](project.md) |
| 选材料、撤回来源、核对工作位置与 Git | [Files](files.md) |
| 选择可用环境、申请权限、回答审批或停止一轮 | [Harness](harness.md) · [Execution](execution.md) |
| 建团队与处理邀请 | [Coordination](coordination.md) |
| 查看交付、复用证据、退回和纠正 | [Delivery](delivery.md) |
| 查找、订阅或重建视图 | [Events](events.md) |

## 拆分并行工作

先用 `show` 看条目与缺口，用 `board --id 编号 --online` 核对关联工单、PR 和最新证据。如有正在处理的任务，先复用原分工。准备分支时，把拟写的文件或目录交给 `plan`，与本机活跃任务和其他提议一起核对。

```sh
git work lifecycle features plan \
  --line PROJECT-003=core/src/project/ \
  --line FILES-001=core/src/materials/
git work lifecycle features impact --scenario T6 --evidence
```

这两个范围彼此分开，都需要预演 T6。若已有工作树认领了其中的文件，先协调范围。如果再提一条 `--line PROJECT-005=core/src/project/tests/`，它和第一条直接重叠。共同场景只建议一起复验。路径命中可能涉及整个模块，实际读写边界以任务记录为准。

每条用 `功能编号[@工单号]=仓库相对路径`，目录以斜杠结尾。相同标识重复出现即为同一工作线追加路径。同功能的不同工作线要写出各自工单号。相同工单或路径交叠会提示协调。未附工单号时仅比较路径。省略全部 `--line` 仅盘点本机活跃分工。默认试排只读本地，未登记、异机和远端独有的分工需另查。

## 正式派工

`--dispatch` 只做预检。核实回执后、创建工作树和会话前，规划方须用[派工预留](../../engineering/OWNERSHIP.md#派工预留)一次预留整批分支，含独立测试。发生冲突先查原派工，不重复开聊。

适用于规则生效后新领的 `feature/` 任务。存量分支保留原始领取记录，普通重构、基建和文档不加步骤。以下 901、902 为示例工单号。

1. **先查重。** 规划方用 `git work lifecycle features show CHAT-001` 查预期和反例，用 `git work lifecycle features board --id CHAT-001 --online` 查工单与 PR，再按编号和用户行为搜索 GitHub。已有同目标工作就接续原分工。确需建单时按[工单流程](../../engineering/ISSUES.md)取得授权，执行单正文首行独占一行写 `Work-Feature: CHAT-001`。一张执行单只绑定一个主功能。同一功能可以拆给多张工单，各写清验收动作和互不重叠的范围。
2. **整批预检。** 规划方在派发前一次列出全部工作线，单条也走同一入口。先核对产品决定、权限和依赖，再运行下例。

```sh
git work lifecycle features plan --dispatch \
  --line CHAT-001@901=core/src/chat/ \
  --line PROJECT-003@902=core/src/project/
```

预检只读本机分工、最新主线、候选 Issue 与开放 PR。核实输出的关联候选，处理同单、路径冲突或待决定项，再向各线发送工单号、基线、范围和各自的 `--feature-plan` 回执。可加 `--json` 读取 `plan.tickets`。回执用于发现输入变化，不能授权、锁定其他机器或证明已列出所有工作线。

3. **按单领取。** 每条线从该基线创建自己的工作树和分支，例如 `feature/901-create-chat`。在[领取命令](../../engineering/OWNERSHIP.md#领取)中传入原样的 `--scope core/src/chat/` 和 `--feature-plan "$RECEIPT"`，其中 `RECEIPT` 是 901 对应的完整值。领取前主线、工单或范围改变就重新预检。离线准备仍须联网领取。
4. **按实际变化交付。** 核对 `git work lifecycle features current` 命中的条目，复跑主场景与有关反例。给原 `finish` 追加 `--feature-check 'CHAT-001=core/src/chat/tests.rs | 实际复跑步骤和结果'`，替换为本次文件和实测事实。保留原有证据、风险及模块边界要求。工具把可能受影响的功能与复验摘要写入本分支的任务记录。代码、验收条件或复验依据变化时，重跑再交付。推送与 CI 从提交重新核对，PR 检查再查工单首行。独立复核、真实试用和本人验收分别保留。

用 `show CHAT-001 --evidence`、`board`、`impact` 或 `list --issue 901` 查看任务关联。映射来自本机在办记录与 main 中的任务记录，各线无需一起改地图。只更新任务关联不会改写原有产品决定。跨线发现问题仍走 [relay](../../engineering/COLLABORATION.md)。

## 如果我已经点了发送，接着归档了对话呢？

先看 [CHAT-004](chat.md#chat-004--发送后归档对话)。归档会改变对话的可见性。发送尝试有独立身份，核对它时仍须查原尝试。若先归档、再收到消息、最后恢复，现有单测只分别说明归档可恢复及归档后拒收新入站。用户最后能在哪里看到结果，是否会有提醒，仍待决定。

```sh
git work lifecycle features show CHAT-004 --evidence
git work lifecycle features impact --scenario chat.unknown
git work backend context core/src/chat/
```

第一条查看用户目标、禁止的副作用、接口和可复跑的测试位置，同时区分本机 main 里的任务记录和仍在分支上的提交。第二条找可能需要一起预演的活跃分支。第三条按[模块边界](../../engineering/MODULES.md)定位代码。确认问题后沿用 [relay](../../engineering/COLLABORATION.md)，按[组合预演](../../engineering/REHEARSAL.md)固定候选与顺序，由原提出方复验。

再试一次反向推演。新建时能填写标题，后来能否改名？[CHAT-002](chat.md#chat-002--重命名已有对话) 明确保留空缺。[创建与变更契约](../../contracts/src/api/chat.rs)里的 CreateChat 能收 title，ChangeChat 只描述归档、恢复、删除。日后新增改名动作时，先核对旧窗口晚提交、自动标题和重开，再把真实检查补到该条目。

## 按需查，不另填进度

| 时机 | 入口 | 查到什么 |
| --- | --- | --- |
| 看功能仪表盘 | `git work lifecycle features board` | 按功能展示主线记录、待核分支、具名测试、CI、审查、反馈、真实环境实测及本人决定 |
| 核对单项 | `git work lifecycle features board --id CHAT-004 --online` | 联网只读关联工单和 PR，按版本展开，缺依据时保留未知 |
| 开工前 | `git work lifecycle list --brief --guide --scope core/src/chat/` | 沿用原分工输出。仅命中时追加编号，未排期的延期项不进入提示 |
| 已领取 | `git work lifecycle features current` | 当前分支工单、已领范围、相对共同祖先的文件变化和未跟踪文件 |
| 指定方向 | `git work lifecycle features list session` | 一个领域的条目。也可用 `--module harness`、`--scope core/src/chat/`、`--issue 155`、`--scenario chat.ready` |
| 评估缺项 | `git work lifecycle features gaps` | 待定义、待决定或缺少测试指针的条目，另列八个接口域中未关联的动作 |
| 查看分布 | `git work lifecycle features summary` | 按领域和定义状态计数。不能据此计算完成率 |
| 准备组合复验 | `git work lifecycle features impact --issue 155 --evidence` | 所选条目的共同场景和分支版本。仅按明确关联的活跃工单推荐，不以同目录推定功能冲突 |
| 静态核对 | `git work lifecycle features check` | 编号、字段、模块、工单、接口、原场景和 Rust 测试声明 |

全部子命令支持 `--json`。多个筛选来源取并集，领域先限定范围。`board` 以及显式请求证据的查询才做本机盘点。`--online` 只对 `show` 和 `board` 生效。默认离线，查询不调用模型、不持久化结果。自动提示只读规范版本内的地图与模块索引，不执行任务树里的说明或代码。未合入的地图不会随旧工作树自动生效。

## 一个事实只维护一处

- **功能意图**放在各领域 Markdown。条目以固定编号为准，改名不换号，删除后不复用。定义分为有约定、待定义、待决定、延期。有约定表示已有可引用的局部约束，仍可能缺实现、组合验证和产品选择。延期不计入缺口清单。用户让开发 Agent 夜间工作不构成产品持续运行需求。
- **接口与行为**查[公共 API](../api/v0.1/README.md)、[十个普通对话场景](../api/v0.1/SCENARIOS.md)、[正式契约](../../contracts/src/api/mod.rs)和[运行计划](../../engineering/RUNTIME-PLAN.md)。地图只引用原编号。T0 至 T10 对照 [#166](https://github.com/wht981/work/issues/166) 的场景范围，静态核对只确认编号有效。未合入的矩阵驱动、测试函数存在、模拟调用、真实账户实测须分别核验。
- **分支与版本**复用[生命周期](../../engineering/LIFECYCLE.md)的 inventory 与 evidence。主线任务记录和同名分支当前 HEAD 分开列出。分支可能在 squash 后继续开发。按分支、HEAD、树对象、主线、规范版本和工作树状态核对已有检查。缺证据显示未知或不列，版本不符标过期。远端关闭状态、CI、独立审查、真实接入和本人验收不做推断。
- **具体分工**由 [Issue](../../engineering/ISSUES.md) 和任务记录维护。工单关联仅供定位，不能自动扩大任务范围或产生新权限。地图不写进度百分比、分支 SHA、通过标记、审查意见或本人决定的替代副本。

## 看懂功能仪表盘

与[全仓仪表盘](../../engineering/DASHBOARD.md)共用读取逻辑。默认列出本机 main 的记录数和关联待核分支数。例如 `2/2` 表示两条主线记录和两条待核分支。分子和分母没有完成率含义。用 `--id` 展开单项，用 `--issue`、`--scope`、`--module`、`--scenario` 或领域名筛选。输入来自开发记录，日常不需要额外填报。

- **实现和复验**。按工单关联范围读本机分支、主线历史与 Relay。反馈可能涉及同一工单的其他行为，展开编号回原处核实。目标分支换版本后，旧复验不能为新提交作证。历史关闭、待核和读取失败分列。这里的提醒不能取代 relay gate。
- **具名测试**。已有的 `git work lifecycle check records` 保留原来的检查命令和退出状态，在同一份本地观测中记录已登记 Rust 测试的精确路径和结果，不保存控制台文本。旧观测只有整套结果时不补推单项。默认对照 main 的完整 SHA，候选用 `--at 分支名`。展开单项还能看各待核分支的具名结果。不同提交的测试不拼在一起，squash 前的通过不转给主线。用例通过只证明所列检查的范围。
- **联机核对**。按需取对应 Issue 状态、阻塞数、同库 PR、审查头和工作流。开放 PR 需对应本地主线、分支和精确 HEAD。已合入 PR 按主线任务提交反查并核实 merge commit，历史 CI 只展示当时的检查汇总，审查按原提交核对正文。分支还有后续提交时须另审。接口限流、断线、查无记录均不视为成功。建议先按功能缩小范围再加 `--online`。
- **产品选择**。延期项供查找，未排期。工单关闭、PR 合入、单测通过和同意合并均不能代替真实环境实测与本人试用。仪表盘不签回反馈、不改验收记录，不新增放行条件。

### 怎样带入已经发生的试用

若有明确来源，可由汇总方把已有实测和本人决定导出到仓外普通 JSON 文件。顶层字段为 `format`（固定为 `work-feature-results/1`）和 `records` 数组。每项只含下列字段。没有来源时省略记录。

| 字段 | 取值 |
| --- | --- |
| id | 展开查询时的功能编号 |
| head | 试用产品的完整 40 位提交号，与 `--at` 选择的版本核对 |
| spec | 当时功能条目的摘要，取单项查询输出的“条目摘要”，不可用今天的条目替代旧版 |
| kind 与 result | 真实环境实测用 `live` 加 `pass` 或 `fail`。本人决定用 `human` 加 `accepted`、`returned` 或 `deferred` |
| source | 已核对的原始记录编号，例如试用单号。仅用英文字母、数字、点、井号、横线和下划线，以字母或数字开头，最长 80 字符 |

核实原文、来源与授权后，给 `board` 或 `show` 同时传 `--receipts 仓外绝对路径 --trust-receipts 已核实文件的SHA256`。文件摘要仅确认内容一致，不能认证本人身份。同一类型、功能、版本和条目摘要只取唯一结论。旧提交、旧条目显示过期，重号、缺字段或文件摘要不符拒绝读取。未提供记录显示未知。命令不会从聊天中猜测认可范围。

## 何时更新

修改用户可见行为、发现遗漏或原依据迁移时，在对应条目补一个具体换序反例，核对禁止副作用和原始来源。没有产品行为变化的实现重构无需改地图。新增关联时在已领取范围内修改，未取得范围时按现有协作流程反馈，无需每个 Agent 改同一张表。

沿用现有条目格式，逐行填写十一个字段。产品填[产品目标表](../PRODUCT.md)中的层次名，表示这项功能要帮助谁解决哪类问题。模块用[模块索引](../../tools/git_guard/module_map.json)中的键，接口用领域加动作名，工单使用阶段表中的编号。多值用空格分隔，尚无接口、工单、场景或检查时写 `—`，在缺口中说明。可复跑的 Rust 单测用仓库路径加 `#函数名`，只链接与所列模块一致的唯一测试声明。静态核对不证明测试语义和行为正确。新领域按需在 [catalog.py](../../tools/git_guard/flow/features/catalog.py) 注册，补反例并复用现有测试发现。

候选工具仅在已核对的隔离任务树验证。合入后经规范同步使用上面的命令。未合入前，其他工作树继续走原规则，不手动安装候选。

```sh
python3 -EsB tools/git_guard/lifecycle.py features check
python3 -B tools/git_guard/dashboard --features --id CHAT-004
python3 -EsB tools/git_guard/lifecycle.py features show CHAT-004 --evidence
python3 -EsB -m unittest discover -s tools/git_guard -p test_features.py -v
```

[现有 Git 检查](../../.github/workflows/git-policy.yml)通过 unittest 发现上述测试。重复或坏引用会报错。缺少产品决定、共同场景和未关联动作仅供核对，不增加放行条件。
