/* Delegated click / keyboard / input handlers. */
import { ensureCommit, foreign, openPr, pendingOpen, pin, setDevNotice, setForeign, setPendingOpen } from './api.js';
import { $, announce, copyText, toast } from './dom.js';
import { loadInbox, loadSession, renderInbox } from './inbox.js';
import { listKey, setView } from './list.js';
import { clearCache, editorReady, openEditor, opts, runIssueCheck } from './extras.js';
import { resetProgress } from './persist.js';
import { applyHighlight, cy, fit, setUserMoved } from './map.js';
import { allChanges, closeDiff, diveGroup, exitFocus, markPatternReviewed, markSeen, openCommitDiff, openDiff, selectCommit, selectFile, selectGroup, selectPr, startReview, stepCommit, stepFile, toggleReviewed, toggleSince } from './nav.js';
import { addFindingNote, closeAsk, explainHunk, findingText, notesMarkdown, openAsk, openFEdit, renderAsk, saveFEdit, saveNote, submitAsk, suggestionText } from './notes.js';
import { SIDE_TABS } from './panels.js';
import { pipe, pipeMore, pipeToggle } from './pipeline.js';
import { goReview, jumpStep, runHint, runReview, selAgents, toggleDismiss } from './review.js';
import { S, agStatus, bump, setTab, viewMode, curPath, inbox, isBb, isCollapsed, legendOpen, model, noteOf, notesNow, setColorBy, setInbox, setLegendOpen, setShowRel, setShowTimeline, setSumOpen, setTheme, showRel, showTimeline, sinceList, sumOpen, theme, ui } from './state.js';
import { applyTheme, askPermission, hoverHunk, refresh, setHoverHunk, updateToolbar } from './ui.js';
import { fmtDur, noteCopyText, noteLineUrl } from './util.js';
import { deleteDraftGo, deleteNoteAction, hasRemote, makePrivate, modePref, moveToDraft, openDraftDialog, setNoteMode, toggleNoteMode, toggleViewedSync } from './draft.js';

/* ------------------------------------------------------------------ events */
document.addEventListener('click', (e) => {
  const ln = e.target.closest && !e.target.closest('.tg') && e.target.closest('#diffview td.ln');
  if (ln && ui.diff && S && S.pr) {
    const tr = ln.parentElement;
    const side = tr.classList.contains('del') ? 'o' : 'n';
    const line = side === 'o' ? +tr.dataset.old : +tr.dataset.new;
    const quote = (tr.querySelector('td.tx') || {}).textContent || '';
    if (line) { ui.noteEdit = { path: ui.diff.path, line, side, commit: ui.diff.commit || null, quote, draft: '', mode: modePref() }; bump(); return; }
  }
  if (ui.pop && !e.target.closest('#pop') && !e.target.closest('[data-act="notesPop"],[data-act="help"],[data-act="statsPop"],[data-act="ciPop"],[data-act="stackPop"],[data-act="pipePop"],[data-act="settingsPop"]')) { ui.pop = null; bump(); }
  const t = e.target.closest('[data-act]');
  if (t && t.tagName === 'A') e.preventDefault(); // PR links open inside vpr, not as navigation
  if (!t) { if (e.target.id === 'drawer-scrim') { ui.drawer = false; bump(); } return; }
  const a = t.dataset.act, d = t.dataset;
  switch (a) {
    case 'mdLink': {
      const tgt = d.path && model().byPath.has(d.path) ? d.path : null;
      if (tgt && (!ui.diff || ui.diff.path !== tgt || ui.diff.commit)) { openDiff(tgt); ui.diff.rendered = /\.(md|mdx|markdown)$/i.test(tgt); bump(); }
      if (d.anchor && ui.diff) { ui.diff.anchor = d.anchor; bump(); } // applied by renderDiff once the (head) file has rendered
      break;
    }
    case 'selPr': selectPr(); break;
    case 'help': ui.pop = ui.pop === 'help' ? null : 'help'; bump(); break;
    case 'closePop': ui.pop = null; bump(); break;
    case 'openNote': { const c = S._cardMap.get(d.k), n = c && noteOf(c); if (n) { ui.pop = 'notes'; ui.noteFocus = n.id; bump(); } break; }
    case 'foreignSwitch': { const u = foreign && foreign.url; setForeign(null); if (u) openPr(u); break; }
    case 'foreignStay': { const u = pin; setForeign(null); if (u) openPr(u); else refresh(); break; }
    case 'settingsPop': ui.pop = ui.pop === 'settings' ? null : 'settings'; bump(); break;
    case 'notesPop': ui.pop = ui.pop === 'notes' ? null : 'notes'; bump(); break;
    case 'statsPop': ui.pop = ui.pop === 'stats' ? null : 'stats'; bump(); break;
    case 'ciPop': ui.pop = ui.pop === 'ci' ? null : 'ci'; bump(); break;
    case 'pipePop': ui.pop = ui.pop === 'pipeline' ? null : 'pipeline'; bump(); break;
    case 'pipeStep': pipeToggle(d.id); bump(); break;
    case 'pipeMore': pipeMore(d.id); bump(); break;
    case 'pipeFile': if (model().byPath.has(d.path)) { ui.pop = null; selectFile(d.path); } break;
    case 'stackPop': ui.pop = ui.pop === 'stack' ? null : 'stack'; bump(); break;
    case 'openEditor': openEditor(d.path, d.line ? +d.line : null); break;
    case 'openEditorAt': editorAtCursor(d.path); break;
    case 'issueCheck': ui.folds.add('issue'); setTab('overview'); ui.sel = { type: 'pr' }; ui.panelTop = true; if (ui.diff) ui.diff = null; bump(); setTimeout(() => { const el = document.querySelector('details[data-fold="issue"]'); if (el) el.scrollIntoView({ block: 'center' }); }, 30); break;
    case 'issueCheckRun': runIssueCheck(); break;
    case 'cacheArm': ui.clearArm = true; bump(); break;
    case 'cacheNo': ui.clearArm = false; bump(); break;
    case 'cacheGo': clearCache(); break;
    case 'viewMap': setView('map'); break;
    case 'viewList': setView('list'); break;
    case 'listFold': { if (ui.listFold.has(d.id)) ui.listFold.delete(d.id); else ui.listFold.add(d.id); bump(); e.stopPropagation(); break; }
    case 'copyNote': { const n = notesNow().find((x) => x.id === +d.id); if (n) copyText(noteCopyText(n, isBb())); break; }
    case 'postNote': { // open the PR's changed files at the note's line in a new tab and copy the note so it can be pasted as a comment
      const n = notesNow().find((x) => x.id === +d.id); if (!n || !S.pr) break;
      const url = noteLineUrl(n, { prUrl: S.pr.url, bitbucket: isBb() });
      const txt = noteCopyText(n, isBb());
      const done = () => toast(`Note copied. Paste it into the comment box on ${isBb() ? 'Bitbucket' : 'GitHub'}.`);
      if (navigator.clipboard && window.isSecureContext) navigator.clipboard.writeText(txt).then(done, () => copyText(txt)); else copyText(txt);
      if (url) window.open(url, '_blank', 'noopener,noreferrer');
      break;
    }
    case 'resetArm': ui.resetArm = true; bump(); break;
    case 'resetNo': ui.resetArm = false; bump(); break;
    case 'resetGo': resetProgress(); break;
    case 'peekThread': { // a comment-thread indicator in the diff gutter: peek at the thread on this line
      const keys = String(d.lk || '').split(',').filter(Boolean).map((k) => d.path + '|' + k);
      if (keys.some((k) => ui.peek.has(k))) keys.forEach((k) => ui.peek.delete(k)); else keys.forEach((k) => ui.peek.add(k));
      bump(); break;
    }
    case 'fileThreads': if (ui.fileThr.has(d.path)) ui.fileThr.delete(d.path); else ui.fileThr.add(d.path); bump(); break;
    case 'threadLine': { const k = d.lk; ui.peek.add(d.path + '|' + k); bump(); setTimeout(() => { const tr = document.querySelector(`#diffview tr[data-${k[0] === 'L' ? 'old' : 'new'}="${CSS.escape(k.slice(1))}"]`); if (tr) { tr.scrollIntoView({ block: 'center' }); tr.classList.add('flash'); setTimeout(() => tr.classList.remove('flash'), 2000); } }, 30); break; }
    case 'clampToggle': { if (ui.clampOpen.has(d.k)) ui.clampOpen.delete(d.k); else ui.clampOpen.add(d.k); bump(); break; }
    case 'copyNotes': copyText(notesMarkdown()); break;
    case 'delNote': deleteNoteAction(+d.id); break; // also deletes the draft comment when the note has one
    case 'draftOpen': openDraftDialog(); break;
    case 'draftDelArm': ui.draftDelArm = true; bump(); break;
    case 'draftDelNo': ui.draftDelArm = false; bump(); break;
    case 'draftDelGo': deleteDraftGo(); break;
    case 'viewedSync': toggleViewedSync(); break;
    case 'editNote': { const n = notesNow().find((x) => x.id === +d.id); if (n) { ui.noteEdit = { id: n.id, path: n.path, line: n.line, side: n.side, commit: n.commit, quote: n.quote, draft: n.text, mode: hasRemote(n) ? 'draft' : 'private' }; bump(); } break; }
    case 'noteSave': saveNote(); break;
    case 'noteCancel': ui.noteEdit = null; bump(); break;
    case 'noteMode': setNoteMode(d.mode); break;
    case 'noteFile': if (ui.diff && !ui.diff.commit) { ui.noteEdit = { path: ui.diff.path, line: null, side: 'n', commit: null, quote: '', draft: '', mode: modePref() }; bump(); } break;
    case 'moveDraft': moveToDraft(+d.id); break;
    case 'makePrivate': makePrivate(+d.id); break;
    case 'noteFinding': { const c = S._cardMap.get(d.k); if (c) addFindingNote(c); break; }
    case 'editFinding': openFEdit(d.k); break;
    case 'saveFEdit': saveFEdit(); break;
    case 'cancelFEdit': ui.fEdit = null; bump(); break;
    case 'rvFilter': ui.rvFilter = d.f; bump(); break;
    case 'runAgent': runReview([d.agent]); break;
    case 'copySug': { const c = S._cardMap.get(d.k); if (c && c.sug) copyText(suggestionText(c)); break; }
    case 'descCheck': ui.folds.add('desc'); setTab('overview'); ui.sel = { type: 'pr' }; ui.panelTop = true; bump(); setTimeout(() => { const el = document.querySelector('details[data-fold="desc"]'); if (el) el.scrollIntoView({ block: 'center' }); }, 30); break;
    case 'toggleSince': toggleSince(); break;
    case 'patToggle': ui.patOpen = !ui.patOpen; bump(); break;
    case 'markPattern': markPatternReviewed(d.path); break;
    case 'toggleThread': { const k = d.key; if (ui.openThreads.has(k)) ui.openThreads.delete(k); else ui.openThreads.add(k); bump(); break; }
    case 'expandNoise': d.key.split('\t').forEach((k) => ui.noiseOpen.add(k)); bump(); break;
    case 'collapseNoise': ui.noiseOpen.delete(d.key); bump(); break;
    case 'explainHunk': if (ui.diff) explainHunk(ui.diff.path, +d.hi); break;
    case 'askToggle': ui.ask.drawer = !ui.ask.drawer; renderAsk(); break;
    case 'askClear': ui.ask.items.length = 0; renderAsk(); break;
    case 'closeAsk': closeAsk(); break;
    case 'retryCommit': ensureCommit(d.sha, true); bump(); break;
    case 'selGroup': selectGroup(d.id); break;
    case 'selFile': if (ui.pop === 'stats' && t.closest('#pop')) ui.pop = null; selectFile(d.path); break;
    case 'selFileLine': if (model().byPath.has(d.path)) { selectFile(d.path); if (d.line) openDiff(d.path, +d.line); } break;
    case 'navFile': if (ui.diff) { ui.diff.path = d.path; if (!ui.diff.commit) markSeen(d.path); ui.diff.line = null; ui.diffLimit = 3000; if (!ui.diff.commit) ui.sel = { type: 'file', path: d.path }; ui.panelTop = true; bump(); } break;
    case 'viewDiff': openDiff(d.path); break;
    case 'startReview': startReview(); break;
    case 'toggleReviewed': toggleReviewed(d.path); break;
    case 'openDiffLine': if (t.closest('#askdrawer')) { ui.ask.drawer = false; renderAsk(); } openDiff(d.path, +d.line, d.side || null); break;
    case 'diveGroup': diveGroup(d.id); break;
    case 'exitFocus': exitFocus(); break;
    case 'closeDiff': closeDiff(); break;
    case 'stepFile': stepFile(+d.d); break;
    case 'toggleRendered': ui.diff.rendered = !ui.diff.rendered; bump(); break;
    case 'showAllDiff': ui.diffLimit = Infinity; bump(); break;
    case 'runReview': runReview(); break;
    case 'copyFinding': { const c = S._cardMap.get(d.k); if (c) copyText(findingText(c)); break; }
    case 'dismiss': toggleDismiss(d.k); break;
    case 'tab': setTab(d.tab); bump(); break;
    case 'toggleCollapse': { const m = model(); ui.override.set(d.id, !isCollapsed(m, d.id)); bump(); break; }
    case 'collapseAll': ui.collapseDefault = true; ui.override.clear(); bump(); break;
    case 'expandAll': ui.collapseDefault = false; ui.override.clear(); bump(); setTimeout(() => fit(true), 80); break;
    case 'fit': fit(true); setUserMoved(false); break;
    case 'toggleRel': setShowRel(!showRel); bump(); break;
    case 'colorRisk': setColorBy('risk'); bump(); break;
    case 'colorKind': setColorBy('kind'); bump(); break;
    case 'toggleTimeline': setShowTimeline(!showTimeline); try { localStorage.setItem('vpr-timeline', showTimeline ? '1' : '0'); } catch (er) { /* ignore */ } if (!showTimeline && ui.commit) allChanges(); else bump(); setTimeout(() => cy && cy.resize(), 30); if (showTimeline) setTimeout(() => { const t = document.querySelector('#timeline .tl-item.sel, #timeline .tl-dot.sel, #timeline .tl-all'); if (t) t.focus(); }, 0); /* the strip is next in tab order */ break;
    case 'selCommit': selectCommit(d.sha); break;
    case 'stepCommit': stepCommit(+d.d); break;
    case 'allChanges': allChanges(); break;
    case 'viewCommitDiff': openCommitDiff(d.sha || ui.commit, d.path || (ui.sel.type === 'file' ? ui.sel.path : null)); break;
    case 'showNew': { setShowTimeline(true); const nw = (S.watch && S.watch.new_commits) || []; if (nw.length) selectCommit(nw[0].sha); break; }
    case 'dismissErr': ui.errDismissed = S.error; bump(); break;
    case 'dismissWatch': ui.watchDismissed = S.watch && S.watch.latest_head_sha; bump(); break;
    case 'reanalyze': if (S.pr) openPr(S.pr.url, true); break;
    case 'reanalyzeArm': ui.reanaArm = true; bump(); break;
    case 'reanalyzeNo': ui.reanaArm = false; bump(); break;
    case 'reanalyzeGo': ui.reanaArm = false; if (S.pr) openPr(S.pr.url, true); break;
    case 'goReview': goReview(); break;
    case 'sumToggle': setSumOpen(!sumOpen); bump(); break;
    case 'legendToggle': setLegendOpen(!(legendOpen === null ? window.innerWidth > 1440 : legendOpen)); refresh(); break;
    case 'openInbox': ui.drawer = true; bump(); if (!inbox) loadInbox(); else loadSession(); break;
    case 'closeInbox': ui.drawer = false; ui.openErr = null; bump(); break;
    case 'refreshInbox': setInbox(null); loadInbox(); break;
    case 'openPr': openPr(d.url); break;
    case 'confirmOpen': { const u = pendingOpen; setPendingOpen(null); if (u) openPr(u); break; }
    case 'dismissOpen': setPendingOpen(null); refresh(); break;
    case 'dismissDev': setDevNotice(''); refresh(); break;
    case 'theme': {
      setTheme(theme === '' ? 'light' : theme === 'light' ? 'dark' : '');
      try { localStorage.setItem('vpr-theme', theme); } catch (er) { /* ignore */ }
      applyTheme(); break;
    }
    default: break;
  }
});
document.addEventListener('submit', (e) => {
  const f = e.target.closest('[data-form="open"]');
  if (!f) return;
  e.preventDefault();
  const url = f.querySelector('input').value.trim();
  if (url) openPr(url);
});
document.addEventListener('input', (e) => {
  if (e.target.matches && e.target.matches('[data-filter]')) { ui.inboxFilter = e.target.value; renderInbox(); }
});
document.addEventListener('dblclick', () => askPermission());
document.addEventListener('pointerdown', askPermission, { once: true });
export let hoverRow = null;
document.addEventListener('mouseover', (e) => { const tr = e.target.closest && e.target.closest('#diffview tr[data-hi]'); if (tr) { setHoverHunk(+tr.dataset.hi); hoverRow = tr.dataset.new || tr.dataset.old ? tr : null; } });
document.addEventListener('toggle', (e) => { const k = e.target.dataset && e.target.dataset.fold; if (k) { if (e.target.open) ui.folds.add(k); else ui.folds.delete(k); } const kc = e.target.dataset && e.target.dataset.foldc; if (kc) { if (e.target.open) ui.folds.delete(kc); else ui.folds.add(kc); } }, true);
document.addEventListener('input', (e) => { if (e.target.matches && e.target.matches('.note-ta') && ui.noteEdit) ui.noteEdit.draft = e.target.value; if (e.target.matches && e.target.matches('.fe-ta') && ui.fEdit) ui.fEdit.draft = e.target.value; });
document.addEventListener('change', (e) => { // agent checkboxes: no re-render, so keyboard focus stays on the box
  if (e.target.matches && e.target.matches('input[data-rrules]')) { opts.repoRules = e.target.checked; return; }
  const cb = e.target.matches && e.target.matches('input[data-agent]') ? e.target : null;
  if (!cb || !S) return;
  const sel = selAgents();
  if (cb.checked) sel.add(cb.dataset.agent); else sel.delete(cb.dataset.agent);
  const n = S.review_agents.filter((a) => sel.has(a.id) && a.available !== false && agStatus(a.id) !== 'running').length;
  const b = document.querySelector('#panel [data-act="runReview"]'); if (b) b.disabled = !n || S.stage !== 'ready';
  const h = b && b.nextElementSibling; if (h) h.textContent = runHint(sel);
});
setInterval(() => { document.querySelectorAll('[data-elapsed]').forEach((el) => { const t0 = ui.rvT0.get(el.dataset.elapsed); if (t0) el.textContent = fmtDur(Date.now() - t0); }); }, 1000);
document.addEventListener('submit', (e) => { if (e.target.id === 'askform') { e.preventDefault(); const i = $('askinput'); const q = i.value; i.value = ''; submitAsk(q); } });
document.addEventListener('keydown', (e) => {
  askPermission();
  if (listKey(e)) return;
  if ((e.key === 'Enter' || e.key === ' ') && e.target.getAttribute && e.target.getAttribute('role') === 'button' && e.target.dataset.act && !e.metaKey && !e.ctrlKey) { e.preventDefault(); e.target.click(); return; }
  const tag = (e.target.tagName || '').toLowerCase();
  const typing = tag === 'input' || tag === 'textarea' || tag === 'select' || !!e.target.isContentEditable;
  if (e.target.getAttribute && e.target.getAttribute('role') === 'tab' && e.target.closest('#panel') && !e.altKey && !e.metaKey && !e.ctrlKey && ['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) { // tablist: arrow keys move between the sidebar tabs
    e.preventDefault();
    const i = SIDE_TABS.indexOf(e.target.dataset.tab);
    const j = e.key === 'Home' ? 0 : e.key === 'End' ? SIDE_TABS.length - 1 : (i + (e.key === 'ArrowRight' ? 1 : -1) + SIDE_TABS.length) % SIDE_TABS.length;
    setTab(SIDE_TABS[j]); ui.panelTop = false; bump();
    const t = document.querySelector(`#panel [role="tab"][data-tab="${SIDE_TABS[j]}"]`); if (t) t.focus();
    return;
  }
  if (e.target.classList && e.target.classList.contains('fe-ta')) {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.isComposing) { e.preventDefault(); saveFEdit(); }
    else if (e.key === 'Escape') { e.preventDefault(); ui.fEdit = null; bump(); }
    return;
  }
  if (e.target.classList && e.target.classList.contains('note-ta')) {
    if (e.altKey && !e.ctrlKey && !e.metaKey && e.code === 'KeyP') { e.preventDefault(); toggleNoteMode(); return; }
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); saveNote(); }
    else if (e.key === 'Escape') { e.preventDefault(); ui.noteEdit = null; bump(); }
    return;
  }
  if (e.key === 'Escape') {
    if (typing && e.target.id !== 'search') { e.target.blur(); }
    if (ui.pop) { ui.pop = null; bump(); return; }
    if (ui.noteEdit) { ui.noteEdit = null; bump(); return; }
    if (ui.fEdit) { ui.fEdit = null; bump(); return; }
    if (ui.ask.open) { closeAsk(); return; }
    if (ui.drawer) { ui.drawer = false; bump(); }
    else if (ui.diff) closeDiff();
    else if (ui.search) { const s = $('search'); s.value = ''; ui.search = ''; applyHighlight(); updateToolbar(); }
    else if (ui.focus) exitFocus();
    else if (ui.commit) allChanges();
    else if (ui.sel.type !== 'pr') selectPr();
    return;
  }
  if (typing || ui.noteEdit || e.metaKey || e.ctrlKey || e.altKey) return;
  if (!S) return;
  if (e.key === '/') { e.preventDefault(); $('search').focus(); return; }
  if (e.key === '?') { e.preventDefault(); ui.pop = ui.pop === 'help' ? null : 'help'; bump(); return; }
  if (e.key === 'h' || e.key === 'a') { e.preventDefault(); openAsk(); return; }
  if (e.key === 'g' && !ui.diff) { setView(viewMode() === 'list' ? 'map' : 'list'); return; }
  if ((e.key === 'J' || e.key === 'K') && ui.diff) { e.preventDefault(); hunkStep(e.key === 'J' ? 1 : -1); return; }
  if (e.key === 'i') { e.preventDefault(); goReview(); return; }
  if (e.key === 'm') { ui.pop = ui.pop === 'notes' ? null : 'notes'; bump(); return; }
  if (e.key === 'p') { e.preventDefault(); if (pipe()) { ui.pop = ui.pop === 'pipeline' ? null : 'pipeline'; bump(); } return; }
  if (e.key === 'd') { toggleSince(); return; }
  if (e.key === 'V') { markPatternReviewed(curPath()); return; }
  if ((e.key === 'n' || e.key === 'N') && ui.diff) { jumpStep(e.key === 'n' ? 1 : -1); return; }
  if (e.key === 'c' && ui.diff && !ui.diff.commit) { e.preventDefault(); noteAtCursor(); return; }
  if (e.key === 'o') { e.preventDefault(); editorAtCursor(); return; }
  if (e.key === 'e' && ui.diff && !ui.diff.commit) { explainAtCursor(); return; }
  if (e.key === '[') { stepCommit(-1); return; }
  if (e.key === ']') { stepCommit(1); return; }
  if (e.key === 'v') { toggleReviewed(ui.diff ? ui.diff.path : ui.sel.type === 'file' ? ui.sel.path : null); return; }
  if (ui.diff) {
    if (e.key === 'j') { e.preventDefault(); stepFile(1); }
    else if (e.key === 'k') { e.preventDefault(); stepFile(-1); }
    return;
  }
  const m = model();
  if (e.key === 'f' && viewMode() === 'map') fit(true);
  else if (e.key === 'r') { setShowRel(!showRel); bump(); }
  else if (e.key === 'j' || e.key === 'k') {
    const l = sinceList(ui.focus ? m.groupById.get(ui.focus).files : m.order);
    if (!l.length) return;
    let i = ui.sel.type === 'file' ? l.indexOf(ui.sel.path) : -1;
    i = e.key === 'j' ? Math.min(l.length - 1, i + 1) : Math.max(0, i < 0 ? 0 : i - 1);
    selectFile(l[i]);
  } else if (e.key === 'Enter' && ui.sel.type === 'file') openDiff(ui.sel.path);
  else if (e.key === 'Enter' && ui.sel.type === 'group') diveGroup(ui.sel.id);
});

document.addEventListener('mouseout', (e) => { if (hoverRow && !(e.relatedTarget && e.relatedTarget.closest && e.relatedTarget.closest('#diffview'))) hoverRow = null; });
// the hunk under the pointer, else the top-most visible one (null when the diff has no hunks)
export function hunkUnderCursor() {
  const trs = [...document.querySelectorAll('#diffview tr.hunk')];
  if (!trs.length) return null;
  if (hoverHunk != null && trs.some((t) => +t.dataset.hi === hoverHunk)) return hoverHunk;
  const top = (document.querySelector('.dv-main') || { getBoundingClientRect: () => ({ top: 0 }) }).getBoundingClientRect().top;
  const t = trs.find((x) => x.getBoundingClientRect().bottom > top + 12) || trs[0];
  return +t.dataset.hi;
}
// Shift+J / Shift+K: the next / previous hunk header scrolls to the top of the diff; collapsed noise hunks are skipped
export function hunkStep(d) {
  const dm = document.querySelector('#diffview .dv-main');
  if (!dm) return;
  const hs = [...dm.querySelectorAll('tr.hunk:not(.noisy)')];
  if (!hs.length) { toast('No hunks in this file'); return; }
  const top = dm.getBoundingClientRect().top;
  const pos = hs.map((h) => h.getBoundingClientRect().top - top);
  let i = -1;
  if (d > 0) i = pos.findIndex((x) => x > 6);
  else pos.forEach((x, j) => { if (x < -6) i = j; });
  if (i < 0) { toast(d > 0 ? 'Last hunk' : 'First hunk'); return; }
  dm.scrollTop += pos[i];
  ui.curHunk = +hs[i].dataset.hi;
  hs[i].classList.add('hflash'); setTimeout(() => hs[i].classList.remove('hflash'), 900);
  announce(`Hunk ${i + 1} of ${hs.length}`);
}
const visibleIn = (dm, tr) => { const b = dm.getBoundingClientRect(), x = tr.getBoundingClientRect(); return x.height > 0 && x.bottom > b.top + 4 && x.top < b.bottom - 4; };
const changed = (tr) => tr.classList.contains('add') || tr.classList.contains('del');
// the line `c` and `o` act on: (1) the hovered line, (2) the focused finding, (3) the hunk last jumped to, (4) the first changed line visible in the viewport. Never off-screen.
export function cursorAnchor() {
  const dm = document.querySelector('#diffview .dv-main');
  if (!dm) return null;
  let tr = hoverRow && document.contains(hoverRow) && visibleIn(dm, hoverRow) ? hoverRow : null;
  if (!tr) {
    const card = document.activeElement && document.activeElement.closest ? document.activeElement.closest('#diffview .finding[data-k]') : null;
    const c = card && S._cardMap.get(card.dataset.k);
    if (c && c.line) { tr = document.querySelector(`#diffview tr[data-${c.side === 'LEFT' ? 'old' : 'new'}="${c.line}"]`); if (tr && !visibleIn(dm, tr)) tr.scrollIntoView({ block: 'center' }); }
  }
  if (!tr && ui.curHunk != null) {
    const rows = [...document.querySelectorAll(`#diffview tr[data-hi="${ui.curHunk}"]`)].filter((r) => (r.dataset.new || r.dataset.old) && visibleIn(dm, r));
    tr = rows.find(changed) || null;
  }
  if (!tr) tr = [...document.querySelectorAll('#diffview tr.add, #diffview tr.del')].find((r) => visibleIn(dm, r)) || null;
  if (!tr) return null;
  const side = tr.classList.contains('del') ? 'o' : 'n';
  const line = side === 'o' ? +tr.dataset.old : +tr.dataset.new;
  return line ? { tr, side, line } : null;
}
// c: comment (draft or private, per the mode) at the anchor
export function noteAtCursor() {
  const a = cursorAnchor();
  if (!a) { toast('No changed line on screen: scroll to one, or click a line number'); return; }
  ui.noteEdit = { path: ui.diff.path, line: a.line, side: a.side, commit: null, quote: (a.tr.querySelector('td.tx') || {}).textContent || '', draft: '', mode: modePref() };
  bump();
}
// o: open the current file in the editor, at the anchor line in the diff (an old-side line maps to the next new-side line)
export function editorAtCursor(path) {
  if (!editorReady()) { toast('Open in editor is not set up here: press ? for how'); return; }
  path = path || (ui.diff ? ui.diff.path : ui.sel.type === 'file' ? ui.sel.path : null);
  if (!path) { toast('Select a file first (j / k), then press o'); return; }
  let line = null;
  if (ui.diff && !ui.diff.commit && ui.diff.path === path) {
    const a = cursorAnchor();
    if (a) { line = a.side === 'n' ? a.line : null; for (let r = a.tr; !line && r; r = r.nextElementSibling) if (r.dataset && r.dataset.new) line = +r.dataset.new; }
  }
  openEditor(path, line);
}
export function explainAtCursor() { const hi = hunkUnderCursor(); if (hi != null) explainHunk(ui.diff.path, hi); }
