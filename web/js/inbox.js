/* Inbox drawer / landing page and session list. */
import { getInbox, getSession, keyOf, openPr } from './api.js';
import { $ } from './dom.js';
import { S, inbox, inboxLoading, sessionData, setInbox, setInboxLoading, setSessionData, ui } from './state.js';
import { ago, esc, fmtN, linesOf, nFiles, normUrl, safeUrl } from './util.js';

// right column of a PR row: +/- over file count over a neutral size bar
export function sizeHtml(p) {
  if (p.additions == null && nFiles(p) == null) return '';
  const nf = nFiles(p), pct = Math.max(6, Math.min(100, (Math.log10(linesOf(p) + 1) / 4) * 100));
  return `<span class="r">${p.additions != null ? `<span class="stat"><span class="add">+${fmtN(p.additions)}</span> <span class="del">&minus;${fmtN(p.deletions || 0)}</span></span>` : ''}${nf != null ? `<span>${nf} file${nf === 1 ? '' : 's'}</span>` : ''}${p.additions != null ? `<span class="szbar" title="${linesOf(p)} changed lines"><i style="width:${pct}%"></i></span>` : ''}</span>`;
}
export function prItem(pr, cur, o) {
  o = o || {};
  return `<a class="ipr ${cur ? 'cur' : ''}" data-act="openPr" data-url="${esc(pr.url)}" href="${esc(safeUrl(pr.url))}"><div class="t">${esc(pr.title)}</div>
    <div class="m">${o.mixed ? `<span class="chip">${esc(pr.provider)}</span>` : ''}<span class="mono">${esc(pr.repo)} #${esc(pr.number)}</span>${o.noAuthor ? '' : `<span>${esc(pr.author)}</span>`}${pr.draft ? '<span class="chip">draft</span>' : ''}<span>${ago(pr.updated_at)}</span></div>${sizeHtml(pr)}</a>`;
}
export const sessionNow = () => sessionData || (inbox && inbox.session) || [];
export function sessionItem(s) {
  const cur = !!(S && S.pr && (S.pr.url === s.url || keyOf(S) === normUrl(s.url))); // this tab's PR only (s.active is the server-wide active slot)
  const working = ['fetching', 'categorizing', 'relating'].includes(s.stage);
  const st = working ? '<span class="chip accent"><span class="spinner xs"></span>analysing\u2026</span>' : s.stage === 'error' ? '<span class="chip danger">error</span>' : s.stage === 'ready' ? '<span class="chip ok">ready</span>' : '';
  const rs = s.review_status === 'running' ? '<span class="chip accent"><span class="spinner xs"></span>AI reviewing\u2026</span>' : s.review_status === 'done' ? '<span class="chip">AI reviewed</span>' : s.review_status === 'error' ? '<span class="chip danger">review failed</span>' : '';
  return `<a class="ipr ${cur ? 'cur' : ''}" data-act="openPr" data-url="${esc(s.url)}" href="${esc(safeUrl(s.url))}"><div class="t">${esc(s.title || s.url)}</div>
    <div class="m"><span class="mono">${esc(s.repo || '')} #${esc(s.number)}</span>${cur ? '<span class="chip">open now</span>' : ''}${st}${rs}</div>${sizeHtml(s)}</a>`;
}
export function inboxHtml(drawer) {
  const curUrl = S && S.pr ? S.pr.url : null, curK = keyOf(S);
  const q = (ui.inboxFilter || '').toLowerCase();
  const flt = (l) => (l || []).filter((p) => !q || ((p.title || '') + ' ' + (p.repo || '') + ' ' + (p.author || '')).toLowerCase().includes(q));
  const mixed = new Set([...(inbox ? [...inbox.authored, ...inbox.review_requested] : []), ...sessionNow()].map((p) => p.provider).filter(Boolean)).size > 1;
  const sect = (title, l, o) => `<h3>${title} <span style="opacity:.6">(${(l || []).length})</span></h3>${flt(l).length ? flt(l).map((p) => prItem(p, p.url === curUrl || (curK && normUrl(p.url) === curK), { ...o, mixed })).join('') : '<div class="empty">Nothing here.</div>'}`;
  const ses = sessionNow(), sesF = flt(ses);
  const sess = ses.length ? `<h3>This session <span style="opacity:.6">(${ses.length})</span></h3><div class="sesnote">Already analysed PRs reopen instantly with their review. Kept in memory until vpr exits.</div>${sesF.length ? sesF.map(sessionItem).join('') : '<div class="empty">Nothing here.</div>'}` : '';
  const filter = inbox || ses.length ? `<input type="text" name="filter" data-filter aria-label="Filter pull requests" placeholder="Filter\u2026" value="${esc(ui.inboxFilter || '')}" class="flt">` : '';
  return `<div class="inbox"><div class="ih"><h2>${drawer ? 'Pull requests' : 'Choose a pull request'}</h2><button class="btn sm" data-act="refreshInbox">Refresh</button>${drawer ? '<button class="btn sm" data-act="closeInbox">Close <span class="kbd">Esc</span></button>' : ''}</div>
    <form data-form="open"><input type="text" name="url" aria-label="Pull request URL" placeholder="Open URL… https://github.com/owner/repo/pull/123" autocomplete="off" spellcheck="false"><button class="btn primary" type="submit">Open</button></form>
    ${ui.openErr ? `<div class="errbox" role="alert">${esc(ui.openErr)}</div>` : ''}
    ${filter}${sess}
    ${(inbox && inbox.errors || []).map((e) => `<div class="errbox" style="margin-bottom:var(--sp-4)">${esc(e)}</div>`).join('')}
    ${(inbox && inbox.hints || []).map((h) => `<div class="sesnote" style="margin-bottom:var(--sp-4)">${esc(h)}</div>`).join('')}
    ${inboxLoading && !inbox ? '<div class="progmsg" style="max-width:none"><span class="spinner"></span><span>Loading your pull requests…</span></div>' : inbox ? `${sect('Needs my review', inbox.review_requested)}${sect('Opened by me', inbox.authored, { noAuthor: true })}` : '<div class="empty">Inbox unavailable.</div>'}</div>`;
}
export async function loadSession() {
  const s = await getSession();
  if (s) { setSessionData(s); renderInbox(); }
}
export async function loadInbox() {
  setInboxLoading(true); renderInbox();
  loadSession();
  try { setInbox(await getInbox()); } catch (e) { setInbox({ authored: [], review_requested: [], errors: ['Could not load inbox: ' + (e.message || e)] }); }
  setInboxLoading(false);
  if (!sessionData && Array.isArray(inbox.session)) setSessionData(inbox.session); // fallback when /api/session is unavailable; loadSession() below refreshes it
  renderInbox();
  loadSession();
}
export function renderInbox() {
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

