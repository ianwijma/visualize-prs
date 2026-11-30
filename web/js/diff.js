/* Diff view and rendered-markdown view. */
import { curPr, ensureCommit, getFile } from './api.js';
import { $, PURIFY, md, mdi, noRemoteImages, relinkHtml } from './dom.js';
import { allChanges, closeDiff, dvFiles, flashLine, stepCommit, stepFile, toggleReviewed } from './nav.js';
import { composerHtml, draftChip, hasRemote, noteDraftActs, noteErrHtml, remoteTip } from './draft.js';
import { editBtn } from './extras.js';
import { explainHunk, focusFEdit, refsHtml } from './notes.js';
import { commitStat, fileMark, keyList, riskTag, sevBadge, statHtml } from './panels.js';
import { findingHtml } from './review.js';
import { S, allCommits, linkCtx, bump, commitFiles, disp, fRisk, model, notesNow, openFindings, sinceSet, sumOpen, ui, uiv, unresolved } from './state.js';
import { setHoverHunk } from './ui.js';
import { RB, aiText, ago, blockLines, chipHtml, dt, esc, escLine, hashStr, ic, slugify, ixMap, lineText, num, pathWbr, stripTicks, plural } from './util.js';

export const NOISE_LBL = { whitespace: 'whitespace-only change', moved: 'moved code', rename: 'rename' };
// "rename · Foo \u2192 Bar \u00d71" -> "rename Foo\u2192Bar"; moved hunks already say "moved to/from ..."
export function noiseDesc(n) {
  const k = NOISE_LBL[n.kind] || n.kind;
  const d = n.detail ? String(n.detail).replace(/\s*[\u00d7x]\s*1$/, '').replace(/\s*\u2192\s*/g, '\u2192') : '';
  if (!d) return k;
  return n.kind === 'rename' ? 'rename ' + d : /^moved/i.test(d) ? d : k + ' \u00b7 ' + d;
}
// a comment thread is an indicator first (gutter icon / file-header chip); this is the peek, shown only when asked for
export function threadHtml(t, closeAttrs) {
  const cs = t.comments || [], c0 = cs[0] || {};
  return `<div class="callout thread peek ${t.resolved ? 'resolved' : ''} ${t.outdated ? 'outdated' : ''}"><div class="thead">${ic('message')}<b>${esc(c0.author || 'thread')}</b>${cs.length > 1 ? chipHtml(`${cs.length} comments`) : ''}${t.resolved ? chipHtml('resolved', { variant: 'status', tone: 'ok' }) : chipHtml('open', { variant: 'accent' })}${t.outdated ? chipHtml('outdated') : ''}<span class="grow"></span>${closeAttrs ? `<button class="btn sm ghost icon" data-act="peekThread" ${closeAttrs} aria-label="Close thread" title="Close">${ic('x')}</button>` : ''}</div><div class="tbody">${cs.map((c) => `<div class="tc"><div class="th"><b>${esc(c.author)}</b><span>${ago(c.created_at)}</span></div><div class="md">${md(c.body, linkCtx(t.path))}</div></div>`).join('')}</div></div>`;
}
const tgBtn = (path, ts, keys, open) => {
  const un = ts.filter((t) => !t.resolved).length;
  const lbl = `${plural(ts.length, 'comment thread')} on this line${un ? `, ${un} unresolved` : ', all resolved'}`;
  return `<button class="tg${un ? ' un' : ''}" data-act="peekThread" data-path="${esc(path)}" data-lk="${esc(keys.join(','))}" aria-expanded="${open}" aria-label="${esc(lbl)}" title="${esc(lbl)} (click to peek)">${ic('message')}<span>${ts.length}</span></button>`;
};
// the file-header peek: every thread on this file (line threads, file-level, outdated, not anchored to a visible line)
export function fileThreadsHtml(path, thr, present) {
  return `<div class="fthr" role="region" aria-label="Comment threads on this file">${thr.map((t) => {
    const lk = t.line != null ? (t.side === 'LEFT' ? 'L' : 'R') + t.line : null;
    const go = lk && !t.outdated && present.has(lk) ? `<button class="btn sm" data-act="threadLine" data-path="${esc(path)}" data-lk="${esc(lk)}">Go to line ${t.line}</button>` : `<span class="chint">${t.line == null ? 'file-level comment' : t.outdated ? `line ${t.line} (outdated)` : `line ${t.line}, not in this diff`}</span>`;
    return `<div class="fthr-i">${go}${threadHtml(t)}</div>`;
  }).join('')}</div>`;
}
export function noteCard(n) {
  const rem = hasRemote(n);
  return `<div class="callout note${rem ? ' isdraft' : ''}"><div class="ch">${ic('note')}<span class="ctag">${rem ? 'Draft comment' : 'Private note'}${n.line ? '' : ' &middot; file'}</span>${draftChip(n)}<span class="grow"></span>${n.line ? editBtn(n.path, n.side === 'o' ? null : n.line, { short: true }) : ''}${noteDraftActs(n)}<button class="btn sm ghost" data-act="editNote" data-id="${n.id}" title="Edit this note.${esc(remoteTip(n, 'updates'))}">Edit</button><button class="btn sm ghost icon" data-act="delNote" data-id="${n.id}" title="Delete.${esc(remoteTip(n, 'deletes'))}" aria-label="Delete note">${ic('x')}</button></div><div class="md">${md(n.text)}</div>${noteErrHtml(n)}</div>`;
}
export const noteBox = (n) => `<tr class="note"><td colspan="4">${noteCard(n)}</td></tr>`;
export function diffRows(f, fnd, limit, isCommit, sha) {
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
  thr.forEach((t) => {
    if (t.outdated || t.line == null) return;
    const k = (t.side === 'LEFT' ? 'L' : 'R') + t.line;
    if (!thrBy.has(k)) thrBy.set(k, []); thrBy.get(k).push(t);
  });
  const thrAt = (l) => [...(l.kind !== 'add' && l.old ? thrBy.get('L' + l.old) || [] : []), ...(l.kind !== 'del' && l.new ? thrBy.get('R' + l.new) || [] : [])];
  // a note saved from a finding is shown by that finding's card ("in notes"), not as a second copy of its text
  const shownByCard = (n) => !!(n.src && S._cardMap.has(n.src) && !ui.dismissed.has(n.src));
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
      const ts = thrAt(l).filter((t) => !placedT.has(t._i));
      ts.forEach((t) => placedT.add(t._i));
      const tkeys = rowKeys(l), peekOpen = tkeys.some((q) => ui.peek.has(f.path + '|' + q));
      const tg = ts.length ? tgBtn(f.path, ts, tkeys, peekOpen) : '';
      rows.push(`<tr class="${esc(l.kind)}${rsv ? ' frng fr-' + esc(rsv) : ''}${ts.length ? ' hasthr' : ''}" data-hi="${hi}" ${l.new ? `data-new="${esc(l.new)}"` : ''} ${l.old ? `data-old="${esc(l.old)}"` : ''}><td class="ln${l.kind === 'add' ? '' : dot(nb)}" title="Add a private note (or press c)">${l.kind === 'del' ? tg : ''}${esc(l.old ?? '')}</td><td class="ln${l.kind === 'del' ? '' : dot(nb)}" title="Add a private note (or press c)">${l.kind !== 'del' ? tg : ''}${esc(l.new ?? '')}</td><td class="sg">${sg}</td><td class="tx">${ix.has(l) ? ix.get(l) : escLine(lineText(l))}</td></tr>`);
      rowKeys(l).forEach((k) => {
        const cs = (anchBy.get(k) || []).filter((c) => !placed.has(c.key));
        if (!cs.length) return;
        cs.forEach((c) => placed.add(c.key));
        rows.push(`<tr class="fnd"><td colspan="4">${cs.map((c) => findingHtml(c, 'diff')).join('')}</td></tr>`);
      });
      if (ts.length && peekOpen) rows.push(`<tr class="thr"><td colspan="4">${ts.map((t) => threadHtml(t, `data-path="${esc(f.path)}" data-lk="${esc(tkeys.join(','))}"`)).join('')}</td></tr>`);
      if (nb) nb.forEach((n) => { if (!(ed && ed.id === n.id) && !shownByCard(n)) rows.push(noteBox(n)); });
      if (ed && ed.line && ed.side + ':' + ed.line === k) rows.push(`<tr class="noteed"><td colspan="4">${composerHtml(ed, f.path + ':' + ed.line)}</td></tr>`);
    }
  });
  const orphan = (fnd || []).filter((c) => !placed.has(c.key));
  return { html: rows.join(''), truncated, orphan, present, thr };
}
export const headCache = new Map(); // pr@head + path -> {loading, data, error}; memory only
export function headFile(f) {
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
export function headBlocks(content, f) {
  const lc = linkCtx(f.path);
  const added = new Set();
  (f.hunks || []).forEach((h) => (h.lines || []).forEach((l) => { if (l.kind === 'add' && l.new) added.add(l.new); }));
  const src = String(content).replace(/\r\n?/g, '\n');
  const toks = marked.lexer(src, { gfm: true });
  let out = '';
  blockLines(src, toks).forEach(({ tok, start: line, end }) => {
    const raw = tok.raw || '';
    if (tok.type !== 'space') {
      let html;
      try { const arr = [tok]; arr.links = toks.links; html = marked.parser(arr, { gfm: true }); } catch (e) { html = '<p>' + esc(raw) + '</p>'; }
      const frag = DOMPurify.sanitize(relinkHtml(html, lc), PURIFY); noRemoteImages(frag, lc);
      const d = document.createElement('div'); d.appendChild(frag);
      let chg = false; for (let i = line; i <= end; i++) if (added.has(i)) { chg = true; break; }
      out += `<div class="blk${chg ? ' chg' : ''}">${d.innerHTML}</div>`;
    }
  });
  return out;
}
// the rendered head file is re-parsed and re-sanitized only when the file content or its added-lines set changes
export function headBlocksMemo(hf, f) {
  const added = []; (f.hunks || []).forEach((h) => (h.lines || []).forEach((l) => { if (l.kind === 'add' && l.new) added.push(l.new); }));
  const sig = f.path + ':' + hf.data.content.length + ':' + hashStr(hf.data.content) + ':' + added.length + ':' + hashStr(added.join(','));
  if (!hf.blocks || hf.blocks.sig !== sig) hf.blocks = { sig, html: headBlocks(hf.data.content, f) };
  return hf.blocks.html;
}
export function scrollAnchor(anchor) {
  if (!anchor) return;
  const want = slugify(anchor);
  const h = [...document.querySelectorAll('#diffview .dv-rendered h1,#diffview .dv-rendered h2,#diffview .dv-rendered h3,#diffview .dv-rendered h4,#diffview .dv-rendered h5,#diffview .dv-rendered h6')].find((x) => slugify(x.textContent) === want);
  if (h) h.scrollIntoView({ block: 'start' });
}
export function renderedMd(f) {
  const parts = []; let prevEnd = null;
  for (const hk of f.hunks || []) {
    if (prevEnd !== null && hk.new_start > prevEnd + 1) parts.push('\n\n*… unchanged lines …*\n\n');
    for (const l of hk.lines) if (l.kind !== 'del') parts.push(String(l.text ?? '').replace(/\r$/, ''));
    parts.push('\n');
    prevEnd = hk.new_start + hk.new_lines - 1;
  }
  return parts.join('\n').replace(/\n{4,}/g, '\n\n\n');
}

const isMd0 = (p) => /\.(md|mdx|markdown)$/i.test(p || '');
export function renderDiff() {
  const el = $('diffview');
  if (!ui.diff || !S.pr) { el.hidden = true; el._k = ''; return; }
  const wasHidden = el.hidden;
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
  if (d.path !== el._seenPath) { el._seenPath = d.path; setHoverHunk(null); ui.curHunk = null; }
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
    const hasMore = an && (keyList(an).length || aiText(an.risk_reason) || rl.size);
    const fl = dvFlags(m, f, isCommit);
    const sumWait = !isCommit && !an && ['categorizing', 'relating'].includes(S.stage) ? '<div class="dv-sum wait"><div class="l"><span class="spinner xs"></span><span class="sm1" style="color:var(--text-faint)">Summarizing this file\u2026</span></div></div>' : '';
    const sumBox = sumWait || (!isCommit && an ? `<div class="dv-sum${sumOpen ? ' open' : ''}"><div class="l">${riskTag(an.risk)}${g ? `<span class="chip" title="${esc(stripTicks(g.summary || ''))}">${g.n}. ${esc(g.title)}</span>` : ''}<span class="sm1">${mdi(aiText(an.summary))}</span>${hasMore || aiText(an.summary).length > 110 ? `<button class="btn sm ghost" data-act="sumToggle" aria-expanded="${sumOpen}" title="Show or hide the details (remembered for this session)">${sumOpen ? 'Less' : 'More'}</button>` : ''}${fl.chips.join('')}</div>${sumOpen ? `${aiText(an.risk_reason) ? `<div class="rr">Risk: ${mdi(aiText(an.risk_reason))}</div>` : ''}${keyList(an).length ? `<ul class="keys">${keyList(an).map((k) => `<li>${mdi(k)}</li>`).join('')}</ul>` : ''}${relHtml}` : ''}</div>` : '');
    const commitBox = isCommit && c ? `<div class="dv-commit"><div class="sub" style="display:flex;gap:10px;color:var(--text-dim);font-size:12.5px"><code>${esc(c.short_sha)}</code><span>${esc(c.author)}</span><span>${dt(c.date)}</span></div><pre>${esc(c.message)}</pre></div>` : '';
    let main = '';
    if (f.binary) main = '<div class="dv-notice">Binary file — no textual diff available.</div>';
    else if (d.rendered && isMd) {
      const hf = !isCommit && f.status !== 'deleted' ? headFile(f) : null;
      if (hf && hf.data) {
        let bl = ''; try { bl = headBlocksMemo(hf, f); } catch (e) { bl = ''; }
        main = bl ? `<div class="partial info">Full file at the PR head${hf.data.truncated ? ' (truncated by the server)' : ''}. The bar marks blocks with changed lines.</div><div class="dv-rendered md">${bl}</div>` : `<div class="dv-rendered md">${md(renderedMd(f), linkCtx(f.path))}</div>`;
      } else main = `${f.status !== 'added' ? `<div class="partial">${hf && hf.loading ? 'Loading the full file\u2026 meanwhile' : 'Partial view:'} rebuilt from the changed hunks only (unchanged parts of the file are not available).</div>` : ''}<div class="dv-rendered md">${md(renderedMd(f), linkCtx(f.path))}</div>`;
    }
    else if (f.truncated && f.note && !(f.hunks || []).length) main = `<div class="dv-notice">No diff for this file: ${esc(f.note)}.</div>`;
    else if (!(f.hunks || []).length) main = '<div class="dv-notice">No textual changes (rename, mode change or empty file).</div>';
    else {
      main = (dv.orphan.length ? `<div class="orphanf"><h3>File-level findings</h3>${dv.orphan.map((x) => findingHtml(x, 'diff')).join('')}</div>` : '') +
        `<table class="diff"><tbody>${dv.html}</tbody></table>` +
        (dv.truncated ? `<div style="margin-top:12px"><button class="btn" data-act="showAllDiff">Show remaining ${plural(dv.truncated, 'line')}</button></div>` : '') +
        (f.truncated ? `<div class="partial" style="margin-top:10px">${f.note ? 'No diff for this file: ' + esc(f.note) + '.' : 'This diff was truncated by the server.'}</div>` : '');
    }
    const thrAll = isCommit ? [] : (m.threads.get(f.path) || []);
    const fthr = thrAll.length && ui.fileThr.has(f.path) ? fileThreadsHtml(f.path, thrAll, dv && dv.present ? dv.present : new Set()) : '';
    const fed = ui.noteEdit && !ui.noteEdit.line && ui.noteEdit.path === f.path && !ui.noteEdit.commit && !isCommit ? ui.noteEdit : null;
    const fnotes = isCommit ? [] : notesNow().filter((n) => n.path === f.path && !n.commit && !n.line && !(fed && fed.id === n.id));
    const cmtBar = isCommit ? '' : `<div class="dv-hint"><span>Click a line number or press <span class="kbd">c</span> to comment</span><button class="btn sm ghost" data-act="noteFile">Comment on file</button></div>` +
      (fed ? `<div class="fcomp">${composerHtml(fed, f.path)}</div>` : '') + fnotes.map((n) => `<div class="fcomp">${noteCard(n)}</div>`).join('');
    body = cmtBar + (sumBox ? '' : fl.chips.length ? `<div class="dv-flags">${fl.chips.join('')}</div>` : '') + fthr + sumBox + fl.more + commitBox + main;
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
      <div class="fp">${fp && fp.old_path ? `<span style="color:var(--text-faint)">${pathWbr(fp.old_path)} ${ic('arrow-right')} </span>` : ''}${pathWbr(d.path || '')}</div></div>
    ${fp ? `<span class="chip ${fp.status === 'added' ? 'ok' : fp.status === 'deleted' ? 'danger' : fp.status === 'renamed' ? 'accent' : ''}">${esc(fp.status)}</span>${statHtml(fp)}` : ''}
    ${isMdFile ? `<button class="btn ${d.rendered ? 'on' : ''}" data-act="toggleRendered" aria-pressed="${!!d.rendered}">Rendered</button>` : ''}
    ${(() => { const th = isCommit ? [] : (m.threads.get(d.path) || []); const un = th.filter((t) => !t.resolved).length; return th.length ? `<button class="btn sm ${ui.fileThr.has(d.path) ? 'on' : ''}" data-act="fileThreads" data-path="${esc(d.path)}" aria-pressed="${ui.fileThr.has(d.path)}" aria-label="${esc(plural(th.length, 'comment thread') + (un ? ', ' + un + ' unresolved' : ', all resolved') + ' on this file')}" title="Comment threads on this file: ${th.length}${un ? ', ' + un + ' unresolved' : ''}. Click to peek.">${ic('message')} ${th.length}<span class="lbl"> thread${th.length === 1 ? '' : 's'}</span></button>` : ''; })()}
    ${isCommit ? `<button class="btn sm" data-act="stepCommit" data-d="-1" ${ci <= 0 ? 'disabled' : ''}>${ic('arrow-left')} Commit <span class="kbd">[</span></button><button class="btn sm" data-act="stepCommit" data-d="1" ${ci >= cl.length - 1 ? 'disabled' : ''}>Commit ${ic('arrow-right')} <span class="kbd">]</span></button><button class="btn" data-act="allChanges">All changes</button>`
      : inCommit ? `<button class="btn" data-act="viewCommitDiff" data-path="${esc(d.path)}">This commit's change</button>` : ''}
    ${fp && f ? editBtn(d.path, null, { here: true, kbd: true, sm: true, primary: false }) : ''}
    ${fp && !isCommit ? `<button class="btn sm ${ui.reviewed.has(d.path) ? 'on' : ''}" data-act="toggleReviewed" data-path="${esc(d.path)}" aria-pressed="${ui.reviewed.has(d.path)}" title="Mark this file as reviewed (v). Opening a file does not count as reviewed.">${ui.reviewed.has(d.path) ? ic('check') + ' Reviewed' : 'Mark reviewed'} <span class="kbd">v</span></button>` : ''}
    <button class="btn sm" data-act="stepFile" data-d="-1" ${idx <= 0 ? 'disabled' : ''}>${ic('arrow-left')} Prev</button><button class="btn sm" data-act="stepFile" data-d="1" ${idx < 0 || idx >= paths.length - 1 ? 'disabled' : ''}>Next ${ic('arrow-right')}</button>
  </div><div class="dv-body"><nav class="dv-nav" aria-label="Files in this diff">${nav}</nav><div class="dv-main" tabindex="0" role="region" aria-label="Diff of ${esc(d.path || '')}">${body}</div></div>`;
  const dm = el.querySelector('.dv-main'), dn = el.querySelector('.dv-nav');
  const same = st.path === d.path + '|' + (d.commit || '');
  el._path = d.path + '|' + (d.commit || '');
  if (dm) dm.scrollTop = same ? st.main : 0;
  if (dn) { dn.scrollTop = st.nav; const cur = dn.querySelector('.row.cur'); if (cur && !same) cur.scrollIntoView({ block: 'nearest' }); }
  if (d.line && !same) setTimeout(() => flashLine(d.line), 30);
  if (d.anchor) {
    const hfNow = d.rendered && isMd0(d.path) && !isCommit && f && f.status !== 'deleted' ? headFile(f) : null;
    if (!hfNow || !hfNow.loading) { const a = d.anchor; d.anchor = null; scrollAnchor(a); }
  }
  focusFEdit();
  if (wasHidden && dm && !ui.noteEdit && !ui.fEdit && !ui.pop && !ui.drawer && !ui.ask.open) dm.focus({ preventScroll: true }); // a newly opened diff scrolls with Up / Down / Space / PageUp / PageDown / Home / End
  if (ui.noteEdit) { const ta = el.querySelector('.note-ta'); if (ta) { ta.focus(); const n = ta.value.length; ta.setSelectionRange(n, n); } }
}
// chips above the diff, only when the file has something to flag
export function dvFlags(m, f, isCommit) {
  if (isCommit) return { chips: [], more: '' };
  const out = [];
  const pt = m.patOf.get(f.path);
  if (pt && pt.files.length > 1) {
    const out1 = (pt.outliers || []);
    out.push(`<button class="chip accent cbtn ${ui.patOpen ? 'on' : ''}" data-act="patToggle" aria-pressed="${!!ui.patOpen}" title="${esc(pt.label || '')}">${ui.patDone.has(pt.exemplar || pt.files[0]) ? ic('check') + ' ' : ''}Same change in ${pt.files.length} files${pt.substitution ? ' \u00b7 ' + esc(pt.substitution) : ''}${out1.length ? ` (${out1.length} differ${out1.length > 1 ? '' : 's'})` : ''}${out1.includes(f.path) ? ' \u2014 this one differs' : ''}</button>`);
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
export function navRow(m, p, cur, sha) {
  const f = m.byPath.get(p);
  const n = f ? openFindings(m, p).length : 0;
  const v = ui.reviewed.has(p);
  const sv = sinceSet(m), un = f ? unresolved(m, p) : 0;
  const dimmed = (sv && !sv.has(p)) || (f && (f.noise_ratio || 0) >= 1);
  const st = sha ? commitStat(sha, p) : f;
  return `<div class="row ${cur ? 'cur' : ''} ${v ? 'viewed' : ''} ${dimmed ? 'faint' : ''}" ${RB} data-act="navFile" data-path="${esc(p)}" title="${esc(p)}"${cur ? ' aria-current="true"' : ''}><span class="dot ${f ? esc(fRisk(f)) : ''}"></span><span class="nm">${fileMark(p)}${esc(disp(p))}</span>${un ? `<span class="badge info" title="${un} unresolved thread${un > 1 ? 's' : ''}">${un}</span>` : ''}${n ? sevBadge(openFindings(m, p)) : ''}${st ? statHtml(st, 'pm') : ''}</div>`;
}

