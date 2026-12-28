# Files · 材料、引用与工作位置

## FILES-001 · 登记材料并查看差异

- 定义 有约定
- 产品 人的连续性
- 预期 手选材料后从已知版本查看差异和缺失原因。
- 换序 重复登记同一请求，不能新增重复版本。
- 禁止 不主动遍历整个目录或自动披露内容。
- 模块 materials
- 接口 files.RegisterMaterial files.BrowseMaterials
- 工单 #46 #68
- 场景 T6
- 检查 core/src/materials/tests/register.rs#register_browse_and_idempotent_requests core/src/materials/tests/browse.rs#browse_diff_and_missing_after_content_cleared
- 缺口 需核对大材料、二进制和无权限目录的提示。

## FILES-002 · 挑选引用、预览与移除

- 定义 有约定
- 产品 人的连续性
- 预期 先选定片段，复核实际引用范围和去向，可撤下。
- 换序 材料在预览后变化，需核对版本和反向选区。
- 禁止 选择整份文件也不代表同意外发。
- 模块 materials chat
- 接口 files.SelectReference files.PreviewReference files.RemoveReference
- 工单 #68 #160
- 场景 T6
- 检查 core/src/materials/tests/references.rs#select_reference_utf16_reverse_ranges_and_remove
- 缺口 选区测试只验证部分链路，预览去向和实际披露一致性待验。

## FILES-003 · 限定工作位置与可读片段

- 定义 有约定
- 产品 委托的连续性
- 预期 按授权主机和目录核实位置，只读取指定版本和片段。
- 换序 读取在途时来源或身份变化，返回前重新核对。
- 禁止 不跨主机沿用旧许可，不默认开启写权限。
- 模块 materials
- 接口 files.InspectLocation files.ReadMaterial
- 工单 #68 #159
- 场景 T6
- 检查 core/src/materials/tests/location.rs#inspect_location_scope_denial_clarify_project_and_no_implicit_grant core/src/materials/tests/read.rs#read_material_version_drift_and_revoke_between_read_and_return
- 缺口 需跨适配器复验位置核实和读权撤销。

## FILES-004 · 批准披露后撤回来源

- 定义 有约定
- 产品 委托的连续性
- 预期 仅按已批准范围披露，撤回后停止新读取并列明留存副本。
- 换序 披露结果不明时撤权并重开，保留原尝试状态。
- 禁止 不补发，不声称已经撤回接收方的副本。
- 模块 materials dispatch
- 接口 files.DiscloseReference files.RevokeSource
- 工单 #68 #160
- 场景 T6 T9
- 检查 core/src/materials/tests/disclose.rs#disclose_approval_idempotency_unknown_and_errors core/src/materials/tests/source.rs#revoke_source_clears_cache_and_lists_retained_copies
- 缺口 重开后留存副本在跨环境交接中的处理仍需实测。

## FILES-005 · 查看仓库与工作树状态

- 定义 有约定
- 产品 自由组织
- 预期 区分已知记录和刚核实的主机状态，普通目录可独立使用。
- 换序 核实途中分支移动或账号变更，旧观察不能支持后续修改。
- 禁止 不自动 fetch、切换分支或更改文件。
- 模块 materials
- 接口 files.ReadGit files.InspectGit
- 工单 #68 #159
- 场景 T6
- 检查 core/src/materials/tests/git_inspect.rs#git_optional_degradation_inspect_read_and_branch_move core/src/materials/tests/git_inflight.rs#r2_inspect_git_inflight_revoke_account_and_unavailable
- 缺口 需与真实受限主机的只读结果对照。

## FILES-006 · 核对 Git 计划并单次提交

- 定义 有约定
- 产品 委托的连续性
- 预期 先预览影响，再按冻结版本、动作和独立许可执行一次。
- 换序 预览后工作树有新内容或许可过期，应停止并重新核对。
- 禁止 不默认清理用户改动，不重试结果未知的操作。
- 模块 materials dispatch
- 接口 files.PreviewGit files.SubmitGit
- 工单 #68 #159
- 场景 T6 T9
- 检查 core/src/materials/tests/git_preview.rs#preview_git_risks_and_frozen_plan core/src/materials/tests/git_facade.rs#preview_git_through_core_requires_fresh_plan_and_never_resends_unknown
- 缺口 产品 Git 路径与开发仓库的分支管理分开验收。
