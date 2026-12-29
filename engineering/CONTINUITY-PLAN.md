# P2 会话连续性与多客户端核对

[#150](https://github.com/wht981/work/issues/150) 在普通对话[七线基线](CONVERSATION-PLAN.md)之上分八线推进。首批合入 7cfa386 已验证离线 58 项和 T0–T10。配套 [#241](https://github.com/wht981/work/issues/241) 关闭且分工进入 main 后，从同一个已验证主线并行开工。历史工单只作对照，不重复领取。UI 由本人打磨。没有真实账号、外部模型调用、跨环境历史传递、常驻后台或阶段变更。

## 分工与组合

| 线与工单 | 主场景 | 接续 | 联调输入 | 必测 |
|---|---|---|---|---|
| W1 [#233](https://github.com/wht981/work/issues/233) 草稿恢复与多窗口冲突 | CHAT-007 | #155、#160、#213 | 无 | S01 |
| W2 [#234](https://github.com/wht981/work/issues/234) 新建与接续上下文预览 | SESSION-001 | #154、#155、#212 | 无 | S02 |
| W3 [#235](https://github.com/wht981/work/issues/235) 原生历史只读能力核对 | SESSION-002 | #16、#151、#152、#153、#154 | W2 | S03、S04、S05 |
| W4 [#236](https://github.com/wht981/work/issues/236) 原生订阅与退订隔离 | SESSION-003 | #154、#157、#215 | W2、W3 | S06 |
| W5 [#237](https://github.com/wht981/work/issues/237) 多窗口竞争同一执行上下文 | SESSION-004 | #155、#156、#165、#216 | 无 | S07 |
| W6 [#238](https://github.com/wht981/work/issues/238) 服务换代与重开核对 | SESSION-006 | #26、#156、#165、#217 | W5 | S08 |
| W7 [#239](https://github.com/wht981/work/issues/239) 可信未发后的人工重试 | CHAT-013 | #156、#165、#214、#217 | W1、W5、W6 | S09 |
| W8 [#240](https://github.com/wht981/work/issues/240) 会话连续性跨域验收 | CHAT-003 | #166、#218 | W1、W2、W3、W4、W5、W6、W7 | S01、S02、S03、S04、S05、S06、S07、S08、S09、S10 |

只把配套分工列为领取前置。联调输入决定组合顺序。单线先用真实模块、临时 SQLite 和可计数的合成端口复现，保留原始失败。别的模块有缺口时按 [Relay](COLLABORATION.md) 找原负责人修复，禁止自行合入邻居分支或改共享入口。按[集成预演](REHEARSAL.md)固定同版输入，核对 T2、T5 和 T9，候选或主线变化后重验。首次验收分别组合 W2→W3→W4 和 W5→W6，W7 加上 W1 与后两条，最后叠加 W8。

## 正反对照

- **W1**　A 保存含多字节文本、反向选区和检查点，切 B 后重开 A 仍精确恢复。两个独立连接基于同一修订写入，旧窗口不得覆盖新稿，过期检查点和越界选区拒绝。外查、启动、发送均为零。
- **W2**　同一环境按身份、档案、来源、线程和代次区分新建、接续及分叉。能预览限制、取消选择，过期或改选须重新确认。只预览不启动、不派发、不复制历史，不可用时明确原因，禁止静默回退。
- **W3**　以合成帧分别核对 Codex、OpenCode 和 Kimi Code。逐客户端验证只读能力、权限、页归属及错账号拒绝。只有恢复或载入会话才能取历史时明确不支持，禁止伪造成功。读路径不得订阅、抢写权、恢复、审批或发送。
- **W4**　显式订阅才接收内容，退订、撤权、过期、换代后迟到事件为零，重订去重且不恢复旧游标。取消 A 不影响 B，读取历史不建立订阅，通知不产生写权或审批权。
- **W5**　两连接同一原生线程经别名同时提交，仅一位写入者、一次核销和一次出站。独立线程能并行。未知、未决审批及旧许可不得提前夺权，终态只释放一次。只承诺可信核心范围内的互斥。
- **W6**　模拟服务退出和新实例同号，旧租约、审批和停止无效。重开按原尝试只读核对，不确定时保留未知和写权，不发第二次，不接管外部实例。池只管生命周期，真实 Core 验证账本，测试装配不得当成真实服务。
- **W7**　原尝试有可信未发证明后保留新稿，人工确认、全新许可与新请求只产生一次新出站，保留原尝试关联。旧许可、同号异参、未知或已受理均不得重发，重复点击幂等，重开不自动执行。
- **W8**　仅写独立测试，从公开入口、临时 SQLite、可计数端口和离线协议帧观察 S01–S10。先交失败样例，按实际组合复验。跨线反例交原作者，禁止自行修改产品或复制业务逻辑。S10 双窗口切换、断线重开和迟到回执后不串线、不擅自接管或重发。

W3 按 S03 Codex、S04 OpenCode、S05 Kimi Code 分别记录能力。正常对照可用支持无副作用读取的合成能力或显式不可用的正确输出，不得声称真实客户端已支持。W8 的 S01–S09 用公开入口重新观测 W1–W7 的同名场景，S10 组合故障。即使消息相同也不能按显示名称归并原生线程。W5 独占写权判定，W6 只核对原尝试和实例，W7 不自建许可或核销账本。W2 只负责预览，W4 不从订阅推断控制权。发生失败暂停受影响接线，保留原尝试、授权代次和证据，按已批准版本回退。未发、未知、受理与终态分开。

## 领取与复跑

[可执行分工](../tools/git_guard/continuity.py) 登记固定分支和完整写入范围。只在各自的干净工作树操作，沿用[功能派工](../design/features/README.md)与[任务交接](OWNERSHIP.md)。

```sh
git work lifecycle features plan --continuity --json
git work lifecycle features plan --continuity --dispatch --json
python3 -EsB tools/git_guard/continuity.py --line W3
python3 -EsB tools/git_guard/continuity.py --complete
python3 -EsB tools/git_guard/conversation.py --complete
python3 -EsB tools/runtime-acceptance/run.py
```

规划方在首次领取前按正式预检结果核对八条线、七张分工回执和相关旧单。若已有领取或基线漂移，只把剩余范围用原计划逐项追加 --line 功能编号@工单号=路径 后重新预检。执行者 start 时 --depends 使用本批开工的完整基线 SHA。W1–W7 仅用 type:delivery 和唯一首行 Work-Feature，start 加 --feature-plan，finish 以 --feature-check 附真实文件与实测。W8 仅用 type:test 和唯一首行 Work-Scenario: CHAT-003，不领取产品写权。预检、领取和 PR 均须检查角色与编号。

每个场景按小写命名，例如 w3_s04_normal 和 w3_s04_reject。W3 的 S03 在 mock-codex，W3 和 W8 的 S04、S05 在 mock-acp，其余在 records。W8 的 S03 由 records 测试调用已有 mock-codex，ACP 在独立测试入口复验，不能将分包验证描述为实际三端互通。W6 通过 records 的 mock-pool 开发依赖复跑。禁止更改依赖、迁移、公共契约或 IPC。

CI 通过 quality --app 逐包核对已登记的工作线，缺线列为待交付。整批另跑 --complete，八份任务均须 ready，七线 18 项和独立 20 项各自覆盖，不接受漏项、跳过、重复、错误包或进程失败。保留首次失败位置、实际 SHA、命令、计数与未测边界。技术通过不能替代非作者复核、原方签回和本人验收。
