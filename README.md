# Work

**把事情交给 AI 以后，我能放心去做另一件事。等到真的需要我，我能用最少的时间做出判断，然后接上自己的思路。**

2026-12-23 · [P1-A #13](https://github.com/wht981/work/issues/13) 实现本地交接，[P1-B #38](https://github.com/wht981/work/issues/38) 用普通会话检验公共 API 候选设计。[P1-C 至 P1-J](engineering/API-DESIGN.md) 分八个领域并行细化，与总体设计共同归入 [Epic #40](https://github.com/wht981/work/issues/40)。本人负责架构取舍和最终验收。

**现在开工**　[AI 会话协议](AGENTS.md) · [Git 规范与安装](engineering/GIT.md) · [阶段编号与推进决定](engineering/STAGES.md) · [P0 九项分工与会话提示词](engineering/FIRST-WAVE.md) · [P0–P4 开发计划](engineering/DELIVERY.md) · [边开发边验证](engineering/VALIDATION.md)

## 并行开发入口

[项目总览](https://github.com/users/wht981/projects/1/views/1) · [可领取](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aready) · [待本人决定](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aneeds-decision) · [待本人验收](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aacceptance) · [Issue 流程](engineering/ISSUES.md)

| 当前动作 | 规则和证据 |
| --- | --- |
| 开工、接手、查询谁占用目录 | [任务归属和接续](engineering/OWNERSHIP.md) · [Git 规范](engineering/GIT.md) |
| 评估架构与公共接口变化 | [架构决策](engineering/decisions/README.md) |
| 提交、测试和处理遗留问题 | [质量与技术债务](engineering/QUALITY.md) |
| 复核具体版本和交付 | [独立审查与合入](engineering/REVIEW.md) |
| 发版、升级数据库、故障恢复 | [发布和回滚](engineering/RELEASE.md) |

## 先想象明天早上

昨天你留下了半页没算完的推导，又分别请两个 AI 改输入框和做验证。今天你只有二十分钟。

> 昨天你在比较两种缩放方式，草稿停在第二行。前端有一个选择在等你，改动和测试都取决于它。现在可以直接试两个版本，也可以读完这一页再看。

你决定先读。阅读中自己想起前端，问了一句。看完差异，你说“选第二种，只再检查一次中文输入法”。交接得到确认，原来的推导还在，光标也在。

这段经历同时检验三件事。**人能接着想，AI 能接着做，双方知道什么时候需要对方。**

## 已经比较清楚的方向

- 人决定此刻做什么。Director 关照人的状态和 AI 的进展，允许主动建议、暂缓、纠正和安静。
- 事情可以从一句话长出来。需要继续负责、等待或验收时，才值得独立追踪。对话、任务、项目和执行上下文各有用途。
- 界面按需要展开。完整的智能体全景、项目聊天和任务视角都可以存在，日常不用一直面对它们。
- 交付带有来源和适用版本。执行结束、通过测试、本人满意、允许发布分别记录。
- 已有 AI 客户端承担各自专长。Work 维护跨时间、跨客户端仍然有用的工作记录、交接与决定。

## 按需要深入

| 想理清什么 | 从这里进入 |
| --- | --- |
| 二十三卷中真正值得带走的思想 | [二十三个判断与反例](design/PRINCIPLES.md) |
| Director 什么时候该说话，什么情况下等一等 | [产品边界与日常推演](design/PRODUCT.md) |
| 六个专题、输入框、机器人与流动窗口 | [交互与连续性](design/EXPERIENCE.md) |
| Task、Project、对话和 Session 怎么相处 | [共同用语](design/CONTEXT.md) |
| 系统怎样保存事实、调度、授权和恢复 | [整体架构](engineering/ARCHITECTURE.md) |
| 怎样像 Orca 一样接入多个 Harness | [路由与交接](engineering/HARNESS.md) · [各客户端的能力和限制](engineering/CLIENTS.md) |
| 怎样让几条聊天并行工作 | [实施工作单](engineering/DELIVERY.md) · [后端开发计划与 P1-B 设计评审](engineering/BACKEND-PLAN.md) |
| 什么结果才值得继续投入 | [轮流验收与跨天接续](engineering/VALIDATION.md) |

## 这轮怎样推进

P1-A 按[首版决定](engineering/decisions/0002-local-handoff.md)验证 Mac 上的手选报告和草稿恢复。P1-B 对照 P0-D 的十个输入框情景，解释一条消息何时可以发送、失联后如何核对。两项分别评审，候选设计不开放普通会话发送，也不改变[转阶段条件](engineering/STAGES.md)。

第一版要能试到这样的过程。正在写架构草稿时，查看两份等待同一选择的交付，核对版本，作一次决定或退回其中一份。另一条失联的委托保留为未知。回到原文后，草稿、位置和焦点还在。隔夜交接在开发中自然观察，不设等待期。

尚未拍板的内容包括默认首页、主动观察的范围、后台常驻、第二种执行环境和自动委派的尺度。技术建议先从单机桌面端与一个真实执行环境开始。只有遇到具体限制才扩大范围。

> **给接手这件事的新聊天**　先读 AGENTS.md，再读本页和当前问题对应的专题。先说清你希望帮人省掉哪一步，再说明依据、范围和怎样验证。不要将讨论中的例子当成已批准的实现，或默认需要读取其他聊天。
