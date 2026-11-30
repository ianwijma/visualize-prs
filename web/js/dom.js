/* DOM helpers: element lookup, sanitized markdown, toasts, clipboard. */
import { esc, ic, resolveRel } from './util.js';

/* ------------------------------------------------------------------ helpers */
export const $ = (id) => document.getElementById(id);
export const cv = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
export const PURIFY = {
  USE_PROFILES: { html: true }, // no svg / mathml
  FORBID_TAGS: ['style', 'form', 'input', 'button', 'textarea', 'select', 'option', 'iframe', 'frame', 'frameset', 'object', 'embed', 'video', 'audio', 'source', 'track', 'picture', 'dialog', 'link', 'meta', 'base'],
  FORBID_ATTR: ['style', 'id', 'name', 'class', 'popover', 'autofocus', 'contenteditable', 'tabindex', 'accesskey', 'srcset', 'form', 'formaction'],
  ALLOW_DATA_ATTR: false, // data-act / data-url would otherwise let untrusted markdown drive our delegated click handler
  SANITIZE_NAMED_PROPS: true,
  ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|#)/i,
  RETURN_DOM_FRAGMENT: true,
};
if (typeof window !== 'undefined' && window.DOMPurify) {
  DOMPurify.addHook('afterSanitizeAttributes', (n) => {
    if (n.tagName === 'A') {
      const h = n.getAttribute('href') || '';
      if (/^(https?:|mailto:)/i.test(h)) { n.setAttribute('target', '_blank'); n.setAttribute('rel', 'noopener noreferrer'); }
      else if (!h.startsWith('#')) n.removeAttribute('href');
    }
  });
}
// CSP is img-src 'self' data: so remote images cannot load: show them as a link instead
// relative links / images -> in-PR file link (#vprf:path#anchor, turned into data-act after sanitizing) or a blob permalink.
// lc = { base, has(path), blob(path) } from state.linkCtx(); without it relative links stay inert.
export function relinkHtml(html, lc) {
  if (!lc) return html;
  const t = document.createElement('template'); t.innerHTML = html;
  t.content.querySelectorAll('a[href], img[src]').forEach((n) => {
    const isA = n.tagName === 'A', attr = isA ? 'href' : 'src', v = n.getAttribute(attr) || '';
    if (v.startsWith('#')) return;
    const r = resolveRel(lc.base, v);
    if (!r) return;
    if (isA && r.path && lc.has(r.path)) n.setAttribute('href', '#vprf:' + encodeURIComponent(r.path) + (r.anchor ? '#' + encodeURIComponent(r.anchor) : ''));
    else if (isA && !r.path) n.setAttribute('href', '#vprf:#' + encodeURIComponent(r.anchor));
    else { const u = r.path ? lc.blob(r.path) + (isA && r.anchor ? '#' + encodeURIComponent(r.anchor) : '') : ''; if (u) n.setAttribute(attr, u); else n.removeAttribute(attr); }
  });
  return t.innerHTML;
}
const LCTX_SAFE = /^#vprf:([^#]*)(?:#(.*))?$/;
export function noRemoteImages(frag, lc) {
  if (lc) frag.querySelectorAll('a[href^="#"]').forEach((a) => {
    const h = a.getAttribute('href'), m = LCTX_SAFE.exec(h);
    const path = m ? decodeURIComponent(m[1] || '') : '', anchor = m ? decodeURIComponent(m[2] || '') : decodeURIComponent(h.slice(1));
    a.setAttribute('href', '#'); a.setAttribute('data-act', 'mdLink'); a.setAttribute('data-path', path); a.setAttribute('data-anchor', anchor);
  });
  frag.querySelectorAll('img').forEach((img) => {
    const alt = (img.getAttribute('alt') || '').trim(), src = img.getAttribute('src') || '';
    const label = '[image' + (alt ? ': ' + alt : '') + ']';
    let el;
    if (/^https?:\/\//i.test(src)) { el = document.createElement('a'); el.setAttribute('href', src); el.setAttribute('target', '_blank'); el.setAttribute('rel', 'noopener noreferrer'); }
    else el = document.createElement('span');
    el.className = 'imglnk';
    const tpl = document.createElement('template'); tpl.innerHTML = ic('image');
    el.appendChild(tpl.content.firstChild); el.appendChild(document.createTextNode(label));
    img.replaceWith(el);
  });
}
export function md(t, lc) {
  if (!t) return '';
  try {
    const frag = DOMPurify.sanitize(relinkHtml(marked.parse(String(t), { gfm: true, breaks: false }), lc), PURIFY);
    noRemoteImages(frag, lc);
    const d = document.createElement('div'); d.appendChild(frag);
    return d.innerHTML;
  } catch (e) { return '<p>' + esc(t) + '</p>'; }
}
// inline markdown (code spans, bold, links) for one-line AI text; same sanitizer as md()
export function mdi(t) {
  if (!t) return '';
  try {
    const frag = DOMPurify.sanitize(marked.parseInline(String(t), { gfm: true }), PURIFY);
    noRemoteImages(frag);
    const d = document.createElement('span'); d.appendChild(frag);
    return d.innerHTML;
  } catch (e) { return esc(t); }
}
// one permanent polite live region (#live in index.html): progress milestones, answers, new commits, toasts
let liveT = null;
export function announce(msg) {
  const el = typeof document !== 'undefined' && $('live');
  if (!el || !msg) return;
  el.textContent = '';
  clearTimeout(liveT);
  liveT = setTimeout(() => { el.textContent = String(msg); }, 60); // clear first so an identical message is announced again
}
export function toast(msg, err) {
  announce(msg);
  const box = $('toasts');
  const last = box.lastElementChild;
  if (last && last.textContent === msg && last.classList.contains('err') === !!err) { clearTimeout(last._t); last._t = setTimeout(() => last.remove(), err ? 6000 : 2200); return; } // identical consecutive: refresh, don't stack
  const el = document.createElement('div');
  el.className = 'toast' + (err ? ' err' : '');
    el.textContent = msg;
  box.appendChild(el);
  while (box.children.length > 2) box.firstElementChild.remove();
  el._t = setTimeout(() => el.remove(), err ? 6000 : 2200);
}
export function copyText(t) {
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
/* ------------------------------------------------------------------ rendering: header etc. */
export function setHtml(el, key, fn) { if (el._k === key) return false; el._k = key; el.innerHTML = fn(); return true; }

