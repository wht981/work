# Project · 组织项目与任务

## PROJECT-001 · 创建项目并辨认同名项

- 定义 有约定
- 产品 自由组织
- 预期 空建项目后按身份找回，可另选已核实的来源。
- 换序 来源失效或碰上同名项目时保留选择，要求重新辨认。
- 禁止 不默认建 Git 仓库或绑定目录。
- 模块 project
- 接口 project.CreateProject project.ReadProject
- 工单 #44 #67
- 场景 —
- 检查 core/src/project/tests/projects.rs#create_project_minimal_without_git_or_source core/src/project/tests/projects.rs#read_project_ambiguous_name_and_missing
- 缺口 同名项目在客户端的区分方式待试用。

## PROJECT-002 · 改名、归档或恢复项目

- 定义 有约定
- 产品 自由组织
- 预期 只修改当前版本的项目，归档后能找回原关联。
- 换序 旧页面在另一端变更后提交，先核对修订。
- 禁止 不连带删除对话、材料或实际文件。
- 模块 project
- 接口 project.ChangeProject
- 工单 #44 #67
- 场景 —
- 检查 core/src/project/tests/projects.rs#change_project_intents_and_noop
- 缺口 需组合复验归档时的运行、通知和列表筛选。

## PROJECT-003 · 连接或移除项目关联

- 定义 有约定
- 产品 自由组织
- 预期 把对话、任务或工作位置与项目关联，可单独解除。
- 换序 解除后重新连接，迟到的旧请求不得覆盖新关系。
- 禁止 关联不授予磁盘读写或外部访问权。
- 模块 project materials
- 接口 project.SetProjectLink
- 工单 #67 #68 #159
- 场景 T6
- 检查 core/src/project/tests/project_links.rs#set_project_link_unlink_replay_no_revive_and_aba
- 缺口 核对跨项目引用与位置失效的提示。

## PROJECT-004 · 把目标拆成任务

- 定义 有约定
- 产品 委托的连续性
- 预期 从目标建立任务，查看子任务和父项变化。
- 换序 两个客户端同时拆分，写入失败时回到一致的树。
- 禁止 不因拆分直接启动执行或默认创建 Bot。
- 模块 project coordination
- 接口 project.CreateGoal project.CreateTask project.ReadTask
- 工单 #67 #162
- 场景 T7
- 检查 core/src/project/tests/tasks.rs#create_goal_and_event core/src/project/tests/tasks.rs#create_task_split_updates_parent_atomically
- 缺口 需演练拆分期间父项被取消及不同读权。

## PROJECT-005 · 查看依赖并判断能否开始

- 定义 有约定
- 产品 委托的连续性
- 预期 声明前置条件，展示未就绪原因，满足条件后重新核实。
- 换序 先后添加反向依赖，应拒绝形成环。
- 禁止 不能把已提交当作已通过，不能自行开工。
- 模块 project coordination
- 接口 project.SetTaskDependency project.ReadTask
- 工单 #67 #162
- 场景 T7
- 检查 core/src/project/tests/dependency.rs#task_dependency_cycle_and_condition_rules
- 缺口 跨任务图与交付修订的就绪判断待联调。

## PROJECT-006 · 暂停、恢复和提交任务

- 定义 有约定
- 产品 时间与专注
- 预期 暂停时能看见阻塞原因，恢复后依据有效交付发起验收。
- 换序 先暂停再收到旧尝试的结果，核对后再决定是否恢复。
- 禁止 不把恢复任务解释为重发请求或自动完成。
- 模块 project dispatch delivery
- 接口 project.ChangeTask
- 工单 #67 #156 #164
- 场景 T8 T9
- 检查 core/src/project/tests/transition.rs#pause_blocks_submit_and_resume core/src/project/tests/transition.rs#submit_and_complete_review_required
- 缺口 任务状态与外部进程是否继续工作要分别验证。

## PROJECT-007 · 切换负责人并保留原关联

- 定义 有约定
- 产品 自由组织
- 预期 分别查询相关项和负责项，交接时更新两端。
- 换序 交接中第二端写入失败，应保持原负责人。
- 禁止 不得转移旧授权、私人记忆或在途回执。
- 模块 project coordination
- 接口 project.ReadTaskLinks project.SetTaskLink project.TransferTaskLink
- 工单 #67 #71 #163
- 场景 T7
- 检查 core/src/project/tests/links.rs#task_links_two_way_independent_and_filters core/src/project/tests/transfer.rs#transfer_rules_and_atomic_rollback
- 缺口 任务与多条对话并存时的历史归属需复验。

## PROJECT-008 · 预览删除影响再确认

- 定义 有约定
- 产品 人的连续性
- 预期 先列出受影响的关联和子任务，核对后再确认。
- 换序 预览过期或子项修订已变，必须重新预览。
- 禁止 不顺带清理磁盘、工作树或原生历史。
- 模块 project materials
- 接口 project.PreviewRemoval project.ConfirmRemoval
- 工单 #67 #68
- 场景 —
- 检查 core/src/project/tests/removal.rs#project_removal_preview_confirm_and_blocked core/src/project/tests/removal.rs#removal_preview_expired_and_unknown
- 缺口 需验证跨项目材料、确认后重开和已失权时的可见范围。
