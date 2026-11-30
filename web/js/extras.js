/* round 5 additions: CI / stack / issue-check chips and popovers, PR stats, open-in-editor, cache labels, review coverage.
   Everything here only renders when the backend sent the field; nothing is drawn for null / empty data. */
import { kick, postCacheClear, postIssueCheck, postOpenEditor } from './api.js';
import { announce, mdi, toast } from './dom.js';
import { S, bump, disp, easyOn, model, ui } from './state.js';
import { ago, chipHtml, costRange, dt, esc, fmtDur, fmtN, ic, num, plural, safeUrl } from './util.js';

/* ------------------------------------------------------------------ session options */
export const opts = { repoRules: false }; // "Include repo rules" checkbox: kept for the page session, sent only when checked

/* ------------------------------------------------------------------ CI */
const CIW = { passing: 'passing', failing: 'failing', running: 'running', none: 'none', skipped: 'skipped' };
const ciIcon = (s) => (s === 'running' ? '<span class="spinner xs"></span>' : ic(s === 'passing' ? 'check-circle' : s === 'failing' ? 'x-circle' : 'minus-circle'));
export function ciCountsText(ci) {
  const c = ci.counts || {};
  const p = [['passing', c.passing], ['failing', c.failing], ['running', c.running], ['skipped', c.skipped]].filter(([, n]) => num(n) > 0).map(([k, n]) => `${n} ${k}`);
  return p.length ? `${p.join(', ')} (${num(c.total)} total)` : 'no checks';
}
export function ciChip() {
  const ci = S && S.ci;
  if (!ci || !CIW[ci.state]) return '';
  const st = ci.state, c = ci.counts || {};
  const word = st === 'none' ? 'CI none' : `CI ${CIW[st]}${st === 'failing' && num(c.failing) > 1 ? ' · ' + num(c.failing) : ''}`;
  const open = ui.pop === 'ci';
  return chipHtml(`${ciIcon(st)}<span>${esc(word)}</span>`, {
    variant: st === 'running' ? 'accent' : st === 'none' ? 'neutral' : 'status', tone: st === 'passing' ? 'ok' : st === 'failing' ? 'danger' : '',
    act: 'ciPop', d: st === 'failing' ? 5 : 3, keep: st === 'failing' ? 1 : 0, on: open, cls: 'cichip',
    title: `Checks: ${ciCountsText(ci)}. Click for the list.`, attrs: `aria-pressed="${open}" aria-label="${esc('CI ' + (st === 'none' ? 'has no checks' : CIW[st]) + ', ' + ciCountsText(ci))}"`,
  });
}
export function ciPopHtml() {
  const ci = S.ci;
  if (!ci) return '<div class="ph"><b>CI checks</b></div><div class="empty">No CI information.</div>';
  const rows = (ci.checks || []).map((k) => {
    const nm = esc(k.name || '(unnamed)'), u = k.url ? safeUrl(k.url) : '#';
    return `<div class="ci-row ${esc(k.state)}">${ciIcon(k.state)}${u !== '#' ? `<a class="ci-nm" href="${esc(u)}" target="_blank" rel="noopener noreferrer" title="Open this check in a new tab">${nm}${ic('external')}</a>` : `<span class="ci-nm">${nm}</span>`}<span class="ci-st">${esc(CIW[k.state] || k.state)}</span></div>`;
  }).join('');
  return `<div class="ph"><b>CI checks</b>${chipHtml(`${ciIcon(ci.state)}<span>${esc(CIW[ci.state] || ci.state)}</span>`, { variant: ci.state === 'running' ? 'accent' : ci.state === 'none' ? 'neutral' : 'status', tone: ci.state === 'passing' ? 'ok' : ci.state === 'failing' ? 'danger' : '' })}<span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>
    <div class="chint">${esc(ciCountsText(ci))}${ci.checked_at ? ' · checked ' + esc(ago(ci.checked_at)) : ''}</div>
    ${rows ? `<div class="ci-list">${rows}</div>` : '<div class="empty">No individual checks reported.</div>'}`;
}
// the state of CI changing while the page is open is announced (polite live region); the first state of a PR is not
let lastCi = null;
export function announceCi(st) {
  const url = st.pr ? st.pr.url : null, s = st.ci ? st.ci.state : null;
  if (lastCi && url && lastCi.url === url && s && lastCi.s !== s) {
    const c = (st.ci && st.ci.counts) || {};
    announce(`CI ${s === 'none' ? 'has no checks' : s}${s === 'failing' && num(c.failing) ? ': ' + plural(num(c.failing), 'check') + ' failing' : ''}`);
  }
  lastCi = { url, s };
}

/* ------------------------------------------------------------------ stacked PRs */
const stOk = (s) => (s === 'MERGED' ? 'merged' : s === 'CLOSED' ? 'danger' : 'ok');
export function stackInfo() {
  const s = S && S.stack;
  if (!s) return null;
  const parent = s.parent || null, kids = Array.isArray(s.children) ? s.children : [];
  return parent || kids.length ? { parent, kids } : null;
}
export function stackChip() {
  const k = stackInfo();
  if (!k) return '';
  const parts = [];
  if (k.parent) parts.push(`${ic('arrow-up')}#${esc(k.parent.number)}`);
  if (k.kids.length) parts.push(`${k.kids.length}${ic('arrow-down')}`);
  const tip = [k.parent ? `Based on #${k.parent.number} (${String(k.parent.state || '').toLowerCase()})` : '', k.kids.length ? `${plural(k.kids.length, 'open PR')} build${k.kids.length === 1 ? 's' : ''} on this one` : ''].filter(Boolean).join('; ');
  const open = ui.pop === 'stack';
  return chipHtml(`${ic('layers')}<span>${parts.join(' · ')}</span>`, { act: 'stackPop', d: 2, on: open, cls: 'stackchip', title: `Stacked PR: ${tip}. Click for the list.`, attrs: `aria-pressed="${open}" aria-label="${esc('Stacked PR: ' + tip)}"` });
}
export function stackPopHtml() {
  const k = stackInfo();
  const row = (p) => `<div class="st-row">${chipHtml(esc(String(p.state || '').toLowerCase()), { variant: 'status', tone: stOk(p.state) })}<span class="st-n">#${esc(p.number)}</span><span class="st-t" title="${esc(p.title)}">${esc(p.title)}</span><button class="btn sm" data-act="openPr" data-url="${esc(p.url)}" title="Open this PR in vpr">Open in vpr</button><a class="btn sm ghost icon" href="${esc(safeUrl(p.url))}" target="_blank" rel="noopener noreferrer" title="Open on the host" aria-label="Open #${esc(p.number)} on the host">${ic('external')}</a></div>`;
  return `<div class="ph"><b>Stacked PRs</b><span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>` +
    (k ? (k.parent ? `<h4>Based on</h4>${row(k.parent)}` : '') + (k.kids.length ? `<h4>Built on top of this (${k.kids.length})</h4>${k.kids.map(row).join('')}` : '') : '<div class="empty">Not part of a stack.</div>') +
    `<div class="chint pn-store">"Open in vpr" analyses that PR with AI, unless you already opened it in this session.</div>`;
}

/* ------------------------------------------------------------------ open in editor */
export const editorReady = () => !!(S && S.local && S.local.matches && S.editor && S.editor.available);
export const editorName = () => (S && S.editor && S.editor.name) || 'editor';
// a button that only exists when the checkout matches and an editor was found (no disabled clutter). line: number | null
export function editBtn(path, line, o) {
  o = o || {};
  if (!editorReady() || !path) return '';
  const f = model().byPath.get(path);
  if (!f || f.status === 'deleted') return '';
  const where = path.split('/').pop() + (line ? ':' + line : '');
  const act = o.here ? 'openEditorAt' : 'openEditor';
  return `<button class="btn ${o.sm === false ? '' : 'sm '}${o.primary ? '' : 'ghost'} edbtn" data-act="${act}" data-path="${esc(path)}"${line ? ` data-line="${esc(line)}"` : ''} title="Open ${esc(where)} in ${esc(editorName())}${o.kbd ? ' (o)' : ''}">${ic('code')}<span class="lbl">${o.short ? 'Editor' : 'Open in ' + esc(editorName())}</span>${o.kbd ? ' <span class="kbd">o</span>' : ''}</button>`;
}
const warned = new Set();
export async function openEditor(path, line) {
  if (!editorReady()) { toast('Open in editor is not set up here: press ? for how'); return; }
  try {
    const r = (await postOpenEditor(path, line)) || {};
    toast(`Opened ${path.split('/').pop()}${line ? ':' + line : ''} in ${r.editor || editorName()}`);
    const k = (S.pr && S.pr.url) || '';
    if (r.warning && !warned.has(k)) { warned.add(k); toast(String(r.warning).slice(0, 220)); }
  } catch (e) { toast('Could not open in the editor: ' + String(e.message || e), true); }
}

/* ------------------------------------------------------------------ linked issues + issue check */
export function issueCounts(c) {
  const n = { met: 0, partial: 0, missing: 0, unclear: 0 };
  ((c && c.items) || []).forEach((i) => { if (i.status in n) n[i.status]++; });
  return n;
}
export function issueChip() {
  const c = S && S.issue_check;
  if (!c || c.status !== 'done') return '';
  const n = issueCounts(c), bad = n.missing + n.partial, non = bad + n.unclear;
  if (!non) return '';
  const lbl = [n.missing ? `${n.missing} missing` : '', n.partial ? `${n.partial} partial` : '', n.unclear ? `${n.unclear} unclear` : ''].filter(Boolean).join(' · ');
  return chipHtml(`Issue · ${esc(lbl)}`, { variant: bad ? 'status' : 'neutral', tone: bad ? 'warn' : '', act: 'issueCheck', keep: 1, d: 4, title: `Linked-issue check: ${lbl}. Click for details.` });
}
// round 9: text written in the other mode than the one that is on now gets a small label (re-run to change it)
export const modeTag = (mode, what) => (mode && mode !== (easyOn() ? 'easy' : 'normal') ? `<span class="cachetag modetag" title="${esc(what)} Written in ${mode === 'easy' ? 'easy-read' : 'normal'} mode. Re-run it to get the ${mode === 'easy' ? 'normal' : 'easy-read'} text.">${mode === 'easy' ? 'easy-read text' : 'normal-mode text'}</span>` : '');
export const cachedTag = (c, what) => (c && c.saved_at ? `<span class="cachetag" title="${esc(what)} Loaded from vpr's temp-folder cache, saved ${esc(dt(c.saved_at))}. Re-run to refresh.">cached · ${esc(ago(c.saved_at))}</span>` : '');
export function issueSectionHtml(m) {
  const li = Array.isArray(S.linked_issues) ? S.linked_issues : [];
  if (!li.length) return '';
  const c = S.issue_check, busy = ui.icBusy || (c && c.status === 'running'), ready = S.stage === 'ready';
  const here = String((S.pr && S.pr.url) || '').toLowerCase();
  const rows = li.map((i) => `<div class="liss">${chipHtml(esc(String(i.state || '').toLowerCase()), { variant: 'status', tone: i.state === 'CLOSED' ? 'merged' : 'ok' })}<a class="lnk" href="${esc(safeUrl(i.url))}" target="_blank" rel="noopener noreferrer" title="Open the issue in a new tab">${i.repo && !here.includes('/' + String(i.repo).toLowerCase() + '/') ? esc(i.repo) : ''}#${esc(i.number)} ${esc(i.title)}${ic('external')}</a></div>`).join('');
  const done = c && c.status === 'done';
  const plur = li.length > 1 ? 'issues' : 'issue';
  const btn = `<div class="actions"><button class="btn sm" data-act="issueCheckRun" ${busy || !ready ? 'disabled' : ''}>${busy ? '<span class="spinner xs"></span> Checking…' : c && c.status === 'error' ? 'Retry' : done ? 'Re-run check' : `Check against ${plur}`}</button><span class="chint">${busy ? 'One AI call, usually a few seconds.' : 'One AI call, about $0.02. Only runs when you click.'}</span></div>`;
  let res = '';
  if (c && c.status === 'error') res = `<div class="errbox sm">${esc(c.error || 'The check failed')}</div>`;
  else if (done) {
    const st = { missing: ['danger', 'missing'], partial: ['warn', 'partial'], unclear: ['', 'unclear'], met: ['ok', 'met'] };
    const pl = (paths) => (paths || []).map((x) => (m.byPath.has(x) ? `<button class="rchip" data-act="selFile" data-path="${esc(x)}" title="${esc(x)}">${esc(disp(x))}</button>` : '')).join('');
    const item = (i) => { const [cls, lbl] = st[i.status] || ['', i.status]; return `<div class="claim"><span class="chip ${cls}">${esc(lbl)}</span><div class="ct">${mdi(i.requirement)}${i.note ? `<div class="inote">${mdi(i.note)}</div>` : ''}${(i.evidence || []).some((x) => m.byPath.has(x)) ? `<div class="ev">${pl(i.evidence)}</div>` : ''}</div></div>`; };
    const items = c.items || [];
    const bad = ['missing', 'partial', 'unclear'].flatMap((s) => items.filter((i) => i.status === s));
    const ok = items.filter((i) => i.status === 'met');
    const n = issueCounts(c);
    const sum = bad.length ? [n.missing ? `${n.missing} missing` : '', n.partial ? `${n.partial} partial` : '', n.unclear ? `${n.unclear} unclear` : ''].filter(Boolean).join(' · ') : 'all met';
    const meta = [c.model, c.cost_usd != null ? '$' + num(c.cost_usd).toFixed(3).replace(/0$/, '') : '', c.duration_ms != null ? fmtDur(c.duration_ms) : ''].filter(Boolean).join(' · ');
    res = `<details class="fold" data-fold="issue" ${ui.folds.has('issue') ? 'open' : ''}><summary>Issue check <span class="chip ${bad.length ? (n.missing || n.partial ? 'warn' : '') : 'ok'}" style="margin-left:6px">${esc(sum)}</span></summary><div class="in dcheck">
      ${c.summary ? `<p class="isum">${mdi(c.summary)}</p>` : ''}${bad.map(item).join('')}
      ${ok.length ? `<details class="fold impl" data-fold="issue-met" ${ui.folds.has('issue-met') ? 'open' : ''}><summary>${ok.length} met</summary><div class="in">${ok.map(item).join('')}</div></details>` : ''}
      <div class="chint">${esc(meta)} ${cachedTag(c.cache, 'Issue check.')} ${modeTag(c.mode, 'Issue check.')}</div></div></details>`;
  }
  return `<h3>Linked ${li.length > 1 ? 'issues' : 'issue'}<span class="grow"></span></h3><div class="issues">${rows}${btn}${res}</div>`;
}
export async function runIssueCheck() {
  if (ui.icBusy) return;
  const c = S.issue_check, fresh = !!(c && c.status === 'done');
  ui.icBusy = true; bump();
  try { await postIssueCheck(fresh); kick(); }
  catch (e) { toast('Could not start the issue check: ' + String(e.message || e), true); }
  ui.icBusy = false; bump();
}

/* ------------------------------------------------------------------ cache */
export const cacheOn = () => !!(S && S.cache && S.cache.enabled);
export function cacheRowHtml() {
  if (!cacheOn()) return '';
  return ui.clearArm
    ? `<span>This deletes the cached analysis, reviews and issue check of this PR from vpr's temp folder. Nothing on the PR changes.</span><button class="btn sm" data-act="cacheGo">Clear</button><button class="btn sm ghost" data-act="cacheNo">Cancel</button>`
    : `<button class="btn sm ghost lnkbtn" data-act="cacheArm" title="Deletes this PR's cached AI results from vpr's temp folder (Re-analyze and Re-run also refresh them)">Clear cached results</button><span class="chint">Re-analyze and Re-run refresh them too.</span>`;
}
export async function clearCache() {
  ui.clearArm = false;
  try { const r = (await postCacheClear()) || {}; kick(); toast(`Cleared ${plural(num(r.removed), 'cached result')}`); }
  catch (e) { toast('Could not clear the cache: ' + String(e.message || e), true); }
  bump();
}

/* ------------------------------------------------------------------ review coverage / truncations */
const TRK = { diff_cut: 'diff cut', diff_compacted: 'changed lines only', diff_chunked: 'summarised in parts', context_windowed: 'context windowed', context_missing: 'head file missing', omitted: 'not covered' };
export const truncLine = (t) => `<li><code>${esc(t.path)}</code> <b>${esc(TRK[t.kind] || t.kind)}</b>${t.reason ? ' · ' + esc(t.reason) : ''}</li>`;
export function truncNote(list, lead) {
  list = (list || []).filter((t) => t && t.path);
  if (!list.length) return '';
  const files = new Set(list.map((t) => t.path)).size;
  const head = list.slice(0, 3), rest = list.slice(3);
  return `<details class="fold truncnote"><summary>${esc(lead)} ${plural(files, 'file')}</summary><ul>${[...head, ...rest].map(truncLine).join('')}</ul></details>`;
}
export function coverageText(cv) {
  if (!cv || !(num(cv.passes) > 0)) return '';
  const p = num(cv.passes), tot = num(cv.files_total), fc = num(cv.files_full_context);
  const how = p === 1 ? '1 pass' : `${p} passes${cv.split_by === 'group' ? ' by group' : ''}`;
  const ctx = !tot ? '' : fc >= tot ? 'full files' : `${fc} of ${tot} files in full`;
  return ctx ? `${how} · ${ctx}` : how;
}
export function coverageHtml(a, r) {
  const cv = r && r.coverage;
  if (!cv || !(r.status === 'done' && r.result)) return '';
  const tr = (cv.truncations || []).filter((t) => !t.agent || t.agent === a);
  return `<div class="agcov"><span class="chint" title="How this review was run: model calls and how much of each file the agent saw">${esc(coverageText(cv))}</span>${truncNote(tr, 'Shortened for')}</div>`;
}

/* ------------------------------------------------------------------ stats */
const SK = [['code', 'code'], ['tests', 'tests'], ['docs', 'docs'], ['config', 'config'], ['generated', 'generated'], ['other', 'other']];
const SKC = { code: 'code', tests: 'test', docs: 'docs', config: 'config', generated: 'generated', other: 'other' };
export const ageText = (h) => (h == null ? '' : h < 1 ? 'under an hour' : h < 48 ? `${Math.round(h)} h` : `${Math.round(h / 24)} d`);
export function statsBodyHtml(m, estText) {
  const st = S.stats || {};
  let h = '';
  const lines = st.lines;
  if (lines) {
    const seg = SK.map(([k, lbl]) => { const x = lines[k] || {}; return { k, lbl, a: num(x.added), d: num(x.removed), n: num(x.added) + num(x.removed) }; }).filter((x) => x.n > 0);
    const tot = seg.reduce((a, x) => a + x.n, 0);
    if (tot) {
      h += `<div class="sbar" role="img" aria-label="${esc('Changed lines: ' + seg.map((x) => `${x.lbl} ${x.n}`).join(', '))}">${seg.map((x) => `<i style="flex:${x.n} 1 0;background:var(--kind-${SKC[x.k]})" title="${esc(`${x.lbl}: +${x.a} −${x.d}`)}"></i>`).join('')}</div>
        <div class="slg">${seg.map((x) => `<span title="${esc(`+${x.a} −${x.d}`)}"><i style="background:var(--kind-${SKC[x.k]})"></i>${esc(x.lbl)} <b>${fmtN(x.n)}</b></span>`).join('')}</div>`;
    }
  }
  const kv = [];
  if (st.test_to_code_ratio != null) kv.push(['Tests / code', `${(+st.test_to_code_ratio).toFixed(2)} changed test lines per code line`]);
  if (num(st.noise_lines) > 0) kv.push(['Noise', `${fmtN(st.noise_lines)} changed lines are moved, renamed or whitespace`]);
  if ((st.largest_files || []).length) kv.push(['Largest files', `<div class="sfiles">${st.largest_files.map((f) => (m.byPath.has(f.path) ? `<button class="rchip" data-act="selFile" data-path="${esc(f.path)}" title="${esc(f.path)}">${esc(disp(f.path))} <b>${fmtN(f.changed)}</b></button>` : '')).join('')}</div>`]);
  const fr = st.files_by_risk;
  if (fr) { const t = ['high', 'medium', 'low', 'unknown'].filter((k) => num(fr[k]) > 0).map((k) => `<span class="srisk"><span class="dot ${k === 'unknown' ? '' : k}"></span>${num(fr[k])} ${k === 'unknown' ? 'unanalyzed' : k}</span>`).join(''); if (t) kv.push(['Files by risk', `<div class="srow">${t}</div>`]); }
  if (st.commits != null) kv.push(['Commits', `${plural(num(st.commits), 'commit')}${st.authors != null ? ` by ${plural(num(st.authors), 'author')}` : ''}`]);
  const cm = st.comments;
  if (cm) kv.push(['Comments', `${plural(num(cm.total), 'comment')} in ${plural(num(cm.threads), 'thread')}${cm.resolved_known ? `, ${num(cm.resolved)} resolved, ${num(cm.unresolved)} unresolved` : ''}`]);
  if (st.age_hours != null) kv.push(['Opened', `${ageText(st.age_hours)} ago`]);
  const ai = [plural(num(st.ai_calls), 'AI call'), `$${num(st.cost_usd).toFixed(2)}`, st.ai_ms != null ? `${(num(st.ai_ms) / 1000).toFixed(0)}s model time` : '', `${(num(st.elapsed_ms) / 1000).toFixed(0)}s elapsed`].filter(Boolean).join(' · ');
  const ca = S.cache && S.cache.analysis;
  kv.push(['AI so far', `${esc(ai)}${ca ? ' ' + cachedTag(ca, 'The analysis.') : ''}<div class="chint">The analysis only; reviews and questions show their own cost. <button class="lnk" data-act="pipePop">Pipeline breakdown <span class="kbd">p</span></button></div>`]);
  const est = (S.review_agents || []).map((a) => [a, estText(a.id)]).filter(([, t]) => t);
  if (est.length) kv.push(['Review estimate', est.map(([a, t]) => `<div>${esc(a.label || a.id)}: ${esc(t)}</div>`).join('')]);
  h += `<dl class="kvs sdl">${kv.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${v}</dd>`).join('')}</dl>`;
  return h;
}
