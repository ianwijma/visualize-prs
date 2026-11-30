/* Dev-only mock layer (?mock=...): fixtures from /assets/dev. */
import { jget } from './api.js';
import { $ } from './dom.js';
import { MOCK, fKind, qs } from './state.js';
import { refresh } from './ui.js';

/* ------------------------------------------------------------------ API (real + mock) */
export const mock = { easy: new URLSearchParams(location.search).get('easy') === '1', calls: [], ic: null, cleared: false, rules: false, base: null, inboxData: null, mode: MOCK, t0: performance.now(), gen: 1, rv: null, watchNew: null, url: null, prog: MOCK === 'progress', analysed: new Set(), visited: [] };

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
  st.config = { allow_prereleases: false, check_updates: true, dyslexia_mode: !!mock.easy };
  st.analysis_mode = qs.get('analysis') === 'easy' ? 'easy' : 'normal';
  st.review_estimate = { claude: { input_chars: 41000 + 900 * st.files.length, est_cost_usd: 0.4, passes: 1 }, codex: { input_chars: 41000 + 900 * st.files.length, est_cost_usd: null, passes: qs.get('trunc') === '1' ? 3 : 1 } };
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
  mockExtras(st);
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
export function mockRun(agents, o) {
  mockInit();
  mock.calls.push({ call: 'review', agents, repo_rules: !!(o && o.repo_rules), fresh: !!(o && o.fresh) });
  if (o && o.repo_rules) mock.rules = true;
  (agents && agents.length ? agents : ['claude', 'codex']).forEach((a) => { const inf = (mock.base && legacyReviews(mock.base).review_agents || AGENTS_DEFAULT).find((x) => x.id === a); if (inf && !inf.available) return; mock.rv[a] = { ph: 'run', rules: !!(o && o.repo_rules), run: ((mock.rv[a] && mock.rv[a].run) || 0) + 1, t0: performance.now(), dur: mockDelay[a] || 4000 }; });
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

/* ------------------------------------------------------------------ round 5 fields: ?ci=passing|failing|running|none|null  ?stack=both|parent|children|none|null  ?issues=0|1
   ?local=match|nohead|none|null  ?editor=none|missing  ?cache=1 (cached analysis + reviews)  ?trunc=1 (shortened files, split review). Calls are recorded in window.__vprMock.calls. */
const q1 = (k, d) => (qs.get(k) == null ? d : qs.get(k));
const ago_ = (ms) => new Date(Date.now() - ms).toISOString();
const CHECKS = [['CI / build (ubuntu)', 'passing'], ['CI / build (macos)', 'passing'], ['CI / lint', 'passing'], ['CI / unit tests (1/3)', 'passing'], ['CI / unit tests (2/3)', 'passing'], ['CI / unit tests (3/3)', 'passing'], ['CodeQL', 'passing'], ['docs preview', 'skipped'], ['coverage upload', 'skipped']];
export function mockCi(kind) {
  if (kind === 'null') return null;
  if (kind === 'running' && performance.now() - mock.ciT0 > 9000) kind = 'passing'; // flips once, to exercise the live update
  let list = CHECKS.map(([name, state]) => ({ name, state, url: 'https://github.com/acme/web-platform/actions/runs/' + (1000 + name.length) }));
  if (kind === 'failing') { list[3].state = 'failing'; list[4].state = 'failing'; list[5].state = 'running'; list[6].url = null; }
  if (kind === 'running') { list[3].state = 'running'; list[4].state = 'running'; }
  if (kind === 'none') list = [];
  const ord = { failing: 0, running: 1, passing: 2, skipped: 3 };
  list.sort((a, b) => ord[a.state] - ord[b.state]);
  const c = { passing: 0, failing: 0, running: 0, skipped: 0, total: list.length };
  list.forEach((k) => { c[k.state]++; });
  const state = c.failing ? 'failing' : c.running ? 'running' : c.passing ? 'passing' : 'none';
  return { state, counts: c, checks: list, checked_at: ago_(240000) };
}
mock.ciT0 = performance.now();
export function mockPost(kind, body) {
  mock.calls.push({ call: kind, ...body });
  if (kind === 'open-editor') {
    const cur = mock.cur || {};
    return Promise.resolve({ editor: 'VS Code', path: body.path, line: body.line || null, warning: cur.local && cur.local.head_at_commit === false ? 'the checkout is not at the PR head commit: line numbers may differ' : null });
  }
  if (kind === 'issue-check') { mock.ic = { t0: performance.now(), fresh: !!body.fresh }; return Promise.resolve({ status: 'running' }); }
  if (kind === 'cache-clear') { mock.cleared = true; return Promise.resolve({ removed: 3 }); }
  if (kind === 'draft') { // private draft review: ?draft=github (default) | none (unavailable) | fail (every note fails); remote ids are kept in mock.draft
    const dr = mock.draft || (mock.draft = { comments: [], seq: 1 });
    const results = (body.notes || []).map((n) => {
      if (q1('draft', 'github') === 'fail' || !n.path) return { key: n.key, ok: false, id: null, url: null, error: 'Line could not be resolved to a part of the diff' };
      const id = 'PRRC_mock' + dr.seq++;
      dr.comments.push({ id, path: n.path, line: n.line || undefined, side: n.line ? n.side : undefined, body: n.body, url: `https://github.com/acme/web-platform/pull/1#discussion_r${dr.seq}` });
      return { key: n.key, ok: true, id, url: dr.comments[dr.comments.length - 1].url, error: null };
    });
    return new Promise((res) => setTimeout(() => res({ results, draft: mockDraft() }), 400));
  }
  if (kind === 'draft-edit') { const c = ((mock.draft || {}).comments || []).find((x) => x.id === body.id); if (c) c.body = body.body; return Promise.resolve({ draft: mockDraft() }); }
  if (kind === 'draft-comment-delete') { if (mock.draft) mock.draft.comments = mock.draft.comments.filter((x) => x.id !== body.id); return Promise.resolve({ draft: mockDraft() }); }
  if (kind === 'draft-delete') { if (mock.draft) mock.draft.comments = []; return Promise.resolve({ draft: mockDraft() }); }
  if (kind === 'viewed') return Promise.resolve({ ok: true });
  return Promise.resolve({});
}
export function mockDraft() {
  const k = q1('draft', 'github'), cs = (mock.draft && mock.draft.comments) || [];
  if (k === 'none') return { available: false, reason: 'Bitbucket needs credentials to save draft comments: set BITBUCKET_EMAIL + BITBUCKET_API_TOKEN', comments: [], viewed_sync: 'unavailable' };
  return { available: true, ...(cs.length ? { review_url: 'https://github.com/acme/web-platform/pull/1#pullrequestreview-1' } : {}), comments: cs.map((c) => ({ ...c })), viewed_sync: q1('viewed', 'on') === 'none' ? 'unavailable' : 'available' };
}
export function mockExtras(st) {
  if (!st.pr) {
    if (mock.prog && st.stage === 'fetching') st.pipeline = { steps: [{ id: 'fetch', title: 'Fetch the PR', models: [], status: 'running', optional: false, trigger: null, unit: 'steps', started_at: new Date(Date.now() - 600).toISOString(), duration_ms: null, done: 0, total: 0, failed: 0, calls: 0, input_tokens: null, output_tokens: null, cache_read_tokens: null, cache_creation_tokens: null, total_tokens: null, cost_usd: null, note: null, error: null, items: null }], totals: { calls: 0, wall_ms: null, started_at: new Date().toISOString() } };
    return;
  }
  mock.cur = st;
  st.pipeline = mockPipeline(st);
  st.draft = mockDraft();
  st.files.forEach((f, i) => { f.viewed_remote = st.draft.viewed_sync === 'available' ? (i === 0 ? 'viewed' : i === 1 ? 'dismissed' : 'unviewed') : null; });
  st.files.forEach((f) => { // short-text rules of the round 5 backend
    const a = f.analysis; if (!a) return;
    if (a.risk === 'low') a.risk_reason = '';
    if ((f.additions || 0) + (f.deletions || 0) < 15) a.key_changes = [];
  });
  st.ci = mockCi(q1('ci', 'passing'));
  const sk = q1('stack', 'both');
  const mk = (n, t, s) => ({ number: n, title: t, url: `https://github.com/acme/web-platform/pull/${n}`, state: s });
  st.stack = sk === 'null' ? null : { parent: sk === 'both' || sk === 'parent' ? mk(118, 'Extract the session store from the auth module', 'OPEN') : null, children: sk === 'both' || sk === 'children' ? [mk(131, 'Rotate refresh tokens', 'OPEN'), mk(134, 'Document the new auth flow', 'OPEN')] : [] };
  st.linked_issues = q1('issues', '1') === '1' ? [{ repo: 'acme/web-platform', number: 412, title: 'Sessions expire while the tab is open', url: 'https://github.com/acme/web-platform/issues/412', state: 'OPEN' }] : [];
  const ps = st.files.slice(0, 3).map((f) => f.path);
  const ic = mock.ic;
  const cacheOn = q1('cache', '0') === '1' && !mock.cleared;
  if (ic && st.linked_issues.length) {
    const running = performance.now() - ic.t0 < 2500;
    st.issue_check = q1('icerr', '0') === '1' ? { status: 'error', error: 'the model call failed: rate limited', issues: st.linked_issues, items: [], summary: '' }
      : running ? { status: 'running', error: null, issues: st.linked_issues, items: [], summary: '' }
        : { status: 'done', error: null, issues: st.linked_issues, summary: 'Refresh now rotates the token, but nothing renews a session while the tab sits idle.', items: [
          { requirement: 'Expired sessions refresh without a visible redirect', status: 'partial', evidence: ps.slice(0, 1), note: 'Refresh happens on the next request only.' },
          { requirement: 'Idle tabs keep their session alive', status: 'missing', evidence: [], note: 'No timer or visibility handler found.' },
          { requirement: 'Behaviour on a revoked token is defined', status: 'unclear', evidence: ps.slice(1, 2), note: '' },
          { requirement: 'Refresh errors are logged', status: 'met', evidence: ps.slice(0, 2), note: 'Logged in the catch branch.' },
          { requirement: 'Existing sessions stay valid after the deploy', status: 'met', evidence: [], note: '' }], model: 'sonnet', cost_usd: 0.019, duration_ms: 5549, cache: cacheOn && !ic.fresh ? { saved_at: ago_(3600000) } : null };
  } else st.issue_check = null;
  st.repo_rules = mock.rules ? { files: [{ path: 'AGENTS.md', chars: 5859, truncated: false }, { path: 'CONTRIBUTING.md', chars: 12000, truncated: true }], skipped: null } : null;
  const lc = q1('local', 'match');
  st.local = lc === 'null' ? null : lc === 'none' ? { path: null, matches: false, remote: null, head_present: false, head_at_commit: false, branch: null, reason: 'the repository directory is not inside a git checkout' }
    : { path: '/home/me/web-platform', matches: true, remote: 'origin', head_present: true, head_at_commit: lc !== 'nohead', branch: 'feature/session-refresh', reason: null };
  const ed = q1('editor', 'ok');
  st.editor = ed === 'none' ? null : { name: 'VS Code', available: ed !== 'missing' };
  st.cache = { enabled: true, analysis: cacheOn ? { saved_at: ago_(3 * 3600000) } : null };
  const trunc = q1('trunc', '0') === '1';
  st.truncations = trunc && st.files[0] ? [{ stage: 'summary', agent: null, path: st.files[0].path, kind: 'diff_compacted', reason: 'summarised from the changed lines only (the diff is 30k characters)' }] : [];
  Object.keys(st.reviews || {}).forEach((a) => {
    const r = st.reviews[a];
    if (r.status !== 'done' || !r.result) return;
    const tot = st.files.length, split = trunc && a === 'codex';
    r.coverage = { passes: split ? 3 : 1, split_by: split ? 'group' : null, max_prompt_chars: 180571, pass_budget_chars: 400000, files_total: tot, files_full_diff: tot, files_full_context: split ? Math.max(0, tot - 4) : tot,
      truncations: split ? st.files.slice(0, 4).map((f, i) => ({ stage: 'review', agent: a, path: f.path, kind: ['context_windowed', 'context_windowed', 'context_missing', 'omitted'][i], reason: ['head file is 4,100 lines: shown as +-80-line windows', 'head file is 2,900 lines: shown as +-80-line windows', 'the head file could not be fetched (HTTP 404)', 'pass limit of 6 reached'][i] })) : [] };
    r.cache = cacheOn && ((mock.rv && mock.rv[a] && mock.rv[a].run) || 1) === 1 ? { saved_at: ago_(3600000) } : null;
    r.repo_rules = !!(mock.rv && mock.rv[a] && mock.rv[a].rules);
  });
  // stats (the backend computes these; here from the fixture files)
  const KM = { code: 'code', test: 'tests', docs: 'docs', config: 'config', generated: 'generated', asset: 'generated', other: 'other' };
  const lines = { code: {}, tests: {}, docs: {}, config: {}, generated: {}, other: {} };
  Object.keys(lines).forEach((k) => { lines[k] = { added: 0, removed: 0 }; });
  const risk = { high: 0, medium: 0, low: 0, unknown: 0 };
  st.files.forEach((f) => { const k = KM[fKind(f)] || 'other'; lines[k].added += f.additions || 0; lines[k].removed += f.deletions || 0; risk[(f.analysis && f.analysis.risk) || 'unknown']++; });
  const cl = (st.pr.commits_list || []), th = st.pr.threads || [];
  const code = lines.code.added + lines.code.removed, tests = lines.tests.added + lines.tests.removed;
  st.stats = { ...(st.stats || { ai_calls: 6, cost_usd: 0.76, elapsed_ms: 6000 }), ai_ms: 23000, lines, noise_lines: 12, test_to_code_ratio: code ? Math.round((tests / code) * 100) / 100 : null,
    largest_files: st.files.slice().sort((a, b) => (b.additions + b.deletions) - (a.additions + a.deletions)).slice(0, 5).map((f) => ({ path: f.path, changed: f.additions + f.deletions, kind: KM[fKind(f)] || 'other' })),
    files_by_risk: risk, commits: cl.length || 1, authors: new Set(cl.map((c) => c.author)).size || 1,
    comments: { total: (st.pr.comments || []).length + th.reduce((a, t) => a + (t.comments || []).length, 0), threads: th.length, resolved: th.filter((t) => t.resolved).length, unresolved: th.filter((t) => !t.resolved).length, resolved_known: q1('rk', '1') === '1' },
    age_hours: Math.max(0, Math.round((Date.now() - Date.parse(st.pr.created_at || Date.now())) / 3600000)), review_estimate_usd: 0.4 };
}
if (typeof window !== 'undefined') window.__vprMock = mock;

/* ------------------------------------------------------------------ round 8: ?pipeline=done|running|failed|cached|big|none (default done; running is live: it advances while you watch) */
export function mockPipeline(st) {
  const kind = q1('pipeline', mock.prog ? 'running' : 'done');
  if (kind === 'none') return { steps: [], totals: {} };
  const sonnet = 'sonnet', haiku = 'haiku';
  const t0 = performance.now() - mock.t0;
  const S0 = (id, title, models, status, o) => ({ id, title, models, status, optional: false, trigger: null, unit: 'calls', started_at: null, duration_ms: null, done: 0, total: 0, failed: 0, calls: 0, input_tokens: null, output_tokens: null, cache_read_tokens: null, cache_creation_tokens: null, total_tokens: null, cost_usd: null, note: null, error: null, items: null, ...o });
  const paths = kind === 'big' ? Array.from({ length: 4200 }, (_, i) => `packages/app-${i % 40}/src/module-${i}.ts`) : st.files.map((f) => f.path);
  const n = paths.length, aiN = Math.max(0, n - Math.min(3, n));
  const ai = paths.slice(n - aiN);
  const cached = kind === 'cached';
  const ago = (ms) => new Date(Date.now() - ms).toISOString();
  // summary items by variant
  let counts, list, sumStatus = 'done', sumDone = aiN, sumFailed = 0, sumNote = '2 files escalated to Sonnet; 1 file split into parts; 1 file re-read in full (extra-context round)';
  const item = (path, status, o) => ({ path, status, model: haiku, started_at: null, duration_ms: null, tokens: null, cost_usd: null, error: null, note: null, ...o });
  if (kind === 'running' || kind === 'big') {
    const per = kind === 'big' ? 40 : 700, parallel = kind === 'big' ? 24 : 3;
    const doneN = Math.min(aiN, Math.floor(t0 / per)), runN = Math.min(parallel, aiN - doneN);
    sumDone = doneN; sumStatus = doneN >= aiN ? 'done' : 'running';
    const failIx = kind === 'big' ? [3, 17, 18] : [];
    const doneItems = ai.slice(0, doneN).map((p, i) => item(p, 'done', { duration_ms: 1800 + (i % 7) * 400, tokens: i % 5 === 0 ? 2400 + i : null, cost_usd: i % 5 === 0 ? 0.0021 : null, model: i % 9 === 4 ? sonnet : haiku, note: i % 9 === 4 ? 'split into 3 parts' : null }));
    const failed = failIx.filter((i) => i < doneN).map((i) => item(ai[i], 'failed', { duration_ms: 31000, error: 'claude (haiku) timed out after 120s' }));
    sumFailed = failed.length; sumDone = doneN - failed.length;
    const okItems = doneItems.filter((x) => !failIx.some((i) => ai[i] === x.path));
    const running = ai.slice(doneN, doneN + runN).map((p) => item(p, 'running', { started_at: ago(900) }));
    const waiting = ai.slice(doneN + runN, doneN + runN + 50).map((p) => item(p, 'waiting', { model: null }));
    list = [...running, ...failed, ...waiting, ...okItems.slice(-100).reverse()];
    counts = { total: aiN, waiting: aiN - doneN - runN, running: runN, done: okItems.length, failed: failed.length };
    if (sumStatus === 'done') sumNote = null;
  } else {
    const failed = kind === 'failed' ? ai.slice(0, 2) : [];
    const doneItems = ai.filter((p) => !failed.includes(p)).map((p, i) => item(p, 'done', { duration_ms: 1500 + i * 300, tokens: i % 4 === 0 ? 2100 + i * 10 : null, cost_usd: i % 4 === 0 ? 0.002 : null, model: i === 1 ? sonnet : haiku, note: i === 1 ? 'whole-file round' : null }));
    list = [...failed.map((p) => item(p, 'failed', { duration_ms: 120000, error: 'claude (haiku) timed out after 120s' })), ...doneItems.slice(-100).reverse()];
    counts = { total: aiN, waiting: 0, running: 0, done: doneItems.length, failed: failed.length };
    sumDone = doneItems.length; sumFailed = failed.length;
  }
  const items = { counts, list, truncated: list.length < counts.total };
  const summRunning = sumStatus === 'running';
  const fin = (kind === 'done' || kind === 'failed') ;
  const steps = [
    S0('fetch', 'Fetch the PR', [], 'done', { unit: 'steps', done: 1, total: 1, duration_ms: 1900, started_at: ago(60000), note: `${n} files from github` }),
    S0('triage', 'Set aside files that need no AI (lockfiles, generated, binary, empty)', [], 'done', { unit: 'files', done: n - aiN, total: n }),
    cached ? S0('patterns', 'Name repeated changes', [haiku], 'cached', { calls: 2, total: 2, done: 2, input_tokens: 1900, output_tokens: 160, cost_usd: 0.0031, duration_ms: 2800, note: 'from cache' })
      : S0('patterns', 'Name repeated changes', [haiku], 'done', { calls: 2, total: 2, done: 2, input_tokens: 1900, output_tokens: 160, cache_read_tokens: 0, cache_creation_tokens: 0, total_tokens: 2060, cost_usd: 0.0031, duration_ms: 2800, started_at: ago(50000) }),
    cached ? S0('summaries', 'Summarise each file', [haiku, sonnet], 'cached', { unit: 'files', calls: 0, total: aiN, done: aiN, note: 'from cache (original cost and tokens were not recorded)' })
      : S0('summaries', 'Summarise each file', [haiku, sonnet], sumStatus, { unit: 'files', started_at: ago(Math.min(50000, 8000 + t0)), duration_ms: summRunning ? null : 21400, done: sumDone, total: aiN, failed: sumFailed, calls: Math.max(1, sumDone + sumFailed), input_tokens: 41000 + sumDone * 900, output_tokens: 6200 + sumDone * 120, cache_read_tokens: 120000, cache_creation_tokens: 9000, total_tokens: 176200, cost_usd: Math.round((0.05 + sumDone * 0.004) * 1000) / 1000, note: sumNote, items }),
  ];
  const later = summRunning ? 'pending' : null;
  steps.push(
    cached ? S0('group', 'Group files and find relationships', [sonnet], 'cached', { total: 1, done: 1, calls: 1, input_tokens: 8800, output_tokens: 1400, cost_usd: 0.071, duration_ms: 14300, note: 'from cache' })
      : S0('group', 'Group files and find relationships', [sonnet], later || (kind === 'running' ? 'running' : 'done'), { total: 1, done: later || kind === 'running' ? 0 : 1, calls: later ? 0 : 1, input_tokens: later ? null : 8800, output_tokens: later ? null : 1400, cache_read_tokens: later ? null : 21000, cost_usd: later ? null : 0.071, duration_ms: later || kind === 'running' ? null : 14300, started_at: later ? null : ago(14000), ...(kind === 'failed' ? { status: 'failed', error: 'claude exited with 1: rate limited', note: 'showing a fallback grouping by directory', done: 0, input_tokens: null, output_tokens: null, cost_usd: null, calls: 1, duration_ms: 9100 } : {}) }),
    cached ? S0('description', 'Check the description against the diff', [sonnet], 'cached', { total: 1, done: 1, calls: 1, input_tokens: 6200, output_tokens: 700, cost_usd: 0.038, duration_ms: 9100, note: 'from cache' })
      : S0('description', 'Check the description against the diff', [sonnet], later || (kind === 'running' ? 'running' : 'done'), { total: 1, done: later || kind === 'running' ? 0 : 1, calls: later ? 0 : 1, input_tokens: later ? null : 6200, output_tokens: later ? null : 700, cost_usd: later ? null : 0.038, duration_ms: later || kind === 'running' ? null : 9100, started_at: later ? null : ago(9000) }),
    S0('issues', 'Check linked issues', [sonnet], 'not_run', { optional: true, trigger: 'runs when you press \u201cCheck issues\u201d (needs a linked issue)' }),
    S0('review:claude', 'AI review: Claude Opus', ['opus'], 'not_run', { optional: true, unit: 'passes', trigger: 'runs when you start a review' }),
    S0('review:codex', 'AI review: Codex', [], 'done', { optional: true, unit: 'passes', total: 2, done: 2, calls: 2, total_tokens: 48200, cost_usd: null, duration_ms: 212000, started_at: ago(400000), note: null }),
    S0('ask', 'Explain and ask', [haiku, sonnet], 'done', { optional: true, done: 2, total: 2, calls: 2, input_tokens: 5100, output_tokens: 620, cost_usd: 0.012 }),
  );
  if (kind === 'running') { steps.find((x) => x.id === 'review:codex').status = 'not_run'; Object.assign(steps.find((x) => x.id === 'review:codex'), { trigger: 'runs when you start a review', done: 0, total: 0, calls: 0, total_tokens: null, duration_ms: null, started_at: null }); steps.find((x) => x.id === 'ask').status = 'not_run'; Object.assign(steps.find((x) => x.id === 'ask'), { trigger: 'runs when you ask a question about a file, group or the PR', done: 0, total: 0, calls: 0, input_tokens: null, output_tokens: null, cost_usd: null }); }
  if (kind === 'big') steps.forEach((x) => { if (x.optional) { x.status = 'not_run'; x.trigger = x.trigger || 'runs when you start it'; x.done = 0; x.total = 0; x.calls = 0; x.total_tokens = null; x.input_tokens = null; x.output_tokens = null; x.cost_usd = null; x.duration_ms = null; x.started_at = null; } });
  const spent = steps.filter((x) => x.status !== 'cached');
  const sum = (k) => { const v = spent.map((x) => x[k]).filter((x) => x != null); return v.length ? v.reduce((a, b) => a + b, 0) : null; };
  const totals = { calls: spent.reduce((a, x) => a + x.calls, 0), input_tokens: sum('input_tokens'), output_tokens: sum('output_tokens'), cache_read_tokens: sum('cache_read_tokens'), cache_creation_tokens: sum('cache_creation_tokens'), total_tokens: null, cost_usd: sum('cost_usd'), wall_ms: steps.some((x) => x.status === 'running') ? null : 52000, started_at: ago(60000), cached_cost_usd: cached ? 0.1121 : null, cached_steps: steps.filter((x) => x.status === 'cached').length };
  if (fin || cached) totals.wall_ms = cached ? 0 : 52000;
  return { steps, totals };
}
