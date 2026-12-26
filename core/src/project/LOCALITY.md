# #111 项目域的两次变化演练

比较 `46156f8`（在 `9b99ac8` 上只加回归与任务记录）和 `9139a46`。两个版本使用相同的 [guards.rs](tests/guards.rs)、内存 SQLite 及模拟端口。下文行号对应这两个提交，路径相对本目录。两次实验各在隔离副本改一处判断，恢复后才开始下一次。

## 解除后，旧窗口能否恢复已失效的关联

从 `SetTaskLink` 建立 Chat 关联，再解除，端点对的修订从 1 变为 2。旧窗口拿 1 新建必须报 conflict。重放先前的建立和解除请求仍返回各自的首次结果，两向读均无现行关系，历史仍有两条。只有新请求拿 2 才能重建为 3。

- 旧版先读 `domain.rs:1790–1841` 的判断和写入、403–429 的端点查询、531–587 的历史与事件。还要对照 1843–1932 的转移，三处各写一份同样的关系插入语句。实改 `domain.rs:1812`。
- 新版先读 [domain.rs:177–225](domain.rs) 和 [links.rs:29–55](domain/links.rs) 的端点查询。实改 `domain.rs:199`。判断分支返回前没有写，成功路径只交给 `edit` 一个含新标记与修订的 Pair。改判断无需复制转移的 SQL、变更号或时间戳。核查持久化时两条路径共用 `Pair::save` 与 `Change::emit`，转移一次传入固定两个端点。
- 在上述位置给 `if revision_now != req.expected_revision` 追加 ` && mark_now.is_some()`。这使已解除的空标记绕过检查，`removed_pair_cannot_be_revived_by_a_stale_writer` 报“应当失败”。同号重放与新请求不能混为一谈。

## 解除前置条件时，前置任务已经推进

给任务添加条件，让前置任务开始执行，再用前置任务的旧修订解除条件。即使目标任务修订正确，也应报 conflict。换成当前修订后，解除只推进目标任务一次，重放不再推进。

- 旧版先读 `domain.rs:1219–1309`，实改 1242。核对读回等待、移除阻塞及清理还要分别查 `task_view`（1021）、预览（2023）和确认（2192）内的图查询。
- 新版先读 [dependency.rs:77–168](domain/dependency.rs)，实改 100。反向阻塞、等待投影与清理都在同一文件第 10–76 行。预览和任务视图只消费结果，不再直接访问依赖表。改前置规则无需读端点对的 SQL，也不改参与或验收端口。
- 将 `prerequisite.task.revision != req.prerequisite_revision` 中的 `!=` 换成 `<`。这会放行旧修订，`unlink_requires_current_prerequisite_and_rolls_back_late_failure` 报“应当失败”。

## 失败与恢复

两类命令仍由同一 `write` 事务提交（旧 `domain.rs:679`，新 [journal.rs:166](domain/journal.rs)）。在写入前置变更的请求回执前、转移到第二端的事件前分别用临时触发器中止。两次均返回 unknown，核对 [Rig::dump](tests.rs) 所列 12 张表与调用前相同，移除触发器后重试成功，同号再调用没有新写入。这里已知本地事务回滚，不推论外部执行未知时可自动重发。

邻居复核保留了[转移](tests/transfer.rs)、[删除阻塞与关联失效](tests/removal.rs)、[撤权与双向查询](tests/links.rs)、[项目不能写参与身份](tests/project_links.rs)和[验收缺失时拒绝](tests/transition.rs)。原 40 个测试函数体保留。没有改变公开方法签名、表结构或跨域依赖。生产实现 `domain.rs` 从 2235 行降到 293 行，连同私有模块合计 2379 行，净增 144 行，包括显式导入和封装关联写入的 Pair、Change。两次改错从共改一个文件变成各改一个文件，不据此推算 token 节省。

## 复跑

从仓库根目录分别把两个版本导出到新的临时目录。例如 `d=$(mktemp -d)`，`git archive 46156f8 | tar -xf - -C "$d"`，在该目录执行以下命令。每次只在副本改错，先跑第一条，恢复原文件再跑第一条，最后比较相邻模块和整库。

```sh
sh core/src/project/run_tests.sh --lib project::
sh core/src/project/run_tests.sh --lib -- coordination:: delivery:: compose::
sh core/src/project/run_tests.sh --lib
```

实测基线 405 项库测试通过。两个对照版本均为项目 43 项通过，每次改错 42 项通过、仅对应的 1 项失败，恢复后 43 项通过。相邻过滤各 132 项通过（协作 64、交付 40、装配 28），整库各 408 项通过，已含项目域和邻居，不叠加计数。

回退可在隔离副本恢复 `46156f8` 的项目域并重跑，不需要迁移数据。未覆盖真实身份、跨进程竞争或断电恢复。
