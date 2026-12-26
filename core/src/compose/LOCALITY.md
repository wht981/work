# 会话接线的两次变化演练 · #113

从 [模块边界](README.md) 和 [端口映射](ports/README.md) 进入。比较基线 `9b99ac8`、补上相同反例的 `e086ef5` 和本分支提交。改错只在隔离副本进行。每次只改下表中一个文件的一处表达式，恢复以后再做另一项。

| 用户动作 | 原先要核对的代码 | 现在要核对的代码 | 仍由谁决定 |
| --- | --- | --- | --- |
| 只有读权的用户创建项目，随后有写权的人用同一请求创建 | `mod.rs` 中的 project_actor、compose_create_project 和内嵌的三个适配器。更改共用装配要对照 12 个副本 | [project.rs](project.rs) 的 compose_create_project 选择 write，with_project 先判权限，再绑定同一连接、主体、目录与交付证据。改装配只需检查一处 | 会话提供主体与当前权限，项目域处理创建、事务和重放。无需了解材料如何读取细粒度许可 |
| 材料请求自报其他主体，许可表中没有匹配记录 | `ports.rs` 的 MaterialsAccessAdapter::authorize 和 `mod.rs` 的材料调用。装配散在 13 个操作内 | [ports/materials.rs](ports/materials.rs) 的 authorize 先拒绝不匹配的主体。[materials.rs](materials.rs) 的 with_materials 一次绑定当前会话、时间和连接 | 端口给出授权结果，材料域决定后续操作。无需了解项目目标、交付和事件投影 |

两项都还要核对 `mod.rs` 中 SessionPrincipal 的 has 和 actor_id，以及 [测试](tests/seams.rs) 中的真实入口。原来两个实现文件分别为 1354、2582 行，当前根文件分别为 262、246 行。项目入口 186 行，材料装配 164 行、材料端口 229 行。局部演练前后都只改一处。收益在于修改共用装配时不再逐个同步副本。文件行数不能换算成实际阅读量或 token。

## 在两个版本各做一遍

在每个版本的临时副本先运行以下命令，确认没有过滤掉全部样例。然后按下述顺序逐个注入错误，每次重跑第一条，恢复该文件后再重跑。

```sh
sh app/cargo.sh test --locked --offline -p records --lib compose::
sh app/cargo.sh test --locked --offline -p records --lib
```

1. 在 compose_create_project 内把写权限要求改成读权限。前版只改 mod.rs，后版只改 project.rs。两版的 `read_only_actor_cannot_consume_a_create_request` 均未收到 Denied，29 过、1 失败。还原后 30 过，拒绝时数据库变更数不增加，授权后同一请求再次提交返回原项目。
2. 把 authorize 中的 `request.actor != self.session.actor_id` 改为 `request.actor.is_empty()`。前版只改 ports.rs，后版只改 ports/materials.rs。两版的 `material_access_requires_the_session_actor_even_without_grant_rows` 和 `materials_access_idempotency_events_auth_legacy_lookups_and_multi_source_repo` 都失败，28 过、2 失败。还原后 30 过，合法主体获准，两个检查均无写入。

## 核对范围与剩余依赖

- 基线核心库 405 项通过，含接线 28 项。增加上述两个反例后，拆分前后接线均 30 项通过，拆分后核心库 407 项通过。原测试名和断言保留，按场景移动到 tests/，筛选优先用函数名。用 [写权](tests/writer.rs)、[核对](tests/chat_replay.rs)、[撤权与未知](tests/revocation.rs)、[事务回滚](tests/rollback.rs) 和 [订阅](tests/subscriptions.rs) 复验相邻路径。
- 子目录新增的公开声明来自移动。对照两个版本的源码，92 处 pub 函数、结构体和类型声明签名相同，项目各入口的读写选择序列相同。原路径由域根导出，未新增对外协议。测试使用临时 SQLite、合成身份与模拟端口，未接真实进程、账户或桌面。
- [协作事实](ports/coordination/facts.rs) 的 508 行是同一个 CoordinationFactsPort 实现。若某类查询开始需要独立的来源或变更周期，先用相应拒绝用例验证，再抽出私有读取方法。共享测试夹具保留在 tests.rs。材料端口仍依赖 dispatch_grant 与 dispatch_scope 的存储结构，表变更须联测撤权。未移动数据归属，也未解决跨域存储依赖。
- 回退时按授权反向提交接线和配套测试路径的变化，保留两个基线反例。无需迁移或重建数据。
