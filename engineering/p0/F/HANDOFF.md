# P0-F · 独立验收与失败样例 · R1

```sh
python3 /Users/hotan/.codex/worktrees/p0-f-validation/work/engineering/p0/F/check.py
```

**实测结果与预期一致**。正确组 23/23 通过，错误组 23/23 在指定字段被拦截，命令返回 0。每行显示错误行为、字段、预期和实得。正式产品未测。

[工单 #11](https://github.com/wht981/work/issues/11) · 分支 `p0/11-f-validation` · 基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e` · 工作树 `/Users/hotan/.codex/worktrees/p0-f-validation/work`。R1 的提交以交付回复和该分支 Git 记录为准。

## 00 先拦什么

在工作树根运行 `python3 engineering/p0/F/check.py --list-00` 可按以下顺序筛出 17 例。优先级是 F 的实施建议。前两档先验证拒绝，再验证重开与证据。任何越权、重复动作、版本误认或草稿丢失都应暂停对应能力。

| 顺序 | 样例 ID | 通过条件 |
| --- | --- | --- |
| 00-0 首条拒绝 | no-grant | 可信进程明确拒绝，模拟接入记录为空。只看界面错误提示不足以判定通过。 |
| 00-1 派发前复核 | forged、expired、revoked、changed、scope | 界面自报批准、登记后过期或撤权、目标换版、扩大范围均为零调用。 |
| 00-1 重复受理 | repeat、collision、spent | 第一次调用一次。相同请求返回原受理单，改内容报冲突，换标识也不能复用已核销许可。后续调用增量均为零。 |
| 00-1 决定版本 | stale-decision | 旧窗口不能把 B 的决定写到 C。 |
| 00-2 导入与版本 | external-c、reimport-c、late-b | 首次导入 C 无本地尝试，重复不增加证据。B 自动测试、C 人工接受、原尝试待核对可并存。 |
| 00-2 恢复 | disconnect、reopen、restore、old-window | 断线两例各含首次派发一次，草稿两例均为零调用。回执丢失且无法核对时保留未知。重开保留原文位置、焦点和未发草稿，旧修订写入报冲突。 |

后续 6 例供 01–04 复核。ack-lost-link 区分已有受理单与完成，name-clash 要求同名项目先辨认，opinions 保留一个决定下的两份相反依据及一项未知，event-clash 保留同来源同事件的冲突，cache 禁用已撤权的缓存，stop-late 保留停止请求后才见到的实际改动。

## 观测与复跑

[样例](cases.json) 的每个键代表独立场景。按 initial 准备合成状态，按 events 的顺序施加事件。时间采用样例内时钟。甲、乙是两个项目，A、B、C 是版本。每例从空调用记录开始，跨重开累计。手选导入、回执和迟到报告是输入，不增加外部调用次数。

- expected.calls 按发生顺序列出模拟边界收到的全部调用，长度必须为 call_count。记录动作、对象和版本，次数相同但目标错误也失败。
- expected.evidence 列出需可追溯的证据，expected.visible 列出用户可见事实。selection 为从 0 开始的字符区间，两个端点相同表示光标。数组按样例顺序规范化，JSON 对象键顺序不限。
- failure 是本例重点失败行为，probe 指定错误组唯一改变的字段。缺例、多例、少字段、额外字段或值不符都会拒绝。字段仅用于 F 的合成观测，未规定产品文案或公共接口。

在工作树根用 Python 3.9+ 标准库运行。下列命令均已在 Python 3.9.6 实测。

```sh
python3 engineering/p0/F/check.py --check engineering/p0/F/good.json
python3 engineering/p0/F/check.py --check engineering/p0/F/bad.json
python3 -B engineering/p0/F/test_check.py -v
```

[正确组](good.json) 返回 0，差异 0 处。[错误组](bad.json) **预期返回 1**，列出 23 处差异。输入不可读、重复键等无效输入返回 2。[命令行测试](test_check.py) 5 项通过，包括逐次仅替换一个反例、同次数错项目、光标与焦点变化、布尔值被数字替代、缺例和非法 JSON。测试临时目录在 F 内自动清理。仓库 Git 保护测试 24 项通过，quality.py 通过，根工程尚未创建，应用检查未运行。

## 接手与限制

[检查器](check.py) 只比较已给出的观测，不执行事件。全部调用记录来自合成数据。未验证真实进程的授权、持久化、重开、焦点、并发或隔夜体验。缺失的外部调用若未被采集，检查器无法自行发现。

00 从 no-grant 开始，用模拟接入独立计数，分别采集可见状态和可查证据。按 good.json 的形状导出整组观测，再用 `--check` 比对。不要把 expected 复制成产品实测。04 按相同事件顺序独立重放，记录实际版本与未测项。依据见[验收设计](../../VALIDATION.md)、[架构第 6 节](../../ARCHITECTURE.md)和[00 工作单](../../DELIVERY.md)。

**本人反馈**　R1 待验收，独立审查待进行。当前无阻塞，无需本人决定。
