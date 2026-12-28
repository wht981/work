# Dispatch 存储与写权释放

## 模块边界

- 稳定约束 已受理的 Run 收到终态回执后，只有全部原审批都已解决才能释放原线程写权。释放实例租约不会释放逻辑写权。
- 当前实现 回执先到时，`receipt.rs` 用 `pending_approval` 决定终态写权。审批后解决时，`approval.rs` 在同一笔审批事务内调用 `release_writer_if_idle`，重读终态和剩余审批再释放。
- 演化条件 新增终态或审批状态时，先核对两种到达顺序是否仍采用一致条件。若判断开始分歧，收拢状态判定，保留调用方的事务和跨账本互斥。
- 入口 `store/runs.rs#release_writer_if_idle`
- 反例 `tests/receipts.rs#pending_approval_fences_writer_release_until_resolved`

在仓库根运行以下命令。首例先收到失败回执，再从相同路由提交，预期拒绝且外调为零。解决原审批后，新提交只发送一次。第二例在登记末段注入故障，验证许可、额度、写权、请求和 Chat 关联一起回滚。

```sh
sh app/cargo.sh test --locked --offline -p records --lib pending_approval_fences_writer_release_until_resolved
sh app/cargo.sh test --locked --offline -p records --lib late_request_failure_rolls_back_the_entire_registration
sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::approval::rejected_answer_
```

最后两项用例交换终态回执和路由拒绝答复的顺序。`invalid` 禁止重答，原审批仍未解决。
数据库重开后同线程新请求不能核销或发送。受信适配器核实原归属后，按本地
`approval_id` 记录原生解决事实，重复确认不能改写决定。仅凭原生审批号不能定位本地审批。

提交事务归 [Dispatch](../README.md) 的 `submit.rs`。存储层使用 Core 的连接，不申请实例、不发送、不负责厂商协议或进程回收。
