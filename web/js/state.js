/* Client model: server state S, UI state, derived model, per-PR stores and selectors. Imports only util/dom (no cycles back into the UI). */
import { $ } from './dom.js';
import { SEV, blobUrl, agCls, agName, basename, esc, guessKind, num, okTheme, shortNames, topDir } from './util.js';

export const qs = new URLSearchParams(location.search);
export let MOCK = qs.get('mock'); // dev fixtures only ('1' | 'big' | 'real' | 'progress' | 'watch' | 'idle' | 'evil' | null); probed at boot, cleared when /assets/dev is not embedded
export const disp = (p) => { try { if (S && S.files && S.files.length) { const x = model().short.get(p); if (x) return x; } } catch (e) { /* fall through */ } return basename(p); };
export const agInfo = (id) => ((S && S.review_agents) || []).find((a) => a.id === id);
export const agLabel = (id) => (agInfo(id) && agInfo(id).label) || agName(id);
export const agMark = (id) => `<span class="abadge ${agCls(id)}" title="Reported by ${esc(agLabel(id))}"><i aria-hidden="true"></i>${esc(agName(id))}</span>`;
/* ------------------------------------------------------------------ state */
export let S = null;            // latest server state
export let inbox = null;        // {authored, review_requested, errors}
export let inboxLoading = false;
export let uiv = 0;             // bumped on any UI change
export let connErr = null;
export const ui = {};
export const commitCache = new Map(); // sha -> {loading, data, error}
export let theme = okTheme(qs.get('theme') || (() => { try { return localStorage.getItem('vpr-theme') || ''; } catch (e) { return ''; } })());
export let showTimeline = (() => { try { return localStorage.getItem('vpr-timeline') === '1'; } catch (e) { return false; } })();
export let colorBy = 'risk', showRel = true;
export let legendOpen = null;   // null = default by width; session memory only
export let sumOpen = false;     // diff-view file summary expanded? (session memory)
export let sessionData = null;  // GET /api/session
export const prStores = new Map(); // pr url -> {explain, ask, seen, reviewed(Map path->hunk hash)}; memory only, survives switching PRs
export function prStore(url) { if (!prStores.has(url)) prStores.set(url, { explain: new Map(), ask: [], seen: new Set(), dismissed: new Set(), patDone: new Set(), reviewed: null, persisted: false }); return prStores.get(url); }

export function resetUi() {
  Object.assign(ui, {
    sel: { type: 'pr' }, tab: readTab(), focus: null, diff: null, search: '', commit: null,
    collapseDefault: null, override: new Map(), dismissed: new Set(), pending: new Map(), rvT0: new Map(), rvSel: null, rvFilter: 'all', fEdit: null,
    drawer: false, panelTop: true, diffLimit: 3000, watchDismissed: null, searchIdx: 0, reviewed: new Set(), seen: new Set(), restored: false, boundUrl: null, jump: null, // reviewed/seen: persisted per PR by persist.js (localStorage, optional)
    sinceMode: false, explain: new Map(), noiseOpen: new Set(), openThreads: new Set(), peek: new Set(), fileThr: new Set(), listFold: new Set(), clampOpen: new Set(), folds: new Set(), noteEdit: null, pop: null, patOpen: false, curHunk: null, resetArm: false, draftDelArm: false, clearArm: false, icBusy: false, patDone: new Set(), pipeOpen: new Set(), pipeShow: {}, pipeTouched: false,
    ask: { open: false, items: [], drawer: true },
  });
  const s = $('search'); if (s) s.value = '';
}
resetUi();
// ui.js registers refresh() here (keeps this module free of imports from the UI layer)
export const hooks = { refresh: () => {} };
// right-sidebar tab (overview | timeline | review): remembered for this browser session
export const TAB_KEY = 'vpr-side-tab';
export function readTab() { try { const v = sessionStorage.getItem(TAB_KEY); return v === 'timeline' || v === 'review' ? v : 'overview'; } catch (e) { return 'overview'; } }
export function setTab(t) { ui.tab = t; try { sessionStorage.setItem(TAB_KEY, t); } catch (e) { /* no storage: this page only */ } }
export const bump = () => { uiv++; hooks.refresh(); };

/* round 9: dyslexia mode. The setting lives in state.config (config.toml); the page reads it from every state. */
export const easyOn = () => !!(S && S.config && S.config.dyslexia_mode);
export const modeTag = (on) => (on ? 'easy' : 'normal');

// derived fields are attached to EVERY new state object (polls and SSE swap S wholesale)
// Findings of all agents are merged into "cards": findings that agree (agreed_by, same path, ranges within 3 lines) share one card,
// the higher-severity one is the primary and the other agents' texts are kept collapsed under it.
export function agreed_kind(members) {
  if (members.length < 2) return null;
  const given = members.map((x) => x.agreement).filter((v) => v === 'same_issue' || v === 'same_spot');
  if (given.includes('same_spot')) return 'same_spot';
  if (given.length) return 'same_issue';
  const ix = members.map((x) => SEV.indexOf(x.severity));
  return Math.max(...ix) - Math.min(...ix) <= 1 ? 'same_issue' : 'same_spot';
}
export function annotate(st) {
  if (!st.reviews || typeof st.reviews !== 'object') st.reviews = {};
  const rv = st.reviews;
  if (!Array.isArray(st.review_agents) || !st.review_agents.length) st.review_agents = Object.keys(rv).map((id) => ({ id, label: agName(id), available: true, reason: null }));
  const order = st.review_agents.map((a) => a.id);
  const all = [];
  Object.keys(rv).forEach((a) => {
    const res = rv[a] && rv[a].result;
    if (!res || !Array.isArray(res.findings)) return;
    res.findings.forEach((f, i) => {
      f.agent = f.agent || a; f.id = f.id || `${a}-${i + 1}`; f.side = f.side === 'LEFT' ? 'LEFT' : 'RIGHT';
      if (!(f.line > 0)) { f.line = null; f.end_line = null; } else if (!(f.end_line > f.line)) f.end_line = null;
      f._k = f.id; all.push(f);
    });
  });
  const ai = (a) => { const i = order.indexOf(a); return i < 0 ? 99 : i; };
  all.sort((x, y) => SEV.indexOf(x.severity) - SEV.indexOf(y.severity) || String(x.path).localeCompare(String(y.path)) || (x.line || 0) - (y.line || 0) || ai(x.agent) - ai(y.agent));
  const near = (x, y) => x.line != null && y.line != null && x.line <= (y.end_line || y.line) + 3 && y.line <= (x.end_line || x.line) + 3;
  const used = new Set(), cards = [];
  all.forEach((f) => {
    if (used.has(f)) return;
    used.add(f);
    const members = [f];
    (Array.isArray(f.agreed_by) ? f.agreed_by : []).forEach((a) => {
      const g = all.find((x) => !used.has(x) && x.agent === a && x.path === f.path && near(f, x));
      if (g) { used.add(g); members.push(g); }
    });
    members.sort((x, y) => SEV.indexOf(x.severity) - SEV.indexOf(y.severity) || (y.suggestion ? 1 : 0) - (x.suggestion ? 1 : 0) || ai(x.agent) - ai(y.agent));
    const pf = members[0];
    const sugM = members.find((x) => x.suggestion && typeof x.suggestion.replacement === 'string');
    // agreement: same_issue = both mean the same thing; same_spot = flagged the same lines, maybe for a different reason (severities > 1 step apart).
    // Missing field (older backend): derive from severities.
    const agr = agreed_kind(members);
    const spot = agr === 'same_spot';
    const lo = members[members.length - 1];
    const byAg = members.slice().sort((x, y) => ai(x.agent) - ai(y.agent));
    cards.push({ key: pf.id, _k: pf.id, primary: pf, members: spot ? byAg : members, path: pf.path, line: pf.line, end_line: pf.end_line, side: pf.side, severity: spot ? lo.severity : pf.severity, topSeverity: pf.severity, agreement: agr, agents: [...new Set(members.map((x) => x.agent))], agreed: agr === 'same_issue', sug: sugM ? sugM.suggestion : null });
  });
  cards.sort((x, y) => SEV.indexOf(x.severity) - SEV.indexOf(y.severity)); // stable: same_spot cards sit by their lower severity
  st._all = all; st._cards = cards; st._cardMap = new Map(cards.map((c) => [c.key, c]));
  if (st.pr && Array.isArray(st.pr.threads)) st.pr.threads.forEach((t, i) => { t._i = i; });
}
/* ------------------------------------------------------------------ model */
export let modelCache = { sig: null, m: null };
export function model() {
  if (modelCache.sig === S._sig) return modelCache.m;
  const files = S.files || [];
  const byPath = new Map(files.map((f) => [f.path, f]));
  const graph = S.graph;
  let groups = [], provisional = false;
  const findings = new Map(); // path -> merged finding cards (all agents)
  (S._cards || []).forEach((c) => { if (!findings.has(c.path)) findings.set(c.path, []); findings.get(c.path).push(c); });
  const RK = { high: 0, medium: 1, low: 2, none: 3 };
  const prio = (p) => { const f = byPath.get(p); return [RK[(f.analysis && f.analysis.risk) || 'none'], -((findings.get(p) || []).length), -((f.additions || 0) + (f.deletions || 0))]; };
  const byPrio = (a, b) => { const x = prio(a), y = prio(b); return x[0] - y[0] || x[1] - y[1] || x[2] - y[2] || a.localeCompare(b); };
  if (graph && Array.isArray(graph.groups) && graph.groups.length) {
    const order = graph.review_order || [];
    const gs = graph.groups.slice().sort((a, b) => {
      const ia = order.indexOf(a.id), ib = order.indexOf(b.id);
      return (ia < 0 ? 1e6 : ia) - (ib < 0 ? 1e6 : ib);
    });
    const seen = new Set();
    groups = gs.map((g) => ({ id: g.id, title: g.title, summary: g.summary, order: Array.isArray(g.file_order) ? g.file_order : null, files: (g.files || []).filter((p) => byPath.has(p) && !seen.has(p) && seen.add(p)) }));
    const rest = files.filter((f) => !seen.has(f.path)).map((f) => f.path);
    if (rest.length) groups.push({ id: '_other', title: 'Other', summary: 'Files not assigned to a group.', files: rest });
  } else if (files.length) {
    provisional = true;
    const mp = new Map();
    for (const f of files) { const k = (f.analysis && f.analysis.category) || topDir(f.path); if (!mp.has(k)) mp.set(k, []); mp.get(k).push(f.path); }
    groups = [...mp.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0])).map(([k, fl]) => ({ id: 'p:' + k, title: k, summary: '', files: fl }));
  }
  // in-group order: all-noise files last; then Sonnet's reading order (file_order) if present, else risk
  const allNoise = (p) => (byPath.get(p).noise_ratio || 0) >= 1;
  groups.forEach((g) => {
    const fo = g.order ? new Map(g.order.map((p, i) => [p, i])) : null;
    g.files.sort((a, b) => (allNoise(a) - allNoise(b)) || (fo && (fo.has(a) || fo.has(b)) ? (fo.has(a) ? fo.get(a) : 1e6) - (fo.has(b) ? fo.get(b) : 1e6) : 0) || byPrio(a, b));
  });
  const fileGroup = new Map();
  groups.forEach((g, i) => { g.n = i + 1; g.add = 0; g.del = 0; g.risk = { low: 0, medium: 0, high: 0, none: 0 }; g.files.forEach((p) => { fileGroup.set(p, g); const f = byPath.get(p); g.add += num(f.additions); g.del += num(f.deletions); g.risk[(f.analysis && f.analysis.risk) || 'none']++; }); });
  const rels = ((graph && graph.relationships) || []).filter((r) => byPath.has(r.from) && byPath.has(r.to) && r.from !== r.to);
  const relOut = new Map(), relIn = new Map();
  rels.forEach((r) => { (relOut.get(r.from) || relOut.set(r.from, []).get(r.from)).push(r); (relIn.get(r.to) || relIn.set(r.to, []).get(r.to)).push(r); });
  const order = groups.flatMap((g) => g.files);
  // review accelerators (all optional; null/missing fields just mean "nothing to show")
  const patOf = new Map(), patExemplar = new Map();
  (Array.isArray(S.patterns) ? S.patterns : []).forEach((pt) => {
    if (!pt || !Array.isArray(pt.files)) return;
    pt.files.forEach((p) => { if (byPath.has(p) && !patOf.has(p)) patOf.set(p, pt); });
    if (pt.exemplar && byPath.has(pt.exemplar)) patExemplar.set(pt.exemplar, pt);
  });
  const threads = new Map();
  ((S.pr && Array.isArray(S.pr.threads)) ? S.pr.threads : []).forEach((t) => { if (!threads.has(t.path)) threads.set(t.path, []); threads.get(t.path).push(t); });
  const sinceFiles = S.since_review && Array.isArray(S.since_review.files) ? new Set(S.since_review.files.filter((p) => byPath.has(p))) : null;
  const dc = S.description_check;
  const dcN = { unmentioned: dc ? (dc.unmentioned || []).length : 0, not_found: dc ? (dc.claims || []).filter((c) => c.status === 'not_found').length : 0, partial: dc ? (dc.claims || []).filter((c) => c.status === 'partial').length : 0 };
  const unmatched = dcN.unmentioned + dcN.not_found + dcN.partial;
  const unmatchedText = [dcN.unmentioned ? `${dcN.unmentioned} not in description` : '', dcN.not_found ? `${dcN.not_found} claim${dcN.not_found > 1 ? 's' : ''} not found` : '', dcN.partial ? `${dcN.partial} partial` : ''].filter(Boolean).join(' \u00b7 ');
  const short = shortNames(files.map((f) => f.path));
  const codeF = files.filter((f) => fKind(f) === 'code'), untestedN = codeF.filter((f) => f.untested).length;
  const untestedMany = codeF.length > 0 && untestedN / codeF.length > 0.4 ? untestedN : 0;
  // large PR: expand the first group + groups that need attention, in review order, up to ~40 file nodes
  let expanded = null;
  if (!provisional && files.length > 60) {
    expanded = new Set(); let tot = 0;
    groups.forEach((g, i) => {
      const nt = g.files.length || 1;
      const need = i === 0 || g.risk.high / nt > 0.3 || g.files.some((p) => findings.has(p));
      if (need && (tot + g.files.length <= 40 || (tot === 0 && g.files.length <= 60))) { expanded.add(g.id); tot += g.files.length; }
    });
  }
  const m = { dcN, short, untestedMany, untestedN, expanded, files, byPath, groups, provisional, fileGroup, rels, relOut, relIn, order, findings, groupById: new Map(groups.map((g) => [g.id, g])), patOf, patExemplar, threads, sinceFiles, unmatched, unmatchedText };
  modelCache = { sig: S._sig, m };
  return m;
}
export const unresolved = (m, p) => (m.threads.get(p) || []).filter((t) => !t.resolved).length;
// review time estimate (minutes): non-noise changed lines x kind weight x risk weight / 40 lines per minute
export const KIND_W = { code: 1, test: 0.5, docs: 0.35, config: 0.5, generated: 0, asset: 0, other: 0.5 };
export function estMin(f) {
  if (f._fr === undefined) {
    let tot = 0, real = 0;
    for (const hk of f.hunks || []) for (const l of hk.lines || []) { if (l.kind !== 'add' && l.kind !== 'del') continue; tot++; if (!l.noise && !hk.noise) real++; }
    f._fr = tot ? real / tot : 1 - Math.min(1, f.noise_ratio || 0);
  }
  const pt = model().patOf.get(f.path);
  const pw = pt && pt.files.length > 1 && pt.exemplar !== f.path ? 0.15 : 1;
  const lines = ((f.additions || 0) + (f.deletions || 0)) * f._fr * pw;
  const r = fRisk(f);
  return (lines * (KIND_W[fKind(f)] ?? 0.5) * (r === 'high' ? 1.5 : r === 'medium' ? 1.2 : 1)) / 40;
}
export const noteStore = new Map(); // pr url -> [{id, path, line, side, commit, quote, text, head}] (memory; persist.js mirrors it to localStorage)
export const notesNow = () => { const u = S && S.pr ? S.pr.url : ''; if (!noteStore.has(u)) noteStore.set(u, []); return noteStore.get(u); };
export let noteSeq = 1;
export const worstRisk = (g) => (g.risk.high ? 'high' : g.risk.medium ? 'medium' : g.risk.low ? 'low' : 'none');
export const fKind = (f) => (f.analysis && f.analysis.kind) || guessKind(f.path);
export const fRisk = (f) => (f.analysis && f.analysis.risk) || 'none';
export const openFindings = (m, path) => (m.findings.get(path) || []).filter((f) => !ui.dismissed.has(f._k));
export function isCollapsed(m, gid) {
  if (ui.override.has(gid)) return ui.override.get(gid);
  if (ui.collapseDefault !== null) return ui.collapseDefault;
  const n = m.files.length;
  if (m.provisional || n <= 30) return n > 60;
  // large PR: only groups that need attention start expanded
  if (!m.groupById.get(gid)) return true;
  return !(m.expanded && m.expanded.has(gid));
}
export function allCommits() {
  const l = (S.pr && S.pr.commits_list) || [];
  const nw = ((S.watch && S.watch.new_commits) || []).filter((c) => !l.some((x) => x.sha === c.sha)).map((c) => ({ ...c, _new: true }));
  return l.concat(nw);
}
export function commitFiles(c) {
  if (!c) return null;
  if (c.files) return c.files;
  const cc = commitCache.get(c.sha);
  if (cc && cc.data) return cc.data.files.map((f) => f.path);
  return null;
}
export function commitSet() {
  if (!ui.commit) return null;
  const c = allCommits().find((x) => x.sha === ui.commit);
  const f = commitFiles(c);
  return f ? new Set(f) : null;
}
export function sinceSet(m) { return ui.sinceMode && m.sinceFiles ? m.sinceFiles : null; }
export function searchSet(m) {
  const q = ui.search.trim().toLowerCase();
  if (!q) return null;
  const set = new Set();
  m.files.forEach((f) => { if (f.path.toLowerCase().includes(q) || (f.analysis && ((f.analysis.summary || '').toLowerCase().includes(q) || (f.analysis.category || '').toLowerCase().includes(q)))) set.add(f.path); });
  return set;
}
export const reviewedOf = (g) => g.files.filter((p) => ui.reviewed.has(p)).length;
// since-your-review mode limits j/k to the files that changed since the reviewer's last review
export function sinceList(l) { const sv = sinceSet(model()); return sv ? l.filter((p) => sv.has(p)) : l; }
export const curPath = () => (ui.diff ? ui.diff.path : ui.sel.type === 'file' ? ui.sel.path : null);

/* AI review (several agents): run, copy, notes */
export const isBb = () => !!(S && S.pr && S.pr.provider === 'bitbucket');
export const agAvail = (id) => { const a = agInfo(id); return !a || a.available !== false; };
export const agStatus = (id) => { const r = S && S.reviews && S.reviews[id]; const sv = r ? r.status : 'idle'; return sv !== 'running' && ui.pending.has(id) ? 'running' : sv; };
// merged cards (what the list shows), optionally only those an agent took part in
export const cardsOf = (agent) => (S._cards || []).filter((c) => !agent || c.agents.includes(agent));
export const openCards = () => cardsOf(null).filter((c) => !isDis(c));
export const isDis = (c) => ui.dismissed.has(c.key);
export const noteOf = (c) => notesNow().find((n) => n.src === c.key);
export const setMOCK = (v) => { MOCK = v; return v; };
export const setS = (v) => { S = v; return v; };
export const setInbox = (v) => { inbox = v; return v; };
export const setInboxLoading = (v) => { inboxLoading = v; return v; };
export const setConnErr = (v) => { connErr = v; return v; };
export const setTheme = (v) => { theme = v; return v; };
export const setShowTimeline = (v) => { showTimeline = v; return v; };
export const setColorBy = (v) => { colorBy = v; return v; };
export const setShowRel = (v) => { showRel = v; return v; };
export const setLegendOpen = (v) => { legendOpen = v; return v; };
export const setSumOpen = (v) => { sumOpen = v; return v; };
export const setSessionData = (v) => { sessionData = v; return v; };

// ES imports are read-only: other modules change shared state through these
export const bumpUiv = () => { uiv++; };
export const nextNoteSeq = () => noteSeq++;
export const seedNoteSeq = (n) => { if (n >= noteSeq) noteSeq = n + 1; };
// a new private note; `head` = the PR head commit it was written against (anchors may move when the PR gets new commits)
export const mkNote = (o) => ({ id: nextNoteSeq(), commit: null, quote: '', ...o, head: (S && S.pr && S.pr.head_sha) || null });
// map / list view of the stage: remembered; default Map from 1100px wide, List below
export const VIEW_KEY = 'vpr-view';
export const viewMode = () => { let v = null; try { v = localStorage.getItem(VIEW_KEY); } catch (e) { /* no storage */ } return v === 'map' || v === 'list' ? v : window.innerWidth >= 1100 ? 'map' : 'list'; };
export const setViewMode = (v) => { try { localStorage.setItem(VIEW_KEY, v); } catch (e) { /* no storage */ } return v; };

// link context for rendered markdown: relative links resolve against `base` (the file's path, '' for PR-level text)
export function linkCtx(base) {
  if (!S || !S.pr) return null;
  const pr = S.pr;
  return { base: base || '', has: (p) => (S.files || []).some((f) => f.path === p), blob: (p) => blobUrl(pr.url, pr.provider, pr.head_sha, p, pr.head_repo) };
}
