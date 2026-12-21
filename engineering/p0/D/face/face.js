'use strict';

const byId = id => document.getElementById(id);
const samples = {
  art: {hint:'插图画好了', title:'湖上的帆船', detail:'插图草稿 · 本地样例', action:'提修改意见', prompt:'想让插图改哪里？'},
  run: {hint:'后台检查已结束', title:'缓存更新检查', detail:'模拟报告 · 12 项检查已完成。还有一处缓存失效策略需要仔细核对，可以读完这一段再看。', action:'补充要求', prompt:'希望再检查什么？'},
  chat: {hint:'小林发来一条消息', title:'小林 · 模拟消息', detail:'“能帮我整理一下下午讨论的两个方案吗？我想看看它们各自的取舍。”', action:'交给助手整理', prompt:'交代一下整理要求…'}
};

// The host owns the reading anchor. The assistant receives an excerpt only
// when the reader explicitly asks about a selection.
function readingHost(root) {
  const containsRange = r => r && root.contains(r.commonAncestorContainer);
  return {
    capture() {
      const el = document.activeElement;
      if (root.contains(el) && el instanceof HTMLTextAreaElement) {
        const {selectionStart, selectionEnd, selectionDirection, scrollTop} = el;
        return () => {
          if (!el.isConnected) return;
          el.focus({preventScroll:true});
          el.setSelectionRange(selectionStart, selectionEnd, selectionDirection);
          el.scrollTop = scrollTop;
        };
      }
      const selection = getSelection();
      if (!selection.rangeCount || !containsRange(selection.getRangeAt(0))) return null;
      const range = selection.getRangeAt(0).cloneRange();
      return () => {
        if (!containsRange(range)) return;
        selection.removeAllRanges();
        selection.addRange(range);
      };
    },
    excerpt() {
      const selection = getSelection();
      return selection.rangeCount && containsRange(selection.getRangeAt(0))
        ? selection.toString().trim().slice(0,240) : '';
    }
  };
}

function assistant(host) {
  const shell = byId('companion');
  const eyes = byId('eyes');
  const input = byId('message');
  const drafts = new Map();
  const layers = [...shell.querySelectorAll('.layer')];
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const panels = {card:'card',write:'compose',receipt:'receipt'};
  let kind = 'art';
  let state = 'hidden';
  let unread = false;
  let quiet = false;
  let runReadyAt = 0;
  let restore = null;
  let composing = false;
  let playing = false;
  let timer;
  let finishRun;
  let quote = '';
  let savedKind = '';
  let asking = false;

  function cancel() {
    clearTimeout(timer);
    playing = false;
    byId('play').querySelector('span').textContent = '演示动效';
  }
  function remember() {
    if (state !== 'write' || playing) return;
    drafts.set(savedKind,{value:input.value, start:input.selectionStart, end:input.selectionEnd,
      direction:input.selectionDirection, scroll:input.scrollTop, quote});
  }
  function measure() {
    const body = byId(panels[state]);
    if (body) shell.style.setProperty('--expanded', (byId('heading').offsetHeight + body.offsetHeight) + 'px');
  }
  const resizer = new ResizeObserver(measure);
  for (const id of Object.values(panels)) resizer.observe(byId(id));
  function show(next) {
    state = next;
    const panel = panels[state];
    shell.dataset.kind = kind;
    shell.dataset.state = state;
    shell.dataset.unread = unread;
    shell.inert = state === 'hidden';
    for (const layer of layers) {
      const visible = layer.id === panel || (layer.id === 'heading' && !!panel) ||
        (layer.id === 'hint' && state === 'hint');
      layer.inert = !visible;
      layer.classList.toggle('active',visible);
    }
    const name = panel ? '收起' : state === 'progress' ? '查看后台任务' :
      state === 'hint' || unread ? '查看提示' : '展开输入框';
    eyes.setAttribute('aria-label',name);
    eyes.title = name;
    eyes.setAttribute('aria-expanded',String(!!panel));
    measure();
  }
  function blink() {
    if (reduced.matches) return;
    for (const eye of eyes.children) {
      eye.animate([{scale:'1 1'},{scale:'1 .14',offset:.42},{scale:'1 1'}],{duration:190});
    }
  }
  function fold() {
    remember();
    cancel();
    const inside = shell.contains(document.activeElement);
    if (state === 'hint' || state === 'progress') unread = true;
    show('face');
    if (inside) {
      document.activeElement.blur();
      if (restore) restore();
      else eyes.focus({preventScroll:true});
    }
    restore = null;
  }
  function card() {
    remember();
    unread = false;
    asking = false;
    const sample = samples[kind];
    byId('subject').textContent = sample.title;
    byId('detail').textContent = kind === 'run' && performance.now() < runReadyAt
      ? '正在核对缓存更新策略。检查仍在进行，暂时不用处理。' : sample.detail;
    byId('respond').textContent = sample.action;
    show('card');
    if (!playing) eyes.focus({preventScroll:true});
  }
  function write(excerpt='') {
    if (asking && excerpt) quote = excerpt;
    savedKind = asking ? 'ask:' + quote : kind;
    const saved = drafts.get(savedKind);
    quote = excerpt || saved?.quote || '';
    byId('quote').textContent = quote;
    byId('previous').hidden = asking;
    byId('subject').textContent = asking ? (quote ? '关于选段' : '临时插问') : samples[kind].action;
    input.placeholder = asking ? (quote ? '想问这段话的什么？' : '想做点什么？') : samples[kind].prompt;
    input.value = saved?.value ?? '';
    byId('send').disabled = !input.value.trim();
    show('write');
    if (!playing) {
      input.focus({preventScroll:true});
      if (saved) {
        input.setSelectionRange(saved.start,saved.end,saved.direction);
        input.scrollTop = saved.scroll;
      }
    }
  }
  function submit() {
    if (!input.value.trim() || composing) return;
    byId('subject').textContent = '已在本页模拟记录';
    byId('echo').textContent = '“' + input.value.trim() + '”　没有发送给外部服务。';
    drafts.delete(savedKind);
    quote = '';
    input.value = '';
    show('receipt');
    eyes.focus({preventScroll:true});
  }
  function arrive(sample, demo=false) {
    cancel();
    remember();
    playing = demo;
    asking = false;
    quote = '';
    kind = sample;
    clearTimeout(finishRun);
    if (kind === 'run') {
      runReadyAt = performance.now() + 4700;
      finishRun = setTimeout(() => {
        if (state === 'card') byId('detail').textContent = samples.run.detail;
      },4700);
    }
    unread = false;
    if (demo) byId('play').querySelector('span').textContent = '停止演示';
    document.querySelectorAll('[data-sample]').forEach(b =>
      b.setAttribute('aria-pressed',String(b.dataset.sample === kind)));
    byId('brief').textContent = samples[kind].hint;
    if (quiet && !demo) {
      unread = true;
      show('face');
      return;
    }
    const sequence = [
      [0, () => show('hidden')],
      [320, () => show('face')],
      [790, blink],
      [1180, () => {
        show(kind === 'run' ? 'progress' : 'hint');
        byId('live').textContent = kind === 'run' ? '后台检查中' : samples[kind].hint;
      }]
    ];
    if (demo) sequence.push([3150,card],[5550,() => write()],[8150,fold]);
    else sequence.push([kind === 'run' ? 4700 : 9800, () => {
      if (shell.matches(':hover,:focus-within')) return;
      unread = true;
      show('face');
    }]);
    function tick(i) {
      sequence[i][1]();
      if (i+1 < sequence.length) timer = setTimeout(() => tick(i+1),sequence[i+1][0]-sequence[i][0]);
    }
    tick(0);
  }

  // Snapshot before the browser moves focus. Background arrivals never focus a control.
  document.addEventListener('pointerdown',event => {
    if (!shell.contains(event.target)) {
      if (byId('play').contains(event.target) && playing) return;
      if (panels[state]) {
        remember();
        cancel();
        show('face');
      }
      restore = null;
    } else {
      if (!shell.contains(document.activeElement)) restore = host.capture();
      cancel();
    }
  },true);
  shell.addEventListener('focusin', () => cancel());
  eyes.onclick = () => {
    cancel();
    if (panels[state]) fold();
    else if (state === 'hint' || state === 'progress' || unread) card();
    else { asking = !drafts.has(kind) || asking; write(); }
  };
  byId('hint').onclick = byId('previous').onclick = card;
  byId('later').onclick = () => { unread = true; fold(); };
  byId('shrink').onclick = byId('done').onclick = fold;
  byId('respond').onclick = () => write();
  byId('send').onclick = submit;
  input.oninput = () => { byId('send').disabled = !input.value.trim(); };
  document.addEventListener('compositionstart', () => composing = true);
  document.addEventListener('compositionend', () => composing = false);
  document.addEventListener('keydown',event => {
    if (composing || event.isComposing || event.keyCode === 229) return;
    if (event.key === 'Escape' && state !== 'face') {
      event.preventDefault();
      fold();
    } else if (event.key === '/' && !(event.target instanceof HTMLTextAreaElement)) {
      event.preventDefault();
      cancel();
      restore = host.capture();
      asking = true;
      quote = host.excerpt();
      write(quote);
    } else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && event.target === input) {
      event.preventDefault();
      submit();
    }
  });
  document.querySelectorAll('[data-sample]').forEach(b => b.onclick = () => arrive(b.dataset.sample));
  byId('play').onclick = () => playing ? fold() : arrive(kind,true);
  byId('quiet').onclick = () => {
    quiet = !quiet;
    byId('quiet').setAttribute('aria-pressed',String(quiet));
    if (quiet) fold();
    else if (unread) arrive(kind);
  };
  arrive('art');
}

for (const id of ['low','sum','base']) {
  const points = [];
  for (let x=0;x<=255;x++) {
    const smooth = 64 - 33*Math.sin(x/29) - 8*Math.cos(x/16);
    const y = id === 'sum' ? smooth + 7*Math.sin(x*.59) + 3*Math.sin(x*.93) : smooth;
    points.push((x ? 'L' : 'M') + x + ' ' + y.toFixed(2));
  }
  byId(id).setAttribute('d',points.join(' '));
}
assistant(readingHost(byId('reading')));
