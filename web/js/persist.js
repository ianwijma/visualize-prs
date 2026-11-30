/* Per-PR progress in localStorage (key vpr-progress:<normalised PR url>): private notes (incl. edited finding text), reviewed marks,
   dismissed findings, pattern-reviewed marks. Everything is in try/catch: without storage the page behaves as before (memory only). */
import { toast } from './dom.js';
import { draftDeleteHtml } from './draft.js';
import { S, bump, notesNow, prStore, seedNoteSeq, ui } from './state.js';
import { hasProgress, packProgress, progressKey, unpackProgress } from './util.js';

const lastBody = new Map(); // key -> last JSON written / read (skip identical writes)
const read = (k) => { try { return localStorage.getItem(k); } catch (e) { return null; } };

// once per PR per page session, when its files are known
export function loadProgress() {
  if (!S || !S.pr) return;
  const st = prStore(S.pr.url);
  if (st.persisted) return;
  st.persisted = true;
  const key = progressKey(S.pr.url), t = read(key);
  const p = t ? unpackProgress(t) : null;
  if (!p) return;
  lastBody.set(key, t);
  const l = notesNow();
  if (!l.length) { p.notes.forEach((n) => l.push(n)); seedNoteSeq(Math.max(0, ...p.notes.map((n) => n.id))); }
  const have = new Set((S.files || []).map((f) => f.path));
  p.reviewed.forEach((x) => { if (have.has(x)) ui.reviewed.add(x); });
  p.dismissed.forEach((x) => ui.dismissed.add(x));
  p.patDone.forEach((x) => ui.patDone.add(x));
  st.loadedStale = !!(p.head && S.pr.head_sha && p.head !== S.pr.head_sha && hasProgress(p));
}
// notes written against an older head commit: their line anchors may have moved
export function staleNotes() {
  const cur = S && S.pr && S.pr.head_sha;
  return cur ? notesNow().filter((n) => n.head && n.head !== cur) : [];
}
export const progressStale = () => !!(S && S.pr && (staleNotes().length || prStore(S.pr.url).loadedStale));
export const hasMyProgress = () => !!S && !!S.pr && (notesNow().length > 0 || ui.reviewed.size > 0 || ui.dismissed.size > 0 || ui.patDone.size > 0);

// called after every render; writes only when the saved JSON would differ
export function saveProgress() {
  if (!S || !S.pr || !ui.restored) return;
  if (!prStore(S.pr.url).persisted) return;
  const key = progressKey(S.pr.url);
  const cur = { head: S.pr.head_sha, notes: notesNow(), reviewed: ui.reviewed, dismissed: ui.dismissed, patDone: ui.patDone };
  const empty = !hasProgress({ notes: cur.notes, reviewed: [...cur.reviewed], dismissed: [...cur.dismissed], patDone: [...cur.patDone] });
  try {
    if (empty) { if (lastBody.has(key) || localStorage.getItem(key) !== null) { localStorage.removeItem(key); lastBody.delete(key); } return; }
    const body = packProgress(cur);
    if (lastBody.get(key) === body) return;
    localStorage.setItem(key, body); lastBody.set(key, body);
  } catch (e) { /* no storage / quota: keep working in memory */ }
}
// "Reset my progress for this PR" (after the confirm step in the UI)
export function resetProgress() {
  if (!S || !S.pr) return;
  const st = prStore(S.pr.url);
  notesNow().length = 0; ui.noteEdit = null; ui.fEdit = null;
  ui.reviewed.clear(); ui.seen.clear(); ui.dismissed.clear(); ui.patDone.clear(); st.reviewed = null; st.loadedStale = false; ui.resetArm = false;
  try { localStorage.removeItem(progressKey(S.pr.url)); } catch (e) { /* ignore */ }
  lastBody.delete(progressKey(S.pr.url));
  toast('Your notes and progress for this PR were reset');
  bump();
}

// "Reset my progress for this PR" with a confirm step (no modal); used in the notes popup and the PR overview panel
export function resetRowHtml() {
  const n = notesNow().length, r = ui.reviewed.size, d = ui.dismissed.size;
  const what = [n ? `${n} note${n === 1 ? '' : 's'}` : '', r ? `${r} reviewed mark${r === 1 ? '' : 's'}` : '', d ? `${d} dismissed finding${d === 1 ? '' : 's'}` : ''].filter(Boolean).join(', ') || 'your progress';
  const reset = ui.resetArm
    ? `<span>This removes ${what} from this browser.</span><button class="btn sm" data-act="resetGo">Reset</button><button class="btn sm ghost" data-act="resetNo">Cancel</button>`
    : `<button class="btn sm ghost lnkbtn" data-act="resetArm" title="Deletes your private notes, reviewed marks and dismissed findings for this PR from this browser">Reset my progress for this PR</button>`;
  return reset + (draftDeleteHtml() ? ` ${draftDeleteHtml()}` : '');
}
