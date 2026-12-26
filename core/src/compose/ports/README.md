# 受信会话的端口映射

## 模块边界

- 稳定约束 以当前受信会话核对主体、范围和权限，共用 Core 的连接。请求中自报的身份不能提升权限。
- 当前实现 材料授权先核对会话主体，再检查许可与范围。未登记范围时仍拒绝冒用其他主体。
- 演化条件 若调整一个授权来源必须改动其他端口，先找重复裁决。独立变化有各自的失败例后再重画边界。
- 入口 `ports/materials.rs#authorize`
- 反例 `tests/seams.rs#material_access_requires_the_session_actor_even_without_grant_rows`

| 要核对的行为 | 起点 | 失败场景 |
| --- | --- | --- |
| 材料主体与范围 | [材料](materials.rs) | [撤销与目标隔离](../tests/scope.rs) |
| 项目权限、目标与交付证据 | [项目](project.rs) | [过期确认](../tests/project.rs) |
| 原尝试核对及执行桥接 | [执行适配](../ports.rs)、[执行桥](bridge.rs) | [重复发送](../tests/chat_replay.rs) |
| 聊天绑定运行环境 | [环境](chat_harness.rs) | [路由失效](../tests/harness.rs) |
| 订阅、链接与快照 | [读权](events_access.rs)、[来源快照](snapshots.rs) | [撤权](../tests/revocation.rs) |
| 协作域所见的事实 | [宿主输入](coordination.rs)、[端口实现](coordination/facts.rs) | [参与关系](../tests/participants.rs) |

领域层保留事务和状态变化的决定权。这里负责把调用接到对应的事实来源。回到[会话入口](../README.md)。
