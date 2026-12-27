# Execution · 授权、审批与中断

## EXECUTION-001 · 发起前核对范围和许可

- 定义 有约定
- 产品 委托的连续性
- 预期 列明本次动作、目标和有效期，由有权者决定本次许可。
- 换序 申请后范围变化，旧确认不得继续。
- 禁止 查阅不授予权限，拒绝不产生运行。
- 模块 dispatch
- 接口 execution.ReadExecutionScope execution.RequestExecutionApproval execution.DecideExecutionGrant
- 工单 #43 #70 #156
- 场景 chat.denied
- 检查 core/src/dispatch/tests/grants.rs#request_and_decide_grant_lifecycle core/src/dispatch/tests/grants.rs#decide_rejections_write_nothing
- 缺口 需核对同一授权在多个入口的核销边界。

## EXECUTION-002 · 回答指定运行的审批

- 定义 有约定
- 产品 委托的连续性
- 预期 按身份、服务代次、线程和原请求定位一次审批。
- 换序 切换窗口后 A 的审批仍属于 A，旧代次的答复无效。
- 禁止 不将可见审批变成可批准权限，不重复答复。
- 模块 dispatch codex
- 接口 execution.AnswerRunApproval
- 工单 #16 #70 #156
- 场景 T2 T5
- 检查 core/src/dispatch/tests/approval.rs#answer_approval_once_and_replay_without_reanswer core/src/dispatch/tests/approval.rs#answer_approval_rejections_generation_expiry_revocation
- 缺口 实际多客户端的中断、重放及路由仍需单独验收。

## EXECUTION-003 · 只停止指定运行

- 定义 有约定
- 产品 时间与专注
- 预期 核对原始目标后只向这一轮发送一次停止请求。
- 换序 停止与终态同时到达，重新读取原运行状态。
- 禁止 不结束兄弟运行，不把提出中断当成已经停止。
- 模块 dispatch pool
- 接口 execution.StopRun execution.ReadRun
- 工单 #26 #70 #156
- 场景 T2 T3
- 检查 core/src/dispatch/tests/stop.rs#stop_run_targeted_once_and_rejections
- 缺口 需按具体客户端确认停止后外部工具是否仍在运行。

## EXECUTION-004 · 核对工具结果是否已交回

- 定义 有约定
- 产品 委托的连续性
- 预期 只读核实原工具和原尝试的交还记录，区分未交回与未知。
- 换序 查询在途时收到确认，按版本合并，不重复回传。
- 禁止 不由查询触发交还或启动新的父运行。
- 模块 dispatch coordination
- 接口 execution.ReconcileToolReturn execution.ReturnToolResult
- 工单 #70 #156 #163
- 场景 T10
- 检查 core/src/dispatch/tests/tool_lookup.rs#reconcile_tool_return_dedicated_path_and_proof core/src/dispatch/tests/tool_lookup.rs#tool_return_received_ack_does_not_duplicate_after_concurrent_update
- 缺口 需核对等待中的工具、已结束父运行和不支持追查的客户端。
