'use strict';
// Separate two simulated policies, retaining the decision and reading history of each.
window.bulletin=(()=>{
  const days=[
    {day:22,topic:'记忆与学习',title:'隔一天再复习，记得更久吗？',
      intro:'同样用二十分钟复习，把时间拆成两次，和一口气读完有什么区别？把视线从当天移到一周后，两组的差距才逐渐显现。',
      labels:['间隔复习','集中复习'],values:[[91,84,77,72,69],[94,76,62,54,48]],axis:['当天','第 1 天','第 3 天','第 5 天','第 7 天'],metric:'回忆正确率',note:'一周后，两组相差 21 个百分点。',section:'把测验放远一点',
      body:'如果只看当天的测验，集中复习组还略高一些。把同一份题目留到第七天，两组的位置就交换了。比较学习方法时，先问自己想在什么时候记得。',extra:'两组的总复习时间相同。示例只改变复习间隔，测验材料和计分口径保持一致。'},
    {day:21,topic:'视觉注意',title:'提示出现时，视线去了哪里？',
      intro:'读一段文字时，提示停留的位置会改变接下来的几秒。我们把提示放在页边与正文中央，观察读者回到原句的过程。',
      labels:['页边提示','居中提示'],values:[[27,48,68,83,92],[18,24,38,58,73]],axis:['0 秒','1 秒','2 秒','3 秒','4 秒'],metric:'已回到原句的比例',note:'四秒时，页边组多了 19 个百分点。',section:'看见消息之后',
      body:'同一条短消息，读者可以先扫一眼，再决定是否打开。回到原句的速度并不能代替对内容的理解，还需要单独做一次理解测验。',extra:'返回原句按视线重新落在中断前那一行计算。两组提示文字和显示时长一致。'},
    {day:20,topic:'主动回忆',title:'合上笔记，能讲清刚读过的内容吗？',
      intro:'读完一小节后，一组先合上笔记写出要点，另一组再读一遍。两组都在练习结束后收到相同的反馈。',
      labels:['先回忆','再阅读'],values:[[42,59,71,80,87],[45,51,57,63,68]],axis:['初测','练习 1','练习 2','练习 3','练习 4'],metric:'要点覆盖率',note:'第四次练习后，相差 19 个百分点。',section:'给想不起来的地方留个记号',
      body:'先写出能记得的部分，再翻开原文核对。把遗漏的要点单列出来，下一次可以先从这些地方开始。',extra:'每轮练习时间相同。要点覆盖率只统计事先列出的要点，不评估叙述质量。'}
  ];
  let review=false, last=22, batchNumber=0;
  const read=new Set([20]);
  const editions=days.map((d,i)=>({
    id:'DB-'+d.day,issueDay:d.day,project:3,title:'研究简报 · 12 月 '+d.day+' 日',owner:4,links:[9],
    body:d.title,status:i===2?4:2,rev:1,history:i===2?['已采纳第 1 版']:[],held:false
  }));
  const edition=n=>editions.find(x=>x.issueDay===n);
  const status=n=>review?statusText(edition(n)):(read.has(n)?'已读':'未读');
  const list=()=>days.map(d=>`<button class="issueLink" data-day="${d.day}"><strong>12 / ${d.day}</strong><span class="clip">${d.title}</span><small>${status(d.day)}</small></button>`).join('');
  function chart(d){
    const x=i=>44+124*i,y=v=>184-1.64*v;
    const grid=[0,25,50,75,100].map(v=>`<text x="28" y="${y(v)+4}" text-anchor="end">${v}</text><path d="M44 ${y(v)}H550" stroke="#dfe5e1" stroke-dasharray="3 4"/>`).join('');
    const labels=d.axis.map((a,i)=>`<text x="${x(i)}" y="208" text-anchor="middle">${a}</text>`).join('');
    const lines=d.values.map((values,n)=>{
      const color=n?'#a58c68':'#177563';
      const points=values.map((v,i)=>x(i)+','+y(v)).join(' ');
      return `<polyline points="${points}" fill="none" stroke="${color}" stroke-width="2.7" stroke-linejoin="round"/>
        ${values.map((v,i)=>`<circle cx="${x(i)}" cy="${y(v)}" r="3.7" fill="#fff" stroke="${color}" stroke-width="2"><title>${d.axis[i]} · ${d.labels[n]} ${v}%</title></circle>`).join('')}
        <text x="554" y="${y(values.at(-1))+5}" fill="${color}" font-weight="600">${values.at(-1)}%</text>`;
    }).join('');
    return `<figure><div><b>${d.metric} · %</b><span>${d.labels[0]}</span><span>${d.labels[1]}</span></div>
      <svg viewBox="0 0 600 222" role="img" aria-label="${d.metric}。${d.note}">${grid+labels+lines}</svg>
      <figcaption>${d.note}<small>合成数据</small></figcaption></figure>`;
  }
  function paint(){
    const d=days.find(x=>x.day===view.brief),t=edition(d.day);
    last=d.day;
    $('title').innerHTML=icon('paper')+'每日研究简报';
    $('actions').innerHTML='<button class="soft" id="batch">'+icon('spark')+'模拟多项交付</button>';
    const pending=editions.filter(waiting).length;
    const no=editions.filter(x=>x.status===1).length;
    const summary=review?`${pending} 期待验收${no?' · '+no+' 期修改中':''}，各期独立。`:'只收录简报，不新增任务。';
    const decides=review?`<button class="soft" id="judge">${t.status===1?'模拟重交':t.status===4?'查看记录':t.held?'恢复验收':'验收本期'}</button>`:
      `<button class="soft" id="markRead">${read.has(last)?icon('check')+'已读':'标为已读'}</button>`;
    $('brief').innerHTML=`<article class="paper">
      <div class="policies"><div role="group" aria-label="比较调度方式">
      <button data-policy="read" aria-pressed="${!review}">只阅读</button>
      <button data-policy="review" aria-pressed="${review}">每期验收</button></div>
      <span>本地模拟 · 每早 08:00</span></div>
      <div class="dispatch">${brand}<span><b>Director</b>　${summary}</span></div>
      <div class="dates">${days.map(({day})=>`<button data-day="${day}" aria-pressed="${day===last}" title="${status(day)}">12 / ${day}<i class="dayDot ${review?'s'+edition(day).status:read.has(day)?'read':''}"></i></button>`).join('')}${decides}</div>
      <div class="kicker">${d.topic} <span>·</span> 2026 年 12 月 ${last} 日 <span>·</span> ${status(last)}${review?'　v'+t.rev:''}</div>
      <h1>${d.title}</h1>
      <p class="lede">${d.intro}</p>
      ${review&&t.status===1?`<p class="revision">退回意见　${esc(t.history[0])}</p>`:''}
      ${review&&t.rev>1?`<p class="revision">第 ${t.rev} 版补充　${d.extra}</p>`:''}
      ${chart(d)}<h2>${d.section}</h2><p>${d.body}</p>
      <details><summary>查看示例数据与口径</summary><p>${d.extra} 简报为交互演示编写，未引用真实研究。</p>
      <table><thead><tr><th>阶段</th>${d.labels.map(l=>'<th>'+l+'</th>').join('')}</tr></thead><tbody>${d.axis.map((a,i)=>`<tr><td>${a}</td><td>${d.values[0][i]}%</td><td>${d.values[1][i]}%</td></tr>`).join('')}</tbody></table></details>
      <div class="paperEnd">研究助手 · 模拟简报　/　刷新后重置</div>
    </article>`;
    $('brief').scrollTop=view.y||0;
  }
  function visit(n=last){
    if(modal.open)closeModal(false);
    if(view.brief!==n)go({brief:n,project:3});
    else menu(false);
    window.listDock?.reading();
  }
  function policy(next){
    if(next===review)return;
    save();
    review=next;
    if(review)jobs.unshift(...editions);
    else for(const t of editions)jobs.splice(jobs.indexOf(t),1);
    queuePanel.refresh({focusEditions:review});
    queuePanel.select(1);
    render();
    listDock.compare(review);
    document.querySelector('[data-policy][aria-pressed=true]').focus({preventScroll:true});
  }
  function batch(){
    // Repeatable local event. No background service or timer is started.
    const available=jobs.filter(t=>!t.issueDay&&t.status===1&&t!==queuePanel.pending).slice(0,3);
    while(available.length<3){
      const i=batchNumber++%3, seq=1+Math.floor((batchNumber-1)/3);
      available.push(job('EV-'+batchNumber,3,['核对引用页码','整理对照材料','检查图表标注'][i]+' · '+seq,1,[9],4,'已完成本轮模拟检查，请核对。'));
    }
    save();
    available.forEach(t=>applyAction(t,'deliver'));
    sidebar();queuePanel.refresh();
    listDock.deliver(available);
  }
  document.addEventListener('click',e=>{
    const b=e.target.closest('button');
    if(!b)return;
    if(b.dataset.day)visit(Number(b.dataset.day));
    if(b.dataset.policy)policy(b.dataset.policy==='review');
    if(b.id==='batch')batch();
    if(b.id==='markRead'){
      save();if(read.has(last))read.delete(last);else read.add(last);
      render();$('markRead').focus({preventScroll:true});
    }
    if(b.id==='judge'){
      const t=edition(last);
      if(t.status===1||t.held){
        save();applyAction(t,t.held?'later':'deliver');render();
        $('judge').focus({preventScroll:true});
      }else openPage({kind:'detail',id:t.id,which:0});
    }
  });
  return {visit,paint,list,status,get review(){return review;},get last(){return last;}};
})();
