# 公共 API 实现计划

[开发计划](DELIVERY.md) · [阶段与验收](STAGES.md) · [设计依据](API-DESIGN.md) · [Kimi 领取](KIMI.md) · [实现 Epic #62](https://github.com/wht981/work/issues/62)

2026-12-24 本人要求分批实施。主线 `6f4c1ce` 收齐 #40 下的总体稿 #38 和 #41–#48。九份候选已独立审查并合入，设计工单保留待本人验收。实现者读主线的 [总体稿](../design/api/v0.1/README.md) 和对应领域的 README、contract.json、离线样例。不得直接用候选清单生成可执行权限、覆盖桌面 IPC 或把待决提案当作定论。

## 领取与写入边界

每行是独立交付。主线工具按工单锁定分支与路径，唯一额外写入为分支任务记录。GitHub 前置只列必需项。领取还要核对实际主线提交、本人授权和现有占用。合入前先同步 main、复验并取得对应版本的授权。

| 分工 | 交付单元 | 设计来源 | 前置工单 | 分支和范围 |
| --- | --- | --- | --- | --- |
| P1-K [#63](https://github.com/wht981/work/issues/63) | 兼容契约、公共类型与错误模型 | #38、#41–#48 | #61 | `integration/63-api-contracts` · `contracts/`、`engineering/decisions/` |
| P1-L [#64](https://github.com/wht981/work/issues/64) | 普通会话与多环境离线模拟器 | #41、#42、#43 | #61 | `test/64-api-chat-fixtures` · `tools/api-fixtures/chat/` |
| P1-M [#65](https://github.com/wht981/work/issues/65) | 事件、证据与回执故障模拟器 | #43、#44、#47、#48 | #61 | `test/65-api-event-fixtures` · `tools/api-fixtures/events/` |
| P2-E [#66](https://github.com/wht981/work/issues/66) | 对话、消息、草稿与接续 | #41 | #13、#15、#63、#64 | `feature/66-api-chat` · `core/src/chat/` |
| P2-F [#67](https://github.com/wht981/work/issues/67) | 项目、任务和多对多关联 | #44 | #13、#15、#63 | `feature/67-api-project` · `core/src/project/` |
| P2-G [#68](https://github.com/wht981/work/issues/68) | 材料、工作位置与可选 Git 引用 | #46 | #13、#15、#63 | `feature/68-api-files` · `core/src/materials/` |
| P2-H [#69](https://github.com/wht981/work/issues/69) | Harness 能力和 Session 路由 | #42 | #13、#15、#63 | `feature/69-api-harness` · `core/src/harness/` |
| P2-I [#70](https://github.com/wht981/work/issues/70) | 授权、单写与尝试回执 | #43 | #13、#15、#63、#69、#64 | `feature/70-api-execution` · `core/src/dispatch/` |
| P2-J [#71](https://github.com/wht981/work/issues/71) | Bot、Director 与跨环境协作 | #45 | #13、#66、#67、#70 | `feature/71-api-coordination` · `core/src/coordination/` |
| P2-K [#72](https://github.com/wht981/work/issues/72) | 交付、证据与版本验收接口 | #47 | #13、#15、#63、#65 | `feature/72-api-delivery` · `core/src/delivery/` |
| P2-L [#73](https://github.com/wht981/work/issues/73) | 查询、事件与权限变化同步 | #48 | #13、#15、#63、#65 | `feature/73-api-events` · `core/src/events/` |
| P2-M [#74](https://github.com/wht981/work/issues/74) | 接入核心并验证八域契约 | #38、#41–#48 | #13、#66、#67、#68、#69、#70、#71、#72、#73、#64、#65 | `integration/74-api-compose` · `core/`、`contracts/`、`tools/api-fixtures/`、`engineering/decisions/` |

## 先让三份结果可以互相检查

#61 的工具合入且工单解除阻塞后，P1-K、L、M 同时从同一主线开始。第一批不接产品，不改 UI、应用入口或存储，不允许真实账户、外发或启动执行器。手选报告保持零启动。P1-K 由契约集成负责人单写。其他两份交付使用可替换的本地数据，互不导入未合入分支的代码。

- **#63** 保留旧端命令和生成物，先覆盖消息、目标、权限、尝试、回执、事件及最小错误模型。以现有契约为源，新增 ADR 并按[兼容流程](decisions/README.md)记录升级顺序。未决字段明确标记，缺必要能力时只读降级或拒绝。核查生成一致性、旧端读取和新端往返。失败可退回旧入口。
- **#64** 使用 [Chat](../design/api/domains/chat/README.md) 与 [Harness](../design/api/domains/harness/README.md) 的合成数据，复跑十情景和 A→B→A，输出草稿修订、原消息、原尝试、实际核对与派发次数。不得读取真实档案。
- **#65** 用 [事件](../design/api/domains/events/README.md) 和 [证据](../design/api/domains/delivery/README.md) 示例，验证乱序、撤权、换代、同版本跨目标、关联两端重读。重复播放应得到相同结果，缺端或缺字段不部分写入。
- 两个模拟器各自交付标准库命令行入口、脱敏固定输入、预期结果、失败断言和复跑说明。记录来源版本、情景名、观察到的状态及副作用计数，联调只按稳定情景名对照。碰到契约差异通过 relay 反馈给 #63。原提出方按修复 SHA 复验。不得复制正式类型或以 mock 替代真实授权。

## 后续批次与退出条件

1. #13 已合入，仍待本人试用本地交接以及明确同意 P2。#14、#15、#16、#26 保留既有依赖。#15 先完成记录、事务与迁移，它持有整个 core/ 时，其他核心子目录不能领取。#16 处理原生协议，#26 独持实例生命周期，两者可以各用替身测试。
2. #15 释放后，满足各自行内前置的 #66–#69、#72、#73 可并行。每个子目录提供可独立编译的本地测试入口，使用已有端口和依赖。不得另建工作区、第二套存储、派发入口或根注册。需要公共改动时交集成方先做兼容补丁。#70 接在 #69 后，#71 再核对 #66、#67、#70。其他分支不需要等待全域。
3. #74 按模块接入既有核心，重跑两套模拟器和旧客户端对照。检查普通聊天从草稿到回执、材料版本到验收、撤权和换代三条路径。保留原方案回退，不新增外部执行。#17 仍负责产品联调，独立的本地验收不被八域全部完成所阻塞。

最小内容留存、原尝试未知时是否允许接管仍需本人决定。在此之前不扩大留存、只读核对、未知不重发也不接管。遇到阻塞只暂停受影响路径。未获本人明确授权不推进阶段、调用真实模型或发布。
