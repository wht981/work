# 阶段编号与推进决定

**每个阶段从 A 开始。** 用 `P阶段号-字母` 标记一项可独立验收的分工，例如 P0-A 做桌面实验，P1-A 搭工程骨架。新增分工在本阶段顺延。返工沿用原编号，交付版本用提交 SHA 区分。查旧记录时用工单号对应，保留原分支、目录和父子关系。

[后端开发计划与工单验收](BACKEND-PLAN.md)补充 P1 至 P3 的模块分工和返工条件。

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

## 分工与工单

| 分工 | 交付 | 主工单 | 旧工作单 |
| --- | --- | --- | --- |
| P0-A | 桌面基础 | [#6](https://github.com/wht981/work/issues/6) | — |
| P0-B | 工作记录 | [#7](https://github.com/wht981/work/issues/7) | — |
| P0-C | Codex 接入边界 | [#8](https://github.com/wht981/work/issues/8) | — |
| P0-D | 轮流验收体验，协调三个组件原型 | [#9](https://github.com/wht981/work/issues/9) | — |
| P0-E | 参考项目与会话组织 | [#10](https://github.com/wht981/work/issues/10) | — |
| P0-F | 独立验收与失败样例 | [#11](https://github.com/wht981/work/issues/11) | — |
| P0-G | Task · 任务 | [#23](https://github.com/wht981/work/issues/23) | — |
| P0-H | Project / Files · 项目与文件 | [#24](https://github.com/wht981/work/issues/24) | — |
| P0-I | Chat / Session · 对话与会话 | [#25](https://github.com/wht981/work/issues/25) | — |
| P1-A | 工程骨架与本地交接 | [#13](https://github.com/wht981/work/issues/13) | 00 |
| P1-B | [公共 API 契约设计 v0.1，普通会话情景评审](BACKEND-PLAN.md) | [#38](https://github.com/wht981/work/issues/38) | — |
| P1-C | 对话与消息 API 详细设计 | [#41](https://github.com/wht981/work/issues/41) | — |
| P1-D | Harness 与 Session API 详细设计 | [#42](https://github.com/wht981/work/issues/42) | — |
| P1-E | 执行、授权与回执 API 详细设计 | [#43](https://github.com/wht981/work/issues/43) | — |
| P1-F | 项目、任务与关联 API 详细设计 | [#44](https://github.com/wht981/work/issues/44) | — |
| P1-G | Bot、Director 与跨环境协作 API 详细设计 | [#45](https://github.com/wht981/work/issues/45) | — |
| P1-H | 材料、工作位置与 Git API 详细设计 | [#46](https://github.com/wht981/work/issues/46) | — |
| P1-I | 交付、证据与验收 API 详细设计 | [#47](https://github.com/wht981/work/issues/47) | — |
| P1-J | 查询、事件与状态同步 API 详细设计 | [#48](https://github.com/wht981/work/issues/48) | — |
| P1-K | 兼容契约、公共类型与错误模型 | [#63](https://github.com/wht981/work/issues/63) | — |
| P1-L | 普通会话与多环境离线模拟器 | [#64](https://github.com/wht981/work/issues/64) | — |
| P1-M | 事件、证据与回执故障模拟器 | [#65](https://github.com/wht981/work/issues/65) | — |
| P2-A | 界面与返回现场 | [#14](https://github.com/wht981/work/issues/14) | 01 |
| P2-B | 工作记录与判断 | [#15](https://github.com/wht981/work/issues/15) | 02 |
| P2-C | Codex 适配与协议连接 | [#16](https://github.com/wht981/work/issues/16) | 03 |
| P2-D | 统一进程池 | [#26](https://github.com/wht981/work/issues/26) | — |
| P2-E | 对话、消息、草稿与接续 | [#66](https://github.com/wht981/work/issues/66) | — |
| P2-F | 项目、任务和多对多关联 | [#67](https://github.com/wht981/work/issues/67) | — |
| P2-G | 材料、工作位置与可选 Git 引用 | [#68](https://github.com/wht981/work/issues/68) | — |
| P2-H | Harness 能力和 Session 路由 | [#69](https://github.com/wht981/work/issues/69) | — |
| P2-I | 授权、单写与尝试回执 | [#70](https://github.com/wht981/work/issues/70) | — |
| P2-J | Bot、Director 与跨环境协作 | [#71](https://github.com/wht981/work/issues/71) | — |
| P2-K | 交付、证据与版本验收接口 | [#72](https://github.com/wht981/work/issues/72) | — |
| P2-L | 查询、事件与权限变化同步 | [#73](https://github.com/wht981/work/issues/73) | — |
| P2-M | 接入核心并验证八域契约 | [#74](https://github.com/wht981/work/issues/74) | — |
| P3-A | 集成与轮流验收 | [#17](https://github.com/wht981/work/issues/17) | 04 |

[P0 父项 #5](https://github.com/wht981/work/issues/5) 聚合进展。P0-R 是既有汇总工单 #12 的标记，单列于 A–I 之外。P4 用 Work 开发 Work，首项实际分工从 P4-A 开始。

[回到总纲](../README.md) · [P0 任务书](FIRST-WAVE.md) · [开发计划](DELIVERY.md) · [工单与领取](ISSUES.md)
