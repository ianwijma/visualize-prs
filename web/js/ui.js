/* Header, banner, timeline strip, toolbar, legend, crumbs, refresh(). */
import { devNotice, foreign, pendingOpen, pendingWhy, pin, prLabel } from './api.js';
import { renderDiff } from './diff.js';
import { $, md } from './dom.js';
import { renderInbox } from './inbox.js';
import { applyHighlight, buildStyle, centerOn, cy, fit, initCy, updateGraph } from './map.js';
import { allChanges, exitFocus, toggleSince } from './nav.js';
import { renderAsk, sortedNotes } from './notes.js';
import { renderPanel } from './panels.js';
import { reviewChip } from './review.js';
import { S, allCommits, bumpUiv, colorBy, connErr, estMin, fKind, inbox, isCollapsed, legendOpen, model, notesNow, searchSet, showRel, showTimeline, theme, ui, uiv, unresolved } from './state.js';
import { KINDS, RB, REL_KINDS, ago, esc, fmtMin, fmtN, ic, num, safeUrl, plural } from './util.js';

export function renderHeader() {
  const el = $('header');
  const p = S.pr;
  const prog = S.progress || {};
  const running = ['fetching', 'categorizing', 'relating'].includes(S.stage);
  const key = [S._sig, JSON.stringify(prog), S.stage, JSON.stringify(S.stats), uiv, theme, showTimeline, !!connErr, notesNow().length, [...ui.pending.keys()].join(',')].join('|');
  if (el._k === key) return;
  el._k = key;
  const nCommits = allCommits().length;
  const newN = ((S.watch && S.watch.new_commits) || []).length;
  let meta = '', title = '';
  const SEP = '<span class="sep">\u00b7</span>';
  if (p) {
    const isDraft = p.draft && p.state === 'OPEN';
    const stCls = isDraft ? '' : p.state === 'OPEN' ? 'ok' : p.state === 'MERGED' ? 'merged' : 'danger';
    title = `<span class="chip ${stCls}">${esc(isDraft ? 'draft' : String(p.state || '').toLowerCase())}</span>`;
    const nF = (S.files || []).length;
    const nc = p.commits ?? nCommits;
    const item = (h, drop, cls) => `<span class="mi${cls ? ' ' + cls : ''}"${drop ? ` data-d="${drop}"` : ''}>${SEP}${h}</span>`;
    meta = `<span>${esc(p.author)}</span>` +
      item(`<span class="br mono" title="${esc(p.base)} \u2190 ${esc(p.head)}">${esc(p.base)} ${ic('arrow-left')} ${esc(p.head)}</span>`, 0) +
      (nF || p.additions || p.deletions ? item(`<span class="stat"><span class="add">+${fmtN(p.additions || 0)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>`, 2) : '') +
      item(`<span>${nF} file${nF === 1 ? '' : 's'}</span>`, 2) +
      item(`<span>${esc(nc)} commit${nc === 1 ? '' : 's'}</span>`, 1) +
      (nF ? item(`<span class="keep${ui.reviewed.size ? ' vwd' : ''}" title="Files you marked reviewed (press v, or the Reviewed button). Merely opening a file does not count.">${ui.reviewed.size}/${nF} reviewed</span>`, 0, 'keep') : '') + accelChips();
  } else if (S.stage !== 'idle') meta = '<span>Fetching pull request…</span>';
  else meta = '<span>Pick a pull request to visualize</span>';
  const pct = prog.total ? Math.round((100 * prog.done) / prog.total) : 0;
  let right = '';
  if (running) right += `<div class="progmsg"><span class="spinner"></span><b title="${esc(prog.message || '')}">${esc(prog.message || S.stage)}</b></div>`;
  else if (S.stats && S.stage === 'ready') right += `<div class="stats" title="AI usage for this PR">${plural(num(S.stats.ai_calls), 'AI call')} · $${num(S.stats.cost_usd).toFixed(2)} · ${(num(S.stats.elapsed_ms) / 1000).toFixed(0)}s</div>`;
  if (connErr) right += `<span class="chip danger" title="${esc(connErr)}">server unreachable</span>`;
  right += `<button class="btn ${showTimeline ? 'on' : ''}" data-act="toggleTimeline" title="Commit timeline">Commits${nCommits ? ` <span class="chip ${newN ? 'warn' : ''}">${nCommits}</span>` : ''}</button>`;
  right += `<button class="btn" data-act="openInbox" title="PR inbox and this session's PRs">Inbox</button>`;
  if (p) right += `<a class="btn ghost icon" href="${esc(safeUrl(p.url))}" target="_blank" rel="noopener noreferrer" title="Open on ${esc(p.provider === 'bitbucket' ? 'Bitbucket' : 'GitHub')}" aria-label="Open on ${esc(p.provider === 'bitbucket' ? 'Bitbucket' : 'GitHub')}">${ic('external')}</a>`;
  right += `<button class="btn ghost icon" data-act="help" title="Keyboard shortcuts (h)" aria-label="Keyboard shortcuts">${ic('keyboard')}</button>`;
  right += `<button class="btn ghost icon" data-act="theme" title="Theme: ${esc(theme || 'auto')} (click to change)" aria-label="Theme: ${esc(theme || 'auto')} (click to change)">${ic(theme === 'light' ? 'sun' : theme === 'dark' ? 'moon' : 'monitor')}</button>`;
  el.innerHTML = `<div class="brand"><span class="logo">v<span>pr</span></span></div>
    <div class="titleline"><h1>${p ? esc(p.title) : 'Visualize PR'}</h1>${p ? `<span class="num">#${esc(p.number)}</span>` : ''}${title}</div>
    <div class="right">${right}</div>
    <div class="meta">${meta}</div>
    <div class="prog ${running && !prog.total ? 'indet' : ''}">${running ? `<i style="width:${pct}%"></i>` : ''}</div>`;
  fitMeta();
}
// the meta line degrades gracefully: when it does not fit, drop the lowest-priority items first (1 commits, 2 stats, 3 secondary chips)
export function fitMeta() {
  const m = document.querySelector('#header .meta');
  if (!m) return;
  const els = [...m.querySelectorAll('[data-d]')];
  els.forEach((e) => { e.hidden = false; });
  m.classList.remove('cmp');
  const over = () => m.scrollWidth > m.clientWidth + 1;
  if (!over()) return;
  m.classList.add('cmp'); // the review chip goes compact before anything is hidden
  // then drop one level at a time: 1 commits, 2 stats, 3 since-review, 4 mismatches, 5 notes (last)
  for (let r = 1; r <= 5 && over(); r++) els.filter((e) => +e.dataset.d === r).forEach((e) => { e.hidden = true; });
}

export function accelChips() {
  if (S.stage !== 'ready') return '';
  const m = model();
  let h = '';
  h += reviewChip();
  if (m.unmatched) {
    const dn = m.dcN, bad = dn.not_found + dn.partial; // amber only when a claim in the description is not (fully) backed by the change
    const lbl = bad ? [dn.not_found ? `${dn.not_found} claim${dn.not_found > 1 ? 's' : ''} not found` : '', dn.partial ? `${dn.partial} partial` : ''].filter(Boolean).join(' \u00b7 ') : `${dn.unmentioned} unmentioned`;
    h += `<button class="chip ${bad ? 'warn ' : ''}cbtn keep" data-d="4" data-act="descCheck" title="Where the PR description and the actual change do not line up: ${esc(m.unmatchedText)}. Click for details.">${lbl}</button>`;
  }
  if (m.sinceFiles) h += `<button class="chip accent cbtn keep wide ${ui.sinceMode ? 'on' : ''}" data-d="3" data-act="toggleSince" title="Toggle: only files changed since your last review (d)">Since review &middot; ${m.sinceFiles.size} file${m.sinceFiles.size === 1 ? '' : 's'}</button>`;
  const nn = notesNow().length;
  if (nn) h += `<button class="chip cbtn keep ${ui.pop === 'notes' ? 'on' : ''}" data-d="5" data-act="notesPop" title="Your private notes (m)">${nn} note${nn > 1 ? 's' : ''}</button>`;
  if (m.files.length && !m.provisional) {
    const left = m.files.reduce((a, f) => a + (ui.reviewed.has(f.path) ? 0 : estMin(f)), 0);
    if (left > 0 || ui.reviewed.size) h += `<span class="keep" title="Rough estimate for the files you have not marked reviewed: non-noise lines x file kind x risk, about 40 lines per minute">${left > 0 ? fmtMin(left) + ' left' : 'nothing left'}</span>`;
  }
  return h;
}

export function renderPop() {
  const el = $('pop');
  el.hidden = !ui.pop;
  if (!ui.pop) { el._k = ''; return; }
  el.setAttribute('role', 'dialog'); el.setAttribute('aria-label', ui.pop === 'notes' ? 'Private notes' : 'Keyboard shortcuts'); el.tabIndex = -1;
  if (ui.pop === 'notes') {
    const l = notesNow();
    el.innerHTML = `<div class="ph"><b>Private notes</b><span class="chip warn">never posted</span><span class="grow"></span><button class="btn sm primary" data-act="copyNotes" ${l.length ? '' : 'disabled'}>Copy all as markdown</button></div>` +
      (l.length ? `<div class="pl">${sortedNotes().map((n) => `<div class="pnote" data-nid="${n.id}"><div class="pt"><button class="lnk" data-act="openDiffLine" data-path="${esc(n.path)}" data-line="${esc(n.line || '')}" data-side="${esc(n.side || '')}">${esc(n.path)}${n.line ? ':L' + esc(n.line) + (n.side === 'o' ? ' (old)' : '') : ''}</button><button class="btn sm ghost" data-act="delNote" data-id="${n.id}" title="Delete note" aria-label="Delete note">${ic('x')}</button></div>${n.quote ? `<code class="q">${esc(n.quote.trim().slice(0, 160))}</code>` : ''}<div class="md">${md(n.text)}</div></div>`).join('')}</div>` : '<div class="empty">No notes yet. Click a line number in the diff, or press c, to add one.</div>');
    if (ui.noteFocus != null) { // "Open note" from a finding card: scroll to that note and flash it once
      const nid = ui.noteFocus; ui.noteFocus = null;
      const t = el.querySelector(`.pnote[data-nid="${nid}"]`);
      if (t) { t.classList.add('flash'); setTimeout(() => { t.scrollIntoView({ block: 'nearest' }); }, 0); setTimeout(() => t.classList.remove('flash'), 1800); }
    }
  } else {
    const row = (k, t) => `<div class="hk"><span class="kbd">${k}</span><span>${t}</span></div>`;
    el.innerHTML = `<div class="ph"><b>Keyboard shortcuts</b><span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>
      <div class="hkgrid"><div><h4>Map</h4>${row('j / k', 'next / previous file')}${row('Enter', 'open diff / dive into group')}${row('f', 'fit to screen')}${row('r', 'show / hide relationship edges')}${row('/', 'search files')}${row('v', 'mark file reviewed')}${row('Shift+V', 'mark all identical files reviewed')}${row('d', 'only files changed since your review')}${row('[ / ]', 'previous / next commit')}${row('?', 'ask a question about the selection')}${row('m', 'private notes (copy all as markdown)')}${row('h', 'this help')}${row('Esc', 'back / close')}</div>
      <div><h4>Diff view</h4>${row('j / k', 'next / previous file')}${row('Left / Right', 'previous / next file')}${row('e', 'explain the hovered hunk')}${row('n / N', 'next / previous finding, open thread or note')}${row('c', 'add a private note (hovered line, else first changed line of the hunk)')}${row('line no.', 'click a line number to add a private note')}${row('m', 'private notes (copy all as markdown)')}${row('v', 'toggle reviewed')}${row('Shift+V', 'mark identical files reviewed')}${row('[ / ]', 'previous / next commit')}${row('?', 'ask about this file')}${row('Esc', 'back to map')}</div></div>`;
  }
}

export function renderBanner() {
  const el = $('banner');
  const w = S.watch, nw = (w && w.new_commits) || [];
  const watchVisible = nw.length && ui.watchDismissed !== w.latest_head_sha;
  const key = [S.stage, S.error, ui.errDismissed, watchVisible, nw.length, w && w.latest_head_sha, pendingOpen, pendingWhy, devNotice, foreign && foreign.url, pin].join('|');
  if (el._k === key) return;
  el._k = key;
  let h = '';
  if (devNotice) h += `<div class="banner warn"><div class="grow"><b>Mock mode unavailable</b><small style="color:var(--text)">${esc(devNotice)}</small></div><button class="btn ghost" data-act="dismissDev">Dismiss</button></div>`;
  if (foreign) h += `<div class="banner watch"><div class="grow">Another window opened ${esc(prLabel(foreign.url))}<small>This window shows ${esc(pin ? prLabel(pin) : 'another PR')}. Switch to follow the other one, or stay here.</small></div><button class="btn primary" data-act="foreignSwitch">Switch</button><button class="btn" data-act="foreignStay">Stay</button></div>`;
  if (pendingOpen) h += `<div class="banner watch"><div class="grow">Open ${esc(prLabel(pendingOpen))} and analyse it?<small>${pendingWhy === 'restart' ? 'vpr was restarted.' : 'Requested by the page address.'} This starts AI calls on your account, so vpr asks first.</small></div><button class="btn primary" data-act="confirmOpen">Analyse</button><button class="btn ghost" data-act="dismissOpen">Dismiss</button></div>`;
  if (S.stage === 'error') h += `<div class="banner error"><div class="grow"><b>Something went wrong</b><small style="color:var(--text);white-space:pre-wrap">${esc(S.error || 'Unknown error')}</small></div>${S.pr ? `<button class="btn" data-act="reanalyze">Retry</button>` : ''}<button class="btn" data-act="openInbox">Open another PR</button></div>`;
  if (S.stage !== 'error' && S.error && ui.errDismissed !== S.error) h += `<div class="banner warn"><div class="grow"><b>Warning</b><small style="color:var(--text);white-space:pre-wrap">${esc(S.error)}</small></div><button class="btn ghost" data-act="dismissErr">Dismiss</button></div>`;
  if (watchVisible) h += `<div class="banner watch"><div class="grow">${nw.length} new commit${nw.length > 1 ? 's' : ''} pushed to this PR<small>${esc(nw.map((c) => c.short_sha + ' ' + (c.message || '').split('\n')[0]).join(' · '))}</small></div><button class="btn" data-act="showNew">View</button><button class="btn primary" data-act="reanalyze">Re-analyze</button><button class="btn ghost" data-act="dismissWatch">Dismiss</button></div>`;
  el.innerHTML = h;
}

export let notifiedSha = null, askedPerm = false;
export function maybeNotify() {
  const w = S && S.watch, nw = (w && w.new_commits) || [];
  const base = S && S.pr ? `#${S.pr.number} ${S.pr.title}` : '';
  document.title = nw.length ? `(${nw.length}) vpr — ${base}` : S && S.pr ? `vpr — ${base}` : 'vpr';
  if (nw.length && w.latest_head_sha !== notifiedSha) {
    notifiedSha = w.latest_head_sha;
    try {
      if ('Notification' in window && Notification.permission === 'granted') {
        const n = new Notification(`${nw.length} new commit${nw.length > 1 ? 's' : ''} on PR #${S.pr ? S.pr.number : ''}`, { body: nw.map((c) => (c.message || '').split('\n')[0]).join('\n') });
        n.onclick = () => { window.focus(); n.close(); };
      }
    } catch (e) { /* ignore */ }
  }
}
export function askPermission() {
  if (askedPerm) return; askedPerm = true;
  try { if ('Notification' in window && Notification.permission === 'default') Notification.requestPermission(); } catch (e) { /* ignore */ }
}

export function renderTimelineStrip() {
  const el = $('timeline');
  el.hidden = !(showTimeline && S.pr) || !!ui.diff; // the diff header has its own commit navigation
  if (el.hidden) return;
  const key = S._sig + '|' + uiv;
  if (el._k === key) return;
  el._k = key;
  const l = allCommits();
  const sc = el.scrollLeft;
  const compact = l.length > 24;
  const selC = l.find((c) => c.sha === ui.commit);
  const item = (c, i) => compact
    ? `<div class="tl-dot ${c.sha === ui.commit ? 'sel' : ''} ${c._new ? 'new' : ''}" ${RB} data-act="selCommit" data-sha="${esc(c.sha)}" title="${esc(c.short_sha + ' · ' + c.author + ' · ' + (c.message || '').split('\n')[0])}">${c._new ? '+' : i + 1}</div>`
    : `<div class="tl-item ${c.sha === ui.commit ? 'sel' : ''} ${c._new ? 'new' : ''}" ${RB} data-act="selCommit" data-sha="${esc(c.sha)}" title="${esc(c.message)}">
      <span class="n">${c._new ? 'new' : i + 1}</span>
      <div class="m">${esc((c.message || '').split('\n')[0])}</div>
      <div class="s"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${ago(c.date)}</span>${c._new ? '<span style="color:var(--warn)">not analyzed</span>' : ''}</div></div>`;
  el.classList.toggle('compact', compact);
  el.innerHTML = `<button class="btn tl-all ${!ui.commit ? 'on' : ''}" data-act="allChanges">All changes</button>` +
    (compact ? `<div class="tl-cur">${selC ? `<b>${l.indexOf(selC) + 1}/${l.length}</b> <code>${esc(selC.short_sha)}</code> ${esc((selC.message || '').split('\n')[0])}<small>${esc(selC.author)} · ${ago(selC.date)}</small>` : `<span class="empty">${plural(l.length, 'commit')} — pick one to highlight the files it touched</span>`}</div><div class="tl-dots">` : '') +
    (l.length ? l.map(item).join('') : '<span class="empty">No commit information.</span>') +
    (compact ? '</div>' : '') +
    `<span class="empty" style="align-self:center;flex:none"><span class="kbd">[</span> <span class="kbd">]</span> step</span>`;
  el.scrollLeft = sc;
  const sd = el.querySelector('.tl-dots .sel'); if (sd) sd.scrollIntoView({ inline: 'nearest', block: 'nearest' });
}

/* ------------------------------------------------------------------ toolbar / legend / crumbs */
export function buildToolbar() {
  $('toolbar').innerHTML = `<div class="search"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="7" cy="7" r="5"/><path d="M11 11l4 4"/></svg><input id="search" type="search" aria-label="Search files" placeholder="Search files…  ( / )" autocomplete="off" spellcheck="false"><span class="cnt" id="scnt"></span></div>
    <div class="tb"><button class="btn" data-act="fit" title="Fit to screen (f)">Fit</button></div>
    <div class="tb"><button class="btn" id="b-rel" data-act="toggleRel" title="Show/hide relationship edges (r)">Relations</button></div>
    <div class="tb"><button class="btn" id="b-risk" data-act="colorRisk">Risk</button><button class="btn" id="b-kind" data-act="colorKind">Kind</button></div>
    <div class="tb"><button class="btn" id="b-col" data-act="collapseAll">Collapse all</button><button class="btn" id="b-exp" data-act="expandAll">Expand all</button></div>`;
  $('search').addEventListener('input', (e) => { ui.search = e.target.value; ui.searchIdx = 0; bumpUiv(); applyHighlight(); updateToolbar(); });
  $('search').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      const ss = searchSet(model()); if (!ss || !ss.size) return;
      const l = [...ss]; const p = l[ui.searchIdx % l.length]; ui.searchIdx++;
      const g = model().fileGroup.get(p); if (g && isCollapsed(model(), g.id) && !ui.focus) { ui.override.set(g.id, false); updateGraph(); }
      setTimeout(() => centerOn('f:' + p, 1), 60);
      e.preventDefault();
    } else if (e.key === 'Escape') { e.target.value = ''; ui.search = ''; e.target.blur(); applyHighlight(); updateToolbar(); e.stopPropagation(); }
  });
}
export function updateToolbar() {
  const m = S && S.files ? model() : null;
  $('b-rel').classList.toggle('on', showRel);
  $('b-risk').classList.toggle('on', colorBy === 'risk');
  $('b-kind').classList.toggle('on', colorBy === 'kind');
  const many = m && m.groups.length > 1 && !ui.focus;
  ['b-col', 'b-exp'].forEach((id) => { $(id).parentElement.hidden = !many; });
  const ss = m && ui.search.trim() ? searchSet(m) : null;
  $('scnt').textContent = ss ? ss.size + ' match' + (ss.size === 1 ? '' : 'es') : '';
}
export function renderLegend() {
  const el = $('legend');
  const m = model();
  const open = legendOpen === null ? window.innerWidth > 1440 : legendOpen;
  const key = [S._sig, colorBy, showRel, theme, !!ui.focus, m.groups.length, open, ui.dismissed.size].join('|');
  if (el._k === key) return;
  el._k = key;
  if (!m.groups.length) { el.hidden = true; return; }
  el.hidden = false;
  el.classList.toggle('mini', !open);
  if (!open) { el.innerHTML = '<button class="btn sm ghost lgpill" data-act="legendToggle" aria-expanded="false" title="Show the map legend">Legend</button>'; return; }
  const kinds = KINDS.filter((k) => m.files.some((f) => fKind(f) === k));
  const relk = REL_KINDS.filter((k) => m.rels.some((r) => r.kind === k));
  const shape = (k, col) => {
    const c = col || 'var(--text-dim)';
    const inner = { code: `<circle cx="6" cy="6" r="5"/>`, test: `<path d="M6 .8L11.2 6 6 11.2.8 6z"/>`, docs: `<rect x="1" y="1" width="10" height="10" rx="2"/>`, config: `<path d="M3.2 1h5.6L11.5 6 8.8 11H3.2L.5 6z"/>`, asset: `<path d="M6 1l5.2 9.5H.8z"/>`, generated: `<path d="M3.6 1h4.8L11 3.6v4.8L8.4 11H3.6L1 8.4V3.6z"/>`, other: `<rect x="0.5" y="2.5" width="11" height="7" rx="3.5"/>` }[k] || '<circle cx="6" cy="6" r="5"/>';
    return `<svg width="11" height="11" viewBox="0 0 12 12" fill="${c}">${inner}</svg>`;
  };
  const riskRow = colorBy === 'risk' ? `<div class="row">${['high', 'medium', 'low'].map((r) => `<span class="it"><span class="dot ${r}"></span>${r}</span>`).join('')}<span class="it"><span class="dot"></span>${S.stage === 'ready' ? 'unanalyzed' : 'pending'}</span><span class="hint">· size = lines</span></div>` : '';
  const shapeRow = `<div class="row">${kinds.map((k) => `<span class="it">${shape(k, colorBy === 'kind' ? `var(--kind-${k})` : '')}${k}</span>`).join('')}${colorBy === 'kind' ? '<span class="hint">· size = lines</span>' : ''}</div>`;
  const relRow = showRel ? `<div class="row">${ui.focus ? relk.map((k) => `<span class="it"><span class="ln ${k === 'related' ? 'dot3' : ''}" style="color:var(--rel-${k})"></span>${k}</span>`).join('') : '<span class="it"><span class="ln solid"></span>group link (width = count)</span><span class="hint">select a file for its links</span>'}</div>` : '';
  const hasBadge = (pre) => m.files.some((f) => (pre === 't' ? unresolved(m, f.path) : 0));
  const extra = [m.findings.size ? '<span class="it"><b class="lb sev-major">2</b>AI findings (color = worst severity)</span>' : '', hasBadge('t') ? '<span class="it"><b class="lb" style="--c:var(--accent-strong)">2</b>unresolved threads</span>' : ''].filter(Boolean);
  el.innerHTML = `<button class="lgx btn sm ghost" data-act="legendToggle" aria-expanded="true" title="Hide the legend">Hide legend ${ic('x')}</button>` + riskRow + shapeRow + relRow + (extra.length ? `<div class="row">${extra.join('')}</div>` : '') +
    `<div class="row hint">dbl-click: ${ui.focus ? 'open diff' : 'open / dive in'} · v: reviewed · pie = risk mix · h: shortcuts</div>`;
}
export function renderCrumbs() {
  const el = $('crumbs');
  const m = model();
  const g = ui.focus ? m.groupById.get(ui.focus) : null;
  el.hidden = !g;
  if (!g) { el._k = ''; return; }
  const k = g.id + g.title + g.n;
  if (el._k === k) return; el._k = k;
  el.innerHTML = `<button class="btn sm ghost" data-act="exitFocus" title="Back to the full map (Esc)">${ic('arrow-left')} PR #${esc(S.pr ? S.pr.number : '')}</button>${ic('chevron-right', 'sep')}<span class="cur">${g.n}. ${esc(g.title)}</span>`;
}

/* ------------------------------------------------------------------ main refresh */
export let hoverHunk = null;
export function refresh() {
  if (!S) return;
  initCy();
  renderHeader();
  renderBanner();
  renderTimelineStrip();
  const hasGraph = (S.files || []).length > 0;
  updateToolbar();
  renderCrumbs();
  renderLegend();
  const key = S._sig + '|' + uiv + '|' + colorBy + showRel + theme;
  const gEl = $('cy');
  if (gEl._k !== key) {
    gEl._k = key;
    updateGraph();
  }
  renderPanel();
  renderDiff();
  renderInbox();
  renderPop();
  renderAsk();
  syncModal();
  const es = $('emptystate');
  es.hidden = !(S.stage === 'ready' && S.pr && !hasGraph);
  $('stage').classList.toggle('nograph', !hasGraph);
  $('app').classList.toggle('idle', S.stage === 'idle');
  $('app').classList.toggle('indiff', !!ui.diff);
  document.body.classList.toggle('drawer-open', !!ui.drawer);
  const fk = window.innerWidth + '|' + !!ui.diff + '|' + ui.pop + '|' + ($('header')._k || '');
  if (fk !== fitKey) { fitKey = fk; fitMeta(); } // layout changed without a header re-render (diff <-> map, resize)
}
export let fitKey = '';
// while the inbox drawer or a popover is open the page behind is inert (no Tab/click into it); focus moves in and is restored on close
export let modalNow = null, modalOpener = null;
export function syncModal() {
  const want = ui.drawer ? 'drawer' : ui.pop ? 'pop' : null;
  if (want === modalNow) return;
  const bg = ['header', 'banner', 'timeline', 'main'].map($);
  if (want && !modalNow) { const a = document.activeElement; modalOpener = a && a.dataset && a.dataset.act ? '[data-act="' + a.dataset.act + '"]' : null; }
  modalNow = want;
  bg.forEach((x) => { if (x) x.inert = !!want; });
  if (want === 'pop') setTimeout(() => { const p = $('pop'); if (p && !p.hidden) p.focus(); }, 40);
  if (want === 'drawer') setTimeout(() => { const i = document.querySelector('#drawer [data-form="open"] input'); if (i) { ui.focusedInbox = true; i.focus(); } }, 0);
  if (!want) { const sel = modalOpener; modalOpener = null; setTimeout(() => { const el = sel && document.querySelector(sel); if (el) el.focus(); }, 0); }
}

export function applyTheme() {
  if (theme) document.documentElement.setAttribute('data-theme', theme); else document.documentElement.removeAttribute('data-theme');
  if (cy) { cy.style(buildStyle()); }
  bumpUiv();
  if (S) refresh();
}
export const setHoverHunk = (v) => { hoverHunk = v; return v; };
