# 项目命令的提交与回放

## 模块边界

- 稳定约束 一个请求在同一连接上提交当前值、历史、事件和首次结果。中途失败必须全部回滚。
- 当前实现 journal.rs 冻结请求并开启一次事务。各动作借用连接，关联转移的两端共享一个变更号。
- 演化条件 如果需要跨事务调用外部服务，先核对未知结果与重试语义，不能在写事务里自行补发。
- 入口 `domain/journal.rs#write`
- 反例 `tests/guards.rs#transfer_second_event_failure_rolls_back_both_endpoints`

单对编辑先核权限，再进 [write](journal.rs)。[links.rs](links.rs) 在同一事务中写关系、历史和变更事件。
转移时原端降为相关、新端升为负责。第二端事件失败时，第一端也必须回滚。
前置依赖由 [dependency.rs](dependency.rs) 修改，最后登记请求结果失败时不得留下边、任务修订或事件。

从仓库根目录复跑 `sh core/src/project/run_tests.sh --lib project::tests::guards`。
同号同内容返回首次结果，同号换参拒绝。重放成功不等于重新拥有被撤销的权限。
动作入口与只读端口见[项目域导航](../README.md)。
