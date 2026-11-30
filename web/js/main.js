/* Entry point: theme, boot sequence, debug handle. */
import './events.js'; // registers the delegated click / keyboard / input handlers
import { poll, probeMock, sse, sseOk, startSse } from './api.js';
import { $ } from './dom.js';
import { loadInbox } from './inbox.js';
import { cy } from './map.js';
import { diveGroup, openDiff, selectCommit, selectFile } from './nav.js';
import { MOCK, S, allCommits, bump, hooks, legendOpen, model, qs, setShowTimeline, theme, ui } from './state.js';
import { startUpdates } from './update.js';
import { applyTheme, buildToolbar, fitMeta, refresh, renderLegend } from './ui.js';

hooks.refresh = refresh; // state.js bump() -> ui.js refresh()
window.addEventListener('resize', () => { fitMeta(); if (S && legendOpen === null) { const l = $('legend'); if (l) l._k = ''; renderLegend(); } });
matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => { if (!theme) applyTheme(); });

buildToolbar();
applyTheme();
if (qs.get('timeline') === '1') setShowTimeline(true);
probeMock().then(() => {
  if (MOCK === 'watch') setShowTimeline(true);
  startSse();
  startUpdates();
  return poll();
}).then(() => {
  if (qs.get('commit') && S && S.pr) {
    const c = allCommits().find((x) => x.short_sha === qs.get('commit'));
    if (c) selectCommit(c.sha);
  }
  if (qs.get('group') && S) { const g = model().groups.find((x) => String(x.n) === qs.get('group')); if (g) diveGroup(g.id); }
  if (qs.get('diff') && S && S.pr && model().byPath.has(qs.get('diff'))) openDiff(qs.get('diff'));
  if (qs.get('file') && S && S.pr && model().byPath.has(qs.get('file'))) selectFile(qs.get('file'));
  if (qs.get('drawer')) { ui.drawer = true; bump(); loadInbox(); }
  if (qs.get('tab')) { ui.tab = qs.get('tab'); bump(); }
});
window.__vpr = { get state() { return S; }, get sse() { return { ok: sseOk, rs: sse && sse.readyState }; }, ui, selectFile, openDiff, get cy() { return cy; } };
