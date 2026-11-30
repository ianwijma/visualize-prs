/* Selection / diff navigation actions. */
import { ensureCommit } from './api.js';
import { $, toast } from './dom.js';
import { syncViewed } from './draft.js';
import { centerOn } from './map.js';
import { allCommits, bump, commitFiles, isCollapsed, model, sinceList, ui, viewMode } from './state.js';

/* ------------------------------------------------------------------ selection actions */
export function selectPr() { ui.sel = { type: 'pr' }; ui.panelTop = true; bump(); }
export function selectGroup(id, fromGraph) {
  ui.sel = { type: 'group', id }; ui.panelTop = true; bump();
  if (!fromGraph && viewMode() === 'map') centerOn('g:' + id, 0.5);
}
export function selectFile(path, fromGraph) {
  const m = model();
  const g = m.fileGroup.get(path);
  if (ui.focus && g && g.id !== ui.focus) ui.focus = null;
  if (g && !ui.focus && isCollapsed(m, g.id)) ui.override.set(g.id, false);
  ui.sel = { type: 'file', path }; ui.panelTop = true;
  if (ui.diff && !ui.diff.commit) ui.diff.path = path;
  bump();
  if (!fromGraph && viewMode() === 'map') setTimeout(() => centerOn('f:' + path, 0.9), 80);
}
export function selectCommit(sha) {
  const c = allCommits().find((x) => x.sha === sha);
  if (!c) return;
  ui.commit = sha; ui.sel = { type: 'commit', sha }; ui.panelTop = true;
  if (!c.files) ensureCommit(sha, true); else if (c._new) ensureCommit(sha, true);
  if (ui.diff && ui.diff.commit) {
    ensureCommit(sha, true);
    ui.diff.commit = sha;
    const fl = commitFiles(c) || [];
    if (!fl.includes(ui.diff.path)) ui.diff.path = fl[0] || null;
  }
  bump();
  setTimeout(() => { const el = document.querySelector('.tl-item.sel'); if (el) el.scrollIntoView({ inline: 'center', block: 'nearest', behavior: 'smooth' }); }, 30);
}
export function stepCommit(d) {
  const l = allCommits();
  if (!l.length) return;
  let i = l.findIndex((c) => c.sha === ui.commit);
  i = i < 0 ? (d > 0 ? 0 : l.length - 1) : Math.min(l.length - 1, Math.max(0, i + d));
  selectCommit(l[i].sha);
}
export function allChanges() {
  ui.commit = null;
  if (ui.diff && ui.diff.commit) {
    const p = ui.diff.path;
    ui.diff = { path: p && model().byPath.has(p) ? p : model().order[0], commit: null, rendered: false };
  }
  ui.sel = { type: 'pr' }; ui.panelTop = true; bump();
}
export function diveGroup(id) {
  ui.focus = id; ui.sel = { type: 'group', id }; ui.panelTop = true; bump();
}
export function exitFocus() { ui.focus = null; bump(); }
// "seen" = opened in the diff view (faint indicator only); "reviewed" = explicit v / button, drives progress, estimate and fading
export function markSeen(path) { if (path && model().byPath.has(path)) ui.seen.add(path); }
export function toggleReviewed(path) {
  if (!path || !model().byPath.has(path)) return;
  if (ui.reviewed.has(path)) ui.reviewed.delete(path); else ui.reviewed.add(path);
  syncViewed(path, ui.reviewed.has(path)); // only when "Also mark files as viewed" is on (default off)
  bump();
}
export function startReview() {
  const m = model();
  const p = m.order.find((x) => !ui.reviewed.has(x)) || m.order[0];
  if (p) openDiff(p);
}
export function openDiff(path, line, side) {
  const m = model();
  if (!m.byPath.has(path)) return;
  ui.diff = { path, commit: null, rendered: false, line: line || null, side: side || null };
  markSeen(path);
  ui.sel = { type: 'file', path }; ui.diffLimit = 3000; bump();
  if (line) setTimeout(() => flashLine(line, side), 60);
}
export function openCommitDiff(sha, path) {
  const c = allCommits().find((x) => x.sha === sha);
  if (!c) return;
  ensureCommit(sha, true);
  ui.commit = sha;
  const fl = commitFiles(c) || [];
  ui.diff = { path: path && (!fl.length || fl.includes(path)) ? path : fl[0] || null, commit: sha, rendered: false };
  ui.diffLimit = 3000; bump();
}
export function closeDiffDom() { const d = $('diffview'); d.hidden = true; d._k = ''; }
export function closeDiff() { ui.diff = null; bump(); }
export function flashLine(line, side) {
  line = Math.trunc(Number(line));
  if (!Number.isFinite(line)) return;
  const el = document.querySelector(`#diffview tr[data-${side === 'o' ? 'old' : 'new'}="${line}"]`) || document.querySelector(`#diffview tr[data-new="${line}"]`);
  if (el) { el.scrollIntoView({ block: 'center' }); el.classList.add('flash'); setTimeout(() => el.classList.remove('flash'), 2000); }
}
export function dvFiles() {
  const m = model();
  if (ui.diff && ui.diff.commit) {
    const c = allCommits().find((x) => x.sha === ui.diff.commit);
    const fl = commitFiles(c);
    return fl || [];
  }
  return sinceList(m.order);
}
export function stepFile(d) {
  const l = dvFiles(); if (!l.length) return;
  let i = l.indexOf(ui.diff ? ui.diff.path : (ui.sel.type === 'file' ? ui.sel.path : null));
  i = i < 0 ? 0 : Math.min(l.length - 1, Math.max(0, i + d));
  if (ui.diff) { ui.diff.path = l[i]; if (!ui.diff.commit) markSeen(l[i]); ui.diff.line = null; ui.diffLimit = 3000; if (!ui.diff.commit) ui.sel = { type: 'file', path: l[i] }; ui.panelTop = true; bump(); const dm = document.querySelector('.dv-main'); if (dm) dm.scrollTop = 0; }
}
export function toggleSince() {
  const m = model();
  if (!m.sinceFiles) return;
  ui.sinceMode = !ui.sinceMode; bump();
  toast(ui.sinceMode ? `Showing the ${m.sinceFiles.size} file${m.sinceFiles.size === 1 ? '' : 's'} changed since your review` : 'Showing all files');
}
export function markPatternReviewed(path) {
  const m = model();
  const pt = m.patOf.get(path);
  if (!pt) { toast('This file is not part of a repeated change'); return; }
  const same = pt.files.filter((p) => m.byPath.has(p) && !(pt.outliers || []).includes(p));
  same.forEach((p) => ui.reviewed.add(p));
  ui.patDone.add(pt.exemplar || pt.files[0]);
  bump();
  toast(`Marked ${same.length} identical file${same.length === 1 ? '' : 's'} reviewed${(pt.outliers || []).length ? ` (${pt.outliers.length} differing left)` : ''}`);
}
