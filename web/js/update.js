/* App updates: a thin dismissible banner when state.update offers a newer vpr, a confirm dialog for the upgrade, and the
   Settings popover (gear icon in the header). The server decides what is on offer (GET /api/update, state.update); nothing here
   picks a download. Dismissal is remembered per version in localStorage (vpr-update-dismissed). Dev: ?mock=1&update=offer|pre|locked|fail. */
import { $, announce, toast } from './dom.js';
import { jget, postJson } from './api.js';
import { MOCK, S, bump, easyOn, qs } from './state.js';
import { captureFocus, restoreFocus } from './focus.js';
import { esc, safeUrl } from './util.js';

const RELEASES = 'https://github.com/ianwijma/visualize-prs/releases';
const U = { info: null, cfg: null, current: '', checked: false, step: 'idle', err: '', version: '', checkMsg: '', checking: false, opener: null };
let announcedFor = null;

const readDismissed = () => { try { return localStorage.getItem('vpr-update-dismissed') || ''; } catch (e) { return ''; } };
const writeDismissed = (v) => { try { localStorage.setItem('vpr-update-dismissed', v); } catch (e) { /* storage unavailable: dismissed for this page only */ } };
let dismissedNow = readDismissed();

/* ------------------------------------------------------------------ data (real server, or the dev scenario) */
const scenario = () => (MOCK ? qs.get('update') || '' : '');
function mockInfo(pre) {
  const sc = scenario();
  if (!sc || sc === 'none') return null;
  if (sc === 'pre' && !pre) return null;
  return { current: '0.5.0', latest: sc === 'pre' ? '0.6.0-rc.1' : '0.6.0', prerelease: sc === 'pre', notes_url: RELEASES + '/tag/v0.6.0', can_self_update: sc !== 'locked', reason: sc === 'locked' ? 'vpr is installed in /usr/local/bin, which you cannot write to; upgrade it the way you installed it' : undefined };
}
async function fetchInfo() {
  if (MOCK) return { update: mockInfo(!!(U.cfg && U.cfg.allow_prereleases)), config: U.cfg || { allow_prereleases: false, check_updates: true, dyslexia_mode: qs.get('easy') === '1' }, config_path: '~/.config/vpr/config.toml', checked: true, current: '0.5.0' };
  return jget('/api/update');
}
function take(j) {
  if (!j) return;
  if (j.update !== undefined) U.info = j.update;
  if (j.config) U.cfg = j.config;
  if (j.current) U.current = j.current;
  if (j.config_path) U.path = j.config_path;
  if (j.checked !== undefined) U.checked = !!j.checked;
}
// state.update / state.config (pushed with every state) are as good as a poll
let lastS = null;
function syncFromState() {
  if (!S || S === lastS || MOCK) return;
  lastS = S; // only a new state counts: a stale one must not undo what a POST just returned
  if (S.update !== undefined) U.info = S.update;
  if (S.config) U.cfg = S.config;
}

/* ------------------------------------------------------------------ rendering */
const done = () => !!(U.info && U.info.installed) || U.step === 'done';
const visible = () => U.info && (done() || U.step !== 'idle' || dismissedNow !== U.info.latest);
const preBox = (id) => `<label class="updpre"><input type="checkbox" id="${id}" data-upd="pre"${U.cfg && U.cfg.allow_prereleases ? ' checked' : ''}> Include pre-releases</label>`;
const handCmd = '<code>vpr upgrade</code>';

function barHtml() {
  const i = U.info;
  const notes = `<a class="lnk" href="${esc(safeUrl(i.notes_url))}" target="_blank" rel="noopener noreferrer">What's new</a>`;
  if (done()) return `<div class="banner watch updbar" role="region" aria-label="vpr update"><div class="grow"><b>Upgraded to ${esc(i.installed || U.version || i.latest)}.</b> Restart vpr to use it.<small>Stop vpr (Ctrl+C in its terminal) and start it again; your notes and reviewed marks in the browser are kept.</small></div>${notes}</div>`;
  if (U.step === 'running') return `<div class="banner watch updbar" role="region" aria-label="vpr update"><span class="spinner"></span><div class="grow">Upgrading to ${esc(i.latest)}…<small>Downloading, checking the checksum and installing. This takes a few seconds.</small></div></div>`;
  if (U.step === 'error') return `<div class="banner error updbar" role="region" aria-label="vpr update"><div class="grow"><b>The upgrade did not work.</b><small style="color:var(--text);white-space:pre-wrap">${esc(U.err)}</small><small>Nothing was changed. To do it by hand: run ${handCmd} in a terminal, or download ${esc(i.latest)} from <a class="lnk" href="${esc(safeUrl(i.notes_url))}" target="_blank" rel="noopener noreferrer">the release page</a>.</small></div><button class="btn" id="upd-retry" data-upd="open">Try again</button><button class="btn ghost" id="upd-back" data-upd="back">Dismiss</button></div>`;
  const pre = i.prerelease ? ' <span class="chip warn">pre-release</span>' : '';
  const right = i.can_self_update
    ? `<button class="btn primary" id="upd-go" data-upd="open">Upgrade</button>`
    : `<a class="btn primary" id="upd-get" href="${esc(safeUrl(i.notes_url))}" target="_blank" rel="noopener noreferrer">Get ${esc(i.latest)}</a>`;
  const why = i.can_self_update ? '' : `<small>${esc(i.reason || 'vpr cannot replace itself here.')}</small>`;
  return `<div class="banner watch updbar" role="region" aria-label="vpr update"><div class="grow">vpr ${esc(i.latest)} is available (you have ${esc(i.current)})${pre}${why}</div>${notes}${preBox('upd-pre')}${right}<button class="btn ghost icon" id="upd-dismiss" data-upd="dismiss" title="Dismiss until the next version" aria-label="Dismiss the update notice">×</button></div>`;
}

function dialogHtml() {
  const i = U.info;
  return `<div class="updscrim"></div><div class="updbox" role="dialog" aria-modal="true" aria-labelledby="upd-title" aria-describedby="upd-desc">
    <h2 id="upd-title">Upgrade vpr to ${esc(i.latest)}?</h2>
    <div id="upd-desc"><ul>
      <li>The new version is downloaded from GitHub, its checksum is verified, and it <b>replaces the installed program</b>.</li>
      <li>Cached AI results are cleared, so reopening a PR will run (and cost) the analysis again.</li>
      <li>Your notes and reviewed marks in this browser are kept.</li>
      <li>vpr must be restarted to use the new version.</li></ul></div>
    <div class="updact"><button class="btn" id="upd-cancel" data-upd="cancel">Cancel</button><button class="btn primary" id="upd-confirm" data-upd="confirm">Upgrade and replace</button></div></div>`;
}

export function renderUpdate() {
  syncFromState();
  const bar = $('updatebar'), dlg = $('updlg');
  if (!bar || !dlg) return;
  const show = visible();
  const key = show ? [U.info.latest, U.info.current, U.info.installed, U.info.can_self_update, U.info.reason, U.info.prerelease, U.step, U.err, U.cfg && U.cfg.allow_prereleases].join('|') : '';
  if (bar._k !== key) {
    const fd = captureFocus();
    bar._k = key;
    bar.innerHTML = show ? barHtml() : '';
    restoreFocus(fd);
    if (show && announcedFor !== U.info.latest + U.step) { announcedFor = U.info.latest + U.step; announce(U.step === 'idle' ? `vpr ${U.info.latest} is available, you have ${U.info.current}` : done() ? `Upgraded to ${U.info.latest}. Restart vpr to use it.` : U.step === 'error' ? 'The upgrade did not work: ' + U.err : ''); }
  }
  const wantDlg = show && U.step === 'confirm';
  if (wantDlg && dlg.hidden) { dlg.hidden = false; dlg.innerHTML = dialogHtml(); $('app').inert = true; setTimeout(() => { const c = $('upd-cancel'); if (c) c.focus(); }, 0); }
  else if (!wantDlg && !dlg.hidden) closeDialog();
}
function closeDialog() {
  const dlg = $('updlg');
  dlg.hidden = true; dlg.innerHTML = ''; $('app').inert = false;
  const o = U.opener; U.opener = null;
  setTimeout(() => { const t = (o && document.contains(o) && o) || $('upd-go') || $('upd-retry'); if (t) t.focus(); }, 0);
}

/* The settings popover (gear icon in the header): every key of config.toml as a checkbox, plus the version and update check. */
export function settingsPopHtml() {
  const i = U.info, c = U.cfg || (S && S.config) || {};
  const msg = U.checkMsg || (i && !done() ? `vpr ${i.latest} is available.` : '');
  const opt = (id, key, on, title, hint) => `<label class="setrow"><input type="checkbox" id="${id}" data-upd="${key}"${on ? ' checked' : ''}><span><b>${title}</b><small>${hint}</small></span></label>`;
  return `<div class="ph"><b>Settings</b><span class="grow"></span><button class="btn sm ghost" data-act="closePop">Close <span class="kbd">Esc</span></button></div>
    <div class="setlist">
      ${opt('easy-read', 'easy', easyOn(), 'Dyslexia mode', 'Less text, plainer words, easier layout. Re-analyze to rewrite text already shown.')}
      ${opt('set-check', 'chk', c.check_updates !== false, 'Check for updates', 'Looks for a newer vpr when it starts.')}
      ${opt('upd-pre2', 'pre', !!c.allow_prereleases, 'Include pre-releases', 'Also offer release candidates.')}
    </div>
    <div class="updrow setver"><span>vpr ${esc(U.current || (i && i.current) || '')}</span><button class="btn sm" id="upd-check" data-upd="check"${U.checking ? ' disabled' : ''}>${U.checking ? 'Checking…' : 'Check now'}</button><a class="lnk" href="${RELEASES}" target="_blank" rel="noopener noreferrer">All releases</a></div>
    ${msg ? `<div class="chint" role="status">${esc(msg)}${i && !done() ? ` <a class="lnk" href="${esc(safeUrl(i.notes_url))}" target="_blank" rel="noopener noreferrer">What's new</a>` : ''}</div>` : ''}
    ${U.path ? `<div class="chint setpath">Saved in <code>${esc(U.path)}</code></div>` : ''}`;
}

/* ------------------------------------------------------------------ actions */
async function install() {
  U.step = 'running'; U.err = ''; render();
  try {
    let r;
    if (MOCK) { await new Promise((ok) => setTimeout(ok, 1600)); if (scenario() === 'fail') throw new Error('checksum mismatch for vpr-0.6.0-x86_64-unknown-linux-musl.tar.gz (expected 3f2a…, got 91bc…); nothing was installed'); r = { version: U.info.latest }; }
    else r = await postJson('/api/update', {});
    U.version = r.version || U.info.latest;
    U.step = 'done';
    if (U.info) U.info = { ...U.info, installed: U.version, latest: U.version };
  } catch (e) { U.step = 'error'; U.err = e.message || String(e); }
  render();
}
async function setPre(on) {
  try {
    if (MOCK) { U.cfg = { ...(U.cfg || {}), allow_prereleases: on }; U.info = mockInfo(on); }
    else take(await postJson('/api/config', { allow_prereleases: on }));
    if (U.info === undefined) U.info = null;
  } catch (e) { toast('Could not save the setting: ' + (e.message || e), true); }
  render();
}
async function setCheck(on) {
  try {
    if (MOCK) U.cfg = { ...(U.cfg || {}), check_updates: on };
    else take(await postJson('/api/config', { check_updates: on }));
  } catch (e) { toast('Could not save the setting: ' + (e.message || e), true); }
  render();
}
async function setEasy(on) {
  try {
    if (MOCK) { U.cfg = { ...(U.cfg || {}), dyslexia_mode: on }; const { mock } = await import('./mock.js'); mock.easy = on; }
    else take(await postJson('/api/config', { dyslexia_mode: on }));
    if (S) { S.config = { ...(S.config || {}), dyslexia_mode: on }; S._sig = String(S._sig || '') + '|e' + on; } // the layout changes at once; the next state carries the same value
  } catch (e) { toast('Could not save the setting: ' + (e.message || e), true); }
  render();
}
async function checkNow() {
  U.checking = true; U.checkMsg = ''; render();
  try {
    if (MOCK) { await new Promise((ok) => setTimeout(ok, 500)); }
    else take(await postJson('/api/update/check', {}));
    if (MOCK) U.info = mockInfo(!!(U.cfg && U.cfg.allow_prereleases));
    U.checkMsg = U.info ? `vpr ${U.info.latest} is available.` : `You have the newest version${U.current ? ' (' + U.current + ')' : ''}.`;
    if (U.info && dismissedNow === U.info.latest) { dismissedNow = ''; writeDismissed(''); } // asking is a reason to show it again
  } catch (e) { U.checkMsg = e.message || 'Could not check.'; }
  U.checking = false; render();
}
function render() { renderUpdate(); if (S) bump(); }

document.addEventListener('click', (e) => {
  const t = e.target.closest && e.target.closest('[data-upd]');
  if (!t || t.tagName === 'INPUT') return;
  switch (t.dataset.upd) {
    case 'open': U.opener = t; U.step = 'confirm'; U.err = ''; render(); break;
    case 'cancel': U.step = 'idle'; render(); break;
    case 'confirm': install(); break;
    case 'back': U.step = 'idle'; render(); break;
    case 'dismiss': if (U.info) { dismissedNow = U.info.latest; writeDismissed(dismissedNow); } render(); break;
    case 'check': checkNow(); break;
    default: break;
  }
});
document.addEventListener('change', (e) => { const t = e.target; if (!t || !t.dataset) return; if (t.dataset.upd === 'pre') setPre(!!t.checked); else if (t.dataset.upd === 'chk') setCheck(!!t.checked); else if (t.dataset.upd === 'easy') setEasy(!!t.checked); });
// the confirm dialog owns the keyboard: Esc cancels, Tab stays inside, no page shortcuts fire behind it
document.addEventListener('keydown', (e) => {
  const dlg = $('updlg');
  if (!dlg || dlg.hidden) return;
  if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); U.step = 'idle'; render(); return; }
  if (e.key === 'Tab') {
    const f = [...dlg.querySelectorAll('button')], a = document.activeElement, i = f.indexOf(a);
    if (!f.length) return;
    e.preventDefault();
    f[(i + (e.shiftKey ? -1 : 1) + f.length) % f.length].focus();
    return;
  }
  e.stopPropagation(); // single-key shortcuts must not act on the page behind
}, true);

/* ------------------------------------------------------------------ boot: poll a few times while the server's background check runs, then rarely */
export function startUpdates() {
  let tries = 0;
  const tick = async () => {
    try { take(await fetchInfo()); } catch (e) { /* older backend or server down: no banner */ }
    render();
    tries++;
    setTimeout(tick, U.checked || tries >= 12 ? 30 * 60 * 1000 : 3000);
  };
  tick();
}
