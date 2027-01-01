# 阶段编号与推进决定

**每个阶段从 A 开始。** 用 `P阶段号-字母` 标记一项可独立验收的分工，例如 P0-A 做桌面实验，P1-A 搭工程骨架。阶段内从 A 到 Z 顺延，再用 AA、AB，AZ 后接 BA。返工沿用原编号，交付版本用提交 SHA 区分。查旧记录时用工单号对应，保留原分支、目录和父子关系。

[后端开发计划与工单验收](BACKEND-PLAN.md)补充 P1 至 P3 的模块分工和返工条件。

[产品功能地图](../design/features/README.md)按用户操作反查接口、工单与验收缺口。试点 [#186](https://github.com/wht981/work/issues/186)、八域预检 [#187](https://github.com/wht981/work/issues/187) 和[正式派工](../design/features/README.md#正式派工) [#190](https://github.com/wht981/work/issues/190) 属于 [#185](https://github.com/wht981/work/issues/185)，沿用分支盘点和版本证据，不改变阶段条件。

P1-A 交付可运行的本地骨架，P1-B 独立评审公共 API 候选设计。两者可并行，互不阻塞。P1-B 的离线检查只验证设计与情景的一致性，不计入 P1-A 的产品验收，也不增加 P1 → P2 的前置条件。

[Epic #40](https://github.com/wht981/work/issues/40) 聚合 P1-B 与 [P1-C 至 P1-J 的并行设计](API-DESIGN.md)。八域同时起草、分组验收，不要求其他领域先完成。设计验收不开放实现、P2 或外部执行。

[实现 Epic #62](https://github.com/wht981/work/issues/62) 按[实施计划](API-IMPLEMENTATION.md)接续。首批 P1-K 至 M 只做兼容契约和离线工具，不改变 P2 的本人放行条件。

## 什么时候请本人决定

汇总主会话在收到关键交付、出现影响下一步的新证据，或准备追加一轮实验时，先核对下表。**只要能提出下一阶段的具体范围，就把建议和剩余风险交给本人。** 不用等全部工单结束。只有本人明确同意，才按确认范围进入下一阶段。工单依赖、验收、合入和发布授权仍分别核对。

| 转阶段 | 汇总主会话要拿出的证据 | 可以留到后面 |
| --- | --- | --- |
| P0 → P1 | [汇总 #12](https://github.com/wht981/work/issues/12) 给出可试入口，提请本人确认桌面方案与退出行为、第一条使用流程、最少保存的数据与权限边界。#12 完成后才可领取 P1-A | P0-G 至 P0-I 的细节，真实 Codex 接入和进程池参数 |
| P1 → P2 | P1-A 能打开本地交付、查看依据、返回并重开，手选和未授权时零启动、零派发。核实核心单写、版本证据、全量决定恢复、未发与未知分流。后端检查及同一 SHA 阻塞复验通过。各模块从同一已合入提交启动，有共用样例和检查命令 | 各模块的完整功能 |
| P2 → P3 | P2-A 和 P2-B 就绪，可先验收手选报告、暂缓和返回草稿 | 原生复检另等 P2-C 和 P2-D 就绪及本人授权 |
| P3 → P4 | 本人按版本试过多份交付的取舍、退回和重开，明确哪些能力可用于真实工作 | 未验证的路径保留限制，按实际需要再安排 |

汇总时看 `git work relay list`，对每个前置交付运行 `git work relay gate 分支名`，核对评审过的提交与实际合入来源。按[协作流程](COLLABORATION.md)处理待决、失败和旧版复验。阻塞只影响相关路径，其他任务照常进行。

每次汇总先回答三个问题。

1. 建议推进哪一部分，依据是哪一版、哪个可试入口？
2. 哪个选择需要本人决定，暂缓有什么影响，哪些工作仍可继续？
3. 如果继续当前阶段，下一次实验能改变哪个决定，看到什么结果就停止？没有具体问题就停止追加实验，把新想法记为后续候选。

在汇总记录中分开写建议和本人原话，注明适用范围、版本和未决项。未收到决定时按[工单流程](ISSUES.md)标为待本人确认（`status:needs-decision`），只继续已获准且独立的工作。本人暂缓时记下重新提请的条件。范围或依据发生实质变化，再就受影响部分请本人确认。

例如，汇总主会话可以这样提请决定。

> 建议 P1-A 先做手选报告、查看依据、返回原文和重开草稿。三个组件原型继续试验。桌面宿主、这条使用流程和本地保存范围是否可以按本次汇总方案确定？同意且 #12 完成后只推进本地骨架，真实 Codex 调用仍需单独授权。

## 开发会话命名

仅对本项目有分工的开发与审查聊天使用下表。标题为 `阶段编号 · 任务名 #工单号`。末列 `=` 表示采用交付列。独立审查在任务名后加「独立审查」。返工复用原会话和分工，更新版本证据。汇总主会话保留原名，临时咨询及已归档记录不改名。P2-N 是统筹，P2-O 下的 #96 为已完成的测试修复，原审查聊天仍以 #90 为主。P2-S 由汇总主会话执行。后续新增独立分工先登记再创建，不能猜编号。编号不授予接管、发送或合入权限。

1. 用 `git work issues title 97 --live` 从同步的分工表生成标题，核实 GitHub 工单身份、已有阶段前缀和里程碑。审查加 `--review`。离线省略 `--live` 并注明待核对。缺少分工时交规划方补表。新表送审时仅以已核实的工单和候选表对照，不覆盖同步工具。
2. 创建前核对当前项目、主工单、角色及现有聊天。创建后按返回的聊天 ID 回读，使用同一命令加 `--check '实际标题'`，不能从实际标题反推预期工单。只传标题数据，禁止把标题拼入 shell 命令。无宿主权限时提供标准标题并标待核对，禁止重建或改绑。
3. 汇总时及已有每日巡检中，按项目过滤未归档任务聊天，分页取全。把仅含 `issue`（预期整数）、`review`（布尔）和 `title`（实际标题）的 JSON 数组经标准输入交给 `git work issues title --audit`。优先用任务树、relay 或创建记录确定归属。有歧义先报告。只复核异常项的工单，不通知无关会话，不自动改名。不得提交聊天清单。CI 用合成数据验证规则和分工表，不访问个人聊天。

新建写入聊天另须按[派工预留](OWNERSHIP.md#派工预留)取得一次性创建许可。命名核对和项目搜索不能预留名额。

## 分工与工单

| 分工 | 交付 | 主工单 | 旧工作单 | 会话任务名 |
| --- | --- | --- | --- | --- |
| P0-A | 桌面基础 | [#6](https://github.com/wht981/work/issues/6) | — | = |
| P0-B | 工作记录 | [#7](https://github.com/wht981/work/issues/7) | — | 工作记录与判断模型 |
| P0-C | Codex 接入边界 | [#8](https://github.com/wht981/work/issues/8) | — | Codex 接入与能力边界 |
| P0-D | 轮流验收体验，协调三个组件原型 | [#9](https://github.com/wht981/work/issues/9) | — | 交互体验与协调 |
| P0-E | 参考项目与会话组织 | [#10](https://github.com/wht981/work/issues/10) | — | 参考项目与多会话机制调研 |
| P0-F | 独立验收与失败样例 | [#11](https://github.com/wht981/work/issues/11) | — | 独立验收与失败测试 |
| P0-G | Task · 任务 | [#23](https://github.com/wht981/work/issues/23) | — | Task 组件原型 |
| P0-H | Project / Files · 项目与文件 | [#24](https://github.com/wht981/work/issues/24) | — | Project / Files 组件原型 |
| P0-I | Chat / Session · 对话与会话 | [#25](https://github.com/wht981/work/issues/25) | — | Chat / Session 组件原型 |
| P1-A | 工程骨架与本地交接 | [#13](https://github.com/wht981/work/issues/13) | 00 | = |
| P1-B | [公共 API 契约设计 v0.1，普通会话情景评审](BACKEND-PLAN.md) | [#38](https://github.com/wht981/work/issues/38) | — | Work 公共 API 契约设计 v0.1 |
| P1-C | 对话与消息 API 详细设计 | [#41](https://github.com/wht981/work/issues/41) | — | 对话与消息 API 设计 |
| P1-D | Harness 与 Session API 详细设计 | [#42](https://github.com/wht981/work/issues/42) | — | Harness 与 Session API 设计 |
| P1-E | 执行、授权与回执 API 详细设计 | [#43](https://github.com/wht981/work/issues/43) | — | 执行、授权与回执 API 设计 |
| P1-F | 项目、任务与关联 API 详细设计 | [#44](https://github.com/wht981/work/issues/44) | — | 项目、任务与关联 API 设计 |
| P1-G | Bot、Director 与跨环境协作 API 详细设计 | [#45](https://github.com/wht981/work/issues/45) | — | Bot、Director 与跨环境协作 API 设计 |
| P1-H | 材料、工作位置与 Git API 详细设计 | [#46](https://github.com/wht981/work/issues/46) | — | 材料、工作位置与 Git API 设计 |
| P1-I | 交付、证据与验收 API 详细设计 | [#47](https://github.com/wht981/work/issues/47) | — | 交付、证据与验收 API 设计 |
| P1-J | 查询、事件与状态同步 API 详细设计 | [#48](https://github.com/wht981/work/issues/48) | — | 查询、事件与状态同步 API 设计 |
| P1-K | 兼容契约、公共类型与错误模型 | [#63](https://github.com/wht981/work/issues/63) | — | = |
| P1-L | 普通会话与多环境离线模拟器 | [#64](https://github.com/wht981/work/issues/64) | — | = |
| P1-M | 事件、证据与回执故障模拟器 | [#65](https://github.com/wht981/work/issues/65) | — | = |
| P2-A | 界面与返回现场 | [#14](https://github.com/wht981/work/issues/14) | 01 | = |
| P2-B | 工作记录与判断 | [#15](https://github.com/wht981/work/issues/15) | 02 | = |
| P2-C | Codex 适配与协议连接 | [#16](https://github.com/wht981/work/issues/16) | 03 | = |
| P2-D | 统一进程池 | [#26](https://github.com/wht981/work/issues/26) | — | = |
| P2-E | 对话、消息、草稿与接续 | [#66](https://github.com/wht981/work/issues/66) | — | = |
| P2-F | 项目、任务和多对多关联 | [#67](https://github.com/wht981/work/issues/67) | — | = |
| P2-G | 材料、工作位置与可选 Git 引用 | [#68](https://github.com/wht981/work/issues/68) | — | = |
| P2-H | Harness 能力和 Session 路由 | [#69](https://github.com/wht981/work/issues/69) | — | = |
| P2-I | 授权、单写与尝试回执 | [#70](https://github.com/wht981/work/issues/70) | — | = |
| P2-J | Bot、Director 与跨环境协作 | [#71](https://github.com/wht981/work/issues/71) | — | = |
| P2-K | 交付、证据与版本验收接口 | [#72](https://github.com/wht981/work/issues/72) | — | = |
| P2-L | 查询、事件与权限变化同步 | [#73](https://github.com/wht981/work/issues/73) | — | = |
| P2-M | 接入核心并验证八域契约 | [#74](https://github.com/wht981/work/issues/74) | — | = |
| P2-N | 工程基础设施与架构治理 | [#89](https://github.com/wht981/work/issues/89) | — | 工程基础设施与架构治理统筹 |
| P2-O | 统一 Lint | [#90](https://github.com/wht981/work/issues/90) | — | = |
| P2-P | 材料模块深化 | [#91](https://github.com/wht981/work/issues/91) | — | = |
| P2-Q | 执行派发模块深化 | [#97](https://github.com/wht981/work/issues/97) | — | = |
| P2-R | 事件模块深化 | [#98](https://github.com/wht981/work/issues/98) | — | = |
| P2-S | 开发会话命名 | [#100](https://github.com/wht981/work/issues/100) | — | = |
| P2-T | 协作模块深化 | [#101](https://github.com/wht981/work/issues/101) | — | = |
| P2-U | 交付模块深化 | [#102](https://github.com/wht981/work/issues/102) | — | = |
| P2-V | 模块演化与 README 检查 | [#104](https://github.com/wht981/work/issues/104) | — | = |
| P2-W | 补齐模块分工与会话编号 | [#106](https://github.com/wht981/work/issues/106) | — | = |
| P2-X | 派发回执绑定原 Run | [#107](https://github.com/wht981/work/issues/107) | — | = |
| P2-Y | 工具交还核对拒绝错版 | [#108](https://github.com/wht981/work/issues/108) | — | = |
| P2-Z | 按完整任务集合限制证据复用 | [#109](https://github.com/wht981/work/issues/109) | — | = |
| P2-AA | Harness 模块深化 | [#110](https://github.com/wht981/work/issues/110) | — | = |
| P2-AB | 项目模块深化 | [#111](https://github.com/wht981/work/issues/111) | — | = |
| P2-AC | 对话模块深化 | [#112](https://github.com/wht981/work/issues/112) | — | = |
| P2-AD | 八域集成模块深化 | [#113](https://github.com/wht981/work/issues/113) | — | = |
| P2-AE | 多分支集成预演与可复现的整体预览 | [#122](https://github.com/wht981/work/issues/122) | — | 多分支集成预演 |
| P2-AF | 全局开发仪表盘与分支生命周期监控 | [#123](https://github.com/wht981/work/issues/123) | — | 全局开发仪表盘 |
| P2-AG | 校验 Codex 许可、审批与回执归属 | [#125](https://github.com/wht981/work/issues/125) | — | = |
| P2-AH | 修复进程池租约与实例存活核对 | [#126](https://github.com/wht981/work/issues/126) | — | = |
| P2-AI | Harness 重放绑定原线程与会话 | [#127](https://github.com/wht981/work/issues/127) | — | = |
| P2-AJ | 接入集成预演与开发仪表盘命令 | [#128](https://github.com/wht981/work/issues/128) | — | = |
| P2-AK | 同一 Run 的原生运行标识一经绑定不得替换 | [#133](https://github.com/wht981/work/issues/133) | — | = |
| P2-AL | Chat 核对单次尝试时拒绝其他请求的回执 | [#137](https://github.com/wht981/work/issues/137) | — | = |
| P2-AM | 补录回执缺陷的会话分工 | [#138](https://github.com/wht981/work/issues/138) | — | = |
| P2-AN | 接续分工表并登记首批多客户端接入 | [#140](https://github.com/wht981/work/issues/140) | — | = |
| P2-AO | 建立 ACP 公共协议层与客户端兼容清单 | [#141](https://github.com/wht981/work/issues/141) | — | = |
| P2-AP | OpenCode 的 ACP 适配与离线复验 | [#142](https://github.com/wht981/work/issues/142) | — | = |
| P2-AQ | Kimi Code 的 ACP 适配与离线复验 | [#143](https://github.com/wht981/work/issues/143) | — | = |
| P2-AR | ACP 公共传输与协议状态机 | [#151](https://github.com/wht981/work/issues/151) | — | = |
| P2-AS | Kimi Code 接入与会话隔离 | [#152](https://github.com/wht981/work/issues/152) | — | = |
| P2-AT | OpenCode 接入与超时定位 | [#153](https://github.com/wht981/work/issues/153) | — | = |
| P2-AU | 客户端发现、账号引用与模型目录 | [#154](https://github.com/wht981/work/issues/154) | — | = |
| P2-AV | Chat、Session 与 Run 生命周期 | [#155](https://github.com/wht981/work/issues/155) | — | = |
| P2-AW | 并发写权、中断、重连与回执 | [#156](https://github.com/wht981/work/issues/156) | — | = |
| P2-AX | 消息流、事件订阅与状态同步 | [#157](https://github.com/wht981/work/issues/157) | — | = |
| P2-AY | Bot 配置、角色能力与版本 | [#158](https://github.com/wht981/work/issues/158) | — | = |
| P2-AZ | 文件、Git 与 Worktree 受限操作 | [#159](https://github.com/wht981/work/issues/159) | — | = |
| P2-BA | 上下文交接与历史引用 | [#160](https://github.com/wht981/work/issues/160) | — | = |
| P2-BB | Director 意图识别与行动提案 | [#161](https://github.com/wht981/work/issues/161) | — | = |
| P2-BC | 任务拆分、依赖图与就绪计算 | [#162](https://github.com/wht981/work/issues/162) | — | = |
| P2-BD | 多 Agent 分派、占用与结果交还 | [#163](https://github.com/wht981/work/issues/163) | — | = |
| P2-BE | 自动审查、返工、复验与提醒 | [#164](https://github.com/wht981/work/issues/164) | — | = |
| P2-BF | 公共契约、单写装配与兼容迁移 | [#165](https://github.com/wht981/work/issues/165) | — | = |
| P2-BG | 跨模块验收、故障注入与证据 | [#166](https://github.com/wht981/work/issues/166) | — | = |
| P2-BH | 分支生命周期第一阶段 | [#175](https://github.com/wht981/work/issues/175) | — | = |
| P2-BI | 分支与工作树只读盘点 | [#177](https://github.com/wht981/work/issues/177) | — | = |
| P2-BJ | 分支同步与备份交接 | [#178](https://github.com/wht981/work/issues/178) | — | = |
| P2-BK | 送审与集成队列 | [#179](https://github.com/wht981/work/issues/179) | — | = |
| P2-BL | 分支归档与恢复 | [#180](https://github.com/wht981/work/issues/180) | — | = |
| P2-BM | Chat、Session 与 Bot 功能地图及按需查询 | [#186](https://github.com/wht981/work/issues/186) | — | = |
| P2-BN | 八域功能地图与并行开发范围核对 | [#187](https://github.com/wht981/work/issues/187) | — | = |
| P2-BO | 产品功能派工、领取与交付检查 | [#190](https://github.com/wht981/work/issues/190) | — | = |
| P2-BP | 环境与模型选择 | [#212](https://github.com/wht981/work/issues/212) | — | = |
| P2-BQ | 同一对话切换模型 | [#213](https://github.com/wht981/work/issues/213) | — | = |
| P2-BR | 普通对话单次发送 | [#214](https://github.com/wht981/work/issues/214) | — | = |
| P2-BS | 增量回复与历史同步 | [#215](https://github.com/wht981/work/issues/215) | — | = |
| P2-BT | 审批归属与定向停止 | [#216](https://github.com/wht981/work/issues/216) | — | = |
| P2-BU | 断线恢复与回执核对 | [#217](https://github.com/wht981/work/issues/217) | — | = |
| P2-BV | 普通对话跨域联调验收 | [#218](https://github.com/wht981/work/issues/218) | — | = |
| P2-BW | 普通对话分工与离线验收检查 | [#219](https://github.com/wht981/work/issues/219) | — | = |
| P2-BX | 草稿恢复与多窗口冲突 | [#233](https://github.com/wht981/work/issues/233) | — | = |
| P2-BY | 新建与接续上下文预览 | [#234](https://github.com/wht981/work/issues/234) | — | = |
| P2-BZ | 原生历史只读能力核对 | [#235](https://github.com/wht981/work/issues/235) | — | = |
| P2-CA | 原生订阅与退订隔离 | [#236](https://github.com/wht981/work/issues/236) | — | = |
| P2-CB | 多窗口竞争同一执行上下文 | [#237](https://github.com/wht981/work/issues/237) | — | = |
| P2-CC | 服务换代与重开核对 | [#238](https://github.com/wht981/work/issues/238) | — | = |
| P2-CD | 可信未发后的人工重试 | [#239](https://github.com/wht981/work/issues/239) | — | = |
| P2-CE | 会话连续性跨域验收 | [#240](https://github.com/wht981/work/issues/240) | — | = |
| P2-CF | 会话连续性分工与离线验收检查 | [#241](https://github.com/wht981/work/issues/241) | — | = |
| P2-CG | 开工前独占派工与重复会话防护 | [#243](https://github.com/wht981/work/issues/243) | — | = |
| P2-CH | Bot 配置创建、编辑与复制 | [#245](https://github.com/wht981/work/issues/245) | — | = |
| P2-CI | Bot 运行环境与模型可用性 | [#246](https://github.com/wht981/work/issues/246) | — | = |
| P2-CJ | 对话固定 Bot 版本与主动升级 | [#247](https://github.com/wht981/work/issues/247) | — | = |
| P2-CK | 单 Bot 授权与单次发送 | [#248](https://github.com/wht981/work/issues/248) | — | = |
| P2-CL | Bot 流式回复与历史归属 | [#249](https://github.com/wht981/work/issues/249) | — | = |
| P2-CM | Bot 暂停、恢复与删除 | [#250](https://github.com/wht981/work/issues/250) | — | = |
| P2-CN | Bot 记忆与来源撤权 | [#251](https://github.com/wht981/work/issues/251) | — | = |
| P2-CO | 单 Bot 跨域验收 | [#252](https://github.com/wht981/work/issues/252) | — | = |
| P2-CP | 同名项目、改名与归档恢复 | [#253](https://github.com/wht981/work/issues/253) | — | = |
| P2-CQ | 项目与对话、任务、材料关联 | [#254](https://github.com/wht981/work/issues/254) | — | = |
| P2-CR | 材料登记、版本差异与缺失 | [#255](https://github.com/wht981/work/issues/255) | — | = |
| P2-CS | 材料片段引用、预览与移除 | [#256](https://github.com/wht981/work/issues/256) | — | = |
| P2-CT | 工作位置与受限读取 | [#257](https://github.com/wht981/work/issues/257) | — | = |
| P2-CU | 材料披露、撤回与留存核对 | [#258](https://github.com/wht981/work/issues/258) | — | = |
| P2-CV | 项目上下文预览与跨环境确认 | [#259](https://github.com/wht981/work/issues/259) | — | = |
| P2-CW | 项目与材料跨域验收 | [#260](https://github.com/wht981/work/issues/260) | — | = |
| P2-CX | 单 Bot 与项目材料分工、派工保护和验收检查 | [#261](https://github.com/wht981/work/issues/261) | — | = |
| P2-CY | 会话连续性两处返工的写入范围与回执检查 | [#263](https://github.com/wht981/work/issues/263) | — | = |
| P2-CZ | Codex 原生历史内容与只读分页 | [#273](https://github.com/wht981/work/issues/273) | — | = |
| P2-DA | OpenCode ACP 握手与版本兼容 | [#274](https://github.com/wht981/work/issues/274) | — | = |
| P2-DB | Kimi Code 启动识别与 ACP 协商 | [#275](https://github.com/wht981/work/issues/275) | — | = |
| P2-DC | Harness 客户端发现与安装位置 | [#276](https://github.com/wht981/work/issues/276) | — | = |
| P2-DD | 账号模型与能力目录有效性 | [#277](https://github.com/wht981/work/issues/277) | — | = |
| P2-DE | 原生会话恢复与跨端订阅核对 | [#278](https://github.com/wht981/work/issues/278) | — | = |
| P2-DF | 统一进程池的真实子进程与故障恢复 | [#279](https://github.com/wht981/work/issues/279) | — | = |
| P2-DG | 多 Harness 跨客户端离线验收 | [#280](https://github.com/wht981/work/issues/280) | — | = |
| P2-DH | 单 Bot 返工归属、接线检查与 Harness 分工登记 | [#288](https://github.com/wht981/work/issues/288) | — | = |
| P2-DI | 材料撤回后接续清理 Bot 记忆与失败恢复 | [#289](https://github.com/wht981/work/issues/289) | — | = |
| P2-DJ | 单 Bot 管理入口核对当前会话授权与到期边界 | [#292](https://github.com/wht981/work/issues/292) | — | = |
| P2-DK | 登记单 Bot 管理授权修复与分工表维护 | [#293](https://github.com/wht981/work/issues/293) | — | = |
| P2-DL | 创建原生订阅时固定授权依据 | [#295](https://github.com/wht981/work/issues/295) | — | = |
| P2-DM | 客户端、单任务编排和可靠性十八线分工与验收 | [#315](https://github.com/wht981/work/issues/315) | — | = |
| P2-DN | 客户端安装发现与身份核实 | [#316](https://github.com/wht981/work/issues/316) | — | = |
| P2-DO | 统一进程池与客户端双向管道 | [#317](https://github.com/wht981/work/issues/317) | — | = |
| P2-DP | Codex 原生服务协议联调 | [#318](https://github.com/wht981/work/issues/318) | — | = |
| P2-DQ | OpenCode 启动与首帧诊断 | [#319](https://github.com/wht981/work/issues/319) | — | = |
| P2-DR | Kimi Code 命令行与会话隔离 | [#320](https://github.com/wht981/work/issues/320) | — | = |
| P2-DS | 登录状态与模型目录核验 | [#321](https://github.com/wht981/work/issues/321) | — | = |
| P2-DT | 运行流、审批与中断核对 | [#322](https://github.com/wht981/work/issues/322) | — | = |
| P2-DU | 三客户端端到端验收 | [#323](https://github.com/wht981/work/issues/323) | — | = |
| P2-DV | 从对话提出单任务草案 | [#324](https://github.com/wht981/work/issues/324) | — | = |
| P2-DW | 任务依赖与就绪重算 | [#325](https://github.com/wht981/work/issues/325) | — | = |
| P2-DX | 任务绑定 Bot 与工作环境 | [#326](https://github.com/wht981/work/issues/326) | — | = |
| P2-DY | 单任务许可、派发与暂停 | [#327](https://github.com/wht981/work/issues/327) | — | = |
| P2-DZ | 任务交付、退回与返工复验 | [#328](https://github.com/wht981/work/issues/328) | — | = |
| P2-EA | 单任务跨域闭环验收 | [#329](https://github.com/wht981/work/issues/329) | — | = |
| P2-EB | 多会话并发与资源预算 | [#330](https://github.com/wht981/work/issues/330) | — | = |
| P2-EC | 中断重开与数据一致性 | [#331](https://github.com/wht981/work/issues/331) | — | = |
| P2-ED | 长历史与大量材料查询基准 | [#332](https://github.com/wht981/work/issues/332) | — | = |
| P2-EE | 任务链模块边界与重复规则检查 | [#333](https://github.com/wht981/work/issues/333) | — | = |
| P3-A | 集成与轮流验收 | [#17](https://github.com/wht981/work/issues/17) | 04 | = |

[P0 父项 #5](https://github.com/wht981/work/issues/5) 聚合进展。P0-R 是既有汇总工单 #12 的标记，单列于 A–I 之外。P4 用 Work 开发 Work，首项实际分工从 P4-A 开始。

## P2 模块重构和缺陷修复的顺序

- #97、#98、#101、#102 各自在原分支合并主线，按 #104 补边界判断、反例和独立复核。#107 等 #97 释放派发目录，#108 等 #101 释放协作目录。隔离复现可以先做，修复在已合入的代码上重新验证。
- #109 跟踪 #102 的验收阻塞，由交付域唯一写入者把修复和重构分开提交。本人确认首版跨报告复用证据要求目标、版本、标准和完整任务集合相同，任务顺序无关，部分重叠也拒绝。仍须核实来源和授权，混合无效证据应整批拒绝且零写入。保留同集合合法复用，由原提出方按提交独立复验。
- #110 至 #113 分别负责 Harness、项目、对话、八域接线。可以独立演练，跨域变化经协作流程核对，集成方不复制各域规则。真实接入与转阶段分别验收。
- #122 固定候选顺序、分支和提交，#123 只读核对报告。两者分别拒绝缺项和错配。#128 等两项交付及 #50 释放命令入口后，核对旧工作树能否用新工具，业务分支和工作区须保持原状。
- #125 和 #126 分别在适配器与进程池验证已合入的 #16、#26，使用合成端口并行处理授权、回执和租约失效。#127 等 #110 释放 Harness 目录后复验错线程重放。三项完成前暂缓相应真实链路，独立审查不代替本人验收。
- #133 等 #107 和 #113 释放目录，核对同一 Run 的原生标识，并让成功样例沿用受理时的标识。#137 等 #112 释放 Chat 目录，验证定向核对 A 时即使错收 B 的回执，也不会消耗 B 的证据或释放它的写权。两项分别复验后再考虑对应的真实接入。

## P2 多客户端接入

- #140 接续 #138 的分工表维护。原登记与两条复验记录保留在 #138，表格只由 #140 交付。
- #141 先用模拟传输验证 ACP 协议。按来源、账号、档案、实例代次和会话核对事件与审批。核心独占授权、尝试和写权，失联只读核对，未知不重发。浏览手选报告零启动。Codex 继续走 #16 原生协议，实例归 #26。
- #142 和 #143 等 #141 的公共接口合入后，分别按实际主线提交领取，独立验证 OpenCode 和 Kimi Code。两者互不阻塞。Kimi Code 的产品接入与本仓库使用 Kimi 开发分开验收。
- 其他客户端先记到 #141 兼容清单。模型随账号和配置发现。标准 ACP 客户端复用公共层与合成测试，遇到协议、权限或历史差异再按独立验收范围建单。离线通过不授权真实账户、模型调用、界面接线或进入 P3。

[回到总纲](../README.md) · [P0 任务书](FIRST-WAVE.md) · [开发计划](DELIVERY.md) · [工单与领取](ISSUES.md)
