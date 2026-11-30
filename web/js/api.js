/* Network: fetch wrappers, SSE + polling (one EventSource per visible tab), per-tab PR pinning, onState / openPr. */
import { $, announce, toast } from './dom.js';
import { loadProgress } from './persist.js';
import { loadSession, renderInbox } from './inbox.js';
import { resetGraph } from './map.js';
import { announceCi } from './extras.js';
import { syncDraftFromState } from './draft.js';
import { mock, mockBase, mockPost, mockRun, mockSession, mockState } from './mock.js';
import { closeDiffDom, openDiff } from './nav.js';
import { MOCK, S, annotate, bump, bumpUiv, commitCache, disp, inbox, model, notesNow, prStore, qs, resetUi, setConnErr, setInbox, setInboxLoading, setMOCK, setS, setSessionData, ui } from './state.js';
import { maybeNotify, refresh } from './ui.js';
import { STALE_MSG, agName, findingsLabel, lineText, normUrl, num, reviewCounts } from './util.js';

export function errText(t, status) {
  t = String(t || '');
  try { const j = JSON.parse(t); if (j && j.error) t = String(j.error); } catch (e) { /* not json */ }
  return (t || 'HTTP ' + status).slice(0, 400);
}
export async function jget(url) {
  const r = await fetch(url, { cache: 'no-store' });
  if (!r.ok) { const e = new Error(errText(await r.text().catch(() => ''), r.status)); e.status = r.status; throw e; }
  return r.json();
}
export const keyOf = (st) => (st && st.pr ? String(st.key || normUrl(st.pr.url)) : ''); // the server's canonical slot key (fallback: normalised provider URL)
export const curPr = () => pin || keyOf(S);
export function staleErr(status, text) { const e = new Error(status === 404 || status === 409 ? STALE_MSG : errText(text, status)); e.status = status; return e; }
// Each tab pins itself to the PR it shows: state / events requests carry ?pr=<url>, so another tab opening a different PR cannot hijack this one.
export let pin = null, foreign = null, pinTyped = false, pinGen = null; // pin: slot key of the PR this tab shows (state.key); pinTyped: pin is still the URL the user typed (adopt the server's key from the first state); foreign: {url, key} another window opened (banner)
export const sameLabel = (a, b) => String(prLabel(a)).toLowerCase() === String(prLabel(b)).toLowerCase();
export const scoped = (path) => (pin ? path + '?pr=' + encodeURIComponent(pin) : path);
export async function getState() { return MOCK ? mockState() : jget(scoped('/api/state')); }
export async function getFile(path) { // GET /api/file?pr=&path= -> {path, content, truncated}
  if (MOCK) {
    await mockBase(); await new Promise((r) => setTimeout(r, 300));
    const c = mock.base._head && mock.base._head[path];
    if (typeof c !== 'string') { const e = new Error('file not available'); e.status = 404; throw e; }
    return { path, content: c, truncated: false };
  }
  return jget('/api/file?pr=' + encodeURIComponent(curPr()) + '&path=' + encodeURIComponent(path));
}
export async function getInbox() {
  if (MOCK) { if (!mock.inboxData) { mock.inboxData = await jget('/assets/dev/sample-inbox.json'); if (MOCK === 'evil') { const x = '<img src=x onerror=alert(1)>"\'<style>*{display:none}</style>'; [...mock.inboxData.authored, ...mock.inboxData.review_requested].forEach((p, i) => { if (i % 2 === 0) { p.title = x + p.title; p.author = x; p.repo = x; } }); mock.inboxData.errors = [x]; } } await new Promise((r) => setTimeout(r, 250)); return mock.inboxData; }
  return jget('/api/inbox');
}
export async function getSession() {
  if (MOCK) { if (!mock.visited.length && mock.base && mock.base.pr) mock.visited.push(mock.base.pr.url); return mockSession(); }
  try { const j = await jget('/api/session'); return Array.isArray(j) ? j : (j && j.session) || []; } catch (e) { return null; } // endpoint may not exist (older backend)
}
export async function postReview(agents, o) {
  o = o || {};
  if (MOCK) { mockRun(agents, o); return; }
  const body = { pr: curPr() };
  if (agents && agents.length) body.agents = agents;
  if (o.repo_rules) body.repo_rules = true; // omitted when unchecked: the server's --repo-rules default applies
  if (o.fresh) body.fresh = true;
  await postJson('/api/review', body, true);
}
// POST helper: 200 / 202 are success; other statuses throw with the server's message (404 / 409 on review keep the "stale PR" wording)
export async function postJson(path, body, stale) {
  const r = await fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const t = await r.text().catch(() => '');
  if (!r.ok && r.status !== 202) { if (stale) throw staleErr(r.status, t); const e = new Error(errText(t, r.status)); e.status = r.status; throw e; }
  try { return JSON.parse(t) || {}; } catch (e) { return {}; }
}
export async function postOpenEditor(path, line) {
  const body = { pr: curPr(), path }; if (line) body.line = line;
  return MOCK ? mockPost('open-editor', body) : postJson('/api/open-editor', body);
}
export async function postIssueCheck(fresh) {
  const body = { pr: curPr() }; if (fresh) body.fresh = true;
  return MOCK ? mockPost('issue-check', body) : postJson('/api/issue-check', body);
}
export async function postCacheClear() {
  const body = { pr: (S && S.pr && S.pr.url) || curPr() };
  return MOCK ? mockPost('cache-clear', body) : postJson('/api/cache/clear', body);
}
export async function postOpen(url, refresh) {
  if (MOCK) {
    if (!mock.visited.includes(url)) mock.visited.push(url);
    if (mock.base && mock.base.pr && !mock.visited.includes(mock.base.pr.url)) mock.visited.unshift(mock.base.pr.url);
    mock.url = url; mock.gen++;
    if (refresh || !mock.analysed.has(url)) { mock.prog = true; mock.t0 = performance.now(); mock.analysed.delete(url); mock.rv = null; }
    return;
  }
  const r = await fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(refresh ? { url, refresh: true } : { url }) });
  const t = await r.text().catch(() => '');
  if (!r.ok && r.status !== 202) throw new Error(errText(t, r.status));
  try { const j = JSON.parse(t) || {}; return { key: j.key || j.url || null, generation: j.generation == null ? null : j.generation }; } catch (e) { return {}; } // the slot key, when the backend reports it
}
export async function postAsk(question, scope, history) {
  if (MOCK) {
    await new Promise((r) => setTimeout(r, 800));
    const m = model();
    const p = (scope.path && m.byPath.has(scope.path) ? scope.path : m.order[0]) || 'src/auth/session.ts';
    const f = m.byPath.get(p);
    const ln = f && f.hunks && f.hunks[0] ? f.hunks[0].new_start + 1 : 1;
    const what = scope.kind === 'hunk' ? 'this hunk' : scope.kind === 'file' ? '`' + disp(scope.path || p) + '`' : scope.kind === 'group' ? 'this group' : 'the PR';
    return { answer: `**Mock answer** about ${what} (question: _${question.slice(0, 80)}_).\n\nThe change wires the new flow into \`${disp(p)}\` and keeps the old behaviour behind the same interface. Two things to double check:\n\n- the error path, which now returns early at line ${ln}\n- whether callers still handle a \`null\` result\n\n\`\`\`ts\nif (!session) return redirect('/login');\n\`\`\``, refs: [{ path: p, line: ln }, { path: m.order[1] || p, line: 3 }] };
  }
  const r = await fetch('/api/ask', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pr: curPr(), question, scope, history: (history || []).slice(-4) }) });
  const t = await r.text();
  if (!r.ok) throw staleErr(r.status, t);
  return JSON.parse(t);
}
export async function getCommit(sha) {
  if (MOCK) return jget(`/assets/dev/sample-commit-${sha.slice(0, 7)}.json`);
  const r = await fetch('/api/commit/' + encodeURIComponent(sha) + '?pr=' + encodeURIComponent(curPr()), { cache: 'no-store' });
  if (!r.ok) throw staleErr(r.status, await r.text().catch(() => ''));
  return r.json();
}

/* ------------------------------------------------------------------ polling */
export let pollTimer = null, polling = false;
export function busy(st) { return !st || ['fetching', 'categorizing', 'relating'].includes(st.stage) || Object.values(st.reviews || {}).some((r) => r && r.status === 'running') || ui.pending.size > 0 || !!(st.issue_check && st.issue_check.status === 'running'); }
export let sse = null, sseOk = false, ssePin = null;
export function stopSse() { if (sse) { try { sse.close(); } catch (e) { /* ignore */ } } sse = null; sseOk = false; }
export function resub() { stopSse(); startSse(); schedule(); }
// Browsers allow ~6 connections per origin over HTTP/1.1: a hidden tab must not hold an EventSource open, or the 7th vpr tab never loads.
export const hiddenTab = () => document.visibilityState === 'hidden';
export function schedule() {
  clearTimeout(pollTimer);
  // hidden: no stream; a slow poll keeps the title badge / notifications alive (faster while a review or analysis runs)
  pollTimer = setTimeout(poll, hiddenTab() ? (busy(S) ? 10000 : 30000) : sseOk ? 30000 : busy(S) ? 1000 : 10000); // visible: SSE pushes changes, polling is only a safety net then
}
export function startSse() {
  if (MOCK || sse || !window.EventSource || hiddenTab()) return; // never more than one stream per tab
  try {
    const es = new EventSource(scoped('/api/events'));
    sse = es; ssePin = pin;
    es.onopen = () => { sseOk = true; };
    es.addEventListener('state', (e) => { if (sse !== es) return; try { sseOk = true; setConnErr(null); onState(JSON.parse(e.data)); schedule(); } catch (er) { /* ignore malformed event */ } });
    es.onerror = () => { if (sse !== es) return; sseOk = false; if (es.readyState === 2) stopSse(); /* CLOSED: the browser will not retry; poll() reopens it */ schedule(); if (pin) setTimeout(kick, 400); }; // a 404 on the pinned stream shows up as a failed poll: detect a vpr restart quickly
    // EventSource reconnects by itself; meanwhile polling takes over
  } catch (e) { sse = null; sseOk = false; }
}
export async function poll() {
  if (polling) return;
  polling = true;
  if (!sse && !hiddenTab()) startSse(); // reopen a stream the browser gave up on
  try { const st = await getState(); setConnErr(null); onState(st); }
  catch (e) {
    if (pin && e.status === 404) { polling = false; vprRestarted(); return; }
    setConnErr(String(e.message || e)); refresh();
  }
  polling = false;
  schedule();
}
// the pinned PR is gone from the server's session (vpr restarted): back to the landing page with a fresh session list
export function vprRestarted() {
  const old = (S && S.pr && S.pr.url) || (/^https?:\/\//i.test(pin || '') ? pin : null);
  pin = null; pinTyped = false; foreign = null; pendingOpen = old; pendingWhy = 'restart'; // offer to re-open (and re-analyse) the PR this tab was showing
  toast('vpr restarted, the session is empty', true);
  try { const q = new URLSearchParams(location.search); q.delete('pr'); history.replaceState(null, '', q.toString() ? '?' + q : location.pathname); } catch (e) { /* ignore */ }
  setSessionData(null); setInbox(null); setInboxLoading(false);
  ui.landingSeen = false; ui.drawer = false;
  resub();
  onState({ stage: 'idle', generation: ((S && S.generation) || 0) + 1, pr: null, files: [], graph: null, reviews: {}, progress: null, error: null });
  loadSession();
  schedule();
}
export function kick() { clearTimeout(pollTimer); poll(); }
document.addEventListener('visibilitychange', () => {
  if (hiddenTab()) { stopSse(); schedule(); } else { startSse(); kick(); } // visible again: reopen the stream and refetch what changed meanwhile
});
window.addEventListener('pagehide', () => { stopSse(); });
window.addEventListener('pageshow', (e) => { if (e.persisted && !hiddenTab()) { startSse(); kick(); } }); // restored from the back/forward cache

export let lastRev = null, firstState = true, lastSessSig = null;
export let bootDeep = ['map', 'group', 'file', 'diff', 'commit', 'tab', 'drawer'].some((k) => qs.get(k)); // an explicit deep link wins over the tiny-PR shortcut (boot PR only)
// tiny PRs (<= 3 files, <= 300 changed lines) open straight into the first diff, once per PR per tab
export function maybeTinyOpen() {
  if (!S || !S.pr || !S.files.length || ui.diff) return;
  const st = prStore(S.pr.url);
  if (st.tinyDone) return;
  st.tinyDone = true;
  if (bootDeep || ui.drawer || ui.commit || st.seen.size) return;
  const lines = S.files.reduce((a, f) => a + num(f.additions) + num(f.deletions), 0);
  if (S.files.length > 3 || lines > 300) return;
  const m = model();
  const p = m.order[0] || (S.files[0] && S.files[0].path);
  if (p && m.byPath.has(p)) { openDiff(p); if (ui.diff) { ui.diff.tiny = true; bump(); } }
}
// A new run of an agent replaces its findings. Dismissals and "in notes" links refer to the old findings, so they are dropped
// when the agent starts a new run (status goes to running, or its `run` counter changes). Old-style positional ids are tolerated:
// every id of an agent starts with "<agent>-".
export const agRuns = new Map(); // pr url|agent -> {sv, run}
export function trackRuns(st) {
  const url = st.pr ? st.pr.url : ''; if (!url) return;
  Object.keys(st.reviews).forEach((a) => {
    const r = st.reviews[a] || {}, sv = r.status || 'idle', run = r.run == null ? null : r.run;
    const k = url + '|' + a, prev = agRuns.get(k);
    agRuns.set(k, { sv, run });
    if (prev && ((sv === 'running' && prev.sv !== 'running') || (run != null && prev.run != null && run !== prev.run))) forgetAgent(a);
  });
}
export function forgetAgent(a) {
  const pre = a + '-';
  [...ui.dismissed].forEach((id) => { if (String(id).startsWith(pre)) ui.dismissed.delete(id); });
  notesNow().forEach((n) => { if (n.src && String(n.src).startsWith(pre)) delete n.src; });
  if (ui.fEdit && String(ui.fEdit.key).startsWith(pre)) ui.fEdit = null;
}
export let lastStage = null;
const STAGE_SAY = { fetching: 'Fetching the pull request', categorizing: 'Analysis: categorizing files', relating: 'Analysis: relating files and grouping', ready: 'Analysis finished', error: 'Analysis failed' };
export function announceStage(st) { // screen-reader milestones (one polite live region)
  if (st.stage !== lastStage) { if (lastStage !== null && STAGE_SAY[st.stage]) announce(STAGE_SAY[st.stage] + (st.stage === 'error' && st.error ? ': ' + st.error : '')); lastStage = st.stage; }
}
export const filesKey = (st) => (st.files || []).map((f) => f.path + ':' + f.additions + ':' + f.deletions).join('|');
export function onState(st) {
  st.files = st.files || [];
  if (!MOCK && pin && st.pr) {
    const k = keyOf(st);
    // compare on the slot key: the provider's PR URL may differ from the opened one (renamed / transferred repo, redirect)
    const same = k === pin || (pinTyped && (normUrl(st.pr.url) === normUrl(pin) || sameLabel(st.pr.url, pin) || (pinGen != null && st.generation === pinGen)));
    if (!same) { // server ignored ?pr= (older backend) or another window switched the PR
      if (!foreign || foreign.key !== k) { foreign = { url: st.pr.url, key: k }; refresh(); }
      return;
    }
    if (pin !== k) { pin = k; if (sse && ssePin !== pin) resub(); }
    pinTyped = false; if (foreign) { foreign = null; }
  }
  const prevGen = S ? S.generation : null;
  const gen = st.generation;
  // generation bumps caused by other tabs (same PR, same files) must not reset this tab's view
  const sameView = !MOCK && pin && S && S.pr && st.pr && S.pr.url === st.pr.url && ['ready', 'error'].includes(S.stage) && ['ready', 'error'].includes(st.stage) && filesKey(S) === filesKey(st);
  if (S && prevGen !== gen && !sameView) { captureReviewed(); resetUi(); resetGraph(); closeDiffDom(); }
  if (sameView && prevGen !== gen) st.generation = prevGen; // keep the UI-reset key stable
  if (!MOCK && st.pr && !pin) { pin = keyOf(st); pinTyped = false; if (sse && ssePin !== pin) resub(); }
  annotate(st);
  announceStage(st);
  announceCi(st);
  { // per-agent: server confirmed a pending run; elapsed-time anchors; completion toasts
    const k = st.generation, now = Date.now(), eff = {};
    Object.keys(st.reviews).forEach((a) => {
      const sv = st.reviews[a] ? st.reviews[a].status : 'idle';
      if (ui.pending.has(a) && (sv === 'running' || (sv !== 'idle' && now - ui.pending.get(a) > 6000))) ui.pending.delete(a);
      eff[a] = ui.pending.has(a) && sv !== 'running' ? 'running' : sv;
      if (eff[a] === 'running') { if (!ui.rvT0.has(a)) ui.rvT0.set(a, ui.pending.get(a) || now); } else ui.rvT0.delete(a);
    });
    if (lastRev && lastRev.k === k) {
      Object.keys(eff).forEach((a) => {
        if (lastRev.s[a] !== 'running') return;
        if (eff[a] === 'done') { const c = reviewCounts(st._cards.filter((x) => !ui.dismissed.has(x.key))); const msg = `${agName(a)} review finished \u00b7 ${findingsLabel(c, true)} in total`; toast(msg); announce(msg); }
        else if (eff[a] === 'error') { toast(`${agName(a)} review failed`, true); announce(`${agName(a)} review failed`); }
      });
    }
    lastRev = { k, s: eff };
  }
  st._sig = JSON.stringify([st.stage, st.error, st.pr, st.graph, st.reviews, st.review_agents, st.watch && { ...st.watch, checked_at: undefined }, st.description_check, st.since_review, st.patterns, st.review_context, st.ci, st.stack, st.linked_issues, st.issue_check, st.analysis_mode, st.config && st.config.dyslexia_mode, st.repo_rules, st.local, st.editor, st.cache, st.truncations, st.stats, st.review_estimate, st.draft, st.files.map((f) => [f.path, f.status, f.additions, f.deletions, f.analysis, f.binary, f.truncated, f.note, f.noise_ratio, f.untested, f.viewed_remote])]);
  st._psig = JSON.stringify(st.pipeline || null); // the pipeline view re-renders on its own key: file-level progress must not rebuild the map
  const sessSig = st.stage + '|' + Object.values(st.reviews || {}).map((r) => r && r.status).join();
  if (lastSessSig !== null && lastSessSig !== sessSig && !MOCK) loadSession(); // the "This session" list shows stage / review status
  lastSessSig = sessSig;
  setS(st);
  bindPr();
  syncDraftFromState(); // draft comments of the host appear as notes; remote "viewed" marks show as reviewed
  trackRuns(st);
  if (firstState) {
    firstState = false;
    const want = qs.get('pr');
    if (want && !MOCK && (st.stage === 'idle' || (st.pr && st.pr.url.toLowerCase() !== want.toLowerCase() && keyOf(st) !== normUrl(want)))) autoOpen(want);
  }
  maybeTinyOpen();
  syncUrl();
  maybeNotify();
  refresh();
}
// ?pr= may come from another website: only switch PR (and spend AI calls) for one already in this session, else ask first
export let pendingOpen = null, pendingWhy = '', devNotice = '';
export async function autoOpen(want) {
  if (!/^https?:\/\//i.test(want)) return;
  const ses = await getSession();
  const norm = (u) => String(u || '').replace(/\/+$/, '').toLowerCase();
  if (ses && ses.some((x) => norm(x.url) === norm(want))) { openPr(want); return; }
  pendingOpen = want; pendingWhy = ''; refresh();
}
export function prLabel(u) {
  const g = /github\.com\/([^/]+\/[^/]+)\/pull\/(\d+)/.exec(u) || /bitbucket\.org\/([^/]+\/[^/]+)\/pull-requests\/(\d+)/.exec(u);
  return g ? g[1] + '#' + g[2] : u;
}
export function syncUrl() {
  if (!S || !S.pr) return;
  const p = new URLSearchParams(location.search);
  if (p.get('pr') === S.pr.url) return;
  p.set('pr', S.pr.url);
  try { history.replaceState(null, '', '?' + p.toString()); } catch (e) { /* ignore */ }
}

/* reviewed marks survive a re-analyze / switching PRs for files whose hunks are unchanged (also saved to localStorage by persist.js) */
export function hunkHash(f) {
  let h = 5381;
  for (const hk of f.hunks || []) for (const l of hk.lines || []) { const t = l.kind + lineText(l); for (let i = 0; i < t.length; i++) h = ((h * 33) ^ t.charCodeAt(i)) >>> 0; }
  return h + ':' + (f.additions || 0) + ':' + (f.deletions || 0);
}
export function captureReviewed() {
  if (!S || !S.pr) return;
  const st = prStore(S.pr.url);
  const map = new Map();
  S.files.forEach((f) => { if (ui.reviewed.has(f.path)) map.set(f.path, hunkHash(f)); });
  st.reviewed = map; // explain / ask / seen are bound by reference in bindPr and never reassigned
}
// bind this PR's in-memory client state (explain results, ask history, seen/reviewed marks) to the UI
export function bindPr() {
  if (!S.pr) return;
  if (ui.boundUrl !== S.pr.url) {
    ui.boundUrl = S.pr.url;
    const st = prStore(S.pr.url);
    ui.explain = st.explain; ui.ask.items = st.ask; ui.seen = st.seen; ui.dismissed = st.dismissed; ui.patDone = st.patDone; // dismissed finding ids and pattern marks are per PR
  }
  if (!ui.restored && S.files.length) {
    ui.restored = true;
    const st = prStore(S.pr.url);
    if (st.reviewed) S.files.forEach((f) => { if (st.reviewed.get(f.path) === hunkHash(f)) ui.reviewed.add(f.path); });
    loadProgress(); // notes / reviewed / dismissed saved in localStorage by an earlier visit
  }
}
export async function openPr(url, force) {
  url = (url || '').trim();
  if (!url) return;
  pendingOpen = null; ui.openErr = null;
  let slot = {};
  try {
    slot = (await postOpen(url, force)) || {};
  } catch (e) {
    const msg = String(e.message || e);
    if (ui.drawer || (S && (S.stage === 'idle' || S.stage === 'error') && !(S.files || []).length)) { ui.openErr = msg; renderInbox(); }
    else toast('Could not open PR: ' + msg, true);
    return;
  }
  bootDeep = false; pin = slot.key ? String(slot.key) : url; pinTyped = !slot.key; pinGen = slot.generation == null ? null : slot.generation; foreign = null; resub(); // this tab now follows the PR it just opened
  captureReviewed();
  if (force) prStore(url).explain.clear(); // hunks may have changed: old explanations no longer apply
  const keepSince = !!force && ui.sinceMode && !!(S && S.pr && S.pr.url === url && S.since_review); // a re-analysis of the same PR keeps 'since review' on
  resetUi(); resetGraph(); closeDiffDom();
  if (keepSince) ui.sinceMode = true;
  setS({ stage: 'fetching', generation: (S ? S.generation : 0) + 0.5, progress: { done: 0, total: 0, message: 'Starting…' }, error: null, pr: null, files: [], graph: null, review: { status: 'idle' }, _sig: 'x' + Date.now() });
  const p = new URLSearchParams(location.search); p.set('pr', url);
  try { history.replaceState(null, '', '?' + p.toString()); } catch (e) { /* ignore */ }
  document.title = 'vpr';
  refresh();
  kick();
}

// force: refetch a failed entry (explicit user action); renders call without force so a failure does not loop
export function ensureCommit(sha, force) {
  const old = commitCache.get(sha);
  if (old && !(force && old.error)) return old;
  const e = { loading: true, data: null, error: null };
  commitCache.set(sha, e);
  getCommit(sha).then((d) => {
    e.data = d; e.loading = false;
    const files = (d && d.files) || [];
    if (ui.diff && ui.diff.commit === sha && (!ui.diff.path || !files.some((x) => x.path === ui.diff.path)) && files.length) ui.diff.path = files[0].path;
  }, (er) => { e.error = errText(er && er.message, ''); e.loading = false; }).then(() => { bumpUiv(); refresh(); });
  return e;
}

/* ------------------------------------------------------------------ boot */
// mock mode needs web/dev fixtures, which release builds do not embed: fall back to the real server with a clear notice
export async function probeMock() {
  if (!MOCK) return;
  try {
    const r = await fetch('/assets/dev/sample-state.json', { cache: 'no-store' });
    const ok = r.ok && /json/i.test(r.headers.get('content-type') || '');
    if (r.body) r.body.cancel().catch(() => {});
    if (!ok) throw new Error('missing');
  } catch (e) {
    devNotice = '?mock=' + MOCK + ' needs the dev fixtures (web/dev), which this build does not include. Showing the real app instead.';
    setMOCK(null); mock.mode = null; mock.prog = false;
    toast(devNotice, true);
  }
}
export const setForeign = (v) => { foreign = v; return v; };
export const setPendingOpen = (v) => { pendingOpen = v; return v; };
export const setDevNotice = (v) => { devNotice = v; return v; };
