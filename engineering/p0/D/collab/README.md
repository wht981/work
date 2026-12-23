# 前后端怎么并行打磨一个界面

[试用输入框](../workspace/scenarios.html) · [登记表](registry.json) · [复制一份需求](TEMPLATE.md) · [输入框的接口依据](../COMPOSER-API.md) · [设计系统](../DESIGN.md)

**先选一个人能实际操作的情景。** 例如，写好消息按下回车，刚好断线。回来时能否知道该继续写、查回执，还是等待结果？前端可以今天就做出三种反馈。后端负责说明能区分到哪一步，双方用相同的情景验证实现。

## 四步，各自留证

| 步骤 | 谁做什么 | 何时算有依据 |
| --- | --- | --- |
| 体验探索 | 界面负责人用[模板](TEMPLATE.md)写一个人的动作、期望、禁止发生的事和返回点 | 有可复现的初始条件、稳定情景 ID、试用入口 |
| 契约确认 | 消费方提出所需事实和用户意图。后端确认能提供的事实、权限、失败语义和版本。公共契约由集成方维护 | 记录工单、完整 SHA、协作记录和确认范围。方法获认可、核心有模拟行为、桌面已有接口分开记录 |
| 模拟验证 | 前端让组件、页面和流程使用同一份情景。模拟实现只读取初始条件。检查器独立比较结果和副作用次数 | 可操作入口、行为测试及无头检查通过。未确认的部分允许先试，继续标作候选 |
| 真实接入 | 获准后通过生成的桌面接口替换模拟来源。后端复跑相同情景，集成方验证新旧组合与真实端到端行为 | 按情景记录实际客户端、接口与实现版本、测试和脱敏证据。模拟通过不会自动升级为已接入 |

每一步可以返回修改。只调整颜色和间距时复用已有行为。需要新事实、改变允许操作或失败处理时，更新相应情景并重新核对。纯展示元素沿用[组件契约](../components/CONTRACT.md)即可。

## 一个情景走过三处

以 `chat.unknown` 为例。用户在普通会话里发出一条消息后丢失回执。

| 使用位置 | 观察什么 | 禁止发生 |
| --- | --- | --- |
| 组件 · ChatComposer | 仍可编辑，发送不可用，只出现「核对回执」 | 显示已完成、丢掉原稿 |
| 页面 · 普通会话 | 另一会话可正常输入。回来仍有自己的选区和核对入口 | 把其他会话的状态或回复带回来 |
| 流程 · 发送后再核对 | 第一次核对仍未知。编辑草稿后再次核对，原请求变为已受理 | 发第二条消息、把新草稿当成原请求、替用户验收 |

[情景清单](chat.js)提供展示文案、合成条件和独立预期。[模拟实现](../workspace/composer-demo.js)按会话保存尝试和查询记录。[行为检查](chat.check.cjs)检查查询对象身份与次数。[浏览器检查](../workspace/check-scenarios.cjs)操作真正的输入框。重新选择情景或点「重置演练」会主动开始一次全新的模拟，保留编辑区文字。刷新清空所有样例，不模拟跨进程持久化。

## 新组件、页面或流程如何接入

1. 在对应组件的说明里填[模板](TEMPLATE.md)。已有情景可直接在 [registry.json](registry.json) 的 consumers 增加使用位置。复用同一 ID，无需复制场景。范围不同就显式列出 uses。可用类型来自 [kinds.json](../sync/kinds.json)，增加和移除按[既有机制](../sync/README.md)处理。
2. 新行为复制 chat 的登记项，换成自己的 id、owner、need、spec、entry、cases、behavior、browser。cases 是供本地页面和 Node 读取的合成情景数组。每项使用稳定的「登记名.情景名」、group、name、hint、fixture 和 expect。expect 含 result 和至少一个非负整数计数，名称按行为选，例如设置页的 writes、文件页的 reads。behavior 返回按 ID 索引的 Map，记录实际观察值。不可用 expect 生成模拟结果。另有[通用情景选择器](../workspace/scenario-picker.js)可复用。
3. 尚未沟通时 provider、api、integration 均写 null，gap 说明下一步。按仓库协作流程登记消费需求。收到回答后在 provider 记录确认版本、范围、来源分支、需监测的文件和协作记录。reference 指向对应实现的测试名，仅用于定位。若暂无正式命令，api 继续留空。不要把本地样例复制到产品契约目录。
4. 正式接口获批后，把 api 指到同一生成源的 revision、command、types、doc 与 compatibility 说明。多个独立操作分开登记。integration 记录实际 revision、apiRevision、cases、test、evidence、result。test 与 evidence 使用该提交中的仓库相对路径。未覆盖的继续留在 gap。检查器仅核对引用和版本，真实运行、审查和本人验收需各自留证。
5. 改动放在各自授权工作树，跨任务只传版本、复现与证据。#9 汇集登记，其他任务通过现有协作流程提交需求。由集成侧在授权范围内评审公共变更、兼容窗口、旧端降级及回滚。发现漂移时先核对影响，再更新样例和版本。不得通过仅替换 SHA 消除失败。

## 每次交付怎么查

在 #9 工作树根执行。使用本地 Git 数据，不调用账户或启动服务。

```sh
node engineering/p0/D/collab/check.cjs
node --test engineering/p0/D/collab/check.test.cjs
python3 -B engineering/p0/D/sync/sync_ui.py --check
```

第一条读取当前登记的本地后端分支，与上次确认 SHA 逐文件比较，再核对静态协议。第二条故意引入重复 ID、漏项、错误计数、伪实接和版本漂移，验证它们会被拒绝。第三条独立检查设计来源。没有常驻轮询或全仓钩子。需要复现旧版本时，第一条附加 `--pinned` 只查已记录的提交，不能据此宣称新版本兼容。缺少 Git 对象时应记录未核对。

浏览器用仓库的无干扰工具。在已准备 Playwright 和 Chrome 的本机可执行下列命令。每次只使用新建临时目录，静默运行后退出。

```sh
(
  set -eu
  export WORK_MAIN="$(git work root)" WORK_QUIET=1 CI=1 PORT=0
  export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
  export WORK_TEST_ROOT="$(mktemp -d -t work-d30)"
  export TMPDIR="$WORK_TEST_ROOT" TEMP="$WORK_TEST_ROOT" TMP="$WORK_TEST_ROOT"
  trap 'rmdir "$WORK_TEST_ROOT" 2>/dev/null || true' EXIT
  node engineering/p0/D/workspace/check-scenarios.cjs
  node engineering/p0/D/workspace/check-composer.cjs
)
```

**当前试点**　#13 在 `9-13-ui-contract-pilot` 第 2 版采纳方法与核心模拟语义。普通会话的能力读取、发送和核对仍按 `9-13-composer-capabilities` 留待 #16 提供能力依据、#17 评估。这里没有新增 IPC、生产类型、权限或跨模块实现。
