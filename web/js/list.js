/* List view of the stage: the full review order as a readable outline (same selection model as the map). */
import { $, announce } from './dom.js';
import { diveGroup, openDiff } from './nav.js';
import { cy, fit } from './map.js';
import { fileMark, riskTag, sevBadge, statHtml } from './panels.js';
import { S, bump, commitSet, disp, estMin, fKind, fRisk, model, openFindings, reviewedOf, searchSet, setViewMode, sinceSet, ui, uiv, unresolved, viewMode } from './state.js';
import { aiText, dirname, esc, fmtMin, ic, plural, stripTicks } from './util.js';

const RISK_ORDER = ['high', 'medium', 'low'];
export function renderList(force) {
  const el = $('listview');
  const on = viewMode() === 'list' && !!S && (S.files || []).length > 0;
  el.hidden = !on;
  if (!on) { el._k = ''; return; }
  const key = S._sig + '|' + uiv;
  if (!force && el._k === key) return;
  el._k = key;
  const m = model();
  const cs = commitSet(), ss = searchSet(m), sv = sinceSet(m);
  const lit = (p) => (!cs || cs.has(p)) && (!ss || ss.has(p)) && (!sv || sv.has(p));
  const filtered = !!(cs || ss || sv);
  const cur = ui.sel.type === 'file' ? ui.sel.path : null;
  const groups = ui.focus && m.groupById.get(ui.focus) ? [m.groupById.get(ui.focus)] : m.groups;
  // roving tabindex: exactly one row is a tab stop (the selected one, else the first)
  const stop = cur && groups.some((g) => g.files.includes(cur) && !ui.listFold.has(g.id)) ? 'f:' + cur : ui.sel.type === 'group' && groups.some((g) => g.id === ui.sel.id) ? 'g:' + ui.sel.id : groups.length ? 'g:' + groups[0].id : '';
  const sc = el.scrollTop;
  const rows = groups.map((g) => {
    const files = g.files.map((p) => m.byPath.get(p)).filter(Boolean);
    const folded = ui.listFold.has(g.id), nv = reviewedOf(g);
    const fnd = files.flatMap((f) => openFindings(m, f.path));
    const est = !m.provisional ? files.reduce((a, f) => a + estMin(f), 0) : 0;
    const mix = RISK_ORDER.filter((r) => g.risk[r]).map((r) => `<span class="rk" title="${g.risk[r]} ${r} risk"><span class="dot ${r}"></span>${g.risk[r]}<span class="sr-only"> ${r} risk</span></span>`).join('');
    const sel = ui.sel.type === 'group' && ui.sel.id === g.id;
    const head = `<div class="lrow lg${sel ? ' sel' : ''}${filtered && !g.files.some(lit) ? ' dim' : ''}" role="button" tabindex="${stop === 'g:' + g.id ? 0 : -1}" data-act="selGroup" data-id="${esc(g.id)}" data-lr="g" aria-expanded="${!folded}"${sel ? ' aria-current="true"' : ''}>
      <button class="lfold" tabindex="-1" data-act="listFold" data-id="${esc(g.id)}" aria-label="${folded ? 'Expand' : 'Collapse'} group ${esc(g.title)}" title="${folded ? 'Expand' : 'Collapse'} (Right / Left)">${ic(folded ? 'chevron-right' : 'chevron-down')}</button>
      <span class="num">${g.n}</span><span class="ltitle"><b>${esc(g.title)}</b>${g.summary ? `<small>${esc(stripTicks(g.summary))}</small>` : ''}</span>
      <span class="lmeta">${mix}${fnd.length ? sevBadge(fnd) : ''}<span class="${nv === g.files.length && g.files.length ? 'vwd' : ''}">${nv}/${g.files.length} reviewed</span><span class="stat"><span class="add">+${g.add}</span> <span class="del">&minus;${g.del}</span></span>${est > 0 ? `<span>${fmtMin(est)}</span>` : ''}</span></div>`;
    if (folded) return `<div class="lgrp">${head}</div>`;
    const body = files.map((f) => {
      const p = f.path, d = dirname(p), nf = openFindings(m, p), un = unresolved(m, p), isSel = cur === p;
      const sm = f.analysis && aiText(f.analysis.summary) ? stripTicks(aiText(f.analysis.summary)) : '';
      return `<div class="lrow lf${isSel ? ' sel' : ''}${ui.reviewed.has(p) ? ' viewed' : ''}${(filtered && !lit(p)) || (f.noise_ratio || 0) >= 1 ? ' dim' : ''}" role="button" tabindex="${stop === 'f:' + p ? 0 : -1}" data-act="selFile" data-path="${esc(p)}" data-lr="f" title="${esc(p)}"${isSel ? ' aria-current="true"' : ''}>
        <span class="dot ${esc(fRisk(f))}" aria-hidden="true"></span><span class="lname"><span class="nm">${fileMark(p)}${esc(disp(p))}${d ? ` <small>${esc(d)}</small>` : ''}</span>${sm ? `<span class="lsum">${esc(sm)}</span>` : ''}</span>
        <span class="lmeta">${un ? `<span class="badge info" title="${plural(un, 'unresolved thread')}">${un}<span class="sr-only"> unresolved threads</span></span>` : ''}${nf.length ? sevBadge(nf) : ''}<span class="lkind">${esc(fKind(f))}</span>${riskTag(f.analysis && f.analysis.risk)}${statHtml(f)}</span></div>`;
    }).join('');
    return `<div class="lgrp">${head}<div class="lfiles">${body}</div></div>`;
  }).join('');
  el.innerHTML = `<div class="lvin" role="group" aria-label="Review order: groups and files">${rows}</div>`;
  el.scrollTop = sc;
  const sel = el.querySelector('.lrow.sel');
  const sk = ui.sel.type + (ui.sel.path || ui.sel.id || '');
  if (sel && el._sel !== sk) sel.scrollIntoView({ block: 'nearest' });
  el._sel = sk;
}
export function setView(v) {
  if (viewMode() === v) return;
  setViewMode(v);
  const g = $('cy'); if (g) g._k = '';
  bump();
  announce(v === 'list' ? 'List view' : 'Map view');
  if (v === 'map') setTimeout(() => { if (cy) { cy.resize(); fit(false); } }, 40);
  else setTimeout(() => { const r = document.querySelector('#listview .lrow[tabindex="0"]'); if (r && document.activeElement === document.body) r.focus(); }, 0);
}
// keys inside the list: Up / Down / Home / End move focus, Left / Right fold, Enter selects (a second Enter opens the diff / dives in), Space selects
export function listKey(e) {
  const row = e.target.closest && e.target.closest('#listview .lrow');
  if (!row) return false;
  const rows = [...document.querySelectorAll('#listview .lrow')];
  const i = rows.indexOf(row);
  const go = (j) => { const r = rows[Math.max(0, Math.min(rows.length - 1, j))]; if (r) { rows.forEach((x) => { x.tabIndex = -1; }); r.tabIndex = 0; r.focus(); r.scrollIntoView({ block: 'nearest' }); } e.preventDefault(); return true; };
  if (e.key === 'ArrowDown') return go(i + 1);
  if (e.key === 'ArrowUp') return go(i - 1);
  if (e.key === 'Home') return go(0);
  if (e.key === 'End') return go(rows.length - 1);
  const isG = row.dataset.lr === 'g';
  if (e.key === 'ArrowRight' && isG) { if (ui.listFold.has(row.dataset.id)) { ui.listFold.delete(row.dataset.id); bump(); } else go(i + 1); e.preventDefault(); return true; }
  if (e.key === 'ArrowLeft') {
    if (isG && !ui.listFold.has(row.dataset.id)) { ui.listFold.add(row.dataset.id); bump(); }
    else if (!isG) { const g = rows.slice(0, i).reverse().find((x) => x.dataset.lr === 'g'); if (g) { rows.forEach((x) => { x.tabIndex = -1; }); g.tabIndex = 0; g.focus(); } }
    e.preventDefault(); return true;
  }
  if (e.key === 'Enter' || e.key === ' ') {
    const selected = row.classList.contains('sel');
    if (e.key === 'Enter' && selected) { e.preventDefault(); if (isG) diveGroup(row.dataset.id); else openDiff(row.dataset.path); return true; }
    e.preventDefault(); row.click(); return true;
  }
  return false;
}
