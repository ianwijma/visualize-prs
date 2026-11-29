/* vpr frontend — plain JS, no build step. See docs/SPEC.md for the State contract. */
(() => {
'use strict';

/* ------------------------------------------------------------------ helpers */
const $ = (id) => document.getElementById(id);
const qs = new URLSearchParams(location.search);
const MOCK = qs.get('mock'); // '1' | 'progress' | 'watch' | 'idle' | null
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const basename = (p) => p.split('/').pop();
const dirname = (p) => (p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '');
const fmtN = (n) => (n >= 10000 ? (n / 1000).toFixed(0) + 'k' : n >= 1000 ? (n / 1000).toFixed(1) + 'k' : String(n));
const cv = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
const KINDS = ['code', 'test', 'docs', 'config', 'asset', 'generated', 'other'];
const REL_KINDS = ['imports', 'calls', 'tests', 'configures', 'documents', 'renames', 'related'];
const SHAPES = { code: 'ellipse', test: 'round-diamond', docs: 'round-rectangle', config: 'hexagon', asset: 'round-triangle', generated: 'octagon', other: 'barrel' };
const SEV = ['critical', 'major', 'minor', 'nit'];

function ago(iso) {
  if (!iso) return '';
  const t = Date.parse(iso);
  if (isNaN(t)) return '';
  const s = Math.max(0, (Date.now() - t) / 1000);
  if (s < 60) return 'just now';
  const u = [[60, 'm'], [3600, 'h'], [86400, 'd'], [2592000, 'mo'], [31536000, 'y']];
  if (s < 3600) return Math.floor(s / 60) + 'm ago';
  if (s < 86400) return Math.floor(s / 3600) + 'h ago';
  if (s < 2592000) return Math.floor(s / 86400) + 'd ago';
  if (s < 31536000) return Math.floor(s / 2592000) + 'mo ago';
  return Math.floor(s / 31536000) + 'y ago';
}
function dt(iso) { const d = new Date(iso); return isNaN(d) ? '' : d.toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }); }

if (window.DOMPurify) {
  DOMPurify.addHook('afterSanitizeAttributes', (n) => {
    if (n.tagName === 'A') {
      const h = n.getAttribute('href') || '';
      if (/^(https?:|mailto:)/i.test(h)) { n.setAttribute('target', '_blank'); n.setAttribute('rel', 'noopener noreferrer'); }
      else if (!h.startsWith('#')) n.removeAttribute('href');
    }
  });
}
function md(t) {
  if (!t) return '';
  try { return DOMPurify.sanitize(marked.parse(String(t), { gfm: true, breaks: false })); } catch (e) { return '<p>' + esc(t) + '</p>'; }
}
function toast(msg, err) {
  const el = document.createElement('div');
  el.className = 'toast' + (err ? ' err' : '');
  el.textContent = msg;
  $('toasts').appendChild(el);
  setTimeout(() => el.remove(), err ? 6000 : 2200);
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
let theme = qs.get('theme') || (() => { try { return localStorage.getItem('vpr-theme') || ''; } catch (e) { return ''; } })();
let showTimeline = (() => { try { return localStorage.getItem('vpr-timeline') === '1'; } catch (e) { return false; } })();
let colorBy = 'risk', showRel = true;

function resetUi() {
  Object.assign(ui, {
    sel: { type: 'pr' }, tab: 'overview', focus: null, diff: null, search: '', commit: null,
    collapseDefault: null, override: new Map(), dismissed: new Set(), review_pending: false,
    drawer: false, panelTop: true, diffLimit: 3000, watchDismissed: null, searchIdx: 0,
  });
  const s = $('search'); if (s) s.value = '';
}
resetUi();
const bump = () => { uiv++; refresh(); };

/* ------------------------------------------------------------------ API (real + mock) */
const mock = { base: null, inboxData: null, mode: MOCK, t0: performance.now(), gen: 1, review: null, reviewT0: 0, watchNew: null };

async function jget(url) {
  const r = await fetch(url, { cache: 'no-store' });
  if (!r.ok) throw new Error(((await r.text().catch(() => '')) || 'HTTP ' + r.status).slice(0, 300));
  return r.json();
}
async function mockBase() {
  if (!mock.base) mock.base = await jget(mock.mode === 'big' ? '/assets/dev/sample-state-big.json' : '/assets/dev/sample-state.json');
  return mock.base;
}
async function mockState() {
  const base = await mockBase();
  const st = JSON.parse(JSON.stringify(base));
  st.generation = mock.gen;
  const rv = base.review;
  if (qs.get('review') === 'idle' || mock.review) {
    if (mock.review === 'running') {
      if (performance.now() - mock.reviewT0 > 3500) mock.review = 'done';
    }
    if (mock.review === 'running') st.review = { status: 'running', error: null, result: null };
    else if (mock.review === 'done') st.review = rv;
    else st.review = { status: 'idle', error: null, result: null };
  }
  if (mock.mode === 'idle') return { stage: 'idle', generation: mock.gen, progress: { done: 0, total: 0, message: '' }, error: null, pr: null, files: [], graph: null, review: { status: 'idle', error: null, result: null }, stats: { ai_calls: 0, cost_usd: 0, elapsed_ms: 0 } };
  if (mock.mode === 'watch') {
    if (!mock.watchNew) mock.watchNew = await jget('/assets/dev/sample-watch.json');
    st.watch = { head_sha: base.watch.head_sha, latest_head_sha: mock.watchNew[mock.watchNew.length - 1].sha, new_commits: mock.watchNew, checked_at: new Date().toISOString() };
  }
  if (mock.mode === 'progress') {
    const t = performance.now() - mock.t0;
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
    st.review = { status: 'idle', error: null, result: null };
  }
  return st;
}
async function getState() { return MOCK ? mockState() : jget('/api/state'); }
async function getInbox() {
  if (MOCK) { if (!mock.inboxData) mock.inboxData = await jget('/assets/dev/sample-inbox.json'); await new Promise((r) => setTimeout(r, 250)); return mock.inboxData; }
  return jget('/api/inbox');
}
async function postReview() {
  if (MOCK) { mock.review = 'running'; mock.reviewT0 = performance.now(); return; }
  const r = await fetch('/api/review', { method: 'POST' });
  if (!r.ok && r.status !== 202) throw new Error(await r.text());
}
async function postOpen(url) {
  if (MOCK) { mock.mode = 'progress'; mock.t0 = performance.now(); mock.gen++; mock.review = null; return; }
  const r = await fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ url }) });
  if (!r.ok && r.status !== 202) throw new Error((await r.text()) || 'HTTP ' + r.status);
}
async function getCommit(sha) {
  if (MOCK) return jget(`/assets/dev/sample-commit-${sha.slice(0, 7)}.json`);
  return jget('/api/commit/' + encodeURIComponent(sha));
}

/* ------------------------------------------------------------------ polling */
let pollTimer = null, polling = false;
function busy(st) { return !st || ['fetching', 'categorizing', 'relating'].includes(st.stage) || st.review?.status === 'running' || ui.review_pending; }
function schedule() {
  clearTimeout(pollTimer);
  pollTimer = setTimeout(poll, busy(S) ? 1000 : 10000);
}
async function poll() {
  if (polling) return;
  polling = true;
  try { const st = await getState(); connErr = null; onState(st); }
  catch (e) { connErr = String(e.message || e); refresh(); }
  polling = false;
  schedule();
}
function kick() { clearTimeout(pollTimer); poll(); }

let firstState = true;
function onState(st) {
  const prevGen = S ? S.generation : null;
  const gen = st.generation;
  if (S && prevGen !== gen) { resetUi(); resetGraph(); closeDiffDom(); }
  if (ui.review_pending && st.review && st.review.status !== 'idle') ui.review_pending = false;
  st.files = st.files || [];
  st._sig = JSON.stringify([st.stage, st.error, st.pr, st.graph, st.review, st.watch, st.files.map((f) => [f.path, f.status, f.additions, f.deletions, f.analysis, f.binary, f.truncated])]);
  S = st;
  if (firstState) {
    firstState = false;
    const want = qs.get('pr');
    if (want && !MOCK && (st.stage === 'idle' || (st.pr && st.pr.url !== want))) { openPr(want, true); return; }
  }
  syncUrl();
  maybeNotify();
  refresh();
}
function syncUrl() {
  if (!S || !S.pr) return;
  const p = new URLSearchParams(location.search);
  if (p.get('pr') === S.pr.url) return;
  p.set('pr', S.pr.url);
  try { history.replaceState(null, '', '?' + p.toString()); } catch (e) { /* ignore */ }
}

async function openPr(url, silent) {
  url = (url || '').trim();
  if (!url) return;
  try {
    await postOpen(url);
  } catch (e) { toast('Could not open PR: ' + (e.message || e), true); return; }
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
  if (graph && Array.isArray(graph.groups) && graph.groups.length) {
    const order = graph.review_order || [];
    const gs = graph.groups.slice().sort((a, b) => {
      const ia = order.indexOf(a.id), ib = order.indexOf(b.id);
      return (ia < 0 ? 1e6 : ia) - (ib < 0 ? 1e6 : ib);
    });
    const seen = new Set();
    groups = gs.map((g) => ({ id: g.id, title: g.title, summary: g.summary, files: (g.files || []).filter((p) => byPath.has(p) && !seen.has(p) && seen.add(p)) }));
    const rest = files.filter((f) => !seen.has(f.path)).map((f) => f.path);
    if (rest.length) groups.push({ id: '_other', title: 'Other', summary: 'Files not assigned to a group.', files: rest });
  } else if (files.length) {
    provisional = true;
    const mp = new Map();
    for (const f of files) { const k = (f.analysis && f.analysis.category) || topDir(f.path); if (!mp.has(k)) mp.set(k, []); mp.get(k).push(f.path); }
    groups = [...mp.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0])).map(([k, fl]) => ({ id: 'p:' + k, title: k, summary: '', files: fl }));
  }
  const fileGroup = new Map();
  groups.forEach((g, i) => { g.n = i + 1; g.add = 0; g.del = 0; g.risk = { low: 0, medium: 0, high: 0, none: 0 }; g.files.forEach((p) => { fileGroup.set(p, g); const f = byPath.get(p); g.add += f.additions || 0; g.del += f.deletions || 0; g.risk[(f.analysis && f.analysis.risk) || 'none']++; }); });
  const rels = ((graph && graph.relationships) || []).filter((r) => byPath.has(r.from) && byPath.has(r.to) && r.from !== r.to);
  const relOut = new Map(), relIn = new Map();
  rels.forEach((r) => { (relOut.get(r.from) || relOut.set(r.from, []).get(r.from)).push(r); (relIn.get(r.to) || relIn.set(r.to, []).get(r.to)).push(r); });
  const order = groups.flatMap((g) => g.files);
  const res = S.review && S.review.result;
  const findings = new Map();
  if (res && Array.isArray(res.findings)) res.findings.forEach((f, i) => { f._i = i; f._k = f.path + '|' + f.line + '|' + f.title; if (!findings.has(f.path)) findings.set(f.path, []); findings.get(f.path).push(f); });
  const m = { files, byPath, groups, provisional, fileGroup, rels, relOut, relIn, order, findings, groupById: new Map(groups.map((g) => [g.id, g])) };
  modelCache = { sig: S._sig, m };
  return m;
}
const worstRisk = (g) => (g.risk.high ? 'high' : g.risk.medium ? 'medium' : g.risk.low ? 'low' : 'none');
const fKind = (f) => (f.analysis && f.analysis.kind) || guessKind(f.path);
const fRisk = (f) => (f.analysis && f.analysis.risk) || 'none';
const openFindings = (m, path) => (m.findings.get(path) || []).filter((f) => !ui.dismissed.has(f._k));
function isCollapsed(m, gid) {
  if (ui.override.has(gid)) return ui.override.get(gid);
  const d = ui.collapseDefault === null ? m.files.length > 60 : ui.collapseDefault;
  return d;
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
function ensureCommit(sha) {
  if (commitCache.has(sha)) return commitCache.get(sha);
  const e = { loading: true, data: null, error: null };
  commitCache.set(sha, e);
  getCommit(sha).then((d) => { e.data = d; e.loading = false; }, (er) => { e.error = String(er.message || er); e.loading = false; }).then(() => { uiv++; refresh(); });
  return e;
}

/* ------------------------------------------------------------------ graph */
let cy = null, curKey = '', userMoved = false, lastLayoutAt = 0, pendingTimer = null, curFocus = null;
let tipEl = null;

function buildStyle() {
  const text = cv('--text'), bg = cv('--bg-canvas'), border = cv('--border'), accent = cv('--accent'), warn = cv('--warn'), danger = cv('--danger');
  const sans = cv('--sans');
  return [
    { selector: 'node', style: { label: 'data(label)', color: text, 'font-family': sans, 'font-size': 11, 'text-valign': 'bottom', 'text-halign': 'center', 'text-margin-y': 5, 'text-wrap': 'ellipsis', 'text-max-width': 'data(tw)', 'background-color': 'data(col)', shape: 'data(shape)', width: 'data(sz)', height: 'data(sz)', 'border-width': 0, 'text-outline-color': bg, 'text-outline-width': 2.5, 'min-zoomed-font-size': 'data(mz)', 'overlay-opacity': 0, 'transition-property': 'opacity', 'transition-duration': '0.15s' } },
    { selector: 'node[type="root"]', style: { 'text-valign': 'center', 'text-margin-y': 0, color: '#fff', 'font-weight': 700, 'font-size': 14, 'text-outline-width': 0, 'border-width': 4, 'border-color': cv('--bg-elev'), 'min-zoomed-font-size': 0 } },
    { selector: 'node[type="group"]', style: { 'font-size': 13, 'font-weight': 700, 'text-wrap': 'wrap', 'text-max-width': 170, 'text-background-color': bg, 'text-background-opacity': 0.72, 'text-background-padding': 3, 'text-background-shape': 'roundrectangle', 'text-outline-width': 0, 'text-margin-y': 7, 'border-width': 4, 'border-color': 'data(bcol)', 'min-zoomed-font-size': 0 } },
    { selector: 'node[type="group"].collapsed', style: { 'border-style': 'dashed', 'background-opacity': 0.55 } },
    { selector: 'node[type="file"]', style: { 'border-width': 1.5, 'border-color': bg } },
    { selector: 'node[type="badge"]', style: { events: 'no', label: 'data(label)', 'text-valign': 'center', 'text-margin-y': 0, color: '#fff', 'font-size': 9, 'font-weight': 800, 'text-outline-width': 0, 'min-zoomed-font-size': 0, 'border-width': 1.5, 'border-color': bg, 'z-index': 50 } },
    { selector: 'edge', style: { 'curve-style': 'straight', width: 1.2, 'line-color': border, opacity: 0.7, events: 'no' } },
    { selector: 'edge.tree', style: { width: 1.3 } },
    { selector: 'edge.top', style: { width: 2.4, 'line-color': cv('--text-faint'), opacity: 0.5 } },
    { selector: 'edge.rel', style: { 'curve-style': 'bezier', 'control-point-step-size': 36, 'line-style': 'dashed', 'line-dash-pattern': [7, 4], 'line-color': 'data(col)', 'target-arrow-color': 'data(col)', 'target-arrow-shape': 'triangle', 'arrow-scale': 0.85, width: 1.8, opacity: 0.7, 'z-index': 5, events: 'yes', 'loop-direction': '-45deg' } },
    { selector: 'edge.rel.hl', style: { width: 3, opacity: 1, 'z-index': 40 } },
    { selector: '.dim', style: { opacity: 0.12 } },
    { selector: 'edge.faded', style: { opacity: 0.07 } },
    { selector: 'node.sel', style: { 'border-width': 4, 'border-color': text, 'border-opacity': 1, 'min-zoomed-font-size': 0, 'z-index': 60, 'font-weight': 700 } },
    { selector: 'node[type="file"].nb', style: { 'min-zoomed-font-size': 0, 'text-max-width': 150 } },
    { selector: 'node[type="file"].hover, node[type="file"].match', style: { 'min-zoomed-font-size': 0, 'text-max-width': 260, 'font-weight': 700, 'z-index': 70 } },
    { selector: 'node[type="file"].match', style: { 'border-width': 3.5, 'border-color': warn } },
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
    if (d.type === 'file' || d.type === 'badge') selectFile(d.path, true);
    else if (d.type === 'group') selectGroup(d.gid, true);
    else if (d.type === 'root') selectPr();
  });
  cy.on('dbltap', 'node', (e) => {
    const d = e.target.data();
    if (d.type === 'file' || d.type === 'badge') openDiff(d.path);
    else if (d.type === 'group') diveGroup(d.gid);
  });
  cy.on('tap', (e) => { if (e.target === cy) selectPr(); });
  cy.on('mouseover', 'node', (e) => {
    const n = e.target, d = n.data();
    if (d.type === 'file') n.addClass('hover');
    if (d.type === 'file' || d.type === 'group' || d.type === 'root') showTip(e, d);
    $('cy').style.cursor = 'pointer';
  });
  cy.on('mouseout', 'node', (e) => { e.target.removeClass('hover'); hideTip(); $('cy').style.cursor = ''; });
  cy.on('mouseover', 'edge.rel', (e) => { e.target.addClass('hl'); showTip(e, { type: 'rel', kind: e.target.data('kind'), reason: e.target.data('reason'), from: e.target.data('from'), to: e.target.data('to') }); });
  cy.on('mouseout', 'edge.rel', (e) => { e.target.removeClass('hl'); hideTip(); applyHighlight(); });
  cy.on('mousemove', (e) => { if (!tipEl.hidden) posTip(e); });
  cy.on('pan zoom', hideTip);
}
function showTip(e, d) {
  const m = model();
  let h = '';
  if (d.type === 'file') {
    const f = m.byPath.get(d.path);
    h = `<div class="p">${esc(d.path)}</div>` + (f && f.analysis ? `<div class="d">${esc(f.analysis.summary)}</div>` : '') + (f ? `<div class="d"><span class="add">+${f.additions}</span> <span class="del">-${f.deletions}</span> · ${esc(f.status)}</div>` : '');
  } else if (d.type === 'group') {
    const g = m.groupById.get(d.gid);
    h = `<div class="p">${esc(d.full || '')}</div>` + (g ? `<div class="d">${g.files.length} files · <span class="add">+${g.add}</span> <span class="del">-${g.del}</span></div>` : '');
  } else if (d.type === 'root') h = `<div class="p">${esc(S.pr ? S.pr.title : '')}</div>`;
  else if (d.type === 'rel') h = `<div class="p"><span class="kchip" style="--c:var(--rel-${d.kind})">${esc(d.kind)}</span></div><div class="d">${esc(basename(d.from))} → ${esc(basename(d.to))}</div><div class="d">${esc(d.reason || '')}</div>`;
  tipEl.innerHTML = h; tipEl.hidden = false; posTip(e);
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
function layoutOverview(groups, total) {
  const pos = new Map();
  const s = total <= 40 ? 100 : total <= 100 ? 76 : 64;
  const ringGap = total <= 40 ? 70 : 56;
  const w = groups.map((g) => (g.collapsed ? 2 : Math.pow(Math.max(3, g.files.length), 0.85)));
  const W = w.reduce((a, b) => a + b, 0) || 1;
  const Rg = Math.max(260, (total * s) / (2 * Math.PI * 2.2), (groups.length * 200) / (2 * Math.PI));
  let a = -Math.PI / 2;
  groups.forEach((g, i) => {
    const span = (2 * Math.PI * w[i]) / W, mid = a + span / 2;
    a += span;
    pos.set(g.nid, { x: Math.cos(mid) * Rg, y: Math.sin(mid) * Rg });
    if (g.collapsed) return;
    const files = g.files.slice().sort();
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
  return pos;
}
function layoutFocus(g) {
  const pos = new Map(); pos.set(g.nid, { x: 0, y: 0 });
  const files = g.files.slice().sort();
  const s = 118; let r = 190, idx = 0, ring = 0;
  while (idx < files.length) {
    const cap = Math.max(1, Math.floor((2 * Math.PI * r) / s));
    const m = Math.min(cap, files.length - idx);
    const off = ring % 2 ? Math.PI / m : -Math.PI / 2;
    for (let k = 0; k < m; k++) { const ang = off + (k / m) * 2 * Math.PI; pos.set('f:' + files[idx + k], { x: Math.cos(ang) * r, y: Math.sin(ang) * r }); }
    idx += m; r += 105; ring++;
  }
  return pos;
}

function fileColor(f) {
  if (colorBy === 'kind') return cv('--kind-' + fKind(f)) || cv('--kind-other');
  return cv('--risk-' + fRisk(f)) || cv('--risk-none');
}
function groupColor() { return cv('--accent'); }

let lastThemeSig = '';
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
  // layout key = node set
  const themeSig = cv('--bg') + colorBy;
  const structKey = (focus ? 'F:' + focus.id : 'O') + '|' + vis.map((g) => g.id + (focus ? false : g.collapsed) + ':' + (focus || !g.collapsed ? g.files.join(',') : g.files.length)).join(';');
  const nodeKeyChanged = structKey !== curKey;
  // throttle provisional re-layouts so the graph does not jump every poll
  if (nodeKeyChanged && cy.nodes().length && m.provisional && !focus && !wasFocus && Date.now() - lastLayoutAt < 2500) {
    pendingTimer = setTimeout(updateGraph, 2600 - (Date.now() - lastLayoutAt));
    return;
  }
  const visTotal = vis.reduce((n, g) => n + (g.collapsed ? 0 : g.files.length), 0);
  const pos = focus ? layoutFocus(vis[0]) : layoutOverview(vis, visTotal);
  const dense = total > 40;
  const spacing = focus ? 118 : visTotal <= 40 ? 100 : visTotal <= 100 ? 76 : 64;
  const want = new Map(); // id -> {data, pos, classes}
  const add = (id, data, classes) => want.set(id, { id, data, classes });
  const maxLines = Math.max(1, ...m.groups.map((g) => g.add + g.del));
  if (!focus && vis.length) add('root', { type: 'root', label: S.pr ? '#' + S.pr.number : 'PR', col: cv('--accent'), sz: 78, shape: 'ellipse', tw: 70, mz: 0 }, '');
  vis.forEach((g) => {
    const lines = g.add + g.del;
    const sz = Math.round(40 + Math.min(46, Math.sqrt(lines) * 1.9));
    const lbl = (g.n + '. ' + g.title) + (g.collapsed && !focus ? `\n+${g.files.length} files` : '');
    add(g.nid, { type: 'group', gid: g.id, label: lbl, full: g.n + '. ' + g.title, col: groupColor(), bcol: cv('--risk-' + worstRisk(g)), sz, shape: 'ellipse', tw: 170, mz: 0 }, g.collapsed && !focus ? 'collapsed' : '');
    if (!focus) add('t:root>' + g.nid, { source: 'root', target: g.nid }, 'tree top');
    if (g.collapsed && !focus) return;
    g.files.forEach((p) => {
      const f = m.byPath.get(p);
      const kind = fKind(f);
      const sz2 = Math.round(14 + Math.min(16, Math.sqrt((f.additions || 0) + (f.deletions || 0)) * 1.1));
      add('f:' + p, { type: 'file', path: p, label: basename(p), col: fileColor(f), sz: sz2, shape: SHAPES[kind] || 'ellipse', tw: spacing - 8, mz: focus ? 0 : dense ? 11 : 7, gid: g.id }, '');
      add('t:' + g.nid + '>f:' + p, { source: g.nid, target: 'f:' + p }, 'tree');
      const nf = openFindings(m, p).length;
      if (nf) add('b:' + p, { type: 'badge', path: p, label: String(nf), col: cv('--danger'), sz: 15, shape: 'ellipse', tw: 20, mz: 0 }, '');
    });
  });
  if (showRel) {
    m.rels.forEach((r, i) => {
      const a = 'f:' + r.from, b = 'f:' + r.to;
      if (!want.has(a) || !want.has(b)) return;
      add('r:' + r.from + '>' + r.to + ':' + r.kind, { source: a, target: b, kind: r.kind, reason: r.reason, from: r.from, to: r.to, col: cv('--rel-' + r.kind) || cv('--rel-related') }, 'rel');
    });
  }
  // diff against existing
  const first = cy.nodes().length === 0;
  cy.batch(() => {
    cy.elements().forEach((el) => { if (!want.has(el.id())) el.remove(); });
    // nodes first
    want.forEach((w, id) => {
      if (w.data.source) return;
      let n = cy.getElementById(id);
      const p = pos.get(id) || (w.data.type === 'badge' ? (() => { const q = pos.get('f:' + w.data.path); return q ? { x: q.x + 10, y: q.y - 10 } : { x: 0, y: 0 }; })() : { x: 0, y: 0 });
      const bp = w.data.type === 'badge' ? (() => { const q = pos.get('f:' + w.data.path); return q ? { x: q.x + 10, y: q.y - 10 } : p; })() : p;
      if (n.empty()) { n = cy.add({ group: 'nodes', data: { id, ...w.data }, position: { x: bp.x, y: bp.y } }); }
      else {
        n.data(w.data);
        if (nodeKeyChanged) { if (first) n.position(bp); else n.animate({ position: bp }, { duration: 420, easing: 'ease-in-out-cubic' }); }
      }
      n.toggleClass('collapsed', w.classes === 'collapsed');
    });
    want.forEach((w, id) => {
      if (!w.data.source) return;
      const e = cy.getElementById(id);
      if (e.empty()) cy.add({ group: 'edges', data: { id, ...w.data }, classes: w.classes });
      else e.data(w.data);
    });
  });
  targetPts = [];
  want.forEach((w, id) => { if (!w.data.source && w.data.type !== 'badge') { const p = pos.get(id); if (p) targetPts.push(p); } });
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
  lastThemeSig = themeSig;
  applyHighlight();
}
function openFindingsMap(m) { const out = []; m.findings.forEach((l, p) => { const n = l.filter((f) => !ui.dismissed.has(f._k)).length; if (n) out.push(p + ':' + n); }); return out; }
let targetPts = null;
function fit(animate) {
  if (!cy) return;
  cy.resize();
  let pts = targetPts;
  if (!pts || !pts.length) pts = cy.nodes().filter((n) => n.data('type') !== 'badge').map((n) => n.position());
  if (!pts.length) return;
  const xs = pts.map((p) => p.x), ys = pts.map((p) => p.y);
  const x1 = Math.min(...xs), x2 = Math.max(...xs), y1 = Math.min(...ys), y2 = Math.max(...ys);
  const pad = 70, w = cy.width(), h = cy.height();
  let z = Math.min((w - 2 * pad) / Math.max(1, x2 - x1), (h - 2 * pad) / Math.max(1, y2 - y1), 1.15);
  z = Math.max(z, cy.minZoom());
  const pan = { x: w / 2 - (z * (x1 + x2)) / 2, y: h / 2 - (z * (y1 + y2)) / 2 };
  if (animate) cy.animate({ zoom: z, pan }, { duration: 380 }); else { cy.zoom(z); cy.pan(pan); }
}
function centerOn(id, zoomMin) {
  if (!cy) return;
  const n = cy.getElementById(id);
  if (n.empty()) return;
  cy.animate({ center: { eles: n }, zoom: Math.max(cy.zoom(), zoomMin || 0.9) }, { duration: 320 });
}

function commitSet() {
  if (!ui.commit) return null;
  const c = allCommits().find((x) => x.sha === ui.commit);
  const f = commitFiles(c);
  return f ? new Set(f) : null;
}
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
  const cs = commitSet(), ss = searchSet(m);
  const filtering = !!(cs || ss || ui.commit);
  const lit = (p) => (!cs || cs.has(p)) && (!ss || ss.has(p));
  const selPath = ui.sel.type === 'file' ? ui.sel.path : null;
  const selNeighbors = new Set();
  if (selPath) { (m.relOut.get(selPath) || []).forEach((r) => selNeighbors.add(r.to)); (m.relIn.get(selPath) || []).forEach((r) => selNeighbors.add(r.from)); }
  const csPending = ui.commit && !cs;
  cy.batch(() => {
    cy.elements().removeClass('dim hl match touched nb faded sel');
    cy.nodes().forEach((n) => {
      const d = n.data();
      if (d.type === 'file') {
        const l = lit(d.path) && !csPending;
        if ((cs || ss || csPending) && !l) n.addClass('dim');
        if (ss && ss.has(d.path)) n.addClass('match');
        if (cs && cs.has(d.path)) n.addClass('touched');
        if (selPath && selNeighbors.has(d.path)) n.addClass('nb');
        if (selPath === d.path) n.addClass('sel');
      } else if (d.type === 'badge') {
        if ((cs || ss || csPending) && !(lit(d.path) && !csPending)) n.addClass('dim');
      } else if (d.type === 'group') {
        const g = m.groupById.get(d.gid);
        if (g && (cs || ss || csPending) && !g.files.some((p) => lit(p) && !csPending)) n.addClass('dim');
        if (ui.sel.type === 'group' && ui.sel.id === d.gid) n.addClass('sel');
      } else if (d.type === 'root' && ui.sel.type === 'pr') n.addClass('sel');
    });
    cy.edges().forEach((e) => {
      const d = e.data();
      const sN = cy.getElementById(d.source), tN = cy.getElementById(d.target);
      if (sN.hasClass('dim') || tN.hasClass('dim')) e.addClass('dim');
      if (e.hasClass('rel') && selPath) { if (d.from === selPath || d.to === selPath) e.addClass('hl'); else e.addClass('faded'); }
    });
  });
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
  if (!c.files) ensureCommit(sha); else if (c._new) ensureCommit(sha);
  if (ui.diff && ui.diff.commit) {
    const e = ensureCommit(sha);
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
function openDiff(path, line) {
  const m = model();
  if (!m.byPath.has(path)) return;
  ui.diff = { path, commit: null, rendered: false, line: line || null };
  ui.sel = { type: 'file', path }; ui.diffLimit = 3000; bump();
  if (line) setTimeout(() => flashLine(line), 60);
}
function openCommitDiff(sha, path) {
  const c = allCommits().find((x) => x.sha === sha);
  if (!c) return;
  ensureCommit(sha);
  ui.commit = sha;
  const fl = commitFiles(c) || [];
  ui.diff = { path: path && (!fl.length || fl.includes(path)) ? path : fl[0] || null, commit: sha, rendered: false };
  ui.diffLimit = 3000; bump();
}
function closeDiffDom() { const d = $('diffview'); d.hidden = true; d._k = ''; }
function closeDiff() { ui.diff = null; bump(); }
function flashLine(line) {
  const el = document.querySelector(`#diffview tr[data-new="${line}"]`);
  if (el) { el.scrollIntoView({ block: 'center' }); el.classList.add('flash'); setTimeout(() => el.classList.remove('flash'), 2000); }
}
function dvFiles() {
  const m = model();
  if (ui.diff && ui.diff.commit) {
    const c = allCommits().find((x) => x.sha === ui.diff.commit);
    const fl = commitFiles(c);
    return fl || [];
  }
  return m.order;
}
function stepFile(d) {
  const l = dvFiles(); if (!l.length) return;
  let i = l.indexOf(ui.diff ? ui.diff.path : (ui.sel.type === 'file' ? ui.sel.path : null));
  i = i < 0 ? 0 : Math.min(l.length - 1, Math.max(0, i + d));
  if (ui.diff) { ui.diff.path = l[i]; ui.diff.line = null; ui.diffLimit = 3000; if (!ui.diff.commit) ui.sel = { type: 'file', path: l[i] }; ui.panelTop = true; bump(); const dm = document.querySelector('.dv-main'); if (dm) dm.scrollTop = 0; }
}
async function runReview() {
  ui.review_pending = true; bump();
  try { await postReview(); kick(); }
  catch (e) { ui.review_pending = false; toast('Could not start review: ' + (e.message || e), true); bump(); }
}
function toggleDismiss(k) { if (ui.dismissed.has(k)) ui.dismissed.delete(k); else ui.dismissed.add(k); bump(); }
function findingText(f) {
  const ref = f.line ? `${f.path}:${f.line}` : f.path;
  return `\`${ref}\` — **${f.severity}: ${f.title}**\n\n${f.body}\n`;
}

/* ------------------------------------------------------------------ rendering: header etc. */
function setHtml(el, key, fn) { if (el._k === key) return false; el._k = key; el.innerHTML = fn(); return true; }

function renderHeader() {
  const el = $('header');
  const p = S.pr;
  const prog = S.progress || {};
  const running = ['fetching', 'categorizing', 'relating'].includes(S.stage);
  const key = [S._sig, JSON.stringify(prog), S.stage, JSON.stringify(S.stats), uiv, theme, showTimeline, !!connErr].join('|');
  if (el._k === key) return;
  el._k = key;
  const nCommits = allCommits().length;
  const newN = ((S.watch && S.watch.new_commits) || []).length;
  let meta = '';
  if (p) {
    meta = `<span class="chip">${esc(p.provider)}</span>
      <span class="chip ${p.state === 'OPEN' ? 'ok' : p.state === 'MERGED' ? 'accent' : 'danger'}">${esc(p.state || '')}</span>${p.draft ? '<span class="chip draft">draft</span>' : ''}
      <span>${esc(p.author)}</span><span class="sep">|</span>
      <span class="mono">${esc(p.base)} <span style="opacity:.6">&larr;</span> ${esc(p.head)}</span><span class="sep">|</span>
      <span class="stat"><span class="add">+${fmtN(p.additions || 0)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>
      <span>${(S.files || []).length} files</span><span>${p.commits ?? nCommits} commits</span>
      ${(p.labels || []).map((l) => `<span class="chip accent">${esc(l)}</span>`).join('')}
      ${(p.reviewers || []).length ? `<span title="Reviewers">reviewers: ${esc(p.reviewers.join(', '))}</span>` : ''}
      <a href="${esc(p.url)}" target="_blank" rel="noopener">Open on ${esc(p.provider === 'bitbucket' ? 'Bitbucket' : 'GitHub')} &nearr;</a>`;
  } else if (S.stage !== 'idle') meta = '<span>Fetching pull request…</span>';
  else meta = '<span>Pick a pull request to visualize</span>';
  const pct = prog.total ? Math.round((100 * prog.done) / prog.total) : 0;
  let right = '';
  if (running) right += `<div class="progmsg"><span class="spinner"></span><b title="${esc(prog.message || '')}">${esc(prog.message || S.stage)}</b></div>`;
  else if (S.stats && S.stage === 'ready') right += `<div class="stats" title="AI usage for this PR">${S.stats.ai_calls} AI calls · $${(+S.stats.cost_usd || 0).toFixed(2)} · ${((S.stats.elapsed_ms || 0) / 1000).toFixed(0)}s</div>`;
  if (connErr) right += `<span class="chip danger" title="${esc(connErr)}">server unreachable</span>`;
  right += `<button class="btn ${showTimeline ? 'on' : ''}" data-act="toggleTimeline" title="Commit timeline">Commits${nCommits ? ` <span class="chip ${newN ? 'warn' : ''}" style="height:17px">${nCommits}</span>` : ''}</button>`;
  right += `<button class="btn" data-act="openInbox" title="PR inbox">Inbox</button>`;
  right += `<button class="btn ghost" data-act="theme" title="Theme: ${theme || 'auto'}">${theme === 'light' ? 'Light' : theme === 'dark' ? 'Dark' : 'Auto'}</button>`;
  el.innerHTML = `<div class="brand"><span class="logo">v<span>pr</span></span></div>
    <div class="titleline"><h1>${p ? esc(p.title) : 'Visualize PR'}</h1>${p ? `<span class="num">#${p.number}</span>` : ''}</div>
    <div class="right">${right}</div>
    <div class="meta">${meta}</div>
    <div class="prog ${running && !prog.total ? 'indet' : ''}">${running ? `<i style="width:${pct}%"></i>` : ''}</div>`;
}

function renderBanner() {
  const el = $('banner');
  const w = S.watch, nw = (w && w.new_commits) || [];
  const watchVisible = nw.length && ui.watchDismissed !== w.latest_head_sha;
  const key = [S.stage, S.error, ui.errDismissed, watchVisible, nw.length, w && w.latest_head_sha].join('|');
  if (el._k === key) return;
  el._k = key;
  let h = '';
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
  el.hidden = !(showTimeline && S.pr);
  if (el.hidden) return;
  const key = S._sig + '|' + uiv;
  if (el._k === key) return;
  el._k = key;
  const l = allCommits();
  const sc = el.scrollLeft;
  const compact = l.length > 24;
  const selC = l.find((c) => c.sha === ui.commit);
  const item = (c, i) => compact
    ? `<div class="tl-dot ${c.sha === ui.commit ? 'sel' : ''} ${c._new ? 'new' : ''}" data-act="selCommit" data-sha="${esc(c.sha)}" title="${esc(c.short_sha + ' · ' + c.author + ' · ' + (c.message || '').split('\n')[0])}">${c._new ? '+' : i + 1}</div>`
    : `<div class="tl-item ${c.sha === ui.commit ? 'sel' : ''} ${c._new ? 'new' : ''}" data-act="selCommit" data-sha="${esc(c.sha)}" title="${esc(c.message)}">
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
const riskTag = (r) => `<span class="risk ${r || 'none'}">${esc(r || 'pending')}</span>`;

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
}

function fileRow(m, f) {
  const nf = openFindings(m, f.path).length;
  const d = dirname(f.path);
  return `<div class="row" data-act="selFile" data-path="${esc(f.path)}" title="${esc(f.path)}"><span class="dot ${fRisk(f)}"></span><span class="nm">${esc(basename(f.path))}${d ? ` <small>${esc(d)}</small>` : ''}</span>${nf ? `<span class="badge">${nf}</span>` : ''}<span class="stat"><span class="add">+${f.additions}</span> <span class="del">&minus;${f.deletions}</span></span></div>`;
}

function reviewSection(m) {
  const r = S.review || { status: 'idle' };
  const ready = S.stage === 'ready';
  let body = '';
  const head = `<div class="rh">Opus review<span class="priv" title="Suggestions only. vpr has no write access to the PR.">Private suggestions &mdash; never posted to the PR</span></div>`;
  if (r.status === 'running' || ui.review_pending) body = `<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Opus is reviewing the diff… this can take a minute or two.</span></div>`;
  else if (r.status === 'error') body = `<div class="errbox">${esc(r.error || 'Review failed')}</div><div class="actions"><button class="btn" data-act="runReview">Retry review</button></div>`;
  else if (r.status === 'done' && r.result) {
    const res = r.result;
    const vl = { approve: 'Approve', comment: 'Comment', request_changes: 'Request changes' }[res.verdict] || res.verdict;
    const fl = res.findings || [];
    const bySev = SEV.map((s) => [s, fl.filter((f) => f.severity === s).length]).filter((x) => x[1]);
    const groups = new Map();
    fl.slice().sort((a, b) => SEV.indexOf(a.severity) - SEV.indexOf(b.severity)).forEach((f) => { if (!groups.has(f.path)) groups.set(f.path, []); groups.get(f.path).push(f); });
    body = `<div><span class="verdict ${esc(res.verdict)}">${esc(vl)}</span> ${bySev.map(([s, n]) => `<span class="sev sev-${s}" style="margin-left:6px">${n} ${s}</span>`).join('')}</div>
      <div class="md">${md(res.summary)}</div>
      ${[...groups.entries()].map(([path, fs]) => `<div class="fgroup"><div class="fp" data-act="${m.byPath.has(path) ? 'selFile' : ''}" data-path="${esc(path)}">${esc(path)}</div>${fs.map((f) => findingHtml(f, true)).join('')}</div>`).join('') || '<p class="lead">No findings.</p>'}
      <div class="actions"><button class="btn sm" data-act="runReview">Re-run review</button></div>`;
  } else body = `<p class="lead">An independent Opus pass over the full diff. Results stay in this window: use "Copy as comment" and write your own review.</p><div class="actions" style="margin:0"><button class="btn primary" data-act="runReview" ${ready ? '' : 'disabled'}>Run Opus review</button>${ready ? '' : '<span class="empty">available when analysis is ready</span>'}</div>`;
  return `<div class="review">${head}<div class="rb">${body}</div></div>`;
}
function findingHtml(f, withLink) {
  const dis = ui.dismissed.has(f._k);
  return `<div class="finding sev-${esc(f.severity)} ${dis ? 'dismissed' : ''}">
    <div class="ft"><span class="sev">${esc(f.severity)}</span><b>${esc(f.title)}</b>${f.line ? `<button class="lnk" data-act="openDiffLine" data-path="${esc(f.path)}" data-line="${f.line}">line ${f.line}</button>` : ''}</div>
    <div class="fb md">${md(f.body)}</div>
    <div class="fa"><button class="btn sm" data-act="copyFinding" data-fi="${f._i}">Copy as comment</button><button class="btn sm ghost" data-act="dismiss" data-k="${esc(f._k)}">${dis ? 'Restore' : 'Dismiss'}</button></div></div>`;
}

function prPanel(m) {
  const p = S.pr;
  if (!p) return `<div class="pn"><h2>Loading…</h2><div class="skel"></div><div class="skel" style="width:70%"></div></div>`;
  const nComments = (p.comments || []).length;
  const tl = allCommits().length + nComments;
  let h = `<div class="pn"><h2>${esc(p.title)}</h2><div class="sub"><span>#${p.number}</span><span>by ${esc(p.author)}</span><span>${ago(p.updated_at)}</span></div>
    <div class="tabs"><button class="tab ${ui.tab === 'overview' ? 'on' : ''}" data-act="tab" data-tab="overview">Overview</button><button class="tab ${ui.tab === 'timeline' ? 'on' : ''}" data-act="tab" data-tab="timeline">Timeline<span class="chip">${tl}</span></button></div>`;
  if (ui.tab === 'timeline') return h + timelineTab(m) + '</div>';
  // overview
  const g = S.graph;
  h += `<h3>AI overview<span class="grow"></span></h3>`;
  if (g && g.overview) h += `<div class="md">${md(g.overview)}</div>`;
  else if (S.stage === 'error') h += `<p class="pending">No AI overview available.</p>`;
  else h += `<div class="skel"></div><div class="skel" style="width:85%"></div><div class="skel" style="width:60%"></div><p class="pending">${esc((S.progress && S.progress.message) || 'Analyzing…')}</p>`;
  h += reviewSection(m);
  if (m.groups.length) {
    h += `<h3>${m.provisional ? 'Areas (provisional)' : 'Review order'}<span class="grow"></span></h3><div class="list">` +
      m.groups.map((gr) => `<div class="row" data-act="selGroup" data-id="${esc(gr.id)}"><span class="num">${gr.n}</span><div class="tx"><b>${esc(gr.title)}</b><div>${gr.files.length} files · <span class="add">+${gr.add}</span> <span class="del">&minus;${gr.del}</span></div></div>${gr.risk.high ? `<span class="risk high">${gr.risk.high} high</span>` : ''}</div>`).join('') + '</div>';
  }
  if (p.body && p.body.trim()) h += `<details class="fold" ${!g ? 'open' : ''}><summary>PR description</summary><div class="in md">${md(p.body)}</div></details>`;
  const gen = (p.comments || []);
  if (gen.length) h += `<h3>Comments (${gen.length})<span class="grow"></span></h3>` + gen.map(commentHtml).join('');
  h += `<h3>Details<span class="grow"></span></h3><dl class="kvs"><dt>Branch</dt><dd class="mono">${esc(p.base)} &larr; ${esc(p.head)}</dd><dt>Reviewers</dt><dd>${esc((p.reviewers || []).join(', ') || '—')}</dd><dt>Assignees</dt><dd>${esc((p.assignees || []).join(', ') || '—')}</dd><dt>Created</dt><dd>${dt(p.created_at)}</dd><dt>Updated</dt><dd>${dt(p.updated_at)}</dd></dl>`;
  return h + '</div>';
}
function commentHtml(c) {
  return `<div class="tle" style="padding-bottom:10px;margin-left:-20px;padding-left:0"><div class="th"><b>${esc(c.author)}</b><span>${ago(c.created_at)}</span>${c.path ? `<button class="lnk" data-act="${'selFileLine'}" data-path="${esc(c.path)}" data-line="${c.line || ''}">${esc(c.path)}${c.line ? ':' + c.line : ''}</button>` : ''}</div><div class="tb2 cmt md">${md(c.body)}</div></div>`;
}
function timelineTab(m) {
  const p = S.pr;
  const items = [];
  allCommits().forEach((c) => items.push({ t: Date.parse(c.date) || 0, k: c._new ? 'n' : 'c', c }));
  (p.comments || []).forEach((c) => items.push({ t: Date.parse(c.created_at) || 0, k: 'm', c }));
  items.sort((a, b) => a.t - b.t);
  if (!items.length) return '<p class="empty">Nothing yet.</p>';
  return `<div class="tlist">` + items.map((it) => {
    if (it.k === 'm') {
      const c = it.c;
      return `<div class="tle"><div class="th"><b>${esc(c.author)}</b><span>commented ${ago(c.created_at)}</span>${c.path ? `<button class="lnk" data-act="selFileLine" data-path="${esc(c.path)}" data-line="${c.line || ''}">${esc(c.path)}${c.line ? ':' + c.line : ''}</button>` : ''}</div><div class="tb2 cmt md">${md(c.body)}</div></div>`;
    }
    const c = it.c;
    return `<div class="tle ${it.k}"><div class="th"><b>${esc(c.author)}</b><span>${it.k === 'n' ? 'pushed' : 'committed'} ${ago(c.date)}</span><code>${esc(c.short_sha)}</code>${it.k === 'n' ? '<span class="chip warn">new — not analyzed yet</span>' : ''}</div><div class="tb2 cm" data-act="selCommit" data-sha="${esc(c.sha)}">${esc((c.message || '').split('\n')[0])}</div></div>`;
  }).join('') + '</div>';
}

function groupPanel(m, g) {
  const total = g.files.length || 1;
  const rb = ['high', 'medium', 'low', 'none'].map((r) => (g.risk[r] ? `<i style="width:${(100 * g.risk[r]) / total}%;background:var(--risk-${r})" title="${g.risk[r]} ${r}"></i>` : '')).join('');
  const col = isCollapsed(m, g.id);
  const files = g.files.map((p) => m.byPath.get(p)).filter(Boolean);
  const nf = files.reduce((a, f) => a + openFindings(m, f.path).length, 0);
  return `<div class="pn"><div class="sub"><button class="lnk" data-act="selPr">&larr; PR overview</button></div>
    <h2 style="margin-top:8px"><span class="num" style="display:inline-grid;width:24px;height:24px;border-radius:50%;background:var(--accent-bg);color:var(--accent);font-size:13px;place-items:center;vertical-align:1px;margin-right:6px">${g.n}</span>${esc(g.title)}</h2>
    <div class="sub"><span>${g.files.length} files</span><span class="stat"><span class="add">+${g.add}</span> <span class="del">&minus;${g.del}</span></span>${nf ? `<span class="badge">${nf}</span><span>findings</span>` : ''}${m.provisional ? '<span class="chip">provisional</span>' : ''}</div>
    <div class="riskbar" title="Risk distribution">${rb}</div>
    <div class="sub" style="font-size:11.5px">${['high', 'medium', 'low'].filter((r) => g.risk[r]).map((r) => `<span><span class="dot ${r}"></span> ${g.risk[r]} ${r}</span>`).join('')}${g.risk.none ? `<span>${g.risk.none} unanalyzed</span>` : ''}</div>
    ${g.summary ? `<h3>Summary<span class="grow"></span></h3><div class="md">${md(g.summary)}</div>` : m.provisional ? '<p class="pending" style="margin-top:14px">Waiting for the grouping pass…</p>' : ''}
    <div class="actions">${ui.focus === g.id ? `<button class="btn primary" data-act="exitFocus">Back to full map</button>` : `<button class="btn primary" data-act="diveGroup" data-id="${esc(g.id)}">Dive in <span class="kbd" style="color:#fff;border-color:rgba(255,255,255,.5)">dbl-click</span></button>`}${ui.focus !== g.id ? `<button class="btn" data-act="toggleCollapse" data-id="${esc(g.id)}">${col ? 'Expand in map' : 'Collapse in map'}</button>` : ''}</div>
    <h3>Files<span class="grow"></span></h3><div class="list">${files.map((f) => fileRow(m, f)).join('')}</div></div>`;
}

function filePanel(m, f) {
  const a = f.analysis;
  const g = m.fileGroup.get(f.path);
  const out = m.relOut.get(f.path) || [], inn = m.relIn.get(f.path) || [];
  const fl = m.findings.get(f.path) || [];
  const relRow = (r, dir) => { const other = dir === 'out' ? r.to : r.from; return `<div class="relrow" data-act="selFile" data-path="${esc(other)}"><div class="top">${kchip(r.kind)}<span style="color:var(--text-faint)">${dir === 'out' ? '&rarr;' : '&larr;'}</span><span class="mono" title="${esc(other)}">${esc(other)}</span></div><div class="why">${esc(r.reason || '')}</div></div>`; };
  const cs = ui.commit ? commitFiles(allCommits().find((c) => c.sha === ui.commit)) : null;
  return `<div class="pn"><div class="sub"><button class="lnk" data-act="selPr">&larr; PR</button>${g ? `<span>/</span><button class="lnk" data-act="selGroup" data-id="${esc(g.id)}">${g.n}. ${esc(g.title)}</button>` : ''}</div>
    <div class="path">${f.old_path ? `<span class="old">${esc(f.old_path)}</span>` : ''}${esc(f.path)}</div>
    <div class="sub"><span class="chip ${f.status === 'added' ? 'ok' : f.status === 'deleted' ? 'danger' : f.status === 'renamed' ? 'accent' : ''}">${esc(f.status)}</span><span class="stat"><span class="add">+${f.additions}</span> <span class="del">&minus;${f.deletions}</span></span><span>${esc(fKind(f))}</span>${a && a.category ? `<span class="chip">${esc(a.category)}</span>` : ''}${f.binary ? '<span class="chip">binary</span>' : ''}</div>
    <div class="actions"><button class="btn primary" data-act="viewDiff" data-path="${esc(f.path)}">View diff <span class="kbd" style="color:#fff;border-color:rgba(255,255,255,.5)">Enter</span></button>${cs && cs.includes(f.path) ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(f.path)}">This commit's change</button>` : ''}</div>
    <h3>Summary<span class="grow"></span>${riskTag(a && a.risk)}</h3>
    ${a ? `<div class="md"><p>${esc(a.summary)}</p></div>` : `<div class="skel"></div><div class="skel" style="width:75%"></div><p class="pending">Not analyzed yet.</p>`}
    ${a && a.risk_reason ? `<div class="sub" style="margin-top:6px"><span>Risk: ${esc(a.risk_reason)}</span></div>` : ''}
    ${a && a.key_changes && a.key_changes.length ? `<h3>Key changes<span class="grow"></span></h3><ul class="keys">${a.key_changes.map((k) => `<li>${esc(k)}</li>`).join('')}</ul>` : ''}
    ${out.length || inn.length ? `<h3>Relationships<span class="grow"></span></h3>${out.map((r) => relRow(r, 'out')).join('')}${inn.map((r) => relRow(r, 'in')).join('')}` : ''}
    ${fl.length ? `<h3>Opus findings<span class="grow"></span><span class="priv chip warn" style="font-size:10.5px">private</span></h3>${fl.map((x) => findingHtml(x)).join('')}` : ''}
    </div>`;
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
  return `<div class="pn"><div class="sub"><button class="lnk" data-act="allChanges">&larr; All changes</button></div>
    <h2 style="margin-top:8px">${esc(lines[0])}</h2>
    <div class="sub"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${dt(c.date)}</span><span>commit ${i + 1} of ${l.length}</span>${c._new ? '<span class="chip warn">new — not analyzed yet</span>' : ''}</div>
    ${body ? `<pre style="white-space:pre-wrap;font:13px var(--sans);margin:12px 0 0;color:var(--text-dim)">${esc(body)}</pre>` : ''}
    <div class="actions"><button class="btn primary" data-act="viewCommitDiff">View commit diff</button><button class="btn" data-act="stepCommit" data-d="-1" ${i <= 0 ? 'disabled' : ''}>&lsaquo; Prev <span class="kbd">[</span></button><button class="btn" data-act="stepCommit" data-d="1" ${i >= l.length - 1 ? 'disabled' : ''}>Next &rsaquo; <span class="kbd">]</span></button></div>
    <h3>Files in this commit${fl ? ` (${fl.length})` : ''}<span class="grow"></span></h3>
    ${fl ? `<div class="list">${fl.map((p) => { const f = m.byPath.get(p); return f ? fileRow(m, f) : `<div class="row"><span class="dot"></span><span class="nm">${esc(p)} <small>(not in PR diff)</small></span></div>`; }).join('')}</div>` : cc && cc.error ? `<div class="errbox">${esc(cc.error)}</div>` : '<div class="progmsg"><span class="spinner"></span><span>Loading commit…</span></div>'}
    <p class="lead" style="color:var(--text-faint);font-size:12px;margin-top:14px">The graph highlights files touched by this commit.</p></div>`;
}

/* ------------------------------------------------------------------ rendering: diff view */
function diffRows(f, fnd, limit) {
  let rows = [], count = 0, truncated = 0, placed = new Set();
  const byLine = new Map();
  (fnd || []).forEach((x) => { if (x.line) { if (!byLine.has(x.line)) byLine.set(x.line, []); byLine.get(x.line).push(x); } });
  for (const hk of f.hunks || []) {
    rows.push(`<tr class="hunk"><td colspan="4">${esc(hk.header)}</td></tr>`);
    for (const l of hk.lines) {
      if (count >= limit) { truncated += 1; continue; }
      count++;
      const sg = l.kind === 'add' ? '+' : l.kind === 'del' ? '&minus;' : '';
      rows.push(`<tr class="${l.kind}" ${l.new ? `data-new="${l.new}"` : ''}><td class="ln">${l.old ?? ''}</td><td class="ln">${l.new ?? ''}</td><td class="sg">${sg}</td><td class="tx">${esc(l.text)}</td></tr>`);
      if (l.kind !== 'del' && l.new && byLine.has(l.new) && !placed.has(l.new)) {
        placed.add(l.new);
        rows.push(`<tr class="fnd"><td colspan="4">${byLine.get(l.new).map((x) => findingHtml(x)).join('')}</td></tr>`);
      }
    }
  }
  const orphan = (fnd || []).filter((x) => !x.line || !placed.has(x.line));
  return { html: rows.join(''), truncated, orphan };
}
function renderedMd(f) {
  const parts = []; let prevEnd = null;
  for (const hk of f.hunks || []) {
    if (prevEnd !== null && hk.new_start > prevEnd + 1) parts.push('\n\n*… unchanged lines …*\n\n');
    for (const l of hk.lines) if (l.kind !== 'del') parts.push(l.text);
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
  else if (isCommit && cc.error) body = `<div class="errbox">${esc(cc.error)}</div>`;
  else if (!f) body = '<div class="dv-notice">No file selected.</div>';
  else {
    const fnd = isCommit ? [] : openFindingsAll(m, f.path);
    const dv = f.binary ? null : diffRows(f, fnd, ui.diffLimit);
    const isMd = /\.(md|mdx|markdown)$/i.test(f.path);
    const sumBox = !isCommit && f.analysis ? `<div class="dv-sum"><div class="l">${riskTag(f.analysis.risk)}<b>${esc(f.analysis.category || '')}</b></div>${esc(f.analysis.summary)}${f.analysis.risk_reason ? `<div style="color:var(--text-dim);margin-top:3px;font-size:12.5px">Risk: ${esc(f.analysis.risk_reason)}</div>` : ''}</div>` : '';
    const commitBox = isCommit && c ? `<div class="dv-commit"><div class="sub" style="display:flex;gap:10px;color:var(--text-dim);font-size:12.5px"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${dt(c.date)}</span></div><pre>${esc(c.message)}</pre></div>` : '';
    let main = '';
    if (f.binary) main = '<div class="dv-notice">Binary file — no textual diff available.</div>';
    else if (d.rendered && isMd) main = `${f.status !== 'added' ? '<div class="partial">Partial view: rebuilt from the changed hunks only (unchanged parts of the file are not available).</div>' : ''}<div class="dv-rendered md">${md(renderedMd(f))}</div>`;
    else if (!(f.hunks || []).length) main = '<div class="dv-notice">No textual changes (rename, mode change or empty file).</div>';
    else {
      main = (dv.orphan.length ? `<div style="max-width:1100px;margin-bottom:12px"><h3 style="font-size:11.5px;text-transform:uppercase;letter-spacing:.07em;color:var(--text-faint)">File-level findings</h3>${dv.orphan.map((x) => findingHtml(x)).join('')}</div>` : '') +
        `<table class="diff"><tbody>${dv.html}</tbody></table>` +
        (dv.truncated ? `<div style="margin-top:12px"><button class="btn" data-act="showAllDiff">Show remaining ${dv.truncated} lines</button></div>` : '') +
        (f.truncated ? '<div class="partial" style="margin-top:10px">This diff was truncated by the server.</div>' : '');
    }
    body = sumBox + commitBox + main;
  }
  const nav = (() => {
    if (isCommit) return `<div class="grp">Files in ${esc(c ? c.short_sha : '')}</div>` + paths.map((p) => navRow(m, p, p === d.path)).join('');
    return m.groups.map((gr) => `<div class="grp">${gr.n}. ${esc(gr.title)}</div>` + gr.files.map((p) => navRow(m, p, p === d.path)).join('')).join('');
  })();
  const fp = f || pf;
  const isMdFile = f && /\.(md|mdx|markdown)$/i.test(f.path);
  const inCommit = !isCommit && ui.commit && (commitFiles(cl.find((x) => x.sha === ui.commit)) || []).includes(d.path);
  el.innerHTML = `<div class="dv-head">
    <button class="btn" data-act="closeDiff" title="Esc">&larr; Back to map <span class="kbd">Esc</span></button>
    <div class="ttl"><div class="crumb"><a data-act="closeDiff">PR #${S.pr.number}</a>${isCommit ? ` / commit <code>${esc(c ? c.short_sha : d.commit.slice(0, 7))}</code>${c ? ' — ' + esc((c.message || '').split('\n')[0]) : ''}` : g ? ` / ${g.n}. ${esc(g.title)}` : ''}${paths.length ? ` &middot; file ${idx + 1} of ${paths.length}` : ''}</div>
      <div class="fp">${fp && fp.old_path ? `<span style="color:var(--text-faint)">${esc(fp.old_path)} &rarr; </span>` : ''}${esc(d.path || '')}</div></div>
    ${fp ? `<span class="chip ${fp.status === 'added' ? 'ok' : fp.status === 'deleted' ? 'danger' : fp.status === 'renamed' ? 'accent' : ''}">${esc(fp.status)}</span><span class="stat"><span class="add">+${fp.additions}</span> <span class="del">&minus;${fp.deletions}</span></span>` : ''}
    ${isMdFile ? `<button class="btn ${d.rendered ? 'on' : ''}" data-act="toggleRendered">Rendered</button>` : ''}
    ${isCommit ? `<button class="btn sm" data-act="stepCommit" data-d="-1" ${ci <= 0 ? 'disabled' : ''}>&lsaquo; Commit <span class="kbd">[</span></button><button class="btn sm" data-act="stepCommit" data-d="1" ${ci >= cl.length - 1 ? 'disabled' : ''}>Commit &rsaquo; <span class="kbd">]</span></button><button class="btn" data-act="allChanges">All changes</button>`
      : inCommit ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(d.path)}">This commit's change</button>` : ''}
    <button class="btn sm" data-act="stepFile" data-d="-1" ${idx <= 0 ? 'disabled' : ''}>&larr; Prev</button><button class="btn sm" data-act="stepFile" data-d="1" ${idx < 0 || idx >= paths.length - 1 ? 'disabled' : ''}>Next &rarr;</button>
  </div><div class="dv-body"><nav class="dv-nav">${nav}</nav><div class="dv-main">${body}</div></div>`;
  const dm = el.querySelector('.dv-main'), dn = el.querySelector('.dv-nav');
  const same = st.path === d.path + '|' + (d.commit || '');
  el._path = d.path + '|' + (d.commit || '');
  if (dm) dm.scrollTop = same ? st.main : 0;
  if (dn) { dn.scrollTop = st.nav; const cur = dn.querySelector('.row.cur'); if (cur && !same) cur.scrollIntoView({ block: 'nearest' }); }
  if (d.line && !same) setTimeout(() => flashLine(d.line), 30);
}
function openFindingsAll(m, p) { return m.findings.get(p) || []; }
function navRow(m, p, cur) {
  const f = m.byPath.get(p);
  const n = f ? openFindings(m, p).length : 0;
  return `<div class="row ${cur ? 'cur' : ''}" data-act="navFile" data-path="${esc(p)}" title="${esc(p)}"><span class="dot ${f ? fRisk(f) : ''}"></span><span class="nm">${esc(basename(p))}</span>${n ? `<span class="badge">${n}</span>` : ''}</div>`;
}

/* ------------------------------------------------------------------ inbox / landing */
function prItem(pr, cur) {
  return `<a class="ipr ${cur ? 'cur' : ''}" data-act="openPr" data-url="${esc(pr.url)}" href="${esc(pr.url)}" onclick="return false"><div class="t">${esc(pr.title)}</div>
    <div class="m"><span class="chip">${esc(pr.provider)}</span><span class="mono">${esc(pr.repo)} #${pr.number}</span><span>${esc(pr.author)}</span>${pr.draft ? '<span class="chip draft">draft</span>' : ''}<span>${ago(pr.updated_at)}</span>${pr.additions != null ? `<span class="stat"><span class="add">+${fmtN(pr.additions)}</span> <span class="del">&minus;${fmtN(pr.deletions || 0)}</span></span>` : ''}</div></a>`;
}
function inboxHtml(drawer) {
  const curUrl = S && S.pr ? S.pr.url : null;
  const q = (ui.inboxFilter || '').toLowerCase();
  const flt = (l) => (l || []).filter((p) => !q || (p.title + ' ' + p.repo + ' ' + p.author).toLowerCase().includes(q));
  const sect = (title, l) => `<h3>${title} <span style="opacity:.6">(${(l || []).length})</span></h3>${flt(l).length ? flt(l).map((p) => prItem(p, p.url === curUrl)).join('') : '<div class="empty">Nothing here.</div>'}`;
  return `<div class="inbox"><div class="ih"><h2>${drawer ? 'Pull requests' : 'Choose a pull request'}</h2><button class="btn sm" data-act="refreshInbox">Refresh</button>${drawer ? '<button class="btn sm" data-act="closeInbox">Close <span class="kbd">Esc</span></button>' : ''}</div>
    <form data-form="open"><input type="text" name="url" placeholder="Open URL… https://github.com/owner/repo/pull/123" autocomplete="off" spellcheck="false"><button class="btn primary" type="submit">Open</button></form>
    ${(inbox && inbox.errors || []).map((e) => `<div class="errbox" style="margin-bottom:8px">${esc(e)}</div>`).join('')}
    ${inboxLoading && !inbox ? '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Loading your pull requests…</span></div>' : inbox ? `<input type="text" name="filter" data-filter placeholder="Filter…" value="${esc(ui.inboxFilter || '')}" style="width:100%;margin-bottom:4px;background:var(--bg);border:1px solid var(--border);border-radius:8px;padding:6px 10px">${sect('Needs my review', inbox.review_requested)}${sect('Opened by me', inbox.authored)}` : '<div class="empty">Inbox unavailable.</div>'}</div>`;
}
async function loadInbox() {
  inboxLoading = true; renderInbox();
  try { inbox = await getInbox(); } catch (e) { inbox = { authored: [], review_requested: [], errors: ['Could not load inbox: ' + (e.message || e)] }; }
  inboxLoading = false; renderInbox();
}
function renderInbox() {
  const landing = $('landing'), drawer = $('drawer');
  const showLanding = S && (S.stage === 'idle' || (S.stage === 'error' && !(S.files || []).length));
  landing.hidden = !showLanding;
  if (showLanding && inbox === null && !inboxLoading) loadInbox();
  const act = document.activeElement;
  const keepFocus = act && act.dataset && act.dataset.filter !== undefined ? { sel: act.selectionStart } : null;
  const keepUrl = document.querySelector('[data-form="open"] input');
  const urlVal = keepUrl ? keepUrl.value : '';
  const urlFocus = keepUrl && document.activeElement === keepUrl;
  const html = (d) => inboxHtml(d);
  const key = JSON.stringify([inbox, inboxLoading, ui.inboxFilter, S && S._sig && S.pr && S.pr.url]);
  if (showLanding && landing._k !== key) {
    landing._k = key;
    landing.innerHTML = `<div class="card"><div class="hero"><div class="big">v<span>pr</span></div><p>Review pull requests as a mind map. Summary first, diff on demand.</p></div>${html(false)}</div>`;
  }
  drawer.hidden = $('drawer-scrim').hidden = !ui.drawer;
  if (ui.drawer && drawer._k !== key) { drawer._k = key; drawer.innerHTML = html(true); }
  if (ui.drawer || showLanding) {
    const root = ui.drawer ? drawer : landing;
    const inp = root.querySelector('[data-form="open"] input');
    if (inp && urlVal) inp.value = urlVal;
    if (inp && urlFocus) inp.focus();
    if (keepFocus) { const f = root.querySelector('[data-filter]'); if (f) { f.focus(); f.setSelectionRange(keepFocus.sel, keepFocus.sel); } }
  }
}

/* ------------------------------------------------------------------ toolbar / legend / crumbs */
function buildToolbar() {
  $('toolbar').innerHTML = `<div class="search"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="7" cy="7" r="5"/><path d="M11 11l4 4"/></svg><input id="search" type="search" placeholder="Search files…  ( / )" autocomplete="off" spellcheck="false"><span class="cnt" id="scnt"></span></div>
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
  const key = [S._sig, colorBy, showRel, theme, !!ui.focus, m.groups.length].join('|');
  if (el._k === key) return;
  el._k = key;
  if (!m.groups.length) { el.hidden = true; return; }
  el.hidden = false;
  const kinds = [...new Set(m.files.map(fKind))];
  const relk = REL_KINDS.filter((k) => m.rels.some((r) => r.kind === k));
  el.innerHTML = `<div class="row">${colorBy === 'risk' ? ['low', 'medium', 'high'].map((r) => `<span class="it"><span class="dot ${r}"></span>${r}</span>`).join('') + '<span class="it"><span class="dot"></span>pending</span>' : kinds.map((k) => `<span class="it"><span class="dot" style="background:var(--kind-${k})"></span>${k}</span>`).join('')}<span class="hint">· size = lines changed</span></div>` +
    (showRel && relk.length ? `<div class="row">${relk.map((k) => `<span class="it"><span class="ln" style="color:var(--rel-${k})"></span>${k}</span>`).join('')}</div>` : '') +
    `<div class="row hint">Click: summary · Double-click: dive in · Scroll: zoom</div>`;
}
function renderCrumbs() {
  const el = $('crumbs');
  const m = model();
  const g = ui.focus ? m.groupById.get(ui.focus) : null;
  el.hidden = !g;
  if (!g) { el._k = ''; return; }
  const k = g.id + g.title + g.n;
  if (el._k === k) return; el._k = k;
  el.innerHTML = `<button class="btn sm ghost" data-act="exitFocus">&larr; PR #${S.pr ? S.pr.number : ''}</button><span class="sep">/</span><span class="cur">${g.n}. ${esc(g.title)}</span><button class="btn sm ghost" data-act="exitFocus" title="Esc">Back <span class="kbd">Esc</span></button>`;
}

/* ------------------------------------------------------------------ main refresh */
let rafPending = false;
function refresh() {
  if (!S) return;
  initCy();
  renderHeader();
  renderBanner();
  renderTimelineStrip();
  const hasGraph = (S.files || []).length > 0;
  updateToolbar();
  renderCrumbs();
  const key = S._sig + '|' + uiv + '|' + colorBy + showRel + theme;
  const gEl = $('cy');
  if (gEl._k !== key) {
    gEl._k = key;
    updateGraph();
  }
  renderLegend();
  renderPanel();
  renderDiff();
  renderInbox();
  $('stage').classList.toggle('nograph', !hasGraph);
  $('app').classList.toggle('idle', S.stage === 'idle');
}

/* ------------------------------------------------------------------ events */
document.addEventListener('click', (e) => {
  askPermission();
  const t = e.target.closest('[data-act]');
  if (!t) { if (e.target.id === 'drawer-scrim') { ui.drawer = false; bump(); } return; }
  const a = t.dataset.act, d = t.dataset;
  switch (a) {
    case 'selPr': selectPr(); break;
    case 'selGroup': selectGroup(d.id); break;
    case 'selFile': selectFile(d.path); break;
    case 'selFileLine': if (model().byPath.has(d.path)) { selectFile(d.path); if (d.line) openDiff(d.path, +d.line); } break;
    case 'navFile': if (ui.diff) { ui.diff.path = d.path; ui.diff.line = null; ui.diffLimit = 3000; if (!ui.diff.commit) ui.sel = { type: 'file', path: d.path }; ui.panelTop = true; bump(); } break;
    case 'viewDiff': openDiff(d.path); break;
    case 'openDiffLine': openDiff(d.path, +d.line); break;
    case 'diveGroup': diveGroup(d.id); break;
    case 'exitFocus': exitFocus(); break;
    case 'closeDiff': closeDiff(); break;
    case 'stepFile': stepFile(+d.d); break;
    case 'toggleRendered': ui.diff.rendered = !ui.diff.rendered; bump(); break;
    case 'showAllDiff': ui.diffLimit = Infinity; bump(); break;
    case 'runReview': runReview(); break;
    case 'copyFinding': { const f = (S.review.result.findings || [])[+d.fi]; if (f) copyText(findingText(f)); break; }
    case 'dismiss': toggleDismiss(d.k); break;
    case 'tab': ui.tab = d.tab; bump(); break;
    case 'toggleCollapse': { const m = model(); ui.override.set(d.id, !isCollapsed(m, d.id)); bump(); break; }
    case 'collapseAll': ui.collapseDefault = true; ui.override.clear(); bump(); break;
    case 'expandAll': ui.collapseDefault = false; ui.override.clear(); bump(); setTimeout(() => fit(true), 80); break;
    case 'fit': fit(true); userMoved = false; break;
    case 'toggleRel': showRel = !showRel; bump(); break;
    case 'colorRisk': colorBy = 'risk'; bump(); break;
    case 'colorKind': colorBy = 'kind'; bump(); break;
    case 'toggleTimeline': showTimeline = !showTimeline; try { localStorage.setItem('vpr-timeline', showTimeline ? '1' : '0'); } catch (er) { /* ignore */ } bump(); setTimeout(() => cy && cy.resize(), 30); break;
    case 'selCommit': selectCommit(d.sha); break;
    case 'stepCommit': stepCommit(+d.d); break;
    case 'allChanges': allChanges(); break;
    case 'viewCommitDiff': openCommitDiff(d.sha || ui.commit, d.path || (ui.sel.type === 'file' ? ui.sel.path : null)); break;
    case 'showNew': { showTimeline = true; const nw = (S.watch && S.watch.new_commits) || []; if (nw.length) selectCommit(nw[0].sha); break; }
    case 'dismissErr': ui.errDismissed = S.error; bump(); break;
    case 'dismissWatch': ui.watchDismissed = S.watch && S.watch.latest_head_sha; bump(); break;
    case 'reanalyze': if (S.pr) openPr(S.pr.url); break;
    case 'openInbox': ui.drawer = true; bump(); if (!inbox) loadInbox(); break;
    case 'closeInbox': ui.drawer = false; bump(); break;
    case 'refreshInbox': inbox = null; loadInbox(); break;
    case 'openPr': openPr(d.url); break;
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
document.addEventListener('keydown', (e) => {
  askPermission();
  const tag = (e.target.tagName || '').toLowerCase();
  const typing = tag === 'input' || tag === 'textarea';
  if (e.key === 'Escape') {
    if (typing && e.target.id !== 'search') { e.target.blur(); }
    if (ui.drawer) { ui.drawer = false; bump(); }
    else if (ui.diff) closeDiff();
    else if (ui.search) { const s = $('search'); s.value = ''; ui.search = ''; applyHighlight(); updateToolbar(); }
    else if (ui.focus) exitFocus();
    else if (ui.commit) allChanges();
    else if (ui.sel.type !== 'pr') selectPr();
    return;
  }
  if (typing || e.metaKey || e.ctrlKey || e.altKey) return;
  if (!S) return;
  if (e.key === '/') { e.preventDefault(); $('search').focus(); return; }
  if (e.key === '[') { stepCommit(-1); return; }
  if (e.key === ']') { stepCommit(1); return; }
  if (ui.diff) {
    if (e.key === 'j' || e.key === 'ArrowRight') { e.preventDefault(); stepFile(1); }
    else if (e.key === 'k' || e.key === 'ArrowLeft') { e.preventDefault(); stepFile(-1); }
    return;
  }
  const m = model();
  if (e.key === 'f') fit(true);
  else if (e.key === 'r') { showRel = !showRel; bump(); }
  else if (e.key === 'j' || e.key === 'k') {
    const l = ui.focus ? m.groupById.get(ui.focus).files : m.order;
    if (!l.length) return;
    let i = ui.sel.type === 'file' ? l.indexOf(ui.sel.path) : -1;
    i = e.key === 'j' ? Math.min(l.length - 1, i + 1) : Math.max(0, i < 0 ? 0 : i - 1);
    selectFile(l[i]);
  } else if (e.key === 'Enter' && ui.sel.type === 'file') openDiff(ui.sel.path);
  else if (e.key === 'Enter' && ui.sel.type === 'group') diveGroup(ui.sel.id);
});

function applyTheme() {
  if (theme) document.documentElement.setAttribute('data-theme', theme); else document.documentElement.removeAttribute('data-theme');
  if (cy) { cy.style(buildStyle()); }
  uiv++;
  if (S) refresh();
}
matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => { if (!theme) applyTheme(); });

/* ------------------------------------------------------------------ boot */
buildToolbar();
applyTheme();
if (MOCK === 'watch') { showTimeline = true; }
if (qs.get('timeline') === '1') showTimeline = true;
poll().then(() => {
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
window.__vpr = { get state() { return S; }, ui, selectFile, openDiff, get cy() { return cy; } };
})();
