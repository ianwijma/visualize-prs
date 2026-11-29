/* DOM helpers: element lookup, sanitized markdown, toasts, clipboard. */
import { esc, ic } from './util.js';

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
export function noRemoteImages(frag) {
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
export function md(t) {
  if (!t) return '';
  try {
    const frag = DOMPurify.sanitize(marked.parse(String(t), { gfm: true, breaks: false }), PURIFY);
    noRemoteImages(frag);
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
export function toast(msg, err) {
  const box = $('toasts');
  const last = box.lastElementChild;
  if (last && last.textContent === msg && last.classList.contains('err') === !!err) { clearTimeout(last._t); last._t = setTimeout(() => last.remove(), err ? 6000 : 2200); return; } // identical consecutive: refresh, don't stack
  const el = document.createElement('div');
  el.className = 'toast' + (err ? ' err' : '');
  el.setAttribute('role', err ? 'alert' : 'status');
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

