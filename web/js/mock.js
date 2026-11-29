/* Dev-only mock layer (?mock=...): fixtures from /assets/dev. */
import { jget } from './api.js';
import { $ } from './dom.js';
import { MOCK, model, qs } from './state.js';
import { refresh } from './ui.js';

/* ------------------------------------------------------------------ API (real + mock) */
export const mock = { base: null, inboxData: null, mode: MOCK, t0: performance.now(), gen: 1, rv: null, watchNew: null, url: null, prog: MOCK === 'progress', analysed: new Set(), visited: [] };

export async function mockBase() {
  if (!mock.base) mock.base = await jget({ big: '/assets/dev/sample-state-big.json', evil: '/assets/dev/sample-state-evil.json', real: '/assets/dev/real-state.json', review: '/assets/dev/real-state-review.json', realbig: '/assets/dev/real-state-big.json', realmove: '/assets/dev/real-state-move.json', tiny: '/assets/dev/tiny-state.json', tiny3: '/assets/dev/tiny3-state.json', dups: '/assets/dev/dups-state.json' }[mock.mode] || '/assets/dev/sample-state.json');
  return mock.base;
}
export async function mockState() {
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
export const AGENTS_DEFAULT = [{ id: 'claude', label: 'Claude Opus', available: true, reason: null }, { id: 'codex', label: 'Codex', available: true, reason: null }];
export const idleReview = () => ({ status: 'idle', error: null, model: null, duration_ms: null, cost_usd: null, tokens: null, result: null });
export const idleReviews = () => ({ claude: idleReview(), codex: idleReview() });
export function legacyReviews(base) { // fixtures that still carry the single-agent `review` key
  if (base.reviews) return base;
  const r = base.review || idleReview();
  const claude = { ...idleReview(), ...r, model: 'opus', duration_ms: r.status === 'done' ? 60481 : null, cost_usd: r.status === 'done' ? 0.25 : null };
  if (claude.result) claude.result = { ...claude.result, findings: (claude.result.findings || []).map((f, i) => ({ id: 'claude-' + (i + 1), agent: 'claude', end_line: null, side: 'RIGHT', suggestion: null, agreed_by: [], ...f })) };
  base.reviews = { claude, codex: idleReview() };
  base.review_agents = [{ id: 'claude', label: 'Claude Opus', available: true, reason: null }, { id: 'codex', label: 'Codex', available: false, reason: 'codex was not found on PATH' }];
  delete base.review;
  return base;
}
export const mockDelay = { claude: 3000, codex: 7000 };
export function mockInit() {
  if (mock.rv) return;
  const q = qs.get('review');
  mock.rv = {};
  ['claude', 'codex'].forEach((a) => { mock.rv[a] = q === 'idle' ? { ph: 'idle', run: 0 } : q === 'running' ? { ph: 'run', run: 1, t0: performance.now(), dur: Infinity } : { ph: 'final', run: 1 }; });
}
export function mockAgentState(a, base) {
  mockInit();
  const m = mock.rv[a], fin = base.reviews[a] || idleReview();
  if (m.ph === 'run' && performance.now() - m.t0 >= m.dur) m.ph = 'final';
  if (m.ph === 'idle') return idleReview();
  if (m.ph === 'run') return { ...idleReview(), status: 'running', run: m.run || 1 };
  if (qs.get('review') === 'error' && a === 'codex') return { ...idleReview(), status: 'error', error: 'codex exited with status 1: stream disconnected before completion: error sending request for url (https://api.openai.com/v1/responses)', duration_ms: 12310 };
  return (m.run || 1) > 1 ? mockRerun(a, fin, m.run) : fin;
}
// a re-run returns different findings (the first one is gone, a new one appears) under new-style ids, like the real backend
export function mockRerun(a, fin, run) {
  const r = JSON.parse(JSON.stringify(fin)); r.run = run;
  if (!r.result) return r;
  const fl = (r.result.findings || []).slice(1);
  const base = fl[0] || { path: 'src/auth/session.ts' };
  fl.push({ agent: a, path: base.path, line: 20, end_line: null, side: 'RIGHT', severity: 'major', title: `New after re-run ${run}: refresh error is swallowed`, body: 'This finding only exists in the latest run of this agent, so it must be visible even if an older finding was dismissed.', suggestion: null, agreed_by: [] });
  fl.forEach((f, i) => { f.id = `${a}-r${run}-${i + 1}`; f.agreed_by = []; delete f.agreement; });
  r.result.findings = fl;
  return r;
}
export function mockReviews(st, base) {
  legacyReviews(st); st.review_agents = st.review_agents || AGENTS_DEFAULT;
  const b = legacyReviews(JSON.parse(JSON.stringify(base)));
  st.reviews = {};
  Object.keys(b.reviews).forEach((a) => { st.reviews[a] = JSON.parse(JSON.stringify(mockAgentState(a, b))); });
  st.review_agents = b.review_agents || AGENTS_DEFAULT;
  if (mock.mode === 'idle') st.reviews = idleReviews();
}
export function mockRun(agents) {
  mockInit();
  (agents && agents.length ? agents : ['claude', 'codex']).forEach((a) => { const inf = (mock.base && legacyReviews(mock.base).review_agents || AGENTS_DEFAULT).find((x) => x.id === a); if (inf && !inf.available) return; mock.rv[a] = { ph: 'run', run: ((mock.rv[a] && mock.rv[a].run) || 0) + 1, t0: performance.now(), dur: mockDelay[a] || 4000 }; });
}
export function mockReviewStatus() {
  mockInit();
  const v = Object.values(mock.rv);
  return v.some((x) => x.ph === 'run') ? 'running' : v.every((x) => x.ph === 'idle') ? 'idle' : qs.get('review') === 'error' ? 'error' : 'done';
}
export function mockSession() {
  const base = mock.base && mock.base.pr;
  const list = [];
  mock.visited.forEach((url) => {
    const mm = /github\.com\/([^/]+\/[^/]+)\/pull\/(\d+)/.exec(url) || [];
    const cur = url === mock.url || (!mock.url && base && url === base.url);
    list.push({ url, title: (base ? base.title : 'PR') + (mm[2] ? ' #' + mm[2] : ''), number: +mm[2] || (base && base.number) || 0, repo: mm[1] || 'acme/web-platform', provider: 'github', stage: mock.analysed.has(url) ? 'ready' : 'categorizing', review_status: cur ? mockReviewStatus() : 'idle', files: mock.base ? mock.base.files.length : 0, additions: base ? base.additions : 0, deletions: base ? base.deletions : 0 });
  });
  return list;
}
