// Shared by the widgets panel and the settings window.

// ---------------------------------------------------------------- helpers

/** Builds an element. Text is always added as text, never as HTML. */
function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (key === 'class') el.className = value;
    else if (key === 'style') el.style.cssText = value;
    else if (key.startsWith('on')) el.addEventListener(key.slice(2), value);
    else if (key in el) el[key] = value;
    else el.setAttribute(key, value);
  }
  el.append(...children.flat().filter(c => c !== null && c !== undefined && c !== false));
  return el;
}
/** Windows' accent colour, for where CSS variables don't reach. */
const accentColor = (name = '--accent') => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
const $ = id => document.getElementById(id);
const newId = () => Math.random().toString(36).slice(2, 10) + Date.now().toString(36);

const waiting = new Map();
let lastCall = 0;
function call(name, args) {
  return new Promise((resolve, reject) => {
    const id = ++lastCall;
    waiting.set(id, { resolve, reject });
    window.chrome.webview.postMessage({ ...args, id, call: name });
  });
}
window.chrome.webview.addEventListener('message', ({ data }) => {
  if (data.event === 'view') return show(data.view); // each page has its own
  if (data.event) return window.onHostEvent?.(data);
  const promise = waiting.get(data.id);
  waiting.delete(data.id);
  if (promise) data.ok ? promise.resolve(data.value) : promise.reject(new Error(data.value));
});

let toastTimer;
/** Shows a message, optionally with a button such as "Undo". */
function toast(text, action, run) {
  const hide = () => $('toast').classList.remove('on');
  $('toast').replaceChildren(text, action ? h('button', { onclick: () => { hide(); run(); } }, action) : '');
  $('toast').classList.add('on');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(hide, action ? 8000 : 2600);
}
const openApp = target => call('open', { target }).catch(e => toast(e.message));
/** Small button that opens the matching Windows app. */
const appButton = (name, target) =>
  h('button', { class: 'plain dim', title: `Open ${name}`, onclick: () => openApp(target) }, `${name} ↗`);
const two = n => String(n).padStart(2, '0');
/** Seconds as 1:05:00 or 05:00. */
const clock = s => (s >= 3600 ? Math.floor(s / 3600) + ':' : '') + two(Math.floor(s / 60) % 60) + ':' + two(s % 60);
/** Runs `tick` now and every `ms`, until the returned function is called. */
function every(ms, tick) { tick(); const t = setInterval(tick, ms); return () => clearInterval(t); }

/** A month at a time. The wide size has two weeks, the small one just today. Returns a function that stops it. */
function showCalendar(body, size, locale) {
  const first = new Intl.Locale(locale).getWeekInfo?.().firstDay ?? 1;
  let offset = 0;
  const draw = () => {
    const today = new Date(), month = new Date(today.getFullYear(), today.getMonth() + offset, 1);
    const start = new Date(month); start.setDate(1 - (month.getDay() - first + 7) % 7);
    if (size === 'small') {
      return body.replaceChildren(h('div', { class: 'gap' }), h('span', { style: 'color:var(--accent);font-weight:600' }, today.toLocaleDateString(locale, { weekday: 'long' })),
        h('span', { class: 'huge' }, String(today.getDate())), h('span', { class: 'dim' }, today.toLocaleDateString(locale, { month: 'long', year: 'numeric' })), h('div', { class: 'gap' }));
    }
    // The wide size only has room for this week and the next.
    const isWide = size === 'wide';
    if (isWide) start.setTime(new Date(today.getFullYear(), today.getMonth(), today.getDate() - (today.getDay() - first + 7) % 7).getTime());
    const days = Array.from({ length: isWide ? 14 : 42 }, (_, i) => new Date(start.getFullYear(), start.getMonth(), start.getDate() + i));
    body.replaceChildren(
      h('div', { class: 'row' }, h('h2', { class: 'gap' }, month.toLocaleDateString(locale, { month: 'long', year: 'numeric' })),
        offset !== 0 && h('button', { class: 'plain dim', onclick: () => { offset = 0; draw(); } }, 'Today'),
        !isWide && h('button', { class: 'plain', title: 'Previous month', onclick: () => { offset--; draw(); } }, '‹'),
        !isWide && h('button', { class: 'plain', title: 'Next month', onclick: () => { offset++; draw(); } }, '›')),
      h('div', { class: 'month' },
        days.slice(0, 7).map(d => h('span', { class: 'dim' }, d.toLocaleDateString(locale, { weekday: 'narrow' }))),
        days.map(d => h('span', { class: d.toDateString() === today.toDateString() ? 'today' : !isWide && d.getMonth() !== month.getMonth() ? 'other' : '' }, String(d.getDate())))));
  };
  // Redrawn now and then, so that "today" moves on at midnight.
  return every(60e3, () => { if (!body.contains(document.activeElement)) draw(); });
}
