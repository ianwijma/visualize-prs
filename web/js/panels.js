/* Side panel rendering (PR / group / file / commit). */
import { $, md, mdi } from './dom.js';
import { allChanges, diveGroup, startReview, stepCommit } from './nav.js';
import { cacheRowHtml, editBtn, issueSectionHtml, truncNote } from './extras.js';
import { focusFEdit } from './notes.js';
import { findingHtml, reviewSection } from './review.js';
import { S, agStatus, allCommits, easyOn, openCards, commitCache, commitFiles, disp, estMin, fKind, fRisk, isCollapsed, linkCtx, model, openFindings, reviewedOf, ui, uiv, unresolved } from './state.js';
import { hasMyProgress, progressStale, resetRowHtml } from './persist.js';
import { RB, aiText, ago, dirname, dt, esc, fmtMin, ic, isBot, needsClamp, num, pathWbr, plural, statUnknown, worstSev } from './util.js';

/* ------------------------------------------------------------------ rendering: panel */
// long AI text is clamped to a few lines with a More / Less toggle (remembered for the session)
export function clamp(key, html, text) {
  if (!needsClamp(text)) return html;
  const open = ui.clampOpen.has(key);
  return `<div class="clampbox"><div class="clamp${open ? ' open' : ''}">${html}</div><button class="btn sm ghost lnkbtn" data-act="clampToggle" data-k="${esc(key)}" aria-expanded="${open}">${open ? 'Less' : 'More'}</button></div>`;
}
export const kchip = (k) => `<span class="kchip" style="--c:var(--rel-${esc(k)}, var(--rel-related))">${esc(k)}</span>`;
export const riskTag = (r) => `<span class="risk ${esc(r || 'none')}">${esc(r || (S && S.stage === 'ready' ? 'n/a' : 'pending'))}</span>`;

export function renderPanel() {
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
export function commitStat(sha, p) {
  const cc = sha && commitCache.get(sha);
  const x = cc && cc.data && (cc.data.files || []).find((y) => y.path === p);
  return x ? { additions: x.additions, deletions: x.deletions } : null;
}
export const fileMark = (p) => (ui.reviewed.has(p) ? `<span class="vchk" title="Reviewed">${ic('check')}</span> ` : ui.seen.has(p) ? `<span class="seen" title="Opened, not marked reviewed">${ic('circle-dot')}</span> ` : '');
export const sevBadge = (fl, cls) => { const ws = worstSev(fl); return fl.length ? `<span class="badge sv sev-${ws}${cls ? ' ' + cls : ''}" title="${fl.length} AI finding${fl.length > 1 ? 's' : ''} (worst: ${ws})">${fl.length}</span>` : ''; };
export const statHtml = (s, cls) => (s && statUnknown(s) ? `<span class="stat${cls ? ' ' + cls : ''}" title="Line counts unknown: the host left this file out of its diff">\u00b1?</span>` : s ? `<span class="stat${cls ? ' ' + cls : ''}"><span class="add">+${num(s.additions)}</span> <span class="del">&minus;${num(s.deletions)}</span></span>` : '');
export function fileRow(m, f, sha) {
  const d = dirname(f.path);
  return `<div class="row" ${RB} data-act="selFile" data-path="${esc(f.path)}" title="${esc(f.path)}"><span class="dot ${esc(fRisk(f))}"></span><span class="nm">${fileMark(f.path)}${esc(disp(f.path))}${d ? ` <small>${esc(d)}</small>` : ''}</span>${sevBadge(openFindings(m, f.path))}${statHtml(sha ? commitStat(sha, f.path) : f)}</div>`;
}


// right-sidebar tabs: Overview, Timeline, AI review (roving tabindex, arrow keys handled in events.js)
export const SIDE_TABS = ['overview', 'timeline', 'review'];
export function reviewBadge() {
  const run = (S.review_agents || []).some((a) => agStatus(a.id) === 'running');
  const n = openCards().length;
  return { run, n };
}
export function sideTabs(tl) {
  const { run, n } = reviewBadge();
  const t = (id, label, extra) => `<button class="tab ${ui.tab === id ? 'on' : ''}" role="tab" id="tab-${id}" aria-selected="${ui.tab === id}" aria-controls="tp-${id}" tabindex="${ui.tab === id ? 0 : -1}" data-act="tab" data-tab="${id}">${label}${extra || ''}</button>`;
  const rv = (run ? '<span class="spinner xs" role="img" aria-label="review running"></span>' : '') + (n ? `<span class="chip" title="${plural(n, 'open finding')}" aria-label="${plural(n, 'open finding')}">${n}</span>` : '');
  return `<div class="tabs" role="tablist" aria-label="Pull request details">${t('overview', 'Overview')}${t('timeline', 'Timeline', `<span class="chip">${tl}</span>`)}${t('review', 'AI review', rv)}</div>`;
}
const tabPanel = (id, html) => `<div class="tabpanel" role="tabpanel" id="tp-${id}" aria-labelledby="tab-${id}">${html}</div>`;
// round 9: the loaded analysis was written in the other text mode than the one that is on now (never regenerated by itself: it costs money)
export function modeNoticeHtml() {
  const have = S.analysis_mode, want = easyOn() ? 'easy' : 'normal';
  if (S.stage !== 'ready' || !have || have === want || !(S.files || []).length) return '';
  const steps = ((S.pipeline && S.pipeline.steps) || []).filter((s) => ['patterns', 'summaries', 'group', 'description'].includes(s.id));
  const cost = steps.reduce((a, s) => a + num(s.cost_usd), 0) || (S.stats ? num(S.stats.cost_usd) : 0);
  const name = (t) => (t === 'easy' ? 'easy-read' : 'normal');
  return `<div class="modenote" role="note"><span>This PR was summarised in ${name(have)} mode. Re-analyze to get the ${name(want)} text${cost > 0 ? ` (about $${cost.toFixed(2)})` : ''}.</span><button class="btn sm ghost lnkbtn" data-act="reanalyzeGo">Re-analyze</button></div>`;
}
// everything about reviews: run controls, estimate, repo rules, coverage, cache labels, findings
export function reviewTab(m) {
  return reviewSection(m);
}

export function prPanel(m) {
  const p = S.pr;
  if (!p) return `<div class="pn"><h2>Loading…</h2><div class="skel"></div><div class="skel" style="width:70%"></div></div>`;
  const nComments = (p.comments || []).length;
  const tl = allCommits().length + nComments;
  let h = `<div class="pn"><h2>${esc(p.title)}</h2><div class="sub"><span>#${esc(p.number)}</span><span>by ${esc(p.author)}</span><span>${ago(p.updated_at)}</span>${(p.reviewers || []).length ? `<span title="Reviewers">reviewers: ${esc(p.reviewers.join(', '))}</span>` : ''}</div>${(p.labels || []).length ? `<div class="chips">${p.labels.map((l) => `<span class="chip label">${esc(l)}</span>`).join('')}</div>` : ''}
${sideTabs(tl)}`;
  if (ui.tab === 'timeline') return h + tabPanel('timeline', timelineTab(m)) + '</div>';
  if (ui.tab === 'review') return h + tabPanel('review', reviewTab(m)) + '</div>';
  h += '<div class="tabpanel" role="tabpanel" id="tp-overview" aria-labelledby="tab-overview">';
  // overview
  const g = S.graph;
  h += modeNoticeHtml();
  h += `<h3>AI overview<span class="grow"></span></h3>`;
  if (g && g.overview) {
    const blocks = String(g.overview).split(/\n\s*\n/);
    let fi = blocks.findIndex((b) => b.trim() && !/^\s*#/.test(b));
    if (fi < 0) fi = 0;
    const lead = blocks.slice(0, fi + 1).join('\n\n'), rest = blocks.slice(fi + 1).join('\n\n').trim();
    h += clamp('ov', `<div class="md">${md(lead)}</div>`, lead);
    if (rest) h += `<details class="fold"><summary>Full overview</summary><div class="in md">${md(rest)}</div></details>`;
  }
  else if (S.stage === 'error') h += `<p class="pending">No AI overview available.</p>`;
  else if (S.stage === 'ready') h += `<p class="pending">AI overview unavailable (see warning).</p>`;
  else h += `<div class="skel"></div><div class="skel" style="width:85%"></div><div class="skel" style="width:60%"></div><p class="pending">${esc((S.progress && S.progress.message) || 'Analyzing…')}</p>`;
  h += truncNote(S.truncations, 'AI summaries were shortened for');
  if (m.groups.length) {
    const nv = m.order.filter((x) => ui.reviewed.has(x)).length;
    const nextP = m.order.find((x) => !ui.reviewed.has(x));
    const sg = m.fileGroup.get(nextP || m.order[0]);
    if (!m.provisional && m.order.length) h += `<div class="actions startrow"><button class="btn primary big" data-act="startReview">${nextP ? (nv ? 'Continue review' : 'Start review') : 'Review again'}: ${sg.n}. ${esc(sg.title)} ${ic('arrow-right')}</button><span class="empty" style="padding:0">${nv}/${m.order.length} reviewed</span></div>`;
    h += `<h3>${m.provisional ? 'Areas (provisional)' : 'Review order'}<span class="grow"></span></h3><div class="list">` +
      m.groups.map((gr) => { const nvg = reviewedOf(gr); return `<div class="row" ${RB} data-act="selGroup" data-id="${esc(gr.id)}"><span class="num">${gr.n}</span><div class="tx"><b>${esc(gr.title)}</b><div>${plural(gr.files.length, 'file')} · <span class="add">+${gr.add}</span> <span class="del">&minus;${gr.del}</span> · <span class="${nvg === gr.files.length ? 'vwd' : ''}">${nvg}/${gr.files.length} reviewed</span></div></div>${gr.risk.high ? `<span class="risk high">${gr.risk.high} high</span>` : ''}</div>`; }).join('') + '</div>';
  }
  if (progressStale()) h += `<div class="stalenote" role="note">Your saved notes or marks were made at an earlier commit of this PR: note anchors may have moved.</div>`;
  if (m.untestedMany) h += `<p class="empty" style="padding:0;margin:8px 0">${plural(m.untestedMany, 'code file')} ${m.untestedMany === 1 ? 'has' : 'have'} no test changes</p>`;
  h += issueSectionHtml(m);
  if (p.body && p.body.trim()) h += `<details class="fold" ${!g ? 'open' : ''}><summary>PR description</summary><div class="in md">${md(p.body, linkCtx(''))}</div></details>`;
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
  if (hasMyProgress()) h += `<div class="reana resetline">${resetRowHtml()}</div>`;
  if (cacheRowHtml()) h += `<div class="reana resetline">${cacheRowHtml()}</div>`;
  { // re-analyze: reachable without a banner; second click confirms (no modal)
    const c = S.stats && num(S.stats.cost_usd) > 0 ? ' (~$' + num(S.stats.cost_usd).toFixed(2) + ')' : '';
    const busyNow = ['fetching', 'categorizing', 'relating'].includes(S.stage);
    h += `<div class="reana">${ui.reanaArm ? `<span>This re-runs the AI analysis${esc(c)}.</span><button class="btn sm" data-act="reanalyzeGo">Re-analyze</button><button class="btn sm ghost" data-act="reanalyzeNo">Cancel</button>` : `<span>Analysis out of date or wrong?</span><button class="btn sm ghost lnkbtn" data-act="reanalyzeArm" ${busyNow ? 'disabled' : ''}>Re-analyze</button>${S.cache && S.cache.enabled ? '<span class="chint">bypasses the cache</span>' : ''}`}</div>`;
  }
  return h + '</div></div>';
}
export function descCheckHtml(m) {
  const dc = S.description_check;
  if (!dc) return '';
  const claims = dc.claims || [], un = dc.unmentioned || [];
  if (!claims.length && !un.length) return '';
  const st = { implemented: ['ok', 'implemented'], partial: ['warn', 'partial'], not_found: ['danger', 'not found'] };
  const pl = (paths) => (paths || []).map((x) => (m.byPath.has(x) ? `<button class="rchip" data-act="selFile" data-path="${esc(x)}" title="${esc(x)}">${esc(disp(x))}</button>` : '')).join('');
  const claimHtml = (c) => { const [cls, lbl] = st[c.status] || ['', c.status]; return `<div class="claim"><span class="chip ${cls}">${esc(lbl)}</span><div class="ct">${mdi(c.text)}${(c.evidence || []).length ? `<div class="ev">${pl(c.evidence)}</div>` : ''}</div></div>`; };
  // exceptions first (not found, partial, not in the description); what matched is collapsed
  const bad = claims.filter((c) => c.status === 'not_found').concat(claims.filter((c) => c.status === 'partial'), claims.filter((c) => !st[c.status]));
  const ok = claims.filter((c) => c.status === 'implemented');
  return `<details class="fold" data-fold="desc" ${ui.folds.has('desc') ? 'open' : ''}><summary>Description check${m.unmatched ? ` <span class="chip warn" style="margin-left:6px">${esc(m.unmatchedText)}</span>` : ' <span class="chip ok" style="margin-left:6px">all matched</span>'}</summary><div class="in dcheck">
    ${bad.map(claimHtml).join('')}
    ${un.length ? `<h4>Changed but not in the description</h4>${un.map((u) => `<div class="claim"><span class="chip">not in description</span><div class="ct">${mdi(u.summary)}${(u.paths || []).length ? `<div class="ev">${pl(u.paths)}</div>` : ''}</div></div>`).join('')}` : ''}
    ${ok.length ? `<details class="fold impl" data-fold="desc-impl" ${ui.folds.has('desc-impl') ? 'open' : ''}><summary>${ok.length} implemented as described</summary><div class="in">${ok.map(claimHtml).join('')}</div></details>` : ''}
  </div></details>`;
}
export function commentHtml(c, inTimeline) {
  return `<div class="tle${inTimeline ? '' : ' cmtle'}"><div class="th"><b>${esc(c.author)}</b><span>${inTimeline ? 'commented ' : ''}${ago(c.created_at)}</span>${c.path ? `<button class="lnk" data-act="selFileLine" data-path="${esc(c.path)}" data-line="${esc(c.line || '')}">${esc(c.path)}${c.line ? ':' + esc(c.line) : ''}</button>` : ''}</div><div class="tb2 cmt md">${md(c.body, linkCtx(c.path || ''))}</div></div>`;
}
export function timelineTab(m) {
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

export function groupPanel(m, g) {
  const total = g.files.length || 1;
  const rb = ['high', 'medium', 'low', 'none'].map((r) => (g.risk[r] ? `<i style="width:${(100 * g.risk[r]) / total}%;background:var(--risk-${r})" title="${g.risk[r]} ${r}"></i>` : '')).join('');
  const col = isCollapsed(m, g.id);
  const files = g.files.map((p) => m.byPath.get(p)).filter(Boolean);
  const nf = files.reduce((a, f) => a + openFindings(m, f.path).length, 0);
  return `<div class="pn"><div class="crumbline"><button class="lnk" data-act="selPr">${ic('arrow-left')} PR overview</button></div>
    <h2 style="margin-top:var(--sp-4)"><span class="num-c lg">${g.n}</span>${esc(g.title)}</h2>
    <div class="sub"><span>${plural(g.files.length, 'file')}</span><span class="stat"><span class="add">+${g.add}</span> <span class="del">&minus;${g.del}</span></span><span class="${reviewedOf(g) === g.files.length && g.files.length ? 'vwd' : ''}">${reviewedOf(g)}/${g.files.length} reviewed</span>${!m.provisional && files.some((f) => estMin(f) > 0) ? `<span title="Rough estimate of the time to review this group">${fmtMin(files.reduce((a, f) => a + estMin(f), 0))}</span>` : ''}${nf ? `${sevBadge(files.flatMap((f) => openFindings(m, f.path)))}<span>findings</span>` : ''}${m.provisional ? '<span class="chip">provisional</span>' : ''}</div>
    <div class="riskbar" title="Risk distribution">${rb}</div>
    <div class="sub" style="font-size:11.5px">${['high', 'medium', 'low'].filter((r) => g.risk[r]).map((r) => `<span><span class="dot ${r}"></span> ${g.risk[r]} ${r}</span>`).join('')}${g.risk.none ? `<span>${g.risk.none} unanalyzed</span>` : ''}</div>
    ${g.summary ? `<h3>Summary<span class="grow"></span></h3>${clamp('g:' + g.id, `<div class="md">${md(g.summary)}</div>`, g.summary)}` : m.provisional && S.stage !== 'ready' ? '<p class="pending" style="margin-top:14px">Waiting for the grouping pass…</p>' : ''}
    ${ui.focus === g.id ? '' : `<div class="actions"><button class="btn" data-act="diveGroup" data-id="${esc(g.id)}">Dive in <span class="kbd">dbl-click</span></button><button class="btn" data-act="toggleCollapse" data-id="${esc(g.id)}">${col ? 'Expand in map' : 'Collapse in map'}</button></div>`}
    <h3>Files<span class="grow"></span></h3><div class="list">${files.map((f) => fileRow(m, f)).join('')}</div></div>`;
}

export function filePanel(m, f) {
  const a = f.analysis;
  const g = m.fileGroup.get(f.path);
  const out = m.relOut.get(f.path) || [], inn = m.relIn.get(f.path) || [];
  const fl = m.findings.get(f.path) || [];
  const relRow = (r, dir) => { const other = dir === 'out' ? r.to : r.from; return `<div class="relrow" ${RB} data-act="selFile" data-path="${esc(other)}"><div class="top">${kchip(r.kind)}${ic(dir === 'out' ? 'arrow-right' : 'arrow-left')}<span class="mono" title="${esc(other)}">${esc(other)}</span></div><div class="why">${mdi(r.reason || '')}</div></div>`; };
  const cs = ui.commit ? commitFiles(allCommits().find((c) => c.sha === ui.commit)) : null;
  return `<div class="pn"><div class="crumbline"><button class="lnk" data-act="selPr">${ic('arrow-left')} PR</button>${g ? `${ic('chevron-right', 'sep')}<button class="lnk" data-act="selGroup" data-id="${esc(g.id)}">${g.n}. ${esc(g.title)}</button>` : ''}</div>
    <div class="path">${f.old_path ? `<span class="old">${pathWbr(f.old_path)}</span>` : ''}${pathWbr(f.path)}</div>
    <div class="sub"><span class="chip ${f.status === 'added' ? 'ok' : f.status === 'deleted' ? 'danger' : f.status === 'renamed' ? 'accent' : ''}">${esc(f.status)}</span>${statHtml(f)}<span>${esc(fKind(f))}</span>${a && a.category ? `<span class="chip">${esc(a.category)}</span>` : ''}${f.binary ? '<span class="chip">binary</span>' : ''}</div>
    <div class="actions"><button class="btn primary" data-act="viewDiff" data-path="${esc(f.path)}">View diff <span class="kbd">Enter</span></button>${editBtn(f.path, null, { kbd: true, sm: false })}${cs && cs.includes(f.path) ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(f.path)}">This commit's change</button>` : ''}</div>
    <h3>Summary<span class="grow"></span>${riskTag(a && a.risk)}</h3>
    ${a ? (aiText(a.summary) ? clamp('f:' + f.path, `<div class="md"><p>${mdi(aiText(a.summary))}</p></div>`, aiText(a.summary)) : '') : S.stage === 'ready' ? '<p class="pending">Not analyzed (AI failed).</p>' : `<div class="skel"></div><div class="skel" style="width:75%"></div><p class="pending">Not analyzed yet.</p>`}
    ${fileFlags(m, f)}
    ${a && aiText(a.risk_reason) ? `<div class="sub" style="margin-top:var(--sp-3)"><span>Risk: ${mdi(aiText(a.risk_reason))}</span></div>` : ''}
    ${a && keyList(a).length ? `<h3>Key changes<span class="grow"></span></h3><ul class="keys">${keyList(a).map((k) => `<li>${mdi(k)}</li>`).join('')}</ul>` : ''}
    ${out.length || inn.length ? `<h3>Relationships<span class="grow"></span></h3>${out.map((r) => relRow(r, 'out')).join('')}${inn.map((r) => relRow(r, 'in')).join('')}` : ''}
    ${fl.length ? `<h3>AI findings<span class="grow"></span><span class="priv chip warn" style="font-size:10.5px">private</span></h3>${fl.map((x) => findingHtml(x, 'file')).join('')}` : ''}
    </div>`;
}

export const keyList = (a) => ((a && a.key_changes) || []).map(aiText).filter(Boolean);
// accelerator facts about one file; every line only exists when it applies
export function fileFlags(m, f) {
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
  const tr = [...(S.truncations || []), ...Object.values(S.reviews || {}).flatMap((r) => (r && r.coverage && r.coverage.truncations) || [])].filter((t) => t.path === f.path);
  tr.forEach((t) => out.push(`<div class="flag"><span class="chip warn">${t.stage === 'summary' ? 'summary shortened' : 'review shortened'}</span> ${esc(t.reason || t.kind)}</div>`));
  return out.length ? `<div class="flags">${out.join('')}</div>` : '';
}
export function commitPanel(m, sha) {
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

