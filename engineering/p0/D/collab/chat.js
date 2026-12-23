'use strict';
// Consumer examples only. This file is shared by the local picker and the tests.
// Each count is for the entire scripted example, including explicit user actions.
(() => {
  const lost='lost_receipt_reopens_unknown_and_only_reads_original_attempt';
  const scope='no_lookup_without_live_read_scope';
  const examples=[
    {id:'chat.ready',group:'输入环境',name:'正常对话',hint:'切换模型，试发一条模拟消息',fixture:'reply',
      expect:{sends:1,reads:0,result:'reply'}},
    {id:'chat.loading',group:'输入环境',name:'正在读取模型',hint:'可以继续起草，等模型列表返回',fixture:'loading',
      expect:{sends:0,reads:0,result:'blocked'}},
    {id:'chat.empty',group:'输入环境',name:'暂无可用模型',hint:'不替你选择其他环境',fixture:'empty',
      expect:{sends:0,reads:0,result:'blocked'}},
    {id:'chat.offline',group:'输入环境',name:'连接已断开',hint:'保留草稿，恢复连接后不自动发送',fixture:'offline',
      expect:{sends:0,reads:0,result:'blocked'}},
    {id:'chat.denied',group:'输入环境',name:'未获发送权限',hint:'仍可编辑，不能提交',fixture:'denied',
      reference:'no_grant_and_manual_report_never_reach_service',expect:{sends:0,reads:0,result:'blocked'}},
    {id:'chat.not-sent',group:'发送之后',name:'确定未发出',hint:'模拟连接申请失败，需重新授权',fixture:'not-sent',
      reference:'failed_acquire_is_final_and_releases_writer_only_for_fresh_grant',expect:{sends:0,reads:0,result:'not-sent'}},
    {id:'chat.unknown',group:'发送之后',name:'回执丢失',hint:'发送一次，手动核对两次，观察回执变化',fixture:'lost',
      reference:lost,expect:{sends:1,reads:2,result:'accepted'}},
    {id:'chat.revoked',group:'发送之后',name:'核对前撤权',hint:'回执丢失后撤销读取权限',fixture:'revoked',
      reference:scope,expect:{sends:1,reads:0,result:'unknown'}},
    {id:'chat.expired',group:'发送之后',name:'核对前过期',hint:'读取许可已过期，保留未知状态',fixture:'expired',
      reference:scope,expect:{sends:1,reads:0,result:'unknown'}},
    {id:'chat.accepted',group:'发送之后',name:'已受理',hint:'对方已接手，暂时没有结果',fixture:'accepted',
      reference:'once_only_and_single_writer',expect:{sends:1,reads:0,result:'accepted'}}
  ];
  if(typeof module!=='undefined'&&module.exports)module.exports=examples;
  else window.listTrial.chatExamples=examples;
})();
