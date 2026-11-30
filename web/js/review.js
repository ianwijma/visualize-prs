/* AI review UI pieces: agents, finding cards, jumping, dismissals. */
import { kick, postReview } from './api.js';
import { $, md, mdi, toast } from './dom.js';
import { dvFiles, flashLine, openDiff } from './nav.js';
import { cachedTag, coverageHtml, editBtn, modeTag, opts } from './extras.js';
import { noteDraftActs } from './draft.js';
import { saveFEdit } from './notes.js';
import { S, setTab, agAvail, agLabel, agMark, agStatus, bump, cardsOf, isBb, isDis, model, noteOf, notesNow, openCards, ui } from './state.js';
import { KIND_NOUN, SEV, agName, chipHtml, plural, findingsLabel, kindPos, reviewCounts, basename, costRange, esc, fmtDur, fmtN, ic, ixPair, lineRef, lineText, num, reviewContextNote, sugBlockFor } from './util.js';

export function selAgents() {
  if (!ui.rvSel) ui.rvSel = new Set(S.review_agents.filter((a) => a.available !== false).map((a) => a.id));
  return ui.rvSel;
}
export async function runReview(agents) {
  const ids = (agents && agents.length ? agents : [...selAgents()]).filter((a) => agAvail(a) && agStatus(a) !== 'running');
  if (!ids.length) { toast('Select at least one available agent'); return; }
  const now = Date.now();
  ids.forEach((a) => ui.pending.set(a, now));
  bump();
  const fresh = ids.some((a) => S.reviews[a] && S.reviews[a].status === 'done'); // a review that is already shown is re-run, not loaded from the cache
  try { await postReview(ids, { repo_rules: opts.repoRules, fresh }); kick(); }
  catch (e) { ids.forEach((a) => ui.pending.delete(a)); toast('Could not start review: ' + (e.message || e), true); bump(); }
}
// per-agent counts: open merged cards by that agent's own severity for the card
export function agCounts(id, src) {
  return reviewCounts((src || cardsOf(id)).filter((c) => !isDis(c)).map((c) => ({ severity: (c.members.find((x) => x.agent === id) || c.primary).severity })));
}
export function goReview() {
  if (ui.diff) ui.diff = null;
  ui.sel = { type: 'pr' }; setTab('review'); ui.panelTop = true; bump();
  setTimeout(() => { const el = document.querySelector('#panel .review'); const tb = document.querySelector('#panel [role="tab"][data-tab="review"]'); if (tb) tb.focus({ preventScroll: true }); if (el) { el.scrollIntoView({ block: 'start', behavior: 'smooth' }); el.classList.add('flash2'); setTimeout(() => el.classList.remove('flash2'), 1600); } }, 40);
}
// n / N: next / previous finding, thread or note, across files in review order
export function jumpItems(withResolved) {
  const m = model(), out = [];
  const files = dvFiles().filter((p) => m.byPath.has(p));
  const notes = notesNow().filter((n) => !n.commit && n.line);
  files.forEach((p, fi) => {
    const it = [];
    (m.findings.get(p) || []).filter((c) => !isDis(c)).forEach((c) => it.push({ kind: 'finding', k: c.key, path: p, line: c.line || 0, side: c.side === 'LEFT' ? 'o' : 'n', what: `${c.severity}: ${c.primary.title}` }));
    (m.threads.get(p) || []).filter((t) => !t.outdated && (withResolved || !t.resolved) && t.line != null).forEach((t) => it.push({ kind: 'thread', path: p, line: t.line, side: t.side === 'LEFT' ? 'o' : 'n', what: t.resolved ? 'resolved' : 'unresolved' }));
    notes.filter((n) => n.path === p).forEach((n) => it.push({ kind: 'note', path: p, line: n.line, side: n.side, what: String(n.text || '').split('\n')[0].slice(0, 60) }));
    it.sort((a, b) => a.line - b.line);
    it.forEach((x) => { x.fi = fi; out.push(x); });
  });
  return out;
}
export function jumpStep(d) {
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
  if (x.kind === 'thread') ui.peek.add(x.path + '|' + (x.side === 'o' ? 'L' : 'R') + x.line); // jumping to a thread opens its peek
  if (x.path !== ui.diff.path) openDiff(x.path, x.line || null, x.side);
  else if (x.line) { if (x.kind === 'thread') bump(); setTimeout(() => flashLine(x.line, x.side), x.kind === 'thread' ? 20 : 0); }
  else { const dm = document.querySelector('.dv-main'); if (dm) dm.scrollTop = 0; }
  if (x.kind === 'finding') setTimeout(() => { const c = [...document.querySelectorAll('#diffview .finding[data-k]')].find((e) => e.dataset.k === x.k); if (c) c.focus({ preventScroll: true }); }, 120); // so `c` anchors a note on it
  // counts are per kind: "Finding 3/7", "Thread 1/4", "Note 2/2"
  const kp = kindPos(items, i);
  toast(`${KIND_NOUN[kp.kind]} ${kp.idx}/${kp.total}${x.what ? ' \u00b7 ' + x.what : ''}${wrapped ? ' (wrapped)' : ''}`);
}
export function toggleDismiss(key) {
  const c = S._cardMap.get(key); if (!c) return;
  const on = isDis(c);
  c.members.forEach((x) => { if (on) ui.dismissed.delete(x.id); else ui.dismissed.add(x.id); });
  if (ui.fEdit && ui.fEdit.key === key) ui.fEdit = null;
  bump();
}
export const sugBlock = (g) => sugBlockFor(g, isBb());
export const cardRef = (c) => lineRef(c.path, c.line, c.end_line) + (c.side === 'LEFT' && c.line ? ' (old)' : '');
// title + body of a card; a same_spot card keeps both agents' texts, each labelled with its own severity
export function cardText(c) {
  if (c.agreement === 'same_spot') return c.members.map((x) => `**${agName(x.agent)} (${x.severity}): ${x.title}**\n\n${x.body}`).join('\n\n');
  return `**${c.severity}: ${c.primary.title}**\n\n${c.primary.body}`;
}
// small header chips that only exist when there is something to say.
// Counts everywhere: findings = deduplicated (merged across agents), non-dismissed cards; threads are counted and labelled separately.
export function reviewChip() {
  const ids = S.review_agents.map((a) => a.id).filter((id) => S.reviews[id] && (S.reviews[id].status !== 'idle' || ui.pending.has(id)));
  if (!ids.length) return '';
  const st = {}; ids.forEach((id) => { st[id] = agStatus(id); });
  const run = ids.filter((id) => st[id] === 'running'), done = ids.filter((id) => st[id] === 'done'), err = ids.filter((id) => st[id] === 'error');
  const tot = reviewCounts(openCards()); // all agents, deduplicated, minus dismissed
  const nDis = cardsOf(null).filter(isDis).length;
  const tip = ids.map((id) => {
    const r = S.reviews[id];
    if (st[id] === 'running') return `${agLabel(id)}: running`;
    if (st[id] === 'error') return `${agLabel(id)}: failed${r.error ? ' (' + String(r.error).slice(0, 120) + ')' : ''}`;
    return `${agLabel(id)}: ${r.result ? String(r.result.verdict || '').replace('_', ' ') + ', ' : ''}${((r.result && r.result.findings) || []).length} reported`;
  }).join('\n') + `\nTotal: ${findingsLabel(tot, true)} (deduplicated across agents${nDis ? ', ' + nDis + ' dismissed not counted' : ''}).\nPrivate, never posted. Click to read.`;
  const worst = tot.by[0] ? ` \u00b7 ${tot.by[0][1]} ${tot.by[0][0]}` : '';
  const sum = tot.n || !nDis ? plural(tot.n, 'finding') + worst : `0 findings \u00b7 ${nDis} dismissed`;
  const bad = tot.by.some(([sv]) => sv === 'critical' || sv === 'major');
  let full, cmp, variant, tone = '', spin = '';
  if (run.length) {
    spin = '<span class="spinner xs"></span>'; variant = 'accent';
    if (done.length) { full = `${sum} \u00b7 ${run.map(agName).join(', ')} reviewing\u2026`; cmp = `${plural(tot.n, 'finding')} \u00b7 ${run.length > 1 ? run.length + ' reviewing' : agName(run[0])}\u2026`; if (bad) { variant = 'status'; tone = 'danger'; } }
    else { full = `Reviewing \u00b7 ${run.map(agName).join(', ')}\u2026`; cmp = `Reviewing${run.length > 1 ? ' (' + run.length + ')' : ' \u00b7 ' + agName(run[0])}\u2026`; }
  } else if (done.length) {
    variant = bad ? 'status' : 'accent'; tone = bad ? 'danger' : '';
    full = `Review \u00b7 ${sum}${err.length ? ' \u00b7 ' + err.map(agName).join(', ') + ' failed' : ''}`;
    cmp = `Review \u00b7 ${plural(tot.n, 'finding')}${err.length ? ` \u00b7 ${err.length} failed` : ''}`;
  } else { variant = 'status'; tone = 'danger'; full = cmp = 'Review failed'; }
  return chipHtml(`${spin}<span class="rvfull">${esc(full)}</span><span class="rvcmp">${esc(cmp)}</span>`, { variant, tone, act: 'goReview', keep: 1, title: tip, cls: 'rvchip' });
}
export const VERDICT = { approve: 'Approve', comment: 'Comment', request_changes: 'Request changes' };
// state.review_estimate = { <agent>: { input_chars, est_cost_usd|null } }: dollars for pay-per-token agents, "uses your plan" for flat-rate ones; absent on older backends
export function estText(id) {
  const e = S.review_estimate && S.review_estimate[id];
  if (!e || typeof e !== 'object') return '';
  const p = num(e.passes) > 1 ? ` \u00b7 ${num(e.passes)} passes` : '';
  return (e.est_cost_usd != null && Number.isFinite(+e.est_cost_usd) ? costRange(+e.est_cost_usd) : `uses your ${agName(id)} plan`) + p;
}
export function estHtml(id) {
  const e = S.review_estimate && S.review_estimate[id];
  if (!e || typeof e !== 'object') return '';
  const passes = num(e.passes) > 1 ? ` The review needs ${num(e.passes)} model calls (split by group so no file is cut).` : '';
  if (e.est_cost_usd != null && Number.isFinite(+e.est_cost_usd)) return `<span class="agest" title="Rough estimate from the size of the diff and the files (${fmtN(e.input_chars)} characters of input in total). Expect roughly -40% / +30%.${passes}">${esc(estText(id))}</span>`;
  return `<span class="agest" title="No per-run charge: runs against your ${esc(agName(id))} subscription.${passes}">${esc(estText(id))}</span>`;
}
// text next to the Run button: how many agents, and what they are expected to cost
export function runHint(sel) {
  const ids = S.review_agents.filter((a) => sel.has(a.id) && a.available !== false && agStatus(a.id) !== 'running').map((a) => a.id);
  if (!ids.length) return 'select an agent to run';
  const cs = ids.map((id) => S.review_estimate && S.review_estimate[id] && S.review_estimate[id].est_cost_usd).filter((c) => c != null && Number.isFinite(+c));
  return `${plural(ids.length, 'agent')} selected${cs.length ? ' \u00b7 est. ' + costRange(cs.reduce((a, c) => a + +c, 0)) : ''}`;
}
export function agentRow(a, sel, ready) {
  const r = S.reviews[a.id] || { status: 'idle' }, st = agStatus(a.id), run = st === 'running', can = a.available !== false;
  const nF = ((r.result && r.result.findings) || []).length;
  let stl;
  if (!can) stl = '<span class="agst-off">Unavailable</span>';
  else if (run) stl = `<span class="spinner xs"></span><span>Running <b data-elapsed="${esc(a.id)}">${fmtDur(Date.now() - (ui.rvT0.get(a.id) || Date.now()))}</b></span>`;
  else if (r.status === 'error') stl = '<span class="aerr">Failed</span>';
  else if (r.status === 'done' && r.result) {
    const cost = r.cost_usd != null ? '$' + num(r.cost_usd).toFixed(2) : r.tokens != null ? fmtN(r.tokens) + ' tokens' : '';
    stl = `<span class="verdict sm ${esc(r.result.verdict)}">${esc(VERDICT[r.result.verdict] || r.result.verdict)}</span><span title="What this agent reported before merging duplicates and removing dismissed ones">${nF} reported</span>${r.duration_ms != null ? `<span>${fmtDur(r.duration_ms)}</span>` : ''}${cost ? `<span>${esc(cost)}</span>` : ''}${r.cache ? cachedTag(r.cache, `Original run: ${cost || 'cost unknown'}${r.duration_ms != null ? ', ' + fmtDur(r.duration_ms) : ''}.`) : ''}${modeTag(r.mode, 'This review.')}${r.repo_rules ? '<span title="This run also got the repo rules (AGENTS.md, CONTRIBUTING.md, ...)">with repo rules</span>' : ''}`;
  } else stl = '<span class="agst-idle">Not run yet</span>';
  const btn = r.status === 'done' ? 'Re-run' : r.status === 'error' ? 'Retry' : 'Run';
  return `<div class="agrow${can ? '' : ' off'}"><label class="agchk"${can ? '' : ` title="${esc(a.reason || 'Not available')}"`}><input type="checkbox" data-agent="${esc(a.id)}" ${sel.has(a.id) && can ? 'checked' : ''} ${can && !run ? '' : 'disabled'}>${agMark(a.id)}<span class="aglabel">${esc(a.label || agName(a.id))}</span>${estHtml(a.id)}</label><span class="agst">${stl}</span>${can ? `<button class="btn sm ghost" data-act="runAgent" data-agent="${esc(a.id)}" ${run || !ready ? 'disabled' : ''} title="${btn} only ${esc(agLabel(a.id))}${r.status === 'done' ? ' (runs again, bypassing the cached result)' : ''}">${btn}</button>` : ''}</div>${coverageHtml(a.id, r)}${r.status === 'error' && can && !run ? `<div class="errbox sm">${esc(r.error || 'Review failed')}</div>` : ''}`;
}
export function reviewSection(m) {
  const ready = S.stage === 'ready';
  if (!m.files.length) return `<div class="review"><div class="rh">AI review</div><div class="rb"><p class="lead" style="margin:0">Nothing to review: this PR has no file changes.</p></div></div>`;
  const agents = S.review_agents, sel = selAgents();
  const priv = `<span class="priv" title="Suggestions only. vpr has no write access to the PR.">Private, never posted</span>`;
  const withRes = agents.filter((a) => S.reviews[a.id] && S.reviews[a.id].result);
  const nSel = agents.filter((a) => sel.has(a.id) && a.available !== false && agStatus(a.id) !== 'running').length;
  let body = `<div class="agents">${agents.map((a) => agentRow(a, sel, ready)).join('')}</div>
    <div class="actions runrow"><button class="btn" data-act="runReview" ${ready && nSel ? '' : 'disabled'}>Run review</button><span class="empty runhint" style="padding:0">${!ready ? 'available when analysis is ready' : runHint(sel)}</span></div>
    <label class="rrules"><input type="checkbox" data-rrules ${opts.repoRules ? 'checked' : ''}> Include repo rules (AGENTS.md, CLAUDE.md, CONTRIBUTING.md)</label>`;
  if (!withRes.length && !agents.some((a) => agStatus(a.id) !== 'idle')) body += `<p class="lead" style="margin-top:var(--sp-4)">Independent passes over the full diff and files by your local agent CLIs. Kept in memory (and in vpr's temp-folder cache) and never posted anywhere: use "Copy as suggestion" / "Copy as comment" or "Add to notes" and write your own review.</p>`;
  withRes.forEach((a) => {
    const r = S.reviews[a.id], fk = 'sum:' + a.id;
    body += `<details class="fold agsum" data-fold="${esc(fk)}" ${ui.folds.has(fk) ? 'open' : ''}><summary>${agMark(a.id)}<span>${esc(agName(a.id))}'s summary</span></summary><div class="md in">${md(r.result.summary)}</div></details>`;
  });
  const cards = S._cards || [];
  if (withRes.length) {
    const multi = withRes.length > 1;
    let f = ui.rvFilter;
    if (!multi || (f !== 'all' && f !== 'agreed' && !withRes.some((a) => a.id === f))) f = 'all';
    const live = cards.filter((c) => !isDis(c)); // findings: deduplicated across agents, dismissed ones not counted
    const shown = cards.filter((c) => f === 'all' || (f === 'agreed' ? c.agreement === 'same_issue' : c.agents.includes(f)));
    const nAg = live.filter((c) => c.agreement === 'same_issue').length, nSp = live.filter((c) => c.agreement === 'same_spot').length, nDis = cards.length - live.length;
    if (multi) {
      const pill = (id, label, n) => `<button class="pill" data-act="rvFilter" data-f="${esc(id)}" aria-pressed="${f === id}">${label}<span class="n">${n}</span></button>`;
      body += `<div class="pills" role="group" aria-label="Filter findings">${pill('all', 'All', live.length)}${withRes.map((a) => pill(a.id, esc(agName(a.id)), live.filter((c) => c.agents.includes(a.id)).length)).join('')}${pill('agreed', 'Agreed', nAg)}</div>`;
    }
    body += `<div class="fsum">${findingsLabel(reviewCounts(live), false)}${multi ? ` from ${withRes.length} agents · ${nAg} agreed${nSp ? ` · ${nSp} same spot` : ''}` : ''}${nDis ? ` · ${nDis} dismissed` : ''}${f !== 'all' ? ` · showing ${shown.filter((c) => !isDis(c)).length}` : ''}</div>`;
    body += shown.length ? `<div class="flist">${shown.map((c) => findingHtml(c, 'list')).join('')}</div>` : `<p class="lead">${cards.length ? 'No findings match this filter.' : 'No findings.'}</p>`;
  }
  const cn = reviewContextNote(S.review_context);
  const rr = S.repo_rules && (withRes.some((a) => S.reviews[a.id].repo_rules) || S.repo_rules.skipped) ? S.repo_rules : null;
  const rrNote = rr ? `<p class="lead ctxnote" style="margin:0 0 var(--sp-3);font-size:12px;opacity:.8">${rr.skipped ? 'Repo rules skipped: ' + esc(rr.skipped) : (rr.files || []).length ? 'Repo rules loaded: ' + rr.files.map((f) => `<code>${esc(f.path)}</code>${f.truncated ? ' (truncated)' : ''}`).join(', ') : 'Repo rules: no rule files found in the base commit'}</p>` : '';
  return `<div class="review"><div class="rh">AI review${priv}</div><div class="rb">${cn ? `<p class="lead ctxnote" style="margin:0 0 var(--sp-3);font-size:12px;opacity:.8">${esc(cn)}</p>` : ''}${rrNote}${body}</div></div>`;
}
// mini diff for a suggestion: the current new-side lines (from the file's hunks) against the replacement
export function sugDiffHtml(c) {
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
export function findingHtml(c, mode) {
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
  const head = `<div class="ch">${ic('alert')}<span class="ctag sevm">${esc(c.severity)}</span>${top}${c.agents.map(agMark).join('')}${tag}${note ? `<button class="innote" data-act="openNote" data-k="${esc(c.key)}" title="Saved as a private note. Click to open it.">${ic('check')}in notes</button>` : ''}<span class="grow"></span>${loc}</div>`;
  const spotLine = spot ? `<div class="spotline">${c.members.map((x) => `<span>${esc(agName(x.agent))} <b class="sev-${esc(x.severity)}">${esc(x.severity)}</b></span>`).join('<i>\u00b7</i>')}</div>` : '';
  const title = spot ? '' : `<div class="ftitle">${mdi(p.title)}</div>`;
  const bodies = spot ? c.members.map((x) => `<div class="fmem"><div class="fmh">${agMark(x.agent)}<span class="sevc sev-${esc(x.severity)}">${esc(x.severity)}</span><span class="ft">${mdi(x.title)}</span></div><div class="fb md">${md(x.body)}</div></div>`).join('') : `<div class="fb md">${md(p.body)}</div>`;
  let rest;
  if (ed) rest = `<div class="fedit"><textarea class="fe-ta" rows="9" spellcheck="false" aria-label="Edit this finding as a private note">${esc(ed.draft)}</textarea><div class="fa"><button class="btn sm" data-act="saveFEdit">Save as note</button><button class="btn sm ghost" data-act="cancelFEdit">Cancel</button><span class="chint">Ctrl+Enter saves, Esc cancels. Saved as a private note at ${esc(lineRef(basename(c.path), c.line, c.end_line))}.</span></div></div>`;
  else rest = `${spotLine}${sugDiffHtml(c)}${bodies}${alts}<div class="fa">${c.sug ? `<button class="btn sm primary" data-act="copySug" data-k="${esc(c.key)}" title="Markdown comment with a ${isBb() ? 'fenced code block' : 'GitHub suggestion block'}">Copy as suggestion</button>` : `<button class="btn sm" data-act="copyFinding" data-k="${esc(c.key)}">Copy as comment</button>`}${note ? `<button class="btn sm" data-act="openNote" data-k="${esc(c.key)}" title="Open this note in your notes">Open note</button>${noteDraftActs(note)}` : `<button class="btn sm" data-act="noteFinding" data-k="${esc(c.key)}" title="Saved as a private note: rewrite it, then use Move to draft review">Add to notes</button>`}${editBtn(c.path, c.side === 'LEFT' ? null : c.line, { short: true })}<button class="btn sm ghost" data-act="editFinding" data-k="${esc(c.key)}">Edit</button><button class="btn sm ghost" data-act="dismiss" data-k="${esc(c.key)}">${dis ? 'Restore' : 'Dismiss'}</button></div>`;
  const dismissedView = `<div class="fa"><button class="btn sm ghost" data-act="dismiss" data-k="${esc(c.key)}">Restore</button></div>`;
  // with a suggestion the mini diff comes first (it is the point of the card); the explanation follows
  const sugFirst = c.sug && !ed;
  if (sugFirst) rest = `${spotLine}${sugDiffHtml(c)}${bodies}${alts}` + rest.slice(rest.indexOf('<div class="fa">'));
  return `<div data-k="${esc(c.key)}"${mode === 'diff' ? ' tabindex="0"' : ''} class="callout finding sev-${esc(c.severity)}${dis ? ' dismissed' : ''}${c.agreed ? ' has-agree' : ''}${spot ? ' has-spot' : ''}${c.sug ? ' has-sug' : ''}">${head}${title}${dis && !ed ? (spot ? c.members.map((x) => `<div class="fmem"><div class="fmh">${agMark(x.agent)}<span class="sevc sev-${esc(x.severity)}">${esc(x.severity)}</span><span class="ft">${mdi(x.title)}</span></div></div>`).join('') : '') + dismissedView : rest}</div>`;
}

