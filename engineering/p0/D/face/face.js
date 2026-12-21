'use strict';

const byId = id => document.getElementById(id);
const samples = {
  art: {hint:'插图画好了', title:'湖上的帆船', detail:'插图草稿 · 本地样例', action:'提修改意见'},
  run: {hint:'后台检查已结束', title:'缓存更新检查', detail:'模拟报告 · 12 项检查已完成。还有一处缓存失效策略需要仔细核对，可以读完这一段再看。', action:'补充要求'},
  chat: {hint:'小林发来一条消息', title:'小林 · 模拟消息', detail:'“能帮我整理一下下午讨论的两个方案吗？我想看看它们各自的取舍。”', action:'交给助手整理'}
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
  const session = byId('session');
  const layers = [...shell.querySelectorAll('.layer')];
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  let state = 'hidden';
  let kind = 'art';
  let topic = 'art';
  let quote = '';
  let density = 'auto';
  let unread = false;
  let restore = null;
  let composing = false;
  let quiet = false;
  let playing = false;
  let timer, finishRun, runReadyAt;
  let ready = false;
  const inChat = () => state === 'compact' || state === 'full';

  // Keep a single home session mounted. file: frames have opaque origins.
  // Both endpoints check the window identity and accept only this protocol.
  function sync(focus = false) {
    if (!ready) return;
    session.contentWindow.postMessage({
      type:'work-view', mode:state, density, topic, quote, focus:focus && !playing
    }, '*');
  }
  window.addEventListener('message', event => {
    if (event.source !== session.contentWindow) return;
    const data = event.data;
    if (data?.type === 'work-ready') {
      ready = true;
      sync(inChat());
    } else if (inChat()) {
      if (data?.type === 'work-escape') back();
      if (data?.type === 'work-touch') {
        cancel();
        menu(false);
      }
      if (data?.type === 'work-density') setDensity(data.value);
    }
  });
  session.src = '../index.html#director';

  function cancel() {
    clearTimeout(timer);
    playing = false;
    byId('play').querySelector('span').textContent = '演示动效';
  }
  function menu(visible) {
    byId('levels').hidden = !visible;
    byId('tune').setAttribute('aria-expanded',String(visible));
    if (visible) byId('levels').querySelector('[aria-pressed=true]').focus({preventScroll:true});
  }
  function setDensity(level) {
    if (!['low','auto','high'].includes(level)) return;
    density = level;
    shell.dataset.density = level;
    for (const b of document.querySelectorAll('[data-level]')) {
      b.setAttribute('aria-pressed',String(b.dataset.level === level));
    }
    const fromMenu = !byId('levels').hidden;
    menu(false);
    if (fromMenu && !inChat()) byId('tune').focus({preventScroll:true});
    sync(inChat());
  }
  function measure() {
    shell.style.setProperty('--expanded', (byId('heading').offsetHeight + byId('card').offsetHeight) + 'px');
  }
  new ResizeObserver(measure).observe(byId('card'));
  function show(next) {
    menu(false);
    state = next;
    const panel = inChat() || state === 'card';
    const full = state === 'full';
    for (const el of [byId('reading'),document.querySelector('header')]) el.inert = full;
    document.documentElement.classList.toggle('immersive',full);
    shell.dataset.kind = kind;
    shell.dataset.state = state;
    shell.dataset.unread = unread;
    shell.inert = state === 'hidden';
    for (const layer of layers) {
      const visible = (layer.id === 'heading' && panel) ||
        (layer === session && inChat()) || layer.id === state;
      layer.inert = !visible;
      layer.classList.toggle('active',visible);
    }
    const name = panel ? '收起' : state === 'progress' || unread ? '查看提示' : '打开对话';
    eyes.setAttribute('aria-label',name);
    eyes.title = name;
    eyes.setAttribute('aria-expanded',String(panel));
    byId('subject').textContent = inChat() ? 'Director' : samples[kind].title;
    byId('secondary').textContent = inChat() ? '本地模拟' : '样例';
    byId('expand').title = full ? '缩回小窗' : '展开主页';
    byId('expand').setAttribute('aria-label',byId('expand').title);
    byId('expand').querySelector('path').setAttribute('d',full ?
      'M20 10h-6V4m0 6 7-7M4 14h6v6m0-6-7 7' : 'M14 4h6v6m0-6-7 7M10 20H4v-6m0 6 7-7');
    measure();
    sync(inChat());
  }
  function blink() {
    if (reduced.matches) return;
    for (const eye of eyes.children) {
      eye.animate([{scale:'1 1'},{scale:'1 .14',offset:.42},{scale:'1 1'}],{duration:190});
    }
  }
  function fold() {
    cancel();
    const inside = shell.contains(document.activeElement);
    if (state === 'hint' || state === 'progress') unread = true;
    show('face');
    if (inside) {
      if (restore) restore();
      else eyes.focus({preventScroll:true});
    }
    restore = null;
  }
  function back() {
    if (!byId('levels').hidden) {
      menu(false);
      byId('tune').focus();
    } else if (state === 'full') show('compact');
    else fold();
  }
  function card() {
    unread = false;
    topic = kind;
    quote = '';
    const sample = samples[kind];
    byId('detail').textContent = kind === 'run' && performance.now() < runReadyAt
      ? '正在核对缓存更新策略。检查仍在进行，暂时不用处理。' : sample.detail;
    byId('respond').textContent = sample.action;
    show('card');
    if (!playing) eyes.focus({preventScroll:true});
  }
  function talk(next='compact') {
    unread = false;
    show(next);
  }
  function arrive(sample, demo=false) {
    cancel();
    playing = demo;
    kind = topic = sample;
    quote = '';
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
    if (demo) sequence.push([2700,card],[4500,() => talk()],[7000,() => talk('full')],
      [9550,() => talk()],[11100,fold]);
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

  document.addEventListener('pointerdown',event => {
    if (!shell.contains(event.target)) {
      if (byId('play').contains(event.target) && playing) return;
      if (inChat() || state === 'card') {
        cancel();
        show('face');
      }
      restore = byId('talk').contains(event.target) ? host.capture() : null;
    } else {
      if (!shell.contains(document.activeElement)) restore = host.capture();
      if (!byId('tune').contains(event.target) && !byId('levels').contains(event.target)) menu(false);
      cancel();
    }
  },true);
  eyes.onclick = () => {
    cancel();
    if (inChat() || state === 'card') fold();
    else if (state === 'progress' || unread) card();
    else talk();
  };
  byId('hint').onclick = () => { cancel(); card(); };
  byId('talk').onclick = () => { cancel(); talk(); };
  byId('later').onclick = () => { unread = true; fold(); };
  byId('shrink').onclick = fold;
  byId('respond').onclick = () => { cancel(); talk(); };
  byId('expand').onclick = () => { cancel(); talk(state === 'full' ? 'compact' : 'full'); };
  byId('tune').onclick = () => menu(byId('levels').hidden);
  for (const b of document.querySelectorAll('[data-level]')) b.onclick = () => setDensity(b.dataset.level);
  document.addEventListener('compositionstart', () => composing = true);
  document.addEventListener('compositionend', () => composing = false);
  document.addEventListener('keydown',event => {
    if (composing || event.isComposing || event.keyCode === 229) return;
    if (event.key === 'Escape' && state !== 'face') {
      event.preventDefault();
      cancel();
      back();
    } else if (event.key === '/' && !(event.target instanceof HTMLTextAreaElement)) {
      event.preventDefault();
      cancel();
      restore = host.capture();
      topic = 'ask';
      quote = host.excerpt();
      talk();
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
  setDensity(density);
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
