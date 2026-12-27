# Work 功能地图

从要做的事开始读。[Chat](chat.md) 管对话和消息，[Session](session.md) 管可接续的执行上下文，[Bot](bot.md) 管可选身份、配置和协作。工作范围仍查[阶段分工](../../engineering/STAGES.md)和对应工单。试点属于 [#185](https://github.com/wht981/work/issues/185) 下的 [#186](https://github.com/wht981/work/issues/186)。

## 如果我已经点了发送，接着归档了对话呢？

先看 [CHAT-004](chat.md#chat-004--发送后归档对话)。归档会改变对话的可见性。发送尝试有独立身份，核对它时仍须查原尝试。若先归档、再收到消息、最后恢复，现有单测只分别说明归档可恢复及归档后拒收新入站。用户最后能在哪里看到结果，是否会有提醒，仍待决定。

```sh
git work lifecycle features show CHAT-004 --evidence
git work lifecycle features impact --scenario chat.unknown
git work backend context core/src/chat/
```

第一条查看用户目标、禁止的副作用、接口和可复跑的测试位置，同时区分本机 main 里的任务记录和仍在分支上的提交。第二条找可能需要一起预演的活跃分支。第三条按[模块边界](../../engineering/MODULES.md)定位代码。确认问题后沿用 [relay](../../engineering/COLLABORATION.md)，按[组合预演](../../engineering/REHEARSAL.md)固定候选与顺序，由原提出方复验。

再试一次反向推演。新建时能填写标题，后来能否改名？[CHAT-002](chat.md#chat-002--重命名已有对话) 明确保留空缺。[创建与变更契约](../../contracts/src/api/chat.rs)里的 CreateChat 能收 title，ChangeChat 只描述归档、恢复、删除。日后新增改名动作时，先核对旧窗口晚提交、自动标题和重开，再把真实检查补到该条目。

## 按需查，不另填进度

| 时机 | 入口 | 查到什么 |
| --- | --- | --- |
| 开工前 | `git work lifecycle list --brief --guide --scope core/src/chat/` | 沿用原分工输出。仅命中时追加编号，未排期的延期项不进入提示 |
| 已领取 | `git work lifecycle features current` | 当前分支工单、已领范围、相对共同祖先的文件变化和未跟踪文件 |
| 指定方向 | `git work lifecycle features list session` | 一个领域的条目。也可用 `--module harness`、`--scope core/src/chat/`、`--issue 155`、`--scenario chat.ready` |
| 评估缺项 | `git work lifecycle features gaps` | 待定义、待决定或缺少测试指针的条目，另列试点五个接口域中未关联的动作 |
| 查看分布 | `git work lifecycle features summary` | 按领域和定义状态计数。不能据此计算完成率 |
| 准备组合复验 | `git work lifecycle features impact --issue 155 --evidence` | 所选条目的共同场景和分支版本。仅按明确关联的活跃工单推荐，不以同目录推定功能冲突 |
| 静态核对 | `git work lifecycle features check` | 编号、字段、模块、工单、接口、原场景和 Rust 测试声明 |

全部子命令支持 `--json`。多个筛选来源取并集，领域先限定范围。只有 `show`、`current` 和 `impact` 的 `--evidence` 额外请求本机盘点。查询不联网、不调用模型、不持久化结果。自动提示只读规范版本内的地图与模块索引，不执行任务树里的说明或代码。未合入的地图不会随旧工作树自动生效。

## 一个事实只维护一处

- **功能意图**放在各领域 Markdown。条目以固定编号为准，改名不换号，删除后不复用。定义分为有约定、待定义、待决定、延期。有约定表示已有可引用的局部约束，仍可能缺实现、组合验证和产品选择。延期不计入缺口清单。用户让开发 Agent 夜间工作不构成产品持续运行需求。
- **接口与行为**查[公共 API](../api/v0.1/README.md)、[十个普通对话场景](../api/v0.1/SCENARIOS.md)、[正式契约](../../contracts/src/api/mod.rs)和[运行计划](../../engineering/RUNTIME-PLAN.md)。地图只引用原编号。T0 至 T10 对照 [#166](https://github.com/wht981/work/issues/166) 的场景范围，静态核对只确认编号有效。未合入的矩阵驱动、测试函数存在、模拟调用、真实账户实测须分别核验。
- **分支与版本**复用[生命周期](../../engineering/LIFECYCLE.md)的 inventory 与 evidence。主线任务记录和同名分支当前 HEAD 分开列出。分支可能在 squash 后继续开发。只有命中当前任务且分支、HEAD、主线和规范版本一致、工作树干净时才展示该版本有效的本地检查状态。缺证据显示未知或不列，版本不符标过期。远端关闭状态、CI、独立审查、真实接入和本人验收不做推断。
- **具体分工**由 [Issue](../../engineering/ISSUES.md) 和任务记录维护。工单关联仅供定位，不能自动扩大任务范围或产生新权限。地图不写进度百分比、分支 SHA、通过标记、审查意见或本人决定的替代副本。

## 何时更新

修改用户可见行为、发现遗漏或原依据迁移时，在对应条目补一个具体换序反例，核对禁止副作用和原始来源。没有产品行为变化的实现重构无需改地图。新增关联时在已领取范围内修改，未取得范围时按现有协作流程反馈，无需每个 Agent 改同一张表。

沿用现有条目格式，逐行填写十个字段。模块用[模块索引](../../tools/git_guard/module_map.json)中的键，接口用领域加动作名，工单使用阶段表中的编号。多值用空格分隔，尚无接口、工单、场景或检查时写 `—`，在缺口中说明。可复跑的 Rust 单测用仓库路径加 `#函数名`，只链接与所列模块一致的唯一测试声明。静态核对不证明测试语义和行为正确。新领域按需在 [catalog.py](../../tools/git_guard/flow/features/catalog.py) 注册，补反例并复用现有测试发现。

候选工具仅在已核对的隔离任务树验证。合入后经规范同步使用上面的命令。未合入前，其他工作树继续走原规则，不手动安装候选。

```sh
python3 -EsB tools/git_guard/lifecycle.py features check
python3 -EsB tools/git_guard/lifecycle.py features show CHAT-004 --evidence
python3 -EsB -m unittest discover -s tools/git_guard -p test_features.py -v
```

[现有 Git 检查](../../.github/workflows/git-policy.yml)通过 unittest 发现上述测试。重复或坏引用会报错。缺少产品决定、共同场景和未关联动作仅供核对，不增加放行条件。
