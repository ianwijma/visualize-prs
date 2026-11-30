/* Private draft review on the host (GitHub pending review / Bitbucket pending comments) and "viewed" sync.
   vpr never publishes: the user submits the draft on the host's site. Every write here is an explicit click with a preview first;
   the only follow-ups are the direct consequences of the user's own edit or delete of a note that already has a remote comment. */
import { errText, postJson, curPr } from './api.js';
import { announce, toast } from './dom.js';
import { captureFocus, restoreFocus } from './focus.js';
import { mockPost } from './mock.js';
import { MOCK, S, bump, isBb, mkNote, notesNow, prStore, seedNoteSeq, ui } from './state.js';
import { chipHtml, esc, safeUrl } from './util.js';

export const VIEWED_KEY = 'vpr-viewed-sync';
export const hostName = () => (isBb() ? 'Bitbucket' : 'GitHub');
export const draft = () => (S && S.draft) || null;
export const draftOn = () => { const d = draft(); return !!(d && d.available); };

/* ---------------------------------------------------------------- viewed-sync preference (localStorage, optional) */
export function viewedSyncPref() { try { return localStorage.getItem(VIEWED_KEY) === '1'; } catch (e) { return false; } }
export function setViewedSyncPref(on) { try { localStorage.setItem(VIEWED_KEY, on ? '1' : '0'); } catch (e) { /* no storage: this page session only */ viewedMem = !!on; } }
let viewedMem = false;
export const viewedSyncAvailable = () => { const d = draft(); return !!(d && d.viewed_sync === 'available'); };
export const viewedSyncOn = () => viewedSyncAvailable() && (viewedSyncPref() || viewedMem);

/* ---------------------------------------------------------------- API */
const post = (path, kind, body) => (MOCK ? mockPost(kind, body) : postJson(path, body));
export const postDraft = (notes) => post('/api/draft', 'draft', { pr: curPr(), notes });
export const postDraftEdit = (id, body) => post('/api/draft/comment', 'draft-edit', { pr: curPr(), id, body });
export const postDraftCommentDelete = (id) => post('/api/draft/comment/delete', 'draft-comment-delete', { pr: curPr(), id });
export const postDraftDelete = () => post('/api/draft/delete', 'draft-delete', { pr: curPr() });
export const postViewed = (path, viewed) => post('/api/viewed', 'viewed', { pr: curPr(), path, viewed });

let lastWrite = 0; // a state that was already in flight must not make fresh remote ids look "gone"
const wrote = () => { lastWrite = Date.now(); };
function takeDraft(d) { if (d && S) { S.draft = d; wrote(); } }

/* ---------------------------------------------------------------- notes <-> remote comments */
export const hasRemote = (n) => !!(n && n.remote && n.remote.id);
export const unsentNotes = () => notesNow().filter((n) => !hasRemote(n) && n.path && String(n.text || '').trim());
const noteSide = (n) => (n.side === 'o' ? 'LEFT' : 'RIGHT');
const sendText = (n) => (isBb() ? String(n.text || '').replace(/^(\s*`{3,})suggestion[ \t]*$/gm, '$1') : String(n.text || '')); // Bitbucket has no suggestions
export const noteWhere = (n) => (n.line ? `${n.path}:L${n.line}${n.side === 'o' ? ' (old)' : ''}` : n.path);

// the small marker on a note that is part of the draft
export function draftChip(n) {
  if (hasRemote(n)) {
    const u = n.remote.url ? safeUrl(n.remote.url) : '#';
    const inner = `draft on ${hostName()}`;
    return u !== '#'
      ? `<a class="chip status ok draftchip" href="${esc(u)}" target="_blank" rel="noopener noreferrer" title="Saved in your private draft on ${hostName()} (only you can see it). Open it there.">${inner}</a>`
      : chipHtml(inner, { variant: 'status', tone: 'ok', cls: 'draftchip', title: `Saved in your private draft on ${hostName()} (only you can see it)` });
  }
  if (n && n.remote_gone) return chipHtml('no longer in the draft', { variant: 'status', tone: 'warn', title: `This note was in your draft on ${hostName()}; the draft was submitted or deleted there. It is only a local note now.` });
  return '';
}
export const remoteTip = (n, what) => (hasRemote(n) ? ` Also ${what} the draft comment on ${hostName()} (only you can see it).` : '');

// state -> notes: comments of the draft that are not known locally appear as notes; known ones whose comment vanished lose the marker
export function syncDraftFromState() {
  if (!S || !S.pr) return;
  const d = draft();
  if (d && d.available) {
    const l = notesNow(), known = new Map();
    l.forEach((n) => { if (hasRemote(n)) known.set(n.remote.id, n); });
    const ids = new Set();
    (d.comments || []).forEach((c) => {
      ids.add(c.id);
      const n = known.get(c.id);
      if (n) { if (c.url && !n.remote.url) n.remote.url = c.url; return; }
      if (!c.path) return; // a comment without a file stays on the host (notes here always belong to a file)
      const mk = { path: c.path, line: c.line || null, side: c.side === 'LEFT' ? 'o' : 'n', text: c.body || '', remote: { id: c.id, url: c.url || null }, from_draft: true };
      l.push(mkNote(mk)); seedNoteSeq(Math.max(0, ...l.map((x) => x.id)));
    });
    if (Date.now() - lastWrite > 10000) l.forEach((n) => { if (hasRemote(n) && !ids.has(n.remote.id)) { delete n.remote; n.remote_gone = true; } });
  }
  syncViewedFromState();
}

// remote "viewed" shows as reviewed when there is no local mark; once per file per page session (a later local un-mark stays)
function syncViewedFromState() {
  const st = prStore(S.pr.url);
  if (!st.remoteViewed) st.remoteViewed = new Set();
  if (!ui.restored) return; // local progress is loaded first
  S.files.forEach((f) => {
    if (f.viewed_remote == null || st.remoteViewed.has(f.path)) return;
    st.remoteViewed.add(f.path);
    if (f.viewed_remote === 'viewed' && !ui.reviewed.has(f.path)) ui.reviewed.add(f.path); // "dismissed" = changed since viewed: not reviewed
  });
}

// toggleReviewed hook: only when the user switched the sync on
export async function syncViewed(path, viewed) {
  if (!viewedSyncOn() || !S || !S.pr) return;
  try { await postViewed(path, viewed); const f = S.files.find((x) => x.path === path); if (f) f.viewed_remote = viewed ? 'viewed' : 'unviewed'; }
  catch (e) { toast(`Could not mark the file as ${viewed ? 'viewed' : 'not viewed'} on ${hostName()}: ${errText(e && e.message, '')}`, true); }
}

/* edit / delete of a note that has a remote comment: the direct consequence of the user's own action */
export async function syncRemoteEdit(n) {
  if (!hasRemote(n)) return;
  try { takeDraft((await postDraftEdit(n.remote.id, sendText(n))).draft); announce(`Draft comment on ${hostName()} updated`); }
  catch (e) { toast(`Saved here, but the draft comment on ${hostName()} was not updated: ${errText(e && e.message, '')}`, true); }
  bump();
}
export async function deleteNoteAction(id) {
  const l = notesNow(), n = l.find((x) => x.id === id);
  if (!n) return;
  if (hasRemote(n)) {
    try { takeDraft((await postDraftCommentDelete(n.remote.id)).draft); }
    catch (e) { toast(`The draft comment on ${hostName()} was not deleted, so the note stays: ${errText(e && e.message, '')}`, true); bump(); return; }
  }
  const i = l.indexOf(n); if (i >= 0) l.splice(i, 1);
  if (ui.noteEdit && ui.noteEdit.id === id) ui.noteEdit = null;
  bump();
}

/* ---------------------------------------------------------------- preview dialog (native <dialog>, modal) */
let dlg = null;
function ensureDialog() {
  if (dlg) return dlg;
  dlg = document.createElement('dialog');
  dlg.id = 'draftdlg';
  dlg.setAttribute('aria-labelledby', 'draftdlg-title');
  dlg.addEventListener('click', onClick);
  dlg.addEventListener('input', onInput);
  dlg.addEventListener('change', onChange);
  dlg.addEventListener('keydown', (e) => e.stopPropagation()); // the app's shortcuts stay out of the dialog
  dlg.addEventListener('close', onClosed);
  document.body.appendChild(dlg);
  return dlg;
}
const state = { rows: [], busy: false, done: false, opener: null, error: null };
export const dialogOpen = () => !!(dlg && dlg.open);

export function openDraftDialog() {
  if (!S || !S.pr || !draftOn()) return;
  const notes = unsentNotes();
  if (!notes.length) { toast('No notes to save: every note is already in the draft'); return; }
  state.rows = notes.map((n) => ({ id: n.id, checked: true, text: sendText(n), orig: sendText(n), where: noteWhere(n), status: null, error: null }));
  state.busy = false; state.done = false; state.error = null; state.opener = captureFocus();
  const d = ensureDialog();
  render();
  if (!d.open) d.showModal();
  const b = d.querySelector('[data-dl="go"]'); if (b) b.focus();
}
function closeDialog() { if (dlg && dlg.open) dlg.close(); }
function onClosed() { const o = state.opener; state.opener = null; setTimeout(() => restoreFocus(o), 0); }

function render() {
  const bb = isBb(), host = hostName();
  const sel = state.rows.filter((r) => r.checked && r.status !== 'saved').length;
  const left = state.rows.filter((r) => r.status !== 'saved').length;
  const rows = state.rows.map((r, i) => {
    const st = r.status === 'saved' ? `<span class="chip status ok">saved</span>` : r.status === 'failed' ? `<span class="chip status bad" title="${esc(r.error || '')}">failed</span>` : '';
    return `<div class="dd-row${r.status === 'saved' ? ' saved' : ''}"><label class="dd-h"><input type="checkbox" data-i="${i}" ${r.checked && r.status !== 'saved' ? 'checked' : ''} ${state.busy || r.status === 'saved' ? 'disabled' : ''} aria-label="Include this note"><code>${esc(r.where)}</code>${st}</label>` +
      `<textarea data-i="${i}" rows="3" aria-label="Text of the note for ${esc(r.where)}" ${state.busy || r.status === 'saved' ? 'disabled' : ''}>${esc(r.text)}</textarea>` +
      (r.status === 'failed' ? `<div class="errbox">${esc(r.error || 'failed')}</div>` : '') + `</div>`;
  }).join('');
  dlg.innerHTML = `<h3 id="draftdlg-title">${bb ? 'Save as pending comments on Bitbucket' : 'Save as draft review on GitHub'}</h3>` +
    `<p class="dd-lead">${bb ? 'These are saved as pending comments only you can see. Nothing is published until you publish them on Bitbucket.' : 'These are saved as a draft only you can see. Nothing is published until you press Submit on GitHub.'}</p>` +
    (state.error ? `<div class="errbox" role="alert">${esc(state.error)}</div>` : '') +
    `<div class="dd-list">${rows}</div>` +
    `<div class="dd-foot"><span class="chint">${state.done ? (left ? `${left} not saved: fix the text or retry.` : `All saved. Open ${host} to review and submit.`) : `${sel} of ${state.rows.length} selected`}</span><span class="grow"></span>` +
    `<button class="btn" data-dl="close">${state.done && !left ? 'Close' : 'Cancel'}</button>` +
    (state.done && !left ? '' : `<button class="btn primary" data-dl="go" ${state.busy || !sel ? 'disabled' : ''}>${state.busy ? 'Saving...' : state.done ? 'Retry selected' : (bb ? 'Save as pending comments' : 'Save as draft')}</button>`) + `</div>`;
}
function onClick(e) {
  e.stopPropagation();
  const b = e.target.closest && e.target.closest('[data-dl]'); if (!b) return;
  if (b.dataset.dl === 'close') closeDialog();
  else if (b.dataset.dl === 'go') confirmSave();
}
function onInput(e) { const t = e.target; if (t.matches && t.matches('textarea[data-i]')) state.rows[+t.dataset.i].text = t.value; }
function onChange(e) {
  const t = e.target; if (!(t.matches && t.matches('input[type=checkbox][data-i]'))) return;
  state.rows[+t.dataset.i].checked = t.checked;
  const sel = state.rows.filter((r) => r.checked && r.status !== 'saved').length;
  const go = dlg.querySelector('[data-dl="go"]'); if (go) go.disabled = !sel;
  const h = dlg.querySelector('.dd-foot .chint'); if (h && !state.done) h.textContent = `${sel} of ${state.rows.length} selected`;
}

async function confirmSave() {
  if (state.busy) return;
  const send = state.rows.filter((r) => r.checked && r.status !== 'saved' && r.text.trim());
  if (!send.length) return;
  const l = notesNow();
  state.busy = true; state.error = null; render();
  try {
    const body = send.map((r) => { const n = l.find((x) => x.id === r.id); return { key: String(r.id), path: n ? n.path : null, line: n ? n.line : null, side: n ? noteSide(n) : 'RIGHT', body: r.text }; });
    const res = await postDraft(body);
    takeDraft(res.draft);
    (res.results || []).forEach((x) => {
      const r = state.rows.find((q) => String(q.id) === x.key), n = l.find((q) => String(q.id) === x.key);
      if (!r) return;
      if (x.ok) {
        r.status = 'saved'; r.error = null;
        if (n) { if (r.text !== r.orig) n.text = r.text; n.remote = { id: x.id || null, url: x.url || null }; delete n.remote_gone; }
      } else { r.status = 'failed'; r.error = x.error || 'failed'; }
    });
    const ok = state.rows.filter((r) => r.status === 'saved').length;
    announce(`${ok} of ${state.rows.length} notes saved in the draft on ${hostName()}`);
  } catch (e) { state.error = errText(e && e.message, ''); }
  state.busy = false; state.done = true;
  if (dlg && dlg.open) render();
  bump();
}

/* ---------------------------------------------------------------- notes panel section */
export function draftSectionHtml() {
  const d = draft(), host = hostName();
  if (!d) return '';
  const n = unsentNotes().length;
  let h = '';
  if (d.available) {
    h += `<div class="draftbox"><button class="btn sm" data-act="draftOpen" ${n ? '' : 'disabled'} title="Opens a preview first. Nothing is saved until you confirm, and nothing is published by vpr: the draft is visible only to you until you submit it on ${host}.">${isBb() ? 'Save as pending comments on Bitbucket' : 'Save as draft review on GitHub'}</button>` +
      `<span class="chint">${n ? `${n} note${n === 1 ? '' : 's'} not in the draft yet` : 'every note is already in the draft'}${d.review_url ? ` &middot; <a class="lnk" href="${esc(safeUrl(d.review_url))}" target="_blank" rel="noopener noreferrer">open the draft on ${host}</a>` : ''}</span></div>`;
    if (viewedSyncAvailable()) h += `<label class="draftbox chint"><input type="checkbox" data-act="viewedSync" ${viewedSyncOn() ? 'checked' : ''}> Also mark files as viewed on ${host} <span class="kbd">v</span></label>`;
  } else if (d.reason && isBb()) {
    h += `<div class="chint draftbox" title="${esc(d.reason)}">Draft comments on Bitbucket need credentials (BITBUCKET_EMAIL + BITBUCKET_API_TOKEN).</div>`;
  }
  return h;
}
const draftCount = () => { const d = draft(); return d && d.available ? (d.comments || []).length : 0; };
export const hasDraftToDelete = () => { const d = draft(); return !!(d && d.available && ((d.comments || []).length || d.review_url)); };
// next to "Reset my progress": delete the draft on the host (with a confirm step)
export function draftDeleteHtml() {
  if (!hasDraftToDelete()) return '';
  const host = hostName(), n = draftCount(), bb = isBb();
  const what = bb ? `${n} pending comment${n === 1 ? '' : 's'}` : `your draft review${n ? ` (${n} comment${n === 1 ? '' : 's'})` : ''}`;
  return ui.draftDelArm
    ? `<span>This deletes ${what} on ${host}. Published reviews are not touched.</span><button class="btn sm" data-act="draftDelGo">Delete</button><button class="btn sm ghost" data-act="draftDelNo">Cancel</button>`
    : `<button class="btn sm ghost lnkbtn" data-act="draftDelArm" title="Deletes your private draft on ${host} (only a pending review that nobody else can see). Your notes in this browser stay.">${bb ? 'Delete my pending comments' : 'Delete the draft review'}</button>`;
}
export async function deleteDraftGo() {
  ui.draftDelArm = false;
  try {
    const r = await postDraftDelete(); takeDraft(r.draft);
    const ids = new Set(((S.draft && S.draft.comments) || []).map((c) => c.id));
    notesNow().forEach((n) => { if (hasRemote(n) && !ids.has(n.remote.id)) delete n.remote; });
    toast(`The draft on ${hostName()} was deleted. Your notes here are kept.`);
  } catch (e) { toast(`Could not delete the draft: ${errText(e && e.message, '')}`, true); }
  bump();
}
export function toggleViewedSync() { setViewedSyncPref(!viewedSyncOn()); bump(); }
