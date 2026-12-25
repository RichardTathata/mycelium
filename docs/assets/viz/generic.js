// The generic renderer: draws any version-2 flow trace (docs/examples/traces/FORMAT.md) in the visual
// vocabulary — one glyph per component kind, one motion per message kind, one colour per layer — as SVG.
// A plain ES module with no DOM access of its own: it returns a display list and an SVG string, and the
// flow player (docs/assets/flow-player.js) puts that string in the page. So the seek test runs under node.
//
// Seeking is a pure function: frameAt(model, t, opts) reads only the trace, `t` and the layout options.
//   * State: start from the latest keyframe at or before `t` (or the header), and fold in, in `seq` order,
//     every event whose `seq` is above the keyframe's and whose `t` is at or before `t`.
//   * Glides: every `msg` event with t − 750 < t_e ≤ t, from the whole file, keyframe or not, drawn at
//     (t − t_e) / 750 along its edge. A glide's ending (its outcome) is drawn from its own event.
// No randomness, no state carried between frames.
//
// Layout (vocabulary §2.6): landscape 720×400 at 560 CSS px and above, portrait 400×640 below, from each
// component's x,y (landscape) and x2,y2 (portrait; derived by swapping the axes when absent). Text never
// renders below 11 CSS px nor a glyph radius below 16: the sizes are set in logical units from the scale
// the player measures. A rule id that does not fit on stage moves to the caption line.

export const GLIDE_MS = 750;
export const PORTRAIT_BELOW_PX = 560;
export const LAYOUTS = { landscape: { W: 720, H: 400 }, portrait: { W: 400, H: 640 } };
export const MAX_GLYPHS = 12;
export const TEXT_FLOOR_PX = 11;
export const RADIUS_FLOOR_PX = 16;

// The closed lists (vocabulary §2.1, §2.2, §3.2). Anything else is refused.
export const GLYPH_KINDS = ['node', 'gateway', 'provider', 'capability', 'store', 'operator', 'client'];
export const MSG_KINDS = ['kv_write', 'gossip', 'anti_entropy', 'signal', 'propose', 'vote', 'decide', 'install',
  'call', 'receipt', 'seal', 'deposit', 'withdraw', 'command'];
export const OUTCOMES = ['delivered', 'refused', 'superseded', 'suppressed', 'timeout', 'empty'];
export const LAYERS = ['I', 'II', 'III', 'IV', 'companion', 'gateway', 'audit'];
export const STATE_PROPS = ['value', 'held', 'suspect', 'dead', 'ttl_ms', 'elected', 'rule'];
export const DECORATIONS = {
  chip: ['name', 'fill'], slot: ['slot', 'value'], quorum: ['of', 'filled'],
  mandate: ['scope', 'window_ms', 'revoked'], chain: ['length', 'broken_at'], buckets: ['n', 'stale', 'differ'],
  trace: ['length', 'differs_at'], cards: ['ids', 'held'], bins: ['stages', 'counts'], gauge: ['fill'],
  floor: ['name', 'floor', 'ceiling', 'count'], cert: ['admitted', 'revoked'], offers: ['count', 'awarded'],
};
export const EVENT_KINDS = ['msg', 'state', 'add', 'remove', 'step', 'keyframe', 'note'];
const CHIP_FILLS = ['none', 'hollow', 'installing', 'filled'];
const DEFAULT_LAYER = {
  kv_write: 'I', gossip: 'I', anti_entropy: 'I', signal: 'II', propose: 'III', vote: 'III', decide: 'III',
  install: 'IV', call: 'gateway', receipt: 'I', seal: 'audit', deposit: 'companion', withdraw: 'companion',
  command: 'gateway',
};

/** A scene this renderer will not draw; the message names the line and the reason. */
export class SceneError extends Error {}

const isNum = (v) => typeof v === 'number' && Number.isFinite(v);
const clone = (v) => JSON.parse(JSON.stringify(v));

/**
 * Check a parsed version-2 trace ({ header, events }) against the closed lists and return the model the
 * frames are drawn from. Throws SceneError on the first problem.
 */
export function prepare(trace) {
  const { header } = trace;
  const fail = (m) => { throw new SceneError(m); };
  if (!Array.isArray(header.components) || !header.components.length) fail('the header has no components');
  const comps = new Map();
  for (const c of header.components) {
    if (typeof c.id !== 'string' || !c.id) fail('a component has no id');
    if (comps.has(c.id)) fail(`component ${c.id} is named twice`);
    if (!GLYPH_KINDS.includes(c.kind)) fail(`component ${c.id}: kind ${JSON.stringify(c.kind)} is not a glyph kind`);
    if (c.layer !== undefined && !LAYERS.includes(c.layer)) fail(`component ${c.id}: layer ${JSON.stringify(c.layer)} is not a colour token`);
    for (const k of ['x', 'y']) if (!isNum(c[k]) || c[k] < 0 || c[k] > 1) fail(`component ${c.id}: ${k} must be a fraction of the stage`);
    if ((c.x2 === undefined) !== (c.y2 === undefined)) fail(`component ${c.id}: give both x2 and y2, or neither`);
    for (const d of c.decorations || []) checkDeco(d.deco, d, `component ${c.id}`);
    comps.set(c.id, c);
  }
  const groups = new Map();
  for (const g of header.groups || []) {
    if (comps.has(g.id) || groups.has(g.id)) fail(`group ${g.id} reuses an id`);
    if (!Array.isArray(g.members) || !g.members.every((m) => comps.has(m))) fail(`group ${g.id}: a member is not a component`);
    for (const d of g.decorations || []) {
      if (d.deco !== 'floor') fail(`group ${g.id}: a group ring carries only the floor decoration`);
      checkDeco(d.deco, d, `group ${g.id}`);
    }
    groups.set(g.id, g);
  }
  for (const e of header.edges || []) if (!comps.has(e.from) || !comps.has(e.to)) fail(`edge ${e.id}: an end is not a component`);
  const steps = (header.steps || []).slice().sort((a, b) => a.n - b.n);
  if (!steps.length) fail('the header has no steps');
  steps.forEach((s, i) => {
    if (s.n !== i + 1) fail(`steps must be numbered 1..${steps.length}`);
    if (!isNum(s.t)) fail(`step ${s.n} has no start time`);
    if (i && s.t < steps[i - 1].t) fail(`step ${s.n} starts before step ${s.n - 1}`);
    if (typeof s.alt !== 'string' || !s.alt.trim()) fail(`step ${s.n} has no alt text`);
    if (typeof s.label !== 'string' || !s.label) fail(`step ${s.n} has no label`);
    if (s.at !== undefined && !comps.has(s.at) && !groups.has(s.at)) fail(`step ${s.n}: at ${s.at} is not a component`);
  });

  const events = trace.events.slice();
  let lastSeq = -Infinity, lastT = -Infinity;
  const keyframes = [];
  const known = (id) => comps.has(id) || groups.has(id);
  events.forEach((e) => {
    const where = `event seq ${e.seq}`;
    if (!isNum(e.seq) || e.seq <= lastSeq) fail(`${where}: seq must rise through the file`);
    if (!isNum(e.t) || e.t < 0) fail(`${where}: no time`);
    if (e.t < lastT) fail(`${where}: t goes backwards in seq order`);
    lastSeq = e.seq; lastT = e.t;
    if (!EVENT_KINDS.includes(e.ev)) fail(`${where}: ev ${JSON.stringify(e.ev)} is not an event kind`);
    if (e.ev === 'msg') {
      if (!MSG_KINDS.includes(e.kind)) fail(`${where}: kind ${JSON.stringify(e.kind)} is not a message kind`);
      if (e.outcome !== undefined && !OUTCOMES.includes(e.outcome)) fail(`${where}: outcome ${JSON.stringify(e.outcome)} is not an outcome`);
      if (!comps.has(e.from) || !comps.has(e.to)) fail(`${where}: from/to must be components`);
      if (e.layer !== undefined && !LAYERS.includes(e.layer)) fail(`${where}: layer ${JSON.stringify(e.layer)} is not a colour token`);
    } else if (e.ev === 'state') {
      if (!known(e.on)) fail(`${where}: on ${JSON.stringify(e.on)} is not a component`);
      if (e.deco !== undefined) checkDeco(e.deco, e.set || {}, where);
      else for (const k of Object.keys(e.set || {})) if (!STATE_PROPS.includes(k)) fail(`${where}: ${k} is not a state property`);
    } else if (e.ev === 'add' || e.ev === 'remove') {
      if (!comps.has(e.on)) fail(`${where}: on ${JSON.stringify(e.on)} is not a component`);
    } else if (e.ev === 'step') {
      if (!steps[e.n - 1]) fail(`${where}: step ${e.n} is not in the header`);
      if (steps[e.n - 1].t !== e.t) fail(`${where}: step ${e.n} is at ${e.t}, the header says ${steps[e.n - 1].t}`);
    } else if (e.ev === 'keyframe') {
      if (!e.state || typeof e.state !== 'object') fail(`${where}: a keyframe carries a state`);
      keyframes.push(e);
    }
  });
  const duration = Math.max(header.duration_ms || 0, lastT === -Infinity ? 0 : lastT + GLIDE_MS);
  const model = { header, comps, groups, steps, events, keyframes, duration, msgs: events.filter((e) => e.ev === 'msg') };
  // A keyframe supplied in the file must be what a seek from 0 would fold, or seeking to it draws a different frame.
  for (const k of keyframes) {
    const st = initialState(model);
    for (const e of events) {
      if (e.seq >= k.seq) break;
      if (e.ev !== 'keyframe') apply(st, e);
    }
    if (!same(st, k.state)) fail(`the keyframe at seq ${k.seq} is not the fold of the events before it`);
  }
  const peak = peakGlyphs(model);
  if (peak > MAX_GLYPHS) fail(`up to ${peak} glyphs are on stage at once; the cap is ${MAX_GLYPHS}`);
  return model;
}

/** Deep equality of two JSON values, ignoring key order. */
function same(a, b) {
  if (a === b) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a), kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && same(a[k], b[k]));
}

function checkDeco(name, props, where) {
  const allowed = DECORATIONS[name];
  if (!allowed) throw new SceneError(`${where}: ${JSON.stringify(name)} is not a decoration`);
  for (const k of Object.keys(props)) {
    if (k === 'deco') continue;
    if (!allowed.includes(k)) throw new SceneError(`${where}: ${name} has no property ${k}`);
  }
  if (name === 'chip' && props.fill !== undefined && !CHIP_FILLS.includes(props.fill)) {
    throw new SceneError(`${where}: chip fill ${JSON.stringify(props.fill)} is not one of ${CHIP_FILLS.join(', ')}`);
  }
}

/** The state before any event: what the header declares. */
export function initialState(model) {
  const comps = {}, decos = {};
  for (const c of model.header.components) {
    comps[c.id] = { visible: !c.hidden };
    for (const d of c.decorations || []) { const { deco, ...p } = d; (decos[c.id] ||= {})[deco] = p; }
  }
  for (const g of model.header.groups || []) {
    for (const d of g.decorations || []) { const { deco, ...p } = d; (decos[g.id] ||= {})[deco] = p; }
  }
  return { comps, decos, step: 0, labels: {}, note: null };
}

/** Fold one event into a state (mutates `st`). `msg` changes no state: its ending is drawn from the event. */
export function apply(st, e) {
  if (e.ev === 'state') {
    if (e.deco) { const box = (st.decos[e.on] ||= {}); box[e.deco] = { ...(box[e.deco] || {}), ...e.set }; }
    else {
      st.comps[e.on] = { ...st.comps[e.on], ...e.set };
    }
    const rule = e.rule || (e.set && e.set.rule);
    if (typeof rule === 'string') st.labels[e.on] = rule;
  } else if (e.ev === 'add') st.comps[e.on] = { ...st.comps[e.on], visible: true };
  else if (e.ev === 'remove') st.comps[e.on] = { ...st.comps[e.on], visible: false };
  else if (e.ev === 'step') { st.step = e.n; st.labels = {}; st.note = null; }
  else if (e.ev === 'note') st.note = e.text;
  else if (e.ev === 'msg' && e.rule) st.labels[e.to] = e.rule;
}

/** The folded state at `t`: from the latest keyframe at or before it (unless told not to), else from 0. */
export function stateAt(model, t, { useKeyframes = true } = {}) {
  let st = initialState(model), after = -Infinity;
  if (useKeyframes) {
    for (const k of model.keyframes) if (k.t <= t && k.seq > after) { st = clone(k.state); after = k.seq; }
  }
  for (const e of model.events) {
    if (e.t > t) break; // t never falls in seq order (prepare checks), so nothing later can be due
    if (e.seq <= after || e.ev === 'keyframe') continue;
    apply(st, e);
  }
  return st;
}

/**
 * A copy of the model with a keyframe at each of `times` (ascending ms), each the fold of every event before
 * it in the file. A keyframe goes before the first event at or after its time, so an event at exactly a
 * keyframe's `t` is ordered after it: the case a fold by time instead of by `seq` would drop.
 */
export function withKeyframes(model, times) {
  const out = [], pending = [...times].sort((a, b) => a - b);
  let st = initialState(model), seq = 0, sub = 0;
  // Between two events, keyframes take rising fractional seqs, so the latest one is the one chosen.
  const push = (t) => out.push({ t, seq: seq + (++sub) / 1000, ev: 'keyframe', state: clone(st) });
  for (const e of model.events) {
    if (e.ev === 'keyframe') continue;
    while (pending.length && e.t >= pending[0]) push(pending.shift());
    apply(st, e); seq = e.seq; sub = 0; out.push(e);
  }
  while (pending.length) push(pending.shift());
  return { ...model, events: out, keyframes: out.filter((e) => e.ev === 'keyframe') };
}

function peakGlyphs(model) {
  const st = initialState(model);
  const count = () => Object.values(st.comps).filter((c) => c.visible).length;
  let peak = count();
  for (const e of model.events) { apply(st, e); peak = Math.max(peak, count()); }
  return peak;
}

/** The layout name for a container `px` CSS pixels wide. */
export function layoutFor(px) { return px < PORTRAIT_BELOW_PX ? 'portrait' : 'landscape'; }

/** A component's position in logical units for a layout (portrait derived by swapping axes when absent). */
export function position(c, layout) {
  const { W, H } = LAYOUTS[layout];
  if (layout === 'portrait') {
    const x = c.x2 !== undefined ? c.x2 : c.y, y = c.y2 !== undefined ? c.y2 : c.x;
    return { x: x * W, y: y * H };
  }
  return { x: c.x * W, y: c.y * H };
}

/** Sizes in logical units, so that nothing renders below the floors at `scale` CSS px per logical unit. */
export function sizes(scale) {
  const s = scale > 0 ? scale : 1;
  return {
    r: Math.max(22, RADIUS_FLOOR_PX / s),
    name: Math.max(12, TEXT_FLOOR_PX / s),
    mono: Math.max(11, TEXT_FLOOR_PX / s),
  };
}

const monoWidth = (text, size) => text.length * size * 0.62;

/** The step in force at `t` (0 before the first). */
export function stepAt(model, t) {
  let n = 0;
  for (const s of model.steps) if (s.t <= t) n = s.n;
  return n;
}

/** The last instant of step n: where reduced motion shows its still. */
export function endOfStep(model, n) {
  const next = model.steps[n];
  return next ? next.t - 1 : model.duration;
}

/**
 * The display list for `t`: a plain array, equal for equal inputs, which toSVG turns into markup.
 * opts: layout ('landscape' | 'portrait'), scale (CSS px per logical unit), motion (false: no glides and no
 * marching dash; the current step's messages are drawn as static arrows), useKeyframes.
 */
export function frameAt(model, t, { layout = 'landscape', scale = 1, motion = true, useKeyframes = true } = {}) {
  const st = stateAt(model, t, { useKeyframes });
  const { W, H } = LAYOUTS[layout];
  const z = sizes(scale);
  const pos = {};
  for (const c of model.header.components) pos[c.id] = position(c, layout);
  const list = [];
  const stepN = st.step;
  const stepStart = stepN ? model.steps[stepN - 1].t : 0;

  // Groups: a thin ring (a rounded box) around the visible members, with its floor decoration.
  for (const g of model.header.groups || []) {
    const ms = g.members.filter((m) => st.comps[m] && st.comps[m].visible).map((m) => pos[m]);
    if (!ms.length) continue;
    const pad = z.r + 14;
    const x0 = Math.min(...ms.map((p) => p.x)) - pad, x1 = Math.max(...ms.map((p) => p.x)) + pad;
    const y0 = Math.min(...ms.map((p) => p.y)) - pad, y1 = Math.max(...ms.map((p) => p.y)) + pad + z.name;
    list.push({ type: 'group', id: g.id, x: x0, y: y0, w: x1 - x0, h: y1 - y0, layer: g.layer || 'IV', label: g.label || '', size: z.name });
    const floor = st.decos[g.id] && st.decos[g.id].floor;
    if (floor) {
      const met = isNum(floor.count) && floor.count >= floor.floor;
      list.push({ type: 'floor', x: x0 + 2, y: y0 - z.mono, name: floor.name || '', floor: floor.floor, count: floor.count ?? 0,
        ceiling: floor.ceiling, met, layer: g.layer || 'IV', size: z.mono });
    }
  }

  // Edges: the routes the scene uses; live (marching dash) while a glide is on them.
  const inFlight = motion ? model.msgs.filter((e) => t - GLIDE_MS < e.t && e.t <= t) : [];
  const onEdge = (e, m) => (m.from === e.from && m.to === e.to) || (m.from === e.to && m.to === e.from);
  for (const e of model.header.edges || []) {
    if (!st.comps[e.from].visible || !st.comps[e.to].visible) continue;
    const live = inFlight.find((m) => onEdge(e, m));
    list.push({ type: 'edge', id: e.id, x1: pos[e.from].x, y1: pos[e.from].y, x2: pos[e.to].x, y2: pos[e.to].y,
      live: Boolean(live), layer: live ? (live.layer || DEFAULT_LAYER[live.kind]) : null,
      dash: live && motion ? -((t * 0.042) % 16) : 0 });
  }

  // Glyphs, with their state marks and decorations.
  for (const c of model.header.components) {
    const s = st.comps[c.id];
    if (!s.visible) continue;
    const p = pos[c.id];
    const pulse = motion && model.msgs.some((m) => m.kind === 'kv_write' && m.from === c.id && m.t <= t && t < m.t + 200);
    list.push({ type: 'glyph', id: c.id, kind: c.kind, x: p.x, y: p.y, r: z.r, layer: c.layer || 'IV', label: c.label || c.id,
      size: z.name, dead: Boolean(s.dead), suspect: Boolean(s.suspect), held: Boolean(s.held), elected: Boolean(s.elected),
      value: s.value ?? null, sealed: Boolean(c.sealed), pulse });
    const chip = st.decos[c.id] && st.decos[c.id].chip;
    if (chip && chip.fill && chip.fill !== 'none') {
      list.push({ type: 'chip', host: c.id, x: p.x + z.r + 8, y: p.y, name: chip.name || '', fill: chip.fill, layer: c.layer || 'IV', size: z.mono });
    }
  }

  // Rule labels: the rule that decided this step's change, under the glyph it changed (or to the caption).
  const captionRules = [];
  for (const [id, rule] of Object.entries(st.labels)) {
    if (!pos[id] || !st.comps[id] || !st.comps[id].visible) continue;
    const p = pos[id];
    const x = p.x + z.r + 8, y = p.y + z.r - 2;
    if (x + monoWidth(rule, z.mono) > W - 4) captionRules.push(rule);
    else list.push({ type: 'rule', on: id, x, y, text: rule, size: z.mono });
  }

  // Messages: glides in flight (motion), or this step's messages as static arrows (reduced motion).
  const shown = motion ? inFlight : model.msgs.filter((m) => m.t >= stepStart && m.t <= t);
  for (const m of shown) {
    const a = pos[m.from], b = pos[m.to];
    const layer = m.layer || DEFAULT_LAYER[m.kind];
    if (motion) {
      const k = (t - m.t) / GLIDE_MS;
      const q = along(a, b, k, z.r);
      list.push({ type: 'glide', seq: m.seq, kind: m.kind, x: q.x, y: q.y, angle: Math.atan2(b.y - a.y, b.x - a.x),
        p: k, layer, outcome: m.outcome || 'delivered', label: m.label || '', size: z.mono });
    } else {
      const s0 = along(a, b, 0, z.r), s1 = along(a, b, 1, z.r);
      list.push({ type: 'trail', seq: m.seq, kind: m.kind, x1: s0.x, y1: s0.y, x2: s1.x, y2: s1.y, layer, outcome: m.outcome || 'delivered' });
    }
  }
  // Outcome endings of this step's arrived messages that did not simply deliver.
  for (const m of model.msgs) {
    if (m.t < stepStart || m.t + GLIDE_MS > t || !m.outcome || m.outcome === 'delivered') continue;
    const end = along(pos[m.from], pos[m.to], 1, z.r);
    list.push({ type: 'end', seq: m.seq, outcome: m.outcome, x: end.x, y: end.y,
      angle: Math.atan2(pos[m.to].y - pos[m.from].y, pos[m.to].x - pos[m.from].x), reason: m.reason || '', size: z.mono });
  }

  // Step numerals: one per step begun, beside the glyph where it happens; they stay until the restart.
  const perHost = {};
  for (const s of model.steps) {
    if (s.n > stepN || !s.at) continue;
    const host = pos[s.at] || groupCorner(list, s.at);
    if (!host) continue;
    const k = (perHost[s.at] = (perHost[s.at] || 0) + 1) - 1;
    list.push({ type: 'numeral', n: s.n, x: host.x - z.r - 12 - k * (z.mono * 1.9), y: host.y - z.r - 4, current: s.n === stepN, size: z.mono });
  }

  const step = model.steps[stepN - 1];
  list.push({ type: 'caption', step: stepN, text: st.note || (step ? step.alt : ''), rules: captionRules });
  return list;
}

function groupCorner(list, id) {
  const g = list.find((i) => i.type === 'group' && i.id === id);
  return g ? { x: g.x + 30, y: g.y + 30 } : null;
}

// A point a fraction p of the way along a→b, stopping short of each glyph's rim.
function along(a, b, p, r) {
  const dx = b.x - a.x, dy = b.y - a.y, d = Math.hypot(dx, dy) || 1;
  const s = Math.min(0.45, (r + 2) / d), e = 1 - s;
  const q = s + (e - s) * Math.max(0, Math.min(1, p));
  return { x: a.x + dx * q, y: a.y + dy * q };
}

// ── SVG ──────────────────────────────────────────────────────────────────────────────────────────────

const esc = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const f = (n) => Math.round(n * 100) / 100;
const col = (layer) => `var(--l-${layer})`;
const MONO = 'var(--flow-mono, ui-monospace, SFMono-Regular, Menlo, Consolas, monospace)';
const BODY = 'var(--flow-body, system-ui, -apple-system, "Segoe UI", sans-serif)';

function text(x, y, s, { size, fill = 'var(--ink)', mono = false, anchor = 'middle', baseline = 'hanging', weight } = {}) {
  return `<text x="${f(x)}" y="${f(y)}" font-size="${f(size)}" fill="${fill}" font-family="${mono ? MONO : BODY}" text-anchor="${anchor}" dominant-baseline="${baseline}"${weight ? ` font-weight="${weight}"` : ''}>${esc(s)}</text>`;
}

function chipSVG(x, y, name, fill, layer, size, anchor = 'start') {
  const w = monoWidth(name, size) + 12, h = size + 6;
  const x0 = anchor === 'start' ? x : x - w / 2;
  const filled = fill === 'filled';
  const dash = fill === 'installing' ? ' stroke-dasharray="3 2"' : '';
  return `<g class="flow-chip flow-chip--${fill}"><rect x="${f(x0)}" y="${f(y - h / 2)}" width="${f(w)}" height="${f(h)}" rx="4" stroke="${col(layer)}" stroke-width="1.5" fill="${filled ? col(layer) : 'var(--bg)'}"${dash}/>`
    + text(x0 + w / 2, y + 0.5, name, { size, mono: true, fill: filled ? 'var(--bg)' : col(layer), baseline: 'central' }) + '</g>';
}

function glyphSVG(g) {
  const stroke = g.dead ? 'var(--muted)' : col(g.layer);
  const dash = g.suspect ? ' stroke-dasharray="4 3"' : '';
  const sw = g.pulse ? 4 : 2;
  const { x, y, r } = g;
  let s = `<g class="flow-glyph flow-glyph--${g.kind}" data-id="${esc(g.id)}">`;
  if (g.kind === 'store') {
    const w = r * 1.36, h = r * 1.64, e = r * 0.23;
    s += `<path d="M${f(x - w / 2)},${f(y - h / 2 + e)} L${f(x - w / 2)},${f(y + h / 2 - e)} A${f(w / 2)},${f(e)} 0 0 0 ${f(x + w / 2)},${f(y + h / 2 - e)} L${f(x + w / 2)},${f(y - h / 2 + e)}" fill="var(--surface)" stroke="${stroke}" stroke-width="${sw}"${dash}/>`;
    s += `<ellipse cx="${f(x)}" cy="${f(y - h / 2 + e)}" rx="${f(w / 2)}" ry="${f(e)}" fill="var(--surface)" stroke="${stroke}" stroke-width="${sw}"/>`;
    if (g.sealed) s += `<circle cx="${f(x + w / 2 + 3)}" cy="${f(y - h / 2 + 3)}" r="5" fill="var(--surface)" stroke="${stroke}" stroke-width="1.5"/>`;
  } else if (g.kind === 'operator' || g.kind === 'client') {
    const h = r * 1.2;
    const d = g.kind === 'client'
      ? `M${f(x - h / 2)},${f(y - h / 2)} L${f(x + h / 2 - 8)},${f(y - h / 2)} L${f(x + h / 2)},${f(y - h / 2 + 8)} L${f(x + h / 2)},${f(y + h / 2)} L${f(x - h / 2)},${f(y + h / 2)} Z`
      : `M${f(x - h / 2)},${f(y - h / 2)} h${f(h)} v${f(h)} h${f(-h)} Z`;
    s += `<path d="${d}" fill="var(--surface)" stroke="${stroke}" stroke-width="${sw}"/>`;
    if (g.kind === 'operator') s += text(x, y, '>_', { size: g.size * 0.9, mono: true, fill: stroke, baseline: 'central' });
  } else if (g.kind === 'capability') {
    s += chipSVG(x, y, g.label, 'filled', g.layer, g.size, 'middle');
  } else {
    s += `<circle cx="${f(x)}" cy="${f(y)}" r="${f(r)}" fill="var(--surface)" stroke="${stroke}" stroke-width="${sw}"${dash}/>`;
    if (g.kind === 'gateway') s += `<line x1="${f(x + r + 2)}" y1="${f(y - r * 0.55)}" x2="${f(x + r + 2)}" y2="${f(y + r * 0.55)}" stroke="${stroke}" stroke-width="6"/>`;
  }
  if (g.dead) {
    const k = r * 0.6;
    s += `<path d="M${f(x - k)},${f(y - k)} L${f(x + k)},${f(y + k)} M${f(x + k)},${f(y - k)} L${f(x - k)},${f(y + k)}" stroke="var(--muted)" stroke-width="2"/>`;
  }
  if (g.held) s += `<rect x="${f(x + r * 0.64)}" y="${f(y - r)}" width="7" height="7" fill="${stroke}"/>`;
  if (g.elected) s += `<path class="flow-elected" d="M${f(x - 5)},${f(y - r - 7)} L${f(x + 5)},${f(y - r - 7)} L${f(x)},${f(y - r - 1)} Z" fill="${col(g.layer)}"/>`;
  if (g.kind !== 'capability') s += text(x, y + r + 6, g.label, { size: g.size });
  if (g.value !== null && g.value !== undefined) s += text(x, y, String(g.value), { size: g.size * 0.8, mono: true, baseline: 'central' });
  return s + '</g>';
}

function glideSVG(m) {
  const c = col(m.layer);
  const hollow = m.outcome === 'suppressed' ? ' fill-opacity="0.35"' : '';
  const rot = (d) => `transform="rotate(${f((m.angle * 180) / Math.PI)} ${f(m.x)} ${f(m.y)})"`;
  switch (m.kind) {
    case 'gossip': case 'anti_entropy': case 'seal': case 'deposit': case 'withdraw':
      return `<rect class="flow-glide flow-glide--${m.kind}" x="${f(m.x - 5)}" y="${f(m.y - 4)}" width="10" height="8" rx="2" fill="${c}"${hollow}/>`;
    case 'install':
      return chipSVG(m.x, m.y, m.label || 'cap', 'installing', m.layer, m.size, 'middle');
    case 'signal':
      return `<circle class="flow-glide flow-glide--signal" cx="${f(m.x)}" cy="${f(m.y)}" r="4" fill="${c}"${hollow}/>`;
    case 'propose': case 'decide':
      return `<rect class="flow-glide flow-glide--${m.kind}" x="${f(m.x - 5)}" y="${f(m.y - 5)}" width="10" height="10" fill="${c}" transform="rotate(45 ${f(m.x)} ${f(m.y)})"/>`;
    case 'vote':
      return `<path class="flow-glide flow-glide--vote" d="M${f(m.x + 6)},${f(m.y)} L${f(m.x - 5)},${f(m.y - 5)} L${f(m.x - 5)},${f(m.y + 5)} Z" fill="${c}" ${rot()}/>`;
    case 'command':
      return text(m.x, m.y, '>_', { size: m.size, mono: true, fill: c, baseline: 'central', weight: 600 });
    case 'call': case 'receipt': case 'kv_write': default:
      return `<path class="flow-glide flow-glide--${m.kind}" d="M${f(m.x - 9)},${f(m.y)} L${f(m.x + 4)},${f(m.y)} M${f(m.x)},${f(m.y - 4)} L${f(m.x + 6)},${f(m.y)} L${f(m.x)},${f(m.y + 4)}" stroke="${c}" stroke-width="2" fill="none" ${rot()}/>`;
  }
}

/** Markup for a display list, inside an <svg> whose viewBox is the layout's logical size. */
export function toSVG(list, layout = 'landscape') {
  const { W, H } = LAYOUTS[layout];
  let s = `<rect x="0" y="0" width="${W}" height="${H}" fill="var(--bg)"/>`;
  for (const i of list) {
    if (i.type === 'group') {
      s += `<rect class="flow-group" x="${f(i.x)}" y="${f(i.y)}" width="${f(i.w)}" height="${f(i.h)}" rx="18" fill="${col(i.layer)}" fill-opacity="0.08" stroke="${col(i.layer)}" stroke-width="1"/>`;
      if (i.label) s += text(i.x + 4, i.y + i.h + 4, i.label, { size: i.size, anchor: 'start', fill: 'var(--muted)' });
    } else if (i.type === 'floor') {
      const label = `floor ${i.count}/${i.floor}${i.met ? ' ✓' : ''}`;
      const cw = i.name ? monoWidth(i.name, i.size) + 12 + 8 : 0;
      if (i.name) s += chipSVG(i.x, i.y, i.name, i.met ? 'filled' : 'hollow', i.layer, i.size);
      s += text(i.x + cw, i.y, label, { size: i.size, mono: true, anchor: 'start', baseline: 'central', fill: i.met ? 'var(--ink)' : 'var(--muted)' });
    } else if (i.type === 'edge') {
      s += i.live
        ? `<line class="flow-edge flow-edge--live" x1="${f(i.x1)}" y1="${f(i.y1)}" x2="${f(i.x2)}" y2="${f(i.y2)}" stroke="${col(i.layer)}" stroke-width="1.6" stroke-dasharray="7 9" stroke-dashoffset="${f(i.dash)}"/>`
        : `<line class="flow-edge" x1="${f(i.x1)}" y1="${f(i.y1)}" x2="${f(i.x2)}" y2="${f(i.y2)}" stroke="var(--muted)" stroke-width="1" stroke-opacity="0.6"/>`;
    }
  }
  for (const i of list) {
    if (i.type === 'glyph') s += glyphSVG(i);
    else if (i.type === 'chip') s += chipSVG(i.x, i.y, i.name, i.fill, i.layer, i.size);
    else if (i.type === 'rule') s += text(i.x, i.y, i.text, { size: i.size, mono: true, anchor: 'start', fill: 'var(--muted)' });
  }
  for (const i of list) {
    if (i.type === 'trail') {
      const c = col(i.layer);
      const ang = Math.atan2(i.y2 - i.y1, i.x2 - i.x1), ah = 7;
      const hx = i.x2 - ah * Math.cos(ang - 0.45), hy = i.y2 - ah * Math.sin(ang - 0.45);
      const kx = i.x2 - ah * Math.cos(ang + 0.45), ky = i.y2 - ah * Math.sin(ang + 0.45);
      s += `<path class="flow-trail flow-trail--${i.kind}" d="M${f(i.x1)},${f(i.y1)} L${f(i.x2)},${f(i.y2)} M${f(hx)},${f(hy)} L${f(i.x2)},${f(i.y2)} L${f(kx)},${f(ky)}" stroke="${c}" stroke-width="1.6" fill="none"/>`;
    } else if (i.type === 'glide') s += glideSVG(i);
    else if (i.type === 'end') s += endSVG(i);
    else if (i.type === 'numeral') {
      const r = Math.max(9, i.size * 0.82);
      s += `<g class="flow-numeral${i.current ? ' flow-numeral--current' : ''}"><circle cx="${f(i.x)}" cy="${f(i.y)}" r="${f(r)}" fill="var(--surface)" stroke="${i.current ? 'var(--ink)' : 'var(--muted)'}" stroke-width="${i.current ? 2 : 1.2}"/>`
        + text(i.x, i.y + 0.5, String(i.n), { size: i.size, mono: true, baseline: 'central', weight: 600 }) + '</g>';
    }
  }
  return s;
}

function endSVG(i) {
  const nx = -Math.sin(i.angle), ny = Math.cos(i.angle), k = 7;
  if (i.outcome === 'refused') {
    return `<path class="flow-end flow-end--refused" d="M${f(i.x + nx * k)},${f(i.y + ny * k)} L${f(i.x - nx * k)},${f(i.y - ny * k)}" stroke="var(--refusal)" stroke-width="3"/>`
      + (i.reason ? text(i.x, i.y + 10, i.reason, { size: i.size, mono: true, fill: 'var(--refusal)' }) : '');
  }
  if (i.outcome === 'timeout') return text(i.x, i.y, '?', { size: i.size * 1.3, mono: true, fill: 'var(--muted)', baseline: 'central', weight: 600 });
  if (i.outcome === 'superseded') return `<path class="flow-end flow-end--superseded" d="M${f(i.x - 8)},${f(i.y)} L${f(i.x + 8)},${f(i.y)}" stroke="var(--ink)" stroke-width="1.5"/>`;
  if (i.outcome === 'empty') return `<rect class="flow-end flow-end--empty" x="${f(i.x - 5)}" y="${f(i.y - 4)}" width="10" height="8" rx="2" fill="none" stroke="var(--muted)" stroke-width="1.5"/>`;
  return ''; // suppressed: the glide's own muted tail is the ending
}

/** One sentence for assistive technology: the step's text alternative. */
export function describe(model, t) {
  const n = stepAt(model, t);
  return n ? `Step ${n} of ${model.steps.length}: ${model.steps[n - 1].alt}` : 'Before the first step.';
}
