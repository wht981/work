# 核心模块演化索引

按[复核流程](../MODULES.md)使用。优先读域内 README 的「模块边界」。入口和反例路径相对对应领域根目录。下列四域在并行重构，段落仅供原 README 尚未迁入规则时使用。竖线列出旧路径和新路径，同一提交必须恰有一个匹配声明。

迁移时在域内 README 增加完整的「模块边界」，再由治理方移除对应过渡段。不得把新域登记在这里。父文档只链接有独立规则的子模块，参见[材料](../../core/src/materials/README.md)和[Git 计划](../../core/src/materials/domain/git_plan/README.md)。

## dispatch

- 稳定约束 派发核销许可并登记尝试。未知回执不重发，审批与进程回收各自独立。
- 当前实现 从只读核对入口查请求去重和查询条件。定向回执须按原尝试复核，不能信任当前窗口。
- 演化条件 当新增回执来源需要改变授权核销时，复核观察与发送的职责，保留原子事务。
- 入口 `mod.rs|reconcile.rs#execution_reconcile_run`
- 反例 `tests.rs|tests/reconcile.rs#reconcile_run_at_most_once_per_q_and_replay`

## coordination

- 稳定约束 参与资格和角色由协作模块核对，实际发送由派发模块执行。停用不得复活过期提议。
- 当前实现 从参与关系写入口对照读取视图。先区分停用、删除和角色权限。
- 演化条件 当资格变更在读写两处重复判断，演练合并规则，并验证旧提议仍无法执行。
- 入口 `domain.rs|domain/participation.rs#set_participation`
- 反例 `tests.rs#t09_bot_disable_enable_pauses_director_stales_proposals_keeps_runs`

## delivery

- 稳定约束 本人决定必须绑定对应交付与版本，旧依据不能替新版本背书。
- 当前实现 从决定入口跟踪判断点、依据分配和原子写入。跨任务范围仍须单独验证。
- 演化条件 若证据列表与验收路径判断不一致，先用同目标跨任务反例检验归属再调整职责。
- 入口 `mod.rs|decision.rs#record_decision`
- 反例 `tests.rs#frozen_method_mismatch_is_no_support`

## events

- 稳定约束 摄入去重、投影和进度一起提交或回滚。权限变化后不得暴露旧缓存。
- 当前实现 从事件摄入入口跟踪同批去重和过期修订。订阅位置不负责授权。
- 演化条件 若调整过期返回会改变去重行为，分开演练游标与摄入，保留同一事务。
- 入口 `domain.rs#ingest_events`
- 反例 `tests.rs|tests/dedup.rs#stale_lower_revision_never_regresses_or_resurrects`
