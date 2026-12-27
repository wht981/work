# Harness · 环境目录与能力

## HARNESS-001 · 查看可用环境和账号范围

- 定义 有约定
- 产品 自由组织
- 预期 区分环境、账号、档案、原生上下文与能力有效期。
- 换序 切换同名环境后丢弃另一账号的快照，重新核对可读范围。
- 禁止 不因列出客户端而自动启动、登录或选择模型。
- 模块 harness
- 接口 harness.ReadHarness harness.RefreshHarnessCapabilities
- 工单 #42 #69 #154
- 场景 chat.loading chat.empty T5
- 检查 core/src/harness/tests/directory.rs#read_returns_sessions_and_expiry_limitations core/src/harness/tests/directory.rs#same_name_environments_do_not_inherit_snapshots_or_grants
- 缺口 目录有记录不保证客户端可用，真实账户和协议能力单独验证。
