# 工作台来源与更新

P1-A 的基础布局使用 P0-D 的 D13 提交 `876a6e3363f991a689dd2ee11a76d345dd46ebbc`，来自 `engineering/p0/D/workspace/`。按提交读取文件，未引用开发中的工作树。本地构建先由 Rust 契约生成共享声明，再编译本目录的页面。旧版独立交接页面已移除。

- brief.js、director.css、reading.css 与该提交逐字相同。dock.js 的精简列表增加真实报告编号。机器人脸、原位展开、拖动、列表形态和简报继续由原代码处理。
- index.html、workspace.css 增加本机脚本、保存反馈和正文焦点。examples.js 将原型的快捷键说明示例改为 DEMO-43，给手选报告 WK-43 保留真实样本编号。
- workspace.js 和 director.js 继续负责布局、会话、详情、任务队列和导航。论文笔记、手选切换与处理按钮交给 [main.ts](main.ts) 调用[桌面接口](../contracts/API.md)。D13 的一项回车建议入口下有两份报告，内部导航键 manual-enter 不作为任务编号。详情、队列和关联卡使用核心返回的目标和版本，队列按钮核对所选事件。手选报告的决定、队列和允许动作均由核心提供，D13 内存处理函数拒绝修改手选任务。过期报告只读，草稿仍可写。其他原型操作仍为临时模拟。
- check-anchor.cjs 沿用 D13 的原位交互检查，通过 [fixture.cjs](fixture.cjs) 启动构建后的工作台，再导航至原简报。业务往返另见 [check.cjs](check.cjs) 和[桌面探针](../app/probe.js)。

## 从 D30 取用报告预览

[版本记录](prototype.json)分别记录基础布局、取用来源、已比较的最新提交和原型工作区树。D14 至 D19 是设计记录、任务行和关联关系试验。D20 至 D25 的预览、列表与排版中，先取用按行看详情的交互。D26 至 D30 的组件文档、输入框、模拟路由与十情景仅作设计依据。D31 核验同一对话换回原环境的迟到结果。详见[取舍与复验](../engineering/INTEGRATION.md)。

用 ⌥ J 切到任务列表，收起新交付提示，在 WK-42 上悬停或用 Tab 聚焦。卡片取已选报告的版本、状态、依据与时间。Esc 收卡保留焦点，Enter 查原报告。未引入模拟时间、关联、工具、派发或审批。换选、行重绘、滚动和失焦清掉旧卡。桌面 IPC 和库结构不变。

## 下一次取用 P0-D 成果

先确定一个已提交的候选版本，再比较原型源文件及测试。按需移入 P1-A 的界面改动，逐项保留上述适配，更新此处版本和检查结果。不要把另一条线未提交的文件当作构建依赖。

```sh
git work delivery
source_commit=$(node -p "require('./ui/prototype.json').reviewed")
candidate=$(git rev-parse p0/9-d-experience)
git diff "$source_commit" "$candidate" -- engineering/p0/D/workspace/
npm run test:contract
npm run test:anchor
git work quiet visual --dir .
git work quiet e2e --dir .
```

后续工作树只要具备[试用依赖](../app/README.md)，即使本地没有 P0-D 分支也能构建、测试。前两条 Git 操作仅在更新来源时使用。
