# 对话动作

## 模块边界

- 稳定约束 旧草稿修订不能覆盖新稿。保存时验证选区、材料和版本，恢复旧稿只提供预览。
- 当前实现 [打开草稿](../actions.rs)只分配稳定 ID。[接续点](checkpoints.rs)在事务内落稿和事件。[读取](read.rs)提供恢复视图。
- 演化条件 修改位置或材料规则时先对照保存与恢复的失败路径。预览和写入的权限边界分别保留。
- 入口 `actions/checkpoints.rs#relocate_checkpoint`
- 反例 `tests.rs#relocate_rejects_wrong_material_and_stale_confirmation`

[生命周期](lifecycle.rs)维护分叉、归档及删除预览依据。[目标](targets.rs)维护选择序号和目录。[消息](messages.rs)保存引用和追加纠正记录。纠正只影响后续请求的[发送冻结](../send/README.md)。

从仓库根复跑 `sh core/src/chat/run_tests.sh --lib relocate_rejects_wrong_material_and_stale_confirmation`。[返回对话模块](../README.md)
