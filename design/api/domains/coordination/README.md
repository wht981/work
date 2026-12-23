# P1-G · 谁提出复核，报告交给谁

[#45](https://github.com/wht981/work/issues/45) · [Epic #40](https://github.com/wht981/work/issues/40) · 模块 03、13 · **候选设计** · [字段与引用](contract.json) · [离线演练](check.py)

## 先试同一份 C 版报告

在工作树根目录运行。只需 Python 3.9+ 标准库。第二条还从本地 Git 读取固定提交，缺对象会报错，禁止自动下载。

```sh
python3 -I -B design/api/domains/coordination/check.py
python3 -I -B design/api/domains/coordination/check.py --sources
```

在设计 Chat **W** 写到半句，请 Codex 改稿，再请 OpenCode 独立复核。B1 使用 S1，B2 首次派发时新建 S2。两次派发各登记一个 Run。只给 S2 经批准的 C 版、问题和只读约束，不传 S1 结论、未发草稿、私有记忆或目录权限。W 默认目标一直是 S1。

| 你看到的变化 | 成功路径 | 回传断线后重开 |
| --- | --- | --- |
| 复核已受理 | 仍在等报告 | 仍在等报告 |
| 完成证据已核实 | 直接打开 OpenCode 原报告，核对 C 版和来源 | 同样能打开原报告 |
| Codex 仍等这次工具调用 | 向原通道回传一次，收到确认，B1 内继续 | 发出一次却丢了确认，B1 随后结束，仍显示“是否收到待核对” |
| 重复报告、规则再次触发 | 不重复交还，不启动分析 | 同一规则重放或更换触发号均不补送、不另起分析。主动核对一次后仍未知，撤读权后再点不查询 |
| 返回原处 | 1 Chat、2 Session、2 Run、2 次模型派发 | 同样的计数。仍是论文第 7 版、原半句和反向选区 |

分别运行 `check.py Checks.test_returns` 与 `check.py Checks.test_lost_tool_ack_then_rule_replay` 可定位这两条路径。计数涵盖改稿和复核，原工具交还单计。模拟只检查 Work 可观察事实，不保证对端恰好接收一次。

## 哪些可以依赖

| 层次 | 依据与边界 |
| --- | --- |
| 已确认 | [共同用语](../../../../design/CONTEXT.md)、[ADR 0002](../../../../engineering/decisions/0002-local-handoff.md)、[ADR 0007](../../../../engineering/decisions/0007-backend-boundaries.md)。核心单写，Director 只提议，本人保留决定权。手选报告和无许可均零启动、零派发。失联不自动重试 |
| 候选 | [八域工作单](../../../../engineering/API-DESIGN.md) 与 #38 固定稿。下文的角色键、提议生命周期、回传与分叉均用于评审。清单只供静态对照 |
| 已实现 | 只读核对 #13 `aee9452f84f7c0d8e9968096660c258853b4c0bc` 的 `contracts/API.md`。桌面 v1 的 read、select_report、save、finish 仅支持本地交接。没有据此声明任何 03、13 命令已实现 |
| 实接 | 无。没有接入客户端、模型、账户、文件或计费服务。下述授权、连接、时钟、重开与并发均为合成输入或设计条件 |

初版业务基线与规范为 `d34c291c9f7fc1a3e22cd9d0001403e84526adb8`。交还查询修订按主线规范 `7baac52014ce71dcdb094d1f1c76e681f867b6c8` 核对，不改变初版业务基线。在 #38 `9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0` 的 `design/api/v0.1/` 对照 README、CATALOG、OBJECTS、LIFECYCLE、COORDINATION、DOMAIN、MESSAGING、CAPABILITIES、COMPATIBILITY 和 SCENARIOS。目标是细化边界，未合入该分支。

## 03 · 身份、配置和记忆

[清单](contract.json) 的 exports 列出所有字段和类型。id 为档案内带对象种类的稳定不透明引用，禁止空串、复用或按名称推断。Ref 指有权解析的引用，须能核对所属档案、用途、来源及冻结版本。引用本身不给读权。integer 为非负安全整数，存量修订和配置版本从 1 开始。timestamp 采用 UTC 时间点，以核心时钟判断，到期瞬间失效。数组去重，缺少可选值表示未指定，不能解作任意范围。名称、职责、理由和影响去除首尾空白后不能为空。

| 对象 | 身份与约束 | 谁能改变 |
| --- | --- | --- |
| User、Team | 人来自已核实的本地身份。Team.ownerId 指管理人。人和 Bot 都可以加入多个团队、参与多个 Chat。普通 Chat 可以没有 Bot、Task 和 Session | 人的身份由宿主核实，本域无冒充或登录操作。团队由有管理权的人维护 |
| Participation | 键为 subjectKind（User 或 Bot）、subjectId、containerKind（Team、Chat 或 Project）、containerId。present 为假时保留关系修订，防止旧窗口重新加入 | 核对双方和容器管理权。仅改变参与资格，历史可见范围另验。项目参与由 03 唯一维护，01 只读投影。TaskLink 归 07 |
| Bot、BotConfig | ownerId 指管理人，稳定 id 与显示名、技能、账户分开。Bot.revision 覆盖改名、配置与启停。每次内容变更追加不可变的 (botId, version)，configVersion 指当前版。duty 表示职责，skillRefs 固定技能版本，tools 只列需求，默认 modelRef 要能在所选 harnessId 下解释 | 管理者可改配置。换模型仍是原 Bot，复制配置另建身份，不复制记忆。原运行保留当时配置。配置不授予工具或费用权限 |
| BotMemory | 单条记忆按 id 修订，绑定 botId、版本化 sourceRef、scopeRef、到期时间及可撤回 contentRef。只读来源、记忆和用途范围的交集 | 明确获准者才能保存、纠正、删除。聊天不自动入记忆。删除或撤源立即禁止读取和派生使用，清理索引与缓存，只留合法的失效出处。不能承诺删除已送达的外部副本 |

**项目参与的单一写入点。** 03 的 SetParticipation 只接受 User 或 Bot 与 Team、Chat、Project 六种组合。01 的 SetProjectLink 仅写项目与 Chat、Task、Source 的组织关系，不能写入人或 Bot。比如把 Bot R 加入 Project P，项目列表按权读取同一条 Participation，不另建 ProjectLink。R 仍未负责 P 下任何 Task，也未获文件权。项目修订与关系修订分别核对，容器删除后不显示孤立关系，清理须由 03 按影响预览处理。解除参与不改 TaskLink。跨域边界见反馈 `44-45-project-membership`。

**启停与删除。** 创建后 enabled。disabled 禁止新派发和触发，暂停该 Bot 的协调角色，列出缺接手者的任务，保留在途 Run 及待办。重新启用沿用身份，重验配置、角色和许可，旧建议失效，不补发积压请求。先停用，再预览职责、自动化、记忆与在途影响。解除角色、处理未结事项且影响修订未变后才可 deleted。删除不可复活，历史只显示合法出处，不能再从历史读出被删内容。停止运行、交接责任、清理外部资源均须单独操作。

## 13 · 角色和提议

**Director** 以 (userId, scopeRef) 唯一定位一个服务范围。可空缺，也可由同一个 Bot 服务不同范围。任命要求本人选择已启用 Bot 和有效截止时间，退出时同时清空 botId、expiresAt。换任、解除、启停使旧角色修订失效。范围交叠时明确选定，禁止自动扩大范围。换任不复制私人记忆、旧许可或责任。没有现任时仍能从 Chat 和 Task 直接查原记录。

**CoordinationProposal** 指一份有期限的建议。originKind 取 tool、director、flow 或 local，originRef 来自可信来源记录，页面不能指定发起 Run。按 Bot 提议时 botId 与 configVersion 成对出现，依赖 Director 时还须匹配 directorRevision、服务对象与范围。chatId、taskId 分别可缺，不能据其中一个推导另一个。reason、impact、asOf 与 evidenceRefs 说明理由、影响和截至时点，证据不足时写 uncertainty 并停在澄清。事实过期或来源撤回后隐藏越权内容。

**CoordinationStep** 只表达候选步骤。stepIds 可为空，适用于澄清或只读提示。每一步只属于一份提议，purpose 指明动作，targetRef 冻结目标和路线，inputRefs 只列获准的版本化引用，returnScopeRef 限交还对象、渠道和范围，limitRef 指向逐步与全链额度，期限不超过提议。after 限同一提议的步骤，拒绝缺失、自指和环。可先列依赖和产物条件，取得实际版本后重新预览，不能用受理回执填产物。没有具体目标、版本或限额时禁发。仅保存建议不建立 Task、不启动模型。

**DirectorInvitation** 以 (proposalId, userId) 单独修订。本人可静音或设最早提醒时间。只对当前可见、未解决且到时的建议提示，同一修订不反复打断。暂缓的 DecisionPoint、静音、已过期或积压超过本人约定时显示“此刻无需打扰”。不替人暂缓或验收，提议仍可按权查阅。用户可直接查对立依据，保持原分歧。

### 操作、结果和事件

ReadCoordination 为 read/read。其余操作均为 write/write，仅改本地事实。核心从可信会话取得主体，逐次验证动作、对象、用途、版本、有效期和撤销。管理、来源读取、披露、执行、核对和审批互不授予。所有写入带 requestId 与 expectedRevision。创建用 0，修改用表内对应对象的当前修订。

| 操作 | 专用输入与条件 | 交还与变化 |
| --- | --- | --- |
| ReadCoordination | scopeRef、view、可选 targetRef 和 pageRef。view 取 participants、config、memory、impact、director、proposals、invitations | 返回裁剪后的记录、来源、截至时间、缺口和允许操作。按更新时间和稳定键分页，过期页重读。impact 包含删除影响引用。无外查 |
| SaveBot、SaveTeam | 可选原 id、名称。Bot 另给 configRef 指向核实过的配置草案。创建时由核心绑定管理人 | 新对象或更新后的修订，Bot 另返配置版本。配置引用无效或模型无归属则拒绝 |
| ChangeBotState | botId、目标 state，删除须给对应预览 impactRef | 返回 Bot 修订和未结影响。遗漏或过期预览须重读，仍有未处理责任时拒绝删除 |
| SetParticipation | 双端种类与引用、present、containerRevision，分别比较容器与该端点组合修订 | 返回该关系及修订。同值不重复建边，不能改 TaskLink |
| ChangeBotMemory | botId、operation 取 save、correct、delete。新建省 memoryId，纠正和删除必填。前两者用 draftRef 指定来源、内容、范围与保留期限，删除不传正文 | 返回记忆引用和新修订，删除后只返回允许的失效记录。过期、来源失效或超范围拒绝读取与新增 |
| SetDirector | 本人 userId、scopeRef，按角色键修订任命、换任或解除 | 返回角色修订和受影响建议。旧角色不可继续协调，待办归原对象 |
| ProposeCoordination | draftRef 固定提议内容与步骤。新建用 0，澄清后用 supersedesId 和旧提议修订 | 返回 open 新提议。取代时原提议原子变 stale，保留历史。无来源的执行要求退回澄清 |
| SelectCoordination | proposalId、choice 为 select 或 withdraw，本人操作 | open → selected，或 open / selected → withdrawn。只确认方案或取消待办步骤。失效则转 stale。终态重新提议须新 id，已派发尝试不随之取消 |
| SetInvitation | proposalId、notBefore、muted，比较本人邀请修订 | 返回新邀请及下次可提示条件。缺读权不返回目标信息，不动决定与草稿 |

同档案内先核身份与读权，再比较去重记录。相同主体、操作、requestId 和冻结内容（含预期修订）只返回原结果的当前可见部分。同号换参报 conflict，旧窗口报 stale，保留输入并重读。无权或不可见统一 denied，引用缺失或歧义需 clarify，失效为 expired，资源占用为 busy。写失败整笔回滚，传输中断先重读，不能凭超时推断失败。上述名称仅为候选结果类别。

核心在一个事务中保存变更、去重记录和事实事件。03 发 ParticipantChanged（kind 和 targetRef 定位人、团队、Bot、参与键或记忆），任命变化发 DirectorChanged，建议变化发 CoordinationChanged，邀请变化发 InvitationChanged。每项含 eventId、所属键、revision、at，不广播正文。无变化不新增事件。时间到期即使没有通知也须拒绝，首次落账失效时再发一次变化。14 按权限分发，重复事件忽略、旧修订不回退、跳号重读快照。撤权停止推送和补读，订阅不启动执行。

## 跨环境协作的逐步判断

### 谁提出，谁提供输入

| 路径 | 可核实的发起依据 | 复核依赖 | 本例累计模型 Run / 派发 |
| --- | --- | --- | --- |
| B 当前环境 | B1 经受信工具提议 B2，核对账户、连接代次、原生调用和运行归属 | B1 的 C 版 | 2 / 2 |
| C Director | 现任 Bot 的 C0 同时提议 C1 和 C2，两者的 parentRunId 均是 C0 | C2 等 C1 的 C 版 | 3 / 3 |
| D 显式步骤 | 本人确认的流程，或核实规则版本、本次触发和步骤。D1、D2 均无父 Run | D2 等 D1 的 C 版 | 2 / 2 |

本地规则只整理已有事实时无 C0。普通回复中的“请复核”、自报 Run 编号和文本相似均不能建链。用户阅读建议后自行发起，建议只作出处。发起方、产物依赖、原消息、重试关系和批准人分别查证。Run 的直接父项最多一个，审批、流式片段或原工具回传不计独立模型 Run。另派汇总或独立的环境创建操作按实际新增尝试单计。

### 按顺序检查一次临时复核

1. **预览。** 03 核实可选 Bot 和配置，13 保留建议理由、缺口、时效和依赖。04 读 W、消息与目标修订，08 提供 SessionRoute、能力版本、隔离差异和到期时间。列明拟接收人、账户、环境、模型、工作范围、只读工具、输入版本、选段、费用和交还范围。只选目标不建线程。无法限制全局记忆、旧线程、工具或文件范围时拒绝独立复核，保留原稿。
2. **核权。** 来源读权、向接收方披露、目标接收范围和执行许可分别检查。09 校验主体、目标、授权修订、能力、实际版本、线程写权、费用限额和有效期。需要批准时停在原预览，不登记新 Run。用户选中提议、加入团队或担任 Director 都不能自批。禁止悄悄换环境、增加规划模型或将建议解释为外部命令。
3. **限制链条。** 核心沿可信发起链和步骤依赖检查自指、循环和缺失节点。对同一根委托按动作、实际目标、产物和用途识别回到祖先的委托，切换 Bot 或 API 标识不重置计数。限制深度、累计尝试次数、总成本和截止时间。并行兄弟共享剩余额度，登记前在同一事务预留可约束的费用上限和一次额度，不能透支。未明耗用保留预留，确证未花部分才可结算，次数不自动返还。超限、无法计量或存在未知重叠时暂停对应步骤并说明原因。失败不撤销已交付的稿件。
4. **去重与登记。** 10 将可信工具调用（原 Run、连接、调用、步骤）或显式流程（操作者、规则修订、触发、步骤）映射到稳定 requestId。冻结来源、内容、版本、目标、预算、返回范围与去向。同键同输入只读原尝试，换内容冲突，跨路径重复意图待澄清。10 在一笔事务中核销单次许可、占写权、记新建意图和 Run。事务失败不申请实例。提交后发出前再查权限、能力及连接。确证零发才记 not_sent 并释放占用，重试需新许可和新标识。可能已发则 unknown，只能获准后针对原尝试主动只读核对，每次至多一次，撤权或过期零查询。
5. **绑定与交付。** 08 取得独立且唯一的新身份才把 S2 绑定到 W，默认 S1 不变。返回旧身份、冲突或无凭据时隔离待查，禁止再建。10 的受理回执仅表示接手。11 核对 B2、C 版、来源事件、报告和完成依据，按读权直接展示。若当前稿已到 D，仍只标 C。重复事件不新增报告，同事件异内容暂停核对。撤销报告读权立即隐藏正文，撤销回传权不影响独立获准的人读。验收留给 12。
6. **原通道交还。** 10 只在 B1 仍等同一调用、连接代次可证且版本和返回披露许可都有效时，通过 ReturnToolResult 交还获准内容或引用。按原调用预占唯一交还位置，绑定 B2、交付和版本。只返回过受理号、原调用已结束、连接已换代或失联时只留报告，不能向旧运行追加。发出后丢确认时保留 ToolReturn 未知，展示成功不代表模型收到。只能在有专门可核实的只读能力和权限时核对原交还，普通 Run 的受理回执无法证明交还成功。不支持时继续未知。断线、重开、重放、换路径均不补送。
7. **另起分析。** 原调用已结束且未交还时，只有本人明确要求或事先明确授权的规则，才可针对指定报告重新核权，检查 S1 归属、空闲、披露、版本与预算。新动作 B3 由人或规则发起，引用 B2 的交付。B3 计入第三次派发。相同规则触发重放仍是三次。同一分析已送达、接收未知、目标占用、未授权、旧版本均不派发。确有不同目的时须另作预览，不能借机接管未知尝试。
8. **长期跟进。** 本人显式选择从报告处分叉，04 预览源 Chat、消息截止点、接收 Chat 和获准片段。06 核实引用，08 判断分叉精度，09、10 另验披露和执行。获准后新 Chat 用独立 S3，S2、B2、草稿、责任和许可全留 W。不能精确分叉则停止，允许另行确认空白 Chat 或最小交接。已建 Chat 与 Session 待核实可同时成立，丢回执不重建。示例只计模型派发，分叉本身不派分析。两边后续不自动同步。

### 原调用已结束，还能查什么

B1 已结束，B2 的 C 版报告可读，但原工具回传丢了确认。此时“对方接手了吗”和“工具收到报告了吗”查的是两条不同记录。对照 #43 `6d82f9e04825654d82879b42ebf7492dc7fb4ad7` 与 relay `43-45-return-query`，以下两项均归 10。13 只提出核对意图。

| 主动操作 | 定位依据 | 能证明的事实 |
| --- | --- | --- |
| ReconcileRun | requestId、runId、Run 的 expectedRevision | 只核对原执行尝试。B1 受理或终结、B2 完成以及人已打开报告均无法证明工具收到 |
| ReconcileToolReturn | requestId、returnId、ToolReturn 的 expectedRevision | 只核对该次交还。核心按 returnId 恢复等待方 runId、callId、原 routeId（含连接代次）、reviewRunId、deliveryId 和 version。窗口不能指定替代通道 |

两项均需各自有效的 external_read 权限。交还为 unknown 时，由人主动核对，每个标识先登记再至多查一次。原 Run 可以已结束。只允许经核实无执行副作用的专用读路径。缺能力、原通道归属不可证、修订过期、已收到、失权或许可到期均零查询。没有本地读权时连旧结果也不返回。重开后同号同参只读，同号换参冲突。旧端只有 ReconcileRun 时保留未知，禁止用它替代交还核对。

只有可信的接收证明与冻结的六项依据全部匹配，才把交还从 unknown 更新为 received，交还修订递增一次。证据缺失或错配保持未知。核对不改 Run、写权、默认目标或报告，不恢复原调用，不补送，不另派分析。离线复跑以下三例，第一例一次主动查询后重放、撤权均零新增查询，第二例逐项换错依据再给出正确证明，第三例覆盖失权、过期、缺能力和归属不明。

```sh
python3 -I -B design/api/domains/coordination/check.py Checks.test_lost_tool_ack_then_rule_replay Checks.test_reconcile_tool_return Checks.test_return_query_requires_live_authority
```

### 与其他领域的接缝

清单 imports 仅列本域消费的字段和操作。requires 为空，管理本地身份、记忆和角色可以独立进行。下列需要外域事实的具体操作缺一项就停止该步骤。只从所属域取得有效判断，不能据引用猜测权限。

| 对照方 | 本域读取与使用 | 仍由对方处理 |
| --- | --- | --- |
| C #41、D #42 | Chat、Message 冻结来源和目标修订，Harness、Session、SessionRoute、HarnessCapabilities 核实归属、选择和能力 | 04/05 管默认目标和返回现场，08 核实原生隔离和路由。选择不派发 |
| E #43 | ExecutionScope 限额与有效期，Run、Receipt、ToolReturn 归属和版本。对应动作 SubmitRun 为 dispatch/execute，ReconcileRun 与 ReconcileToolReturn 各为 query/external_read，ReturnToolResult 为 disclose/disclose | 09、10 负责审批、派发、核对与原通道交还。13 无直达执行器的接口 |
| F #44 | Project 验容器，Task 与 TaskLink 识别暂停和负责缺口 | 01/02/07 管项目组织、任务、相关与负责。参与不推导接手 |
| H #46、I #47 | Reference 固定片段，Delivery、Report、DecisionPoint、Decision 分别定位交付、可见原文、待判断对象及有效决定 | 06 撤源，11/12 核实依据、适用版本和验收。提醒不能改写结论 |
| J #48 | 只发布本域四类事实事件，按所属键和修订重读 | 14 管游标、推送及跨入口查询，不以订阅自动刷新外部来源 |

## 兼容与复验

保留桌面 v1 四命令。旧页面配新核心只收原字段，严格解码端不加陌生字段。新页面配旧核心保留已支持的本地交接，隐藏协调写入。未知版本、枚举、作用域、配置版本或缺失能力时，只显示可核实的获准事实，缺少回传能力可直接看报告。旧 Agent、同名选项、原生角色不补造 Bot。缺来源显示未知，不能标为人主动发起。

正式采用需另获授权、另评 ADR 和迁移恢复。先升级核心并提供兼容入口，再切换消费者。保留旧入口直至新旧组合验证且获准移除。回退先停协调新增动作，保留尝试、交还状态、版本和去重键，恢复后按原标识核对。禁止回退到跨 Chat 共写或重放。未改 IPC、存储或产品。

- **本域演练**覆盖身份和角色换任、记忆范围、项目参与、提议来源、双重触发、配额与循环、隔离、交还、断线重开及分叉。Trace 只模拟一份稿件、一次复核和一轮分析。深拷贝模拟重开，串行交错模拟重复提交，分叉只检查身份与归属。没有证明真实事务、调度公平性、跨进程去重或原生隔离。
- **固定来源复核**通过 `--sources` 比较 #38 的 13 行发起与 11 行交还预期，并从 #9 `9ab0a44ac8db72c582817d863c88cae1ae0a1e90` 的 `engineering/p0/D/collab/chat.js` 只读提取十情景。逐项比 ID、发、查、结果与 #38 表格。普通情景为无协调的计数对照，不运行 #9 页面或 #13 核心。
- **交接**在根目录执行 `git work api --peers` 查看当前提交组合。静态通过只说明清单对齐。重验时重点对照原工具等待证据、交还未知的恢复、项目参与唯一写入点和报告撤权。实际验证记录见[任务交接](../../../../engineering/tasks/research/45-api-coordination.json)。
- **待本人决定**沿用 #38 两项。跨环境最少内容保留范围及期限未定，演练仅给必要版本片段。未知尝试何时可由其他执行方接管未定，当前保留未知并禁止自动接管。#25 仍延期，P1-B 仍为候选，未推进 P2。
