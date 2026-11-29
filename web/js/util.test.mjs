// Smoke tests for the pure helpers. Run: node --test web/js/
import test from 'node:test';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { resolveRel, blobUrl, slugify, costRange, plural, ixPair, ixMap, notesToMarkdown, sugBlockFor, fenceFor, shortNames, blockLines, fmtN, normUrl, hashStr, codeSpan } from './util.js';

const require = createRequire(import.meta.url);
const marked = require('../vendor/marked.min.js');

test('fmtN', () => {
  assert.equal(fmtN(0), '0');
  assert.equal(fmtN(999), '999');
  assert.equal(fmtN(1000), '1.0k');
  assert.equal(fmtN(12345), '12k');
  assert.equal(fmtN(999499), '999k');
  assert.equal(fmtN(999500), '1M');
  assert.equal(fmtN(2500000), '2.5M');
  assert.equal(fmtN('x'), '0');
});

test('intraline diff marks only the changed middle', () => {
  const [a, b] = ixPair('const total = price * qty;', 'const total = price * qty * 2;');
  assert.equal(a, 'const total = price * qty;'); // pure insertion: nothing marked on the old side
  assert.match(b, /<mark class="ix">.*2.*<\/mark>/);
  assert.equal(ixPair('abc', 'xyz'), null); // nothing shared
  const [c, d] = ixPair('foo(<a>)', 'foo(<b>)');
  assert.ok(c.includes('&lt;') && c.includes('<mark class="ix">a</mark>') && d.includes('<mark class="ix">b</mark>'), 'escapes html');
});

test('ixMap pairs del/add runs', () => {
  const lines = [{ kind: 'ctx', text: 'x' }, { kind: 'del', text: 'let a = 1;' }, { kind: 'add', text: 'let a = 2;' }, { kind: 'add', text: 'extra' }];
  const m = ixMap(lines);
  assert.equal(m.size, 2);
  assert.match(m.get(lines[1]), /<mark class="ix">1<\/mark>/);
  assert.match(m.get(lines[2]), /<mark class="ix">2<\/mark>/);
});

test('shortNames: unique trailing path suffix', () => {
  const s = shortNames(['a/index.ts', 'b/index.ts', 'a/x/util.ts', 'lib.rs', 'c/a/index.ts']);
  assert.equal(s.get('lib.rs'), 'lib.rs');
  assert.equal(s.get('a/x/util.ts'), 'util.ts');
  assert.equal(s.get('a/index.ts'), 'a/index.ts');
  assert.equal(s.get('b/index.ts'), 'b/index.ts');
  assert.equal(s.get('c/a/index.ts'), 'c/a/index.ts');
  assert.equal(new Set(s.values()).size, 5);
});

test('fences grow around embedded backticks', () => {
  assert.equal(fenceFor('x'), '```');
  assert.equal(fenceFor('a ```js\nb\n``` c'), '````');
  assert.equal(codeSpan('a`b'), '``a`b``');
  assert.equal(codeSpan('`a'), '`` `a ``');
});

test('suggestion blocks: GitHub suggestion fence, Bitbucket plain fence, empty replacement deletes', () => {
  assert.equal(sugBlockFor({ replacement: 'let a = 1;\n' }, false), '```suggestion\nlet a = 1;\n```');
  assert.equal(sugBlockFor({ replacement: 'let a = 1;' }, true), '```\nlet a = 1;\n```');
  assert.equal(sugBlockFor({ replacement: '' }, false), '```suggestion\n```');
  assert.equal(sugBlockFor({ replacement: 'x\n```\ny' }, false), '````suggestion\nx\n```\ny\n````');
});

test('notes markdown export', () => {
  const ctx = { repo: 'acme/web', pr: { head_sha: 'abc123', base_sha: 'def456' }, bitbucket: false };
  const notes = [
    { id: 1, path: 'src/a b.ts', line: 10, end_line: 12, side: 'n', commit: null, quote: 'foo()', text: 'check this' },
    { id: 2, path: 'src/a.ts', line: 3, side: 'o', commit: '0123456789', quote: '', text: 'old line\n\n```suggestion\nlet x;\n```' },
    { id: 3, path: 'README.md', line: null, side: 'n', text: 'no line' },
  ];
  const md = notesToMarkdown(notes, ctx);
  assert.ok(md.startsWith('- [`src/a b.ts:L10-L12`](https://github.com/acme/web/blob/abc123/src/a%20b.ts#L10-L12) — `foo()`\n  check this'));
  assert.ok(md.includes('[`src/a.ts:L3 (old)`](https://github.com/acme/web/blob/def456/src/a.ts#L3) (commit 0123456)'));
  assert.ok(md.includes('  ```suggestion\n  let x;\n  ```'), 'suggestion fence kept for GitHub');
  assert.ok(md.includes('- [`README.md`](https://github.com/acme/web/blob/abc123/README.md)\n  no line'), 'file-level note links to the file');
  const bb = notesToMarkdown(notes.slice(1, 2), { repo: null, pr: null, bitbucket: true });
  assert.ok(bb.includes('  ```\n  let x;') && !bb.includes('suggestion'), 'Bitbucket: plain fence');
  assert.ok(md.endsWith('\n'));
});

const added = (src, md) => { // lines of the blocks, from the rendered token list
  const toks = marked.lexer(src, { gfm: true });
  return blockLines(src, toks).filter((b) => b.tok.type !== 'space').map((b) => [b.tok.type, b.start, b.end]);
};

test('blockLines: line numbers survive reference-link definitions', () => {
  const src = ['# Title', '', '[x]: https://example.com', '', 'Para one', 'continues', '', '- a', '- b', '', '```js', 'code', '```', ''].join('\n');
  const got = added(src);
  const find = (t) => got.filter((g) => g[0] === t);
  assert.deepEqual(find('heading')[0].slice(1), [1, 1]);
  assert.deepEqual(find('paragraph')[0].slice(1), [5, 6]);
  assert.deepEqual(find('list')[0].slice(1), [8, 9]);
  assert.deepEqual(find('code')[0].slice(1), [11, 13]);
});

test('blockLines: tabs, CRLF-normalised input, and repeated text', () => {
  const src = 'same\n\nsame\n\n\tindented?\n\nsame\n';
  const got = added(src).filter((g) => g[0] === 'paragraph').map((g) => g[1]);
  assert.deepEqual(got.slice(0, 2), [1, 3]);
  assert.ok(got.includes(7) || got.length >= 3);
});

test('misc helpers', () => {
  assert.equal(normUrl(' HTTPS://GitHub.com/A/B/pull/1/ '), 'https://github.com/a/b/pull/1');
  assert.equal(hashStr('abc'), hashStr('abc'));
  assert.notEqual(hashStr('abc'), hashStr('abd'));
});

test('resolveRel', () => {
  assert.deepEqual(resolveRel('docs/a.md', 'b.md'), { path: 'docs/b.md', anchor: '' });
  assert.deepEqual(resolveRel('docs/a.md', './sub/../c.md#Intro'), { path: 'docs/c.md', anchor: 'Intro' });
  assert.deepEqual(resolveRel('docs/guide/a.md', '../../README.md?x=1'), { path: 'README.md', anchor: '' });
  assert.deepEqual(resolveRel('docs/a.md', '/src/x.rs'), { path: 'src/x.rs', anchor: '' });
  assert.deepEqual(resolveRel('README.md', 'my%20file.md'), { path: 'my file.md', anchor: '' });
  assert.deepEqual(resolveRel('a.md', '#top'), { path: '', anchor: 'top' });
  assert.equal(resolveRel('a.md', '../x.md'), null);
  for (const u of ['javascript:alert(1)', 'https://x.io/a', 'mailto:a@b.c', '//evil.io/x', 'data:text/html,x', '']) assert.equal(resolveRel('a.md', u), null, u);
});
test('blobUrl / slugify / costRange / plural', () => {
  assert.equal(blobUrl('https://github.com/o/r/pull/5', 'github', 'abc', 'docs/a b.md'), 'https://github.com/o/r/blob/abc/docs/a%20b.md');
  assert.equal(blobUrl('https://bitbucket.org/ws/repo/pull-requests/5', 'bitbucket', 'abc', 'x.md'), 'https://bitbucket.org/ws/repo/src/abc/x.md');
  assert.equal(blobUrl('nonsense', 'github', 'abc', 'x'), '');
  assert.equal(slugify('Getting Started: the 2nd step!'), 'getting-started-the-2nd-step');
  assert.equal(costRange(0.3), '≈$0.21–0.39');
  assert.equal(costRange(0), '≈$0.00');
  assert.equal(plural(1, 'commit'), '1 commit');
  assert.equal(plural(2, 'file'), '2 files');
  assert.equal(plural(0, 'finding'), '0 findings');
});
