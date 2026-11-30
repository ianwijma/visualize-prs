/* Keyboard focus survives re-renders: most actions rebuild panel / header / diff via innerHTML, which drops focus to <body>.
   captureFocus() describes the focused control (container + data-act + identifying data-*), restoreFocus() finds its twin afterwards. */
const ROOTS = ['updatebar', 'header', 'banner', 'timeline', 'toolbar', 'crumbs', 'legend', 'listview', 'panel', 'diffview', 'pop', 'drawer', 'ask'];
const KEYS = ['path', 'id', 'k', 'tab', 'sha', 'f', 'agent', 'hi', 'key', 'd', 'nid', 'lk', 'url', 'gid'];
const qv = (v) => String(v).replace(/["\\]/g, '\\$&');
const idle = () => { const a = document.activeElement; return !a || a === document.body || a === document.documentElement || !document.contains(a); };

export function captureFocus() {
  const a = document.activeElement;
  if (idle()) return null;
  const root = ROOTS.find((id) => { const r = document.getElementById(id); return r && r.contains(a); });
  if (!root) return null;
  let sel = null;
  if (a.id) sel = '#' + qv(a.id);
  else if (a.dataset && a.dataset.act) sel = `[data-act="${qv(a.dataset.act)}"]` + KEYS.filter((k) => a.dataset[k] != null).map((k) => `[data-${k}="${qv(a.dataset[k])}"]`).join('');
  else if (a.classList.contains('dv-main')) sel = '.dv-main';
  else if (a.classList.contains('dv-nav')) sel = '.dv-nav';
  else if (a.tagName === 'SUMMARY' && a.parentElement && a.parentElement.dataset.fold) sel = `details[data-fold="${qv(a.parentElement.dataset.fold)}"] > summary`;
  else if (a.classList.contains('finding') && a.dataset.k) sel = `.finding[data-k="${qv(a.dataset.k)}"]`;
  const r = document.getElementById(root);
  let idx = 0;
  if (sel) { try { idx = Math.max(0, [...r.querySelectorAll(sel)].indexOf(a)); } catch (e) { sel = null; } }
  return { root, sel, idx };
}
// true when focus was put back (only acts when focus is currently lost)
export function restoreFocus(d) {
  if (!d || !idle()) return false;
  const r = document.getElementById(d.root);
  if (!r || r.hidden || r.inert) return false;
  let el = null;
  if (d.sel) { try { const all = r.querySelectorAll(d.sel); el = all[d.idx] || all[0] || null; } catch (e) { el = null; } }
  if (!el && d.root === 'diffview') el = r.querySelector('.dv-main');
  if (!el && ['panel', 'header', 'timeline', 'legend', 'listview'].includes(d.root)) { // the control is gone (row replaced by another panel): keep the place at the container
    if (!r.hasAttribute('tabindex')) r.tabIndex = -1;
    el = r;
  }
  if (!el && d.root === 'pop') el = r;
  if (!el) return false;
  try { el.focus({ preventScroll: true }); } catch (e) { return false; }
  return document.activeElement === el;
}
