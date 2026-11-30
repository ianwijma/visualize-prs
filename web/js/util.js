/* Pure helpers: no DOM, no state (importable from node for tests). */

export const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export const basename = (p) => p.split('/').pop();
export const safeUrl = (u) => (/^https?:\/\//i.test(String(u || '').trim()) ? String(u).trim() : '#'); // never emit javascript:/data: hrefs
export const THEMES = ['', 'light', 'dark'];
export const okTheme = (t) => (THEMES.includes(t) ? t : '');
export const STALE_MSG = 'This PR is no longer active in vpr (another PR was opened). Reload the page.';
export const crGlyph = '<span class="cr" title="carriage return (CRLF line ending)">\u240d</span>';
export const lineText = (l) => { const t = String(l.text ?? ''); return l.cr && !t.endsWith('\r') ? t + '\r' : t; }; // CR kept in the text or flagged as cr:true
export const escLine = (t) => esc(t).replace(/\r/g, crGlyph);
export const BOT_RE = /(\[bot\]|-bot|bot)$|codspeed|^(github-actions|renovate|coderabbitai|vercel|netlify|codecov|sonarcloud|sonarqubecloud|snyk-bot|linear)$/i;
export const isBot = (a) => BOT_RE.test(String(a || '').trim());
export const stripMd = (t) => String(t || '').replace(/```[\s\S]*?```/g, ' ').replace(/<[^>]+>/g, ' ').replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+\.)\s+/gm, '').replace(/(\*\*|__|~~|[*_`])/g, '').replace(/\s+/g, ' ').trim();
export const dirname = (p) => (p.includes('/') ? p.slice(0, p.lastIndexOf('/')) : '');
// AI text that is only a placeholder counts as absent (never shown)
export const aiText = (t) => { t = String(t || '').trim(); return /^\(?no summary\)?\.?$/i.test(t) || /^\(?analysis unavailable/i.test(t) ? '' : t; };
export const num = (x) => (Number.isFinite(+x) ? +x : 0);
export const fmtN = (n) => ((n = num(n)) >= 999500 ? (n / 1e6).toFixed(1).replace(/\.0$/, '') + 'M' : n >= 10000 ? (n / 1000).toFixed(0) + 'k' : n >= 1000 ? (n / 1000).toFixed(1) + 'k' : String(n));
export const KINDS = ['code', 'test', 'docs', 'config', 'asset', 'generated', 'other'];
export const REL_KINDS = ['imports', 'calls', 'tests', 'configures', 'documents', 'renames', 'related'];
export const SHAPES = { code: 'ellipse', test: 'round-diamond', docs: 'round-rectangle', config: 'hexagon', asset: 'round-triangle', generated: 'octagon', other: 'barrel' };
export const SEV = ['critical', 'major', 'minor', 'nit'];
export const ic = (n, cls) => `<svg class="ic${cls ? ' ' + cls : ''}" aria-hidden="true"><use href="#i-${n}"/></svg>`; // sprite lives in index.html
export const AGENT_NAME = { claude: 'Claude', codex: 'Codex' };
export const agName = (id) => AGENT_NAME[id] || String(id);
export const agCls = (id) => 'ag-' + String(id).replace(/[^a-z0-9_-]/gi, '');
export const worstSev = (fl) => SEV.find((s) => (fl || []).some((f) => f.severity === s)) || null;
export const stripTicks = (t) => String(t || '').replace(/`/g, '');
export const RB = 'role="button" tabindex="0"'; // clickable non-button rows: focusable, Enter/Space activates (global keydown)

export function ago(iso) {
  if (!iso) return '';
  const t = Date.parse(iso);
  if (isNaN(t)) return '';
  const s = Math.max(0, (Date.now() - t) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return Math.floor(s / 60) + 'm ago';
  if (s < 86400) return Math.floor(s / 3600) + 'h ago';
  if (s < 2592000) return Math.floor(s / 86400) + 'd ago';
  if (s < 31536000) return Math.floor(s / 2592000) + 'mo ago';
  return Math.floor(s / 31536000) + 'y ago';
}
export function dt(iso) { const d = new Date(iso); return isNaN(d) ? '' : d.toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }); }

export function guessKind(p) {
  const l = p.toLowerCase();
  if (/(^|\/)(tests?|__tests__|spec|e2e)\//.test(l) || /\.(test|spec)\.[a-z]+$/.test(l)) return 'test';
  if (/\.(md|mdx|rst|txt|adoc)$/.test(l)) return 'docs';
  if (/(package-lock\.json|yarn\.lock|cargo\.lock|pnpm-lock\.yaml|\.min\.js)$/.test(l)) return 'generated';
  if (/\.(png|jpe?g|gif|svg|ico|webp|pdf|woff2?)$/.test(l)) return 'asset';
  if (/\.(ya?ml|json|toml|ini|cfg|env|conf)$/.test(l) || /(^|\/)(dockerfile|makefile|\.github)/.test(l)) return 'config';
  return 'code';
}
export const topDir = (p) => (p.includes('/') ? p.split('/')[0] : '(root)');

/* ------------------------------------------------------------------ pure helpers (no DOM, no state) */
export function hashStr(t) { let h = 5381; t = String(t); for (let i = 0; i < t.length; i++) h = ((h * 33) ^ t.charCodeAt(i)) >>> 0; return h; }
// Line span of every marked block token inside `src` (1-based, inclusive). Tokens are located by searching their `raw` from a running
// offset: marked drops some source from the token list (reference-link definitions `[x]: url`), so counting newlines of the tokens alone drifts.
export function blockLines(src, toks) {
  const hay = String(src).replace(/^( *)(\t+)/gm, (_, a, t) => a + '    '.repeat(t.length)); // marked expands leading tabs before lexing
  const out = []; let off = 0, line = 1, at = 0; // at: offset up to which `line` has been counted
  for (const tok of toks) {
    const raw = String(tok.raw || '');
    let idx = hay.indexOf(raw, off);
    if (idx < 0 || !raw) idx = off;
    for (let i = hay.indexOf('\n', at); i >= 0 && i < idx; i = hay.indexOf('\n', i + 1)) { line++; at = i + 1; }
    at = Math.max(at, idx);
    const body = raw.replace(/\n+$/, ''); // trailing blank lines belong to the gap, not to the block
    out.push({ tok, start: line, end: line + (body.match(/\n/g) || []).length });
    off = idx + raw.length;
  }
  return out;
}
// shortest unique trailing path suffix for every path (basename when unique)
export function shortNames(paths) {
  const short = new Map(), by = new Map();
  paths.forEach((p) => { const b = basename(p); if (!by.has(b)) by.set(b, []); by.get(b).push(p); });
  by.forEach((ps, b) => {
    if (ps.length === 1) { short.set(ps[0], b); return; }
    ps.forEach((p) => { const seg = p.split('/'); let k = 1; while (k < seg.length && ps.some((q) => q !== p && q.split('/').slice(-k).join('/') === seg.slice(-k).join('/'))) k++; short.set(p, seg.slice(-k).join('/')); });
  });
  return short;
}

// requests are pinned to the PR this client shows; the server answers 404/409 when another PR has become active
export const normUrl = (u) => String(u || '').trim().replace(/\/+$/, '').toLowerCase();
export function fmtMin(x) { return x < 0.5 ? '<1 min' : x < 90 ? '~' + Math.max(1, Math.round(x)) + ' min' : '~' + (x / 60).toFixed(1) + ' h'; }
export const clip = (t, n) => (t.length > n ? t.slice(0, n - 1).trimEnd() + '…' : t);

export const arcDist = (a, b) => (a && b ? Math.hypot(b.x - a.x, b.y - a.y) * 0.22 : 0);
// notes as a markdown checklist in review order, ready to paste into a GitHub review (links to the exact line when we know the head sha)
export const codeSpan = (t) => { t = String(t).replace(/\s+/g, ' ').trim(); const fence = t.includes('`') ? '``' : '`'; return fence + (t.startsWith('`') || t.endsWith('`') ? ' ' + t + ' ' : t) + fence; };
// ctx = { repo: 'owner/name' | null, pr: { head_sha, base_sha, base } | null, bitbucket: bool }
// ctx.repo = the PR's repository (base side), ctx.headRepo = the repository holding the head commit (a fork); both 'owner/name'
export function noteRef(n, ctx) {
  const old = n.side === 'o', pr = ctx.pr;
  const range = n.end_line && n.end_line > n.line ? n.end_line : 0;
  const label = n.line ? `${n.path}:L${n.line}${range ? '-L' + range : ''}${old ? ' (old)' : ''}` : n.path;
  const repo = old ? ctx.repo : (ctx.headRepo || ctx.repo), ref = old ? (pr && (pr.base_sha || pr.base)) : (pr && pr.head_sha);
  let url = null;
  if (repo && ref) {
    const r = old && !(pr && pr.base_sha) ? ref.split('/').map(encodeURIComponent).join('/') : ref; // a branch name may contain '/'
    const p = n.path.split('/').map(encodeURIComponent).join('/');
    // Bitbucket: .../src/<sha>/<path>#lines-A:B ; GitHub: .../blob/<sha>/<path>#LA-LB
    url = ctx.bitbucket
      ? `https://bitbucket.org/${repo}/src/${r}/${p}${n.line ? '#lines-' + n.line + (range ? ':' + range : '') : ''}`
      : `https://github.com/${repo}/blob/${r}/${p}${n.line ? '#L' + n.line + (range ? '-L' + range : '') : ''}`;
  }
  return url ? `[${codeSpan(label)}](${url})` : codeSpan(label);
}
// small note under the AI review heading when fetching the head files for the reviewers mostly or partly failed; '' when fine
export function reviewContextNote(rc) {
  if (!rc || !(rc.failed > 0)) return '';
  const total = num(rc.fetched) + num(rc.failed);
  return `Reviewers could read ${num(rc.fetched)} of ${total} head files in full${rc.reason ? ' (' + rc.reason + ')' : ''}; findings that depend on code outside the diff may be missing.`;
}
export function notesToMarkdown(notes, ctx) {
  return notes.map((n) => {
    const quote = n.quote && n.quote.trim() ? ' \u2014 ' + codeSpan(n.quote.trim().slice(0, 120)) : '';
    const txt = String(n.text || '').trim();
    const body = (ctx.bitbucket ? txt.replace(/^(\s*`{3,})suggestion[ \t]*$/gm, '$1') : txt).split('\n').map((l) => (l ? '  ' + l : '')).join('\n');
    return `- ${noteRef(n, ctx)}${n.commit ? ` (commit ${n.commit.slice(0, 7)})` : ''}${quote}\n${body}`;
  }).join('\n\n') + '\n';
}
// text for the clipboard / notes
export function fenceFor(t) { let n = 3; (String(t).match(/`{3,}/g) || []).forEach((x) => { n = Math.max(n, x.length + 1); }); return '`'.repeat(n); }
export function sugBlockFor(g, bb) { // GitHub: a ```suggestion block (empty replacement deletes the lines); Bitbucket has no suggestions: plain fenced code
  const r = String(g.replacement ?? '').replace(/\r?\n$/, '');
  const f = fenceFor(r);
  return f + (bb ? '' : 'suggestion') + '\n' + (r === '' ? '' : r + '\n') + f;
}
export const lineRef = (path, a, b) => (a ? `${path}:L${a}${b && b > a ? '-L' + b : ''}` : path);
export const fmtDur = (ms) => { const t = Math.max(0, Math.round(num(ms) / 1000)); return t < 60 ? t + 's' : Math.floor(t / 60) + 'm ' + String(t % 60).padStart(2, '0') + 's'; };
/* ------------------------------------------------------------------ rendering: diff view */
export function ixPair(a, b) {
  let p = 0; const n = Math.min(a.length, b.length);
  while (p < n && a[p] === b[p]) p++;
  let q = 0;
  while (q < n - p && a[a.length - 1 - q] === b[b.length - 1 - q]) q++;
  if (p + q === 0 || (p + q < 4 && Math.max(a.length, b.length) > 30)) return null;
  const w = (t) => {
    const mid = t.slice(p, t.length - q);
    const core = mid.trim();
    if (!core) return escLine(t.slice(0, p)) + (mid ? `<mark class="ix">${escLine(mid)}</mark>` : '') + escLine(t.slice(t.length - q));
    const lead = mid.slice(0, mid.indexOf(core)), trail = mid.slice(mid.indexOf(core) + core.length);
    return escLine(t.slice(0, p) + lead) + `<mark class="ix">${escLine(core)}</mark>` + escLine(trail + t.slice(t.length - q));
  };
  return [w(a), w(b)];
}
export function ixMap(lines) {
  const out = new Map();
  for (let i = 0; i < lines.length;) {
    if (lines[i].kind !== 'del') { i++; continue; }
    let j = i; while (j < lines.length && lines[j].kind === 'del') j++;
    let k = j; while (k < lines.length && lines[k].kind === 'add') k++;
    const nd = j - i, na = k - j;
    if (na) for (let t = 0; t < Math.min(nd, na); t++) { const r = ixPair(lineText(lines[i + t]), lineText(lines[j + t])); if (r) { out.set(lines[i + t], r[0]); out.set(lines[j + t], r[1]); } }
    i = k;
  }
  return out;
}
/* ------------------------------------------------------------------ inbox / landing */
// a file the host left out of its diff: 0/0 counts mean unknown, not zero
export const statUnknown = (f) => !!(f && f.truncated && !num(f.additions) && !num(f.deletions));
export const linesOf = (p) => num(p.additions) + num(p.deletions);
export const nFiles = (p) => (p.changed_files != null ? num(p.changed_files) : p.files != null && p.files > 0 ? num(p.files) : null);

// resolve a markdown link target against the file it appears in; -> {path, anchor} (repo-relative) or null (external, scheme, or escapes the repo root)
export function resolveRel(base, href) {
  let h = String(href || '').trim();
  if (!h || /^[a-z][a-z0-9+.-]*:/i.test(h) || h.startsWith('//')) return null;
  let anchor = '';
  const hi = h.indexOf('#'); if (hi >= 0) { anchor = h.slice(hi + 1); h = h.slice(0, hi); }
  const qi = h.indexOf('?'); if (qi >= 0) h = h.slice(0, qi);
  try { h = decodeURIComponent(h); anchor = decodeURIComponent(anchor); } catch (e) { /* keep raw */ }
  if (!h) return { path: '', anchor };
  const parts = h.startsWith('/') ? [] : String(base || '').split('/').slice(0, -1);
  for (const seg of h.split('/')) {
    if (seg === '' || seg === '.') continue;
    if (seg === '..') { if (!parts.length) return null; parts.pop(); } else parts.push(seg);
  }
  return { path: parts.join('/'), anchor };
}
// GitHub / Bitbucket permalink to a file at a commit; '' when the PR url is not understood
// headRepo ('owner/name', optional): the repository holding the head commit, which differs from the PR's for a fork PR
export function blobUrl(prUrl, provider, sha, path, headRepo) {
  const m = /^(https?:\/\/[^/]+)\/([^/]+)\/([^/]+)\//i.exec(String(prUrl || ''));
  if (!m || !sha) return '';
  const enc = String(path).split('/').map(encodeURIComponent).join('/');
  const h = /^([^/\s]+)\/([^/\s]+)$/.exec(String(headRepo || ''));
  const [o, r] = h ? [h[1], h[2]] : [m[2], m[3]];
  return provider === 'bitbucket' ? `https://bitbucket.org/${o}/${r}/src/${sha}/${enc}` : `${m[1]}/${o}/${r}/blob/${sha}/${enc}`;
}
// heading text -> GitHub-style anchor slug
export function slugify(t) { return String(t).trim().toLowerCase().replace(/[^\p{L}\p{N}\s_-]/gu, '').replace(/\s/g, '-'); }
// "≈$0.25–0.45" for a point estimate (-40% / +30%); a single figure when both ends round alike
export function costRange(c) {
  const lo = (c * 0.6).toFixed(2), hi = (c * 1.3).toFixed(2);
  return lo === hi ? '≈$' + lo : `≈$${lo}–${hi}`;
}
// count + noun with a regular plural: plural(1,'file') -> "1 file", plural(2,'file') -> "2 files"
export function plural(n, word, pl) { return `${n} ${+n === 1 ? word : pl || word + 's'}`; }

/* ------------------------------------------------------------------ batch: posting by hand, persistence, counts, labels */
// SHA-256 (sync, no crypto.subtle needed): GitHub's "Files changed" anchors are diff-<sha256 hex of the path>
const SHA_PR = []; for (let n = 2; SHA_PR.length < 64; n++) { if (SHA_PR.every((p) => n % p)) SHA_PR.push(n); }
const SHA_K = SHA_PR.map((p) => Math.floor((Math.cbrt(p) % 1) * 4294967296));
const SHA_H = SHA_PR.slice(0, 8).map((p) => Math.floor((Math.sqrt(p) % 1) * 4294967296));
const ror = (x, n) => (x >>> n) | (x << (32 - n));
export function sha256Hex(str) {
  const bytes = new TextEncoder().encode(String(str));
  const l = bytes.length, nb = Math.ceil((l + 9) / 64) * 64;
  const buf = new Uint8Array(nb); buf.set(bytes); buf[l] = 0x80;
  const dv = new DataView(buf.buffer);
  dv.setUint32(nb - 8, Math.floor((l * 8) / 4294967296)); dv.setUint32(nb - 4, (l * 8) >>> 0);
  const H = SHA_H.slice(), w = new Uint32Array(64);
  for (let o = 0; o < nb; o += 64) {
    for (let i = 0; i < 16; i++) w[i] = dv.getUint32(o + i * 4);
    for (let i = 16; i < 64; i++) {
      const a = w[i - 15], b = w[i - 2];
      w[i] = (w[i - 16] + (ror(a, 7) ^ ror(a, 18) ^ (a >>> 3)) + w[i - 7] + (ror(b, 17) ^ ror(b, 19) ^ (b >>> 10))) >>> 0;
    }
    let [a, b, c, d, e, f, g, h] = H;
    for (let i = 0; i < 64; i++) {
      const t1 = (h + (ror(e, 6) ^ ror(e, 11) ^ ror(e, 25)) + ((e & f) ^ (~e & g)) + SHA_K[i] + w[i]) >>> 0;
      const t2 = ((ror(a, 2) ^ ror(a, 13) ^ ror(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
    }
    [a, b, c, d, e, f, g, h].forEach((x, i) => { H[i] = (H[i] + x) >>> 0; });
  }
  return H.map((x) => x.toString(16).padStart(8, '0')).join('');
}
// PR url without a view suffix / query / fragment (…/pull/12 or …/pull-requests/12)
export const prBase = (u) => String(u || '').trim().replace(/[?#].*$/, '').replace(/\/+$/, '').replace(/\/(files|commits|diff|overview)$/i, '');
// the PR's changed-files view at a note's file and line.
// GitHub: <pr>/files#diff-<sha256(path)>R<line> (L<line> = old side, R<a>-R<b> a range). Bitbucket Cloud: <pr>/diff#chg-<path> for the file and
// #L<path>T<line> / #L<path>F<line> (to / from side) for a line; the line form could not be verified without a Bitbucket login, the file form is the fallback.
export function noteLineUrl(n, ctx) {
  const base = prBase(ctx.prUrl);
  if (!base || !n || !n.path) return '';
  const old = n.side === 'o';
  if (ctx.bitbucket) {
    const p = encodeURI(n.path);
    return n.line ? `${base}/diff#L${p}${old ? 'F' : 'T'}${n.line}` : `${base}/diff#chg-${p}`;
  }
  const s = old ? 'L' : 'R';
  const range = n.end_line && n.end_line > n.line ? `-${s}${n.end_line}` : '';
  return `${base}/files#diff-${sha256Hex(n.path)}${n.line ? s + n.line + range : ''}`;
}
// text that goes to the clipboard for one note (Bitbucket has no suggestion blocks)
export const noteCopyText = (n, bb) => { const t = String(n.text || '').trim(); return bb ? t.replace(/^(\s*`{3,})suggestion[ \t]*$/gm, '$1') : t; };

// per-PR progress in localStorage: notes, reviewed marks, dismissed findings, pattern-reviewed marks
export const PROG_PREFIX = 'vpr-progress:';
export const progressKey = (url) => PROG_PREFIX + normUrl(url);
export function packProgress(p) {
  return JSON.stringify({ v: 1, head: p.head || null, notes: p.notes || [], reviewed: [...(p.reviewed || [])].sort(), dismissed: [...(p.dismissed || [])].sort(), patDone: [...(p.patDone || [])].sort() });
}
const strs = (a) => (Array.isArray(a) ? a.filter((x) => typeof x === 'string') : []);
export function unpackProgress(text) {
  let j; try { j = JSON.parse(text); } catch (e) { return null; }
  if (!j || typeof j !== 'object' || j.v !== 1) return null;
  const notes = (Array.isArray(j.notes) ? j.notes : []).filter((n) => n && typeof n.path === 'string' && typeof n.text === 'string' && Number.isFinite(+n.id)).map((n) => {
    const o = { id: +n.id, path: n.path, line: Number.isFinite(+n.line) && +n.line > 0 ? +n.line : null, side: n.side === 'o' ? 'o' : 'n', commit: typeof n.commit === 'string' ? n.commit : null, quote: typeof n.quote === 'string' ? n.quote : '', text: n.text };
    if (Number.isFinite(+n.end_line) && +n.end_line > 0) o.end_line = +n.end_line;
    if (typeof n.src === 'string') o.src = n.src;
    if (typeof n.head === 'string') o.head = n.head;
    if (n.remote && typeof n.remote.id === 'string' && n.remote.id) o.remote = { id: n.remote.id, url: typeof n.remote.url === 'string' ? n.remote.url : null }; // comment in the user's private draft on the host
    if (n.remote_gone === true) o.remote_gone = true;
    if (n.from_draft === true) o.from_draft = true;
    return o;
  });
  return { head: typeof j.head === 'string' ? j.head : null, notes, reviewed: strs(j.reviewed), dismissed: strs(j.dismissed), patDone: strs(j.patDone) };
}
export const hasProgress = (p) => !!p && (p.notes.length || p.reviewed.length || p.dismissed.length || p.patDone.length) > 0;

// findings are counted once everywhere: deduplicated cards across agents, minus dismissed ones. Threads are counted (and labelled) separately.
export function reviewCounts(list) {
  const fl = list || [];
  const by = SEV.map((s) => [s, fl.filter((f) => f.severity === s).length]).filter((x) => x[1]);
  return { n: fl.length, by, text: by.length ? by.map(([s, n]) => `${n} ${s}`).join(' · ') : 'no findings' };
}
// "1 finding" / "7 findings" (+ " · 2 major · 5 minor")
export const findingsLabel = (c, withSev) => plural(c.n, 'finding') + (withSev && c.n ? ' · ' + c.by.map(([s, k]) => `${k} ${s}`).join(' · ') : '');
// position of items[i] among the items of its own kind: {kind, idx (1-based), total}
export function kindPos(items, i) {
  const k = items[i].kind; let idx = 0, total = 0;
  items.forEach((x, j) => { if (x.kind === k) { total++; if (j <= i) idx++; } });
  return { kind: k, idx, total };
}
export const KIND_NOUN = { finding: 'Finding', thread: 'Thread', note: 'Note' };

// middle truncation that keeps the extension: "useAuthenticatedSession.test.ts" -> "useAuthenti…ion.test.ts"
export function midTrunc(s, max) {
  s = String(s);
  if (s.length <= max || max < 6) return s;
  const dot = s.lastIndexOf('.'), ext = dot > 0 && s.length - dot <= 8 ? s.length - dot : 0;
  const tail = Math.min(Math.max(ext + 3, Math.floor(max * 0.4)), max - 3);
  const head = max - tail - 1;
  return s.slice(0, head) + '…' + s.slice(s.length - tail);
}
// a file path that wraps only at "/" (no mid-word breaks)
export const pathWbr = (p) => esc(p).replace(/\//g, '/<wbr>');
// long AI text is clamped in the panel: only worth a "More" button above this many characters
export const CLAMP_CHARS = 260;
export const needsClamp = (t) => String(t || '').length > CLAMP_CHARS;
// the one chip component: variant neutral | accent | status (status takes a tone: ok | warn | danger | merged | '' = muted). Interactive when `act` is given.
export function chipHtml(inner, o) {
  o = o || {};
  const cls = `chip ${o.variant || 'neutral'}${o.variant === 'status' && o.tone ? ' ' + o.tone : ''}${o.act ? ' cbtn' : ''}${o.on ? ' on' : ''}${o.keep ? ' keep' : ''}${o.cls ? ' ' + o.cls : ''}`;
  const at = `${o.title ? ` title="${esc(o.title)}"` : ''}${o.d ? ` data-d="${o.d}"` : ''}${o.attrs ? ' ' + o.attrs : ''}`;
  return o.act ? `<button class="${cls}" data-act="${esc(o.act)}"${at}>${inner}</button>` : `<span class="${cls}"${at}>${inner}</span>`;
}
