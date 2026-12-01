/* Header, banner, timeline strip, toolbar, legend, crumbs, refresh(). */
import { devNotice, foreign, pendingOpen, pendingWhy, pin, prLabel } from './api.js';
import { renderDiff } from './diff.js';
import { $, announce, md } from './dom.js';
import { captureFocus, restoreFocus } from './focus.js';
import { ciChip, editBtn, ciPopHtml, editorName, editorReady, issueChip, stackChip, stackPopHtml, statsBodyHtml } from './extras.js';
import { renderInbox } from './inbox.js';
import { renderList } from './list.js';
import { draftChip, draftSectionHtml, noteDraftActs, noteErrHtml, remoteTip } from './draft.js';
import { hasMyProgress, progressStale, resetRowHtml, saveProgress, staleNotes } from './persist.js';
import { applyHighlight, buildStyle, centerOn, cy, fit, initCy, updateGraph } from './map.js';
import { allChanges, exitFocus, toggleSince } from './nav.js';
import { renderAsk, sortedNotes } from './notes.js';
import { renderPanel } from './panels.js';
import { pipeChip, pipePopHtml, pipeState, pipeTick } from './pipeline.js';
import { estText, reviewChip } from './review.js';
import { settingsPopHtml, renderUpdate } from './update.js';
import { S, allCommits, bumpUiv, colorBy, connErr, easyOn, estMin, fKind, fRisk, inbox, isBb, isCollapsed, legendOpen, model, notesNow, searchSet, showRel, showTimeline, theme, ui, uiv, unresolved, viewMode } from './state.js';
import { KINDS, RB, REL_KINDS, SEV, ago, chipHtml, esc, fmtMin, fmtN, ic, noteLineUrl, num, safeUrl, plural } from './util.js';

export function renderHeader() {
  const el = $('header');
  const p = S.pr;
  const prog = S.progress || {};
  const running = ['fetching', 'categorizing', 'relating'].includes(S.stage);
  const key = [S._sig, JSON.stringify(prog), S.stage, JSON.stringify(S.stats), uiv, theme, showTimeline, !!connErr, notesNow().length, [...ui.pending.keys()].join(','), ui.pop, (pipeState() || {}).key].join('|');
  if (el._k === key) return;
  el._k = key;
  const nCommits = allCommits().length;
  const newN = ((S.watch && S.watch.new_commits) || []).length;
  let meta = '', title = '';
  const SEP = '<span class="sep">\u00b7</span>';
  if (p) {
    const isDraft = p.draft && p.state === 'OPEN';
    const tone = isDraft ? '' : p.state === 'OPEN' ? 'ok' : p.state === 'MERGED' ? 'merged' : 'danger';
    title = chipHtml(esc(isDraft ? 'draft' : String(p.state || '').toLowerCase()), { variant: 'status', tone, cls: 'state' });
    const nF = (S.files || []).length;
    const nc = p.commits ?? nCommits;
    // data-d = drop priority when the line does not fit (lowest first). CI status (d 3, failing d 5), stack (d 2), issue check (d 4).
    const item = (h, drop, cls) => `<span class="mi${cls ? ' ' + cls : ''}"${drop ? ` data-d="${drop}"` : ''}>${SEP}${h}</span>`;
    meta = `<span>${esc(p.author)}</span>` +
      item(`<span class="br mono" title="${esc(p.base)} \u2190 ${esc(p.head)}">${esc(p.base)} ${ic('arrow-left')} ${esc(p.head)}</span>`, 0) +
      (nF || p.additions || p.deletions ? item(`<span class="stat"><span class="add">+${fmtN(p.additions || 0)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>`, 2) : '') +
      item(`<span>${nF} file${nF === 1 ? '' : 's'}</span>`, 2) +
      item(`<span>${esc(nc)} commit${nc === 1 ? '' : 's'}</span>`, 1) +
      (nF ? item(`<span class="keep${ui.reviewed.size ? ' vwd' : ''}" title="Files you marked reviewed (press v, or the Reviewed button). Merely opening a file does not count.">${ui.reviewed.size}/${nF} reviewed</span>`, 0, 'keep') : '') + accelChips();
  } else if (S.stage !== 'idle') meta = '<span>Fetching pull request\u2026</span>';
  else meta = '<span>Pick a pull request to visualize</span>';
  const pct = prog.total ? Math.round((100 * prog.done) / prog.total) : 0;
  let right = '';
  if (running) right += `<button class="progmsg" data-act="pipePop" aria-pressed="${ui.pop === 'pipeline'}" title="${esc((prog.message || S.stage) + ' (click for the pipeline steps, p)')}" aria-label="${esc((prog.message || S.stage) + '. Opens the pipeline steps')}"><span class="spinner"></span><b>${esc(prog.message || S.stage)}</b></button>`;
  else right += pipeChip();
  // "N AI calls · $ · time" lives behind this small chip (a popover), always reachable
  if (p && S.stats && S.stage === 'ready') right += chipHtml(`${ic('chart')}<span class="lbl">Stats</span>`, { act: 'statsPop', on: ui.pop === 'stats', cls: 'statschip', title: `PR stats and AI usage: ${plural(num(S.stats.ai_calls), 'call')}, $${num(S.stats.cost_usd).toFixed(2)}, ${(num(S.stats.elapsed_ms) / 1000).toFixed(0)}s (click for details)`, attrs: `aria-pressed="${ui.pop === 'stats'}" aria-label="PR stats and AI usage"` });
  if (connErr) right += chipHtml('server unreachable', { variant: 'status', tone: 'danger', title: connErr });
  right += `<button class="btn ${showTimeline ? 'on' : ''}" data-act="toggleTimeline" aria-pressed="${showTimeline}" aria-label="Commit timeline" title="Commit timeline">${ic('history')}<span class="lbl">Commits</span>${nCommits ? chipHtml(String(nCommits), { variant: newN ? 'status' : 'neutral', tone: newN ? 'warn' : '' }) : ''}</button>`;
  right += `<button class="btn" data-act="openInbox" aria-label="PR inbox" title="PR inbox and this session's PRs">${ic('inbox')}<span class="lbl">Inbox</span></button>`;
  if (p) right += `<a class="btn ghost icon" href="${esc(safeUrl(p.url))}" target="_blank" rel="noopener noreferrer" title="Open on ${esc(p.provider === 'bitbucket' ? 'Bitbucket' : 'GitHub')}" aria-label="Open on ${esc(p.provider === 'bitbucket' ? 'Bitbucket' : 'GitHub')}">${ic('external')}</a>`;
  right += `<button class="btn ghost icon" data-act="help" aria-pressed="${ui.pop === 'help'}" title="Keyboard shortcuts (?)" aria-label="Keyboard shortcuts">${ic('keyboard')}</button>`;
  right += `<button class="btn ghost icon" data-act="settingsPop" aria-pressed="${ui.pop === 'settings'}" title="Settings" aria-label="Settings">${ic('gear')}</button>`;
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
  // then drop one level at a time: 1 commits + AI stats, 2 counts, 3 since-review + CI (not failing), 4 mismatches + issue check, 5 notes + failing CI, 6 the review chip (last)
  for (let r = 1; r <= 6 && over(); r++) els.filter((e) => +e.dataset.d === r).forEach((e) => { e.hidden = true; });
}

export function accelChips() {
  if (S.stage !== 'ready') return '';
  const m = model();
  let h = '';
  h += reviewChip();
  h += ciChip() + stackChip();
  if (m.unmatched) {
    const dn = m.dcN, bad = dn.not_found + dn.partial; // amber only when a claim in the description is not (fully) backed by the change
    const lbl = bad ? [dn.not_found ? `${dn.not_found} claim${dn.not_found > 1 ? 's' : ''} not found` : '', dn.partial ? `${dn.partial} partial` : ''].filter(Boolean).join(' \u00b7 ') : `${dn.unmentioned} not in description`;
    h += chipHtml(esc(lbl), { variant: bad ? 'status' : 'neutral', tone: bad ? 'warn' : '', act: 'descCheck', keep: 1, d: 4, title: `Where the PR description and the actual change do not line up: ${m.unmatchedText}. Click for details.` });
  }
  if (m.sinceFiles) h += chipHtml(`Since review &middot; ${m.sinceFiles.size} file${m.sinceFiles.size === 1 ? '' : 's'}`, { variant: 'accent', act: 'toggleSince', keep: 1, d: 3, on: ui.sinceMode, title: 'Toggle: only files changed since your last review (d)', attrs: `aria-pressed="${ui.sinceMode}"` });
  h += issueChip();
  const nn = notesNow().length;
  if (nn) h += chipHtml(`${nn} note${nn > 1 ? 's' : ''}`, { act: 'notesPop', keep: 1, d: 5, on: ui.pop === 'notes', title: 'Your notes and draft comments (m)', attrs: `aria-pressed="${ui.pop === 'notes'}"` });
  if (m.files.length && !m.provisional) {
    const left = m.files.reduce((a, f) => a + (ui.reviewed.has(f.path) ? 0 : estMin(f)), 0);
    if (left > 0 || ui.reviewed.size) h += `<span class="keep" title="Rough estimate for the files you have not marked reviewed: non-noise lines x file kind x risk, about 40 lines per minute">${left > 0 ? fmtMin(left) + ' left' : 'nothing left'}</span>`;
  }
  return h;
}

const hk = (k, t) => `<div class="hk"><span class="kbd">${k}</span><span>${t}</span></div>`;
export function notesPopHtml() {
  const l = notesNow(), bb = isBb(), stale = new Set(staleNotes().map((n) => n.id));
  const host = bb ? 'Bitbucket' : 'GitHub';
  const noteHtml = (n) => {
    const url = S.pr ? noteLineUrl(n, { prUrl: S.pr.url, bitbucket: bb }) : '';
    return `<div class="pnote" data-nid="${n.id}"><div class="pt"><button class="lnk" data-act="openDiffLine" data-path="${esc(n.path)}" data-line="${esc(n.line || '')}" data-side="${esc(n.side || '')}">${esc(n.path)}${n.line ? ':L' + esc(n.line) + (n.side === 'o' ? ' (old)' : '') : ''}</button>${editBtn(n.path, n.side === 'o' ? null : n.line, { short: true })}${stale.has(n.id) ? '<span class="chip status warn" title="Written against an older commit of this PR: the line may have moved">older commit</span>' : ''}${draftChip(n)}<span class="grow"></span>${noteDraftActs(n)}<button class="btn sm ghost" data-act="copyNote" data-id="${n.id}" title="Copy this note's text">${ic('copy')} Copy</button><button class="btn sm ghost icon" data-act="delNote" data-id="${n.id}" title="Delete note.${esc(remoteTip(n, 'deletes'))}" aria-label="Delete note">${ic('x')}</button></div>${n.quote ? `<code class="q">${esc(n.quote.trim().slice(0, 160))}</code>` : ''}<div class="md">${md(n.text)}</div>${noteErrHtml(n)}${url ? `<div class="pn-acts"><a class="lnk postlnk" href="${esc(url)}" target="_blank" rel="noopener noreferrer" data-act="postNote" data-id="${n.id}" title="Opens the PR's changed files in a new tab and copies this note, so you can paste it as your own comment">${ic('external')} Open on ${host} at this ${n.line ? 'line' : 'file'}</a><span class="chint">also copies the note</span></div>` : ''}</div>`;
  };
  return `<div class="ph"><b>Notes and draft comments</b><span class="chip status warn" title="vpr never submits or publishes anything. A draft comment is visible only to you until you submit the review on the host.">never published</span><span class="grow"></span><button class="btn sm primary" data-act="copyNotes" ${l.length ? '' : 'disabled'}>Copy all as Markdown</button></div>` +
    (progressStale() ? `<div class="stalenote" role="note">Some of this was saved at an earlier commit of the PR (or before it changed): note anchors may have moved. Check the line before you post.</div>` : '') +
    draftSectionHtml() +
    (l.length ? `<div class="pl">${sortedNotes().map(noteHtml).join('')}</div>` : '<div class="empty">No comments yet. Open a file\'s diff, then click a line number or press <span class="kbd">c</span> to comment. Comments are saved to your draft review on the host (only you can see it) or kept as private notes: you choose in the box.</div>') +
    (hasMyProgress() ? `<div class="resetline">${resetRowHtml()}</div>` : '') +
    `<div class="chint pn-store">Notes and progress are kept in this browser only (localStorage), per PR.</div>`;
}
export function renderPop() {
  const el = $('pop');
  el.hidden = !ui.pop;
  if (!ui.pop) { el._k = ''; el._kp = ''; return; }
  el.classList.toggle('wide', ui.pop === 'pipeline');
  el.setAttribute('role', 'dialog'); el.setAttribute('aria-label', { notes: 'Notes and draft comments', stats: 'PR stats and AI usage', pipeline: 'Pipeline: steps, tokens and cost', ci: 'CI checks', stack: 'Stacked pull requests', settings: 'Settings' }[ui.pop] || 'Keyboard shortcuts'); el.tabIndex = -1;
  const pk = [ui.pop, ui.pop === 'pipeline' ? S._psig : S._sig, uiv, ui.noteFocus].join('|'); // same content: keep the scroll position (a poll must not reset a long list)
  if (el._k === pk) return;
  const keepScroll = el._kp === ui.pop ? el.scrollTop : 0;
  el._k = pk; el._kp = ui.pop;
  setTimeout(() => { el.scrollTop = keepScroll; }, 0);
  if (ui.pop === 'notes') {
    el.innerHTML = notesPopHtml();
    if (ui.noteFocus != null) { // "Open note" from a finding card: scroll to that note and flash it once
      const nid = ui.noteFocus; ui.noteFocus = null;
      const t = el.querySelector(`.pnote[data-nid="${nid}"]`);
      if (t) { t.classList.add('flash'); setTimeout(() => { t.scrollIntoView({ block: 'nearest' }); }, 0); setTimeout(() => t.classList.remove('flash'), 1800); }
    }
  } else if (ui.pop === 'stats') {
    el.innerHTML = `<div class="ph"><b>PR stats</b><span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>${statsBodyHtml(model(), estText)}`;
  } else if (ui.pop === 'pipeline') {
    el.innerHTML = pipePopHtml();
    pipeTick();
  } else if (ui.pop === 'ci') {
    el.innerHTML = ciPopHtml();
  } else if (ui.pop === 'stack') {
    el.innerHTML = stackPopHtml();
  } else if (ui.pop === 'settings') {
    el.innerHTML = settingsPopHtml();
  } else {
    const row = hk;
    el.innerHTML = `<div class="ph"><b>Keyboard shortcuts</b><span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>
      <div class="hkgrid"><div><h4>Map and list</h4>${row('j / k', 'next / previous file')}${row('Enter', 'open diff / dive into group')}${row('g', 'switch Map / List')}${row('Up / Down', 'move through the List')}${row('f', 'fit the map to the screen')}${row('r', 'show / hide relationship edges')}${row('i', 'open the AI review tab')}${row('p', 'pipeline: steps, tokens and cost')}${row('/', 'search files')}${row('v', 'mark file reviewed')}${row('Shift+V', 'mark all identical files reviewed')}${row('d', 'only files changed since your review')}${row('[ / ]', 'previous / next commit')}${row('h or a', 'ask a question about the selection')}${editorReady() ? row('o', `open the selected file in ${esc(editorName())}`) : ''}${row('m', 'private notes (copy, open on the host)')}${row('?', 'this help')}${row('Esc', 'back / close')}</div>
      <div><h4>Diff view</h4>${row('j / k', 'next / previous file')}${row('Space etc.', 'Space, PgUp / PgDn, arrows, Home / End scroll the diff')}${row('Shift+J / Shift+K', 'next / previous hunk (skips collapsed noise)')}${row('n / N', 'next / previous finding, open thread or note')}${editorReady() ? row('o', `open in ${esc(editorName())} at the line c would use`) : ''}${row('e', 'explain the hovered hunk')}${row('c', 'comment on a line: hovered line, else the focused finding, else the current hunk, else the first changed line on screen. Saved to your draft review on the host by default, or as a private note')}${row('line no.', 'click a line number to comment')}${row('Alt+P', 'in the comment box: switch Draft comment / Private note')}${row('i', 'open the AI review tab')}${row('p', 'pipeline: steps, tokens and cost')}${row('m', 'notes and draft comments')}${row('v', 'toggle reviewed')}${row('Shift+V', 'mark identical files reviewed')}${row('[ / ]', 'previous / next commit')}${row('h or a', 'ask about this file')}${row('Esc', 'back to map')}</div></div>${editorReady() ? '' : '<div class="chint pn-store"><b>Open in editor</b> (o) appears when vpr runs inside a checkout of the PR\'s repository, or with <code>--repo PATH</code>, and finds an editor (<code>--editor NAME</code> or <code>VPR_EDITOR</code>).</div>'}<div class="chint pn-store">Settings and updates are under the gear icon in the header.</div>`;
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
    announce(`${nw.length} new commit${nw.length > 1 ? 's' : ''} pushed to this pull request`);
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
    <div class="tb tbview" role="group" aria-label="Stage view (g)"><button class="btn" id="b-map" data-act="viewMap" aria-pressed="true" title="Map view (g)">${ic('map')} Map</button><button class="btn" id="b-list" data-act="viewList" aria-pressed="false" title="List view: the review order as an outline (g)">${ic('list')} List</button></div>
    <div class="tb tbmap"><button class="btn" data-act="fit" title="Fit to screen (f)">Fit</button></div>
    <div class="tb tbmap"><button class="btn" id="b-rel" data-act="toggleRel" aria-pressed="true" title="Show/hide relationship edges (r)">Relations</button></div>
    <div class="tb tbmap"><button class="btn" id="b-risk" data-act="colorRisk" aria-pressed="true">Risk</button><button class="btn" id="b-kind" data-act="colorKind" aria-pressed="false">Kind</button></div>
    <div class="tb tbmap"><button class="btn" id="b-col" data-act="collapseAll">Collapse all</button><button class="btn" id="b-exp" data-act="expandAll">Expand all</button></div>`;
  $('search').addEventListener('input', (e) => { ui.search = e.target.value; ui.searchIdx = 0; bumpUiv(); applyHighlight(); updateToolbar(); if (viewMode() === 'list') renderList(true); });
  $('search').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      const ss = searchSet(model()); if (!ss || !ss.size) return;
      const l = [...ss]; const p = l[ui.searchIdx % l.length]; ui.searchIdx++;
      const g = model().fileGroup.get(p); if (g && isCollapsed(model(), g.id) && !ui.focus) { ui.override.set(g.id, false); updateGraph(); }
      if (viewMode() === 'list') { const r = document.querySelector(`#listview [data-path="${CSS.escape(p)}"]`); if (r) { r.scrollIntoView({ block: 'center' }); r.focus(); } }
      else setTimeout(() => centerOn('f:' + p, 1), 60);
      e.preventDefault();
    } else if (e.key === 'Escape') { e.target.value = ''; ui.search = ''; e.target.blur(); applyHighlight(); updateToolbar(); if (viewMode() === 'list') renderList(true); e.stopPropagation(); }
  });
}
export function updateToolbar() {
  const m = S && S.files ? model() : null;
  const list = viewMode() === 'list';
  const pr = (id, on) => { const b = $(id); b.classList.toggle('on', !!on); b.setAttribute('aria-pressed', String(!!on)); };
  pr('b-rel', showRel); pr('b-risk', colorBy === 'risk'); pr('b-kind', colorBy === 'kind'); pr('b-map', !list); pr('b-list', list);
  document.querySelectorAll('#toolbar .tbmap').forEach((x) => { x.hidden = list; });
  const many = m && m.groups.length > 1 && !ui.focus;
  ['b-col', 'b-exp'].forEach((id) => { $(id).parentElement.hidden = list || !many; });
  const ss = m && ui.search.trim() ? searchSet(m) : null;
  $('scnt').textContent = ss ? ss.size + ' match' + (ss.size === 1 ? '' : 'es') : '';
}
export function renderLegend() {
  const el = $('legend');
  const m = model();
  const open = legendOpen === null ? window.innerWidth > 1440 : legendOpen;
  const key = [S._sig, colorBy, showRel, theme, !!ui.focus, m.groups.length, open, ui.dismissed.size, viewMode()].join('|');
  if (el._k === key) return;
  el._k = key;
  if (!m.groups.length || viewMode() === 'list') { el.hidden = true; return; }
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
  const riskRow = colorBy === 'risk' ? `<div class="row">${[['high', 'high (red, !)'], ['medium', 'medium (half ring)'], ['low', 'low (hollow)']].map(([r, t]) => `<span class="it"><span class="dot ${r}"></span>${t}</span>`).join('')}<span class="it"><span class="dot"></span>${S.stage === 'ready' ? 'unanalyzed' : 'pending'}</span><span class="hint">· size = lines</span></div>` : '';
  const shapeRow = `<div class="row">${kinds.map((k) => `<span class="it">${shape(k, colorBy === 'kind' ? `var(--kind-${k})` : '')}${k}</span>`).join('')}${colorBy === 'kind' ? '<span class="hint">· size = lines</span>' : ''}</div>`;
  const relRow = showRel ? `<div class="row">${ui.focus ? relk.map((k) => `<span class="it"><span class="ln ${k === 'related' ? 'dot3' : ''}" style="color:var(--rel-${k})"></span>${k}</span>`).join('') : '<span class="it"><span class="ln solid"></span>group link (width = count)</span><span class="hint">shown when you hover or select a group; select a file for its links</span>'}</div>` : '';
  const hasBadge = (pre) => m.files.some((f) => (pre === 't' ? unresolved(m, f.path) : 0));
  const extra = [m.findings.size ? `<span class="it">AI findings (shape = worst severity):</span>${SEV.map((s) => `<span class="it"><b class="lb sev-${s}">${s}</b></span>`).join('')}` : '', hasBadge('t') ? '<span class="it"><b class="lb thr">2</b>unresolved threads</span>' : ''].filter(Boolean);
  el.innerHTML = `<button class="lgx btn sm ghost" data-act="legendToggle" aria-expanded="true" title="Hide the legend">Hide legend ${ic('x')}</button>` + riskRow + shapeRow + relRow + (extra.length ? `<div class="row">${extra.join('')}</div>` : '') +
    `<div class="row hint">dbl-click: ${ui.focus ? 'open diff' : 'open / dive in'} · v: reviewed · pie = risk mix · g: list · ?: shortcuts</div>`;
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
  const fd = captureFocus(); // keyboard focus survives the re-renders below
  initCy();
  renderHeader();
  renderBanner();
  renderUpdate();
  document.documentElement.classList.toggle('easy-read', easyOn());
  renderTimelineStrip();
  const hasGraph = (S.files || []).length > 0;
  const list = viewMode() === 'list';
  updateToolbar();
  renderCrumbs();
  renderLegend();
  $('cy').hidden = list;
  $('stage').classList.toggle('listmode', list);
  const key = S._sig + '|' + uiv + '|' + colorBy + showRel + theme;
  const gEl = $('cy');
  if (!list && gEl._k !== key) {
    gEl._k = key;
    updateGraph();
  }
  renderList();
  mapLabel();
  renderPanel();
  renderDiff();
  renderInbox();
  renderPop();
  renderAsk();
  syncModal(fd);
  const es = $('emptystate');
  es.hidden = !(S.stage === 'ready' && S.pr && !hasGraph);
  $('stage').classList.toggle('nograph', !hasGraph);
  $('app').classList.toggle('idle', S.stage === 'idle');
  $('app').classList.toggle('indiff', !!ui.diff);
  document.body.classList.toggle('drawer-open', !!ui.drawer);
  const fk = window.innerWidth + '|' + !!ui.diff + '|' + ui.pop + '|' + ($('header')._k || '');
  if (fk !== fitKey) { fitKey = fk; fitMeta(); } // layout changed without a header re-render (diff <-> map, resize)
  restoreFocus(fd);
  saveProgress();
}
// the map container is an image for assistive tech: a one-line summary instead of the canvas
export function mapLabel() {
  const el = $('cy'), m = model();
  const hi = m.files.filter((f) => fRisk(f) === 'high').length;
  const t = m.files.length ? `Map of the pull request: ${plural(m.groups.length, 'group')}, ${plural(m.files.length, 'file')}${hi ? `, ${hi} high risk` : ''}. The List view and the side panel offer the same content as text.` : 'Map of the pull request (no files yet)';
  if (el.getAttribute('aria-label') !== t) el.setAttribute('aria-label', t);
}
export let fitKey = '';
// while the inbox drawer or a popover is open the page behind is inert (no Tab/click into it); focus moves in and is restored on close
export let modalNow = null, modalOpener = null;
export function syncModal(fd) {
  const want = ui.drawer ? 'drawer' : ui.pop ? 'pop' : null;
  if (want === modalNow) return;
  const bg = ['header', 'banner', 'timeline', 'main'].map($);
  if (want && !modalNow) modalOpener = fd || null; // the control that was focused when the popup opened (captured before this render)
  const wasNow = modalNow;
  modalNow = want;
  bg.forEach((x) => { if (x) x.inert = !!want; });
  if (want === 'pop') setTimeout(() => { const p = $('pop'); if (p && !p.hidden) p.focus(); }, 40);
  if (want === 'drawer') setTimeout(() => { const i = document.querySelector('#drawer [data-form="open"] input'); if (i) { ui.focusedInbox = true; i.focus(); } }, 0);
  if (!want) {
    const o = modalOpener; modalOpener = null;
    const a = document.activeElement; if (wasNow && a && a.closest && a.closest('#pop,#drawer')) a.blur();
    setTimeout(() => { restoreFocus(o); }, 0);
  }
}

export function applyTheme() {
  if (theme) document.documentElement.setAttribute('data-theme', theme); else document.documentElement.removeAttribute('data-theme');
  if (cy) { cy.style(buildStyle()); }
  bumpUiv();
  if (S) refresh();
}
export const setHoverHunk = (v) => { hoverHunk = v; return v; };
