# C4 · 提案输入与交付版本由谁判断

从仓库根目录离线复跑。工作树模式含未忽略的新文件。指定完整提交时只读本地 Git 对象，使用运行工具所在可信树的分工和索引。

```sh
export CARGO_BUILD_JOBS=2
python3 -EsB tools/runtime-acceptance/task_boundaries/check.py
python3 -EsB tools/runtime-acceptance/task_boundaries/check.py --revision 5f3bb6fd0671c2f1f014fff67b3db2671cc1b49e
python3 -EsB tools/runtime-acceptance/task_boundaries/test_check.py
sh app/cargo.sh test --locked --offline -p records --test wave_c4
python3 -EsB tools/git_guard/client_wave.py --line C4
```

[批次表](../../git_guard/client_wave.py) 决定 C4 的输入和路径。[模块索引](../../git_guard/module_map.json) 定位所属域和首读声明，沿用 #90 的生产文件分类、私有引用和循环检查，以及 #104 的快照和 README 入口、反例解析。相邻域列表只用于导航。基线上 B1、B4、B5 分别有 6、6、4 个生产文件，另读下表两处范围外的规则或调用者。JSON 中 `files` 列出批次生产文件，`entries` 指向索引及反例，`decisions` 标出函数声明行，`errors` 标出新增重复或越层位置。发现问题、空线或索引失效时非零退出。

## 两类变化演练

下表路径相对 core/src。演练在内存中替换或追加源码片段，只验证检查器。产品实改文件为零，依赖与事务顺序保持原样。

| 变化 | 基线首读和观察 | 对照与定点建议 | 必须保留的相邻行为 |
| --- | --- | --- | --- |
| 输入版本在提案后撤回 | coordination/domain 下 proposal.rs 的 validate_content、selection.rs 的 step_versions、views/proposals.rs 的 proposals 都写了同一条可读、未撤回且版本非空的条件。改一次口径要比对三处 | 新增第四份时拒绝。演练将三份换成调用，剩一份定义。建议协调域在共同父模块内维护一个私有谓词，调用者只传当次读取的 InputRefFact。以后调整条件首读一处，改错误消息仍只读对应入口 | 三个阶段各自重读。保留提案拒绝、选择回滚和视图裁剪的区别。B4 的 swarm 继续调用 step_versions，选择不能批准执行 |
| 退回时提交了旧版本 | compose/delivery.rs 交给 delivery/decision.rs 的 record_decision，再经 eligibility.rs 的 current_point 核对交付、目标和版本。recheck.rs 复用 require_current，另验完整任务集 | 在装配处复制三字段比较，定义从一处增至两处，检查拒绝。保留 eligibility 的单一判断，调整版本条件只需先读 current_point 与 require_current。若复验清单规则增长，限在 recheck 内拆分任务集比对，保留整批写事务 | 交付判断不得调用派发。B4 由 dispatch/mod.rs 的 execution_submit_run 先登记再发送。grant 申请、核销和发前复查在不同时间取证，不能缓存批准结果 |

另在提案和交付装配注入公开的 execution_submit_run 调用，验证即使 Rust 可见也会被拦截。分组导入私有 eligibility 由原检查拒绝。注释、字符串、普通内联测试、不同对象的部分条件和两次调用同一公开入口为对照。基线已知的三份输入条件在原文件各容许一处定义，函数改名、提取后多次调用均可。仍显示全部位置。发现新增位置先核对真实语义，移除复制后重跑，勿通过增加例外放行。

B4 首版 `9a4fc4863548a547f284531ebdd13487ef982b54` 是可复跑的真实反例。用上述 `--revision` 替换基线，selection.rs 的 current_step_versions 与 selected_sources 各有一份判断，共四处，退出 1。同样复跑修订版 `85535bbca4079d7ef57daa16b76a8bc978ee36b3`，只改 selection.rs，两个调用者复用 readable_input_version，回到三处，退出 0。两处仍分别取证，保留各自错误处理、选择时的额外证据权限和登记后的额度语义。B4 经 submit_checked_task 登记是合法复用，交付侧调用 execution_submit_task 则越层。

## 行为核对与恢复

[具名测试](../../../core/tests/wave_c4.rs) 为三组独立合成数据分别建临时库，退出清理。它们没有将一次选择伪装成派发许可，也没有用一次运行伪造交付。

- 本地提案重放同一标识。来源撤回后再提案与选择均拒绝，旧提案维持原状态，视图裁掉输入。正常选择和拒绝都不产生执行事件。
- 另行批准后通过公开 Core 提交。模拟申请、启动、发送、释放各一次，回执未知时重开重放返回原尝试。批准后改目标版本则两次提交均拒绝，四项计数全零。
- 经公开交付入口登记报告交付，正确退回后重开重放只查到一份决定。错版退回在重开前后均拒绝，读回快照不变。

仅匹配上述两种字段结构和指定执行方法。字段顺序变换、反向条件、别名、同名方法、宏、复杂条件编译和动态调用须人工确认。当前静态检查只看所选文件和域根，仓库完整检查仍运行 `git work backend`。同批提交出现时分别按 SHA 查差异，再在隔离的同版组合复跑 C4 与 B1、B4、B5、B6。静态对照不能证明整链接通。失败时保留位置与 SHA，向唯一写入者登记 relay，修复后重跑同一反例。
