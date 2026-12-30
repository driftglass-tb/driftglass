// Sliders and switches, shared by the quick settings and the settings window.

/** Sends the latest value, one at a time, however fast they come. */
function sender(send) {
  let next, busy = false;
  const push = async value => {
    next = value;
    if (busy) return;
    busy = true;
    while (next !== undefined) {
      const now = next;
      next = undefined;
      try { await send(now); } catch (e) { toast(e.message); }
    }
    busy = false;
  };
  push.isBusy = () => busy;
  return push;
}

/** A slider with `set(value)`. Isn't moved by updates while it's being used. */
function slider({ min = 0, max = 100, label, change, text = v => String(v) }) {
  const push = sender(change), number = h('span', { class: 'number dim' });
  let held = false;
  const paint = () => { input.style.setProperty('--at', `${100 * (input.value - min) / (max - min)}%`); number.textContent = text(+input.value); };
  const input = h('input', { type: 'range', min, max, 'aria-label': label,
    oninput: () => { paint(); push(+input.value); },
    onpointerdown: () => { held = true; }, onpointerup: () => { held = false; }, onpointercancel: () => { held = false; },
    onwheel: e => { e.preventDefault(); input.value = +input.value + (e.deltaY < 0 ? 1 : -1) * Math.max(1, Math.round((max - min) / 50)); paint(); push(+input.value); } });
  paint();
  return { input, number, set(value) { if (!held && !push.isBusy()) { input.value = value; paint(); } } };
}

const setOption = (name, value) => call('setOption', { name, value: +value });
