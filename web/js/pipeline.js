/* round 8: the pipeline view. `S.pipeline` = { steps: [...], totals: {...} } (docs/SPEC.md, "round 8: pipeline").
   Rendered as a vertical list inside the shared #pop popover (ui.pop === 'pipeline'). Nothing here opens by itself:
   a header chip, the progress indicator while the analysis runs, the Stats popover link and the `p` key open it. */
import { S, model, ui } from './state.js';
import { chipHtml, esc, fmtDur, ic, midTrunc, num, plural } from './util.js';

export const pipe = () => (S && S.pipeline && Array.isArray(S.pipeline.steps) && S.pipeline.steps.length ? S.pipeline : null);

const WORD = { pending: 'to do', running: 'running', done: 'done', failed: 'failed', skipped: 'skipped', cached: 'from cache', not_run: 'not run' };
// shape AND colour per status: dashed ring (to do), spinner, check, cross, dash, stacked layers (cache), play triangle (optional, not run)
const ICON = { pending: '<svg class="ic dash" aria-hidden="true"><use href="#i-circle"/></svg>', running: '<span class="spinner xs"></span>', done: ic('check-circle'), failed: ic('x-circle'), skipped: ic('minus-circle'), cached: ic('layers'), not_run: ic('play') };
const ITEM_ICON = { waiting: ICON.pending, running: ICON.running, done: ic('check'), failed: ic('x-circle') };
const MODEL_NAME = [[/haiku/i, 'Haiku'], [/sonnet/i, 'Sonnet'], [/opus/i, 'Opus']];
export const modelName = (m) => { const hit = MODEL_NAME.find(([re]) => re.test(String(m || ''))); return hit ? hit[1] : String(m || ''); };

// compact counts: 842, 12.3k, 1.2M
export function tok(n) {
  if (n == null) return '';
  n = num(n);
  const f = (v, u) => v.toFixed(1).replace(/\.0$/, '') + u;
  return n < 1000 ? String(n) : n < 999500 ? f(n / 1000, 'k') : f(n / 1e6, 'M');
}
export const usd = (c) => (c == null ? '' : `$${num(c) < 0.1 ? num(c).toFixed(3) : num(c).toFixed(2)}`);
export const dur = (ms) => (ms == null ? '' : num(ms) < 1000 ? '<1s' : num(ms) < 10000 ? `${(num(ms) / 1000).toFixed(1)}s` : fmtDur(ms));
const since = (iso) => { const t = Date.parse(iso); return Number.isFinite(t) ? dur(Date.now() - t) : ''; };
const sinceHtml = (iso) => (iso ? `<span data-since="${esc(iso)}">${esc(since(iso))}</span>` : '');

/* ------------------------------------------------------------------ header */
export function pipeState() {
  const p = pipe();
  if (!p) return null;
  const run = p.steps.filter((s) => s.status === 'running').length, bad = p.steps.filter((s) => s.status === 'failed' || num(s.failed) > 0).length;
  return { run, bad, key: p.steps.map((s) => s.status[0] + s.status.length + ':' + s.done + '/' + s.total + '/' + num(s.failed)).join(',') };
}
export function pipeChip() {
  const st = pipeState();
  if (!st) return '';
  const open = ui.pop === 'pipeline';
  const word = st.run ? 'running' : st.bad ? 'with problems' : 'done';
  const icon = st.run ? '<span class="spinner xs"></span>' : st.bad ? ic('alert') : ic('layers');
  return chipHtml(`${icon}<span class="lbl">Pipeline</span>`, {
    variant: st.run ? 'accent' : st.bad ? 'status' : 'neutral', tone: st.bad && !st.run ? 'warn' : '', act: 'pipePop', on: open, cls: 'pipechip',
    title: `Pipeline: the AI steps for this PR, ${word}. Click for the steps, tokens and cost (p).`, attrs: `aria-pressed="${open}" aria-label="${esc('Pipeline: ' + word + '. Opens the step list')}"`,
  });
}

/* ------------------------------------------------------------------ steps */
const hasDetail = (s) => !!(s.items || s.note || s.error || num(s.calls) || s.started_at || s.duration_ms != null);
const autoOpen = (s) => !ui.pipeTouched && s.status === 'running' && !!s.items;
const isOpen = (s) => (ui.pipeTouched ? ui.pipeOpen.has(s.id) : autoOpen(s));
// the first manual toggle freezes what was open automatically, so it does not jump around afterwards
export function pipeToggle(id) {
  const p = pipe();
  if (!p) return;
  if (!ui.pipeTouched) { p.steps.filter(autoOpen).forEach((s) => ui.pipeOpen.add(s.id)); ui.pipeTouched = true; }
  if (ui.pipeOpen.has(id)) ui.pipeOpen.delete(id); else ui.pipeOpen.add(id);
}
export function pipeMore(id) { ui.pipeShow[id] = (ui.pipeShow[id] || 40) + 100; }

function tokensText(s) {
  if (s.input_tokens != null || s.output_tokens != null) return `${tok(s.input_tokens) || '?'} in · ${tok(s.output_tokens) || '?'} out`;
  if (s.total_tokens != null) return `${tok(s.total_tokens)} tokens`;
  return '';
}
function metaHtml(s) {
  const parts = [];
  const live = s.status === 'running';
  if (num(s.total) > 0 && s.status !== 'pending' && s.status !== 'not_run' && s.status !== 'skipped') parts.push(`<span class="pcount">${num(s.done)}/${num(s.total)} ${esc(s.unit || '')}${num(s.failed) ? ` <b class="bad">${num(s.failed)} failed</b>` : ''}</span>`);
  if (live && s.started_at) parts.push(sinceHtml(s.started_at));
  else if (s.duration_ms != null && (s.status === 'done' || s.status === 'failed' || s.status === 'cached')) parts.push(`<span title="${s.status === 'cached' ? 'Time the original run took' : 'Time this step took'}">${esc(dur(s.duration_ms))}</span>`);
  const t = tokensText(s);
  if (t) parts.push(`<span title="Tokens the CLI reported">${esc(t)}</span>`);
  else if ((s.status === 'done' || s.status === 'cached') && num(s.calls) > 0) parts.push('<span class="dim" title="The CLI did not report tokens for this step">tokens n/a</span>');
  const c = usd(s.cost_usd);
  if (c) parts.push(`<b title="Cost the CLI reported">${esc(c)}</b>`);
  else if ((s.status === 'done' || s.status === 'cached') && num(s.calls) > 0) parts.push('<span class="dim" title="No cost is reported for this step">cost n/a</span>');
  return parts.join('<span class="sep">·</span>');
}
function bar(s) {
  if (s.status !== 'running' || !(num(s.total) > 0)) return '';
  const pct = Math.min(100, Math.round((100 * num(s.done)) / num(s.total)));
  return `<div class="pbar" role="progressbar" aria-label="${esc(`${s.title}: ${num(s.done)} of ${num(s.total)} ${s.unit}`)}" aria-valuemin="0" aria-valuemax="${num(s.total)}" aria-valuenow="${num(s.done)}"><i style="width:${pct}%"></i></div>`;
}
function kvHtml(s) {
  const kv = [];
  if (num(s.calls)) kv.push(['Model calls', String(num(s.calls))]);
  if (s.input_tokens != null) kv.push(['Input tokens', tok(s.input_tokens)]);
  if (s.output_tokens != null) kv.push(['Output tokens', tok(s.output_tokens)]);
  if (s.cache_read_tokens != null) kv.push(['Cache read', tok(s.cache_read_tokens)]);
  if (s.cache_creation_tokens != null) kv.push(['Cache write', tok(s.cache_creation_tokens)]);
  if (s.input_tokens == null && s.total_tokens != null) kv.push(['Tokens', tok(s.total_tokens)]);
  if (s.cost_usd != null) kv.push(['Cost', usd(s.cost_usd)]);
  return kv.length ? `<dl class="kvs pkv">${kv.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join('')}</dl>` : '';
}
function itemRow(it, m) {
  const can = it.status === 'done' && m.byPath.has(it.path);
  const t = it.status === 'running' ? sinceHtml(it.started_at) : it.duration_ms != null ? esc(dur(it.duration_ms)) : '';
  const cost = usd(it.cost_usd), tk = it.tokens != null ? `${tok(it.tokens)} tok` : '';
  const inner = `<span class="pico s-${esc(it.status)}" title="${esc(it.status)}">${ITEM_ICON[it.status] || ''}</span><span class="ppath" title="${esc(it.path)}">${esc(midTrunc(it.path, 52))}</span><span class="pimeta">${[it.model ? esc(modelName(it.model)) : '', t, tk ? esc(tk) : '', cost ? esc(cost) : ''].filter(Boolean).join('<span class="sep">·</span>')}</span>`;
  const sub = it.error ? `<div class="pierr">${esc(it.error)}</div>` : it.note ? `<div class="pinote">${esc(it.note)}</div>` : '';
  const label = `${it.path}: ${it.status}`;
  return `<li class="pfile st-${esc(it.status)}">${can ? `<button class="prow" data-act="pipeFile" data-path="${esc(it.path)}" title="Show ${esc(it.path)} in the map" aria-label="${esc(label + '. Show in the map')}">${inner}</button>` : `<div class="prow" aria-label="${esc(label)}">${inner}</div>`}${sub}</li>`;
}
function itemsHtml(s, m) {
  const it = s.items, c = it.counts || {}, list = it.list || [];
  const lim = ui.pipeShow[s.id] || 40;
  const cnt = [['running', c.running], ['failed', c.failed], ['waiting', c.waiting], ['done', c.done]].filter(([, n]) => num(n) > 0)
    .map(([k, n]) => `<span class="pc st-${k}"><span class="pico s-${k}">${ITEM_ICON[k]}</span>${num(n)} ${k}</span>`).join('');
  const shown = Math.min(lim, list.length), more = list.length - shown;
  const shownBy = (k) => list.slice(0, shown).filter((x) => x.status === k).length;
  return `<div class="pitems"><div class="pcounts" role="group" aria-label="Files by state">${cnt}</div>
    <ul class="plist" aria-label="Files of this step">${list.slice(0, lim).map((x) => itemRow(x, m)).join('')}</ul>
    ${more > 0 ? `<button class="btn sm ghost" data-act="pipeMore" data-id="${esc(s.id)}">Show ${Math.min(100, more)} more <span class="chint">(${more} not shown)</span></button>` : ''}
    ${it.truncated || shown < num(c.total) ? `<div class="chint">${plural(shown, 'file')} listed of ${num(c.total)}: ${[['running', 'running'], ['failed', 'failed'], ['waiting', 'next in line'], ['done', 'latest done']].filter(([k]) => shownBy(k)).map(([k, w]) => `${shownBy(k)} ${w}`).join(', ')}.${num(c.total) > list.length ? ' The server sends every running and failed file, the next 50 waiting and the latest 100 done; the counts cover all of them.' : ''}</div>` : ''}</div>`;
}
function stepHtml(s, m) {
  const open = hasDetail(s) && isOpen(s);
  const sub = s.status === 'not_run' || s.status === 'pending'
    ? (s.status === 'not_run' && s.trigger ? esc(s.trigger) : s.status === 'pending' ? 'waits for the steps before it' : '')
    : s.status === 'skipped' && s.note ? esc(s.note)
      : '';
  const models = (s.models || []).map((x) => `<span class="pmodel" title="${esc(x)}">${esc(modelName(x))}</span>`).join('<span class="sep">+</span>');
  const note = s.status !== 'skipped' && s.note && !open ? `<span class="pnote2">${esc(s.note)}</span>` : '';
  const head = `<span class="pname"><b>${esc(s.title)}</b>${s.optional ? ' <span class="chip neutral pop-opt" title="You start this one yourself">optional</span>' : ''} <span class="pword">${esc(WORD[s.status] || s.status)}</span></span>
    <span class="psubline">${models}${models && (sub || note) ? '<span class="sep">·</span>' : ''}${sub || note}</span>
    <span class="pmeta">${metaHtml(s)}</span>`;
  const body = open
    ? `<div class="pdetail" id="pd-${esc(s.id)}">${s.error ? `<div class="errbox sm">${esc(s.error)}</div>` : ''}${s.note ? `<div class="pnotefull">${esc(s.note)}</div>` : ''}${kvHtml(s)}${s.status === 'not_run' && s.trigger ? `<div class="chint">${esc(s.trigger)}</div>` : ''}${s.items ? itemsHtml(s, m) : ''}</div>`
    : '';
  const btn = hasDetail(s)
    ? `<button class="phead" data-act="pipeStep" data-id="${esc(s.id)}" aria-expanded="${open}" aria-controls="pd-${esc(s.id)}"><span class="pchev">${ic(open ? 'chevron-down' : 'chevron-right')}</span>${head}</button>`
    : `<div class="phead static">${head}</div>`;
  return `<li class="pstep s-${esc(s.status)}" data-step="${esc(s.id)}"><span class="pico s-${esc(s.status)}" title="${esc(WORD[s.status] || s.status)}">${ICON[s.status] || ''}</span><div class="pbody">${btn}${bar(s)}${body}</div></li>`;
}
function footHtml(p) {
  const t = p.totals || {};
  const bits = [];
  const tk = t.input_tokens != null || t.output_tokens != null ? `${tok(t.input_tokens) || '0'} in · ${tok(t.output_tokens) || '0'} out` : t.total_tokens != null ? `${tok(t.total_tokens)} tokens` : '';
  if (tk) bits.push(`<span title="Tokens the CLIs reported for the work done in this session">${esc(tk)}</span>`);
  if (t.cache_read_tokens != null) bits.push(`<span title="Tokens served from the prompt cache">${tok(t.cache_read_tokens)} cache read</span>`);
  if (t.cost_usd != null) bits.push(`<b>${esc(usd(t.cost_usd))}</b>`);
  if (t.wall_ms != null) bits.push(`<span title="Time during which at least one step was running">${esc(dur(t.wall_ms))} wall time</span>`);
  else if (t.started_at) bits.push(`<span>${sinceHtml(t.started_at)} so far</span>`);
  const none = !bits.length ? '<span class="dim">no model call yet</span>' : '';
  const cached = num(t.cached_steps) > 0 ? `<div class="chint">${plural(num(t.cached_steps), 'step')} came from the cache${t.cached_cost_usd != null ? ` (${esc(usd(t.cached_cost_usd))} when they first ran, not counted above)` : ''}.</div>` : '';
  return `<div class="pfoot"><b>Total</b>${bits.join('<span class="sep">·</span>')}${none}</div>${cached}`;
}
export function pipePopHtml() {
  const p = pipe();
  const close = '<button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button>';
  if (!p) return `<div class="ph"><b>Pipeline</b><span class="grow"></span>${close}</div><div class="empty">No PR is being analysed yet.</div>`;
  const m = model();
  const st = pipeState();
  const chip = st.run ? chipHtml('<span class="spinner xs"></span>running', { variant: 'accent' }) : st.bad ? chipHtml('with problems', { variant: 'status', tone: 'warn' }) : chipHtml('done', { variant: 'status', tone: 'ok' });
  return `<div class="ph"><b>Pipeline</b>${chip}<span class="grow"></span>${close}</div>
    <ol class="pipe" aria-label="Pipeline steps, in order">${p.steps.map((s) => stepHtml(s, m)).join('')}</ol>${footHtml(p)}
    <div class="chint pn-store">Tokens and cost are what the <code>claude</code> and <code>codex</code> CLIs report; Codex reports a total only and no cost. Nothing here is posted anywhere.</div>`;
}

/* ------------------------------------------------------------------ live elapsed times (text only: no re-render, scroll and focus stay) */
let tickT = null;
export function pipeTick() {
  const upd = () => {
    const els = document.querySelectorAll('#pop [data-since]');
    if (!els.length || ui.pop !== 'pipeline') { clearInterval(tickT); tickT = null; return; }
    els.forEach((e) => { const v = since(e.dataset.since); if (v && e.textContent !== v) e.textContent = v; });
  };
  upd();
  if (!tickT && document.querySelector('#pop [data-since]')) tickT = setInterval(upd, 1000);
}
