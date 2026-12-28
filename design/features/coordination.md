# Coordination · 团队与邀请

## COORDINATION-001 · 建立团队并查看参与关系

- 定义 有约定
- 产品 自由组织
- 预期 保存团队，按可读范围查看角色、成员和项目关联。
- 换序 编辑成员后提交旧修订，应先重读再决定。
- 禁止 不因加入团队获得其他人记忆、工具或外发权限。
- 模块 coordination project
- 接口 coordination.ReadCoordination coordination.SaveTeam
- 工单 #45 #71 #158
- 场景 T7
- 检查 core/src/coordination/tests.rs#t04_participation_project_projection_and_team_revision core/src/coordination/tests.rs#t07_permission_and_identity_before_dedup_cache
- 缺口 成员关系的单测不能替代多人群聊和执行授权验收。

## COORDINATION-002 · 决定何时接收邀请

- 定义 有约定
- 产品 时间与专注
- 预期 按本人选择提示、稍后处理或静音，能查看积压项。
- 换序 已静音时遇到重复提醒，避免再次打断。
- 禁止 不在静音后自动同意，不依靠闲置时间猜测许可。
- 模块 coordination
- 接口 coordination.SetInvitation
- 工单 #71 #161
- 场景 —
- 检查 core/src/coordination/tests.rs#t22_invitation_timing_mute_prompt_once_and_backlog
- 缺口 实际打断的时机、频率和静音范围需要本人评估。
