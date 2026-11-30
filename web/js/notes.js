/* Private notes, finding notes, explain / ask. */
import { errText, postAsk } from './api.js';
import { $, announce, md, toast } from './dom.js';
import { effMode, hasRemote, sendToDraft, syncRemoteEdit, deleteNoteAction } from './draft.js';
import { captureFocus, restoreFocus } from './focus.js';
import { cardRef, cardText, sugBlock } from './review.js';
import { S, bump, disp, isBb, mkNote, model, notesNow, ui } from './state.js';
import { esc, lineRef, notesToMarkdown } from './util.js';

/* comments: saved locally, and in draft mode also sent to the pending review (never submitted). Private notes stay in this browser. */
export function saveNote() {
  const e = ui.noteEdit; if (!e) return;
  const text = (e.draft || '').trim();
  const l = notesNow();
  const draftIt = effMode(e) === 'draft'; // Save = also send this one note to the draft review (the composer is the preview)
  let remote = null, send = null;
  if (e.id) { const n = l.find((x) => x.id === e.id); if (n) { if (!text) { ui.noteEdit = null; deleteNoteAction(n.id); return; } if (n.text !== text && hasRemote(n)) remote = n; n.text = text; if (!hasRemote(n) && draftIt) send = n; } }
  else if (text) { const n = mkNote({ path: e.path, line: e.line || null, side: e.side || 'n', commit: e.commit || null, quote: e.quote || '', text }); l.push(n); if (draftIt && !n.commit) send = n; }
  ui.noteEdit = null; bump();
  if (remote) syncRemoteEdit(remote); // the note is in the user's private draft: update that comment too
  if (send) sendToDraft(send);
}
export function addFindingNote(c) {
  const l = notesNow();
  if (l.some((n) => n.src === c.key)) { toast('Already in your notes'); return; }
  l.push(mkNote({ path: c.path, line: c.line || null, end_line: c.end_line || null, side: c.side === 'LEFT' ? 'o' : 'n', text: noteDraft(c), src: c.key }));
  toast('Added to notes: this card now shows "in notes"'); bump();
}
// 'owner/repo' of the PR's own repository (GitHub or Bitbucket) from its URL, or null
export function ghRepo() {
  const mm = S && S.pr && /(?:github\.com|bitbucket\.org)\/([^/]+)\/([^/]+)\/pull(?:-requests?)?\//.exec(S.pr.url || '');
  return mm ? mm[1] + '/' + mm[2] : null;
}
export function sortedNotes() {
  const m = model(), ord = new Map(m.order.map((p, i) => [p, i]));
  return notesNow().slice().sort((a, b) => ((ord.has(a.path) ? ord.get(a.path) : 1e6) - (ord.has(b.path) ? ord.get(b.path) : 1e6)) || a.path.localeCompare(b.path) || (a.line || 0) - (b.line || 0) || a.id - b.id);
}
export function notesMarkdown() { return notesToMarkdown(sortedNotes(), { repo: ghRepo(), headRepo: (S.pr && S.pr.head_repo) || null, pr: S.pr || null, bitbucket: isBb() }); }

/* explain / ask (POST /api/ask) */
export async function explainHunk(path, hi) {
  const key = path + '|' + hi;
  const cur = ui.explain.get(key);
  if (cur && !cur.error) { cur.hidden = !cur.hidden; bump(); return; } // hide / show; a loading or finished entry is never dropped, so no second paid call
  const gen = S.generation;
  const ex = { loading: true, hidden: false };
  ui.explain.set(key, ex); bump();
  try {
    const r = await postAsk('Explain this change: what does it do, and why might it matter for review?', { kind: 'hunk', path, hunk: hi }, []);
    Object.assign(ex, { loading: false, answer: r.answer, refs: r.refs || [] }); announce('Explanation ready for ' + disp(path));
  } catch (er) { Object.assign(ex, { loading: false, error: errText(er && er.message, '') }); }
  if (S.generation === gen) bump();
}
export function askScope() {
  const m = model();
  if (ui.diff && ui.diff.path) return { scope: { kind: 'file', path: ui.diff.path }, label: 'file ' + disp(ui.diff.path) };
  if (ui.sel.type === 'file') return { scope: { kind: 'file', path: ui.sel.path }, label: 'file ' + disp(ui.sel.path) };
  if (ui.sel.type === 'group' && m.groupById.has(ui.sel.id)) return { scope: { kind: 'group', id: ui.sel.id }, label: 'group ' + m.groupById.get(ui.sel.id).title };
  return { scope: { kind: 'pr' }, label: 'whole PR' };
}
export function openAsk() {
  if (!S || !S.pr) return;
  ui.pop = null;
  if (!ui.ask.open) ui.ask.opener = captureFocus(); // Esc returns focus to the control that was focused when Ask opened
  ui.ask.open = true; renderAsk();
  const i = $('askinput'); if (i) setTimeout(() => i.focus(), 0);
}
export function closeAsk() {
  ui.ask.open = false; renderAsk();
  const a = document.activeElement; if (a && a.closest && a.closest('#ask')) a.blur();
  const o = ui.ask.opener; ui.ask.opener = null;
  setTimeout(() => restoreFocus(o), 0);
}
export async function submitAsk(q) {
  q = (q || '').trim(); if (!q) return;
  const { scope, label } = askScope();
  const done = ui.ask.items.filter((x) => x.a).slice(-4).map((x) => ({ q: x.q, a: x.a }));
  const it = { q, scope: label, loading: true };
  ui.ask.items.push(it); ui.ask.drawer = true; renderAsk();
  const gen = S.generation;
  try {
    const r = await postAsk(q, scope, done);
    Object.assign(it, { loading: false, a: r.answer || '', refs: r.refs || [] }); announce('Answer ready: ' + String(r.answer || '').slice(0, 160));
  } catch (er) { Object.assign(it, { loading: false, error: errText(er && er.message, '') }); }
  if (S.generation === gen) renderAsk();
}
export function refsHtml(refs) {
  const m = model();
  if (!refs || !refs.length) return '';
  return `<div class="refs">${refs.map((r) => (m.byPath.has(r.path) ? `<button class="rchip" data-act="openDiffLine" data-path="${esc(r.path)}" data-line="${esc(r.line || '')}">${esc(disp(r.path))}${r.line ? ':' + esc(r.line) : ''}</button>` : `<span class="rchip" title="not in this PR">${esc(disp(r.path))}${r.line ? ':' + esc(r.line) : ''}</span>`)).join('')}</div>`;
}
export function renderAsk() {
  const el = $('ask');
  el.hidden = !ui.ask.open;
  document.body.classList.toggle('asking', ui.ask.open);
  if (!ui.ask.open) return;
  $('askscope').textContent = 'Ask about: ' + askScope().label;
  const dr = $('askdrawer'), its = ui.ask.items;
  dr.hidden = !its.length;
  if (!its.length) { ui.ask.n = 0; return; }
  const oldAdb = dr.querySelector('.adb'), keepTop = oldAdb ? oldAdb.scrollTop : 0, fresh = its.length > (ui.ask.n || 0);
  ui.ask.n = its.length;
  dr.innerHTML = `<div class="adh"><b>Answers</b><span class="chip warn">private</span><span class="grow"></span><button class="btn sm ghost" data-act="askToggle">${ui.ask.drawer ? 'Collapse' : 'Expand'}</button><button class="btn sm ghost" data-act="askClear">Clear</button></div>` +
    (ui.ask.drawer ? `<div class="adb">${its.map((x) => `<div class="aq"><div class="q"><span class="chip">${esc(x.scope)}</span> ${esc(x.q)}</div>${x.loading ? '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Thinking…</span></div>' : x.error ? `<div class="errbox">${esc(x.error)}</div>` : `<div class="a md">${md(x.a)}</div>${refsHtml(x.refs)}`}</div>`).join('')}</div>` : '');
  const adb = dr.querySelector('.adb');
  if (adb) { adb.scrollTop = keepTop; if (fresh) { const last = adb.lastElementChild; if (last) last.scrollIntoView({ block: 'start' }); } } // only a NEW question scrolls; reading position is otherwise kept
}
export function suggestionText(c) { return `\`${lineRef(c.path, c.sug.start_line, c.sug.end_line)}\`\n\n${cardText(c)}\n\n${sugBlock(c.sug)}\n`; }
export function findingText(c) { return `\`${cardRef(c)}\` \u2014 ${cardText(c)}\n`; }
export function noteDraft(c) { return cardText(c) + (c.sug ? `\n\n${sugBlock(c.sug)}` : ''); }
export function openFEdit(key) { const c = S._cardMap.get(key); if (!c) return; ui.fEdit = { key, draft: noteDraft(c), fresh: true }; bump(); }
export function saveFEdit() {
  const e = ui.fEdit; if (!e) return;
  const c = S._cardMap.get(e.key), text = (e.draft || '').trim();
  ui.fEdit = null;
  if (c && text) {
    const l = notesNow(), ex = l.find((n) => n.src === c.key);
    if (ex) { const ch = ex.text !== text; ex.text = text; toast('Note updated'); if (ch && hasRemote(ex)) syncRemoteEdit(ex); }
    else { l.push(mkNote({ path: c.path, line: c.line || null, end_line: c.end_line || null, side: c.side === 'LEFT' ? 'o' : 'n', text, src: c.key })); toast('Saved as note'); }
  }
  bump();
}
export function focusFEdit() {
  if (!ui.fEdit) return;
  const ta = document.querySelector(ui.diff ? '#diffview .fe-ta' : '#panel .fe-ta');
  if (ta && (ui.fEdit.fresh || document.activeElement === document.body)) { ui.fEdit.fresh = false; ta.focus(); const n = ta.value.length; ta.setSelectionRange(n, n); }
}

