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
export const EVENT_KINDS = ['msg', 'state', 'add', 'remove', 'partition', 'heal', 'step', 'keyframe', 'note'];
export const CHIP_FILLS = ['none', 'hollow', 'installing', 'filled'];
export const ROUTES = ['direct', 'flood'];
// Which glyph kinds may carry a decoration (a gateway and a provider are nodes). `floor` sits on a group's ring.
const NODES = ['node', 'gateway', 'provider'];
export const DECO_HOSTS = {
  chip: [...NODES, 'store', 'capability'], slot: NODES, quorum: NODES, mandate: [...NODES, 'client'], chain: ['store'], buckets: ['store'],
  trace: ['store'], cards: ['store'], bins: ['store'], gauge: NODES, floor: [], cert: NODES, offers: ['store'],
};
// The type of each decoration property: s text, n a number, b a flag, N a list of numbers, S a list of text;
// `?` also takes null, which means "none".
const PROP_TYPES = {
  chip: { name: 's', fill: 's' }, slot: { slot: 's', value: 's?' }, quorum: { of: 'n', filled: 'n' },
  mandate: { scope: 's', window_ms: 'n?', revoked: 'b' }, chain: { length: 'n', broken_at: 'n?' },
  buckets: { n: 'n', stale: 'N', differ: 'N' }, trace: { length: 'n', differs_at: 'n?' }, cards: { ids: 'S', held: 'S' },
  bins: { stages: 'S', counts: 'N' }, gauge: { fill: 'n' }, floor: { name: 's', floor: 'n', ceiling: 'n', count: 'n' },
  cert: { admitted: 'b', revoked: 'b' }, offers: { count: 'n', awarded: 'n?' },
};
const STATE_TYPES = { value: 's?', held: 'b', suspect: 'b', dead: 'b', ttl_ms: 'n?', elected: 'b', rule: 's' };
const DEFAULT_LAYER = {
  kv_write: 'I', gossip: 'I', anti_entropy: 'I', signal: 'II', propose: 'III', vote: 'III', decide: 'III',
  install: 'IV', call: 'gateway', receipt: 'I', seal: 'audit', deposit: 'companion', withdraw: 'companion',
  command: 'gateway',
};

/** A scene this renderer will not draw; the message names the line and the reason. */
export class SceneError extends Error {}

const isNum = (v) => typeof v === 'number' && Number.isFinite(v);
const TYPE_OK = {
  s: (v) => typeof v === 'string', n: isNum, b: (v) => typeof v === 'boolean',
  N: (v) => Array.isArray(v) && v.every(isNum), S: (v) => Array.isArray(v) && v.every((x) => typeof x === 'string'),
};
const typeOk = (type, v) => (type.endsWith('?') && v === null) || TYPE_OK[type[0]](v);
const clone = (v) => JSON.parse(JSON.stringify(v));

/**
 * Check a parsed version-2 trace ({ header, events }) against the closed lists and return the model the
 * frames are drawn from. Throws SceneError on the first problem.
 */
export function prepare(trace) {
  const { header } = trace;
  const fail = (m) => { throw new SceneError(m); };
  if (!Array.isArray(header.components) || !header.components.length) fail('the header has no components');
  // One line each: these go into the figure's source and into attributes.
  const line = (v, where) => { if (v !== undefined && (typeof v !== 'string' || /[\r\n]/.test(v))) fail(`${where} is not one line of text`); };
  for (const k of ['title', 'descr']) line(header[k], `the header's ${k}`);
  for (const x of [...(header.components || []), ...(header.groups || []), ...(header.domains || [])]) line(x.label, `the label of ${x.id}`);
  for (const s of header.steps || []) line(s.label, `the label of step ${s.n}`);
  for (const e of trace.events) for (const k of ['label', 'reason', 'rule']) line(e[k], `event seq ${e.seq}: ${k}`);
  const comps = new Map();
  for (const c of header.components) {
    if (typeof c.id !== 'string' || !c.id) fail('a component has no id');
    if (comps.has(c.id)) fail(`component ${c.id} is named twice`);
    if (!GLYPH_KINDS.includes(c.kind)) fail(`component ${c.id}: kind ${JSON.stringify(c.kind)} is not a glyph kind`);
    if (c.layer !== undefined && !LAYERS.includes(c.layer)) fail(`component ${c.id}: layer ${JSON.stringify(c.layer)} is not a colour token`);
    for (const k of ['x', 'y']) if (!isNum(c[k]) || c[k] < 0 || c[k] > 1) fail(`component ${c.id}: ${k} must be a fraction of the stage`);
    if ((c.x2 === undefined) !== (c.y2 === undefined)) fail(`component ${c.id}: give both x2 and y2, or neither`);
    for (const d of c.decorations || []) checkDeco(d.deco, d, `component ${c.id}`, c);
    comps.set(c.id, c);
  }
  const groups = new Map();
  for (const g of header.groups || []) {
    if (comps.has(g.id) || groups.has(g.id)) fail(`group ${g.id} reuses an id`);
    if (g.layer !== undefined && !LAYERS.includes(g.layer)) fail(`group ${g.id}: layer ${JSON.stringify(g.layer)} is not a colour token`);
    if (!Array.isArray(g.members) || !g.members.every((m) => comps.has(m))) fail(`group ${g.id}: a member is not a component`);
    for (const d of g.decorations || []) {
      checkDeco(d.deco, d, `group ${g.id}`, null);
    }
    groups.set(g.id, g);
  }
  for (const d of header.domains || []) {
    if (!d.id || comps.has(d.id) || groups.has(d.id)) fail(`domain ${d.id} has no id of its own`);
    if (!Array.isArray(d.members) || !d.members.length || !d.members.every((m) => comps.has(m))) fail(`domain ${d.id}: a member is not a component`);
  }
  const edges = new Set();
  for (const e of header.edges || []) {
    if (!comps.has(e.from) || !comps.has(e.to)) fail(`edge ${e.id}: an end is not a component`);
    if (edges.has(e.id)) fail(`edge ${e.id} is named twice`);
    edges.add(e.id);
  }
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
      const only = (field, kind) => { if (e[field] !== undefined && e.kind !== kind) fail(`${where}: only a ${kind} carries ${field}`); };
      only('route', 'signal'); only('relay', 'signal'); only('copy', 'withdraw'); only('reply', 'command'); only('rung', 'receipt');
      if (e.route !== undefined && !ROUTES.includes(e.route)) fail(`${where}: route ${JSON.stringify(e.route)} is not ${ROUTES.join(' or ')}`);
      if (e.rung !== undefined && !([1, 2, 3, 4].includes(e.rung) || e.rung === 'unknown')) fail(`${where}: rung ${JSON.stringify(e.rung)} is not 1 to 4 or "unknown"`);
      if (e.scope !== undefined && !SCOPE.test(e.scope)) fail(`${where}: scope ${JSON.stringify(e.scope)} is not Cluster, Group:…, Groups:… or Individual:…`);
      if (e.outcome === 'refused' && !e.reason) fail(`${where}: a refusal says its reason`);
    } else if (e.ev === 'state') {
      if (!known(e.on)) fail(`${where}: on ${JSON.stringify(e.on)} is not a component`);
      if (e.deco !== undefined) checkDeco(e.deco, e.set || {}, where, comps.get(e.on) || null);
      else if (groups.has(e.on)) {
        for (const k of Object.keys(e.set || {})) if (k !== 'members') fail(`${where}: ${k} is not a property of a group`);
        if (!Array.isArray(e.set?.members) || !e.set.members.every((m) => comps.has(m))) fail(`${where}: a member is not a component`);
      } else {
        for (const [k, v] of Object.entries(e.set || {})) {
          if (!STATE_PROPS.includes(k)) fail(`${where}: ${k} is not a state property`);
          if (!typeOk(STATE_TYPES[k], v)) fail(`${where}: ${k} cannot be ${JSON.stringify(v)}`);
        }
      }
    } else if (e.ev === 'partition' || e.ev === 'heal') {
      if (!Array.isArray(e.edges) || !e.edges.length || !e.edges.every((x) => edges.has(x))) fail(`${where}: edges must name edges of the header`);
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

const SCOPE = /^(Cluster|Group:[^,]+|Groups:.+|Individual:.+)$/;

/** `host` is the component that carries the decoration, or null for a group's ring. */
function checkDeco(name, props, where, host) {
  const allowed = DECORATIONS[name];
  if (!allowed) throw new SceneError(`${where}: ${JSON.stringify(name)} is not a decoration`);
  for (const k of Object.keys(props)) {
    if (k === 'deco') continue;
    if (!allowed.includes(k)) throw new SceneError(`${where}: ${name} has no property ${k}`);
    if (!typeOk(PROP_TYPES[name][k], props[k])) throw new SceneError(`${where}: ${name}'s ${k} cannot be ${JSON.stringify(props[k])}`);
  }
  if (host === null && name !== 'floor') throw new SceneError(`${where}: a group's ring carries only the floor decoration`);
  if (host && !DECO_HOSTS[name].includes(host.kind)) throw new SceneError(`${where}: a ${host.kind} does not carry ${name}`);
  if (name === 'chip' && props.fill !== undefined && !CHIP_FILLS.includes(props.fill)) {
    throw new SceneError(`${where}: chip fill ${JSON.stringify(props.fill)} is not one of ${CHIP_FILLS.join(', ')}`);
  }
}

/** The state before any event: what the header declares. */
export function initialState(model) {
  const comps = {}, decos = {};
  for (const c of model.header.components) {
    comps[c.id] = { visible: !c.hidden };
    for (const d of c.decorations || []) { const { deco, ...p } = d; (decos[c.id] ||= {})[deco] = stamped(p, 0); }
  }
  const members = {};
  for (const g of model.header.groups || []) {
    members[g.id] = g.members;
    for (const d of g.decorations || []) { const { deco, ...p } = d; (decos[g.id] ||= {})[deco] = p; }
  }
  return { comps, decos, members, cut: {}, step: 0, labels: {}, note: null };
}

// A window or a lease drains from the moment it was set, so the fold keeps that moment beside it.
function stamped(props, t) {
  return 'window_ms' in props || 'ttl_ms' in props ? { ...props, since: t } : props;
}

/** Fold one event into a state (mutates `st`). `msg` changes no state: its ending is drawn from the event. */
export function apply(st, e) {
  if (e.ev === 'state') {
    if (e.deco) { const box = (st.decos[e.on] ||= {}); box[e.deco] = { ...(box[e.deco] || {}), ...stamped(e.set || {}, e.t) }; }
    else if (st.members[e.on]) st.members[e.on] = e.set.members;
    else st.comps[e.on] = { ...st.comps[e.on], ...stamped(e.set || {}, e.t) };
    const rule = e.rule || (e.set && e.set.rule);
    if (typeof rule === 'string') st.labels[e.on] = rule;
  } else if (e.ev === 'add') st.comps[e.on] = { ...st.comps[e.on], visible: true };
  else if (e.ev === 'remove') st.comps[e.on] = { ...st.comps[e.on], visible: false };
  else if (e.ev === 'partition') for (const x of e.edges) st.cut[x] = true;
  else if (e.ev === 'heal') for (const x of e.edges) delete st.cut[x];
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
  const text = (TEXT_FLOOR_PX + 0.05) / s; // a little over, since a browser rounds the stage's width
  return {
    r: Math.max(22, RADIUS_FLOOR_PX / s),
    name: Math.max(12, text),
    mono: Math.max(11, text),
  };
}

const monoWidth = (text, size) => text.length * size * 0.62;
const bodyWidth = (text, size) => text.length * size * 0.58;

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


// ── Decorations: each is a row in a stack beside its host ────────────────────────────────────────────────

const ROW_GAP = 4;
const TILE = 9;

/** The rows a component's decorations draw, in the closed table's order: { deco, w, h, … } in logical units. */
function decoRows(decos, t, size) {
  const rows = [], h = size + 6;
  const textW = (s) => monoWidth(s, size);
  for (const deco of Object.keys(DECORATIONS)) {
    const p = decos && decos[deco];
    if (!p || deco === 'floor' || deco === 'cert') continue; // drawn on the ring, and on the glyph
    if (deco === 'chip') {
      if (p.fill && p.fill !== 'none') rows.push({ deco, name: p.name || '', fill: p.fill, w: textW(p.name || '') + 12, h });
    } else if (deco === 'slot') {
      const label = `${p.slot ?? 'slot'} = ${p.value ?? '–'}`;
      rows.push({ deco, label, set: p.value !== undefined && p.value !== null, w: textW(label) + 12, h });
    } else if (deco === 'quorum') {
      const label = `${p.filled ?? 0}/${p.of ?? 0}`;
      rows.push({ deco, of: p.of ?? 0, filled: p.filled ?? 0, label, w: (p.of ?? 0) * 13 + 6 + textW(label), h });
    } else if (deco === 'mandate') {
      rows.push({ deco, label: p.scope || '', revoked: Boolean(p.revoked), left: drained(p.window_ms, p.since, t), w: 20 + textW(p.scope || ''), h: Math.max(h, 18) });
    } else if (deco === 'chain' || deco === 'trace') {
      const n = p.length ?? 0, shown = Math.min(n, 6), at = deco === 'chain' ? p.broken_at : p.differs_at;
      rows.push({ deco, shown, first: n - shown, at: at ?? null, label: String(n), w: shown * (TILE + 4) + 4 + textW(String(n)), h });
    } else if (deco === 'buckets') {
      rows.push({ deco, n: p.n ?? 0, stale: p.stale || [], differ: p.differ || [], w: (p.n ?? 0) * 10, h: 14 });
    } else if (deco === 'cards') {
      for (const id of p.ids || []) rows.push({ deco, label: id, held: (p.held || []).includes(id), w: textW(id) + 12, h });
    } else if (deco === 'bins') {
      (p.stages || []).forEach((stage, i) => {
        const count = String((p.counts || [])[i] ?? 0);
        rows.push({ deco, label: stage, count, cw: textW(count) + 10, w: textW(count) + 10 + 6 + textW(stage), h });
      });
    } else if (deco === 'gauge') {
      rows.push({ deco, fill: Math.max(0, Math.min(1, p.fill ?? 0)), w: 44, h: 8 });
    } else if (deco === 'offers') {
      for (let i = 0; i < (p.count ?? 0); i++) {
        const label = `offer ${i + 1}`;
        rows.push({ deco, label, awarded: p.awarded === i, w: textW(label) + 12 + (p.awarded === i ? 14 : 0), h });
      }
    }
  }
  return rows;
}

// What is left (0 to 1) of a window set at `since`; null when there is none.
function drained(windowMs, since, t) {
  return isNum(windowMs) && windowMs > 0 ? Math.max(0, 1 - (t - (since || 0)) / windowMs) : null;
}

/** Where a stack of rows goes: right of its host, else left of it, else centred under its name. A tall stack also
 *  clears the host's name, which may be wider than the glyph. */
function placeStack(rows, p, name, z, W) {
  const w = Math.max(...rows.map((r) => r.w));
  const h = rows.reduce((sum, r) => sum + r.h + ROW_GAP, -ROW_GAP);
  const gap = Math.max(z.r + 8, h / 2 > z.r + 4 ? bodyWidth(name, z.name) / 2 + 6 : 0);
  let x = p.x + gap, y = p.y - h / 2, side = 'right';
  if (x + w > W - 4) {
    if (p.x - gap - w >= 4) { x = p.x - gap - w; side = 'left'; }
    else { x = Math.max(4, Math.min(W - 4 - w, p.x - w / 2)); y = p.y + z.r + 12 + z.name; side = 'below'; }
  }
  return { x, y, w, h, side };
}

/**
 * The display list for `t`: a plain array, equal for equal inputs, which toSVG turns into markup.
 * opts: layout ('landscape' | 'portrait'), scale (CSS px per logical unit), motion (false: no glides and no
 * marching dash; the current step's messages are drawn as static arrows), useKeyframes.
 */
export function frameAt(model, t, { layout = 'landscape', scale = 1, motion = true, useKeyframes = true } = {}) {
  const st = stateAt(model, t, { useKeyframes });
  const { W } = LAYOUTS[layout];
  const z = sizes(scale);
  const pos = {};
  for (const c of model.header.components) pos[c.id] = position(c, layout);
  const list = [];
  const stepN = st.step;
  const stepStart = stepN ? model.steps[stepN - 1].t : 0;
  const box = (members, pad) => {
    const ms = members.filter((m) => st.comps[m].visible).map((m) => pos[m]);
    if (!ms.length) return null;
    const x0 = Math.max(2, Math.min(...ms.map((p) => p.x)) - pad), x1 = Math.min(W - 2, Math.max(...ms.map((p) => p.x)) + pad);
    const y0 = Math.min(...ms.map((p) => p.y)) - pad, y1 = Math.max(...ms.map((p) => p.y)) + pad + z.name;
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
  };

  // Domains: a dashed region around a fleet or a trust domain.
  for (const d of model.header.domains || []) {
    const b = box(d.members, z.r + 26);
    if (!b) continue;
    const head = Math.min(b.y - 2, z.name + 6); // room for the name above the numerals
    list.push({ type: 'domain', id: d.id, ...b, y: b.y - head, h: b.h + head, label: d.label || '', size: z.name });
  }

  // Groups: a thin ring (a rounded box) around the visible members, with its floor decoration.
  for (const g of model.header.groups || []) {
    const b = box(st.members[g.id], z.r + 14);
    if (!b) continue;
    list.push({ type: 'group', id: g.id, ...b, layer: g.layer || 'IV', label: g.label || '', size: z.name });
    const floor = st.decos[g.id] && st.decos[g.id].floor;
    if (floor) {
      const met = isNum(floor.count) && floor.count >= floor.floor;
      list.push({ type: 'floor', x: b.x + 2, y: b.y - z.mono, name: floor.name || '', floor: floor.floor, count: floor.count ?? 0,
        ceiling: floor.ceiling, met, layer: g.layer || 'IV', size: z.mono });
    }
  }

  // Edges: the routes the scene uses; live (marching dash) while a glide is on them, cut by a partition.
  const moves = (m) => m.kind !== 'kv_write' && m.from !== m.to;
  const inFlight = motion ? model.msgs.filter((e) => t - GLIDE_MS < e.t && e.t <= t) : [];
  const onEdge = (e, m) => (m.from === e.from && m.to === e.to) || (m.from === e.to && m.to === e.from);
  for (const e of model.header.edges || []) {
    if (!st.comps[e.from].visible || !st.comps[e.to].visible) continue;
    const live = inFlight.find((m) => moves(m) && onEdge(e, m));
    list.push({ type: 'edge', id: e.id, x1: pos[e.from].x, y1: pos[e.from].y, x2: pos[e.to].x, y2: pos[e.to].y,
      live: Boolean(live), layer: live ? layerOf(live) : null, cut: Boolean(st.cut[e.id]),
      dash: live && motion ? -((t * 0.042) % 16) : 0 });
  }

  // Glyphs, with their state marks and decorations; the rule that decided this step's change is the stack's last
  // row, or goes to the caption when it leaves the stage or covers something.
  const captionRules = [], rules = [];
  for (const c of model.header.components) {
    const s = st.comps[c.id];
    if (!s.visible) continue;
    const p = pos[c.id], decos = st.decos[c.id];
    const pulse = motion && model.msgs.some((m) => m.kind === 'kv_write' && m.to === c.id && m.t <= t && t < m.t + 200);
    const cert = decos && decos.cert;
    list.push({ type: 'glyph', id: c.id, kind: c.kind, x: p.x, y: p.y, r: z.r, layer: c.layer || 'IV', label: c.label || c.id,
      size: z.name, dead: Boolean(s.dead), suspect: Boolean(s.suspect), held: Boolean(s.held), elected: Boolean(s.elected),
      lease: drained(s.ttl_ms, s.since, t), value: s.value ?? null, sealed: Boolean(c.sealed), durable: Boolean(c.durable),
      chip: c.kind === 'capability' ? decos?.chip?.fill || 'filled' : null,
      cert: cert ? (cert.revoked ? 'revoked' : cert.admitted ? 'admitted' : 'none') : null,
      door: c.kind === 'gateway' ? doorAngle(model, c.id, pos) : null, pulse });
    let bottom = p.y + z.r - 2 - ROW_GAP, x = p.x + z.r + 8;
    const rows = c.kind === 'capability' ? [] : decoRows(decos, t, z.mono);
    if (rows.length) {
      const at = placeStack(rows, p, c.label || c.id, z, W);
      let y = at.y;
      for (const row of rows) {
        list.push({ type: 'deco', host: c.id, x: at.side === 'left' ? at.x + at.w - row.w : at.x, y, layer: c.layer || 'IV', size: z.mono, ...row });
        y += row.h + ROW_GAP;
      }
      bottom = Math.max(bottom, y - ROW_GAP);
      if (at.side === 'left') x = at.x;
      else if (at.side === 'below') x = W;
    }
    const rule = st.labels[c.id];
    if (!rule) continue;
    rules.push({ type: 'rule', on: c.id, x, y: bottom + ROW_GAP, text: rule, size: z.mono });
  }
  for (const r of rules) {
    const box = { x: r.x, y: r.y, w: monoWidth(r.text, r.size), h: r.size };
    if (box.x + box.w > W - 4 || obstacles(list).some((o) => !clear(box, o))) captionRules.push(r.text);
    else list.push(r);
  }

  // Messages: glides in flight (motion), or this step's messages as static arrows (reduced motion).
  const shown = motion ? inFlight : model.msgs.filter((m) => m.t >= stepStart && m.t <= t);
  const labels = new Map(); // one label for each text: a fan-out shows its key once
  for (const m of shown) {
    const a = pos[m.from], b = pos[m.to], layer = layerOf(m);
    const common = { seq: m.seq, kind: m.kind, layer, outcome: m.outcome || 'delivered', hollow: isHollow(m), copy: Boolean(m.copy),
      reply: Boolean(m.reply), rung: m.rung ?? null, size: z.mono };
    if (!moves(m)) {
      if (!motion) list.push({ type: 'wrote', ...common, x: b.x, y: b.y, r: z.r });
    } else if (motion) {
      const k = (t - m.t) / GLIDE_MS;
      const at = along(a, b, k, z.r);
      list.push({ type: 'glide', ...common, x: at.x, y: at.y, angle: Math.atan2(b.y - a.y, b.x - a.x), p: k, label: m.label || '' });
    } else {
      const s0 = along(a, b, 0, z.r), s1 = along(a, b, 1, z.r);
      list.push({ type: 'trail', ...common, x1: s0.x, y1: s0.y, x2: s1.x, y2: s1.y });
    }
    if (m.label && m.kind !== 'install') labels.set(m.label, { at: along(a, b, 0.5, z.r), fill: layer });
  }
  // At most one key or value at a time while it moves: the newest message's. A still shows each of the step's once.
  const texts = (motion ? [...labels].slice(-1) : [...labels]).map(([s, l]) => ({ s, ...l }));
  // How this step's arrived messages ended, where the ending says more than "delivered".
  for (const m of model.msgs) {
    if (m.t < stepStart || m.t + (moves(m) ? GLIDE_MS : 0) > t) continue;
    const outcome = m.outcome || 'delivered';
    const admitted = m.kind === 'signal' && outcome === 'delivered' ? (m.relay ? 'relayed' : 'admitted') : null;
    if (outcome === 'delivered' && !admitted) continue;
    const a = pos[m.from], b = pos[m.to];
    const end = moves(m) ? along(a, b, 1, z.r) : { x: b.x, y: b.y - z.r - 2 };
    const angle = moves(m) ? Math.atan2(b.y - a.y, b.x - a.x) : Math.PI / 2;
    const start = moves(m) ? along(a, b, 0, z.r) : end;
    list.push({ type: 'end', seq: m.seq, kind: m.kind, layer: layerOf(m), outcome: admitted || outcome, x: end.x, y: end.y, x0: start.x, y0: start.y,
      angle, size: z.mono });
    if (outcome === 'refused') texts.push({ s: m.reason, at: end, fill: 'refusal' });
  }

  // Step numerals: one per step begun, beside the glyph where it happens; they stay until the restart.
  const perHost = {};
  for (const s of model.steps) {
    if (s.n > stepN || !s.at) continue;
    const gone = st.comps[s.at] && !st.comps[s.at].visible;
    const host = gone ? null : pos[s.at] || groupCorner(list, s.at);
    if (!host) continue;
    const k = (perHost[s.at] = (perHost[s.at] || 0) + 1) - 1;
    const r = numeralRadius(z.mono);
    list.push({ type: 'numeral', n: s.n, x: Math.max(r + 1, host.x - z.r - 12 - k * (z.mono * 1.9)), y: Math.max(r + 1, host.y - z.r - 4), r,
      current: s.n === stepN, size: z.mono });
  }

  // Keys, values and reasons, each where it covers nothing; one that fits nowhere goes to the caption.
  const taken = obstacles(list);
  for (const { s, at, fill } of texts) {
    const spot = placeLabel(monoWidth(s, z.mono), z.mono, at, taken, layout, z.r);
    if (spot) { list.push({ type: 'label', ...spot, text: s, fill, size: z.mono }); taken.push(spot); }
    else if (fill === 'refusal') captionRules.push(s);
  }

  const step = model.steps[stepN - 1];
  list.push({ type: 'caption', step: stepN, text: st.note || (step ? step.alt : ''), rules: [...new Set(captionRules)] });
  return list;
}

const clear = (a, b) => a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;

// The boxes a label must not cover: glyphs, their names, decorations, rules and step numerals.
function obstacles(list) {
  const out = [];
  for (const i of list) {
    if (i.type === 'glyph') {
      out.push({ x: i.x - i.r, y: i.y - i.r, w: 2 * i.r, h: 2 * i.r });
      const w = bodyWidth(i.label, i.size);
      if (i.kind !== 'capability') out.push({ x: i.x - w / 2, y: i.y + i.r + 4, w, h: i.size + 2 });
    } else if (i.type === 'domain') out.push({ x: i.x + 6, y: i.y + 4, w: bodyWidth(i.label, i.size), h: i.size + 2 });
    else if (i.type === 'deco') out.push({ x: i.x, y: i.y, w: i.w, h: i.h });
    else if (i.type === 'rule') out.push({ x: i.x, y: i.y, w: monoWidth(i.text, i.size), h: i.size });
    else if (i.type === 'floor') out.push({ x: i.x, y: i.y - i.size, w: monoWidth(`${i.name} floor 0/0 x`, i.size) + 20, h: 2 * i.size });
    else if (i.type === 'numeral') out.push({ x: i.x - i.r, y: i.y - i.r, w: 2 * i.r, h: 2 * i.r });
  }
  return out;
}

/** The nearest free place for a label to a point: above it, below it, then further out; null when there is none. */
function placeLabel(w, h, at, taken, layout, r) {
  const { W, H } = LAYOUTS[layout];
  if (w > W - 8) return null;
  const free = (b) => b.y >= 2 && b.y + b.h <= H - 2 && taken.every((o) => clear(b, o));
  const inside = (x) => Math.max(4, Math.min(W - 4 - w, x));
  for (let d = 9; d <= 4 * r; d += 6) {
    for (const y of [at.y - d - h, at.y + d]) {
      for (const x of [inside(at.x - w / 2), inside(at.x + 8), inside(at.x - 8 - w)]) {
        const b = { x, y, w, h };
        if (free(b)) return b;
      }
    }
  }
  return null;
}

const numeralRadius = (size) => Math.max(9, size * 0.82);

// A signal that had no direct route floods: the same dot, hollow. An empty take arrives hollow too.
const isHollow = (m) => m.route === 'flood' || m.outcome === 'empty';

// A receipt is drawn in its rung's colour: 1 to 3 are the gossip KV's, 4 is the destination's.
function layerOf(m) {
  if (m.layer) return m.layer;
  return m.kind === 'receipt' && m.rung === 4 ? 'companion' : DEFAULT_LAYER[m.kind];
}

// The side a gateway's door bar is on: towards the first client or operator it is joined to, else the left.
function doorAngle(model, id, pos) {
  const outside = (x) => ['client', 'operator'].includes(model.comps.get(x).kind);
  for (const l of [...(model.header.edges || []), ...model.msgs]) {
    const other = l.from === id ? l.to : l.to === id ? l.from : null;
    if (other && outside(other)) return Math.atan2(pos[other].y - pos[id].y, pos[other].x - pos[id].x);
  }
  return Math.PI;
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

// `halo` draws the ground behind the letters, for text that may cross an edge.
function text(x, y, s, { size, fill = 'var(--ink)', mono = false, anchor = 'middle', baseline = 'hanging', weight, halo = false } = {}) {
  return `<text x="${f(x)}" y="${f(y)}" font-size="${f(size)}" fill="${fill}" font-family='${mono ? MONO : BODY}' text-anchor="${anchor}" dominant-baseline="${baseline}"`
    + `${weight ? ` font-weight="${weight}"` : ''}${halo ? ' stroke="var(--bg)" stroke-width="4" stroke-linejoin="round" paint-order="stroke"' : ''}>${esc(s)}</text>`;
}
const path = (d, { stroke, width = 2, fill = 'none', dash, cls } = {}) =>
  `<path${cls ? ` class="${cls}"` : ''} d="${d}"${stroke ? ` stroke="${stroke}" stroke-width="${width}"` : ''} fill="${fill}"${dash ? ` stroke-dasharray="${dash}"` : ''}/>`;
const rect = (x, y, w, h, { rx = 2, stroke, width = 1.5, fill = 'none', dash, cls } = {}) =>
  `<rect${cls ? ` class="${cls}"` : ''} x="${f(x)}" y="${f(y)}" width="${f(w)}" height="${f(h)}" rx="${rx}" fill="${fill}"${stroke ? ` stroke="${stroke}" stroke-width="${width}"` : ''}${dash ? ` stroke-dasharray="${dash}"` : ''}/>`;
// A ring that drains clockwise from the top: what is left (0 to 1) of a window.
function arc(x, y, r, left, stroke) {
  if (left <= 0) return '';
  if (left >= 0.999) return `<circle class="flow-lease" cx="${f(x)}" cy="${f(y)}" r="${f(r)}" fill="none" stroke="${stroke}" stroke-width="2"/>`;
  const a = -Math.PI / 2, b = a + 2 * Math.PI * (1 - left);
  return path(`M${f(x + r * Math.cos(b))},${f(y + r * Math.sin(b))} A${f(r)},${f(r)} 0 ${left > 0.5 ? 1 : 0} 1 ${f(x)},${f(y - r)}`, { stroke, cls: 'flow-lease' });
}
const chevron = (x, y, fill) => path(`M${f(x - 5)},${f(y - 6)} L${f(x + 5)},${f(y - 6)} L${f(x)},${f(y)} Z`, { fill, cls: 'flow-elected' });

function chipSVG(x, y, name, fill, layer, size, anchor = 'start') {
  const w = monoWidth(name, size) + 12, h = size + 6;
  const x0 = anchor === 'start' ? x : x - w / 2;
  const filled = fill === 'filled';
  return `<g class="flow-chip flow-chip--${fill}">`
    + rect(x0, y - h / 2, w, h, { rx: 4, stroke: col(layer), fill: filled ? col(layer) : 'var(--bg)', dash: fill === 'installing' ? '3 2' : undefined })
    + text(x0 + w / 2, y + 0.5, name, { size, mono: true, fill: filled ? 'var(--bg)' : col(layer), baseline: 'central' }) + '</g>';
}

function decoSVG(d) {
  const c = col(d.layer), cy = d.y + d.h / 2;
  const label = (x, s, fill = 'var(--ink)', anchor = 'start') => text(x, cy + 0.5, s, { size: d.size, mono: true, anchor, fill, baseline: 'central' });
  let s = '';
  if (d.deco === 'chip') s = chipSVG(d.x, cy, d.name, d.fill, d.layer, d.size);
  else if (d.deco === 'slot') s = rect(d.x, d.y, d.w, d.h, { stroke: c, fill: 'var(--bg)' }) + label(d.x + d.w / 2, d.label, d.set ? 'var(--ink)' : 'var(--muted)', 'middle');
  else if (d.deco === 'quorum') {
    for (let i = 0; i < d.of; i++) s += rect(d.x + i * 13, cy - 4, 11, 8, { rx: 1, stroke: c, fill: i < d.filled ? c : 'var(--bg)' });
    s += label(d.x + d.of * 13 + 4, d.label);
  } else if (d.deco === 'mandate') {
    s = `<circle cx="${f(d.x + 8)}" cy="${f(cy)}" r="3" fill="${c}"/>`;
    if (d.revoked) s += path(`M${f(d.x + 2)},${f(cy - 6)} L${f(d.x + 14)},${f(cy + 6)}`, { stroke: 'var(--refusal)' });
    else s += arc(d.x + 8, cy, 7, d.left === null ? 1 : d.left, c);
    s += label(d.x + 20, d.label, d.revoked ? 'var(--muted)' : 'var(--ink)');
  } else if (d.deco === 'chain' || d.deco === 'trace') {
    for (let i = 0; i < d.shown; i++) {
      const x = d.x + i * (TILE + 4), bad = d.at !== null && d.first + i === d.at;
      if (d.deco === 'chain' && i) s += path(`M${f(x - 4)},${f(cy)} h4`, { stroke: bad ? 'var(--refusal)' : c, dash: bad ? '1 2' : undefined });
      s += rect(x, cy - TILE / 2, TILE, TILE, { stroke: bad && d.deco === 'chain' ? 'var(--refusal)' : c, fill: bad ? 'var(--bg)' : c, rx: d.deco === 'chain' ? 2 : 0 });
      if (bad) s += path(`M${f(x + 1)},${f(cy - 3.5)} L${f(x + TILE - 1)},${f(cy + 3.5)}`, { stroke: d.deco === 'chain' ? 'var(--refusal)' : 'var(--ink)', width: 1.5 });
    }
    s += label(d.x + d.shown * (TILE + 4) + 2, d.label);
  } else if (d.deco === 'buckets') {
    for (let i = 0; i < d.n; i++) s += rect(d.x + i * 10, d.y, 8, d.h, { rx: 1, stroke: c, fill: d.differ.includes(i) ? c : 'var(--bg)', dash: d.stale.includes(i) ? '2 2' : undefined });
  } else if (d.deco === 'cards') {
    s = rect(d.x, d.y, d.w, d.h, { stroke: c, fill: 'var(--bg)', dash: d.held ? '3 2' : undefined }) + label(d.x + 6, d.label, d.held ? 'var(--muted)' : 'var(--ink)');
    if (d.held) s += `<rect x="${f(d.x + d.w - 4)}" y="${f(d.y - 3)}" width="7" height="7" fill="${c}"/>`;
  } else if (d.deco === 'bins') {
    s = rect(d.x, d.y, d.cw, d.h, { stroke: c, fill: 'var(--bg)' }) + label(d.x + d.cw / 2, d.count, 'var(--ink)', 'middle') + label(d.x + d.cw + 6, d.label, 'var(--muted)');
  } else if (d.deco === 'gauge') {
    s = rect(d.x, d.y, d.w, d.h, { rx: 1, stroke: c, fill: 'var(--bg)' }) + rect(d.x, d.y, d.w * d.fill, d.h, { rx: 1, fill: c });
  } else if (d.deco === 'offers') {
    s = rect(d.x, d.y, d.w, d.h, { stroke: c, fill: d.awarded ? c : 'var(--bg)' }) + label(d.x + 6, d.label, d.awarded ? 'var(--bg)' : 'var(--ink)');
    if (d.awarded) s += path(`M${f(d.x + d.w - 13)},${f(cy - 3)} h9 l-4.5,6 Z`, { fill: 'var(--bg)' });
  }
  // The ground under it, so that a route behind it does not run through its text.
  return `<g class="flow-deco flow-deco--${d.deco}">${d.deco === 'chip' ? '' : rect(d.x - 1, d.y, d.w + 2, d.h, { fill: 'var(--bg)' })}${s}</g>`;
}

function glyphSVG(g) {
  const stroke = g.dead ? 'var(--muted)' : col(g.layer);
  const dash = g.suspect ? '4 3' : undefined;
  const width = g.pulse ? 4 : 2;
  const { x, y, r } = g;
  let s = `<g class="flow-glyph flow-glyph--${g.kind}" data-id="${esc(g.id)}">`;
  if (g.kind === 'store') {
    const w = r * 1.36, h = r * 1.64, e = r * 0.23;
    s += path(`M${f(x - w / 2)},${f(y - h / 2 + e)} L${f(x - w / 2)},${f(y + h / 2 - e)} A${f(w / 2)},${f(e)} 0 0 0 ${f(x + w / 2)},${f(y + h / 2 - e)} L${f(x + w / 2)},${f(y - h / 2 + e)}`, { stroke, width, dash, fill: 'var(--surface)' });
    s += `<ellipse cx="${f(x)}" cy="${f(y - h / 2 + e)}" rx="${f(w / 2)}" ry="${f(e)}" fill="var(--surface)" stroke="${stroke}" stroke-width="${width}"/>`;
    if (g.sealed) s += `<circle class="flow-sealed" cx="${f(x + w / 2 + 3)}" cy="${f(y - h / 2 + 3)}" r="5" fill="var(--surface)" stroke="${stroke}" stroke-width="1.5"/>`;
    if (g.durable) s += path(`M${f(x - 5)},${f(y + h / 2 - e - 5)} l3.5,3.5 l6.5,-7`, { stroke, cls: 'flow-durable' });
  } else if (g.kind === 'operator' || g.kind === 'client') {
    const h = r * 1.5;
    s += path(g.kind === 'client'
      ? `M${f(x - h / 2)},${f(y - h / 2)} L${f(x + h / 2 - 9)},${f(y - h / 2)} L${f(x + h / 2)},${f(y - h / 2 + 9)} L${f(x + h / 2)},${f(y + h / 2)} L${f(x - h / 2)},${f(y + h / 2)} Z`
      : `M${f(x - h / 2)},${f(y - h / 2)} h${f(h)} v${f(h)} h${f(-h)} Z`, { stroke, width, fill: 'var(--surface)' });
    if (g.kind === 'operator') s += text(x, y, '>_', { size: g.size, mono: true, fill: stroke, baseline: 'central' });
  } else if (g.kind === 'capability') {
    s += chipSVG(x, y, g.label, g.chip, g.layer, g.size, 'middle');
  } else {
    s += `<circle cx="${f(x)}" cy="${f(y)}" r="${f(r)}" fill="var(--surface)" stroke="${stroke}" stroke-width="${width}"${dash ? ` stroke-dasharray="${dash}"` : ''}/>`;
    if (g.kind === 'gateway') {
      const ux = Math.cos(g.door), uy = Math.sin(g.door), cx = x + ux * (r + 3), cy = y + uy * (r + 3), k = r * 0.6;
      s += path(`M${f(cx - uy * k)},${f(cy + ux * k)} L${f(cx + uy * k)},${f(cy - ux * k)}`, { stroke, width: 6, cls: 'flow-door' });
    }
  }
  if (g.dead) { const k = r * 0.6; s += path(`M${f(x - k)},${f(y - k)} L${f(x + k)},${f(y + k)} M${f(x + k)},${f(y - k)} L${f(x - k)},${f(y + k)}`, { stroke: 'var(--muted)', cls: 'flow-dead' }); }
  if (g.held) s += `<rect class="flow-held" x="${f(x + r * 0.64)}" y="${f(y - r)}" width="7" height="7" fill="${stroke}"/>`;
  if (g.cert) {
    const cx = x - r * 0.72, cy = y + r * 0.72, c = g.cert === 'revoked' ? 'var(--refusal)' : stroke;
    s += rect(cx - 6, cy - 6, 12, 12, { rx: 1, stroke: c, fill: 'var(--bg)', cls: `flow-cert flow-cert--${g.cert}` });
    if (g.cert === 'admitted') s += path(`M${f(cx - 3)},${f(cy)} l2.2,2.5 l4,-5`, { stroke: c, width: 1.5 });
    if (g.cert === 'revoked') s += path(`M${f(cx - 3)},${f(cy - 3)} l6,6 m0,-6 l-6,6`, { stroke: c, width: 1.5 });
  }
  if (g.lease !== null) s += arc(x, y, r + 5, g.lease, stroke);
  if (g.elected) s += chevron(x, y - r - (g.lease !== null ? 7 : 1), col(g.layer));
  if (g.kind !== 'capability') s += text(x, y + r + 6, g.label, { size: g.size, halo: true });
  if (g.value !== null) s += text(x, y + (g.kind === 'store' ? 4 : 0), String(g.value), { size: g.size, mono: true, baseline: 'central' });
  return s + '</g>';
}

// The shape a message kind is, at (x, y): one per kind, whatever its outcome.
function shapeSVG(m, x, y) {
  const c = col(m.layer), cls = `flow-glide flow-glide--${m.kind}`;
  const fill = m.hollow ? 'var(--bg)' : c;
  const rot = `transform="rotate(${f(((m.angle || 0) * 180) / Math.PI)} ${f(x)} ${f(y)})"`;
  switch (m.kind) {
    case 'gossip': return rect(x - 5, y - 4, 10, 8, { fill, stroke: c, cls });
    case 'anti_entropy': // a striped bar: the bucket digest
      return `<g class="${cls}" ${rot}>${rect(x - 12, y - 4, 24, 8, { rx: 1, fill: 'var(--bg)', stroke: c })}${path(`M${f(x - 7)},${f(y - 4)} v8 M${f(x - 2)},${f(y - 4)} v8 M${f(x + 3)},${f(y - 4)} v8 M${f(x + 8)},${f(y - 4)} v8`, { stroke: c })}</g>`;
    case 'seal': // a tile with the link to the one before it
      return `<g class="${cls}">${path(`M${f(x - 11)},${f(y)} h6`, { stroke: c })}${rect(x - 5, y - 5, 10, 10, { fill, stroke: c })}</g>`;
    case 'deposit': return rect(x - 7, y - 5, 14, 10, { rx: 4, fill, stroke: c, cls });
    case 'withdraw': // a copy keeps the item in the store, so the tile that leaves is an outline over a tile
      return `<g class="${cls}">${m.copy ? rect(x - 4, y - 8, 14, 10, { rx: 4, fill: 'var(--bg)', stroke: c }) : ''}${rect(x - 7, y - 5, 14, 10, { rx: 4, fill, stroke: c })}</g>`;
    case 'install': return chipSVG(x, y, m.label || 'cap', 'installing', m.layer, m.size, 'middle');
    case 'signal': return `<circle class="${cls}" cx="${f(x)}" cy="${f(y)}" r="4.5" fill="${fill}" stroke="${c}" stroke-width="1.5"/>`;
    case 'propose': case 'decide':
      return `<g class="${cls}">${path(`M${f(x)},${f(y - 7)} l7,7 l-7,7 l-7,-7 Z`, { fill, stroke: c, width: 1.5 })}${m.kind === 'decide' ? path(`M${f(x - 7)},${f(y + 10)} h14`, { stroke: c }) : ''}</g>`;
    case 'vote': return `<g class="${cls}" ${rot}>${path(`M${f(x + 6)},${f(y)} L${f(x - 5)},${f(y - 5)} L${f(x - 5)},${f(y + 5)} Z`, { fill, stroke: c, width: 1.5 })}</g>`;
    case 'command': return `<g class="${cls}">${text(x, y, m.reply ? '<_' : '>_', { size: m.size, mono: true, fill: c, baseline: 'central', weight: 600, halo: true })}</g>`;
    default: // call, receipt: an arrow-headed segment; a receipt carries its rung
      return `<g class="${cls}"><g ${rot}>${path(`M${f(x - 10)},${f(y)} L${f(x + 5)},${f(y)} M${f(x)},${f(y - 5)} L${f(x + 6)},${f(y)} L${f(x)},${f(y + 5)}`, { stroke: c })}</g>${m.rung !== null && m.rung !== undefined ? badge(x, y - m.size, m) : ''}</g>`;
  }
}

function badge(x, y, m) {
  return `<circle class="flow-rung" cx="${f(x)}" cy="${f(y)}" r="${f(m.size * 0.72)}" fill="var(--bg)" stroke="${col(m.layer)}" stroke-width="1.5"/>`
    + text(x, y + 0.5, m.rung === 'unknown' ? '?' : String(m.rung), { size: m.size, mono: true, baseline: 'central', fill: col(m.layer) });
}

function glideSVG(m) {
  if (m.outcome === 'suppressed' || m.outcome === 'timeout') return `<g opacity="${f(1 - 0.7 * m.p)}">${shapeSVG(m, m.x, m.y)}</g>`;
  return shapeSVG(m, m.x, m.y);
}

function trailSVG(i) {
  const a = Math.atan2(i.y2 - i.y1, i.x2 - i.x1), k = 7;
  const head = (s) => `${f(i.x2 - k * Math.cos(a + s))},${f(i.y2 - k * Math.sin(a + s))}`;
  const faint = i.outcome === 'suppressed' || i.outcome === 'timeout';
  const line = path(`M${f(i.x1)},${f(i.y1)} L${f(i.x2)},${f(i.y2)}${i.outcome === 'refused' || faint ? '' : ` M${head(-0.45)} L${f(i.x2)},${f(i.y2)} L${head(0.45)}`}`,
    { stroke: faint ? 'var(--muted)' : col(i.layer), width: 1.6, dash: faint ? '2 4' : i.hollow ? '6 4' : undefined, cls: `flow-trail flow-trail--${i.kind}` });
  // The kind's own shape sits on the line, so a still tells a vote from a call as the animation does.
  return i.kind === 'install' ? line : line + shapeSVG({ ...i, angle: a }, i.x1 + (i.x2 - i.x1) * 0.3, i.y1 + (i.y2 - i.y1) * 0.3);
}

function endSVG(i) {
  // A refusal's reason is a label of its own (placeLabel).
  const nx = -Math.sin(i.angle), ny = Math.cos(i.angle), ux = Math.cos(i.angle), uy = Math.sin(i.angle);
  const back = (d) => ({ x: i.x - ux * d, y: i.y - uy * d });
  const cls = `flow-end flow-end--${i.outcome}`;
  if (i.outcome === 'refused') {
    return path(`M${f(i.x + nx * 8)},${f(i.y + ny * 8)} L${f(i.x - nx * 8)},${f(i.y - ny * 8)} M${f(i.x)},${f(i.y)} L${f(i.x - ux * 12)},${f(i.y - uy * 12)}`, { stroke: 'var(--refusal)', width: 3, cls });
  }
  if (i.outcome === 'timeout') {
    return path(`M${f(i.x0)},${f(i.y0)} L${f(i.x)},${f(i.y)}`, { stroke: 'var(--muted)', dash: '2 5', cls })
      + text((i.x0 + i.x) / 2, (i.y0 + i.y) / 2, '?', { size: i.size * 1.4, mono: true, baseline: 'central', weight: 600, halo: true });
  }
  if (i.outcome === 'superseded') { // the losing value arrives and is struck through
    const b = back(9);
    return `<g class="${cls}">${shapeSVG(i, b.x, b.y)}${path(`M${f(b.x - 11)},${f(b.y + 5)} L${f(b.x + 11)},${f(b.y - 5)}`, { stroke: 'var(--ink)' })}</g>`;
  }
  if (i.outcome === 'empty') { const b = back(9); return `<g class="${cls}">${shapeSVG({ ...i, hollow: true }, b.x, b.y)}</g>`; }
  if (i.outcome === 'suppressed') { const b = back(16); return path(`M${f(b.x)},${f(b.y)} L${f(i.x - ux * 4)},${f(i.y - uy * 4)}`, { stroke: 'var(--muted)', width: 3, dash: '2 3', cls }); }
  // A signal: a solid tick where the handler ran, a hollow one where the node only passed it on.
  const c = col(i.layer);
  return `<circle class="${cls}" cx="${f(i.x + ux * 2)}" cy="${f(i.y + uy * 2)}" r="4.5" fill="${i.outcome === 'relayed' ? 'var(--bg)' : c}" stroke="${c}" stroke-width="1.5"/>`;
}

// What is under what: regions, edges, glyphs, messages, decorations, numerals, labels.
const ORDER = [['domain', 'group', 'floor'], ['edge'], ['glyph'], ['wrote', 'trail', 'end', 'glide'], ['deco', 'rule'], ['numeral'], ['label']];

/** Markup for a display list, inside an <svg> whose viewBox is the layout's logical size. */
export function toSVG(list, layout = 'landscape') {
  const { W, H } = LAYOUTS[layout];
  let s = `<rect x="0" y="0" width="${W}" height="${H}" fill="var(--bg)"/>`;
  for (const types of ORDER) for (const i of list) if (types.includes(i.type)) s += itemSVG(i);
  return s;
}

function itemSVG(i) {
  switch (i.type) {
    case 'domain':
      return rect(i.x, i.y, i.w, i.h, { rx: 10, stroke: 'var(--muted)', width: 1, dash: '6 5', cls: 'flow-domain' })
        + text(i.x + 6, i.y + 5, i.label, { size: i.size, anchor: 'start', fill: 'var(--muted)' });
    case 'group':
      return `<rect class="flow-group" x="${f(i.x)}" y="${f(i.y)}" width="${f(i.w)}" height="${f(i.h)}" rx="18" fill="${col(i.layer)}" fill-opacity="0.08" stroke="${col(i.layer)}" stroke-width="1"/>`
        + (i.label ? text(i.x + 4, i.y + i.h + 4, i.label, { size: i.size, anchor: 'start', fill: 'var(--muted)' }) : '');
    case 'floor': {
      const cw = i.name ? monoWidth(i.name, i.size) + 20 : 0;
      return (i.name ? chipSVG(i.x, i.y, i.name, i.met ? 'filled' : 'hollow', i.layer, i.size) : '')
        + text(i.x + cw, i.y, `floor ${i.count}/${i.floor}${i.met ? ' ✓' : ''}`, { size: i.size, mono: true, anchor: 'start', baseline: 'central', fill: i.met ? 'var(--ink)' : 'var(--muted)' });
    }
    case 'edge': {
      const line = i.live
        ? `<line class="flow-edge flow-edge--live" x1="${f(i.x1)}" y1="${f(i.y1)}" x2="${f(i.x2)}" y2="${f(i.y2)}" stroke="${col(i.layer)}" stroke-width="1.6" stroke-dasharray="7 9" stroke-dashoffset="${f(i.dash)}"/>`
        : `<line class="flow-edge" x1="${f(i.x1)}" y1="${f(i.y1)}" x2="${f(i.x2)}" y2="${f(i.y2)}" stroke="var(--muted)" stroke-width="1" stroke-opacity="0.6"/>`;
      if (!i.cut) return line;
      const x = (i.x1 + i.x2) / 2, y = (i.y1 + i.y2) / 2;
      return line + `<circle cx="${f(x)}" cy="${f(y)}" r="11" fill="var(--bg)"/>` + path(`M${f(x - 6)},${f(y + 8)} l6,-16 M${f(x)},${f(y + 8)} l6,-16`, { stroke: 'var(--ink)', cls: 'flow-partition' });
    }
    case 'glyph': return glyphSVG(i);
    case 'deco': return decoSVG(i);
    case 'rule': return text(i.x, i.y, i.text, { size: i.size, mono: true, anchor: 'start', fill: 'var(--muted)', halo: true });
    case 'wrote': return `<circle class="flow-trail flow-trail--kv_write" cx="${f(i.x)}" cy="${f(i.y)}" r="${f(i.r + 6)}" fill="none" stroke="${col(i.layer)}" stroke-width="1.5" stroke-dasharray="3 3"/>`;
    case 'trail': return trailSVG(i);
    case 'glide': return glideSVG(i);
    case 'end': return endSVG(i);
    case 'label': return text(i.x, i.y, i.text, { size: i.size, mono: true, anchor: 'start', fill: i.fill === 'refusal' ? 'var(--refusal)' : col(i.fill), halo: true });
    case 'numeral':
      return `<g class="flow-numeral${i.current ? ' flow-numeral--current' : ''}"><circle cx="${f(i.x)}" cy="${f(i.y)}" r="${f(i.r)}" fill="var(--surface)" stroke="${i.current ? 'var(--ink)' : 'var(--muted)'}" stroke-width="${i.current ? 2 : 1.2}"/>`
        + text(i.x, i.y + 0.5, String(i.n), { size: i.size, mono: true, baseline: 'central', weight: 600 }) + '</g>';
    default: return ''; // caption: the player's, outside the stage
  }
}

/** One sentence for assistive technology: the step's text alternative. */
export function describe(model, t) {
  const n = stepAt(model, t);
  return n ? `Step ${n} of ${model.steps.length}: ${model.steps[n - 1].alt}` : 'Before the first step.';
}
