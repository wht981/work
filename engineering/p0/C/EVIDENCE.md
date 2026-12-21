# C1 · 脱敏验证记录

2026-12-21，macOS 26.6.2 arm64，Python 3.9.6。只使用标准库。下列命令均在本目录运行。对照[能力表](README.md)阅读，尤其注意错误响应的适用范围。

## 模拟成功和拒绝

`python3 -E -s -B test_read.py` 得到 `Ran 9 tests … OK`。最初在实现前运行因缺少 probe 模块失败。最终[测试](test_read.py)记录传给替身的全部出站消息，与[真实探针](blank.py)共用[方法和参数检查](probe.py)。模拟仅保留断言需要的字段，未验证完整响应格式。

| 合成输入 | 观察 |
| --- | --- |
| 允许读取指定线程、轮次 C，第一页带旧页游标 | 顺序为 initialize → initialized → thread/read → thread/turns/list → thread/items/list。只取一页轮次头和一页指定条目，无列表、恢复、派生、执行或审批回复 |
| 未获准、额外要求全量、换目标 | 未获准时零消息。参数越界在发送前拒绝 |
| 错线程、B 迟到、明细属于别的轮次 | 停在发现不一致的那一步，拒绝归入 C |
| 同时等待审批和输入，轮次未完成、失败、中断或状态陌生 | 不读明细，不回答审批 |
| 方法不可用、请求 ID 错配、审批请求、意外启动事件、读中断线 | 无下一次请求，无恢复或重发。只返回未知 |
| 注入恢复、新建、派生、执行、操控、账号读取、标记已读、陌生方法或批准回复 | 发送检查拒绝。此处只验证探针，未实现 00 的授权机制 |

## 空白二进制

`python3 -E -s -B blank.py` 连续三次通过相同断言。摘要固定为 `0c74a23811249746933bfb63fa345d14486cd88f199701b600ea503466e27532`，对应本机 npm 安装中的原生可执行文件。摘要用于拒绝版本漂移，未证明本机包与[发布源码](https://github.com/openai/codex/releases/tag/rust-v0.178.0)可复现构建。没有启动桌面客户端或连接现有服务。

每次使用独立临时根目录和工作目录。环境只带 HOME、CODEX_HOME、TMPDIR 和系统 PATH。`--version` 也会留下临时内容，故单独分档，另检查服务档案为空。macOS `sandbox-exec` 默认拒绝，白名单限指定程序、系统运行库、必要目录或设备、系统信息查询及本次临时目录。无网络、凭证服务和派生子进程许可。独立运行 `/bin/cat` 替换白名单中的程序，检查临时根内合成文件可读、同级另一临时目录中的合成文件被拒。不是对所有系统调用的逐一审计。

真实进程使用 `app-server --listen stdio://`，只通过管道交换。未开监听端口。指定文件凭证存储和关闭分析的配置参数，因托管偏好告警，不能据此断言配置生效。隔离依靠外层沙箱。握手响应中的档案路径须匹配，禁用实验性扩展的主动选择。无真实线程 ID，固定虚构 UUID 为 `00000000-0000-4000-8000-000000000008`。

| 出站顺序 | 脱敏响应及断言 |
| --- | --- |
| 1 initialize，随后 initialized 通知 | userAgent 非空，codexHome 匹配临时空档案 |
| 2 thread/loaded/list，3 thread/list | 各限 1 条，均为空且没有下一页 |
| 4 thread/read | -32600，thread not loaded，虚构 ID |
| 5 thread/turns/list | -32600，thread not loaded，同 ID，limit 1，itemsView 为 notLoaded |
| 6 thread/items/list | -32601，thread/items/list is not supported yet，同 ID，turn-C，limit 1 |
| 7 thread/loaded/list，关闭 stdin 并读到 EOF | 仍为空，进程退出码 0。未见恢复、运行、审批或工具消息。未见 rollout 文件，工作目录仍空 |

4–6 是三个独立的缺失目标探测。早期把三项都预期为 -32600，实际第六项在当前存储返回 -32601，与[源码的 Unsupported 分支](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L4013-L4026)吻合。最终逐项锁定错误码和消息。探针通过仅证明重现预期结果。真实业务读取遇错应停在该步。

本次收到 `configWarning` 和 `remoteControl/status/changed`，前者提示无法同步托管偏好、回落默认配置。仅输出通知名，丢弃主机信息和原始日志。临时档案生成 SQLite 文件，随临时目录清除。没有模型请求，也未验证账户、可见历史、外部效果或计费。额外参数测试 `python3 -E -s -B blank.py --unexpected` 在启动前以非零状态停止。平台、摘要、沙箱、通知或响应不符合预期时也停止，不自动改用其他可执行文件或真实档案。
