# 多分支集成预演

Codex、Kimi 和其他 Agent 共用此流程。两条以上交付可能共同影响一个场景时，集成会话在送正式审查前选一组版本，先验证组合。主线更新、候选返工或顺序改变后重跑，合入前再按[独立审查](REVIEW.md)核实每份 PR。任何组合都只提供建议。临时提交不作开发基线，预演不授予验收、合并或发布权限。单项体验预览另按 #50。

## 从可信任务树根目录运行

先按 AGENTS.md 同步并检查本轮主线。需要 Python 3.9+、支持 `git merge-tree --write-tree -z --name-only` 的 Git 和主线 `git work`。以下变量仅在当前 shell 生效。状态目录由工具新建，放在所有工作树和 Git 目录之外，限自己访问。每组使用独立目录。

```sh
tool=tools/git_guard/rehearsal
root="$(mktemp -d)"
state="$root/group"
python3 -IB "$tool" run "$state" --pr 117 116 115 120 121 119 114 118 124 \
  --after refactor/113-compose-locality=refactor/102-delivery-locality
python3 -IB "$tool" check "$state"
```

这是 P2 的一次选组示例。先看分工与事件、派发，再看执行、聊天、项目、协作和交付，最后检查装配。#53 单列，只有明确选入才组合。每次查询当前开放 PR，旧编号关闭、远端 main 与本地不一致、缺对象或来源不明时检查 `pending`，不得拿近似分支替换。只读查询 wht981/work 的 main 和面向 main 的开放 PR，要求 gh 已登录。工具不拉取、不改引用、不写远端。按主线规范核对版本并取得所需对象后再试。

只选本地已提交的任务可完全离线。此时不推断远端状态。也可在一个 run 里同时给两组参数，同名分支只选一个来源。

```sh
python3 -IB "$tool" run "$root/local" --local refactor/112-chat-locality refactor/113-compose-locality
python3 -IB "$tool" replay "$root/local"
python3 -B -m unittest discover -s tools/git_guard -p test_rehearsal.py -v
```

- `main` 和本地来源固定为本机分支提交，PR 固定为线上 HEAD。只读提交中的 ready 任务 JSON，按 base、depends、Git 祖先和可重复的 `--after 后项分支=前项分支` 做拓扑排序，同批保留选择顺序，PR 在本地项之前。重复选择同一来源只计一次。未落地依赖要显式声明，不从自然语言猜测。循环、缺记录或依赖未覆盖时补齐输入。
- `coverage` 表明可查询的目录。`excluded` 包括未选择的同库 PR、可见的其他本地交付和活跃草稿。未提交文件一律排除。工具不遍历作者工作树查脏文件，未登记工作、他机草稿、外部仓库均不在覆盖承诺内。
- `individual` 只记录各自与 main 的 Git 合并探测。组合按序在一次性裸库执行，复用只读对象，清空全局配置、凭据环境和网络协议，使用固定身份与时间生成临时提交。冲突看 `checks` 的步骤、左右提交和路径。组合通过后，用 `git work root` 的架构检查器读取组合提交。此阶段不检出或运行候选脚本。
- 首次静态通过仍返回 **incomplete**。状态与退出码为 passed 0、failed 1、incomplete 2、stale 3。调用错误也返回 2。检查命令退出码与本次结果，切勿把留下的历史文件当成本次通过。

## 执行范围与预览

只有在可信、无个人凭据的独立环境，人工核对完整组合内容和脚本后才能给出同一轮的 `--trusted-tree`。该参数是操作者对代码的信任声明，不能用报告自动代填。临时目录、离线参数和环境白名单不能阻止脚本访问宿主。无法可靠隔离时保持静态结果。绝不因 CI 绿、同库分支或 Agent 生成而信任代码。

准备 Node、npm、Rust、无头浏览器及锁文件对应的离线缓存。如有需要，把 `WORK_REHEARSAL_CACHE` 指向该环境专用的无秘密目录，其中 npm、cargo、rustup 分别对应 npm cache、CARGO_HOME、RUSTUP_HOME。禁止映射个人凭据和真实档案。以本地示例为例，保留原候选和顺序，在该环境内先生成静态报告，再执行下列命令。将占位符替换为人工确认的完整树 SHA。

```sh
python3 -IB "$tool" run "$root/local" --local refactor/112-chat-locality refactor/113-compose-locality \
  --trusted-tree '<经核对的 treeSha>'
```

只导出普通文件到临时目录。逐项执行离线 npm ci（忽略安装脚本）、test:contract、build、test:records、npm test。测试使用独立 HOME、临时根、CI、WORK_QUIET 和无头设置。每步上限 20 分钟，首个失败即停。失败定位用步骤、退出码、对应树和有序前缀。在同一可信隔离环境分别选单项复跑，再逐个增加前缀。测试中的合成反例让两个分支各自全绿，合并无文本冲突，组合在 cross-module 失败。原始命令输出、PR 正文、账户信息和文件内容不写报告。

**只在 passed 后**，用下列命令重新核对当前版本、重建每步 Git 提交和最终文件树并再次静态检查，再导出新目录 main 和 combined。不会启动应用或覆盖已有目录。离线准备两份依赖，分别在独立临时档案中比较。

```sh
python3 -IB "$tool" preview "$root/local" "$root/pair"
```

只有本人明确要求查看且确认所选版本后，才在可信隔离环境按[无干扰开发](QUIET.md)用 `git work quiet preview --manual --dir "$root/pair/combined"`，主线对照换成 main。副本不带 Git 历史或 node_modules。若无法隔离产品档案、服务或凭据，停止可见预览。

## 报告、恢复与交接

权威本地结果为状态目录的 `report.json`。用 `--output 新文件路径` 另存仓外 UTF-8 快照供 #123 只读消费。快照不会自行更新。v1 [兼容样例](../tools/git_guard/rehearsal/example-v1.json) 是历史版本的静态结果，未执行候选脚本，状态为 incomplete。

| 字段 | 含义 |
| --- | --- |
| schemaVersion、generatedAt、baseSha | 数字 1、UTC ISO 8601 时间、40 位 main SHA |
| candidates、excluded、pending | 有序候选含 branch、sha、source（local 或 pr）、pr（正整数或 null），另列排除范围及待确认项 |
| checks、evidence、status | 每步含 name/status，对应非空脱敏证据字符串。第 N 条候选对应第 N 个检查 merge-N，其 branch、right 必须分别等于候选的 branch、sha。缺项、调序或错配即使校验和正确也不能通过或打开预览。所有规定步骤和证据齐全、来源可信且版本未变化才可通过 |
| selectors、dependencies、treeSha、combinationSha | 重跑选择、依赖边、组合内容及临时提交。生成失败时可能没有树或提交 |
| eligibility | 独立列出每份可见同库 PR 的草稿、同步、CI、审查记录、relay、讨论和授权，建议始终保留人工核对 |

即使两个合并顺序生成相同的文件树，也不能互换提交。成功的 merge-N 用 `result` 记录该次实际合并后的完整提交 SHA。首步 `left` 等于 `baseSha`，后续每步 `left` 等于上一步 `result`，末步 `result` 同时等于 `combinationSha` 和 architecture 的 `commit`。后续命令都绑定 `treeSha`，退出码必须为整数 0。

成功时 `evidence` 与 `checks` 按位置一一对应。每条字符串以步骤名和 passed 开头，字段按下列顺序以单个空格分隔，不含 paths。占位、调序或替换身份均无效。

```text
merge-N passed branch=<branch> left=<left> right=<right> result=<result>
architecture passed commit=<combinationSha> exitCode=0
<命令步骤名> passed exitCode=0 tree=<treeSha>
```

#122 和 #123 仍读 schemaVersion 1。旧版声称通过但缺少 `result` 的报告按 incomplete 处理，不补造证据。按原选择重新 run，先核对静态结果，再按上文确认可信环境及文件树。#123 只核对快照和当前版本，使用前仍由 #122 在原仓库用 check 实际重放。

CI 汇总只认同名工作流和检查，一致结论仍需核实提供者。主线 review.verify 只核正文格式和任务归属。relay 对照本克隆台账快照和 PR 回执，不代跑作者 gate。真实独立复核、讨论解决和用户授权无可靠依据均为 unknown。任何一项未知或未通过都不能据此放行。

- 重复 run 会刷新资格快照，相同输入复用结果并保留原测试时间。check 和复用 passed 前会在一次性裸库重放 Git 合并，逐步比对提交和最终文件树，不重跑候选脚本。重放不符时停止预览，换新状态目录重新 run。候选变化只复用同基线未变的单项 Git 结果，整个组合重新验证。`--force` 强制全跑。工具变化也失效。无常驻监听，每次使用前执行 check，版本漂移或无法复核时旧结果标 stale。更新前保存一份失效的 previous.json。
- 状态目录独占加锁、原子写入。中断后核对 report.json，用 replay 按固定版本重建 Git 与静态步骤，结果写 replay.json，不恢复旧的通过资格。原对象已回收时须先找回对应版本。正常退出清理临时库和测试目录，强制终止后先确认本轮进程已退出，仅检查和清理该私有目录的 git-、suite- 残留及自己创建的副本。不要动作者分支或其他会话。
- 校验和用于发现误改，不能认证来源。禁止使用他人提供的状态目录。损坏时保留原件并换新目录，按原选择重跑。仪表盘接收者另核实文件来源、时效、完整 SHA、顺序、检查和证据，未知版本或未确认来源不能显示通过。新增可选字段保持 v1，改变必填项或语义时先与消费者对照并升级版本。
