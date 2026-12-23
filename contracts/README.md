# 共享样本与 v1 检查入口

在同一已合入的 #13 主线提交上开工，登记该提交完整 SHA。当前本地提交仅供试用、复核。按[启动说明](../app/README.md)准备环境后从仓库根目录执行。各命令使用内存、临时目录或独立的无头上下文，无需启动桌面或后续模块的服务。

| 下一条线 | 独立入口 | 可替换边界 |
| --- | --- | --- |
| P2-A #14 | `npm run test:ui` | [页面测试](../ui/check.cjs)模拟 read、select_report 和 save，真实往返另经隐藏桌面复核。只写 ui/ |
| P2-B #15 | `npm run test:records` | [记录](../core/src/lib.rs)的导入、换选、修订、决定与迁移。只写 core/ |
| P2-C #16 | `npm run test:adapter` | [Wire](../adapters/codex/src/lib.rs)按完整 Route 消费审批，连接和进程分代。只写 adapters/codex/ |
| P2-D #26 | `npm run test:pool` | [PoolStub](../runtime/process-pool/src/lib.rs)提供申请、释放和退出通知。只写 runtime/process-pool/ |

## 桌面 IPC 的日常开发

[唯一源定义](src/desktop.rs) → [前端声明](desktop.d.ts)、[接口参考](API.md)、[结构清单](desktop.schema.json)。运行时同一张命令表还生成 [Tauri 注册入口](../app/src/mac.rs)。[调用示例](GUIDE.md)、行为测试和迁移方案由开发会话维护，分工见[公共契约开发规范](../engineering/decisions/README.md)。

| 时机 | 执行方式 |
| --- | --- |
| 本地构建 | `npm run web`、`npm run build` 在编译前检查兼容性并更新变化的文件。直接运行 Cargo 或 tsc 不触发生成 |
| 连续编辑 | 在本工作树运行 `npm run contract:watch`。监听 Rust 源码保存，失败时提示原因，修正后继续。退出命令即停止 |
| 单次生成 | `npm run contract:generate`。只写变化的产物，兼容检查失败时保留上一版 |
| 只读核对 | `npm run contract:check` 检查结构与三个文件，过期即失败。CI 中的构建也只检查 |
| 验证行为 | `npm run test:contract` 运行兼容样例、旧 TypeScript 调用、Rust 解码与存储测试和页面类型检查。根目录 lint、test 及 CI 覆盖过期检查。Mac 真实命令往返另跑 `git work quiet e2e --dir .` |

[比较器](compat.cjs)始终核对[冻结的首版形状](compat/v1.json)。PR 有已发布的结构清单时再核对目标主线，普通检出使用与 origin/main 的共同祖先。无 Git 归档或主线尚无清单时使用首版。检查目标是旧页面调用新核心。新增可省略输入、额外返回字段和新命令允许通过。删除旧字段、改变类型或参数封装、增加必填输入、移除错误名及直接改协议号会被拒绝。语义、授权以及新页面调用旧核心的可行性需要另验。详见 [ADR 0005](../engineering/decisions/0005-desktop-contract.md)。

## 公共 API v0.1（独立命名空间）

[Rust 源](src/api/) 按已评审的[八域候选](../design/api/domains/) 逐字段定义公共类型、错误模型与版本能力协商，与桌面 IPC v1 互不重名、互不影响。接入前先发送 ApiHello 协商，未知必需能力或不兼容版本明确拒绝，缺非读取类必需能力只读降级；只读降级的 granted 只含 read 与 external_read 能力，写、批准、执行、披露动作一律拒绝。可选字段在线端可省略键（等价于显式 null），TypeScript 声明写作必填可空键。详见 [ADR 0009](../engineering/decisions/0009-public-api-v01-contract.md)。

| 时机 | 执行方式 |
| --- | --- |
| 单次生成 | `node contracts/api.generate.cjs --write`，只写变化的 [schema](api.v0.1.schema.json)、[声明](api.v0.1.d.ts) 与 [参考](API-v0.1.md) |
| 只读核对 | `node contracts/api.generate.cjs --check`，过期即失败 |
| 验证行为 | `sh app/cargo.sh test --locked -p handoff api::` 跑描述符一致性、设计稿对照、63 个合成样例往返与协商/拒绝用例；`node --test contracts/api.test.cjs` 核对生成器与样例清单一致 |

根 `package.json` 脚本由集成会话在合入时接入，当前不要手改生成物。

## 隔离样本

[公共类型](src/lib.rs)和[脱敏数据](sample.json)由集成维护。可在 `npm run web` 后用 `sh app/cargo.sh test --locked -p records boundary::` 单独复跑许可检查。全程禁止真实客户端、账户、网络派工与费用。下表次数是模拟端的预期，所有场景真实服务启动和真实派发均为零。

| 场景 | 可读范围与应见结果 | 模拟启动 / 发送 | 保留项 |
| --- | --- | --- | --- |
| 论文和半句 | paper:scale 第 1 版、现场与所选报告。组字不中断，Esc 取消 | 0 / 0 | 原文和草稿各自的选择方向、滚动、焦点、修订 |
| 手选 WK-42 或 WK-43 | 只显示选中事件的项目、任务、时间、版本、依据与本地意见。两份 C 对回车有不同建议 | 0 / 0 | 暂缓与退回只改所选版本，换回仍可见 |
| 首次 C、重放、迟到 B | design-c 无本地尝试。重放不增行，同事件换内容报冲突。test-b 只进 B | 0 / 0 | 未导入时不显示 B，导入后只显示实际历史，C 的依据与决定不变 |
| 同名干扰和未知 | [库内样本](../core/migrations/002.sql)含 Atlas 的 AT-42 前端 A 与 Work 的 WK-44 断线调查 B。手选接口不读取它们，其他列表是 D13 的独立模拟 | 0 / 0 | 不凭同名替换目标，不补造回执 |
| 无许可、伪造、撤权、换版、过期、越界 | 只传合成请求，未获准不申请服务。界面自报批准无效 | 0 / 0 | 不生成执行回执 |
| 一次批准 | 只准 request 的 snapshot:C 本机检查，预算 1，不传论文和草稿。同标识同内容取原单，改内容冲突。不同标识无权沿用 | 1 / 1 | 一次核销、一个尝试，保留受理单与线程写权 |
| 申请未获租约 | 明确没有发送，重开仍为 NotSent，已核销许可不可复用。新标识另获批准后才可发送 | 拒绝样本 0 / 0 | 释放写权，旧请求只读原结果 |
| 丢回执并重开 | 每次主动核对至多查询原请求一次，多次分别计数。无证据仍未知，过期或撤销零查询 | 1 / 1 累计 | 新查询不重发，后补回执仍指向原尝试 |
| 两次兼容申请、异档案、死亡 | 线 D 的并发测试用互斥锁串行进入模拟池，同配置两份使用权，异档案另分实例，死亡只通知受影响使用者 | 同配置 1 / 0，异档案另 1 / 0 | 释放 B 不改 A，替换代次不继承旧权 |
| 焦点切换和旧审批 | 线 C 只见实例、连接、线程、轮、条目、请求。切到 B 不改变 A，重放、旧连接、旧实例都不能答复 | 0 / 0 | 仅匹配项可消费一次 |

[Core](../core/src/lib.rs) 持有私有数据库连接。桌面使用 Core::open。隔离执行测试通过 with_ports 装配契约实现，原 Gate 方法移至 Core。运行 `npm run test:records`，在 [boundary](../core/src/boundary.rs) 使用同一实例读写手选报告并核对启动和业务发送入口各为零，再以获准请求核对两个计数各增一次。模拟审批先调用 connected 注册实例和连接代次，再用 request 登记，resolved 或 answer 消费，重连接受更高代次，旧项不可恢复。

只实现单份交接。跨报告判断、自然语言纠正、原生协议与动态池留到各线验证。模拟启动数来自 PoolStub，发送与查询来自 Wire。它们无法代替真实进程和网络边界的独立观测。
