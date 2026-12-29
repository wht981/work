# 任务、范围与接手

一项变更使用一个唯一分支。每个会话在自己的工作树根目录操作。开工前运行 [Git 检查](GIT.md)，先用下列命令看本机未合入的工作，包括已领取尚未提交的范围。

```sh
git work lifecycle list --brief --guide
```

已知范围时追加一个或多个 `--scope`，命中时显示完整记录。需要机器读取的原始 JSONL 用 `git work lifecycle list`。按需查看[范围与版本证据](LIFECYCLE.md)。

## 派工预留

一次派工指定一个开聊方。所有新建写入聊天共用同一克隆的工单编号，包括从其他聊天继续派工。先核对工单、开放 PR、活动工作树、当前项目全部未归档聊天和标准标题。发现已派发、已建树或不确定就核对已有记录。独立只读审查、原聊天继续工作不创建新写入名额。

1. 产品功能先按功能地图整批预检。规划者在同步的主工作树按开工 SHA 运行 `git work lifecycle launch reserve --base "$base" feature/123-example test/124-example`，将示例换成真实分支。命令核对 GitHub 后在共享锁内一次写入整批。任一冲突则整批不发。中断先用 `git work lifecycle launch show` 核对。只有原派工方可从输出找回每单的 token，勿写入仓库、聊天提示或远端。
2. 每单以 `git work lifecycle launch begin 123 "$token"` 取得一次创建许可。仅本次成功返回才可建工作树并创建一个会话。提示执行者等绑定后按原票据领取。创建结果不明时查宿主、分支和工作树，禁止再次创建。主线漂移暂停派工。预留不会超时转交。
3. 按返回 ID 回读项目、角色、标题和工作树后，原派工方运行 `git work lifecycle launch bind 123 "$token" "$worker"`。worker 是该聊天实际 ID。执行者用 `git work lifecycle launch show 123` 确认已绑定自己，再用下节 start。若先到则等绑定后重查，不得代绑。离线准备不消耗预留，联网后按工单流程 claim。成功后改查任务记录与 relay 归属。
4. 失败先查 show、宿主创建历史、任务、绑定、同号 PR 和工单。仅原派工方已确认未创建且没有在途请求、工作树或绑定时，可执行 `git work lifecycle launch cancel 123 "$token" --confirmed-absent`。旧 token 失效。已绑定、原派工方失联、状态损坏或领取回执不明时保留记录并协调，禁止自动删除、换绑或重发。

记录只在 Git 公共目录的 work-launch.json，按私有数据处理。已有手动工作树仍能按原流程领取。该工具不能拦截宿主直接创建聊天，也不能在不同克隆之间互锁。切回旧工具前先停止新派工并核对未结预留，保留记录。

## 领取

新增产品功能在派工前执行[整批预检](../design/features/README.md#正式派工)。从回执对应的 main 创建工作树，给下方 start 加 `--feature-plan` 和本单的回执，路径大小写和目录尾斜杠须与计划相同。Codex 和 Kimi 走同一个入口。普通重构、文档、基建沿用原命令。

先按 [Issue 流程](ISSUES.md) 核对已有工单。start 默认联网领取 ready 工单并更新标签，自动将编号存入 JSON。以下示例假定已在 feature/42-compose-draft，所有参数应替换为本次工作实际内容。

```sh
git work lifecycle start --owner compose-editor --feature-plan "$RECEIPT" \
  --goal '切回输入框时恢复半句草稿' --acceptance '输入两行，切走再返回，文字和光标不变' \
  --scope ui/composer/ --scope ui/tests/return.test.ts
git add -- engineering/tasks/feature/42-compose-draft.json
```

- 任务记录固定在 `engineering/tasks/<分支名>.json`，每个分支只可写自己的记录。目录以斜杠结尾，文件精确匹配，范围可重复，不写通配符。分支合入后换新名称。固定分工见 [Git 分工表](GIT.md)，省略 scope 自动带入固定路径。该 JSON 是所有分工共同允许的唯一额外文件。
- 以开工时 HEAD 作为基线。已经合入的前置工作用一个或多个 `--depends 完整主线SHA` 标注，工具核实祖先关系。未合入依赖记录在交接的 risks 和 next 中。先做独立部分，依赖落地后从新主线领取后续工作。不要把其他任务分支并进来充当基线。
- start 串行检查同一 Git 公共目录的工作树。未合入的 ready 任务仍占用范围。主线已包含完全相同的记录时释放。新克隆只能看到已发布的信息。CI 对照同仓库较早的开放 PR 检查重叠，先提交的一方先完成，后提交者缩小范围或等其合入后同步复测。
- owner 是实际会话的稳定称呼。仅在交接确认后更换，写明前任和接手点。归属保护防误操作，不能代替访问控制。陈旧或中断的占用先查分支、工作树、本人授权与未提交文件，不能直接删除别人的记录解锁。
- 修改 AGENTS、CI、Git 检查及治理文档需专门的 chore、ci 或 integration 分支，start 增加 `--authorization '授权来源与边界'`。公共接口变更由集成会话先交付兼容版本。使用既有接口的功能线只写自己模块。

## 核心领域交付

先执行 `git work backend evolution`。修改核心领域生产实现时，给原 finish 命令逐域追加 `--boundary 'chat=保留 草稿校验仍在原入口，版本冲突测试拒绝旧写'`。等号后选保留、拆分、合并、重划、登记债务之一，给出理由和可复验反例。重复 finish 需按当前变化重新填写。子模块在所属域的一行里写明即可。以[模块演化](MODULES.md)为准。

## 交接

产品任务在原 finish 命令追加 `--feature-check 'CHAT-001=core/src/chat/tests.rs | 实际复跑步骤和结果'`，替换为本次编号、复验文件和事实。按命中的功能核对邻近影响，按需登记 relay。代码或复验依据变化时，重跑相关检查再 finish。实现交付和产品认可分别核对。

活跃状态允许分步提交。提前暂停时在任务 JSON 写清 evidence、risks、next，保留 active，给出复现命令和未提交文件。独立接手先执行 `git log -5 --oneline`、检查当前差异、核对任务记录与最新验收意见，复跑关键样例。准备交付时运行下列命令，再暂存任务 JSON 和交付物。

```sh
git work lifecycle finish \
  --evidence '实际命令、版本、结果和试用位置' \
  --risks '未测试环境、已知限制和待决定事项' \
  --next '下一位从哪个位置复核，怎样判断通过'
```

ready 代表可以送审。修改后重跑检查、更新证据并重新审查新提交。P0 额外保留 [任务书](FIRST-WAVE.md) 所列的详细交接。验收记录引用最终提交 SHA，避免让提交中的文件引用它自身。合入、发布、撤回各有独立证据。
