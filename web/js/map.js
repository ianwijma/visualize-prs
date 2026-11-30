/* Cytoscape graph: styling, layouts, fit, highlighting. */
import { $, cv } from './dom.js';
import { diveGroup, openDiff, selectFile, selectGroup, selectPr } from './nav.js';
import { kchip } from './panels.js';
import { S, colorBy, commitSet, disp, fKind, fRisk, isCollapsed, model, openFindings, searchSet, showRel, sinceSet, ui, unresolved } from './state.js';
import { SHAPES, aiText, arcDist, esc, midTrunc, num, stripTicks, statUnknown, worstSev, plural } from './util.js';

/* ------------------------------------------------------------------ graph */
export let cy = null, curKey = '', userMoved = false, lastLayoutAt = 0, pendingTimer = null, curFocus = null;
export let tipEl = null, hoverPath = null;

const BANG = 'data:image/svg+xml;utf8,' + encodeURIComponent("<svg xmlns='http://www.w3.org/2000/svg' width='20' height='20' viewBox='0 0 20 20'><text x='10' y='16' text-anchor='middle' font-family='sans-serif' font-weight='800' font-size='19' fill='white'>!</text></svg>");
export function buildStyle() {
  const text = cv('--text'), bg = cv('--bg-canvas'), border = cv('--border'), accent = cv('--accent'), warn = cv('--warn');
  const sans = cv('--sans');
  return [
    { selector: 'node', style: { label: 'data(label)', color: text, 'font-family': sans, 'font-size': 11, 'text-valign': 'bottom', 'text-halign': 'center', 'text-margin-y': 5, 'text-wrap': 'none', 'text-max-width': 'data(tw)', 'background-color': 'data(col)', shape: 'data(shape)', width: 'data(sz)', height: 'data(sz)', 'border-width': 0, 'text-outline-color': bg, 'text-outline-width': 0, 'text-background-color': bg, 'text-background-opacity': 1, 'text-background-padding': 2, 'text-background-shape': 'roundrectangle', 'min-zoomed-font-size': 'data(mz)', 'overlay-opacity': 0, 'transition-property': 'opacity', 'transition-duration': '0.15s' } },
    { selector: 'node[type="root"]', style: { 'text-valign': 'center', 'text-margin-y': 0, color: '#fff', 'font-weight': 700, 'font-size': 14, 'text-outline-width': 0, 'text-background-opacity': 0, 'border-width': 4, 'border-color': cv('--bg-elev'), 'min-zoomed-font-size': 0 } },
    // group: neutral disc + pie of the risk mix of its files
    { selector: 'node[type="group"]', style: { 'font-size': 13, 'font-weight': 600, 'text-wrap': 'wrap', 'text-max-width': 170, 'text-background-color': bg, 'text-background-opacity': 1, 'text-background-padding': 3, 'text-background-shape': 'roundrectangle', 'text-outline-width': 0, 'text-margin-y': 7, 'border-width': 2, 'border-color': bg, 'min-zoomed-font-size': 0,
      'pie-size': '100%', 'pie-1-background-color': cv('--risk-high'), 'pie-1-background-size': 'data(ph)', 'pie-2-background-color': cv('--risk-medium'), 'pie-2-background-size': 'data(pm)', 'pie-3-background-color': cv('--risk-low'), 'pie-3-background-size': 'data(pl)', 'pie-4-background-color': cv('--risk-none'), 'pie-4-background-size': 'data(pn)' } },
    { selector: 'node[type="file"], node[type="ghost"]', style: { 'border-width': 1.5, 'border-color': bg } },
    // high-risk files are the loudest things on the map
    { selector: 'node[type="file"][prio > 0]', style: { 'font-weight': 600 } },
    // risk (colour-by-risk): low = hollow ring, medium = amber ring with a half fill (pie), high = solid red with a white "!" (never hue alone)
    { selector: 'node[type="file"][byrisk = 1][risk="low"]', style: { 'background-color': bg, 'border-width': 2, 'border-color': cv('--risk-low') } },
    { selector: 'node[type="file"][byrisk = 1][risk="medium"]', style: { 'background-color': bg, 'border-width': 2.5, 'border-color': cv('--risk-medium'), 'pie-size': '100%', 'pie-1-background-color': cv('--risk-medium'), 'pie-1-background-size': 50, 'pie-1-background-opacity': 1 } },
    { selector: 'node[type="file"][risk="high"]', style: { 'border-width': 3, 'border-color': text } },
    { selector: 'node[type="file"][byrisk = 1][risk="high"]', style: { 'background-image': BANG, 'background-fit': 'none', 'background-width': '62%', 'background-height': '62%', 'background-position-x': '50%', 'background-position-y': '50%', 'background-clip': 'node', 'background-image-opacity': 1 } },
    { selector: 'node[type="ghost"]', style: { opacity: 0.75, 'border-style': 'dashed', 'border-width': 1.5, 'border-color': text, 'text-wrap': 'ellipsis', 'font-size': 11, color: cv('--text-dim'), 'text-opacity': 1 } },
    { selector: 'node[type="file"].fl', style: { 'font-weight': 500, 'text-valign': 'bottom' } },
    { selector: 'node[type="badge"]', style: { events: 'no', label: 'data(label)', 'text-valign': 'center', 'text-margin-y': 0, color: 'data(tc)', 'font-size': 10, 'font-weight': 700, 'text-outline-width': 0, 'text-background-opacity': 0, 'min-zoomed-font-size': 0, 'border-width': 2, 'border-color': 'data(bc)', 'z-index': 50 } },
    { selector: 'node[type="badge"][sev="nit"]', style: { 'border-style': 'dashed' } },
    { selector: 'edge', style: { 'curve-style': 'straight', width: 1.2, 'line-color': border, opacity: 0.7, events: 'no' } },
    { selector: 'edge.tree', style: { width: 1, opacity: 0.9 } },
    { selector: 'edge.top', style: { width: 1.5, 'line-color': cv('--text-faint'), opacity: 0.5 } },
    { selector: 'edge.rel', style: { display: 'none', 'curve-style': 'bezier', 'control-point-step-size': 36, 'line-style': 'dashed', 'line-dash-pattern': [7, 4], 'line-color': 'data(col)', 'target-arrow-color': 'data(col)', 'target-arrow-shape': 'triangle', 'arrow-scale': 0.85, width: 1.8, opacity: 0.8, 'z-index': 5, events: 'yes', 'loop-direction': '-45deg' } },
    { selector: 'edge.rel.show', style: { display: 'element' } },
    { selector: 'edge.rel[kind="related"]', style: { 'line-style': 'dotted', width: 2.4 } },
    { selector: 'edge.agg', style: { 'curve-style': 'unbundled-bezier', 'control-point-distances': 'data(cd)', 'control-point-weights': 0.5, 'line-style': 'solid', 'line-color': cv('--text-faint'), width: 'data(w)', opacity: 0, 'z-index': 4, events: 'no', label: '', 'font-size': 12, 'font-weight': 600, color: text, 'text-background-color': cv('--bg-elev'), 'text-background-opacity': 1, 'text-background-padding': 3, 'text-background-shape': 'roundrectangle', 'text-border-width': 1, 'text-border-color': border, 'text-border-opacity': 1, 'min-zoomed-font-size': 0 } },
    { selector: 'edge.agg.hl', style: { label: 'data(label)', opacity: 0.9, 'line-color': accent, 'z-index': 40, events: 'yes' } }, // group-to-group arcs only exist while a group is hovered / selected: they would run through labels
    { selector: 'edge.rel.hl', style: { width: 3, opacity: 1, 'z-index': 40 } },
    { selector: 'node.viewed', style: { opacity: 0.42 } },
    { selector: 'node.noise', style: { opacity: 0.4 } },
    { selector: '.dim', style: { opacity: 0.12 } },
    { selector: 'edge.faded', style: { opacity: 0.07 } },
    { selector: 'node.sel', style: { 'border-width': 6, 'border-color': accent, 'border-opacity': 1, 'underlay-color': accent, 'underlay-padding': 6, 'underlay-opacity': 0.35, 'underlay-shape': 'ellipse', 'min-zoomed-font-size': 0, 'z-index': 60, 'font-weight': 600, opacity: 1 } },
    { selector: 'node[type="file"].nb', style: { 'min-zoomed-font-size': 0 } },
    { selector: 'node[type="file"].hover, node[type="file"].match', style: { 'min-zoomed-font-size': 0, 'font-weight': 600, 'z-index': 70 } },
    { selector: 'node[type="file"].match', style: { 'border-width': 3.5, 'border-color': warn } },
    { selector: 'node.lbl-top', style: { 'text-valign': 'top', 'text-margin-y': -5 } },
    { selector: 'node.lbl-hide', style: { label: '' } },
    { selector: 'node.lbl-hide.hover, node.lbl-hide.sel, node.lbl-hide.match, node.lbl-hide.nb', style: { label: 'data(label)' } },
    { selector: 'node.touched', style: { 'border-width': 3.5, 'border-color': accent } },
  ];
}
export function initCy() {
  if (cy || !window.cytoscape) return;
  cy = cytoscape({ container: $('cy'), elements: [], style: buildStyle(), minZoom: 0.04, maxZoom: 3.5, wheelSensitivity: 0.25, autoungrabify: true, boxSelectionEnabled: false, selectionType: 'single' });
  tipEl = $('tip');
  if (window.ResizeObserver) new ResizeObserver(() => { cy.resize(); if (!userMoved && cy.nodes().length) fit(false); }).observe($('stage'));
  const cont = $('cy');
  ['wheel', 'pointerdown'].forEach((ev) => cont.addEventListener(ev, () => { userMoved = true; }, { passive: true }));
  cy.on('tap', 'node', (e) => {
    const d = e.target.data();
    if (d.type === 'file' || d.type === 'badge' || d.type === 'ghost') selectFile(d.path, true);
    else if (d.type === 'group') selectGroup(d.gid, true);
    else if (d.type === 'root') selectPr();
  });
  cy.on('dbltap', 'node', (e) => {
    const d = e.target.data();
    if (d.type === 'file' || d.type === 'badge' || d.type === 'ghost') openDiff(d.path);
    else if (d.type === 'group') diveGroup(d.gid);
  });
  cy.on('tap', (e) => { if (e.target === cy) selectPr(); });
  cy.on('mouseover', 'node', (e) => {
    const n = e.target, d = n.data();
    if (d.type === 'file') n.addClass('hover');
    if (d.type === 'file' || d.type === 'ghost') { hoverPath = d.path; updateRelVisibility(); }
    if (d.type === 'group') cy.edges('.agg').filter((e) => e.data('source') === n.id() || e.data('target') === n.id()).addClass('hl');
    if (d.type === 'file' || d.type === 'ghost' || d.type === 'group' || d.type === 'root') showTip(e, d);
    $('cy').style.cursor = 'pointer';
  });
  cy.on('mouseout', 'node', (e) => { e.target.removeClass('hover'); if (hoverPath) { hoverPath = null; updateRelVisibility(); } if (e.target.data('type') === 'group') applyHighlight(); hideTip(); $('cy').style.cursor = ''; });
  cy.on('mouseover', 'edge.agg', (e) => { e.target.addClass('hl'); showTip(e, { type: 'agg', ...e.target.data() }); });
  cy.on('mouseout', 'edge.agg', (e) => { e.target.removeClass('hl'); hideTip(); applyHighlight(); });
  cy.on('mouseover', 'edge.rel', (e) => { e.target.addClass('hl'); showTip(e, { type: 'rel', kind: e.target.data('kind'), reason: e.target.data('reason'), from: e.target.data('from'), to: e.target.data('to') }); });
  cy.on('mouseout', 'edge.rel', (e) => { e.target.removeClass('hl'); hideTip(); applyHighlight(); });
  cy.on('mousemove', (e) => { if (!tipEl.hidden) posTip(e); });
  cy.on('pan zoom', hideTip);
  cy.on('zoom', () => { scaleBadges(); scaleLabels(); });
  cy.on('mouseout', 'edge.agg', () => { applyHighlight(); });
}
export function showTip(e, d) {
  const m = model();
  let h = '';
  if (d.type === 'file' || d.type === 'ghost') {
    const f = m.byPath.get(d.path);
    h = `<div class="p">${esc(d.path)}</div>` + (f && f.analysis && aiText(f.analysis.summary) ? `<div class="d">${esc(stripTicks(aiText(f.analysis.summary)))}</div>` : '') + (f ? `<div class="d">${statUnknown(f) ? '<span>\u00b1?</span>' : `<span class="add">+${num(f.additions)}</span> <span class="del">-${num(f.deletions)}</span>`} · ${esc(f.status)}</div>` : '') + (f ? fileNotes(m, f).map((x) => `<div class="d tipnote">${esc(x)}</div>`).join('') : '');
  } else if (d.type === 'group') {
    const g = m.groupById.get(d.gid);
    h = `<div class="p">${esc(d.full || '')}</div>` + (g ? `<div class="d">${plural(g.files.length, 'file')} · <span class="add">+${g.add}</span> <span class="del">-${g.del}</span></div>` : '');
  } else if (d.type === 'root') h = `<div class="p">${esc(S.pr ? S.pr.title : '')}</div>` + (m.unmatched ? `<div class="d tipnote">${esc(m.unmatchedText)} (description check)</div>` : '');
  else if (d.type === 'agg') h = `<div class="p">${esc(d.title)}</div>` + (d.pairs || []).map((x) => `<div class="d">${esc(x)}</div>`).join('') + (d.more ? `<div class="d">+${d.more} more</div>` : '');
  else if (d.type === 'rel') h = `<div class="p"><span class="kchip" style="--c:var(--rel-${d.kind})">${esc(d.kind)}</span></div><div class="d">${esc(disp(d.from))} → ${esc(disp(d.to))}</div><div class="d">${esc(d.reason || '')}</div>`;
  tipEl.innerHTML = h; tipEl.hidden = false; posTip(e);
}
// one-line facts about a file's accelerator data (tooltip); empty when there is nothing to say
export function fileNotes(m, f) {
  const out = [];
  if (f.untested) out.push('No test touches this file');
  const pt = m.patOf.get(f.path);
  if (pt) out.push(`Same change in ${pt.files.length} files${(pt.outliers || []).includes(f.path) ? ' (this one differs)' : ''}`);
  if ((f.noise_ratio || 0) >= 0.5) out.push(`${Math.round(f.noise_ratio * 100)}% of changes are noise`);
  const u = unresolved(m, f.path); if (u) out.push(`${u} unresolved thread${u > 1 ? 's' : ''}`);
  const nf = openFindings(m, f.path).length; if (nf) out.push(`${nf} AI finding${nf > 1 ? 's' : ''}`);
  return out;
}
export function posTip(e) {
  const p = e.renderedPosition || e.position || { x: 0, y: 0 };
  const w = $('stage').clientWidth, h = $('stage').clientHeight;
  let x = p.x + 16, y = p.y + 16;
  const tw = tipEl.offsetWidth, th = tipEl.offsetHeight;
  if (x + tw > w - 8) x = p.x - tw - 12;
  if (y + th > h - 8) y = p.y - th - 12;
  tipEl.style.left = Math.max(6, x) + 'px'; tipEl.style.top = Math.max(6, y) + 'px';
}
export function hideTip() { if (tipEl) tipEl.hidden = true; }

export function resetGraph() {
  if (cy) cy.elements().remove();
  curKey = ''; userMoved = false; curFocus = null; lastLayoutAt = 0;
  clearTimeout(pendingTimer);
}

/* radial layouts */
// Many collapsed groups on one ring make the map huge (47 groups: radius 1750). Above this count they are packed on
// concentric rings round the root instead, and expanded groups fan out on a ring outside them.
const RING_PACK_MIN = 9;
/** Concentric rings for `n` nodes: [{r, m}] from the inside out, filled in proportion to each ring's circumference. */
export function packRings(n, r0 = 250, gap = 150, arc = 215) {
  const rings = [];
  let cap = 0;
  for (let r = r0; cap < n; r += gap) { const c = Math.max(1, Math.floor((2 * Math.PI * r) / arc)); rings.push({ r, cap: c, m: 0 }); cap += c; }
  let left = n;
  rings.forEach((g, i) => { // proportional share, so the outer ring is not left with two lonely nodes
    const rest = rings.slice(i).reduce((a, x) => a + x.cap, 0);
    g.m = i === rings.length - 1 ? left : Math.min(g.cap, left, Math.max(1, Math.round((left * g.cap) / rest)));
    left -= g.m;
  });
  return rings.filter((g) => g.m > 0);
}
export function layoutOverview(groups, total, ax) {
  const pos = new Map();
  const s = total <= 40 ? 100 : total <= 100 ? 76 : 64;
  const ringGap = total <= 40 ? 70 : 56;
  const packed = groups.filter((g) => g.collapsed).length >= RING_PACK_MIN ? groups.filter((g) => g.collapsed) : [];
  const fan = packed.length ? groups.filter((g) => !g.collapsed) : groups;
  let inner = 0;
  if (packed.length) {
    let idx = 0;
    packRings(packed.length).forEach((ring, ri) => {
      const off = -Math.PI / 2 + (ri % 2 ? Math.PI / ring.m : 0); // neighbouring rings are staggered
      for (let k = 0; k < ring.m; k++) { const ang = off + (k / ring.m) * 2 * Math.PI; pos.set(packed[idx + k].nid, { x: Math.cos(ang) * ring.r, y: Math.sin(ang) * ring.r }); }
      idx += ring.m; inner = ring.r;
    });
  }
  const fanTotal = packed.length ? fan.reduce((a, g) => a + g.files.length, 0) : total;
  const w = fan.map((g) => (g.collapsed ? 2 : Math.pow(Math.max(3, g.files.length), 0.85)));
  const W = w.reduce((a, b) => a + b, 0) || 1;
  const Rg = Math.max(260, (fanTotal * s) / (2 * Math.PI * 2.2), (fan.length * 235) / (2 * Math.PI), inner ? inner + 190 : 0);
  let a = -Math.PI / 2;
  fan.forEach((g, i) => {
    // a single expanded group outside the packed rings gets a quarter turn at most, not the whole circle
    const span = ((packed.length ? Math.min(1, Math.max(0.25, fan.length / 4)) : 1) * 2 * Math.PI * w[i]) / W, mid = a + span / 2;
    a += span;
    const Rc = g.collapsed ? Rg * 0.88 : Rg; // collapsed groups sit closer to the centre
    pos.set(g.nid, { x: Math.cos(mid) * Rc, y: Math.sin(mid) * Rc });
    if (g.collapsed) return;
    const files = g.files; // already ordered by risk (model)
    let r = Rg + 105, idx = 0;
    while (idx < files.length) {
      const cap = Math.max(1, Math.floor((r * span * 0.92) / s));
      const m = Math.min(cap, files.length - idx);
      const full = (m * s) / r >= span * 0.92;
      for (let k = 0; k < m; k++) {
        const ang = full ? mid - (span * 0.92) / 2 + ((k + 0.5) / m) * span * 0.92 : mid + (k - (m - 1) / 2) * (s / r);
        pos.set('f:' + files[idx + k], { x: Math.cos(ang) * r, y: Math.sin(ang) * r });
      }
      idx += m; r += ringGap;
    }
  });
  pos.set('root', { x: 0, y: 0 });
  if (ax > 1.02) pos.forEach((p) => { p.x *= ax; }); // ellipse that matches the stage aspect
  return pos;
}
export function layoutFocus(g, ghosts) {
  const pos = new Map(); pos.set(g.nid, { x: 0, y: 0 });
  const files = g.files; // risk order
  const s = 190; let r = 210, idx = 0, ring = 0;
  while (idx < files.length) {
    const cap = Math.max(1, Math.floor((2 * Math.PI * r) / s));
    const m = Math.min(cap, files.length - idx);
    const off = ring % 2 ? Math.PI / m : -Math.PI / 2;
    for (let k = 0; k < m; k++) { const ang = off + (k / m) * 2 * Math.PI; pos.set('f:' + files[idx + k], { x: Math.cos(ang) * r, y: Math.sin(ang) * r }); }
    idx += m; r += 125; ring++;
  }
  if (ghosts && ghosts.length) {
    const R = r + 60;
    ghosts.forEach((p, k) => { const ang = -Math.PI / 2 + ((k + 0.5) / ghosts.length) * 2 * Math.PI; pos.set('x:' + p, { x: Math.cos(ang) * R, y: Math.sin(ang) * R }); });
  }
  return pos;
}

export function fileColor(f) {
  if (colorBy === 'kind') return cv('--kind-' + fKind(f)) || cv('--kind-other');
  return cv('--risk-' + fRisk(f)) || cv('--risk-none');
}
export function updateGraph() {
  if (!cy) return;
  const m = model();
  clearTimeout(pendingTimer);
  const wasFocus = curFocus;
  let focus = ui.focus && m.groupById.get(ui.focus) ? m.groupById.get(ui.focus) : null;
  if (ui.focus && !focus) { ui.focus = null; }
  const nGroups = m.groups.map((g) => ({ ...g, nid: 'g:' + g.id, collapsed: isCollapsed(m, g.id) }));
  const total = m.files.length;
  const vis = focus ? nGroups.filter((g) => g.id === focus.id) : nGroups;
  // focus mode: files outside the group that are related to it become ghost nodes on an outer ring
  const ghosts = [];
  if (focus) {
    const inG = new Set(focus.files), seenG = new Set();
    m.rels.forEach((r) => { const x = inG.has(r.from), y = inG.has(r.to); if (x === y) return; const o = x ? r.to : r.from; if (!seenG.has(o) && ghosts.length < 24) { seenG.add(o); ghosts.push(o); } });
  }
  // layout key = node set
  const structKey = (focus ? 'F:' + focus.id + '+' + ghosts.join(',') : 'O') + '|' + vis.map((g) => g.id + (focus ? false : g.collapsed) + ':' + (focus || !g.collapsed ? g.files.join(',') : g.files.length)).join(';');
  const nodeKeyChanged = structKey !== curKey;
  // throttle provisional re-layouts so the graph does not jump every poll
  if (nodeKeyChanged && cy.nodes().length && m.provisional && !focus && !wasFocus && Date.now() - lastLayoutAt < 2500) {
    pendingTimer = setTimeout(updateGraph, 2600 - (Date.now() - lastLayoutAt));
    return;
  }
  const visTotal = vis.reduce((n, g) => n + (g.collapsed ? 0 : g.files.length), 0);
  const aspect = cy.height() > 0 ? Math.min(1.4, Math.max(1, cy.width() / cy.height())) : 1;
  const pos = focus ? layoutFocus(vis[0], ghosts) : layoutOverview(vis, visTotal, aspect);
  const spacing = focus ? 200 : visTotal <= 40 ? 100 : visTotal <= 100 ? 76 : 64;
  const want = new Map(); // id -> {data, classes}
  const add = (id, data, classes) => want.set(id, { id, data, classes: classes || '' });
  if (!focus && vis.length) add('root', { type: 'root', label: S.pr ? '#' + S.pr.number : 'PR', col: cv('--accent-strong'), sz: 78, shape: 'ellipse', tw: 70, mz: 0 }, '');
  const neutral = cv('--bg-elev2');
  vis.forEach((g) => {
    const lines = g.add + g.del;
    const sz = Math.round(40 + Math.min(46, Math.sqrt(lines) * 1.9));
    const lbl = (g.n + '. ' + g.title) + (g.collapsed && !focus ? `\n${g.files.length} file${g.files.length === 1 ? '' : 's'}` : '');
    const nt = g.files.length || 1;
    add(g.nid, { type: 'group', gid: g.id, label: lbl, full: g.n + '. ' + g.title, col: neutral, sz, shape: 'ellipse', tw: 170, mz: 0,
      ph: (100 * g.risk.high) / nt, pm: (100 * g.risk.medium) / nt, pl: (100 * g.risk.low) / nt, pn: (100 * g.risk.none) / nt }, g.collapsed && !focus ? 'collapsed' : '');
    if (!focus) add('t:root>' + g.nid, { source: 'root', target: g.nid }, 'tree top');
    if (g.collapsed && !focus) return;
    g.files.forEach((p) => {
      const f = m.byPath.get(p);
      const kind = fKind(f);
      const risk = fRisk(f);
      const nf = openFindings(m, p).length;
      const pr = risk === 'high' ? 2 : risk === 'medium' || nf ? 1 : 0;
      const base = 14 + Math.min(16, Math.sqrt((f.additions || 0) + (f.deletions || 0)) * 1.1);
      const sz2 = Math.round(pr ? base * 1.5 : base);
      add('f:' + p, { type: 'file', path: p, label: disp(p), full: disp(p), kind, nf, col: fileColor(f), sz: sz2, shape: SHAPES[kind] || 'ellipse', tw: focus ? 200 : pr ? 220 : Math.max(spacing - 8, 140), mz: 0, gid: g.id, risk, prio: pr, byrisk: colorBy === 'risk' ? 1 : 0 }, focus ? 'fl' : '');
      add('t:' + g.nid + '>f:' + p, { source: g.nid, target: 'f:' + p }, 'tree');
      // at most two badges per node: findings (colored by worst severity) and unresolved threads; x-N / untested live in the tooltip and the file panel
      if (nf) { const ws = worstSev(openFindings(m, p)); add('b:' + p, { type: 'badge', path: p, anchor: 'f:' + p, dx: Math.round(sz2 / 2) + 3, dy: -Math.round(sz2 / 2) - 3, label: String(nf), sev: ws, col: cv('--fill-' + ws), tc: cv('--on-' + ws), bc: cv('--sev-' + ws), sz: ws === 'critical' ? 19 : 17, shape: { critical: 'diamond', major: 'hexagon', minor: 'round-rectangle', nit: 'ellipse' }[ws], tw: 20, mz: 0 }, ''); }
      const nu = unresolved(m, p);
      if (nu) add('bt:' + p, { type: 'badge', path: p, anchor: 'f:' + p, dx: -Math.round(sz2 / 2) - 3, dy: -Math.round(sz2 / 2) - 3, label: String(nu), sev: 'thread', col: cv('--accent-strong'), tc: '#fff', bc: cv('--bg-canvas'), sz: 17, shape: 'round-tag', tw: 20, mz: 0 }, '');
    });
  });
  ghosts.forEach((p) => {
    const f = m.byPath.get(p), og = m.fileGroup.get(p);
    add('x:' + p, { type: 'ghost', path: p, label: `${og ? og.n : '?'} · ${disp(p)}`, col: fileColor(f), sz: 18, shape: 'ellipse', tw: 130, mz: 0, byrisk: 0 }, '');
  });
  if (showRel) {
    const nid = (p) => (want.has('f:' + p) ? 'f:' + p : want.has('x:' + p) ? 'x:' + p : null);
    if (focus) {
      m.rels.forEach((r) => {
        const a = nid(r.from), b = nid(r.to);
        if (!a || !b) return;
        add('r:' + r.from + '>' + r.to + ':' + r.kind, { source: a, target: b, kind: r.kind, reason: r.reason, from: r.from, to: r.to, col: cv('--rel-' + r.kind) || cv('--rel-related') }, 'rel');
      });
    } else {
      // overview: file-level edges exist but are only shown for the selected / hovered file;
      // the default view shows one aggregated edge per group pair
      const agg = new Map();
      m.rels.forEach((r) => {
        const a = nid(r.from), b = nid(r.to);
        if (a && b) add('r:' + r.from + '>' + r.to + ':' + r.kind, { source: a, target: b, kind: r.kind, reason: r.reason, from: r.from, to: r.to, col: cv('--rel-' + r.kind) || cv('--rel-related') }, 'rel');
        const ga = m.fileGroup.get(r.from), gb = m.fileGroup.get(r.to);
        if (!ga || !gb || ga === gb) return;
        const k = ga.n < gb.n ? ga.id + '>' + gb.id : gb.id + '>' + ga.id;
        if (!agg.has(k)) agg.set(k, { a: ga.n < gb.n ? ga : gb, b: ga.n < gb.n ? gb : ga, list: [] });
        agg.get(k).list.push(`${disp(r.from)} → ${disp(r.to)} (${r.kind})`);
      });
      agg.forEach((v, k) => {
        const n = v.list.length;
        add('ra:' + k, { source: 'g:' + v.a.id, target: 'g:' + v.b.id, w: Math.min(4, 1.2 + n * 0.5), cd: arcDist(pos.get('g:' + v.a.id), pos.get('g:' + v.b.id)), label: n > 1 ? String(n) : '', title: `${v.a.n}. ${v.a.title} ↔ ${v.b.n}. ${v.b.title} · ${n} relationship${n > 1 ? 's' : ''}`, pairs: v.list.slice(0, 8), more: Math.max(0, n - 8) }, 'agg');
      });
    }
  }
  if (!focus) placeLabels(want, pos);
  // diff against existing
  const first = cy.nodes().length === 0;
  cy.batch(() => {
    cy.elements().forEach((el) => { if (!want.has(el.id())) el.remove(); });
    // nodes first
    want.forEach((w, id) => {
      if (w.data.source) return;
      let n = cy.getElementById(id);
      const p = pos.get(id) || { x: 0, y: 0 };
      const bp = w.data.type === 'badge' ? (() => { const q = pos.get(w.data.anchor); return q ? { x: q.x + w.data.dx, y: q.y + w.data.dy } : p; })() : p;
      if (n.empty()) { n = cy.add({ group: 'nodes', data: { id, ...w.data }, position: { x: bp.x, y: bp.y } }); }
      else {
        n.data(w.data);
        if (nodeKeyChanged) { if (first) n.position(bp); else n.animate({ position: bp }, { duration: 420, easing: 'ease-in-out-cubic' }); }
      }
      ['collapsed', 'fl', 'lbl-top', 'lbl-hide'].forEach((c) => n.toggleClass(c, w.classes.split(' ').includes(c)));
    });
    want.forEach((w, id) => {
      if (!w.data.source) return;
      const e = cy.getElementById(id);
      if (e.empty()) cy.add({ group: 'edges', data: { id, ...w.data }, classes: w.classes });
      else e.data(w.data);
    });
  });
  targetPts = [];
  want.forEach((w, id) => { if (!w.data.source && w.data.type !== 'badge') { const p = pos.get(id); if (p) targetPts.push(fitItem(p, w.data)); } });
  const struct = nodeKeyChanged;
  if (struct) {
    curKey = structKey; lastLayoutAt = Date.now();
    const focusChanged = (wasFocus || null) !== (focus ? focus.id : null);
    curFocus = focus ? focus.id : null;
    if (first || focusChanged || !userMoved) {
      fit(!first);
      if (focusChanged) userMoved = false;
    }
  }
  curFocus = focus ? focus.id : null;
  applyHighlight();
  scaleBadges();
  scaleLabels();
}
// Labels of neighbouring leaves must not overlap: higher-priority (risk, size) first; a label goes below its node, else above, else it is hidden until hover / selection
export function placeLabels(want, pos) {
  const boxes = []; // obstacles: node discs and the labels placed so far (model units)
  const hit = (a, b) => a.x1 < b.x2 && b.x1 < a.x2 && a.y1 < b.y2 && b.y1 < a.y2;
  const disc = (p, r) => ({ x1: p.x - r, x2: p.x + r, y1: p.y - r, y2: p.y + r });
  const files = [], groups = [];
  want.forEach((w, id) => {
    const d = w.data;
    if (d.source || d.type === 'badge') return;
    const p = pos.get(id); if (!p) return;
    if (d.type === 'file') files.push({ w, p, d });
    else {
      boxes.push(disc(p, (d.sz || 20) / 2));
      if (d.type === 'group') groups.push({ w, p, d, disc: boxes[boxes.length - 1] });
    }
  });
  files.forEach((o) => boxes.push(disc(o.p, (o.d.sz || 20) / 2)));
  // a group label goes below its node, else above (it must not sit on file discs or other group labels); below if neither is free
  groups.forEach((o) => {
    // model-unit label size at the zoom the view will have: font and wrap width are counter-scaled (scaleLabels), titles wrap at 170px
    const zz = cy && cy.nodes().length ? Math.min(1.15, cy.zoom()) : 0.8, fs = Math.max(13, 12 / zz), tw = 170 / Math.min(1, zz), cpl = Math.max(6, Math.floor(tw / (fs * 0.6)));
    const lines = String(o.d.label).split('\n').reduce((a, l) => a + Math.max(1, Math.ceil(l.length / cpl)), 0);
    const longest = String(o.d.label).split('\n').reduce((a, l) => Math.max(a, l.length), 1), wd = (longest > cpl ? tw : longest * fs * 0.6) + 10, r = (o.d.sz || 40) / 2, h = 7 + lines * fs * 1.3 + 4;
    const below = { x1: o.p.x - wd / 2, x2: o.p.x + wd / 2, y1: o.p.y + r, y2: o.p.y + r + h };
    const above = { x1: below.x1, x2: below.x2, y1: o.p.y - r - h, y2: o.p.y - r };
    const free = (b) => boxes.every((x) => x === o.disc || !hit(b, x));
    const nhit = (b) => boxes.filter((x) => x !== o.disc && hit(b, x)).length;
    if (free(below) || (!free(above) && nhit(below) <= nhit(above))) boxes.push(below);
    else { boxes.push(above); o.w.classes = (o.w.classes || '') + ' lbl-top'; }
  });
}
export function scaleBadges() {
  if (!cy) return;
  const k = Math.min(2.2, Math.max(1, 0.85 / cy.zoom()));
  cy.nodes('[type="badge"]').forEach((n) => { const wk = n.data('wk') || 1, base = n.data('sz') || 15; n.style({ width: base * k * (wk > 1 ? wk : 1), height: base * k, 'font-size': (base < 15 ? 8 : 9) * k }); });
}
// Rendered label size never drops below 11px: labels are counter-scaled with the zoom, and low-priority ones are hidden instead of shrunk.
// Files with findings or medium / high risk always keep their label; low-risk test files lose theirs first. Long names get middle truncation.
export const LABEL_MIN_PX = 11;
let labelRaf = 0;
export function scaleLabels() {
  if (!cy) return;
  const z = cy.zoom();
  cy.batch(() => {
    cy.nodes('[type="group"]').style({ 'font-size': Math.max(13, 12 / z), 'text-max-width': 170 / Math.min(1, z) });
    cy.nodes('[type="ghost"]').style({ 'font-size': Math.max(LABEL_MIN_PX, 11 / z), 'text-max-width': 150 / z });
  });
  if (!labelRaf) labelRaf = requestAnimationFrame(() => { labelRaf = 0; layoutLabels(); });
}
export function labelPx(risk) { return risk === 'high' ? 14 : risk === 'medium' ? 12 : LABEL_MIN_PX; }
export function layoutLabels() {
  if (!cy) return;
  const z = cy.zoom();
  const files = cy.nodes('[type="file"]');
  if (!files.length) return;
  const hit = (a, b) => a.x1 < b.x2 && b.x1 < a.x2 && a.y1 < b.y2 && b.y1 < a.y2;
  const boxes = [], own = new Map();
  cy.nodes().forEach((n) => {
    const d = n.data(); if (d.type === 'badge') return;
    const p = n.position(), r = (d.sz || 20) / 2, b = { x1: p.x - r, x2: p.x + r, y1: p.y - r, y2: p.y + r };
    boxes.push(b); own.set(n.id(), b);
    if (d.type === 'group' && d.label) { // the group label (its size is also counter-scaled)
      const fs = Math.max(13, 12 / z), tw = 170 / Math.min(1, z), lines = String(d.label).split('\n'), cpl = Math.max(6, Math.floor(tw / (fs * 0.6)));
      const nl = lines.reduce((a, l) => a + Math.max(1, Math.ceil(l.length / cpl)), 0), longest = lines.reduce((a, l) => Math.max(a, l.length), 1);
      const wd = (longest > cpl ? tw : longest * fs * 0.6) + 10, h = 7 + nl * fs * 1.3 + 4, top = n.hasClass('lbl-top');
      boxes.push({ x1: p.x - wd / 2, x2: p.x + wd / 2, y1: top ? p.y - r - h : p.y + r, y2: top ? p.y - r : p.y + r + h });
    }
  });
  const focus = !!curFocus;
  const order = files.toArray().map((n) => {
    const d = n.data();
    return { n, d, must: focus ? true : d.prio > 0 || d.nf > 0 || d.risk === 'high' || d.risk === 'medium', rank: (d.kind === 'test' ? 0 : 1) * 1e6 + (d.sz || 0) };
  }).sort((a, b) => (b.must - a.must) || (b.d.prio || 0) - (a.d.prio || 0) || b.rank - a.rank || String(a.d.path).localeCompare(String(b.d.path)));
  cy.batch(() => {
    order.forEach((o) => {
      const { n, d } = o, px = labelPx(d.risk), maxPx = focus ? 230 : o.must ? 190 : 150;
      const chars = Math.max(8, Math.floor((maxPx - 8) / (px * 0.58)));
      const txt = midTrunc(d.full || d.label, chars);
      const wpx = Math.min(maxPx, txt.length * px * 0.58 + 8);
      const wd = wpx / z, h = (px * 1.45) / z, g = 3 / z, p = n.position(), r = (d.sz || 20) / 2, me = own.get(n.id());
      const below = { x1: p.x - wd / 2, x2: p.x + wd / 2, y1: p.y + r + g, y2: p.y + r + g + h };
      const above = { x1: below.x1, x2: below.x2, y1: p.y - r - g - h, y2: p.y - r - g };
      const free = (b) => boxes.every((x) => x === me || !hit(b, x));
      let cls = '';
      if (free(below)) boxes.push(below);
      else if (free(above)) { boxes.push(above); cls = 'top'; }
      else if (o.must) { boxes.push(below); } // never hide a label that matters, even when it has to touch a neighbour
      else cls = 'hide';
      if (n.data('label') !== txt) n.data('label', txt);
      n.toggleClass('lbl-top', cls === 'top'); n.toggleClass('lbl-hide', cls === 'hide');
      n.style({ 'font-size': px / z, 'text-max-width': wpx / z });
    });
  });
}
// file-level relationship edges: only for the selected / hovered file, or everything in focus mode
export function updateRelVisibility() {
  if (!cy) return;
  const selPath = ui.sel.type === 'file' ? ui.sel.path : null;
  cy.batch(() => {
    cy.edges('.rel').forEach((e) => {
      const d = e.data();
      const on = !!curFocus || d.from === selPath || d.to === selPath || (hoverPath && (d.from === hoverPath || d.to === hoverPath));
      e.toggleClass('show', !!on);
    });
  });
}
export let targetPts = null;
export function insets() {
  const tb = $('toolbar'), lg = $('legend'), cr = $('crumbs');
  const top = Math.max(tb && !tb.hidden ? tb.offsetHeight + 12 : 0, cr && !cr.hidden ? cr.offsetHeight + 12 : 0) + 10;
  const bottom = (lg && !lg.hidden ? lg.offsetHeight + 12 + 10 : 16); // label extents are added per node in fitBox
  return { top, bottom, side: 36 };
}
// a node's position plus what it needs on screen: radius, label width / height (labels are counter-scaled, so they depend on the zoom)
export function fitItem(p, d) { return { x: p.x, y: p.y, r: (d.sz || 20) / 2, type: d.type, label: String(d.label || ''), tw: d.tw || 100 }; }
export function fitBox(items, z) {
  let x1 = Infinity, x2 = -Infinity, y1 = Infinity, y2 = -Infinity;
  items.forEach((it) => {
    let half = it.r, below = it.r, above = it.r;
    const lines = it.label.split('\n');
    const longest = Math.max(...lines.map((l) => l.length), 1);
    if (it.type === 'group') {
      const fs = Math.max(13, 12 / z), tw = 170 / Math.min(1, z), cpl = Math.max(6, tw / (fs * 0.6));
      const n = lines.reduce((a, l) => a + Math.max(1, Math.ceil(l.length / cpl)), 0);
      half = Math.max(it.r, Math.min(tw, longest * fs * 0.6) / 2 + 4); below = it.r + 7 + n * fs * 1.3 + 6;
    } else if (it.type === 'file' || it.type === 'ghost') {
      const px = it.type === 'ghost' ? 11 : 12, maxPx = curFocus ? 230 : 170; // labels are counter-scaled: their model size is px / zoom
      half = Math.max(it.r, Math.min(maxPx, longest * px * 0.58 + 8) / z / 2 + 3); below = it.r + (6 + px * 1.45) / z;
    }
    x1 = Math.min(x1, it.x - half); x2 = Math.max(x2, it.x + half); y1 = Math.min(y1, it.y - above); y2 = Math.max(y2, it.y + below);
  });
  return { x1, x2, y1, y2 };
}
export function fit(animate) {
  if (!cy) return;
  cy.resize();
  let items = targetPts;
  if (!items || !items.length) items = cy.nodes().filter((n) => n.data('type') !== 'badge').map((n) => fitItem(n.position(), n.data()));
  if (!items.length) return;
  const ins = insets(), w = cy.width(), h = cy.height();
  const solve = (z) => { const b = fitBox(items, z); return { b, z: Math.min((w - 2 * ins.side) / Math.max(1, b.x2 - b.x1), (h - ins.top - ins.bottom) / Math.max(1, b.y2 - b.y1), items.length <= 6 ? 0.8 : 1.15) }; };
  let z = 1, r = solve(z);
  for (let i = 0; i < 8; i++) { const n = solve(r.z); if (Math.abs(n.z - r.z) < 0.002) { r = n; break; } r = n; }
  z = Math.max(Math.min(r.z, solve(r.z).z), cy.minZoom());
  const b = fitBox(items, z);
  const cyc = ins.top + (h - ins.top - ins.bottom) / 2;
  const pan = { x: w / 2 - (z * (b.x1 + b.x2)) / 2, y: cyc - (z * (b.y1 + b.y2)) / 2 };
  if (animate) cy.animate({ zoom: z, pan }, { duration: 380 }); else { cy.zoom(z); cy.pan(pan); }
}
export function centerOn(id, zoomMin) {
  if (!cy) return;
  const n = cy.getElementById(id);
  if (n.empty()) return;
  const ins = insets(), w = cy.width(), h = cy.height();
  const z = Math.max(cy.zoom(), zoomMin || 0.9), p = n.position();
  const pan = { x: w / 2 - z * p.x, y: ins.top + (h - ins.top - ins.bottom) / 2 - z * p.y };
  cy.animate({ zoom: z, pan }, { duration: 320 });
}

export function applyHighlight() {
  if (!cy) return;
  const m = model();
  const cs = commitSet(), ss = searchSet(m), sv = sinceSet(m);
  const lit = (p) => (!cs || cs.has(p)) && (!ss || ss.has(p)) && (!sv || sv.has(p));
  const selPath = ui.sel.type === 'file' ? ui.sel.path : null;
  const selNeighbors = new Set();
  if (selPath) { (m.relOut.get(selPath) || []).forEach((r) => selNeighbors.add(r.to)); (m.relIn.get(selPath) || []).forEach((r) => selNeighbors.add(r.from)); }
  const csPending = ui.commit && !cs;
  cy.batch(() => {
    cy.elements().removeClass('dim hl match touched nb faded sel viewed noise');
    cy.nodes().forEach((n) => {
      const d = n.data();
      if (d.type === 'file') {
        const l = lit(d.path) && !csPending;
        if ((cs || ss || sv || csPending) && !l) n.addClass('dim');
        const ff = m.byPath.get(d.path);
        if (ff && (ff.noise_ratio || 0) >= 1) n.addClass('noise');
        if (ss && ss.has(d.path)) n.addClass('match');
        if (cs && cs.has(d.path)) n.addClass('touched');
        if (selPath && selNeighbors.has(d.path)) n.addClass('nb');
        if (selPath === d.path) n.addClass('sel');
        if (ui.reviewed.has(d.path)) n.addClass('viewed');
      } else if (d.type === 'badge') {
        if (d.path && (cs || ss || sv || csPending) && !(lit(d.path) && !csPending)) n.addClass('dim');
      } else if (d.type === 'group') {
        const g = m.groupById.get(d.gid);
        if (g && (cs || ss || sv || csPending) && !g.files.some((p) => lit(p) && !csPending)) n.addClass('dim');
        if (ui.sel.type === 'group' && ui.sel.id === d.gid) n.addClass('sel');
      } else if (d.type === 'root' && ui.sel.type === 'pr') n.addClass('sel');
    });
    cy.edges().forEach((e) => {
      const d = e.data();
      const sN = cy.getElementById(d.source), tN = cy.getElementById(d.target);
      if (sN.hasClass('dim') || tN.hasClass('dim')) e.addClass('dim');
      if (e.hasClass('agg') && ui.sel.type === 'group' && (d.source === 'g:' + ui.sel.id || d.target === 'g:' + ui.sel.id)) e.addClass('hl');
      if (e.hasClass('rel') && selPath) { if (d.from === selPath || d.to === selPath) e.addClass('hl'); else e.addClass('faded'); }
    });
  });
  updateRelVisibility();
}

export const setUserMoved = (v) => { userMoved = v; return v; };
