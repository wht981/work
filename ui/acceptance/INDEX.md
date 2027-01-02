# UI 组件与流程复验索引

由 check.py 生成。来源版本仅供复跑，历史反馈不自动转移到新提交。
登记内容摘要　63d8b5a859c0c439a08fdbf1e8ef019127386008349c6087e3ee2502aed36fba
技术检查、独立复核和本人试用分别记录。未记录本人通过的对象均未验收。

## 本人反馈历史

- **SidebarList · 视觉参考**　“我实际满意的是侧栏列表”　仅列表视觉参考。反馈版本待核对
- **ChatComposer · 打磨中**　“对话框我指的是底部的输入框，目前还在打磨。”　普通对话底部输入框。反馈版本待核对

## 基础 · 共用设计候选 · SharedRules

- 候选　归属 #9 · p0/9-d-experience · 6b79d1a44cb1d100b50ede719acfa12ca4cf4782
- 试用入口　engineering/p0/D/workspace/tune.html
- 范围　文字层级、色彩、间距、形态、动效、焦点与返回。排除　列表参数不直接套用到输入或正文
- 正常　比较侧栏紧凑行与长文输入时的主次。异常　长文换行、缩窄后仍保留输入焦点和阅读位置
- 技术证据　#9 DESIGN.md 记录 D29 第二场景部分验证。全局推广仍需确认适用范围。
- 复核　待独立复核
- 本人验收　未记录此版本验收
- 变更后连带复验　ChatComposer、ChatSwitch、DeliveryEvidence、DeliveryReturn、MaterialPicker、MessageReading、ProjectBrowse、ProjectRow、SidebarList、TaskBrowse、TaskCard、TaskRow

## 组件 · 侧栏列表 · SidebarList

- 视觉参考　归属 #9 · p0/9-d-experience · 6b79d1a44cb1d100b50ede719acfa12ca4cf4782
- 试用入口　engineering/p0/D/workspace/trial.html
- 范围　仅列表视觉参考。排除　整条侧栏、浮窗、菜单、页面、全套交互和全局参数
- 正常　打开会话列表，对照项目下的会话行和原有密度。异常　缩窄后核对截断、溢出与焦点，不用整窗差异替代局部比较
- 技术证据　D31 技术取样，Chrome 159 下 1240、390、320 宽局部比较通过。不是认可截图。
- 复核　未对全部行为复核
- 本人验收　未记录此版本验收
- 变更后连带复验　ChatSwitch

## 组件 · 普通对话底部输入框 · ChatComposer

- 打磨中　归属 #9 · p0/9-d-experience · 6b79d1a44cb1d100b50ede719acfa12ca4cf4782
- 试用入口　engineering/p0/D/workspace/composer.html
- 范围　底部输入、草稿、引用、组字和选区。排除　消息阅读区、弹窗、聊天整页、真实系统输入法
- 正常　输入长文，反向选区，换环境再返回。异常　组合输入不误发，撤权后不查询，未知只核对不重发
- 技术证据　D29、D30 合成组字、选区和十情景在 1240/390/320 宽通过。
- 复核　待组件独立复核，十情景自测单列
- 本人验收　未记录此版本验收
- 变更后连带复验　ChatSwitch

## 组件 · 消息与长文阅读 · MessageReading

- 待分工　仅借用来源 #9 · p0/9-d-experience · 6b79d1a44cb1d100b50ede719acfa12ca4cf4782
- 试用入口　engineering/p0/D/workspace/index.html
- 范围　比较正文宽度、原位引用与展开后的返回位置。排除　输入框、弹窗、整页和 #25 的会话环境设计
- 正常　读到长文中段后展开一处引用，收回后继续阅读。异常　窄窗换行或来源不可用时仍能找回原文
- 技术证据　#9 reading.css 和 brief.js 仅作长文对照。消息专用试验待设计，未验收。
- 复核　先核对与 #25 的范围，未指定新负责人
- 本人验收　未记录此版本验收
- 变更后连带复验　ChatSwitch

## 组件 · 任务行 · TaskRow

- 需返工　归属 #23 · research/23-task · 73f6f98136e025f2a8b0c00c0304d0a21cee2b40
- 试用入口　prototypes/task/row.html
- 范围　行、子任务展开及其预览返回。排除　不代表任务卡或列表页认可
- 正常　打开行预览，Esc 逐层退回。异常　320 宽双 Esc 应折叠至 2 行，1200 宽收起结果层
- 技术证据　T10 来源自测见 TaskRow.json，原方另复现间歇失败。
- 复核　9-23-escape-row 待 #9 独立复验
- 本人验收　未记录此版本验收
- 变更后连带复验　TaskBrowse

## 组件 · 任务卡 · TaskCard

- 打磨中　归属 #23 · research/23-task · 73f6f98136e025f2a8b0c00c0304d0a21cee2b40
- 试用入口　prototypes/task/index.html
- 范围　任务判断与纠正。排除　不继承任务行结论
- 正常　从原句形成任务，打开后返回。异常　取消提议后不留错误任务
- 技术证据　来源 HANDOFF.md，先前两次任务卡验证通过，未复测当前全路径。
- 复核　待独立复核
- 本人验收　未记录此版本验收
- 变更后连带复验　TaskBrowse

## 组件 · 项目行 · ProjectRow

- 打磨中　归属 #24 · research/24-project-files · 9cbd88981d36f1217ffc356561d75dcfc3b6a137
- 试用入口　prototypes/project-files/row.html
- 范围　项目层级和收展。排除　不推定整页与选材已验收
- 正常　收起再展开当前项目。异常　同名分组不丢当前位置
- 技术证据　P4 来源自测见 ProjectRow.json。
- 复核　待独立复核
- 本人验收　未记录此版本验收
- 变更后连带复验　ChatSwitch、MaterialPicker、ProjectBrowse、SidebarList

## 组件 · 材料选择 · MaterialPicker

- 打磨中　归属 #24 · research/24-project-files · 9cbd88981d36f1217ffc356561d75dcfc3b6a137
- 试用入口　prototypes/project-files/index.html
- 范围　文件定位、版本和选段。排除　真实文件与授权执行
- 正常　选中同名材料的一段并返回。异常　来源变化时保留旧依据，不擅自切新版
- 技术证据　原型证据见 #24 HANDOFF.md，真实文件未测。
- 复核　待独立复核
- 本人验收　未记录此版本验收
- 变更后连带复验　ProjectBrowse

## 流程 · 普通对话与多会话切换 · ChatSwitch

- 局部试验　归属 #9 · p0/9-d-experience · 6b79d1a44cb1d100b50ede719acfa12ca4cf4782
- 试用入口　engineering/p0/D/workspace/same-chat.html
- 范围　先核对同一聊天 A→B→A 和跨会话草稿隔离。排除　不重启 #25，不代表普通对话整页完整
- 正常　切换环境后编辑新草稿，再返回原环境。异常　两种迟到顺序均只更新旧尝试，新选区和焦点保留
- 技术证据　D31 模拟 1240/320 宽通过，发送 1 次、只读核对 2 次。
- 复核　38-9-same-chat-route 已核对部分语义，整条流程待复核
- 本人验收　未记录此版本验收
- 变更后连带复验　仅本项

## 流程 · 任务列表到详情 · TaskBrowse

- 待组合　归属 #23 · research/23-task · 73f6f98136e025f2a8b0c00c0304d0a21cee2b40
- 试用入口　prototypes/task/index.html
- 范围　列表与详情来回。排除　不放行任务行
- 正常　打开任务并从详情返回。异常　列表重排时不切错目标
- 技术证据　#23 HANDOFF.md，行的 Esc 问题复验前不采用相关返回行为。
- 复核　待局部复验
- 本人验收　未记录此版本验收
- 变更后连带复验　仅本项

## 流程 · 项目资料找回 · ProjectBrowse

- 待组合　归属 #24 · research/24-project-files · 9cbd88981d36f1217ffc356561d75dcfc3b6a137
- 试用入口　prototypes/project-files/index.html
- 范围　从项目定位材料。排除　对话引用后续另验
- 正常　找到正确来源并返回。异常　材料失效时不恢复到错误文件
- 技术证据　见 #24 HANDOFF.md，组合到桌面后另验。
- 复核　待独立复核
- 本人验收　未记录此版本验收
- 变更后连带复验　仅本项

## 组件 · 交付证据与判断 · DeliveryEvidence

- 待分工　仅借用来源 #13 · main · 7baac52014ce71dcdb094d1f1c76e681f867b6c8
- 试用入口　app/README.md
- 范围　沿用本地手选报告与证据对照样例。排除　不代替 #13 试用，不判断外部结果
- 正常　查看原版依据，分清暂缓、退回与通过。异常　旧证据、缺证据与错误版本不能确认新交付
- 技术证据　#13 PR #33 提供可用基线，#50 只作技术对照，未新增产品入口。
- 复核　待专项复核
- 本人验收　未记录此版本验收
- 变更后连带复验　DeliveryReturn

## 流程 · 交付查看、退回与恢复 · DeliveryReturn

- 待本人试用　归属 #13 · main · 7baac52014ce71dcdb094d1f1c76e681f867b6c8
- 试用入口　app/README.md
- 范围　桌面 D13 的本地返回与恢复。排除　不假定已接 D31 输入框
- 正常　打开报告，定位依据，退回并重开检查草稿和选区。异常　中途取消不保存意见，旧版本不覆盖新决定，手选零派发
- 技术证据　#13 已合入 7baac52，#50 草稿的技术试验单独保留。
- 复核　本地交付有工程审查，页面未验收
- 本人验收　未记录此版本验收
- 变更后连带复验　仅本项
