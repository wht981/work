# Delivery · 交付与验收

## DELIVERY-001 · 登记交付并比较版本

- 定义 有约定
- 产品 人的连续性
- 预期 手选交付后能找回并列的报告、目标和版本。
- 换序 新版本到达后重开旧版，按各自依据展示。
- 禁止 手选不启动模型，不把替代版本当自动验收。
- 模块 delivery
- 接口 delivery.RegisterDelivery delivery.ReadDeliveries
- 工单 #47 #72 #164
- 场景 T0 T8
- 检查 core/src/delivery/tests.rs#multi_artifact_delivery_gets_manifest_version_and_one_point_per_target core/src/delivery/tests.rs#register_rejects_bad_inputs_and_confirms_supersede_rules
- 缺口 多产物版本差异是否足以判断仍需本人试用。

## DELIVERY-002 · 核对依据能否复用

- 定义 有约定
- 产品 委托的连续性
- 预期 同目标、版本、标准及完全相同的任务集合才允许跨报告复用依据。
- 换序 任务只部分重叠，或混入另一任务的依据，整批拒绝。
- 禁止 不按名称或版本标签单独推定可复用，不部分采纳。
- 模块 delivery project
- 接口 delivery.LinkEvidence delivery.RecordDecision
- 工单 #72 #102 #109 #164
- 场景 T8
- 检查 core/src/delivery/tests/scope.rs#equal_scopes_can_reuse_evidence_across_reports core/src/delivery/tests/scope.rs#partial_overlap_and_mixed_empty_sets_never_match core/src/delivery/tests/scope.rs#one_foreign_item_rejects_a_mixed_pool_in_either_order
- 缺口 多项同时退回后重开，还要核实旧版本的解释是否清楚。

## DELIVERY-003 · 报告失效后查看原判断

- 定义 有约定
- 产品 人的连续性
- 预期 来源撤回时保留历史判断，显示无法继续核实的原因。
- 换序 暂缓后报告失效，再恢复应要求新依据。
- 禁止 不以缓存替代有效来源，不自动抹去决定。
- 模块 delivery materials
- 接口 delivery.MarkReportUnavailable
- 工单 #72 #164
- 场景 T8
- 检查 core/src/delivery/tests.rs#mark_report_unavailable_preserves_decisions_and_blocks_new_ones core/src/delivery/tests/locality.rs#unavailable_delivery_report_blocks_resume_without_extra_evidence
- 缺口 需核对材料撤权和跨端历史显示。

## DELIVERY-004 · 按判断点合并或拆开审阅

- 定义 有约定
- 产品 时间与专注
- 预期 可以聚合同一判断范围，也可以拆开逐项处理。
- 换序 聚合后标准变化或其中一项已完成，重新检查每一项。
- 禁止 不跨标准套用结论，不把一处认可扩展到整组。
- 模块 delivery
- 接口 delivery.RegroupDecisionPoints
- 工单 #72 #164
- 场景 T8
- 检查 core/src/delivery/tests.rs#regroup_merges_and_splits_only_open_matching_points core/src/delivery/tests.rs#regroup_rejects_mixed_criteria
- 缺口 组合顺序和分歧呈现仍需试用。

## DELIVERY-005 · 采纳、退回、暂缓和纠正

- 定义 有约定
- 产品 理解与成长
- 预期 记录明确选择与依据，重开可以追溯原始判断和后续纠正。
- 换序 两端同时操作，拒绝旧版本并按最新决定复核。
- 禁止 AI 检查结果不代替本人选择，退回不自动重启执行。
- 模块 delivery project
- 接口 delivery.RecordDecision
- 工单 #72 #164
- 场景 T8
- 检查 core/src/delivery/tests.rs#defer_resume_return_and_reason_rules core/src/delivery/tests.rs#corrections_change_conclusion_or_basis_and_keep_history core/src/delivery/tests/locality.rs#second_decision_event_failure_rolls_back_reopens_and_replays_once
- 缺口 需核对退回后的返工上下文与原报告关系。
