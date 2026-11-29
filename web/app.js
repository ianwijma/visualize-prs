/* vpr frontend — plain JS, no build step. See docs/SPEC.md for the State contract. */
(() => {
'use strict';

/* ------------------------------------------------------------------ helpers */
const $ = (id) => document.getElementById(id);
const qs = new URLSearchParams(location.search);
let MOCK = qs.get('mock'); // dev fixtures only ('1' | 'big' | 'real' | 'progress' | 'watch' | 'idle' | 'evil' | null); probed at boot, cleared when /assets/dev is not embedded
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const basename = (p) => p.split('/').pop();
const safeUrl = (u) => (/^https?:\/\//i.test(String(u || '').trim()) ? String(u).trim() : '#'); // never emit javascript:/data: hrefs
const THEMES = ['', 'light', 'dark'];
const okTheme = (t) => (THEMES.includes(t) ? t : '');
const STALE_MSG = 'This PR is no longer active in vpr (another PR was opened). Reload the page.';
const crGlyph = '<span class="cr" title="carriage return (CRLF line ending)">\u240d</span>';
const lineText = (l) => { const t = String(l.text ?? ''); return l.cr && !t.endsWith('\r') ? t + '\r' : t; }; // CR kept in the text or flagged as cr:true
const escLine = (t) => esc(t).replace(/\r/g, crGlyph);
const disp = (p) => { try { if (S && S.files && S.files.length) { const x = model().short.get(p); if (x) return x; } } catch (e) { /* fall through */ } return basename(p); };
const BOT_RE = /(\[bot\]|-bot|bot)$|codspeed|^(github-actions|renovate|coderabbitai|vercel|netlify|codecov|sonarcloud|sonarqubecloud|snyk-bot|linear)$/i;
const isBot = (a) => BOT_RE.test(String(a || '').trim());
const stripMd = (t) => String(t || '').replace(/```[\s\S]*?```/g, ' ').replace(/<[^>]+>/g, ' ').replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+\.)\s+/gm, '').replace(/(\*\*|__|~~|[*_`])/g, '').replace(/\s+/g, ' ').trim();
const dirname = (p) => (p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '');
const num = (x) => (Number.isFinite(+x) ? +x : 0);
const fmtN = (n) => ((n = num(n)) >= 999500 ? (n / 1e6).toFixed(1).replace(/\.0$/, '') + 'M' : n >= 10000 ? (n / 1000).toFixed(0) + 'k' : n >= 1000 ? (n / 1000).toFixed(1) + 'k' : String(n));
const cv = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
const KINDS = ['code', 'test', 'docs', 'config', 'asset', 'generated', 'other'];
const REL_KINDS = ['imports', 'calls', 'tests', 'configures', 'documents', 'renames', 'related'];
const SHAPES = { code: 'ellipse', test: 'round-diamond', docs: 'round-rectangle', config: 'hexagon', asset: 'round-triangle', generated: 'octagon', other: 'barrel' };
const SEV = ['critical', 'major', 'minor', 'nit'];
const ic = (n, cls) => `<svg class="ic${cls ? ' ' + cls : ''}" aria-hidden="true"><use href="#i-${n}"/></svg>`; // sprite lives in index.html
const AGENT_NAME = { claude: 'Claude', codex: 'Codex' };
const agName = (id) => AGENT_NAME[id] || String(id);
const agInfo = (id) => ((S && S.review_agents) || []).find((a) => a.id === id);
const agLabel = (id) => (agInfo(id) && agInfo(id).label) || agName(id);
const agCls = (id) => 'ag-' + String(id).replace(/[^a-z0-9_-]/gi, '');
const agMark = (id) => `<span class="abadge ${agCls(id)}" title="Reported by ${esc(agLabel(id))}"><i aria-hidden="true"></i>${esc(agName(id))}</span>`;
const worstSev = (fl) => SEV.find((s) => (fl || []).some((f) => f.severity === s)) || null;
const stripTicks = (t) => String(t || '').replace(/`/g, '');
const RB = 'role="button" tabindex="0"'; // clickable non-button rows: focusable, Enter/Space activates (global keydown)

function ago(iso) {
  if (!iso) return '';
  const t = Date.parse(iso);
  if (isNaN(t)) return '';
  const s = Math.max(0, (Date.now() - t) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return Math.floor(s / 60) + 'm ago';
  if (s < 86400) return Math.floor(s / 3600) + 'h ago';
  if (s < 2592000) return Math.floor(s / 86400) + 'd ago';
  if (s < 31536000) return Math.floor(s / 2592000) + 'mo ago';
  return Math.floor(s / 31536000) + 'y ago';
}
function dt(iso) { const d = new Date(iso); return isNaN(d) ? '' : d.toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }); }

const PURIFY = {
  USE_PROFILES: { html: true }, // no svg / mathml
  FORBID_TAGS: ['style', 'form', 'input', 'button', 'textarea', 'select', 'option', 'iframe', 'frame', 'frameset', 'object', 'embed', 'video', 'audio', 'source', 'track', 'picture', 'dialog', 'link', 'meta', 'base'],
  FORBID_ATTR: ['style', 'id', 'name', 'class', 'popover', 'autofocus', 'contenteditable', 'tabindex', 'accesskey', 'srcset', 'form', 'formaction'],
  ALLOW_DATA_ATTR: false, // data-act / data-url would otherwise let untrusted markdown drive our delegated click handler
  SANITIZE_NAMED_PROPS: true,
  ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|#)/i,
  RETURN_DOM_FRAGMENT: true,
};
if (window.DOMPurify) {
  DOMPurify.addHook('afterSanitizeAttributes', (n) => {
    if (n.tagName === 'A') {
      const h = n.getAttribute('href') || '';
      if (/^(https?:|mailto:)/i.test(h)) { n.setAttribute('target', '_blank'); n.setAttribute('rel', 'noopener noreferrer'); }
      else if (!h.startsWith('#')) n.removeAttribute('href');
    }
  });
}
// CSP is img-src 'self' data: so remote images cannot load: show them as a link instead
function noRemoteImages(frag) {
  frag.querySelectorAll('img').forEach((img) => {
    const alt = (img.getAttribute('alt') || '').trim(), src = img.getAttribute('src') || '';
    const label = '[image' + (alt ? ': ' + alt : '') + ']';
    let el;
    if (/^https?:\/\//i.test(src)) { el = document.createElement('a'); el.setAttribute('href', src); el.setAttribute('target', '_blank'); el.setAttribute('rel', 'noopener noreferrer'); }
    else el = document.createElement('span');
    el.className = 'imglnk';
    const tpl = document.createElement('template'); tpl.innerHTML = ic('image');
    el.appendChild(tpl.content.firstChild); el.appendChild(document.createTextNode(label));
    img.replaceWith(el);
  });
}
function md(t) {
  if (!t) return '';
  try {
    const frag = DOMPurify.sanitize(marked.parse(String(t), { gfm: true, breaks: false }), PURIFY);
    noRemoteImages(frag);
    const d = document.createElement('div'); d.appendChild(frag);
    return d.innerHTML;
  } catch (e) { return '<p>' + esc(t) + '</p>'; }
}
// inline markdown (code spans, bold, links) for one-line AI text; same sanitizer as md()
function mdi(t) {
  if (!t) return '';
  try {
    const frag = DOMPurify.sanitize(marked.parseInline(String(t), { gfm: true }), PURIFY);
    noRemoteImages(frag);
    const d = document.createElement('span'); d.appendChild(frag);
    return d.innerHTML;
  } catch (e) { return esc(t); }
}
function toast(msg, err) {
  const box = $('toasts');
  const last = box.lastElementChild;
  if (last && last.textContent === msg && last.classList.contains('err') === !!err) { clearTimeout(last._t); last._t = setTimeout(() => last.remove(), err ? 6000 : 2200); return; } // identical consecutive: refresh, don't stack
  const el = document.createElement('div');
  el.className = 'toast' + (err ? ' err' : '');
  el.setAttribute('role', err ? 'alert' : 'status');
  el.textContent = msg;
  box.appendChild(el);
  while (box.children.length > 2) box.firstElementChild.remove();
  el._t = setTimeout(() => el.remove(), err ? 6000 : 2200);
}
function copyText(t) {
  const done = () => toast('Copied to clipboard');
  if (navigator.clipboard && window.isSecureContext) navigator.clipboard.writeText(t).then(done, () => fallback());
  else fallback();
  function fallback() {
    const ta = document.createElement('textarea'); ta.value = t; ta.style.position = 'fixed'; ta.style.opacity = '0';
    document.body.appendChild(ta); ta.select();
    try { document.execCommand('copy'); done(); } catch (e) { toast('Copy failed', true); }
    ta.remove();
  }
}
function guessKind(p) {
  const l = p.toLowerCase();
  if (/(^|\/)(tests?|__tests__|spec|e2e)\//.test(l) || /\.(test|spec)\.[a-z]+$/.test(l)) return 'test';
  if (/\.(md|mdx|rst|txt|adoc)$/.test(l)) return 'docs';
  if (/(package-lock\.json|yarn\.lock|cargo\.lock|pnpm-lock\.yaml|\.min\.js)$/.test(l)) return 'generated';
  if (/\.(png|jpe?g|gif|svg|ico|webp|pdf|woff2?)$/.test(l)) return 'asset';
  if (/\.(ya?ml|json|toml|ini|cfg|env|conf)$/.test(l) || /(^|\/)(dockerfile|makefile|\.github)/.test(l)) return 'config';
  return 'code';
}
const topDir = (p) => (p.includes('/') ? p.split('/')[0] : '(root)');

/* ------------------------------------------------------------------ state */
let S = null;            // latest server state
let inbox = null;        // {authored, review_requested, errors}
let inboxLoading = false;
let uiv = 0;             // bumped on any UI change
let connErr = null;
const ui = {};
const commitCache = new Map(); // sha -> {loading, data, error}
let theme = okTheme(qs.get('theme') || (() => { try { return localStorage.getItem('vpr-theme') || ''; } catch (e) { return ''; } })());
let showTimeline = (() => { try { return localStorage.getItem('vpr-timeline') === '1'; } catch (e) { return false; } })();
let colorBy = 'risk', showRel = true;
let legendOpen = null;   // null = default by width; session memory only
let sumOpen = false;     // diff-view file summary expanded? (session memory)
let sessionData = null;  // GET /api/session
const prStores = new Map(); // pr url -> {explain, ask, seen, reviewed(Map path->hunk hash)}; memory only, survives switching PRs
function prStore(url) { if (!prStores.has(url)) prStores.set(url, { explain: new Map(), ask: [], seen: new Set(), dismissed: new Set(), reviewed: null }); return prStores.get(url); }

function resetUi() {
  Object.assign(ui, {
    sel: { type: 'pr' }, tab: 'overview', focus: null, diff: null, search: '', commit: null,
    collapseDefault: null, override: new Map(), dismissed: new Set(), pending: new Map(), rvT0: new Map(), rvSel: null, rvFilter: 'all', fEdit: null,
    drawer: false, panelTop: true, diffLimit: 3000, watchDismissed: null, searchIdx: 0, reviewed: new Set(), seen: new Set(), restored: false, boundUrl: null, jump: null, // reviewed/seen: in memory only, by design (no storage)
    sinceMode: false, explain: new Map(), noiseOpen: new Set(), openThreads: new Set(), folds: new Set(), noteEdit: null, pop: null, patOpen: false,
    ask: { open: false, items: [], drawer: true },
  });
  const s = $('search'); if (s) s.value = '';
}
resetUi();
const bump = () => { uiv++; refresh(); };

/* ------------------------------------------------------------------ API (real + mock) */
const mock = { base: null, inboxData: null, mode: MOCK, t0: performance.now(), gen: 1, rv: null, watchNew: null, url: null, prog: MOCK === 'progress', analysed: new Set(), visited: [] };

function errText(t, status) {
  t = String(t || '');
  try { const j = JSON.parse(t); if (j && j.error) t = String(j.error); } catch (e) { /* not json */ }
  return (t || 'HTTP ' + status).slice(0, 400);
}
async function jget(url) {
  const r = await fetch(url, { cache: 'no-store' });
  if (!r.ok) { const e = new Error(errText(await r.text().catch(() => ''), r.status)); e.status = r.status; throw e; }
  return r.json();
}
// requests are pinned to the PR this client shows; the server answers 404/409 when another PR has become active
const curPr = () => (S && S.pr ? S.pr.url : '');
function staleErr(status, text) { const e = new Error(status === 404 || status === 409 ? STALE_MSG : errText(text, status)); e.status = status; return e; }
async function mockBase() {
  if (!mock.base) mock.base = await jget({ big: '/assets/dev/sample-state-big.json', evil: '/assets/dev/sample-state-evil.json', real: '/assets/dev/real-state.json', review: '/assets/dev/real-state-review.json', realbig: '/assets/dev/real-state-big.json', realmove: '/assets/dev/real-state-move.json', tiny: '/assets/dev/tiny-state.json', tiny3: '/assets/dev/tiny3-state.json', dups: '/assets/dev/dups-state.json' }[mock.mode] || '/assets/dev/sample-state.json');
  return mock.base;
}
async function mockState() {
  const base = await mockBase();
  const st = JSON.parse(JSON.stringify(base));
  st.generation = mock.gen;
  if (mock.url && st.pr) { st.pr.url = mock.url; const mm = /\/([^/]+)\/([^/]+)\/pull\/(\d+)/.exec(mock.url); if (mm) { st.pr.number = +mm[3]; if (mock.url !== base.pr.url) st.pr.title = base.pr.title + ' (' + mm[2] + ')'; } }
  mockReviews(st, base);
  st.review_estimate = { claude: { input_chars: 41000 + 900 * st.files.length, est_cost_usd: 0.4 }, codex: { input_chars: 41000 + 900 * st.files.length, est_cost_usd: null } };
  if (mock.mode === 'idle') return { stage: 'idle', generation: mock.gen, progress: { done: 0, total: 0, message: '' }, error: null, pr: null, files: [], graph: null, reviews: idleReviews(), review_agents: AGENTS_DEFAULT, stats: { ai_calls: 0, cost_usd: 0, elapsed_ms: 0 } };
  if (mock.mode === 'empty') { st.files = []; st.graph = null; st.pr.commits_list = []; st.pr.additions = 0; st.pr.deletions = 0; st.pr.threads = []; st.patterns = []; st.since_review = null; st.description_check = null; st.reviews = idleReviews(); }
  if (mock.mode === 'noai') { st.files.forEach((f) => { f.analysis = null; }); st.graph = null; st.error = 'claude CLI not found; showing the deterministic grouping only'; st.reviews = idleReviews(); st.description_check = null; }
  if (mock.mode === 'watch') {
    if (!mock.watchNew) mock.watchNew = await jget('/assets/dev/sample-watch.json');
    st.watch = { head_sha: base.watch.head_sha, latest_head_sha: mock.watchNew[mock.watchNew.length - 1].sha, new_commits: mock.watchNew, checked_at: new Date().toISOString() };
  }
  if (mock.prog) {
    const t = performance.now() - mock.t0;
    if (t >= 6000) { mock.prog = false; if (st.pr) mock.analysed.add(st.pr.url); }
    const n = st.files.length;
    st.stats = { ai_calls: 0, cost_usd: 0, elapsed_ms: t };
    if (t < 900) { st.stage = 'fetching'; st.pr = null; st.files = []; st.graph = null; st.progress = { done: 0, total: 0, message: 'Fetching PR from GitHub…' }; }
    else if (t < 4200) {
      const k = Math.floor(((t - 900) / 3300) * n);
      st.stage = 'categorizing'; st.graph = null; st.pr.commits_list = [];
      st.files.forEach((f, i) => { if (i >= k) f.analysis = null; });
      st.progress = { done: k, total: n, message: `Categorizing files with Haiku (${k}/${n})` };
    } else if (t < 6000) {
      st.stage = 'relating'; st.graph = null; st.progress = { done: n, total: n, message: 'Relating files and grouping with Sonnet…' };
    }
    st.reviews = idleReviews();
  }
  if (!mock.prog && st.pr) mock.analysed.add(st.pr.url);
  return st;
}

/* mock review layer: ?review=idle|running|error picks the starting state; POST /api/review makes the selected agents finish at different times */
const AGENTS_DEFAULT = [{ id: 'claude', label: 'Claude Opus', available: true, reason: null }, { id: 'codex', label: 'Codex', available: true, reason: null }];
const idleReview = () => ({ status: 'idle', error: null, model: null, duration_ms: null, cost_usd: null, tokens: null, result: null });
const idleReviews = () => ({ claude: idleReview(), codex: idleReview() });
function legacyReviews(base) { // fixtures that still carry the single-agent `review` key
  if (base.reviews) return base;
  const r = base.review || idleReview();
  const claude = { ...idleReview(), ...r, model: 'opus', duration_ms: r.status === 'done' ? 60481 : null, cost_usd: r.status === 'done' ? 0.25 : null };
  if (claude.result) claude.result = { ...claude.result, findings: (claude.result.findings || []).map((f, i) => ({ id: 'claude-' + (i + 1), agent: 'claude', end_line: null, side: 'RIGHT', suggestion: null, agreed_by: [], ...f })) };
  base.reviews = { claude, codex: idleReview() };
  base.review_agents = [{ id: 'claude', label: 'Claude Opus', available: true, reason: null }, { id: 'codex', label: 'Codex', available: false, reason: 'codex was not found on PATH' }];
  delete base.review;
  return base;
}
const mockDelay = { claude: 3000, codex: 7000 };
function mockInit() {
  if (mock.rv) return;
  const q = qs.get('review');
  mock.rv = {};
  ['claude', 'codex'].forEach((a) => { mock.rv[a] = q === 'idle' ? { ph: 'idle', run: 0 } : q === 'running' ? { ph: 'run', run: 1, t0: performance.now(), dur: Infinity } : { ph: 'final', run: 1 }; });
}
function mockAgentState(a, base) {
  mockInit();
  const m = mock.rv[a], fin = base.reviews[a] || idleReview();
  if (m.ph === 'run' && performance.now() - m.t0 >= m.dur) m.ph = 'final';
  if (m.ph === 'idle') return idleReview();
  if (m.ph === 'run') return { ...idleReview(), status: 'running', run: m.run || 1 };
  if (qs.get('review') === 'error' && a === 'codex') return { ...idleReview(), status: 'error', error: 'codex exited with status 1: stream disconnected before completion: error sending request for url (https://api.openai.com/v1/responses)', duration_ms: 12310 };
  return (m.run || 1) > 1 ? mockRerun(a, fin, m.run) : fin;
}
// a re-run returns different findings (the first one is gone, a new one appears) under new-style ids, like the real backend
function mockRerun(a, fin, run) {
  const r = JSON.parse(JSON.stringify(fin)); r.run = run;
  if (!r.result) return r;
  const fl = (r.result.findings || []).slice(1);
  const base = fl[0] || { path: 'src/auth/session.ts' };
  fl.push({ agent: a, path: base.path, line: 20, end_line: null, side: 'RIGHT', severity: 'major', title: `New after re-run ${run}: refresh error is swallowed`, body: 'This finding only exists in the latest run of this agent, so it must be visible even if an older finding was dismissed.', suggestion: null, agreed_by: [] });
  fl.forEach((f, i) => { f.id = `${a}-r${run}-${i + 1}`; f.agreed_by = []; delete f.agreement; });
  r.result.findings = fl;
  return r;
}
function mockReviews(st, base) {
  legacyReviews(st); st.review_agents = st.review_agents || AGENTS_DEFAULT;
  const b = legacyReviews(JSON.parse(JSON.stringify(base)));
  st.reviews = {};
  Object.keys(b.reviews).forEach((a) => { st.reviews[a] = JSON.parse(JSON.stringify(mockAgentState(a, b))); });
  st.review_agents = b.review_agents || AGENTS_DEFAULT;
  if (mock.mode === 'idle') st.reviews = idleReviews();
}
function mockRun(agents) {
  mockInit();
  (agents && agents.length ? agents : ['claude', 'codex']).forEach((a) => { const inf = (mock.base && legacyReviews(mock.base).review_agents || AGENTS_DEFAULT).find((x) => x.id === a); if (inf && !inf.available) return; mock.rv[a] = { ph: 'run', run: ((mock.rv[a] && mock.rv[a].run) || 0) + 1, t0: performance.now(), dur: mockDelay[a] || 4000 }; });
}
function mockReviewStatus() {
  mockInit();
  const v = Object.values(mock.rv);
  return v.some((x) => x.ph === 'run') ? 'running' : v.every((x) => x.ph === 'idle') ? 'idle' : qs.get('review') === 'error' ? 'error' : 'done';
}
function mockSession() {
  const base = mock.base && mock.base.pr;
  const list = [];
  mock.visited.forEach((url) => {
    const mm = /github\.com\/([^/]+\/[^/]+)\/pull\/(\d+)/.exec(url) || [];
    const cur = url === mock.url || (!mock.url && base && url === base.url);
    list.push({ url, title: (base ? base.title : 'PR') + (mm[2] ? ' #' + mm[2] : ''), number: +mm[2] || (base && base.number) || 0, repo: mm[1] || 'acme/web-platform', provider: 'github', stage: mock.analysed.has(url) ? 'ready' : 'categorizing', review_status: cur ? mockReviewStatus() : 'idle', files: mock.base ? mock.base.files.length : 0, additions: base ? base.additions : 0, deletions: base ? base.deletions : 0 });
  });
  return list;
}
// Each tab pins itself to the PR it shows: state / events requests carry ?pr=<url>, so another tab opening a different PR cannot hijack this one.
let pin = null, foreign = null; // pin: url this tab shows; foreign: {url} another window opened (banner)
const sameLabel = (a, b) => String(prLabel(a)).toLowerCase() === String(prLabel(b)).toLowerCase();
const scoped = (path) => (pin ? path + '?pr=' + encodeURIComponent(pin) : path);
async function getState() { return MOCK ? mockState() : jget(scoped('/api/state')); }
async function getFile(path) { // GET /api/file?pr=&path= -> {path, content, truncated}
  if (MOCK) {
    await mockBase(); await new Promise((r) => setTimeout(r, 300));
    const c = mock.base._head && mock.base._head[path];
    if (typeof c !== 'string') { const e = new Error('file not available'); e.status = 404; throw e; }
    return { path, content: c, truncated: false };
  }
  return jget('/api/file?pr=' + encodeURIComponent(curPr()) + '&path=' + encodeURIComponent(path));
}
async function getInbox() {
  if (MOCK) { if (!mock.inboxData) { mock.inboxData = await jget('/assets/dev/sample-inbox.json'); if (MOCK === 'evil') { const x = '<img src=x onerror=alert(1)>"\'<style>*{display:none}</style>'; [...mock.inboxData.authored, ...mock.inboxData.review_requested].forEach((p, i) => { if (i % 2 === 0) { p.title = x + p.title; p.author = x; p.repo = x; } }); mock.inboxData.errors = [x]; } } await new Promise((r) => setTimeout(r, 250)); return mock.inboxData; }
  return jget('/api/inbox');
}
async function getSession() {
  if (MOCK) { if (!mock.visited.length && mock.base && mock.base.pr) mock.visited.push(mock.base.pr.url); return mockSession(); }
  try { const j = await jget('/api/session'); return Array.isArray(j) ? j : (j && j.session) || []; } catch (e) { return null; } // endpoint may not exist (older backend)
}
async function postReview(agents) {
  if (MOCK) { mockRun(agents); return; }
  const body = { pr: curPr() };
  if (agents && agents.length) body.agents = agents;
  const r = await fetch('/api/review', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  if (!r.ok && r.status !== 202) throw staleErr(r.status, await r.text().catch(() => ''));
}
async function postOpen(url, refresh) {
  if (MOCK) {
    if (!mock.visited.includes(url)) mock.visited.push(url);
    if (mock.base && mock.base.pr && !mock.visited.includes(mock.base.pr.url)) mock.visited.unshift(mock.base.pr.url);
    mock.url = url; mock.gen++;
    if (refresh || !mock.analysed.has(url)) { mock.prog = true; mock.t0 = performance.now(); mock.analysed.delete(url); mock.rv = null; }
    return;
  }
  const r = await fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(refresh ? { url, refresh: true } : { url }) });
  if (!r.ok && r.status !== 202) throw new Error(errText(await r.text().catch(() => ''), r.status));
}
async function postAsk(question, scope, history) {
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
async function getCommit(sha) {
  if (MOCK) return jget(`/assets/dev/sample-commit-${sha.slice(0, 7)}.json`);
  const r = await fetch('/api/commit/' + encodeURIComponent(sha) + '?pr=' + encodeURIComponent(curPr()), { cache: 'no-store' });
  if (!r.ok) throw staleErr(r.status, await r.text().catch(() => ''));
  return r.json();
}

/* ------------------------------------------------------------------ polling */
let pollTimer = null, polling = false;
function busy(st) { return !st || ['fetching', 'categorizing', 'relating'].includes(st.stage) || Object.values(st.reviews || {}).some((r) => r && r.status === 'running') || ui.pending.size > 0; }
let sse = null, sseOk = false, ssePin = null;
function stopSse() { if (sse) { try { sse.close(); } catch (e) { /* ignore */ } } sse = null; sseOk = false; }
function resub() { stopSse(); startSse(); schedule(); }
function schedule() {
  clearTimeout(pollTimer);
  pollTimer = setTimeout(poll, sseOk ? 30000 : busy(S) ? 1000 : 10000); // SSE pushes changes; polling is only a safety net then
}
function startSse() {
  if (MOCK || sse || !window.EventSource) return;
  try {
    const es = new EventSource(scoped('/api/events'));
    sse = es; ssePin = pin;
    es.onopen = () => { sseOk = true; };
    es.addEventListener('state', (e) => { if (sse !== es) return; try { sseOk = true; connErr = null; onState(JSON.parse(e.data)); schedule(); } catch (er) { /* ignore malformed event */ } });
    es.onerror = () => { if (sse !== es) return; sseOk = false; schedule(); if (pin) setTimeout(kick, 400); }; // a 404 on the pinned stream shows up as a failed poll: detect a vpr restart quickly
    // EventSource reconnects by itself; meanwhile polling takes over
  } catch (e) { sse = null; sseOk = false; }
}
async function poll() {
  if (polling) return;
  polling = true;
  try { const st = await getState(); connErr = null; onState(st); }
  catch (e) {
    if (pin && e.status === 404) { polling = false; vprRestarted(); return; }
    connErr = String(e.message || e); refresh();
  }
  polling = false;
  schedule();
}
// the pinned PR is gone from the server's session (vpr restarted): back to the landing page with a fresh session list
function vprRestarted() {
  pin = null; foreign = null; pendingOpen = null;
  toast('vpr restarted, the session is empty', true);
  try { const q = new URLSearchParams(location.search); q.delete('pr'); history.replaceState(null, '', q.toString() ? '?' + q : location.pathname); } catch (e) { /* ignore */ }
  sessionData = null; inbox = null; inboxLoading = false;
  ui.landingSeen = false; ui.drawer = false;
  resub();
  onState({ stage: 'idle', generation: ((S && S.generation) || 0) + 1, pr: null, files: [], graph: null, reviews: {}, progress: null, error: null });
  loadSession();
  schedule();
}
function kick() { clearTimeout(pollTimer); poll(); }

// derived fields are attached to EVERY new state object (polls and SSE swap S wholesale)
// Findings of all agents are merged into "cards": findings that agree (agreed_by, same path, ranges within 3 lines) share one card,
// the higher-severity one is the primary and the other agents' texts are kept collapsed under it.
function agreed_kind(members) {
  if (members.length < 2) return null;
  const given = members.map((x) => x.agreement).filter((v) => v === 'same_issue' || v === 'same_spot');
  if (given.includes('same_spot')) return 'same_spot';
  if (given.length) return 'same_issue';
  const ix = members.map((x) => SEV.indexOf(x.severity));
  return Math.max(...ix) - Math.min(...ix) <= 1 ? 'same_issue' : 'same_spot';
}
function annotate(st) {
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
let lastRev = null, firstState = true, lastSessSig = null;
let bootDeep = ['map', 'group', 'file', 'diff', 'commit', 'tab', 'drawer'].some((k) => qs.get(k)); // an explicit deep link wins over the tiny-PR shortcut (boot PR only)
// tiny PRs (<= 3 files, <= 300 changed lines) open straight into the first diff, once per PR per tab
function maybeTinyOpen() {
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
const agRuns = new Map(); // pr url|agent -> {sv, run}
function trackRuns(st) {
  const url = st.pr ? st.pr.url : ''; if (!url) return;
  Object.keys(st.reviews).forEach((a) => {
    const r = st.reviews[a] || {}, sv = r.status || 'idle', run = r.run == null ? null : r.run;
    const k = url + '|' + a, prev = agRuns.get(k);
    agRuns.set(k, { sv, run });
    if (prev && ((sv === 'running' && prev.sv !== 'running') || (run != null && prev.run != null && run !== prev.run))) forgetAgent(a);
  });
}
function forgetAgent(a) {
  const pre = a + '-';
  [...ui.dismissed].forEach((id) => { if (String(id).startsWith(pre)) ui.dismissed.delete(id); });
  notesNow().forEach((n) => { if (n.src && String(n.src).startsWith(pre)) delete n.src; });
  if (ui.fEdit && String(ui.fEdit.key).startsWith(pre)) ui.fEdit = null;
}
const filesKey = (st) => (st.files || []).map((f) => f.path + ':' + f.additions + ':' + f.deletions).join('|');
function onState(st) {
  st.files = st.files || [];
  if (!MOCK && pin && st.pr) {
    if (!sameLabel(st.pr.url, pin)) { // server ignored ?pr= (older backend) or another window switched the PR
      if (!foreign || foreign.url !== st.pr.url) { foreign = { url: st.pr.url }; refresh(); }
      return;
    }
    pin = st.pr.url; if (foreign) { foreign = null; }
  }
  const prevGen = S ? S.generation : null;
  const gen = st.generation;
  // generation bumps caused by other tabs (same PR, same files) must not reset this tab's view
  const sameView = !MOCK && pin && S && S.pr && st.pr && S.pr.url === st.pr.url && ['ready', 'error'].includes(S.stage) && ['ready', 'error'].includes(st.stage) && filesKey(S) === filesKey(st);
  if (S && prevGen !== gen && !sameView) { captureReviewed(); resetUi(); resetGraph(); closeDiffDom(); }
  if (sameView && prevGen !== gen) st.generation = prevGen; // keep the UI-reset key stable
  if (!MOCK && st.pr && !pin) { pin = st.pr.url; if (sse && ssePin !== pin) resub(); }
  annotate(st);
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
        if (eff[a] === 'done') { const c = agCounts(a, st._cards.filter((x) => x.agents.includes(a))); toast(`${agName(a)} review finished: ${c.text}`); }
        else if (eff[a] === 'error') toast(`${agName(a)} review failed`, true);
      });
    }
    lastRev = { k, s: eff };
  }
  st._sig = JSON.stringify([st.stage, st.error, st.pr, st.graph, st.reviews, st.review_agents, st.watch, st.description_check, st.since_review, st.patterns, st.files.map((f) => [f.path, f.status, f.additions, f.deletions, f.analysis, f.binary, f.truncated, f.noise_ratio, f.untested])]);
  const sessSig = st.stage + '|' + Object.values(st.reviews || {}).map((r) => r && r.status).join();
  if (lastSessSig !== null && lastSessSig !== sessSig && !MOCK) loadSession(); // the "This session" list shows stage / review status
  lastSessSig = sessSig;
  S = st;
  bindPr();
  trackRuns(st);
  if (firstState) {
    firstState = false;
    const want = qs.get('pr');
    if (want && !MOCK && (st.stage === 'idle' || (st.pr && st.pr.url.toLowerCase() !== want.toLowerCase()))) autoOpen(want);
  }
  maybeTinyOpen();
  syncUrl();
  maybeNotify();
  refresh();
}
// ?pr= may come from another website: only switch PR (and spend AI calls) for one already in this session, else ask first
let pendingOpen = null, devNotice = '';
async function autoOpen(want) {
  if (!/^https?:\/\//i.test(want)) return;
  const ses = await getSession();
  const norm = (u) => String(u || '').replace(/\/+$/, '').toLowerCase();
  if (ses && ses.some((x) => norm(x.url) === norm(want))) { openPr(want); return; }
  pendingOpen = want; refresh();
}
function prLabel(u) {
  const g = /github\.com\/([^/]+\/[^/]+)\/pull\/(\d+)/.exec(u) || /bitbucket\.org\/([^/]+\/[^/]+)\/pull-requests\/(\d+)/.exec(u);
  return g ? g[1] + '#' + g[2] : u;
}
function syncUrl() {
  if (!S || !S.pr) return;
  const p = new URLSearchParams(location.search);
  if (p.get('pr') === S.pr.url) return;
  p.set('pr', S.pr.url);
  try { history.replaceState(null, '', '?' + p.toString()); } catch (e) { /* ignore */ }
}

/* reviewed marks survive a re-analyze / switching PRs for files whose hunks are unchanged (memory only) */
function hunkHash(f) {
  let h = 5381;
  for (const hk of f.hunks || []) for (const l of hk.lines || []) { const t = l.kind + lineText(l); for (let i = 0; i < t.length; i++) h = ((h * 33) ^ t.charCodeAt(i)) >>> 0; }
  return h + ':' + (f.additions || 0) + ':' + (f.deletions || 0);
}
function captureReviewed() {
  if (!S || !S.pr) return;
  const st = prStore(S.pr.url);
  const map = new Map();
  S.files.forEach((f) => { if (ui.reviewed.has(f.path)) map.set(f.path, hunkHash(f)); });
  st.reviewed = map; // explain / ask / seen are bound by reference in bindPr and never reassigned
}
// bind this PR's in-memory client state (explain results, ask history, seen/reviewed marks) to the UI
function bindPr() {
  if (!S.pr) return;
  if (ui.boundUrl !== S.pr.url) {
    ui.boundUrl = S.pr.url;
    const st = prStore(S.pr.url);
    ui.explain = st.explain; ui.ask.items = st.ask; ui.seen = st.seen; ui.dismissed = st.dismissed; // dismissed finding ids are per PR
  }
  if (!ui.restored && S.files.length) {
    ui.restored = true;
    const st = prStore(S.pr.url);
    if (st.reviewed) S.files.forEach((f) => { if (st.reviewed.get(f.path) === hunkHash(f)) ui.reviewed.add(f.path); });
  }
}
async function openPr(url, force) {
  url = (url || '').trim();
  if (!url) return;
  pendingOpen = null; ui.openErr = null;
  try {
    await postOpen(url, force);
  } catch (e) {
    const msg = String(e.message || e);
    if (ui.drawer || (S && (S.stage === 'idle' || S.stage === 'error') && !(S.files || []).length)) { ui.openErr = msg; renderInbox(); }
    else toast('Could not open PR: ' + msg, true);
    return;
  }
  bootDeep = false; pin = url; foreign = null; resub(); // this tab now follows the PR it just opened
  captureReviewed();
  if (force) prStore(url).explain.clear(); // hunks may have changed: old explanations no longer apply
  resetUi(); resetGraph(); closeDiffDom();
  S = { stage: 'fetching', generation: (S ? S.generation : 0) + 0.5, progress: { done: 0, total: 0, message: 'Starting…' }, error: null, pr: null, files: [], graph: null, review: { status: 'idle' }, _sig: 'x' + Date.now() };
  const p = new URLSearchParams(location.search); p.set('pr', url);
  try { history.replaceState(null, '', '?' + p.toString()); } catch (e) { /* ignore */ }
  document.title = 'vpr';
  refresh();
  kick();
}

/* ------------------------------------------------------------------ model */
let modelCache = { sig: null, m: null };
function model() {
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
  const unmatchedText = [dcN.unmentioned ? `${dcN.unmentioned} unmentioned change${dcN.unmentioned > 1 ? 's' : ''}` : '', dcN.not_found ? `${dcN.not_found} claim${dcN.not_found > 1 ? 's' : ''} not found` : '', dcN.partial ? `${dcN.partial} partial` : ''].filter(Boolean).join(' \u00b7 ');
  const short = new Map();
  { const by = new Map(); files.forEach((f) => { const b = basename(f.path); if (!by.has(b)) by.set(b, []); by.get(b).push(f.path); });
    by.forEach((ps, b) => { if (ps.length === 1) { short.set(ps[0], b); return; }
      ps.forEach((p) => { const seg = p.split('/'); let k = 1; while (k < seg.length && ps.some((q) => q !== p && q.split('/').slice(-k).join('/') === seg.slice(-k).join('/'))) k++; short.set(p, seg.slice(-k).join('/')); }); }); }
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
  const m = { short, untestedMany, untestedN, expanded, files, byPath, groups, provisional, fileGroup, rels, relOut, relIn, order, findings, groupById: new Map(groups.map((g) => [g.id, g])), patOf, patExemplar, threads, sinceFiles, unmatched, unmatchedText };
  modelCache = { sig: S._sig, m };
  return m;
}
const unresolved = (m, p) => (m.threads.get(p) || []).filter((t) => !t.resolved).length;
// review time estimate (minutes): non-noise changed lines x kind weight x risk weight / 40 lines per minute
const KIND_W = { code: 1, test: 0.5, docs: 0.35, config: 0.5, generated: 0, asset: 0, other: 0.5 };
function estMin(f) {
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
function fmtMin(x) { return x < 0.5 ? '<1 min' : x < 90 ? '~' + Math.max(1, Math.round(x)) + ' min' : '~' + (x / 60).toFixed(1) + ' h'; }
const noteStore = new Map(); // pr url -> [{id, path, line, side, commit, quote, text}] (memory only, survives re-analyze)
const notesNow = () => { const u = S && S.pr ? S.pr.url : ''; if (!noteStore.has(u)) noteStore.set(u, []); return noteStore.get(u); };
let noteSeq = 1;
const worstRisk = (g) => (g.risk.high ? 'high' : g.risk.medium ? 'medium' : g.risk.low ? 'low' : 'none');
const fKind = (f) => (f.analysis && f.analysis.kind) || guessKind(f.path);
const fRisk = (f) => (f.analysis && f.analysis.risk) || 'none';
const openFindings = (m, path) => (m.findings.get(path) || []).filter((f) => !ui.dismissed.has(f._k));
function isCollapsed(m, gid) {
  if (ui.override.has(gid)) return ui.override.get(gid);
  if (ui.collapseDefault !== null) return ui.collapseDefault;
  const n = m.files.length;
  if (m.provisional || n <= 30) return n > 60;
  // large PR: only groups that need attention start expanded
  if (!m.groupById.get(gid)) return true;
  return !(m.expanded && m.expanded.has(gid));
}
function allCommits() {
  const l = (S.pr && S.pr.commits_list) || [];
  const nw = ((S.watch && S.watch.new_commits) || []).filter((c) => !l.some((x) => x.sha === c.sha)).map((c) => ({ ...c, _new: true }));
  return l.concat(nw);
}
function commitFiles(c) {
  if (!c) return null;
  if (c.files) return c.files;
  const cc = commitCache.get(c.sha);
  if (cc && cc.data) return cc.data.files.map((f) => f.path);
  return null;
}
// force: refetch a failed entry (explicit user action); renders call without force so a failure does not loop
function ensureCommit(sha, force) {
  const old = commitCache.get(sha);
  if (old && !(force && old.error)) return old;
  const e = { loading: true, data: null, error: null };
  commitCache.set(sha, e);
  getCommit(sha).then((d) => {
    e.data = d; e.loading = false;
    const files = (d && d.files) || [];
    if (ui.diff && ui.diff.commit === sha && (!ui.diff.path || !files.some((x) => x.path === ui.diff.path)) && files.length) ui.diff.path = files[0].path;
  }, (er) => { e.error = errText(er && er.message, ''); e.loading = false; }).then(() => { uiv++; refresh(); });
  return e;
}

/* ------------------------------------------------------------------ graph */
let cy = null, curKey = '', userMoved = false, lastLayoutAt = 0, pendingTimer = null, curFocus = null;
let tipEl = null, hoverPath = null;

function buildStyle() {
  const text = cv('--text'), bg = cv('--bg-canvas'), border = cv('--border'), accent = cv('--accent'), warn = cv('--warn');
  const sans = cv('--sans');
  return [
    { selector: 'node', style: { label: 'data(label)', color: text, 'font-family': sans, 'font-size': 11, 'text-valign': 'bottom', 'text-halign': 'center', 'text-margin-y': 5, 'text-wrap': 'ellipsis', 'text-max-width': 'data(tw)', 'background-color': 'data(col)', shape: 'data(shape)', width: 'data(sz)', height: 'data(sz)', 'border-width': 0, 'text-outline-color': bg, 'text-outline-width': 2.5, 'min-zoomed-font-size': 'data(mz)', 'overlay-opacity': 0, 'transition-property': 'opacity', 'transition-duration': '0.15s' } },
    { selector: 'node[type="root"]', style: { 'text-valign': 'center', 'text-margin-y': 0, color: '#fff', 'font-weight': 700, 'font-size': 14, 'text-outline-width': 0, 'border-width': 4, 'border-color': cv('--bg-elev'), 'min-zoomed-font-size': 0 } },
    // group: neutral disc + pie of the risk mix of its files
    { selector: 'node[type="group"]', style: { 'font-size': 13, 'font-weight': 600, 'text-wrap': 'wrap', 'text-max-width': 170, 'text-background-color': bg, 'text-background-opacity': 0.72, 'text-background-padding': 3, 'text-background-shape': 'roundrectangle', 'text-outline-width': 0, 'text-margin-y': 7, 'border-width': 2, 'border-color': bg, 'min-zoomed-font-size': 0,
      'pie-size': '100%', 'pie-1-background-color': cv('--risk-high'), 'pie-1-background-size': 'data(ph)', 'pie-2-background-color': cv('--risk-medium'), 'pie-2-background-size': 'data(pm)', 'pie-3-background-color': cv('--risk-low'), 'pie-3-background-size': 'data(pl)', 'pie-4-background-color': cv('--risk-none'), 'pie-4-background-size': 'data(pn)' } },
    { selector: 'node[type="file"], node[type="ghost"]', style: { 'border-width': 1.5, 'border-color': bg } },
    // high-risk files are the loudest things on the map
    { selector: 'node[type="file"][prio > 0]', style: { 'font-weight': 600, 'text-outline-width': 3 } },
    { selector: 'node[type="file"][risk="medium"]', style: { 'font-size': 13 } },
    { selector: 'node[type="file"][risk="high"]', style: { 'font-size': 15, 'border-width': 3, 'border-color': text } },
    { selector: 'node[type="ghost"]', style: { opacity: 0.75, 'border-style': 'dashed', 'border-width': 1.5, 'border-color': text, 'text-wrap': 'ellipsis', 'font-size': 10, color: cv('--text-dim'), 'text-opacity': 1 } },
    { selector: 'node[type="file"].fl', style: { 'text-wrap': 'ellipsis', 'font-size': 12, 'font-weight': 500, 'text-valign': 'bottom' } },
    { selector: 'node[type="badge"]', style: { events: 'no', label: 'data(label)', 'text-valign': 'center', 'text-margin-y': 0, color: 'data(tc)', 'font-size': 9, 'font-weight': 600, 'text-outline-width': 0, 'min-zoomed-font-size': 0, 'border-width': 1.5, 'border-color': bg, 'z-index': 50 } },
    { selector: 'edge', style: { 'curve-style': 'straight', width: 1.2, 'line-color': border, opacity: 0.7, events: 'no' } },
    { selector: 'edge.tree', style: { width: 1, opacity: 0.9 } },
    { selector: 'edge.top', style: { width: 1.5, 'line-color': cv('--text-faint'), opacity: 0.5 } },
    { selector: 'edge.rel', style: { display: 'none', 'curve-style': 'bezier', 'control-point-step-size': 36, 'line-style': 'dashed', 'line-dash-pattern': [7, 4], 'line-color': 'data(col)', 'target-arrow-color': 'data(col)', 'target-arrow-shape': 'triangle', 'arrow-scale': 0.85, width: 1.8, opacity: 0.8, 'z-index': 5, events: 'yes', 'loop-direction': '-45deg' } },
    { selector: 'edge.rel.show', style: { display: 'element' } },
    { selector: 'edge.rel[kind="related"]', style: { 'line-style': 'dotted', width: 2.4 } },
    { selector: 'edge.agg', style: { 'curve-style': 'unbundled-bezier', 'control-point-distances': 'data(cd)', 'control-point-weights': 0.5, 'line-style': 'solid', 'line-color': cv('--text-faint'), width: 'data(w)', opacity: 0.25, 'z-index': 4, events: 'yes', label: '', 'font-size': 12, 'font-weight': 600, color: text, 'text-background-color': cv('--bg-elev'), 'text-background-opacity': 1, 'text-background-padding': 3, 'text-background-shape': 'roundrectangle', 'text-border-width': 1, 'text-border-color': border, 'text-border-opacity': 1, 'min-zoomed-font-size': 0 } },
    { selector: 'edge.agg.hl', style: { label: 'data(label)', opacity: 0.9, 'line-color': accent, 'z-index': 40 } },
    { selector: 'edge.rel.hl', style: { width: 3, opacity: 1, 'z-index': 40 } },
    { selector: 'node.viewed', style: { opacity: 0.42 } },
    { selector: 'node.noise', style: { opacity: 0.4 } },
    { selector: '.dim', style: { opacity: 0.12 } },
    { selector: 'edge.faded', style: { opacity: 0.07 } },
    { selector: 'node.sel', style: { 'border-width': 6, 'border-color': accent, 'border-opacity': 1, 'underlay-color': accent, 'underlay-padding': 6, 'underlay-opacity': 0.35, 'underlay-shape': 'ellipse', 'min-zoomed-font-size': 0, 'z-index': 60, 'font-weight': 600, opacity: 1 } },
    { selector: 'node[type="file"].nb', style: { 'min-zoomed-font-size': 0, 'text-max-width': 150 } },
    { selector: 'node[type="file"].hover, node[type="file"].match', style: { 'min-zoomed-font-size': 0, 'text-max-width': 260, 'font-weight': 600, 'z-index': 70 } },
    { selector: 'node[type="file"].match', style: { 'border-width': 3.5, 'border-color': warn } },
    { selector: 'node.lbl-top', style: { 'text-valign': 'top', 'text-margin-y': -5 } },
    { selector: 'node.lbl-hide', style: { label: '' } },
    { selector: 'node.lbl-hide.hover, node.lbl-hide.sel, node.lbl-hide.match, node.lbl-hide.nb', style: { label: 'data(label)' } },
    { selector: 'node.touched', style: { 'border-width': 3.5, 'border-color': accent } },
  ];
}
function initCy() {
  if (cy || !window.cytoscape) return;
  cy = cytoscape({ container: $('cy'), elements: [], style: buildStyle(), minZoom: 0.04, maxZoom: 3.5, wheelSensitivity: 0.25, autoungrabify: true, boxSelectionEnabled: false, selectionType: 'single' });
  tipEl = $('tip');
  if (window.ResizeObserver) new ResizeObserver(() => { cy.resize(); if (!userMoved && cy.nodes().length) fit(false); }).observe($('stage'));
  const cont = $('cy');
  ['wheel', 'pointerdown'].forEach((ev) => cont.addEventListener(ev, () => { userMoved = true; }, { passive: true }));
  cy.on('tap', 'node', (e) => {
    const d = e.target.data();
    if (d.type === 'file' || d.type === 'badge' || d.type === 'ghost') selectFile(d.path, true);
    else if (d.type === 'group') selectGroup(d.gid, true);
    else if (d.type === 'root') selectPr();
  });
  cy.on('dbltap', 'node', (e) => {
    const d = e.target.data();
    if (d.type === 'file' || d.type === 'badge' || d.type === 'ghost') openDiff(d.path);
    else if (d.type === 'group') diveGroup(d.gid);
  });
  cy.on('tap', (e) => { if (e.target === cy) selectPr(); });
  cy.on('mouseover', 'node', (e) => {
    const n = e.target, d = n.data();
    if (d.type === 'file') n.addClass('hover');
    if (d.type === 'file' || d.type === 'ghost') { hoverPath = d.path; updateRelVisibility(); }
    if (d.type === 'file' || d.type === 'ghost' || d.type === 'group' || d.type === 'root') showTip(e, d);
    $('cy').style.cursor = 'pointer';
  });
  cy.on('mouseout', 'node', (e) => { e.target.removeClass('hover'); if (hoverPath) { hoverPath = null; updateRelVisibility(); } hideTip(); $('cy').style.cursor = ''; });
  cy.on('mouseover', 'edge.agg', (e) => { e.target.addClass('hl'); showTip(e, { type: 'agg', ...e.target.data() }); });
  cy.on('mouseout', 'edge.agg', (e) => { e.target.removeClass('hl'); hideTip(); applyHighlight(); });
  cy.on('mouseover', 'edge.rel', (e) => { e.target.addClass('hl'); showTip(e, { type: 'rel', kind: e.target.data('kind'), reason: e.target.data('reason'), from: e.target.data('from'), to: e.target.data('to') }); });
  cy.on('mouseout', 'edge.rel', (e) => { e.target.removeClass('hl'); hideTip(); applyHighlight(); });
  cy.on('mousemove', (e) => { if (!tipEl.hidden) posTip(e); });
  cy.on('pan zoom', hideTip);
  cy.on('zoom', () => { scaleBadges(); scaleLabels(); });
}
function showTip(e, d) {
  const m = model();
  let h = '';
  if (d.type === 'file' || d.type === 'ghost') {
    const f = m.byPath.get(d.path);
    h = `<div class="p">${esc(d.path)}</div>` + (f && f.analysis ? `<div class="d">${esc(stripTicks(f.analysis.summary))}</div>` : '') + (f ? `<div class="d"><span class="add">+${num(f.additions)}</span> <span class="del">-${num(f.deletions)}</span> · ${esc(f.status)}</div>` : '') + (f ? fileNotes(m, f).map((x) => `<div class="d tipnote">${esc(x)}</div>`).join('') : '');
  } else if (d.type === 'group') {
    const g = m.groupById.get(d.gid);
    h = `<div class="p">${esc(d.full || '')}</div>` + (g ? `<div class="d">${g.files.length} files · <span class="add">+${g.add}</span> <span class="del">-${g.del}</span></div>` : '');
  } else if (d.type === 'root') h = `<div class="p">${esc(S.pr ? S.pr.title : '')}</div>` + (m.unmatched ? `<div class="d tipnote">${esc(m.unmatchedText)} (description check)</div>` : '');
  else if (d.type === 'agg') h = `<div class="p">${esc(d.title)}</div>` + (d.pairs || []).map((x) => `<div class="d">${esc(x)}</div>`).join('') + (d.more ? `<div class="d">+${d.more} more</div>` : '');
  else if (d.type === 'rel') h = `<div class="p"><span class="kchip" style="--c:var(--rel-${d.kind})">${esc(d.kind)}</span></div><div class="d">${esc(disp(d.from))} → ${esc(disp(d.to))}</div><div class="d">${esc(d.reason || '')}</div>`;
  tipEl.innerHTML = h; tipEl.hidden = false; posTip(e);
}
// one-line facts about a file's accelerator data (tooltip); empty when there is nothing to say
function fileNotes(m, f) {
  const out = [];
  if (f.untested) out.push('No test touches this file');
  const pt = m.patOf.get(f.path);
  if (pt) out.push(`Same change in ${pt.files.length} files${(pt.outliers || []).includes(f.path) ? ' (this one differs)' : ''}`);
  if ((f.noise_ratio || 0) >= 0.5) out.push(`${Math.round(f.noise_ratio * 100)}% of changes are noise`);
  const u = unresolved(m, f.path); if (u) out.push(`${u} unresolved thread${u > 1 ? 's' : ''}`);
  const nf = openFindings(m, f.path).length; if (nf) out.push(`${nf} AI finding${nf > 1 ? 's' : ''}`);
  return out;
}
function posTip(e) {
  const p = e.renderedPosition || e.position || { x: 0, y: 0 };
  const w = $('stage').clientWidth, h = $('stage').clientHeight;
  let x = p.x + 16, y = p.y + 16;
  const tw = tipEl.offsetWidth, th = tipEl.offsetHeight;
  if (x + tw > w - 8) x = p.x - tw - 12;
  if (y + th > h - 8) y = p.y - th - 12;
  tipEl.style.left = Math.max(6, x) + 'px'; tipEl.style.top = Math.max(6, y) + 'px';
}
function hideTip() { if (tipEl) tipEl.hidden = true; }

function resetGraph() {
  if (cy) cy.elements().remove();
  curKey = ''; userMoved = false; curFocus = null; lastLayoutAt = 0;
  clearTimeout(pendingTimer);
}

/* radial layouts */
function layoutOverview(groups, total, ax) {
  const pos = new Map();
  const s = total <= 40 ? 100 : total <= 100 ? 76 : 64;
  const ringGap = total <= 40 ? 70 : 56;
  const w = groups.map((g) => (g.collapsed ? 2 : Math.pow(Math.max(3, g.files.length), 0.85)));
  const W = w.reduce((a, b) => a + b, 0) || 1;
  const Rg = Math.max(260, (total * s) / (2 * Math.PI * 2.2), (groups.length * 235) / (2 * Math.PI));
  let a = -Math.PI / 2;
  groups.forEach((g, i) => {
    const span = (2 * Math.PI * w[i]) / W, mid = a + span / 2;
    a += span;
    const Rc = g.collapsed ? Rg * 0.88 : Rg; // collapsed groups sit closer to the centre
    pos.set(g.nid, { x: Math.cos(mid) * Rc, y: Math.sin(mid) * Rc });
    if (g.collapsed) return;
    const files = g.files; // already ordered by risk (model)
    let r = Rg + 105, idx = 0;
    while (idx < files.length) {
      const cap = Math.max(1, Math.floor((r * span * 0.92) / s));
      const m = Math.min(cap, files.length - idx);
      const full = (m * s) / r >= span * 0.92;
      for (let k = 0; k < m; k++) {
        const ang = full ? mid - (span * 0.92) / 2 + ((k + 0.5) / m) * span * 0.92 : mid + (k - (m - 1) / 2) * (s / r);
        pos.set('f:' + files[idx + k], { x: Math.cos(ang) * r, y: Math.sin(ang) * r });
      }
      idx += m; r += ringGap;
    }
  });
  pos.set('root', { x: 0, y: 0 });
  if (ax > 1.02) pos.forEach((p) => { p.x *= ax; }); // ellipse that matches the stage aspect
  return pos;
}
function layoutFocus(g, ghosts) {
  const pos = new Map(); pos.set(g.nid, { x: 0, y: 0 });
  const files = g.files; // risk order
  const s = 190; let r = 210, idx = 0, ring = 0;
  while (idx < files.length) {
    const cap = Math.max(1, Math.floor((2 * Math.PI * r) / s));
    const m = Math.min(cap, files.length - idx);
    const off = ring % 2 ? Math.PI / m : -Math.PI / 2;
    for (let k = 0; k < m; k++) { const ang = off + (k / m) * 2 * Math.PI; pos.set('f:' + files[idx + k], { x: Math.cos(ang) * r, y: Math.sin(ang) * r }); }
    idx += m; r += 125; ring++;
  }
  if (ghosts && ghosts.length) {
    const R = r + 60;
    ghosts.forEach((p, k) => { const ang = -Math.PI / 2 + ((k + 0.5) / ghosts.length) * 2 * Math.PI; pos.set('x:' + p, { x: Math.cos(ang) * R, y: Math.sin(ang) * R }); });
  }
  return pos;
}

function fileColor(f) {
  if (colorBy === 'kind') return cv('--kind-' + fKind(f)) || cv('--kind-other');
  return cv('--risk-' + fRisk(f)) || cv('--risk-none');
}
const clip = (t, n) => (t.length > n ? t.slice(0, n - 1).trimEnd() + '…' : t);

function updateGraph() {
  if (!cy) return;
  const m = model();
  clearTimeout(pendingTimer);
  const wasFocus = curFocus;
  let focus = ui.focus && m.groupById.get(ui.focus) ? m.groupById.get(ui.focus) : null;
  if (ui.focus && !focus) { ui.focus = null; }
  const nGroups = m.groups.map((g) => ({ ...g, nid: 'g:' + g.id, collapsed: isCollapsed(m, g.id) }));
  const total = m.files.length;
  const vis = focus ? nGroups.filter((g) => g.id === focus.id) : nGroups;
  // focus mode: files outside the group that are related to it become ghost nodes on an outer ring
  const ghosts = [];
  if (focus) {
    const inG = new Set(focus.files), seenG = new Set();
    m.rels.forEach((r) => { const x = inG.has(r.from), y = inG.has(r.to); if (x === y) return; const o = x ? r.to : r.from; if (!seenG.has(o) && ghosts.length < 24) { seenG.add(o); ghosts.push(o); } });
  }
  // layout key = node set
  const structKey = (focus ? 'F:' + focus.id + '+' + ghosts.join(',') : 'O') + '|' + vis.map((g) => g.id + (focus ? false : g.collapsed) + ':' + (focus || !g.collapsed ? g.files.join(',') : g.files.length)).join(';');
  const nodeKeyChanged = structKey !== curKey;
  // throttle provisional re-layouts so the graph does not jump every poll
  if (nodeKeyChanged && cy.nodes().length && m.provisional && !focus && !wasFocus && Date.now() - lastLayoutAt < 2500) {
    pendingTimer = setTimeout(updateGraph, 2600 - (Date.now() - lastLayoutAt));
    return;
  }
  const visTotal = vis.reduce((n, g) => n + (g.collapsed ? 0 : g.files.length), 0);
  const aspect = cy.height() > 0 ? Math.min(1.4, Math.max(1, cy.width() / cy.height())) : 1;
  const pos = focus ? layoutFocus(vis[0], ghosts) : layoutOverview(vis, visTotal, aspect);
  const spacing = focus ? 200 : visTotal <= 40 ? 100 : visTotal <= 100 ? 76 : 64;
  const want = new Map(); // id -> {data, classes}
  const add = (id, data, classes) => want.set(id, { id, data, classes: classes || '' });
  if (!focus && vis.length) add('root', { type: 'root', label: S.pr ? '#' + S.pr.number : 'PR', col: cv('--accent-strong'), sz: 78, shape: 'ellipse', tw: 70, mz: 0 }, '');
  const neutral = cv('--bg-elev2');
  vis.forEach((g) => {
    const lines = g.add + g.del;
    const sz = Math.round(40 + Math.min(46, Math.sqrt(lines) * 1.9));
    const lbl = (g.n + '. ' + g.title) + (g.collapsed && !focus ? `\n${g.files.length} file${g.files.length === 1 ? '' : 's'}` : '');
    const nt = g.files.length || 1;
    add(g.nid, { type: 'group', gid: g.id, label: lbl, full: g.n + '. ' + g.title, col: neutral, sz, shape: 'ellipse', tw: 170, mz: 0,
      ph: (100 * g.risk.high) / nt, pm: (100 * g.risk.medium) / nt, pl: (100 * g.risk.low) / nt, pn: (100 * g.risk.none) / nt }, g.collapsed && !focus ? 'collapsed' : '');
    if (!focus) add('t:root>' + g.nid, { source: 'root', target: g.nid }, 'tree top');
    if (g.collapsed && !focus) return;
    g.files.forEach((p) => {
      const f = m.byPath.get(p);
      const kind = fKind(f);
      const risk = fRisk(f);
      const nf = openFindings(m, p).length;
      const pr = risk === 'high' ? 2 : risk === 'medium' || nf ? 1 : 0;
      const base = 14 + Math.min(16, Math.sqrt((f.additions || 0) + (f.deletions || 0)) * 1.1);
      const sz2 = Math.round(pr ? base * 1.5 : base);
      add('f:' + p, { type: 'file', path: p, label: disp(p), col: fileColor(f), sz: sz2, shape: SHAPES[kind] || 'ellipse', tw: focus ? 200 : pr ? 220 : Math.max(spacing - 8, 140), mz: focus ? 0 : 9, gid: g.id, risk, prio: pr }, focus ? 'fl' : '');
      add('t:' + g.nid + '>f:' + p, { source: g.nid, target: 'f:' + p }, 'tree');
      // at most two badges per node: findings (colored by worst severity) and unresolved threads; x-N / untested live in the tooltip and the file panel
      if (nf) { const ws = worstSev(openFindings(m, p)); add('b:' + p, { type: 'badge', path: p, anchor: 'f:' + p, dx: 10, dy: -10, label: String(nf), col: cv('--sev-' + ws), tc: cv('--on-' + ws), sz: 15, shape: 'ellipse', tw: 20, mz: 0 }, ''); }
      const nu = unresolved(m, p);
      if (nu) add('bt:' + p, { type: 'badge', path: p, anchor: 'f:' + p, dx: -10, dy: -10, label: String(nu), col: cv('--accent-strong'), tc: '#fff', sz: 15, shape: 'ellipse', tw: 20, mz: 0 }, '');
    });
  });
  ghosts.forEach((p) => {
    const f = m.byPath.get(p), og = m.fileGroup.get(p);
    add('x:' + p, { type: 'ghost', path: p, label: `${og ? og.n : '?'} · ${disp(p)}`, col: fileColor(f), sz: 18, shape: 'ellipse', tw: 130, mz: 0 }, '');
  });
  if (showRel) {
    const nid = (p) => (want.has('f:' + p) ? 'f:' + p : want.has('x:' + p) ? 'x:' + p : null);
    if (focus) {
      m.rels.forEach((r) => {
        const a = nid(r.from), b = nid(r.to);
        if (!a || !b) return;
        add('r:' + r.from + '>' + r.to + ':' + r.kind, { source: a, target: b, kind: r.kind, reason: r.reason, from: r.from, to: r.to, col: cv('--rel-' + r.kind) || cv('--rel-related') }, 'rel');
      });
    } else {
      // overview: file-level edges exist but are only shown for the selected / hovered file;
      // the default view shows one aggregated edge per group pair
      const agg = new Map();
      m.rels.forEach((r) => {
        const a = nid(r.from), b = nid(r.to);
        if (a && b) add('r:' + r.from + '>' + r.to + ':' + r.kind, { source: a, target: b, kind: r.kind, reason: r.reason, from: r.from, to: r.to, col: cv('--rel-' + r.kind) || cv('--rel-related') }, 'rel');
        const ga = m.fileGroup.get(r.from), gb = m.fileGroup.get(r.to);
        if (!ga || !gb || ga === gb) return;
        const k = ga.n < gb.n ? ga.id + '>' + gb.id : gb.id + '>' + ga.id;
        if (!agg.has(k)) agg.set(k, { a: ga.n < gb.n ? ga : gb, b: ga.n < gb.n ? gb : ga, list: [] });
        agg.get(k).list.push(`${disp(r.from)} → ${disp(r.to)} (${r.kind})`);
      });
      agg.forEach((v, k) => {
        const n = v.list.length;
        add('ra:' + k, { source: 'g:' + v.a.id, target: 'g:' + v.b.id, w: Math.min(4, 1.2 + n * 0.5), cd: arcDist(pos.get('g:' + v.a.id), pos.get('g:' + v.b.id)), label: n > 1 ? String(n) : '', title: `${v.a.n}. ${v.a.title} ↔ ${v.b.n}. ${v.b.title} · ${n} relationship${n > 1 ? 's' : ''}`, pairs: v.list.slice(0, 8), more: Math.max(0, n - 8) }, 'agg');
      });
    }
  }
  if (!focus) placeLabels(want, pos);
  // diff against existing
  const first = cy.nodes().length === 0;
  cy.batch(() => {
    cy.elements().forEach((el) => { if (!want.has(el.id())) el.remove(); });
    // nodes first
    want.forEach((w, id) => {
      if (w.data.source) return;
      let n = cy.getElementById(id);
      const p = pos.get(id) || { x: 0, y: 0 };
      const bp = w.data.type === 'badge' ? (() => { const q = pos.get(w.data.anchor); return q ? { x: q.x + w.data.dx, y: q.y + w.data.dy } : p; })() : p;
      if (n.empty()) { n = cy.add({ group: 'nodes', data: { id, ...w.data }, position: { x: bp.x, y: bp.y } }); }
      else {
        n.data(w.data);
        if (nodeKeyChanged) { if (first) n.position(bp); else n.animate({ position: bp }, { duration: 420, easing: 'ease-in-out-cubic' }); }
      }
      ['collapsed', 'fl', 'lbl-top', 'lbl-hide'].forEach((c) => n.toggleClass(c, w.classes.split(' ').includes(c)));
    });
    want.forEach((w, id) => {
      if (!w.data.source) return;
      const e = cy.getElementById(id);
      if (e.empty()) cy.add({ group: 'edges', data: { id, ...w.data }, classes: w.classes });
      else e.data(w.data);
    });
  });
  targetPts = [];
  want.forEach((w, id) => { if (!w.data.source && w.data.type !== 'badge') { const p = pos.get(id); if (p) targetPts.push(fitItem(p, w.data)); } });
  const struct = nodeKeyChanged;
  if (struct) {
    curKey = structKey; lastLayoutAt = Date.now();
    const focusChanged = (wasFocus || null) !== (focus ? focus.id : null);
    curFocus = focus ? focus.id : null;
    if (first || focusChanged || !userMoved) {
      fit(!first);
      if (focusChanged) userMoved = false;
    }
  }
  curFocus = focus ? focus.id : null;
  applyHighlight();
  scaleBadges();
  scaleLabels();
}
// Labels of neighbouring leaves must not overlap: higher-priority (risk, size) first; a label goes below its node, else above, else it is hidden until hover / selection
function placeLabels(want, pos) {
  const boxes = []; // obstacles: node discs and the labels placed so far (model units)
  const hit = (a, b) => a.x1 < b.x2 && b.x1 < a.x2 && a.y1 < b.y2 && b.y1 < a.y2;
  const disc = (p, r) => ({ x1: p.x - r, x2: p.x + r, y1: p.y - r, y2: p.y + r });
  const files = [];
  want.forEach((w, id) => {
    const d = w.data;
    if (d.source || d.type === 'badge') return;
    const p = pos.get(id); if (!p) return;
    if (d.type === 'file') files.push({ w, p, d });
    else {
      boxes.push(disc(p, (d.sz || 20) / 2));
      if (d.type === 'group') { const wd = Math.min(170, String(d.label).length * 7.5); boxes.push({ x1: p.x - wd / 2, x2: p.x + wd / 2, y1: p.y + (d.sz || 40) / 2, y2: p.y + (d.sz || 40) / 2 + 36 }); }
    }
  });
  files.forEach((o) => boxes.push(disc(o.p, (o.d.sz || 20) / 2)));
  files.sort((a, b) => (b.d.prio || 0) - (a.d.prio || 0) || (b.d.sz || 0) - (a.d.sz || 0) || String(a.d.path).localeCompare(b.d.path));
  files.forEach((o) => {
    const fs = o.d.risk === 'high' ? 15 : o.d.risk === 'medium' ? 13 : 11, wd = Math.min(o.d.tw || 100, String(o.d.label).length * fs * 0.58 + 6), h = fs * 1.4, r = (o.d.sz || 20) / 2;
    const below = { x1: o.p.x - wd / 2, x2: o.p.x + wd / 2, y1: o.p.y + r + 3, y2: o.p.y + r + 5 + h };
    const above = { x1: below.x1, x2: below.x2, y1: o.p.y - r - 5 - h, y2: o.p.y - r - 3 };
    const own = boxes.indexOf(boxes.find((b) => b.x1 === o.p.x - r && b.y1 === o.p.y - r)); // a label may touch its own disc
    const free = (b) => boxes.every((x, i) => i === own || !hit(b, x));
    let cls = '';
    if (free(below)) boxes.push(below);
    else if (free(above)) { boxes.push(above); cls = ' lbl-top'; }
    else cls = ' lbl-hide';
    o.w.classes = (o.w.classes || '') + cls;
  });
}
const arcDist = (a, b) => (a && b ? Math.hypot(b.x - a.x, b.y - a.y) * 0.22 : 0);
function scaleBadges() {
  if (!cy) return;
  const k = Math.min(2.2, Math.max(1, 0.85 / cy.zoom()));
  cy.nodes('[type="badge"]').forEach((n) => { const wk = n.data('wk') || 1, base = n.data('sz') || 15; n.style({ width: base * k * (wk > 1 ? wk : 1), height: base * k, 'font-size': (base < 15 ? 8 : 9) * k }); });
}
// labels stay >= 12px on screen at any zoom: counter-scale like the badges
function scaleLabels() {
  if (!cy) return;
  const z = cy.zoom();
  cy.batch(() => {
    cy.nodes('[type="group"]').style({ 'font-size': Math.max(13, 12 / z), 'text-max-width': 170 / Math.min(1, z) });
    cy.nodes('[type="file"]').forEach((n) => {
      if (curFocus) { const sw = Math.max(70, Math.min(170, 185 * z)); n.style({ 'font-size': Math.max(12, 11.5 / z), 'text-max-width': sw / z }); }
      else n.removeStyle('font-size text-max-width');
    });
  });
}
// file-level relationship edges: only for the selected / hovered file, or everything in focus mode
function updateRelVisibility() {
  if (!cy) return;
  const selPath = ui.sel.type === 'file' ? ui.sel.path : null;
  cy.batch(() => {
    cy.edges('.rel').forEach((e) => {
      const d = e.data();
      const on = !!curFocus || d.from === selPath || d.to === selPath || (hoverPath && (d.from === hoverPath || d.to === hoverPath));
      e.toggleClass('show', !!on);
    });
  });
}
let targetPts = null;
function insets() {
  const tb = $('toolbar'), lg = $('legend'), cr = $('crumbs');
  const top = Math.max(tb && !tb.hidden ? tb.offsetHeight + 12 : 0, cr && !cr.hidden ? cr.offsetHeight + 12 : 0) + 10;
  const bottom = (lg && !lg.hidden ? lg.offsetHeight + 12 + 10 : 16); // label extents are added per node in fitBox
  return { top, bottom, side: 36 };
}
// a node's position plus what it needs on screen: radius, label width / height (labels are counter-scaled, so they depend on the zoom)
function fitItem(p, d) { return { x: p.x, y: p.y, r: (d.sz || 20) / 2, type: d.type, label: String(d.label || ''), tw: d.tw || 100 }; }
function fitBox(items, z) {
  let x1 = Infinity, x2 = -Infinity, y1 = Infinity, y2 = -Infinity;
  items.forEach((it) => {
    let half = it.r, below = it.r, above = it.r;
    const lines = it.label.split('\n');
    const longest = Math.max(...lines.map((l) => l.length), 1);
    if (it.type === 'group') {
      const fs = Math.max(13, 12 / z), tw = 170 / Math.min(1, z), cpl = Math.max(6, tw / (fs * 0.6));
      const n = lines.reduce((a, l) => a + Math.max(1, Math.ceil(l.length / cpl)), 0);
      half = Math.max(it.r, Math.min(tw, longest * fs * 0.6) / 2 + 4); below = it.r + 7 + n * fs * 1.3 + 6;
    } else if (it.type === 'file' || it.type === 'ghost') {
      const fs = curFocus ? Math.max(12, 11.5 / z) : it.type === 'ghost' ? 10 : 13;
      const tw = curFocus ? Math.max(70, Math.min(170, 185 * z)) / z : it.tw;
      half = Math.max(it.r, Math.min(tw, longest * fs * 0.58) / 2 + 3); below = it.r + 6 + fs * 1.35;
    }
    x1 = Math.min(x1, it.x - half); x2 = Math.max(x2, it.x + half); y1 = Math.min(y1, it.y - above); y2 = Math.max(y2, it.y + below);
  });
  return { x1, x2, y1, y2 };
}
function fit(animate) {
  if (!cy) return;
  cy.resize();
  let items = targetPts;
  if (!items || !items.length) items = cy.nodes().filter((n) => n.data('type') !== 'badge').map((n) => fitItem(n.position(), n.data()));
  if (!items.length) return;
  const ins = insets(), w = cy.width(), h = cy.height();
  const solve = (z) => { const b = fitBox(items, z); return { b, z: Math.min((w - 2 * ins.side) / Math.max(1, b.x2 - b.x1), (h - ins.top - ins.bottom) / Math.max(1, b.y2 - b.y1), items.length <= 6 ? 0.8 : 1.15) }; };
  let z = 1, r = solve(z);
  for (let i = 0; i < 8; i++) { const n = solve(r.z); if (Math.abs(n.z - r.z) < 0.002) { r = n; break; } r = n; }
  z = Math.max(Math.min(r.z, solve(r.z).z), cy.minZoom());
  const b = fitBox(items, z);
  const cyc = ins.top + (h - ins.top - ins.bottom) / 2;
  const pan = { x: w / 2 - (z * (b.x1 + b.x2)) / 2, y: cyc - (z * (b.y1 + b.y2)) / 2 };
  if (animate) cy.animate({ zoom: z, pan }, { duration: 380 }); else { cy.zoom(z); cy.pan(pan); }
}
function centerOn(id, zoomMin) {
  if (!cy) return;
  const n = cy.getElementById(id);
  if (n.empty()) return;
  const ins = insets(), w = cy.width(), h = cy.height();
  const z = Math.max(cy.zoom(), zoomMin || 0.9), p = n.position();
  const pan = { x: w / 2 - z * p.x, y: ins.top + (h - ins.top - ins.bottom) / 2 - z * p.y };
  cy.animate({ zoom: z, pan }, { duration: 320 });
}

function commitSet() {
  if (!ui.commit) return null;
  const c = allCommits().find((x) => x.sha === ui.commit);
  const f = commitFiles(c);
  return f ? new Set(f) : null;
}
function sinceSet(m) { return ui.sinceMode && m.sinceFiles ? m.sinceFiles : null; }
function searchSet(m) {
  const q = ui.search.trim().toLowerCase();
  if (!q) return null;
  const set = new Set();
  m.files.forEach((f) => { if (f.path.toLowerCase().includes(q) || (f.analysis && ((f.analysis.summary || '').toLowerCase().includes(q) || (f.analysis.category || '').toLowerCase().includes(q)))) set.add(f.path); });
  return set;
}
function applyHighlight() {
  if (!cy) return;
  const m = model();
  const cs = commitSet(), ss = searchSet(m), sv = sinceSet(m);
  const lit = (p) => (!cs || cs.has(p)) && (!ss || ss.has(p)) && (!sv || sv.has(p));
  const selPath = ui.sel.type === 'file' ? ui.sel.path : null;
  const selNeighbors = new Set();
  if (selPath) { (m.relOut.get(selPath) || []).forEach((r) => selNeighbors.add(r.to)); (m.relIn.get(selPath) || []).forEach((r) => selNeighbors.add(r.from)); }
  const csPending = ui.commit && !cs;
  cy.batch(() => {
    cy.elements().removeClass('dim hl match touched nb faded sel viewed noise');
    cy.nodes().forEach((n) => {
      const d = n.data();
      if (d.type === 'file') {
        const l = lit(d.path) && !csPending;
        if ((cs || ss || sv || csPending) && !l) n.addClass('dim');
        const ff = m.byPath.get(d.path);
        if (ff && (ff.noise_ratio || 0) >= 1) n.addClass('noise');
        if (ss && ss.has(d.path)) n.addClass('match');
        if (cs && cs.has(d.path)) n.addClass('touched');
        if (selPath && selNeighbors.has(d.path)) n.addClass('nb');
        if (selPath === d.path) n.addClass('sel');
        if (ui.reviewed.has(d.path)) n.addClass('viewed');
      } else if (d.type === 'badge') {
        if (d.path && (cs || ss || sv || csPending) && !(lit(d.path) && !csPending)) n.addClass('dim');
      } else if (d.type === 'group') {
        const g = m.groupById.get(d.gid);
        if (g && (cs || ss || sv || csPending) && !g.files.some((p) => lit(p) && !csPending)) n.addClass('dim');
        if (ui.sel.type === 'group' && ui.sel.id === d.gid) n.addClass('sel');
      } else if (d.type === 'root' && ui.sel.type === 'pr') n.addClass('sel');
    });
    cy.edges().forEach((e) => {
      const d = e.data();
      const sN = cy.getElementById(d.source), tN = cy.getElementById(d.target);
      if (sN.hasClass('dim') || tN.hasClass('dim')) e.addClass('dim');
      if (e.hasClass('agg') && ui.sel.type === 'group' && (d.source === 'g:' + ui.sel.id || d.target === 'g:' + ui.sel.id)) e.addClass('hl');
      if (e.hasClass('rel') && selPath) { if (d.from === selPath || d.to === selPath) e.addClass('hl'); else e.addClass('faded'); }
    });
  });
  updateRelVisibility();
}

/* ------------------------------------------------------------------ selection actions */
function selectPr() { ui.sel = { type: 'pr' }; ui.panelTop = true; bump(); }
function selectGroup(id, fromGraph) {
  ui.sel = { type: 'group', id }; ui.panelTop = true; bump();
  if (!fromGraph) centerOn('g:' + id, 0.5);
}
function selectFile(path, fromGraph) {
  const m = model();
  const g = m.fileGroup.get(path);
  if (ui.focus && g && g.id !== ui.focus) ui.focus = null;
  if (g && !ui.focus && isCollapsed(m, g.id)) ui.override.set(g.id, false);
  ui.sel = { type: 'file', path }; ui.panelTop = true;
  if (ui.diff && !ui.diff.commit) ui.diff.path = path;
  bump();
  if (!fromGraph) setTimeout(() => centerOn('f:' + path, 0.9), 80);
}
function selectCommit(sha) {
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
function stepCommit(d) {
  const l = allCommits();
  if (!l.length) return;
  let i = l.findIndex((c) => c.sha === ui.commit);
  i = i < 0 ? (d > 0 ? 0 : l.length - 1) : Math.min(l.length - 1, Math.max(0, i + d));
  selectCommit(l[i].sha);
}
function allChanges() {
  ui.commit = null;
  if (ui.diff && ui.diff.commit) {
    const p = ui.diff.path;
    ui.diff = { path: p && model().byPath.has(p) ? p : model().order[0], commit: null, rendered: false };
  }
  ui.sel = { type: 'pr' }; ui.panelTop = true; bump();
}
function diveGroup(id) {
  ui.focus = id; ui.sel = { type: 'group', id }; ui.panelTop = true; bump();
}
function exitFocus() { ui.focus = null; bump(); }
// "seen" = opened in the diff view (faint indicator only); "reviewed" = explicit v / button, drives progress, estimate and fading
function markSeen(path) { if (path && model().byPath.has(path)) ui.seen.add(path); }
function toggleReviewed(path) {
  if (!path || !model().byPath.has(path)) return;
  if (ui.reviewed.has(path)) ui.reviewed.delete(path); else ui.reviewed.add(path);
  bump();
}
const reviewedOf = (g) => g.files.filter((p) => ui.reviewed.has(p)).length;
function startReview() {
  const m = model();
  const p = m.order.find((x) => !ui.reviewed.has(x)) || m.order[0];
  if (p) openDiff(p);
}
function openDiff(path, line, side) {
  const m = model();
  if (!m.byPath.has(path)) return;
  ui.diff = { path, commit: null, rendered: false, line: line || null, side: side || null };
  markSeen(path);
  ui.sel = { type: 'file', path }; ui.diffLimit = 3000; bump();
  if (line) setTimeout(() => flashLine(line, side), 60);
}
function openCommitDiff(sha, path) {
  const c = allCommits().find((x) => x.sha === sha);
  if (!c) return;
  ensureCommit(sha, true);
  ui.commit = sha;
  const fl = commitFiles(c) || [];
  ui.diff = { path: path && (!fl.length || fl.includes(path)) ? path : fl[0] || null, commit: sha, rendered: false };
  ui.diffLimit = 3000; bump();
}
function closeDiffDom() { const d = $('diffview'); d.hidden = true; d._k = ''; }
function closeDiff() { ui.diff = null; bump(); }
function flashLine(line, side) {
  line = Math.trunc(Number(line));
  if (!Number.isFinite(line)) return;
  const el = document.querySelector(`#diffview tr[data-${side === 'o' ? 'old' : 'new'}="${line}"]`) || document.querySelector(`#diffview tr[data-new="${line}"]`);
  if (el) { el.scrollIntoView({ block: 'center' }); el.classList.add('flash'); setTimeout(() => el.classList.remove('flash'), 2000); }
}
function dvFiles() {
  const m = model();
  if (ui.diff && ui.diff.commit) {
    const c = allCommits().find((x) => x.sha === ui.diff.commit);
    const fl = commitFiles(c);
    return fl || [];
  }
  return sinceList(m.order);
}
// since-your-review mode limits j/k to the files that changed since the reviewer's last review
function sinceList(l) { const sv = sinceSet(model()); return sv ? l.filter((p) => sv.has(p)) : l; }
function stepFile(d) {
  const l = dvFiles(); if (!l.length) return;
  let i = l.indexOf(ui.diff ? ui.diff.path : (ui.sel.type === 'file' ? ui.sel.path : null));
  i = i < 0 ? 0 : Math.min(l.length - 1, Math.max(0, i + d));
  if (ui.diff) { ui.diff.path = l[i]; if (!ui.diff.commit) markSeen(l[i]); ui.diff.line = null; ui.diffLimit = 3000; if (!ui.diff.commit) ui.sel = { type: 'file', path: l[i] }; ui.panelTop = true; bump(); const dm = document.querySelector('.dv-main'); if (dm) dm.scrollTop = 0; }
}
function toggleSince() {
  const m = model();
  if (!m.sinceFiles) return;
  ui.sinceMode = !ui.sinceMode; bump();
  toast(ui.sinceMode ? `Showing the ${m.sinceFiles.size} file${m.sinceFiles.size === 1 ? '' : 's'} changed since your review` : 'Showing all files');
}
function markPatternReviewed(path) {
  const m = model();
  const pt = m.patOf.get(path);
  if (!pt) { toast('This file is not part of a repeated change'); return; }
  const same = pt.files.filter((p) => m.byPath.has(p) && !(pt.outliers || []).includes(p));
  same.forEach((p) => ui.reviewed.add(p));
  bump();
  toast(`Marked ${same.length} identical file${same.length === 1 ? '' : 's'} reviewed${(pt.outliers || []).length ? ` (${pt.outliers.length} differing left)` : ''}`);
}
const curPath = () => (ui.diff ? ui.diff.path : ui.sel.type === 'file' ? ui.sel.path : null);

/* private notes (client side only, never posted) */
function saveNote() {
  const e = ui.noteEdit; if (!e) return;
  const text = (e.draft || '').trim();
  const l = notesNow();
  if (e.id) { const n = l.find((x) => x.id === e.id); if (n) { if (text) n.text = text; else l.splice(l.indexOf(n), 1); } }
  else if (text) l.push({ id: noteSeq++, path: e.path, line: e.line, side: e.side, commit: e.commit || null, quote: e.quote || '', text });
  ui.noteEdit = null; bump();
}
function addFindingNote(c) {
  const l = notesNow();
  if (l.some((n) => n.src === c.key)) { toast('Already in your notes'); return; }
  l.push({ id: noteSeq++, path: c.path, line: c.line || null, end_line: c.end_line || null, side: c.side === 'LEFT' ? 'o' : 'n', commit: null, quote: '', text: noteDraft(c), src: c.key });
  toast('Added to notes'); bump();
}
// notes as a markdown checklist in review order, ready to paste into a GitHub review (links to the exact line when we know the head sha)
const codeSpan = (t) => { t = String(t).replace(/\s+/g, ' ').trim(); const fence = t.includes('`') ? '``' : '`'; return fence + (t.startsWith('`') || t.endsWith('`') ? ' ' + t + ' ' : t) + fence; };
function ghRepo() { const mm = S && S.pr && S.pr.provider === 'github' && /github\.com\/([^/]+)\/([^/]+)\/pull\//.exec(S.pr.url || ''); return mm ? mm[1] + '/' + mm[2] : null; }
function sortedNotes() {
  const m = model(), ord = new Map(m.order.map((p, i) => [p, i]));
  return notesNow().slice().sort((a, b) => ((ord.has(a.path) ? ord.get(a.path) : 1e6) - (ord.has(b.path) ? ord.get(b.path) : 1e6)) || a.path.localeCompare(b.path) || (a.line || 0) - (b.line || 0) || a.id - b.id);
}
function noteRef(n) {
  const old = n.side === 'o';
  const label = n.line ? `${n.path}:L${n.line}${n.end_line && n.end_line > n.line ? '-L' + n.end_line : ''}${old ? ' (old)' : ''}` : n.path;
  const repo = ghRepo(), ref = old ? (S.pr && (S.pr.base_sha || S.pr.base)) : (S.pr && S.pr.head_sha);
  const url = repo && ref ? `https://github.com/${repo}/blob/${old && !(S.pr && S.pr.base_sha) ? ref.split('/').map(encodeURIComponent).join('/') : ref}/${n.path.split('/').map(encodeURIComponent).join('/')}${n.line ? '#L' + n.line + (n.end_line && n.end_line > n.line ? '-L' + n.end_line : '') : ''}` : null;
  return url ? `[${codeSpan(label)}](${url})` : codeSpan(label);
}
function notesMarkdown() {
  return sortedNotes().map((n) => {
    const quote = n.quote && n.quote.trim() ? ' \u2014 ' + codeSpan(n.quote.trim().slice(0, 120)) : '';
    const txt = String(n.text || '').trim();
    const body = (isBb() ? txt.replace(/^(\s*`{3,})suggestion[ \t]*$/gm, '$1') : txt).split('\n').map((l) => (l ? '  ' + l : '')).join('\n');
    return `- ${noteRef(n)}${n.commit ? ` (commit ${n.commit.slice(0, 7)})` : ''}${quote}\n${body}`;
  }).join('\n\n') + '\n';
}

/* explain / ask (POST /api/ask) */
async function explainHunk(path, hi) {
  const key = path + '|' + hi;
  const cur = ui.explain.get(key);
  if (cur && !cur.error) { cur.hidden = !cur.hidden; bump(); return; } // hide / show; a loading or finished entry is never dropped, so no second paid call
  const gen = S.generation;
  const ex = { loading: true, hidden: false };
  ui.explain.set(key, ex); bump();
  try {
    const r = await postAsk('Explain this change: what does it do, and why might it matter for review?', { kind: 'hunk', path, hunk: hi }, []);
    Object.assign(ex, { loading: false, answer: r.answer, refs: r.refs || [] });
  } catch (er) { Object.assign(ex, { loading: false, error: errText(er && er.message, '') }); }
  if (S.generation === gen) bump();
}
function askScope() {
  const m = model();
  if (ui.diff && ui.diff.path) return { scope: { kind: 'file', path: ui.diff.path }, label: 'file ' + disp(ui.diff.path) };
  if (ui.sel.type === 'file') return { scope: { kind: 'file', path: ui.sel.path }, label: 'file ' + disp(ui.sel.path) };
  if (ui.sel.type === 'group' && m.groupById.has(ui.sel.id)) return { scope: { kind: 'group', id: ui.sel.id }, label: 'group ' + m.groupById.get(ui.sel.id).title };
  return { scope: { kind: 'pr' }, label: 'whole PR' };
}
function openAsk() {
  if (!S || !S.pr) return;
  ui.pop = null; ui.ask.open = true; renderAsk();
  const i = $('askinput'); if (i) setTimeout(() => i.focus(), 0);
}
function closeAsk() { ui.ask.open = false; renderAsk(); }
async function submitAsk(q) {
  q = (q || '').trim(); if (!q) return;
  const { scope, label } = askScope();
  const done = ui.ask.items.filter((x) => x.a).slice(-4).map((x) => ({ q: x.q, a: x.a }));
  const it = { q, scope: label, loading: true };
  ui.ask.items.push(it); ui.ask.drawer = true; renderAsk();
  const gen = S.generation;
  try {
    const r = await postAsk(q, scope, done);
    Object.assign(it, { loading: false, a: r.answer || '', refs: r.refs || [] });
  } catch (er) { Object.assign(it, { loading: false, error: errText(er && er.message, '') }); }
  if (S.generation === gen) renderAsk();
}
function refsHtml(refs) {
  const m = model();
  if (!refs || !refs.length) return '';
  return `<div class="refs">${refs.map((r) => (m.byPath.has(r.path) ? `<button class="rchip" data-act="openDiffLine" data-path="${esc(r.path)}" data-line="${esc(r.line || '')}">${esc(disp(r.path))}${r.line ? ':' + esc(r.line) : ''}</button>` : `<span class="rchip" title="not in this PR">${esc(disp(r.path))}${r.line ? ':' + esc(r.line) : ''}</span>`)).join('')}</div>`;
}
function renderAsk() {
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
/* AI review (several agents): run, copy, notes */
const isBb = () => !!(S && S.pr && S.pr.provider === 'bitbucket');
const agAvail = (id) => { const a = agInfo(id); return !a || a.available !== false; };
const agStatus = (id) => { const r = S && S.reviews && S.reviews[id]; const sv = r ? r.status : 'idle'; return sv !== 'running' && ui.pending.has(id) ? 'running' : sv; };
function selAgents() {
  if (!ui.rvSel) ui.rvSel = new Set(S.review_agents.filter((a) => a.available !== false).map((a) => a.id));
  return ui.rvSel;
}
async function runReview(agents) {
  const ids = (agents && agents.length ? agents : [...selAgents()]).filter((a) => agAvail(a) && agStatus(a) !== 'running');
  if (!ids.length) { toast('Select at least one available agent'); return; }
  const now = Date.now();
  ids.forEach((a) => ui.pending.set(a, now));
  bump();
  try { await postReview(ids); kick(); }
  catch (e) { ids.forEach((a) => ui.pending.delete(a)); toast('Could not start review: ' + (e.message || e), true); bump(); }
}
// merged cards (what the list shows), optionally only those an agent took part in
const cardsOf = (agent) => (S._cards || []).filter((c) => !agent || c.agents.includes(agent));
const openCards = () => cardsOf(null).filter((c) => !isDis(c));
// per-agent counts: open merged cards by that agent's own severity for the card
function agCounts(id, src) {
  return reviewCounts((src || cardsOf(id)).filter((c) => !isDis(c)).map((c) => ({ severity: (c.members.find((x) => x.agent === id) || c.primary).severity })));
}
function reviewCounts(list) {
  const fl = list || [];
  const by = SEV.map((s) => [s, fl.filter((f) => f.severity === s).length]).filter((x) => x[1]);
  return { n: fl.length, by, text: by.length ? by.map(([s, n]) => `${n} ${s}`).join(' \u00b7 ') : 'no findings' };
}
function goReview() {
  if (ui.diff) ui.diff = null;
  ui.sel = { type: 'pr' }; ui.tab = 'overview'; ui.panelTop = true; bump();
  setTimeout(() => { const el = document.querySelector('#panel .review'); if (el) { el.scrollIntoView({ block: 'start', behavior: 'smooth' }); el.classList.add('flash2'); setTimeout(() => el.classList.remove('flash2'), 1600); } }, 40);
}
// n / N: next / previous finding, thread or note, across files in review order
function jumpItems(withResolved) {
  const m = model(), out = [];
  const files = dvFiles().filter((p) => m.byPath.has(p));
  const notes = notesNow().filter((n) => !n.commit && n.line);
  files.forEach((p, fi) => {
    const it = [];
    (m.findings.get(p) || []).filter((c) => !isDis(c)).forEach((c) => it.push({ kind: 'finding', path: p, line: c.line || 0, side: c.side === 'LEFT' ? 'o' : 'n', what: 'finding: ' + c.primary.title }));
    (m.threads.get(p) || []).filter((t) => !t.outdated && (withResolved || !t.resolved) && t.line != null).forEach((t) => it.push({ kind: 'thread', path: p, line: t.line, side: t.side === 'LEFT' ? 'o' : 'n', what: t.resolved ? 'resolved thread' : 'open thread' }));
    notes.filter((n) => n.path === p).forEach((n) => it.push({ kind: 'note', path: p, line: n.line, side: n.side, what: 'your note' }));
    it.sort((a, b) => a.line - b.line);
    it.forEach((x) => { x.fi = fi; out.push(x); });
  });
  return out;
}
function jumpStep(d) {
  if (!ui.diff || ui.diff.commit) return;
  let items = jumpItems();
  if (!items.length) items = jumpItems(true); // resolved threads only when nothing else exists
  if (!items.length) { toast('No findings, threads or notes to jump to'); return; }
  const files = dvFiles();
  const cur = ui.jump && ui.jump.path === ui.diff.path ? items.findIndex((x) => x.path === ui.jump.path && x.line === ui.jump.line && x.kind === ui.jump.kind) : -1;
  let i;
  if (cur >= 0) i = cur + d;
  else { const fi = Math.max(0, files.indexOf(ui.diff.path)); i = d > 0 ? items.findIndex((x) => x.fi >= fi) : (() => { let k = -1; items.forEach((x, j) => { if (x.fi <= fi) k = j; }); return k < 0 ? items.length - 1 : k; })(); if (i < 0) i = 0; }
  let wrapped = false;
  if (i >= items.length) { i = 0; wrapped = true; } else if (i < 0) { i = items.length - 1; wrapped = true; }
  const x = items[i];
  ui.jump = { path: x.path, line: x.line, kind: x.kind };
  if (x.path !== ui.diff.path) openDiff(x.path, x.line || null, x.side); else if (x.line) flashLine(x.line, x.side);
  else { const dm = document.querySelector('.dv-main'); if (dm) dm.scrollTop = 0; }
  toast(`${i + 1}/${items.length} \u00b7 ${x.what}${wrapped ? ' (wrapped)' : ''}`);
}
const isDis = (c) => ui.dismissed.has(c.key);
function toggleDismiss(key) {
  const c = S._cardMap.get(key); if (!c) return;
  const on = isDis(c);
  c.members.forEach((x) => { if (on) ui.dismissed.delete(x.id); else ui.dismissed.add(x.id); });
  if (ui.fEdit && ui.fEdit.key === key) ui.fEdit = null;
  bump();
}
// text for the clipboard / notes
function fenceFor(t) { let n = 3; (String(t).match(/`{3,}/g) || []).forEach((x) => { n = Math.max(n, x.length + 1); }); return '`'.repeat(n); }
function sugBlock(g) { // GitHub: a ```suggestion block (empty replacement deletes the lines); Bitbucket has no suggestions: plain fenced code
  const r = String(g.replacement ?? '').replace(/\r?\n$/, '');
  const f = fenceFor(r);
  return f + (isBb() ? '' : 'suggestion') + '\n' + (r === '' ? '' : r + '\n') + f;
}
const lineRef = (path, a, b) => (a ? `${path}:L${a}${b && b > a ? '-L' + b : ''}` : path);
const cardRef = (c) => lineRef(c.path, c.line, c.end_line) + (c.side === 'LEFT' && c.line ? ' (old)' : '');
// title + body of a card; a same_spot card keeps both agents' texts, each labelled with its own severity
function cardText(c) {
  if (c.agreement === 'same_spot') return c.members.map((x) => `**${agName(x.agent)} (${x.severity}): ${x.title}**\n\n${x.body}`).join('\n\n');
  return `**${c.severity}: ${c.primary.title}**\n\n${c.primary.body}`;
}
function suggestionText(c) { return `\`${lineRef(c.path, c.sug.start_line, c.sug.end_line)}\`\n\n${cardText(c)}\n\n${sugBlock(c.sug)}\n`; }
function findingText(c) { return `\`${cardRef(c)}\` \u2014 ${cardText(c)}\n`; }
function noteDraft(c) { return cardText(c) + (c.sug ? `\n\n${sugBlock(c.sug)}` : ''); }
const noteOf = (c) => notesNow().find((n) => n.src === c.key);
function openFEdit(key) { const c = S._cardMap.get(key); if (!c) return; ui.fEdit = { key, draft: noteDraft(c), fresh: true }; bump(); }
function saveFEdit() {
  const e = ui.fEdit; if (!e) return;
  const c = S._cardMap.get(e.key), text = (e.draft || '').trim();
  ui.fEdit = null;
  if (c && text) {
    const l = notesNow(), ex = l.find((n) => n.src === c.key);
    if (ex) { ex.text = text; toast('Note updated'); }
    else { l.push({ id: noteSeq++, path: c.path, line: c.line || null, end_line: c.end_line || null, side: c.side === 'LEFT' ? 'o' : 'n', commit: null, quote: '', text, src: c.key }); toast('Saved as note'); }
  }
  bump();
}
function focusFEdit() {
  if (!ui.fEdit) return;
  const ta = document.querySelector(ui.diff ? '#diffview .fe-ta' : '#panel .fe-ta');
  if (ta && (ui.fEdit.fresh || document.activeElement === document.body)) { ui.fEdit.fresh = false; ta.focus(); const n = ta.value.length; ta.setSelectionRange(n, n); }
}

/* ------------------------------------------------------------------ rendering: header etc. */
function setHtml(el, key, fn) { if (el._k === key) return false; el._k = key; el.innerHTML = fn(); return true; }

function renderHeader() {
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
      item(`<span class="stat"><span class="add">+${fmtN(p.additions || 0)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>`, 2) +
      item(`<span>${nF} file${nF === 1 ? '' : 's'}</span>`, 2) +
      item(`<span>${esc(nc)} commit${nc === 1 ? '' : 's'}</span>`, 1) +
      (nF ? item(`<span class="keep${ui.reviewed.size ? ' vwd' : ''}" title="Files you marked reviewed (press v, or the Reviewed button). Merely opening a file does not count.">${ui.reviewed.size}/${nF} reviewed</span>`, 0, 'keep') : '') + accelChips();
  } else if (S.stage !== 'idle') meta = '<span>Fetching pull request…</span>';
  else meta = '<span>Pick a pull request to visualize</span>';
  const pct = prog.total ? Math.round((100 * prog.done) / prog.total) : 0;
  let right = '';
  if (running) right += `<div class="progmsg"><span class="spinner"></span><b title="${esc(prog.message || '')}">${esc(prog.message || S.stage)}</b></div>`;
  else if (S.stats && S.stage === 'ready') right += `<div class="stats" title="AI usage for this PR">${esc(num(S.stats.ai_calls))} AI calls · $${num(S.stats.cost_usd).toFixed(2)} · ${(num(S.stats.elapsed_ms) / 1000).toFixed(0)}s</div>`;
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
function fitMeta() {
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

// small header chips that only exist when there is something to say
function reviewChip() {
  const ids = S.review_agents.map((a) => a.id).filter((id) => S.reviews[id] && (S.reviews[id].status !== 'idle' || ui.pending.has(id)));
  if (!ids.length) return '';
  const st = {}; ids.forEach((id) => { st[id] = agStatus(id); });
  const run = ids.filter((id) => st[id] === 'running'), done = ids.filter((id) => st[id] === 'done'), err = ids.filter((id) => st[id] === 'error');
  const tip = ids.map((id) => {
    const r = S.reviews[id];
    if (st[id] === 'running') return `${agLabel(id)}: running`;
    if (st[id] === 'error') return `${agLabel(id)}: failed${r.error ? ' (' + String(r.error).slice(0, 120) + ')' : ''}`;
    const c = agCounts(id), dis = cardsOf(id).filter(isDis).length;
    return `${agLabel(id)}: ${r.result ? String(r.result.verdict || '').replace('_', ' ') + ', ' : ''}${c.n || !dis ? c.text : '0 open'}${dis ? `, ${dis} dismissed` : ''}`;
  }).join('\n') + '\nPrivate, never posted. Click to read.';
  const tot = reviewCounts(openCards().filter((c) => c.agents.some((a) => done.includes(a))));
  const bad = tot.by.some(([sv]) => sv === 'critical' || sv === 'major');
  const nDisAll = cardsOf(null).filter(isDis).length;
  const seg = (id) => { // one agent: its open merged cards by its own severity, or "0 open · n dismissed" when everything was dismissed
    const c = agCounts(id), dis = cardsOf(id).filter(isDis).length;
    return c.n ? `${agName(id)} ${c.by[0][1]} ${c.by[0][0]}` : dis ? `${agName(id)} 0 open \u00b7 ${dis} dismissed` : `${agName(id)} clean`;
  };
  let full, cmp, cls, spin = '';
  const doneCmp = tot.n ? tot.by.slice(0, 2).map(([sv, k]) => `${k} ${sv}`).join(' \u00b7 ') + (tot.by.length > 2 ? ` +${tot.by.slice(2).reduce((a, x) => a + x[1], 0)}` : '') : nDisAll ? `0 open \u00b7 ${nDisAll} dismissed` : 'no findings';
  if (run.length) {
    spin = '<span class="spinner xs"></span>'; cls = 'accent';
    if (done.length) { // others already finished: keep showing their results
      full = [...ids.filter((id) => st[id] !== 'error').map((id) => (st[id] === 'running' ? `${agName(id)} reviewing\u2026` : seg(id))), ...err.map((id) => `${agName(id)} failed`)].join(' \u00b7 ');
      cmp = `${done.length === 1 ? agName(done[0]) + ' ' : ''}${doneCmp} \u00b7 ${run.length > 1 ? run.length + ' reviewing' : agName(run[0])}\u2026`;
      if (bad) cls = 'danger';
    } else {
      full = `Reviewing \u00b7 ${run.map(agName).join(', ')}\u2026`; cmp = `Reviewing${run.length > 1 ? ' (' + run.length + ')' : ' \u00b7 ' + agName(run[0])}\u2026`;
    }
  } else if (done.length) {
    cls = bad ? 'danger' : 'accent';
    full = 'Review \u00b7 ' + done.map(seg).join(' \u00b7 ') + (err.length ? ' \u00b7 ' + err.map(agName).join(', ') + ' failed' : '');
    cmp = 'Review \u00b7 ' + doneCmp + (err.length ? ` \u00b7 ${err.length} failed` : '');
  } else { cls = 'danger'; full = cmp = 'Review failed'; }
  return `<button class="chip ${cls} cbtn keep" data-act="goReview" title="${esc(tip)}">${spin}<span class="rvfull">${esc(full)}</span><span class="rvcmp">${esc(cmp)}</span></button>`;
}
function accelChips() {
  if (S.stage !== 'ready') return '';
  const m = model();
  let h = '';
  h += reviewChip();
  if (m.unmatched) h += `<button class="chip warn cbtn keep" data-d="4" data-act="descCheck" title="Where the PR description and the actual change do not line up: ${esc(m.unmatchedText)}. Click for details.">${m.unmatched} mismatch${m.unmatched > 1 ? 'es' : ''}</button>`;
  if (m.sinceFiles) h += `<button class="chip accent cbtn keep wide ${ui.sinceMode ? 'on' : ''}" data-d="3" data-act="toggleSince" title="Toggle: only files changed since your last review (d)">Since review &middot; ${m.sinceFiles.size} file${m.sinceFiles.size === 1 ? '' : 's'}</button>`;
  const nn = notesNow().length;
  if (nn) h += `<button class="chip cbtn keep ${ui.pop === 'notes' ? 'on' : ''}" data-d="5" data-act="notesPop" title="Your private notes (m)">${nn} note${nn > 1 ? 's' : ''}</button>`;
  if (m.files.length && !m.provisional) {
    const left = m.files.reduce((a, f) => a + (ui.reviewed.has(f.path) ? 0 : estMin(f)), 0);
    if (left > 0 || ui.reviewed.size) h += `<span class="keep" title="Rough estimate for the files you have not marked reviewed: non-noise lines x file kind x risk, about 40 lines per minute">${left > 0 ? fmtMin(left) + ' left' : 'nothing left'}</span>`;
  }
  return h;
}

function renderPop() {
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

function renderBanner() {
  const el = $('banner');
  const w = S.watch, nw = (w && w.new_commits) || [];
  const watchVisible = nw.length && ui.watchDismissed !== w.latest_head_sha;
  const key = [S.stage, S.error, ui.errDismissed, watchVisible, nw.length, w && w.latest_head_sha, pendingOpen, devNotice, foreign && foreign.url, pin].join('|');
  if (el._k === key) return;
  el._k = key;
  let h = '';
  if (devNotice) h += `<div class="banner warn"><div class="grow"><b>Mock mode unavailable</b><small style="color:var(--text)">${esc(devNotice)}</small></div><button class="btn ghost" data-act="dismissDev">Dismiss</button></div>`;
  if (foreign) h += `<div class="banner watch"><div class="grow">Another window opened ${esc(prLabel(foreign.url))}<small>This window shows ${esc(pin ? prLabel(pin) : 'another PR')}. Switch to follow the other one, or stay here.</small></div><button class="btn primary" data-act="foreignSwitch">Switch</button><button class="btn" data-act="foreignStay">Stay</button></div>`;
  if (pendingOpen) h += `<div class="banner watch"><div class="grow">Open ${esc(prLabel(pendingOpen))} and analyse it?<small>Requested by the page address. This starts AI calls on your account, so vpr asks first.</small></div><button class="btn primary" data-act="confirmOpen">Analyse</button><button class="btn ghost" data-act="dismissOpen">Dismiss</button></div>`;
  if (S.stage === 'error') h += `<div class="banner error"><div class="grow"><b>Something went wrong</b><small style="color:var(--text);white-space:pre-wrap">${esc(S.error || 'Unknown error')}</small></div>${S.pr ? `<button class="btn" data-act="reanalyze">Retry</button>` : ''}<button class="btn" data-act="openInbox">Open another PR</button></div>`;
  if (S.stage !== 'error' && S.error && ui.errDismissed !== S.error) h += `<div class="banner warn"><div class="grow"><b>Warning</b><small style="color:var(--text);white-space:pre-wrap">${esc(S.error)}</small></div><button class="btn ghost" data-act="dismissErr">Dismiss</button></div>`;
  if (watchVisible) h += `<div class="banner watch"><div class="grow">${nw.length} new commit${nw.length > 1 ? 's' : ''} pushed to this PR<small>${esc(nw.map((c) => c.short_sha + ' ' + (c.message || '').split('\n')[0]).join(' · '))}</small></div><button class="btn" data-act="showNew">View</button><button class="btn primary" data-act="reanalyze">Re-analyze</button><button class="btn ghost" data-act="dismissWatch">Dismiss</button></div>`;
  el.innerHTML = h;
}

let notifiedSha = null, askedPerm = false;
function maybeNotify() {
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
function askPermission() {
  if (askedPerm) return; askedPerm = true;
  try { if ('Notification' in window && Notification.permission === 'default') Notification.requestPermission(); } catch (e) { /* ignore */ }
}

function renderTimelineStrip() {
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
    (compact ? `<div class="tl-cur">${selC ? `<b>${l.indexOf(selC) + 1}/${l.length}</b> <code>${esc(selC.short_sha)}</code> ${esc((selC.message || '').split('\n')[0])}<small>${esc(selC.author)} · ${ago(selC.date)}</small>` : `<span class="empty">${l.length} commits — pick one to highlight the files it touched</span>`}</div><div class="tl-dots">` : '') +
    (l.length ? l.map(item).join('') : '<span class="empty">No commit information.</span>') +
    (compact ? '</div>' : '') +
    `<span class="empty" style="align-self:center;flex:none"><span class="kbd">[</span> <span class="kbd">]</span> step</span>`;
  el.scrollLeft = sc;
  const sd = el.querySelector('.tl-dots .sel'); if (sd) sd.scrollIntoView({ inline: 'nearest', block: 'nearest' });
}

/* ------------------------------------------------------------------ rendering: panel */
const kchip = (k) => `<span class="kchip" style="--c:var(--rel-${esc(k)}, var(--rel-related))">${esc(k)}</span>`;
const riskTag = (r) => `<span class="risk ${esc(r || 'none')}">${esc(r || (S && S.stage === 'ready' ? 'n/a' : 'pending'))}</span>`;

function renderPanel() {
  const el = $('panel');
  const key = S._sig + '|' + uiv;
  if (el._k === key) return;
  el._k = key;
  const top = el.scrollTop;
  const sel = ui.sel;
  const m = model();
  let h = '';
  if (sel.type === 'file' && m.byPath.has(sel.path)) h = filePanel(m, m.byPath.get(sel.path));
  else if (sel.type === 'group' && m.groupById.has(sel.id)) h = groupPanel(m, m.groupById.get(sel.id));
  else if (sel.type === 'commit') h = commitPanel(m, sel.sha);
  else h = prPanel(m);
  el.innerHTML = h;
  el.scrollTop = ui.panelTop ? 0 : top;
  ui.panelTop = false;
  focusFEdit();
}

// per-commit stats (commit views must not show the PR's totals)
function commitStat(sha, p) {
  const cc = sha && commitCache.get(sha);
  const x = cc && cc.data && (cc.data.files || []).find((y) => y.path === p);
  return x ? { additions: x.additions, deletions: x.deletions } : null;
}
const fileMark = (p) => (ui.reviewed.has(p) ? `<span class="vchk" title="Reviewed">${ic('check')}</span> ` : ui.seen.has(p) ? `<span class="seen" title="Opened, not marked reviewed">${ic('circle-dot')}</span> ` : '');
const sevBadge = (fl, cls) => { const ws = worstSev(fl); return fl.length ? `<span class="badge sv sev-${ws}${cls ? ' ' + cls : ''}" title="${fl.length} AI finding${fl.length > 1 ? 's' : ''} (worst: ${ws})">${fl.length}</span>` : ''; };
const statHtml = (s, cls) => (s ? `<span class="stat${cls ? ' ' + cls : ''}"><span class="add">+${num(s.additions)}</span> <span class="del">&minus;${num(s.deletions)}</span></span>` : '');
function fileRow(m, f, sha) {
  const d = dirname(f.path);
  return `<div class="row" ${RB} data-act="selFile" data-path="${esc(f.path)}" title="${esc(f.path)}"><span class="dot ${esc(fRisk(f))}"></span><span class="nm">${fileMark(f.path)}${esc(disp(f.path))}${d ? ` <small>${esc(d)}</small>` : ''}</span>${sevBadge(openFindings(m, f.path))}${statHtml(sha ? commitStat(sha, f.path) : f)}</div>`;
}

const fmtDur = (ms) => { const t = Math.max(0, Math.round(num(ms) / 1000)); return t < 60 ? t + 's' : Math.floor(t / 60) + 'm ' + String(t % 60).padStart(2, '0') + 's'; };
const VERDICT = { approve: 'Approve', comment: 'Comment', request_changes: 'Request changes' };
// state.review_estimate = { <agent>: { input_chars, est_cost_usd|null } }: dollars for pay-per-token agents, "uses your plan" for flat-rate ones; absent on older backends
function estHtml(id) {
  const e = S.review_estimate && S.review_estimate[id];
  if (!e || typeof e !== 'object') return '';
  if (e.est_cost_usd != null && Number.isFinite(+e.est_cost_usd)) return `<span class="agest" title="Rough estimate from the size of the diff (${fmtN(e.input_chars)} characters of input). Actual cost may differ.">\u2248$${(+e.est_cost_usd).toFixed(2)}</span>`;
  return `<span class="agest" title="No per-run charge: runs against your ${esc(agName(id))} subscription.">uses your ${esc(agName(id))} plan</span>`;
}
function agentRow(a, sel, ready) {
  const r = S.reviews[a.id] || { status: 'idle' }, st = agStatus(a.id), run = st === 'running', can = a.available !== false;
  const nF = ((r.result && r.result.findings) || []).length;
  let stl;
  if (!can) stl = '<span class="agst-off">Unavailable</span>';
  else if (run) stl = `<span class="spinner xs"></span><span>Running <b data-elapsed="${esc(a.id)}">${fmtDur(Date.now() - (ui.rvT0.get(a.id) || Date.now()))}</b></span>`;
  else if (r.status === 'error') stl = '<span class="aerr">Failed</span>';
  else if (r.status === 'done' && r.result) {
    const cost = r.cost_usd != null ? '$' + num(r.cost_usd).toFixed(2) : r.tokens != null ? fmtN(r.tokens) + ' tokens' : '';
    stl = `<span class="verdict sm ${esc(r.result.verdict)}">${esc(VERDICT[r.result.verdict] || r.result.verdict)}</span><span>${nF} finding${nF === 1 ? '' : 's'}</span>${r.duration_ms != null ? `<span>${fmtDur(r.duration_ms)}</span>` : ''}${cost ? `<span>${esc(cost)}</span>` : ''}`;
  } else stl = '<span class="agst-idle">Not run yet</span>';
  const btn = r.status === 'done' ? 'Re-run' : r.status === 'error' ? 'Retry' : 'Run';
  return `<div class="agrow${can ? '' : ' off'}"><label class="agchk"${can ? '' : ` title="${esc(a.reason || 'Not available')}"`}><input type="checkbox" data-agent="${esc(a.id)}" ${sel.has(a.id) && can ? 'checked' : ''} ${can && !run ? '' : 'disabled'}>${agMark(a.id)}<span class="aglabel">${esc(a.label || agName(a.id))}</span>${estHtml(a.id)}</label><span class="agst">${stl}</span>${can ? `<button class="btn sm ghost" data-act="runAgent" data-agent="${esc(a.id)}" ${run || !ready ? 'disabled' : ''} title="${btn} only ${esc(agLabel(a.id))}">${btn}</button>` : ''}</div>${r.status === 'error' && can && !run ? `<div class="errbox sm">${esc(r.error || 'Review failed')}</div>` : ''}`;
}
function reviewSection(m) {
  const ready = S.stage === 'ready';
  if (!m.files.length) return `<div class="review"><div class="rh">AI review</div><div class="rb"><p class="lead" style="margin:0">Nothing to review: this PR has no file changes.</p></div></div>`;
  const agents = S.review_agents, sel = selAgents();
  const priv = `<span class="priv" title="Suggestions only. vpr has no write access to the PR.">Private, never posted</span>`;
  const withRes = agents.filter((a) => S.reviews[a.id] && S.reviews[a.id].result);
  const nSel = agents.filter((a) => sel.has(a.id) && a.available !== false && agStatus(a.id) !== 'running').length;
  let body = `<div class="agents">${agents.map((a) => agentRow(a, sel, ready)).join('')}</div>
    <div class="actions runrow"><button class="btn" data-act="runReview" ${ready && nSel ? '' : 'disabled'}>Run review</button><span class="empty" style="padding:0">${!ready ? 'available when analysis is ready' : nSel ? `${nSel} agent${nSel > 1 ? 's' : ''} selected` : 'select an agent to run'}</span></div>`;
  if (!withRes.length && !agents.some((a) => agStatus(a.id) !== 'idle')) body += `<p class="lead" style="margin-top:var(--sp-4)">Independent passes over the full diff by your local agent CLIs. Kept in memory until vpr exits and never posted anywhere: use "Copy as suggestion" / "Copy as comment" or "Add to notes" and write your own review.</p>`;
  withRes.forEach((a) => {
    const r = S.reviews[a.id], fk = 'sum:' + a.id;
    body += `<details class="fold agsum" data-fold="${esc(fk)}" ${ui.folds.has(fk) ? 'open' : ''}><summary>${agMark(a.id)}<span>${esc(agName(a.id))}'s summary</span></summary><div class="md in">${md(r.result.summary)}</div></details>`;
  });
  const cards = S._cards || [];
  if (withRes.length) {
    const multi = withRes.length > 1;
    let f = ui.rvFilter;
    if (!multi || (f !== 'all' && f !== 'agreed' && !withRes.some((a) => a.id === f))) f = 'all';
    const shown = cards.filter((c) => f === 'all' || (f === 'agreed' ? c.agreement === 'same_issue' : c.agents.includes(f)));
    const nAg = cards.filter((c) => c.agreement === 'same_issue').length, nSp = cards.filter((c) => c.agreement === 'same_spot').length, nDis = cards.filter(isDis).length;
    if (multi) {
      const pill = (id, label, n) => `<button class="pill" data-act="rvFilter" data-f="${esc(id)}" aria-pressed="${f === id}">${label}<span class="n">${n}</span></button>`;
      body += `<div class="pills" role="group" aria-label="Filter findings">${pill('all', 'All', cards.length)}${withRes.map((a) => pill(a.id, esc(agName(a.id)), cards.filter((c) => c.agents.includes(a.id)).length)).join('')}${pill('agreed', 'Agreed', nAg)}</div>`;
    }
    body += `<div class="fsum">${cards.length} finding${cards.length === 1 ? '' : 's'}${multi ? ` from ${withRes.length} agents · ${nAg} agreed${nSp ? ` · ${nSp} same spot` : ''}` : ''}${nDis ? ` · ${nDis} dismissed` : ''}${f !== 'all' ? ` · showing ${shown.length}` : ''}</div>`;
    body += shown.length ? `<div class="flist">${shown.map((c) => findingHtml(c, 'list')).join('')}</div>` : `<p class="lead">${cards.length ? 'No findings match this filter.' : 'No findings.'}</p>`;
  }
  return `<div class="review"><div class="rh">AI review${priv}</div><div class="rb">${body}</div></div>`;
}
// mini diff for a suggestion: the current new-side lines (from the file's hunks) against the replacement
function sugDiffHtml(c) {
  const g = c.sug; if (!g) return '';
  const f = model().byPath.get(c.path);
  const cur = new Map();
  ((f && f.hunks) || []).forEach((h) => h.lines.forEach((l) => { if (l.kind !== 'del' && l.new) cur.set(l.new, String(lineText(l)).replace(/\r$/, '')); }));
  const old = []; for (let n = g.start_line; n <= g.end_line && old.length < 200; n++) old.push([n, cur.has(n) ? cur.get(n) : '']);
  const r = String(g.replacement ?? '').replace(/\r?\n$/, ''), neu = r === '' ? [] : r.split('\n');
  const ix = old.length === neu.length ? old.map((o, i) => ixPair(o[1], neu[i])) : [];
  const rows = old.map((o, i) => `<tr class="del"><td class="ln">${o[0]}</td><td class="sg">&minus;</td><td class="tx">${ix[i] ? ix[i][0] : esc(o[1])}</td></tr>`).join('') +
    neu.map((t, i) => `<tr class="add"><td class="ln"></td><td class="sg">+</td><td class="tx">${ix[i] ? ix[i][1] : esc(t)}</td></tr>`).join('');
  return `<div class="sugd" tabindex="0" role="group" aria-label="Suggested change (scrollable)"><div class="sh">Suggested change<span class="mono">${esc(lineRef(basename(c.path), g.start_line, g.end_line))}</span>${neu.length ? '' : '<span class="del-note">deletes these lines</span>'}</div><table aria-label="Suggested change"><tbody>${rows}</tbody></table></div>`;
}
// one finding card (merged across agents). mode: 'list' (PR panel), 'file' (file panel), 'diff' (inline)
function findingHtml(c, mode) {
  const dis = isDis(c), p = c.primary, ed = ui.fEdit && ui.fEdit.key === c.key ? ui.fEdit : null;
  const rng = c.line ? c.line + (c.end_line ? '–' + c.end_line : '') : '';
  const side = c.side === 'LEFT' ? ' <span class="chip sd" title="This finding is about the old (removed) side of the diff">old side</span>' : '';
  let loc;
  if (mode === 'diff') loc = c.line ? `<span class="loc mono">line ${rng}</span>${side}` : '<span class="loc">file-level</span>';
  else loc = `<button class="lnk mono" data-act="${c.line ? 'openDiffLine' : 'viewDiff'}" data-path="${esc(c.path)}" data-line="${esc(c.line || '')}" data-side="${c.side === 'LEFT' ? 'o' : 'n'}" title="${esc(c.path)}">${esc(mode === 'file' ? (c.line ? 'line ' + rng : 'file-level') : basename(c.path) + (c.line ? ':' + rng : ''))}</button>${side}`;
  const spot = c.agreement === 'same_spot';
  const alts = spot ? '' : c.members.slice(1).map((x) => { const k = 'alt:' + c.key + ':' + x.id; return `<details class="fold alt" data-fold="${esc(k)}" ${ui.folds.has(k) ? 'open' : ''}><summary>${agMark(x.agent)}<span>also reported: ${mdi(x.title)}</span></summary><div class="md in">${md(x.body)}</div></details>`; }).join('');
  const names = c.agents.map(agName).join(' and ');
  const note = noteOf(c);
  const tag = c.agreement === 'same_issue' ? `<span class="agreed" title="${esc(names + ' both flagged this same issue')}">${ic('check')}Both agree</span>`
    : spot ? `<span class="spotchip" title="${esc(names + ' flagged the same lines, but not necessarily for the same reason: severities differ')}">Same spot</span>` : '';
  const top = spot && c.topSeverity !== c.severity ? `<span class="sevc sev-${esc(c.topSeverity)}" title="Highest severity given at this spot">${esc(c.topSeverity)}</span>` : '';
  const head = `<div class="ch">${ic('alert')}<span class="ctag">${esc(c.severity)}</span>${top}${c.agents.map(agMark).join('')}${tag}${note ? `<span class="innote" title="Saved as a private note">${ic('check')}in notes</span>` : ''}<span class="grow"></span>${loc}</div>`;
  const spotLine = spot ? `<div class="spotline">${c.members.map((x) => `<span>${esc(agName(x.agent))} <b class="sev-${esc(x.severity)}">${esc(x.severity)}</b></span>`).join('<i>\u00b7</i>')}</div>` : '';
  const title = spot ? '' : `<div class="ftitle">${mdi(p.title)}</div>`;
  const bodies = spot ? c.members.map((x) => `<div class="fmem"><div class="fmh">${agMark(x.agent)}<span class="sevc sev-${esc(x.severity)}">${esc(x.severity)}</span><span class="ft">${mdi(x.title)}</span></div><div class="fb md">${md(x.body)}</div></div>`).join('') : `<div class="fb md">${md(p.body)}</div>`;
  let rest;
  if (ed) rest = `<div class="fedit"><textarea class="fe-ta" rows="9" spellcheck="false" aria-label="Edit this finding as a private note">${esc(ed.draft)}</textarea><div class="fa"><button class="btn sm" data-act="saveFEdit">Save as note</button><button class="btn sm ghost" data-act="cancelFEdit">Cancel</button><span class="chint">Ctrl+Enter saves, Esc cancels. Saved as a private note at ${esc(lineRef(basename(c.path), c.line, c.end_line))}.</span></div></div>`;
  else rest = `${spotLine}${sugDiffHtml(c)}${bodies}${alts}<div class="fa">${c.sug ? `<button class="btn sm primary" data-act="copySug" data-k="${esc(c.key)}" title="Markdown comment with a ${isBb() ? 'fenced code block' : 'GitHub suggestion block'}">Copy as suggestion</button>` : `<button class="btn sm" data-act="copyFinding" data-k="${esc(c.key)}">Copy as comment</button>`}${note ? `<button class="btn sm" data-act="openNote" data-k="${esc(c.key)}" title="Open this note in your private notes">Open note</button>` : `<button class="btn sm" data-act="noteFinding" data-k="${esc(c.key)}">Add to notes</button>`}<button class="btn sm ghost" data-act="editFinding" data-k="${esc(c.key)}">Edit</button><button class="btn sm ghost" data-act="dismiss" data-k="${esc(c.key)}">${dis ? 'Restore' : 'Dismiss'}</button></div>`;
  const dismissedView = `<div class="fa"><button class="btn sm ghost" data-act="dismiss" data-k="${esc(c.key)}">Restore</button></div>`;
  // with a suggestion the mini diff comes first (it is the point of the card); the explanation follows
  const sugFirst = c.sug && !ed;
  if (sugFirst) rest = `${spotLine}${sugDiffHtml(c)}${bodies}${alts}` + rest.slice(rest.indexOf('<div class="fa">'));
  return `<div class="callout finding sev-${esc(c.severity)}${dis ? ' dismissed' : ''}${c.agreed ? ' has-agree' : ''}${spot ? ' has-spot' : ''}${c.sug ? ' has-sug' : ''}">${head}${title}${dis && !ed ? (spot ? c.members.map((x) => `<div class="fmem"><div class="fmh">${agMark(x.agent)}<span class="sevc sev-${esc(x.severity)}">${esc(x.severity)}</span><span class="ft">${mdi(x.title)}</span></div></div>`).join('') : '') + dismissedView : rest}</div>`;
}

function prPanel(m) {
  const p = S.pr;
  if (!p) return `<div class="pn"><h2>Loading…</h2><div class="skel"></div><div class="skel" style="width:70%"></div></div>`;
  const nComments = (p.comments || []).length;
  const tl = allCommits().length + nComments;
  let h = `<div class="pn"><h2>${esc(p.title)}</h2><div class="sub"><span>#${esc(p.number)}</span><span>by ${esc(p.author)}</span><span>${ago(p.updated_at)}</span>${(p.reviewers || []).length ? `<span title="Reviewers">reviewers: ${esc(p.reviewers.join(', '))}</span>` : ''}</div>${(p.labels || []).length ? `<div class="chips">${p.labels.map((l) => `<span class="chip label">${esc(l)}</span>`).join('')}</div>` : ''}
    <div class="tabs"><button class="tab ${ui.tab === 'overview' ? 'on' : ''}" data-act="tab" data-tab="overview">Overview</button><button class="tab ${ui.tab === 'timeline' ? 'on' : ''}" data-act="tab" data-tab="timeline">Timeline<span class="chip">${tl}</span></button></div>`;
  if (ui.tab === 'timeline') return h + timelineTab(m) + '</div>';
  // overview
  const g = S.graph;
  h += `<h3>AI overview<span class="grow"></span></h3>`;
  if (g && g.overview) {
    const blocks = String(g.overview).split(/\n\s*\n/);
    let fi = blocks.findIndex((b) => b.trim() && !/^\s*#/.test(b));
    if (fi < 0) fi = 0;
    const lead = blocks.slice(0, fi + 1).join('\n\n'), rest = blocks.slice(fi + 1).join('\n\n').trim();
    h += `<div class="md">${md(lead)}</div>`;
    if (rest) h += `<details class="fold"><summary>Full overview</summary><div class="in md">${md(rest)}</div></details>`;
  }
  else if (S.stage === 'error') h += `<p class="pending">No AI overview available.</p>`;
  else if (S.stage === 'ready') h += `<p class="pending">AI overview unavailable (see warning).</p>`;
  else h += `<div class="skel"></div><div class="skel" style="width:85%"></div><div class="skel" style="width:60%"></div><p class="pending">${esc((S.progress && S.progress.message) || 'Analyzing…')}</p>`;
  if (m.groups.length) {
    const nv = m.order.filter((x) => ui.reviewed.has(x)).length;
    const nextP = m.order.find((x) => !ui.reviewed.has(x));
    const sg = m.fileGroup.get(nextP || m.order[0]);
    if (!m.provisional && m.order.length) h += `<div class="actions startrow"><button class="btn primary big" data-act="startReview">${nextP ? (nv ? 'Continue review' : 'Start review') : 'Review again'}: ${sg.n}. ${esc(sg.title)} ${ic('arrow-right')}</button><span class="empty" style="padding:0">${nv}/${m.order.length} reviewed</span></div>`;
    h += `<h3>${m.provisional ? 'Areas (provisional)' : 'Review order'}<span class="grow"></span></h3><div class="list">` +
      m.groups.map((gr) => { const nvg = reviewedOf(gr); return `<div class="row" ${RB} data-act="selGroup" data-id="${esc(gr.id)}"><span class="num">${gr.n}</span><div class="tx"><b>${esc(gr.title)}</b><div>${gr.files.length} files · <span class="add">+${gr.add}</span> <span class="del">&minus;${gr.del}</span> · <span class="${nvg === gr.files.length ? 'vwd' : ''}">${nvg}/${gr.files.length} reviewed</span></div></div>${gr.risk.high ? `<span class="risk high">${gr.risk.high} high</span>` : ''}</div>`; }).join('') + '</div>';
  }
  if (m.untestedMany) h += `<p class="empty" style="padding:0;margin:8px 0">${m.untestedMany} code files have no test changes</p>`;
  h += reviewSection(m);
  if (p.body && p.body.trim()) h += `<details class="fold" ${!g ? 'open' : ''}><summary>PR description</summary><div class="in md">${md(p.body)}</div></details>`;
  h += descCheckHtml(m);
  const gen = (p.comments || []);
  if (gen.length) {
    const bots = gen.filter((c) => isBot(c.author)), hum = gen.filter((c) => !isBot(c.author)).sort((a, b) => (Date.parse(a.created_at) || 0) - (Date.parse(b.created_at) || 0));
    h += `<h3>Comments (${gen.length})<span class="grow"></span></h3>`;
    if (hum.length > 5) h += `<details class="fold" data-fold="cmt"${ui.folds.has('cmt') ? ' open' : ''}><summary>${hum.length - 3} earlier comments</summary><div class="in">${hum.slice(0, -3).map((c) => commentHtml(c)).join('')}</div></details>` + hum.slice(-3).map((c) => commentHtml(c)).join('');
    else h += hum.map((c) => commentHtml(c)).join('');
    if (bots.length) h += `<details class="fold" data-fold="bots"${ui.folds.has('bots') ? ' open' : ''}><summary>${bots.length} bot comment${bots.length > 1 ? 's' : ''}</summary><div class="in">${bots.map((c) => commentHtml(c)).join('')}</div></details>`;
  }
  h += `<h3>Details<span class="grow"></span></h3><dl class="kvs"><dt>Branch</dt><dd class="mono">${esc(p.base)} &larr; ${esc(p.head)}</dd><dt>Reviewers</dt><dd>${esc((p.reviewers || []).join(', ') || '—')}</dd>${(p.labels || []).length ? `<dt>Labels</dt><dd>${p.labels.map((l) => `<span class="chip label">${esc(l)}</span>`).join(' ')}</dd>` : ''}<dt>Assignees</dt><dd>${esc((p.assignees || []).join(', ') || '—')}</dd><dt>Created</dt><dd>${dt(p.created_at)}</dd><dt>Updated</dt><dd>${dt(p.updated_at)}</dd></dl>`;
  { // re-analyze: reachable without a banner; second click confirms (no modal)
    const c = S.stats && num(S.stats.cost_usd) > 0 ? ' (~$' + num(S.stats.cost_usd).toFixed(2) + ')' : '';
    const busyNow = ['fetching', 'categorizing', 'relating'].includes(S.stage);
    h += `<div class="reana">${ui.reanaArm ? `<span>This re-runs the AI analysis${esc(c)}.</span><button class="btn sm" data-act="reanalyzeGo">Re-analyze</button><button class="btn sm ghost" data-act="reanalyzeNo">Cancel</button>` : `<span>Analysis out of date or wrong?</span><button class="btn sm ghost lnkbtn" data-act="reanalyzeArm" ${busyNow ? 'disabled' : ''}>Re-analyze</button>`}</div>`;
  }
  return h + '</div>';
}
function descCheckHtml(m) {
  const dc = S.description_check;
  if (!dc) return '';
  const claims = dc.claims || [], un = dc.unmentioned || [];
  if (!claims.length && !un.length) return '';
  const st = { implemented: ['ok', 'implemented'], partial: ['warn', 'partial'], not_found: ['danger', 'not found'] };
  const pl = (paths) => (paths || []).map((x) => (m.byPath.has(x) ? `<button class="rchip" data-act="selFile" data-path="${esc(x)}" title="${esc(x)}">${esc(disp(x))}</button>` : '')).join('');
  return `<details class="fold" data-fold="desc" ${ui.folds.has('desc') ? 'open' : ''}><summary>Description check${m.unmatched ? ` <span class="chip warn" style="margin-left:6px">${esc(m.unmatchedText)}</span>` : ' <span class="chip ok" style="margin-left:6px">all matched</span>'}</summary><div class="in dcheck">
    ${claims.map((c) => { const [cls, lbl] = st[c.status] || ['', c.status]; return `<div class="claim"><span class="chip ${cls}">${esc(lbl)}</span><div class="ct">${mdi(c.text)}${(c.evidence || []).length ? `<div class="ev">${pl(c.evidence)}</div>` : ''}</div></div>`; }).join('')}
    ${un.length ? `<h4>Changed but not mentioned in the description</h4>${un.map((u) => `<div class="claim"><span class="chip">unmentioned</span><div class="ct">${mdi(u.summary)}${(u.paths || []).length ? `<div class="ev">${pl(u.paths)}</div>` : ''}</div></div>`).join('')}` : ''}
  </div></details>`;
}
function commentHtml(c, inTimeline) {
  return `<div class="tle${inTimeline ? '' : ' cmtle'}"><div class="th"><b>${esc(c.author)}</b><span>${inTimeline ? 'commented ' : ''}${ago(c.created_at)}</span>${c.path ? `<button class="lnk" data-act="selFileLine" data-path="${esc(c.path)}" data-line="${esc(c.line || '')}">${esc(c.path)}${c.line ? ':' + esc(c.line) : ''}</button>` : ''}</div><div class="tb2 cmt md">${md(c.body)}</div></div>`;
}
function timelineTab(m) {
  const p = S.pr;
  const items = [];
  allCommits().forEach((c) => items.push({ t: Date.parse(c.date) || 0, k: c._new ? 'n' : 'c', c }));
  (p.comments || []).forEach((c) => items.push({ t: Date.parse(c.created_at) || 0, k: 'm', c }));
  items.sort((a, b) => a.t - b.t);
  if (!items.length) return '<p class="empty">Nothing yet.</p>';
  return `<div class="tlist">` + items.map((it) => {
    if (it.k === 'm') return commentHtml(it.c, true);
    const c = it.c;
    return `<div class="tle ${it.k}"><div class="th"><b>${esc(c.author)}</b><span>${it.k === 'n' ? 'pushed' : 'committed'} ${ago(c.date)}</span><code>${esc(c.short_sha)}</code>${it.k === 'n' ? '<span class="chip warn">new — not analyzed yet</span>' : ''}</div><div class="tb2 cm" ${RB} data-act="selCommit" data-sha="${esc(c.sha)}">${esc((c.message || '').split('\n')[0])}</div></div>`;
  }).join('') + '</div>';
}

function groupPanel(m, g) {
  const total = g.files.length || 1;
  const rb = ['high', 'medium', 'low', 'none'].map((r) => (g.risk[r] ? `<i style="width:${(100 * g.risk[r]) / total}%;background:var(--risk-${r})" title="${g.risk[r]} ${r}"></i>` : '')).join('');
  const col = isCollapsed(m, g.id);
  const files = g.files.map((p) => m.byPath.get(p)).filter(Boolean);
  const nf = files.reduce((a, f) => a + openFindings(m, f.path).length, 0);
  return `<div class="pn"><div class="crumbline"><button class="lnk" data-act="selPr">${ic('arrow-left')} PR overview</button></div>
    <h2 style="margin-top:var(--sp-4)"><span class="num-c lg">${g.n}</span>${esc(g.title)}</h2>
    <div class="sub"><span>${g.files.length} files</span><span class="stat"><span class="add">+${g.add}</span> <span class="del">&minus;${g.del}</span></span><span class="${reviewedOf(g) === g.files.length && g.files.length ? 'vwd' : ''}">${reviewedOf(g)}/${g.files.length} reviewed</span>${!m.provisional && files.some((f) => estMin(f) > 0) ? `<span title="Rough estimate of the time to review this group">${fmtMin(files.reduce((a, f) => a + estMin(f), 0))}</span>` : ''}${nf ? `${sevBadge(files.flatMap((f) => openFindings(m, f.path)))}<span>findings</span>` : ''}${m.provisional ? '<span class="chip">provisional</span>' : ''}</div>
    <div class="riskbar" title="Risk distribution">${rb}</div>
    <div class="sub" style="font-size:11.5px">${['high', 'medium', 'low'].filter((r) => g.risk[r]).map((r) => `<span><span class="dot ${r}"></span> ${g.risk[r]} ${r}</span>`).join('')}${g.risk.none ? `<span>${g.risk.none} unanalyzed</span>` : ''}</div>
    ${g.summary ? `<h3>Summary<span class="grow"></span></h3><div class="md">${md(g.summary)}</div>` : m.provisional && S.stage !== 'ready' ? '<p class="pending" style="margin-top:14px">Waiting for the grouping pass…</p>' : ''}
    ${ui.focus === g.id ? '' : `<div class="actions"><button class="btn" data-act="diveGroup" data-id="${esc(g.id)}">Dive in <span class="kbd">dbl-click</span></button><button class="btn" data-act="toggleCollapse" data-id="${esc(g.id)}">${col ? 'Expand in map' : 'Collapse in map'}</button></div>`}
    <h3>Files<span class="grow"></span></h3><div class="list">${files.map((f) => fileRow(m, f)).join('')}</div></div>`;
}

function filePanel(m, f) {
  const a = f.analysis;
  const g = m.fileGroup.get(f.path);
  const out = m.relOut.get(f.path) || [], inn = m.relIn.get(f.path) || [];
  const fl = m.findings.get(f.path) || [];
  const relRow = (r, dir) => { const other = dir === 'out' ? r.to : r.from; return `<div class="relrow" ${RB} data-act="selFile" data-path="${esc(other)}"><div class="top">${kchip(r.kind)}${ic(dir === 'out' ? 'arrow-right' : 'arrow-left')}<span class="mono" title="${esc(other)}">${esc(other)}</span></div><div class="why">${mdi(r.reason || '')}</div></div>`; };
  const cs = ui.commit ? commitFiles(allCommits().find((c) => c.sha === ui.commit)) : null;
  return `<div class="pn"><div class="crumbline"><button class="lnk" data-act="selPr">${ic('arrow-left')} PR</button>${g ? `${ic('chevron-right', 'sep')}<button class="lnk" data-act="selGroup" data-id="${esc(g.id)}">${g.n}. ${esc(g.title)}</button>` : ''}</div>
    <div class="path">${f.old_path ? `<span class="old">${esc(f.old_path)}</span>` : ''}${esc(f.path)}</div>
    <div class="sub"><span class="chip ${f.status === 'added' ? 'ok' : f.status === 'deleted' ? 'danger' : f.status === 'renamed' ? 'accent' : ''}">${esc(f.status)}</span><span class="stat"><span class="add">+${num(f.additions)}</span> <span class="del">&minus;${num(f.deletions)}</span></span><span>${esc(fKind(f))}</span>${a && a.category ? `<span class="chip">${esc(a.category)}</span>` : ''}${f.binary ? '<span class="chip">binary</span>' : ''}</div>
    <div class="actions"><button class="btn primary" data-act="viewDiff" data-path="${esc(f.path)}">View diff <span class="kbd">Enter</span></button>${cs && cs.includes(f.path) ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(f.path)}">This commit's change</button>` : ''}</div>
    <h3>Summary<span class="grow"></span>${riskTag(a && a.risk)}</h3>
    ${a ? `<div class="md"><p>${mdi(a.summary)}</p></div>` : S.stage === 'ready' ? '<p class="pending">Not analyzed (AI failed).</p>' : `<div class="skel"></div><div class="skel" style="width:75%"></div><p class="pending">Not analyzed yet.</p>`}
    ${fileFlags(m, f)}
    ${a && a.risk_reason ? `<div class="sub" style="margin-top:var(--sp-3)"><span>Risk: ${mdi(a.risk_reason)}</span></div>` : ''}
    ${a && a.key_changes && a.key_changes.length ? `<h3>Key changes<span class="grow"></span></h3><ul class="keys">${a.key_changes.map((k) => `<li>${mdi(k)}</li>`).join('')}</ul>` : ''}
    ${out.length || inn.length ? `<h3>Relationships<span class="grow"></span></h3>${out.map((r) => relRow(r, 'out')).join('')}${inn.map((r) => relRow(r, 'in')).join('')}` : ''}
    ${fl.length ? `<h3>AI findings<span class="grow"></span><span class="priv chip warn" style="font-size:10.5px">private</span></h3>${fl.map((x) => findingHtml(x, 'file')).join('')}` : ''}
    </div>`;
}

// accelerator facts about one file; every line only exists when it applies
function fileFlags(m, f) {
  const out = [];
  if (f.untested) out.push(`<div class="flag"><span class="chip warn">untested</span> No test in this PR touches this file.</div>`);
  const pt = m.patOf.get(f.path);
  if (pt && pt.files.length > 1) {
    const diff = (pt.outliers || []).includes(f.path);
    out.push(`<div class="flag"><span class="chip accent">same change in ${pt.files.length} files</span> ${esc(pt.label || 'Repeated change')}${pt.substitution ? ` <code class="subst">${esc(pt.substitution)}</code>` : ''}${diff ? ' &mdash; <b>this file differs</b>' : ''}${(pt.outliers || []).length && !diff ? ` (${pt.outliers.length} differ${pt.outliers.length > 1 ? '' : 's'})` : ''} <span class="kbd">Shift+V</span> marks the identical ones reviewed.</div>`);
  }
  if ((f.noise_ratio || 0) > 0) { const k = [...new Set((f.hunks || []).filter((h) => h.noise).map((h) => h.noise.kind))].join(', '); out.push(`<div class="flag"><span class="chip">${Math.round(f.noise_ratio * 100)}% noise</span> ${k ? esc(k) + ' changes are collapsed in the diff.' : ''}</div>`); }
  const th = m.threads.get(f.path) || [], un = th.filter((t) => !t.resolved).length;
  if (th.length) out.push(`<div class="flag"><span class="chip ${un ? 'accent' : ''}">${th.length} thread${th.length > 1 ? 's' : ''}</span> ${un} unresolved, ${th.length - un} resolved.</div>`);
  if (m.sinceFiles && m.sinceFiles.has(f.path)) out.push(`<div class="flag"><span class="chip accent">changed since your review</span></div>`);
  return out.length ? `<div class="flags">${out.join('')}</div>` : '';
}
function commitPanel(m, sha) {
  const l = allCommits();
  const i = l.findIndex((c) => c.sha === sha);
  const c = l[i];
  if (!c) return prPanel(m);
  const fl = commitFiles(c);
  const cc = commitCache.get(sha);
  const lines = (c.message || '').split('\n');
  const body = lines.slice(1).join('\n').trim();
  return `<div class="pn"><div class="crumbline"><button class="lnk" data-act="allChanges">${ic('arrow-left')} All changes</button></div>
    <h2 style="margin-top:var(--sp-4)">${esc(lines[0])}</h2>
    <div class="sub"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${dt(c.date)}</span><span>commit ${i + 1} of ${l.length}</span>${c._new ? '<span class="chip warn">new — not analyzed yet</span>' : ''}</div>
    ${body ? `<pre style="white-space:pre-wrap;font:13px var(--sans);margin:12px 0 0;color:var(--text-dim)">${esc(body)}</pre>` : ''}
    <div class="actions"><button class="btn primary" data-act="viewCommitDiff">View commit diff</button><button class="btn" data-act="stepCommit" data-d="-1" ${i <= 0 ? 'disabled' : ''}>${ic('arrow-left')} Prev <span class="kbd">[</span></button><button class="btn" data-act="stepCommit" data-d="1" ${i >= l.length - 1 ? 'disabled' : ''}>Next ${ic('arrow-right')} <span class="kbd">]</span></button></div>
    <h3>Files in this commit${fl ? ` (${fl.length})` : ''}<span class="grow"></span></h3>
    ${fl ? `<div class="list">${fl.map((p) => { const f = m.byPath.get(p); return f ? fileRow(m, f, sha) : `<div class="row"><span class="dot"></span><span class="nm">${esc(p)} <small>(not in PR diff)</small></span></div>`; }).join('')}</div>` : cc && cc.error ? `<div class="errbox">${esc(cc.error)}</div><div class="actions"><button class="btn" data-act="retryCommit" data-sha="${esc(sha)}">Retry</button></div>` : '<div class="progmsg"><span class="spinner"></span><span>Loading commit…</span></div>'}
    <p class="lead" style="color:var(--text-faint);font-size:12px;margin-top:14px">The graph highlights files touched by this commit.</p></div>`;
}

/* ------------------------------------------------------------------ rendering: diff view */
function ixPair(a, b) {
  let p = 0; const n = Math.min(a.length, b.length);
  while (p < n && a[p] === b[p]) p++;
  let q = 0;
  while (q < n - p && a[a.length - 1 - q] === b[b.length - 1 - q]) q++;
  if (p + q === 0 || (p + q < 4 && Math.max(a.length, b.length) > 30)) return null;
  const w = (t) => {
    const mid = t.slice(p, t.length - q);
    const core = mid.trim();
    if (!core) return escLine(t.slice(0, p)) + (mid ? `<mark class="ix">${escLine(mid)}</mark>` : '') + escLine(t.slice(t.length - q));
    const lead = mid.slice(0, mid.indexOf(core)), trail = mid.slice(mid.indexOf(core) + core.length);
    return escLine(t.slice(0, p) + lead) + `<mark class="ix">${escLine(core)}</mark>` + escLine(trail + t.slice(t.length - q));
  };
  return [w(a), w(b)];
}
function ixMap(lines) {
  const out = new Map();
  for (let i = 0; i < lines.length;) {
    if (lines[i].kind !== 'del') { i++; continue; }
    let j = i; while (j < lines.length && lines[j].kind === 'del') j++;
    let k = j; while (k < lines.length && lines[k].kind === 'add') k++;
    const nd = j - i, na = k - j;
    if (na) for (let t = 0; t < Math.min(nd, na); t++) { const r = ixPair(lineText(lines[i + t]), lineText(lines[j + t])); if (r) { out.set(lines[i + t], r[0]); out.set(lines[j + t], r[1]); } }
    i = k;
  }
  return out;
}
const NOISE_LBL = { whitespace: 'whitespace-only change', moved: 'moved code', rename: 'rename' };
// "rename · Foo \u2192 Bar \u00d71" -> "rename Foo\u2192Bar"; moved hunks already say "moved to/from ..."
function noiseDesc(n) {
  const k = NOISE_LBL[n.kind] || n.kind;
  const d = n.detail ? String(n.detail).replace(/\s*[\u00d7x]\s*1$/, '').replace(/\s*\u2192\s*/g, '\u2192') : '';
  if (!d) return k;
  return n.kind === 'rename' ? 'rename ' + d : /^moved/i.test(d) ? d : k + ' \u00b7 ' + d;
}
function threadHtml(t) {
  const key = 'T' + t._i, open = ui.openThreads.has(key);
  const cs = t.comments || [], c0 = cs[0] || {};
  const snip = stripMd(c0.body);
  return `<div class="callout thread ${t.resolved ? 'resolved' : ''} ${t.outdated ? 'outdated' : ''}"><button class="thead" data-act="toggleThread" data-key="${key}">${ic(open ? 'chevron-down' : 'chevron-right')}${ic('message')}<b>${esc(c0.author || 'thread')}</b><span class="tsnip">${esc(snip.slice(0, 110))}</span>${cs.length > 1 ? `<span class="chip">${cs.length}</span>` : ''}${t.resolved ? '<span class="chip ok">resolved</span>' : '<span class="chip accent">open</span>'}${t.outdated ? '<span class="chip">outdated</span>' : ''}</button>${open ? `<div class="tbody">${cs.map((c) => `<div class="tc"><div class="th"><b>${esc(c.author)}</b><span>${ago(c.created_at)}</span></div><div class="md">${md(c.body)}</div></div>`).join('')}</div>` : ''}</div>`;
}
function noteBox(n) {
  return `<tr class="note"><td colspan="4"><div class="callout note"><div class="ch">${ic('note')}<span class="ctag">Note &middot; private</span><span class="grow"></span><button class="btn sm ghost" data-act="editNote" data-id="${n.id}">Edit</button><button class="btn sm ghost icon" data-act="delNote" data-id="${n.id}" title="Delete" aria-label="Delete note">${ic('x')}</button></div><div class="md">${md(n.text)}</div></div></td></tr>`;
}
function diffRows(f, fnd, limit, isCommit, sha) {
  const rows = [];
  let count = 0, truncated = 0;
  const placed = new Set(), placedT = new Set();
  // findings: rangeBy marks every line of line..end_line (R = new side, L = old side), anchBy places the card after the last visible line of its range
  const present = new Set(), rangeBy = new Map(), anchBy = new Map();
  (f.hunks || []).forEach((hk) => hk.lines.forEach((l) => { if (l.kind !== 'del' && l.new) present.add('R' + l.new); if (l.kind !== 'add' && l.old) present.add('L' + l.old); }));
  (fnd || []).forEach((c) => {
    if (!c.line) return;
    const sd = c.side === 'LEFT' ? 'L' : 'R', end = Math.min(c.end_line || c.line, c.line + 400);
    for (let n = c.line; n <= end; n++) if (!rangeBy.has(sd + n)) rangeBy.set(sd + n, c.severity);
    const ak = present.has(sd + end) ? sd + end : sd + c.line;
    if (present.has(ak)) { if (!anchBy.has(ak)) anchBy.set(ak, []); anchBy.get(ak).push(c); }
  });
  const rowKeys = (l) => [...(l.kind !== 'del' && l.new ? ['R' + l.new] : []), ...(l.kind !== 'add' && l.old ? ['L' + l.old] : [])];
  const rangeSev = (l) => { for (const k of rowKeys(l)) if (rangeBy.has(k)) return rangeBy.get(k); return null; };
  const thr = isCommit ? [] : (model().threads.get(f.path) || []);
  const thrBy = new Map();
  const outdated = [];
  thr.forEach((t) => {
    if (t.outdated || t.line == null) { if (t.outdated) outdated.push(t); return; }
    const k = (t.side === 'LEFT' ? 'L' : 'R') + t.line;
    if (!thrBy.has(k)) thrBy.set(k, []); thrBy.get(k).push(t);
  });
  const thrAt = (l) => [...(l.kind !== 'add' && l.old ? thrBy.get('L' + l.old) || [] : []), ...(l.kind !== 'del' && l.new ? thrBy.get('R' + l.new) || [] : [])];
  const notes = notesNow().filter((n) => n.path === f.path && (n.commit || null) === (sha || null) && n.line);
  const noteBy = new Map();
  notes.forEach((n) => { const k = n.side + ':' + n.line; if (!noteBy.has(k)) noteBy.set(k, []); noteBy.get(k).push(n); });
  const ed = ui.noteEdit && ui.noteEdit.path === f.path && (ui.noteEdit.commit || null) === (sha || null) ? ui.noteEdit : null;
  const lk = (l) => (l.kind === 'del' ? 'o:' + l.old : 'n:' + l.new);
  const hunks = f.hunks || [];
  const anchoredOf = (hk) => hk.lines.some((l) => rangeSev(l) || thrAt(l).length || noteBy.has(lk(l)) || (ed && ed.line && ed.side + ':' + ed.line === lk(l)));
  const isCollapsedNoise = (hk, hi) => !!(hk.noise && hk.noise.kind) && !ui.noiseOpen.has(f.path + '|' + hi) && !anchoredOf(hk);
  let mergedTo = -1;
  hunks.forEach((hk, hi) => {
    const nkey = f.path + '|' + hi;
    const anchored = anchoredOf(hk);
    const noise = hk.noise && hk.noise.kind ? hk.noise : null;
    if (hi <= mergedTo) return;
    if (noise && !ui.noiseOpen.has(nkey) && !anchored) {
      // adjacent collapsed noisy hunks share one row
      let j = hi;
      while (j + 1 < hunks.length && isCollapsedNoise(hunks[j + 1], j + 1)) j++;
      mergedTo = j;
      const grp = hunks.slice(hi, j + 1), cnt = grp.length;
      const descs = [...new Set(grp.map((h2) => noiseDesc(h2.noise)))];
      const lines = grp.reduce((a, h2) => a + h2.lines.length, 0);
      const what = descs.length > 2 ? descs.slice(0, 2).join(', ') + ` +${descs.length - 2}` : descs.join(', ');
      const keys = grp.map((h2, i2) => f.path + '|' + (hi + i2)).join('\t');
      rows.push(`<tr class="hunk noisy" data-hi="${hi}"><td colspan="4"><button class="nz" data-act="expandNoise" data-key="${esc(keys)}">${ic('chevron-right')}${cnt > 1 ? cnt + ' hunks \u00b7 ' : ''}${esc(what)} \u00b7 ${lines} lines<span class="hint">click to expand</span></button></td></tr>`);
      return;
    }
    rows.push(`<tr class="hunk" data-hi="${hi}"><td colspan="4"><span class="hh">${esc(hk.header)}</span>${noise ? `<button class="nz open" data-act="collapseNoise" data-key="${esc(nkey)}" title="Collapse again">${esc(noiseDesc(noise))}</button>` : ''}${isCommit ? '' : `<button class="hx" data-act="explainHunk" data-hi="${hi}" title="Explain this hunk (e)">Explain</button>`}</td></tr>`);
    const ex = ui.explain.get(nkey);
    if (ex && !ex.hidden && !isCommit) rows.push(`<tr class="expl" data-hi="${hi}"><td colspan="4"><div class="callout explain"><div class="ch">${ic('sparkle')}<span class="ctag">AI explanation</span><span class="grow"></span><button class="btn sm ghost icon" data-act="explainHunk" data-hi="${hi}" title="Close (e)" aria-label="Close explanation">${ic('x')}</button></div>${ex.loading ? '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Explaining…</span></div>' : ex.error ? `<div class="errbox">${esc(ex.error)}</div><div class="actions" style="margin:8px 0 0"><button class="btn sm" data-act="explainHunk" data-hi="${hi}">Retry</button></div>` : `<div class="md">${md(ex.answer)}</div>${refsHtml(ex.refs)}`}</div></td></tr>`);
    const ix = ixMap(hk.lines);
    // runs of >=3 consecutive per-line noise (moved/whitespace/rename inside a mixed hunk) collapse into one row; lines with a thread/finding/note stay
    const keepL = (l) => rangeSev(l) || thrAt(l).length || noteBy.has(lk(l)) || (ed && ed.line && ed.side + ':' + ed.line === lk(l));
    const runs = new Map();
    for (let a = 0; a < hk.lines.length;) {
      if (!hk.lines[a].noise || keepL(hk.lines[a])) { a++; continue; }
      let b = a; while (b < hk.lines.length && hk.lines[b].noise && !keepL(hk.lines[b])) b++;
      if (b - a >= 3) runs.set(a, b);
      a = b;
    }
    let skipTo = 0;
    for (let li = 0; li < hk.lines.length; li++) {
      const l = hk.lines[li];
      if (li < skipTo) continue;
      if (runs.has(li)) {
        const rk = nkey + '|r' + li, n = runs.get(li) - li;
        if (!ui.noiseOpen.has(rk)) {
          rows.push(`<tr class="hunk noisy lnoise" data-hi="${hi}"><td colspan="4"><button class="nz" data-act="expandNoise" data-key="${esc(rk)}">${ic('chevron-right')}${n} moved line${n === 1 ? '' : 's'}<span class="hint">click to expand</span></button></td></tr>`);
          skipTo = runs.get(li); continue;
        }
        rows.push(`<tr class="hunk noisy lnoise" data-hi="${hi}"><td colspan="4"><button class="nz open" data-act="collapseNoise" data-key="${esc(rk)}" title="Collapse again">${ic('chevron-down')}${n} moved line${n === 1 ? '' : 's'}</button></td></tr>`);
      }
      if (count >= limit) { truncated += 1; continue; }
      count++;
      const sg = l.kind === 'add' ? '+' : l.kind === 'del' ? '&minus;' : '';
      const k = lk(l), nb = noteBy.get(k);
      const dot = (m) => (m ? ' hasnote' : '');
      const rsv = rangeSev(l);
      rows.push(`<tr class="${esc(l.kind)}${rsv ? ' frng fr-' + esc(rsv) : ''}" data-hi="${hi}" ${l.new ? `data-new="${esc(l.new)}"` : ''} ${l.old ? `data-old="${esc(l.old)}"` : ''}><td class="ln${l.kind === 'add' ? '' : dot(nb)}" title="Add a private note (or press c)">${esc(l.old ?? '')}</td><td class="ln${l.kind === 'del' ? '' : dot(nb)}" title="Add a private note (or press c)">${esc(l.new ?? '')}</td><td class="sg">${sg}</td><td class="tx">${ix.has(l) ? ix.get(l) : escLine(lineText(l))}</td></tr>`);
      rowKeys(l).forEach((k) => {
        const cs = (anchBy.get(k) || []).filter((c) => !placed.has(c.key));
        if (!cs.length) return;
        cs.forEach((c) => placed.add(c.key));
        rows.push(`<tr class="fnd"><td colspan="4">${cs.map((c) => findingHtml(c, 'diff')).join('')}</td></tr>`);
      });
      {
        const ts = thrAt(l).filter((t) => !placedT.has(t._i));
        ts.forEach((t) => placedT.add(t._i));
        if (ts.length) rows.push(`<tr class="thr"><td colspan="4">${ts.map(threadHtml).join('')}</td></tr>`);
      }
      if (nb) nb.forEach((n) => { if (!(ed && ed.id === n.id)) rows.push(noteBox(n)); });
      if (ed && ed.line && ed.side + ':' + ed.line === k) rows.push(`<tr class="noteed"><td colspan="4"><div class="callout note editing"><div class="ch">${ic('note')}<span class="ctag">${ed.id ? 'Edit note' : 'Note'} &middot; private</span><span class="chint">Enter saves, Shift+Enter newline, Esc cancels</span></div><textarea class="note-ta" rows="2" aria-label="Private note for ${esc(f.path)}:${esc(ed.line)}" placeholder="Your note for ${esc(f.path)}:${esc(ed.line)}">${esc(ed.draft || '')}</textarea></div></td></tr>`);
    }
  });
  const orphan = (fnd || []).filter((c) => !placed.has(c.key));
  const orphanT = thr.filter((t) => !placedT.has(t._i) && !t.outdated);
  return { html: rows.join(''), truncated, orphan, orphanT, outdated };
}
const headCache = new Map(); // pr@head + path -> {loading, data, error}; memory only
function headFile(f) {
  const k = curPr() + '@' + ((S.pr && S.pr.head_sha) || '') + '\n' + f.path;
  let c = headCache.get(k);
  if (c) return c;
  c = { loading: true, data: null, error: null };
  headCache.set(k, c);
  if (headCache.size > 30) headCache.delete(headCache.keys().next().value);
  getFile(f.path).then((d) => { c.data = d && typeof d.content === 'string' ? d : null; if (!c.data) c.error = 'empty response'; }, (e) => { c.error = String(e.message || e); })
    .then(() => { c.loading = false; bump(); });
  return c;
}
// the full head file, block by block (marked's lexer); blocks whose source lines contain an added line get an accent bar
function headBlocks(content, f) {
  const added = new Set();
  (f.hunks || []).forEach((h) => (h.lines || []).forEach((l) => { if (l.kind === 'add' && l.new) added.add(l.new); }));
  const toks = marked.lexer(String(content).replace(/\r\n?/g, '\n'), { gfm: true });
  let line = 1, out = '';
  toks.forEach((tok) => {
    const raw = tok.raw || '', nl = (raw.match(/\n/g) || []).length;
    const end = line + nl - (raw.endsWith('\n') ? 1 : 0);
    if (tok.type !== 'space') {
      let html;
      try { const arr = [tok]; arr.links = toks.links; html = marked.parser(arr, { gfm: true }); } catch (e) { html = '<p>' + esc(raw) + '</p>'; }
      const frag = DOMPurify.sanitize(html, PURIFY); noRemoteImages(frag);
      const d = document.createElement('div'); d.appendChild(frag);
      let chg = false; for (let i = line; i <= end; i++) if (added.has(i)) { chg = true; break; }
      out += `<div class="blk${chg ? ' chg' : ''}">${d.innerHTML}</div>`;
    }
    line += nl;
  });
  return out;
}
function renderedMd(f) {
  const parts = []; let prevEnd = null;
  for (const hk of f.hunks || []) {
    if (prevEnd !== null && hk.new_start > prevEnd + 1) parts.push('\n\n*… unchanged lines …*\n\n');
    for (const l of hk.lines) if (l.kind !== 'del') parts.push(String(l.text ?? '').replace(/\r$/, ''));
    parts.push('\n');
    prevEnd = hk.new_start + hk.new_lines - 1;
  }
  return parts.join('\n').replace(/\n{4,}/g, '\n\n\n');
}

function renderDiff() {
  const el = $('diffview');
  if (!ui.diff || !S.pr) { el.hidden = true; el._k = ''; return; }
  el.hidden = false;
  const key = S._sig + '|' + uiv;
  if (el._k === key) return;
  el._k = key;
  const m = model();
  const d = ui.diff;
  const isCommit = !!d.commit;
  const c = isCommit ? allCommits().find((x) => x.sha === d.commit) : null;
  const cc = isCommit ? ensureCommit(d.commit) : null;
  if (isCommit && cc.data && (cc.data.files || []).length && !(cc.data.files || []).some((x) => x.path === d.path)) d.path = cc.data.files[0].path; // list was not loaded when the commit was selected
  if (d.path !== el._seenPath) { el._seenPath = d.path; hoverHunk = null; }
  const dm0 = el.querySelector('.dv-main'), dn0 = el.querySelector('.dv-nav');
  const st = { main: dm0 ? dm0.scrollTop : 0, nav: dn0 ? dn0.scrollTop : 0, path: el._path };
  let f = null;
  if (isCommit) { if (cc.data) f = cc.data.files.find((x) => x.path === d.path) || null; }
  else f = m.byPath.get(d.path) || null;
  const paths = dvFiles();
  const idx = paths.indexOf(d.path);
  const pf = m.byPath.get(d.path);
  const g = m.fileGroup.get(d.path);
  const cl = allCommits();
  const ci = isCommit ? cl.findIndex((x) => x.sha === d.commit) : -1;
  let body = '';
  if (isCommit && cc.loading) body = '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Loading commit diff…</span></div>';
  else if (isCommit && cc.error) body = `<div class="errbox">${esc(cc.error)}</div><div class="actions" style="margin-top:10px"><button class="btn" data-act="retryCommit" data-sha="${esc(d.commit)}">Retry</button></div>`;
  else if (!f) body = '<div class="dv-notice">No file selected.</div>';
  else {
    const fnd = isCommit ? [] : (m.findings.get(f.path) || []);
    const dv = f.binary ? null : diffRows(f, fnd, ui.diffLimit, isCommit, d.commit || null);
    const isMd = /\.(md|mdx|markdown)$/i.test(f.path);
    const rl = new Map();
    [...(m.relOut.get(f.path) || []).map((r) => [r.to, r.kind]), ...(m.relIn.get(f.path) || []).map((r) => [r.from, r.kind])].forEach(([p, k]) => { if (!rl.has(p)) rl.set(p, k); });
    const an = f.analysis;
    const relHtml = rl.size ? `<div class="relchips"><span>Related:</span>${[...rl.entries()].slice(0, 12).map(([p, k]) => `<button class="rchip" data-act="navFile" data-path="${esc(p)}" title="${esc(p)}"><i style="background:var(--rel-${esc(k)}, var(--rel-related))"></i>${esc(disp(p))}</button>`).join('')}</div>` : '';
    const hasMore = an && ((an.key_changes && an.key_changes.length) || an.risk_reason || rl.size);
    const fl = dvFlags(m, f, isCommit);
    const sumWait = !isCommit && !an && ['categorizing', 'relating'].includes(S.stage) ? '<div class="dv-sum wait"><div class="l"><span class="spinner xs"></span><span class="sm1" style="color:var(--text-faint)">Summarizing this file\u2026</span></div></div>' : '';
    const sumBox = sumWait || (!isCommit && an ? `<div class="dv-sum${sumOpen ? ' open' : ''}"><div class="l">${riskTag(an.risk)}${g ? `<span class="chip" title="${esc(stripTicks(g.summary || ''))}">${g.n}. ${esc(g.title)}</span>` : ''}<span class="sm1">${mdi(an.summary)}</span>${hasMore || (an.summary || '').length > 110 ? `<button class="btn sm ghost" data-act="sumToggle" aria-expanded="${sumOpen}" title="Show or hide the details (remembered for this session)">${sumOpen ? 'Less' : 'More'}</button>` : ''}${fl.chips.join('')}</div>${sumOpen ? `${an.risk_reason ? `<div class="rr">Risk: ${mdi(an.risk_reason)}</div>` : ''}${an.key_changes && an.key_changes.length ? `<ul class="keys">${an.key_changes.map((k) => `<li>${mdi(k)}</li>`).join('')}</ul>` : ''}${relHtml}` : ''}</div>` : '');
    const commitBox = isCommit && c ? `<div class="dv-commit"><div class="sub" style="display:flex;gap:10px;color:var(--text-dim);font-size:12.5px"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${dt(c.date)}</span></div><pre>${esc(c.message)}</pre></div>` : '';
    let main = '';
    if (f.binary) main = '<div class="dv-notice">Binary file — no textual diff available.</div>';
    else if (d.rendered && isMd) {
      const hf = !isCommit && f.status !== 'deleted' ? headFile(f) : null;
      if (hf && hf.data) {
        let bl = ''; try { bl = headBlocks(hf.data.content, f); } catch (e) { bl = ''; }
        main = bl ? `<div class="partial info">Full file at the PR head${hf.data.truncated ? ' (truncated by the server)' : ''}. The bar marks blocks with changed lines.</div><div class="dv-rendered md">${bl}</div>` : `<div class="dv-rendered md">${md(renderedMd(f))}</div>`;
      } else main = `${f.status !== 'added' ? `<div class="partial">${hf && hf.loading ? 'Loading the full file\u2026 meanwhile' : 'Partial view:'} rebuilt from the changed hunks only (unchanged parts of the file are not available).</div>` : ''}<div class="dv-rendered md">${md(renderedMd(f))}</div>`;
    }
    else if (!(f.hunks || []).length) main = '<div class="dv-notice">No textual changes (rename, mode change or empty file).</div>';
    else {
      main = (dv.orphan.length ? `<div class="orphanf"><h3>File-level findings</h3>${dv.orphan.map((x) => findingHtml(x, 'diff')).join('')}</div>` : '') +
        (dv.orphanT.length ? `<div class="orphant"><h3>Review threads not anchored to a visible line</h3>${dv.orphanT.map(threadHtml).join('')}</div>` : '') +
        (dv.outdated.length ? `<details class="fold outdt" data-fold="out:${esc(f.path)}" ${ui.folds.has('out:' + f.path) ? 'open' : ''}><summary>${dv.outdated.length} outdated thread${dv.outdated.length > 1 ? 's' : ''}</summary><div class="in">${dv.outdated.map(threadHtml).join('')}</div></details>` : '') +
        `<table class="diff"><tbody>${dv.html}</tbody></table>` +
        (dv.truncated ? `<div style="margin-top:12px"><button class="btn" data-act="showAllDiff">Show remaining ${dv.truncated} lines</button></div>` : '') +
        (f.truncated ? '<div class="partial" style="margin-top:10px">This diff was truncated by the server.</div>' : '');
    }
    body = (sumBox ? '' : fl.chips.length ? `<div class="dv-flags">${fl.chips.join('')}</div>` : '') + sumBox + fl.more + commitBox + main;
  }
  const nav = (() => {
    if (isCommit) return `<div class="grp">Files in ${esc(c ? c.short_sha : '')}</div>` + paths.map((p) => navRow(m, p, p === d.path, d.commit)).join('');
    return m.groups.map((gr) => `<div class="grp">${gr.n}. ${esc(gr.title)}</div>` + gr.files.map((p) => navRow(m, p, p === d.path)).join('')).join('');
  })();
  const fp = isCommit ? f : (f || pf); // a commit view shows the commit's own stats, never the PR's
  const isMdFile = f && /\.(md|mdx|markdown)$/i.test(f.path);
  const tinyPr = !isCommit && (S.files || []).length <= 3;
  const inCommit = !isCommit && ui.commit && (commitFiles(cl.find((x) => x.sha === ui.commit)) || []).includes(d.path);
  el.innerHTML = `<div class="dv-head">
    <button class="btn mapbtn${tinyPr ? ' sm' : ''}" data-act="closeDiff" title="Back to the map (Esc)">${ic('arrow-left')} ${tinyPr ? 'Map' : 'Back to map'} <span class="kbd">Esc</span></button>
    <div class="ttl"><div class="crumb"><a ${RB} data-act="closeDiff">PR #${esc(S.pr.number)}</a>${isCommit ? ` / commit <code>${esc(c ? c.short_sha : d.commit.slice(0, 7))}</code>${c ? ' — ' + esc((c.message || '').split('\n')[0]) : ''}` : g ? ` / ${g.n}. ${esc(g.title)}` : ''}${paths.length ? ` &middot; file ${idx + 1} of ${paths.length}` : ''}</div>
      <div class="fp">${fp && fp.old_path ? `<span style="color:var(--text-faint)">${esc(fp.old_path)} ${ic('arrow-right')} </span>` : ''}${esc(d.path || '')}</div></div>
    ${fp ? `<span class="chip ${fp.status === 'added' ? 'ok' : fp.status === 'deleted' ? 'danger' : fp.status === 'renamed' ? 'accent' : ''}">${esc(fp.status)}</span><span class="stat"><span class="add">+${num(fp.additions)}</span> <span class="del">&minus;${num(fp.deletions)}</span></span>` : ''}
    ${isMdFile ? `<button class="btn ${d.rendered ? 'on' : ''}" data-act="toggleRendered">Rendered</button>` : ''}
    ${isCommit ? `<button class="btn sm" data-act="stepCommit" data-d="-1" ${ci <= 0 ? 'disabled' : ''}>${ic('arrow-left')} Commit <span class="kbd">[</span></button><button class="btn sm" data-act="stepCommit" data-d="1" ${ci >= cl.length - 1 ? 'disabled' : ''}>Commit ${ic('arrow-right')} <span class="kbd">]</span></button><button class="btn" data-act="allChanges">All changes</button>`
      : inCommit ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(d.path)}">This commit's change</button>` : ''}
    ${fp && !isCommit ? `<button class="btn sm ${ui.reviewed.has(d.path) ? 'on' : ''}" data-act="toggleReviewed" data-path="${esc(d.path)}" aria-pressed="${ui.reviewed.has(d.path)}" title="Mark this file as reviewed (v). Opening a file does not count as reviewed.">${ui.reviewed.has(d.path) ? ic('check') + ' Reviewed' : 'Mark reviewed'} <span class="kbd">v</span></button>` : ''}
    <button class="btn sm" data-act="stepFile" data-d="-1" ${idx <= 0 ? 'disabled' : ''}>${ic('arrow-left')} Prev</button><button class="btn sm" data-act="stepFile" data-d="1" ${idx < 0 || idx >= paths.length - 1 ? 'disabled' : ''}>Next ${ic('arrow-right')}</button>
  </div><div class="dv-body"><nav class="dv-nav">${nav}</nav><div class="dv-main">${body}</div></div>`;
  const dm = el.querySelector('.dv-main'), dn = el.querySelector('.dv-nav');
  const same = st.path === d.path + '|' + (d.commit || '');
  el._path = d.path + '|' + (d.commit || '');
  if (dm) dm.scrollTop = same ? st.main : 0;
  if (dn) { dn.scrollTop = st.nav; const cur = dn.querySelector('.row.cur'); if (cur && !same) cur.scrollIntoView({ block: 'nearest' }); }
  if (d.line && !same) setTimeout(() => flashLine(d.line), 30);
  focusFEdit();
  if (ui.noteEdit) { const ta = el.querySelector('.note-ta'); if (ta) { ta.focus(); const n = ta.value.length; ta.setSelectionRange(n, n); } }
}
// chips above the diff, only when the file has something to flag
function dvFlags(m, f, isCommit) {
  if (isCommit) return { chips: [], more: '' };
  const out = [];
  const pt = m.patOf.get(f.path);
  if (pt && pt.files.length > 1) {
    const out1 = (pt.outliers || []);
    out.push(`<button class="chip accent cbtn ${ui.patOpen ? 'on' : ''}" data-act="patToggle" title="${esc(pt.label || '')}">Same change in ${pt.files.length} files${pt.substitution ? ' \u00b7 ' + esc(pt.substitution) : ''}${out1.length ? ` (${out1.length} differ${out1.length > 1 ? '' : 's'})` : ''}${out1.includes(f.path) ? ' \u2014 this one differs' : ''}</button>`);
  }
  if (f.untested && !m.untestedMany) out.push('<span class="chip warn" title="No test in this PR touches this file">untested</span>');
  const nh = (f.hunks || []).filter((h) => h.noise).length;
  if (nh) out.push(`<span class="chip" title="Noisy hunks are collapsed; click one to expand">${nh} noisy hunk${nh > 1 ? 's' : ''} collapsed</span>`);
  if (m.sinceFiles && m.sinceFiles.has(f.path)) out.push('<span class="chip accent">changed since your review</span>');
  if (!out.length) return { chips: [], more: '' };
  let more = '';
  if (pt && ui.patOpen) {
    more = `<div class="patlist"><div class="pl-h">${esc(pt.label || 'Repeated change')}${pt.substitution ? ` <code class="subst">${esc(pt.substitution)}</code>` : ''}<span class="grow"></span><button class="btn sm" data-act="markPattern" data-path="${esc(f.path)}">Mark identical reviewed <span class="kbd">Shift+V</span></button></div>${pt.files.filter((p) => m.byPath.has(p)).map((p) => `<button class="rchip ${(pt.outliers || []).includes(p) ? 'diff' : ''}" data-act="navFile" data-path="${esc(p)}" title="${esc(p)}">${ui.reviewed.has(p) ? ic('check') + ' ' : ''}${esc(disp(p))}${(pt.outliers || []).includes(p) ? ' (differs)' : ''}</button>`).join('')}</div>`;
  }
  return { chips: out, more };
}
function navRow(m, p, cur, sha) {
  const f = m.byPath.get(p);
  const n = f ? openFindings(m, p).length : 0;
  const v = ui.reviewed.has(p);
  const sv = sinceSet(m), un = f ? unresolved(m, p) : 0;
  const dimmed = (sv && !sv.has(p)) || (f && (f.noise_ratio || 0) >= 1);
  const st = sha ? commitStat(sha, p) : f;
  return `<div class="row ${cur ? 'cur' : ''} ${v ? 'viewed' : ''} ${dimmed ? 'faint' : ''}" ${RB} data-act="navFile" data-path="${esc(p)}" title="${esc(p)}"${cur ? ' aria-current="true"' : ''}><span class="dot ${f ? esc(fRisk(f)) : ''}"></span><span class="nm">${fileMark(p)}${esc(disp(p))}</span>${un ? `<span class="badge info" title="${un} unresolved thread${un > 1 ? 's' : ''}">${un}</span>` : ''}${n ? sevBadge(openFindings(m, p)) : ''}${st ? statHtml(st, 'pm') : ''}</div>`;
}

/* ------------------------------------------------------------------ inbox / landing */
const linesOf = (p) => num(p.additions) + num(p.deletions);
const nFiles = (p) => (p.changed_files != null ? num(p.changed_files) : p.files != null && p.files > 0 ? num(p.files) : null);
// right column of a PR row: +/- over file count over a neutral size bar
function sizeHtml(p) {
  if (p.additions == null && nFiles(p) == null) return '';
  const nf = nFiles(p), pct = Math.max(6, Math.min(100, (Math.log10(linesOf(p) + 1) / 4) * 100));
  return `<span class="r">${p.additions != null ? `<span class="stat"><span class="add">+${fmtN(p.additions)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>` : ''}${nf != null ? `<span>${nf} file${nf === 1 ? '' : 's'}</span>` : ''}${p.additions != null ? `<span class="szbar" title="${linesOf(p)} changed lines"><i style="width:${pct}%"></i></span>` : ''}</span>`;
}
function prItem(pr, cur, o) {
  o = o || {};
  return `<a class="ipr ${cur ? 'cur' : ''}" data-act="openPr" data-url="${esc(pr.url)}" href="${esc(safeUrl(pr.url))}"><div class="t">${esc(pr.title)}</div>
    <div class="m">${o.mixed ? `<span class="chip">${esc(pr.provider)}</span>` : ''}<span class="mono">${esc(pr.repo)} #${esc(pr.number)}</span>${o.noAuthor ? '' : `<span>${esc(pr.author)}</span>`}${pr.draft ? '<span class="chip">draft</span>' : ''}<span>${ago(pr.updated_at)}</span></div>${sizeHtml(pr)}</a>`;
}
const sessionNow = () => sessionData || (inbox && inbox.session) || [];
function sessionItem(s) {
  const cur = s.active || (S && S.pr && S.pr.url === s.url);
  const working = ['fetching', 'categorizing', 'relating'].includes(s.stage);
  const st = working ? '<span class="chip accent"><span class="spinner xs"></span>analysing\u2026</span>' : s.stage === 'error' ? '<span class="chip danger">error</span>' : s.stage === 'ready' ? '<span class="chip ok">ready</span>' : '';
  const rs = s.review_status === 'running' ? '<span class="chip accent"><span class="spinner xs"></span>AI reviewing\u2026</span>' : s.review_status === 'done' ? '<span class="chip">AI reviewed</span>' : s.review_status === 'error' ? '<span class="chip danger">review failed</span>' : '';
  return `<a class="ipr ${cur ? 'cur' : ''}" data-act="openPr" data-url="${esc(s.url)}" href="${esc(safeUrl(s.url))}"><div class="t">${esc(s.title || s.url)}</div>
    <div class="m"><span class="mono">${esc(s.repo || '')} #${esc(s.number)}</span>${cur ? '<span class="chip">open now</span>' : ''}${st}${rs}</div>${sizeHtml(s)}</a>`;
}
function inboxHtml(drawer) {
  const curUrl = S && S.pr ? S.pr.url : null;
  const q = (ui.inboxFilter || '').toLowerCase();
  const flt = (l) => (l || []).filter((p) => !q || ((p.title || '') + ' ' + (p.repo || '') + ' ' + (p.author || '')).toLowerCase().includes(q));
  const mixed = new Set([...(inbox ? [...inbox.authored, ...inbox.review_requested] : []), ...sessionNow()].map((p) => p.provider).filter(Boolean)).size > 1;
  const sect = (title, l, o) => `<h3>${title} <span style="opacity:.6">(${(l || []).length})</span></h3>${flt(l).length ? flt(l).map((p) => prItem(p, p.url === curUrl, { ...o, mixed })).join('') : '<div class="empty">Nothing here.</div>'}`;
  const ses = sessionNow(), sesF = flt(ses);
  const sess = ses.length ? `<h3>This session <span style="opacity:.6">(${ses.length})</span></h3><div class="sesnote">Already analysed PRs reopen instantly with their review. Kept in memory until vpr exits.</div>${sesF.length ? sesF.map(sessionItem).join('') : '<div class="empty">Nothing here.</div>'}` : '';
  const filter = inbox || ses.length ? `<input type="text" name="filter" data-filter aria-label="Filter pull requests" placeholder="Filter\u2026" value="${esc(ui.inboxFilter || '')}" class="flt">` : '';
  return `<div class="inbox"><div class="ih"><h2>${drawer ? 'Pull requests' : 'Choose a pull request'}</h2><button class="btn sm" data-act="refreshInbox">Refresh</button>${drawer ? '<button class="btn sm" data-act="closeInbox">Close <span class="kbd">Esc</span></button>' : ''}</div>
    <form data-form="open"><input type="text" name="url" aria-label="Pull request URL" placeholder="Open URL… https://github.com/owner/repo/pull/123" autocomplete="off" spellcheck="false"><button class="btn primary" type="submit">Open</button></form>
    ${ui.openErr ? `<div class="errbox" role="alert">${esc(ui.openErr)}</div>` : ''}
    ${filter}${sess}
    ${(inbox && inbox.errors || []).map((e) => `<div class="errbox" style="margin-bottom:var(--sp-4)">${esc(e)}</div>`).join('')}
    ${inboxLoading && !inbox ? '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Loading your pull requests…</span></div>' : inbox ? `${sect('Needs my review', inbox.review_requested)}${sect('Opened by me', inbox.authored, { noAuthor: true })}` : '<div class="empty">Inbox unavailable.</div>'}</div>`;
}
async function loadSession() {
  const s = await getSession();
  if (s) { sessionData = s; renderInbox(); }
}
async function loadInbox() {
  inboxLoading = true; renderInbox();
  loadSession();
  try { inbox = await getInbox(); } catch (e) { inbox = { authored: [], review_requested: [], errors: ['Could not load inbox: ' + (e.message || e)] }; }
  inboxLoading = false;
  if (!sessionData && Array.isArray(inbox.session)) sessionData = inbox.session; // fallback when /api/session is unavailable; loadSession() below refreshes it
  renderInbox();
  loadSession();
}
function renderInbox() {
  const landing = $('landing'), drawer = $('drawer');
  const showLanding = S && (S.stage === 'idle' || (S.stage === 'error' && !(S.files || []).length));
  landing.hidden = !showLanding;
  if (showLanding && inbox === null && !inboxLoading) loadInbox();
  if (showLanding && !ui.landingSeen) { ui.landingSeen = true; loadSession(); }
  const act = document.activeElement;
  const keepFocus = act && act.dataset && act.dataset.filter !== undefined ? { sel: act.selectionStart } : null;
  const keepUrl = document.querySelector('[data-form="open"] input');
  const urlVal = keepUrl ? keepUrl.value : '';
  const urlFocus = keepUrl && document.activeElement === keepUrl;
  const html = (d) => inboxHtml(d);
  const key = JSON.stringify([inbox, inboxLoading, ui.inboxFilter, ui.openErr, S && S._sig && S.pr && S.pr.url, sessionData, S && S.stage, S && S.reviews && Object.values(S.reviews).map((r) => r.status).join()]);
  if (showLanding && landing._k !== key) {
    landing._k = key;
    landing.innerHTML = `<div class="card"><div class="hero"><p>Review pull requests as a mind map. Summary first, diff on demand.</p></div>${html(false)}</div>`;
  }
  if (ui.drawer && !drawer._open) loadSession(); // always refresh the session list when the drawer opens
  drawer._open = ui.drawer;
  drawer.hidden = $('drawer-scrim').hidden = !ui.drawer;
  if (ui.drawer && drawer._k !== key) { drawer._k = key; drawer.innerHTML = html(true); }
  if (ui.drawer || showLanding) {
    const root = ui.drawer ? drawer : landing;
    const inp = root.querySelector('[data-form="open"] input');
    if (inp && urlVal) inp.value = urlVal;
    if (inp && urlFocus) inp.focus();
    if (keepFocus) { const f = root.querySelector('[data-filter]'); if (f) { f.focus(); f.setSelectionRange(keepFocus.sel, keepFocus.sel); } }
    else if (!ui.focusedInbox && inp && !urlFocus) { ui.focusedInbox = true; inp.focus(); } // land on the URL box
  }
  if (!ui.drawer && !showLanding) ui.focusedInbox = false;
}

/* ------------------------------------------------------------------ toolbar / legend / crumbs */
function buildToolbar() {
  $('toolbar').innerHTML = `<div class="search"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="7" cy="7" r="5"/><path d="M11 11l4 4"/></svg><input id="search" type="search" aria-label="Search files" placeholder="Search files…  ( / )" autocomplete="off" spellcheck="false"><span class="cnt" id="scnt"></span></div>
    <div class="tb"><button class="btn" data-act="fit" title="Fit to screen (f)">Fit</button></div>
    <div class="tb"><button class="btn" id="b-rel" data-act="toggleRel" title="Show/hide relationship edges (r)">Relations</button></div>
    <div class="tb"><button class="btn" id="b-risk" data-act="colorRisk">Risk</button><button class="btn" id="b-kind" data-act="colorKind">Kind</button></div>
    <div class="tb"><button class="btn" id="b-col" data-act="collapseAll">Collapse all</button><button class="btn" id="b-exp" data-act="expandAll">Expand all</button></div>`;
  $('search').addEventListener('input', (e) => { ui.search = e.target.value; ui.searchIdx = 0; uiv++; applyHighlight(); updateToolbar(); });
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
function updateToolbar() {
  const m = S && S.files ? model() : null;
  $('b-rel').classList.toggle('on', showRel);
  $('b-risk').classList.toggle('on', colorBy === 'risk');
  $('b-kind').classList.toggle('on', colorBy === 'kind');
  const many = m && m.groups.length > 1 && !ui.focus;
  ['b-col', 'b-exp'].forEach((id) => { $(id).parentElement.hidden = !many; });
  const ss = m && ui.search.trim() ? searchSet(m) : null;
  $('scnt').textContent = ss ? ss.size + ' match' + (ss.size === 1 ? '' : 'es') : '';
}
function renderLegend() {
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
function renderCrumbs() {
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
let hoverHunk = null;
function refresh() {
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
let fitKey = '';
// while the inbox drawer or a popover is open the page behind is inert (no Tab/click into it); focus moves in and is restored on close
let modalNow = null, modalOpener = null;
function syncModal() {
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

/* ------------------------------------------------------------------ events */
document.addEventListener('click', (e) => {
  const ln = e.target.closest && e.target.closest('#diffview td.ln');
  if (ln && ui.diff && S && S.pr) {
    const tr = ln.parentElement;
    const side = tr.classList.contains('del') ? 'o' : 'n';
    const line = side === 'o' ? +tr.dataset.old : +tr.dataset.new;
    const quote = (tr.querySelector('td.tx') || {}).textContent || '';
    if (line) { ui.noteEdit = { path: ui.diff.path, line, side, commit: ui.diff.commit || null, quote, draft: '' }; bump(); return; }
  }
  if (ui.pop && !e.target.closest('#pop') && !e.target.closest('[data-act="notesPop"],[data-act="help"]')) { ui.pop = null; bump(); }
  const t = e.target.closest('[data-act]');
  if (t && t.tagName === 'A') e.preventDefault(); // PR links open inside vpr, not as navigation
  if (!t) { if (e.target.id === 'drawer-scrim') { ui.drawer = false; bump(); } return; }
  const a = t.dataset.act, d = t.dataset;
  switch (a) {
    case 'selPr': selectPr(); break;
    case 'help': ui.pop = ui.pop === 'help' ? null : 'help'; bump(); break;
    case 'closePop': ui.pop = null; bump(); break;
    case 'openNote': { const c = S._cardMap.get(d.k), n = c && noteOf(c); if (n) { ui.pop = 'notes'; ui.noteFocus = n.id; bump(); } break; }
    case 'foreignSwitch': { const u = foreign && foreign.url; foreign = null; if (u) openPr(u); break; }
    case 'foreignStay': { const u = pin; foreign = null; if (u) openPr(u); else refresh(); break; }
    case 'notesPop': ui.pop = ui.pop === 'notes' ? null : 'notes'; bump(); break;
    case 'copyNotes': copyText(notesMarkdown()); break;
    case 'delNote': { const l = notesNow(); const i = l.findIndex((n) => n.id === +d.id); if (i >= 0) l.splice(i, 1); if (ui.noteEdit && ui.noteEdit.id === +d.id) ui.noteEdit = null; bump(); break; }
    case 'editNote': { const n = notesNow().find((x) => x.id === +d.id); if (n) { ui.noteEdit = { id: n.id, path: n.path, line: n.line, side: n.side, commit: n.commit, quote: n.quote, draft: n.text }; bump(); } break; }
    case 'noteFinding': { const c = S._cardMap.get(d.k); if (c) addFindingNote(c); break; }
    case 'editFinding': openFEdit(d.k); break;
    case 'saveFEdit': saveFEdit(); break;
    case 'cancelFEdit': ui.fEdit = null; bump(); break;
    case 'rvFilter': ui.rvFilter = d.f; bump(); break;
    case 'runAgent': runReview([d.agent]); break;
    case 'copySug': { const c = S._cardMap.get(d.k); if (c && c.sug) copyText(suggestionText(c)); break; }
    case 'descCheck': ui.folds.add('desc'); ui.tab = 'overview'; ui.sel = { type: 'pr' }; ui.panelTop = true; bump(); setTimeout(() => { const el = document.querySelector('details[data-fold="desc"]'); if (el) el.scrollIntoView({ block: 'center' }); }, 30); break;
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
    case 'selFile': selectFile(d.path); break;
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
    case 'tab': ui.tab = d.tab; bump(); break;
    case 'toggleCollapse': { const m = model(); ui.override.set(d.id, !isCollapsed(m, d.id)); bump(); break; }
    case 'collapseAll': ui.collapseDefault = true; ui.override.clear(); bump(); break;
    case 'expandAll': ui.collapseDefault = false; ui.override.clear(); bump(); setTimeout(() => fit(true), 80); break;
    case 'fit': fit(true); userMoved = false; break;
    case 'toggleRel': showRel = !showRel; bump(); break;
    case 'colorRisk': colorBy = 'risk'; bump(); break;
    case 'colorKind': colorBy = 'kind'; bump(); break;
    case 'toggleTimeline': showTimeline = !showTimeline; try { localStorage.setItem('vpr-timeline', showTimeline ? '1' : '0'); } catch (er) { /* ignore */ } if (!showTimeline && ui.commit) allChanges(); else bump(); setTimeout(() => cy && cy.resize(), 30); break;
    case 'selCommit': selectCommit(d.sha); break;
    case 'stepCommit': stepCommit(+d.d); break;
    case 'allChanges': allChanges(); break;
    case 'viewCommitDiff': openCommitDiff(d.sha || ui.commit, d.path || (ui.sel.type === 'file' ? ui.sel.path : null)); break;
    case 'showNew': { showTimeline = true; const nw = (S.watch && S.watch.new_commits) || []; if (nw.length) selectCommit(nw[0].sha); break; }
    case 'dismissErr': ui.errDismissed = S.error; bump(); break;
    case 'dismissWatch': ui.watchDismissed = S.watch && S.watch.latest_head_sha; bump(); break;
    case 'reanalyze': if (S.pr) openPr(S.pr.url, true); break;
    case 'reanalyzeArm': ui.reanaArm = true; bump(); break;
    case 'reanalyzeNo': ui.reanaArm = false; bump(); break;
    case 'reanalyzeGo': ui.reanaArm = false; if (S.pr) openPr(S.pr.url, true); break;
    case 'goReview': goReview(); break;
    case 'sumToggle': sumOpen = !sumOpen; bump(); break;
    case 'legendToggle': legendOpen = !(legendOpen === null ? window.innerWidth > 1440 : legendOpen); refresh(); break;
    case 'openInbox': ui.drawer = true; bump(); if (!inbox) loadInbox(); else loadSession(); break;
    case 'closeInbox': ui.drawer = false; ui.openErr = null; bump(); break;
    case 'refreshInbox': inbox = null; loadInbox(); break;
    case 'openPr': openPr(d.url); break;
    case 'confirmOpen': { const u = pendingOpen; pendingOpen = null; if (u) openPr(u); break; }
    case 'dismissOpen': pendingOpen = null; refresh(); break;
    case 'dismissDev': devNotice = ''; refresh(); break;
    case 'theme': {
      theme = theme === '' ? 'light' : theme === 'light' ? 'dark' : '';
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
let hoverRow = null;
document.addEventListener('mouseover', (e) => { const tr = e.target.closest && e.target.closest('#diffview tr[data-hi]'); if (tr) { hoverHunk = +tr.dataset.hi; hoverRow = tr.dataset.new || tr.dataset.old ? tr : null; } });
document.addEventListener('toggle', (e) => { const k = e.target.dataset && e.target.dataset.fold; if (k) { if (e.target.open) ui.folds.add(k); else ui.folds.delete(k); } const kc = e.target.dataset && e.target.dataset.foldc; if (kc) { if (e.target.open) ui.folds.delete(kc); else ui.folds.add(kc); } }, true);
document.addEventListener('input', (e) => { if (e.target.matches && e.target.matches('.note-ta') && ui.noteEdit) ui.noteEdit.draft = e.target.value; if (e.target.matches && e.target.matches('.fe-ta') && ui.fEdit) ui.fEdit.draft = e.target.value; });
document.addEventListener('change', (e) => { // agent checkboxes: no re-render, so keyboard focus stays on the box
  const cb = e.target.matches && e.target.matches('input[data-agent]') ? e.target : null;
  if (!cb || !S) return;
  const sel = selAgents();
  if (cb.checked) sel.add(cb.dataset.agent); else sel.delete(cb.dataset.agent);
  const n = S.review_agents.filter((a) => sel.has(a.id) && a.available !== false && agStatus(a.id) !== 'running').length;
  const b = document.querySelector('#panel [data-act="runReview"]'); if (b) b.disabled = !n || S.stage !== 'ready';
  const h = b && b.nextElementSibling; if (h) h.textContent = n ? `${n} agent${n > 1 ? 's' : ''} selected` : 'select an agent to run';
});
setInterval(() => { document.querySelectorAll('[data-elapsed]').forEach((el) => { const t0 = ui.rvT0.get(el.dataset.elapsed); if (t0) el.textContent = fmtDur(Date.now() - t0); }); }, 1000);
document.addEventListener('submit', (e) => { if (e.target.id === 'askform') { e.preventDefault(); const i = $('askinput'); const q = i.value; i.value = ''; submitAsk(q); } });
document.addEventListener('keydown', (e) => {
  askPermission();
  if ((e.key === 'Enter' || e.key === ' ') && e.target.getAttribute && e.target.getAttribute('role') === 'button' && e.target.dataset.act && !e.metaKey && !e.ctrlKey) { e.preventDefault(); e.target.click(); return; }
  const tag = (e.target.tagName || '').toLowerCase();
  const typing = tag === 'input' || tag === 'textarea' || tag === 'select' || !!e.target.isContentEditable;
  if (e.target.classList && e.target.classList.contains('fe-ta')) {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.isComposing) { e.preventDefault(); saveFEdit(); }
    else if (e.key === 'Escape') { e.preventDefault(); ui.fEdit = null; bump(); }
    return;
  }
  if (e.target.classList && e.target.classList.contains('note-ta')) {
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
  if (e.key === '?') { e.preventDefault(); openAsk(); return; }
  if (e.key === 'h') { ui.pop = ui.pop === 'help' ? null : 'help'; bump(); return; }
  if (e.key === 'm') { ui.pop = ui.pop === 'notes' ? null : 'notes'; bump(); return; }
  if (e.key === 'd') { toggleSince(); return; }
  if (e.key === 'V') { markPatternReviewed(curPath()); return; }
  if ((e.key === 'n' || e.key === 'N') && ui.diff) { jumpStep(e.key === 'n' ? 1 : -1); return; }
  if (e.key === 'c' && ui.diff && !ui.diff.commit) { noteAtCursor(); return; }
  if (e.key === 'e' && ui.diff && !ui.diff.commit) { explainAtCursor(); return; }
  if (e.key === '[') { stepCommit(-1); return; }
  if (e.key === ']') { stepCommit(1); return; }
  if (e.key === 'v') { toggleReviewed(ui.diff ? ui.diff.path : ui.sel.type === 'file' ? ui.sel.path : null); return; }
  if (ui.diff) {
    if (e.key === 'j' || e.key === 'ArrowRight') { e.preventDefault(); stepFile(1); }
    else if (e.key === 'k' || e.key === 'ArrowLeft') { e.preventDefault(); stepFile(-1); }
    return;
  }
  const m = model();
  if (e.key === 'f') fit(true);
  else if (e.key === 'r') { showRel = !showRel; bump(); }
  else if (e.key === 'j' || e.key === 'k') {
    const l = sinceList(ui.focus ? m.groupById.get(ui.focus).files : m.order);
    if (!l.length) return;
    let i = ui.sel.type === 'file' ? l.indexOf(ui.sel.path) : -1;
    i = e.key === 'j' ? Math.min(l.length - 1, i + 1) : Math.max(0, i < 0 ? 0 : i - 1);
    selectFile(l[i]);
  } else if (e.key === 'Enter' && ui.sel.type === 'file') openDiff(ui.sel.path);
  else if (e.key === 'Enter' && ui.sel.type === 'group') diveGroup(ui.sel.id);
});

// the hunk under the pointer, else the top-most visible one (null when the diff has no hunks)
function hunkUnderCursor() {
  const trs = [...document.querySelectorAll('#diffview tr.hunk')];
  if (!trs.length) return null;
  if (hoverHunk != null && trs.some((t) => +t.dataset.hi === hoverHunk)) return hoverHunk;
  const top = (document.querySelector('.dv-main') || { getBoundingClientRect: () => ({ top: 0 }) }).getBoundingClientRect().top;
  const t = trs.find((x) => x.getBoundingClientRect().bottom > top + 12) || trs[0];
  return +t.dataset.hi;
}
// c: private note on the hovered line, else on the first changed line of the hovered / top-most hunk
function noteAtCursor() {
  let tr = hoverRow && document.contains(hoverRow) ? hoverRow : null;
  if (!tr) {
    const hi = hunkUnderCursor();
    if (hi == null) return;
    const rows = [...document.querySelectorAll(`#diffview tr[data-hi="${hi}"]`)].filter((r) => r.classList.contains('add') || r.classList.contains('del'));
    tr = rows[0] || document.querySelector(`#diffview tr[data-hi="${hi}"][data-new]`);
  }
  if (!tr) return;
  const side = tr.classList.contains('del') ? 'o' : 'n';
  const line = side === 'o' ? +tr.dataset.old : +tr.dataset.new;
  if (!line) return;
  ui.noteEdit = { path: ui.diff.path, line, side, commit: null, quote: (tr.querySelector('td.tx') || {}).textContent || '', draft: '' };
  bump();
}
function explainAtCursor() { const hi = hunkUnderCursor(); if (hi != null) explainHunk(ui.diff.path, hi); }
function applyTheme() {
  if (theme) document.documentElement.setAttribute('data-theme', theme); else document.documentElement.removeAttribute('data-theme');
  if (cy) { cy.style(buildStyle()); }
  uiv++;
  if (S) refresh();
}
window.addEventListener('resize', () => { fitMeta(); if (S && legendOpen === null) { const l = $('legend'); if (l) l._k = ''; renderLegend(); } });
matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => { if (!theme) applyTheme(); });

/* ------------------------------------------------------------------ boot */
// mock mode needs web/dev fixtures, which release builds do not embed: fall back to the real server with a clear notice
async function probeMock() {
  if (!MOCK) return;
  try {
    const r = await fetch('/assets/dev/sample-state.json', { cache: 'no-store' });
    const ok = r.ok && /json/i.test(r.headers.get('content-type') || '');
    if (r.body) r.body.cancel().catch(() => {});
    if (!ok) throw new Error('missing');
  } catch (e) {
    devNotice = '?mock=' + MOCK + ' needs the dev fixtures (web/dev), which this build does not include. Showing the real app instead.';
    MOCK = null; mock.mode = null; mock.prog = false;
    toast(devNotice, true);
  }
}
buildToolbar();
applyTheme();
if (qs.get('timeline') === '1') showTimeline = true;
probeMock().then(() => {
  if (MOCK === 'watch') showTimeline = true;
  startSse();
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
})();
