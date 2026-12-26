# 协作视图

## 模块边界

- 稳定约束 已删除容器的参与关系不能出现在页面。读取时只报告缺口，解除关系需要另行预览和授权。
- 当前实现 [读入口](../views.rs)校验主体、范围和分页游标。[参与者视图](participants.rs)按水位、容器与可见性筛选候选，复用[参与资格](../participation.rs)后分页，再补齐本页用户、团队与 Bot。
- 演化条件 若新增视图过滤改变项目成员事实或清理修订，先区分页面可见性与关系写入。分页调整也要复验撤权和删除。
- 入口 `domain/views/participants.rs#participants`
- 反例 `tests.rs#t05_deleted_container_hidden_and_impact_cleanup`

从仓库根运行 `sh core/src/coordination/run_tests.sh --lib t05_deleted_container_hidden_and_impact_cleanup`。删除 C1 后页面应报告 container-deleted，预览仍能查到两条待清理关系。旧预览不能清除后来变化的关系。项目成员只读投影和派发许可保持不变。

[返回协作域](../../README.md)
