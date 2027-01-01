// node docs/assets/viz/generic.test.mjs [scene.jsonl …] — no framework, no DOM. Exits non-zero on a failure.
//
// For each version-2 scene named (default: every authored scene under docs/examples/scenes/):
//   * seeking reproduces playback, as whole frames: at every step start, every event's t and t + 1, every
//     glide's midpoint, every keyframe's t and t ± 1, and 50 seeded random points, the display list drawn from
//     the nearest keyframe equals the one drawn from 0 — in both layouts, with and without motion. Keyframes
//     are added at each step start (where a step event sits at exactly the keyframe's t), inside every glide and
//     every 2 s, so a glide straddling a keyframe and an event at exactly a keyframe's t are sampled by construction;
//   * the layout holds (vocabulary §2.6): every glyph inside the stage and no two closer than two radii, in
//     landscape and portrait; no text below 11 CSS px and no radius below 16 at the narrowest width of each
//     layout; no rule label past the stage's edge; at most 12 glyphs; every decoration is inside the stage and
//     covers no glyph, no glyph's name and no other decoration;
//   * the scene reaches every step, and draws at least one glide (no example opens on a still).
// Then the legend (docs/examples/scenes/legend-*.scene.jsonl, the page docs/examples/reading-the-diagrams.md): together
// its scenes show every glyph kind, motion, outcome, decoration and state the renderer accepts.
// Then the refusals: an unknown message kind, decoration, property or glyph kind, and a step with no alt.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import * as R from './generic.js';
import { parseTrace } from '../flow-player.js';

let failures = 0;
function test(name, fn) {
  try { fn(); console.log(`ok   ${name}`); } catch (e) { failures++; console.log(`FAIL ${name}\n     ${e.message.split('\n').slice(0, 6).join('\n     ')}`); }
}

const here = fileURLToPath(new URL('.', import.meta.url));
const scenesDir = `${here}../../examples/scenes/`;
const files = process.argv.slice(2).length
  ? process.argv.slice(2)
  : readdirSync(scenesDir).filter((f) => f.endsWith('.jsonl')).map((f) => scenesDir + f);
assert.ok(files.length, 'no scene to test');

// mulberry32: the random sample points are the same on every run.
function seeded(seed) {
  let a = seed >>> 0;
  return () => { a = (a + 0x6d2b79f5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}

// The narrowest container each layout is drawn at: 560 CSS px for landscape, a 360 px phone less the page's
// and the player's margins for portrait. Scales above these only make text larger.
const NARROWEST = { landscape: 560, portrait: 300 };
const VIEWS = Object.keys(R.LAYOUTS).flatMap((layout) => [true, false].map((motion) => ({ layout, motion, scale: NARROWEST[layout] / R.LAYOUTS[layout].W })));

for (const file of files) {
  const name = file.split('/').pop();
  const trace = parseTrace(readFileSync(file, 'utf8'));
  let model;
  test(`${name}: the renderer accepts it`, () => { model = R.prepare(trace); });
  if (!model) continue;

  const stepTimes = model.steps.map((s) => s.t);
  const every2s = []; for (let t = 2000; t < model.duration; t += 2000) every2s.push(t);
  const midGlide = model.msgs.map((m) => m.t + 200);
  const keyed = R.withKeyframes(model, [...new Set([...stepTimes.filter((t) => t > 0), ...every2s, ...midGlide])]);

  const samples = new Set(stepTimes);
  for (const e of model.events) { samples.add(e.t); samples.add(e.t + 1); }
  for (const m of model.msgs) samples.add(m.t + R.GLIDE_MS / 2);
  for (const k of keyed.keyframes) { samples.add(k.t); samples.add(k.t - 1); samples.add(k.t + 1); }
  const rnd = seeded(0x5eed);
  for (let i = 0; i < 50; i++) samples.add(Math.floor(rnd() * model.duration));
  const points = [...samples].filter((t) => t >= 0 && t <= model.duration).sort((a, b) => a - b);

  test(`${name}: seeking from a keyframe draws the frame playing from 0 draws (${points.length} points × ${VIEWS.length} views)`, () => {
    for (const t of points) {
      for (const v of VIEWS) {
        const fromKey = R.frameAt(keyed, t, { ...v, useKeyframes: true });
        const fromZero = R.frameAt(model, t, { ...v, useKeyframes: false });
        assert.deepEqual(fromKey, fromZero, `t=${t} ${v.layout} motion=${v.motion}`);
      }
    }
  });

  test(`${name}: the comparison is not vacuous (a glide straddles a keyframe; an event sits at a keyframe's t)`, () => {
    const straddle = keyed.keyframes.find((k) => model.msgs.some((m) => m.kind !== 'kv_write' && m.t < k.t && k.t < m.t + R.GLIDE_MS));
    assert.ok(straddle, 'some keyframe falls inside a glide');
    const glides = R.frameAt(keyed, straddle.t + 1, { useKeyframes: true }).filter((i) => i.type === 'glide');
    assert.ok(glides.length > 0, `at t=${straddle.t + 1} a glide that began before the keyframe is drawn`);
    const atK = keyed.keyframes.find((k) => keyed.events.some((e) => e.ev !== 'keyframe' && e.t === k.t && e.seq > k.seq));
    assert.ok(atK, 'some event sits at exactly a keyframe\'s t, after it in the file');
    const st = R.stateAt(keyed, atK.t, { useKeyframes: true });
    const e = keyed.events.find((x) => x.ev !== 'keyframe' && x.t === atK.t && x.seq > atK.seq);
    if (e.ev === 'step') assert.equal(st.step, e.n, `the step at t=${atK.t} is in force from the keyframe`);
  });

  test(`${name}: every step is reached and the scene moves`, () => {
    for (const s of model.steps) assert.equal(R.stepAt(model, s.t), s.n, `step ${s.n} at ${s.t}`);
    assert.ok(model.msgs.length > 0, 'at least one message glides');
    const stepEvents = model.events.filter((e) => e.ev === 'step').map((e) => e.n);
    assert.deepEqual(stepEvents, model.steps.map((s) => s.n), 'a step event per header step, in order');
  });

  test(`${name}: every glyph fits the stage and keeps two radii apart, in both layouts`, () => {
    for (const layout of Object.keys(R.LAYOUTS)) {
      const { W, H } = R.LAYOUTS[layout];
      const r = R.sizes(NARROWEST[layout] / W).r;
      // Two components that are never on the stage together may share a place.
      const states = [0, ...model.events.map((e) => e.t)].map((t) => R.stateAt(model, t).comps);
      const together = (a, b) => states.some((s) => s[a].visible && s[b].visible);
      const ps = model.header.components.map((c) => ({ id: c.id, ...R.position(c, layout) }));
      for (const p of ps) assert.ok(p.x >= r && p.x <= W - r && p.y >= r && p.y <= H - r, `${layout}: ${p.id} at ${p.x},${p.y} leaves the stage`);
      for (let i = 0; i < ps.length; i++) for (let j = i + 1; j < ps.length; j++) {
        const d = Math.hypot(ps[i].x - ps[j].x, ps[i].y - ps[j].y);
        assert.ok(d >= 2 * r || !together(ps[i].id, ps[j].id), `${layout}: ${ps[i].id} and ${ps[j].id} are ${d.toFixed(0)} apart, under two radii (${2 * r})`);
      }
    }
  });

  test(`${name}: no text under 11 CSS px, no radius under 16, no rule label off the stage, at most 12 glyphs`, () => {
    for (const v of VIEWS) {
      const { W } = R.LAYOUTS[v.layout];
      for (const t of points) {
        const list = R.frameAt(model, t, v);
        assert.ok(list.filter((i) => i.type === 'glyph').length <= R.MAX_GLYPHS, `t=${t}: over ${R.MAX_GLYPHS} glyphs`);
        for (const i of list) {
          if (i.size !== undefined) assert.ok(i.size * v.scale >= R.TEXT_FLOOR_PX - 1e-9, `t=${t} ${v.layout}: ${i.type} text at ${(i.size * v.scale).toFixed(1)} px`);
          if (i.type === 'glyph') assert.ok(i.r * v.scale >= R.RADIUS_FLOOR_PX - 1e-9, `t=${t} ${v.layout}: radius ${(i.r * v.scale).toFixed(1)} px`);
          if (i.type === 'rule') assert.ok(i.x + i.text.length * i.size * 0.62 <= W, `t=${t} ${v.layout}: ${i.text} runs off the stage`);
        }
      }
    }
  });

  test(`${name}: decorations stay on the stage and cover no glyph, name or other decoration`, () => {
    const wide = (s, size) => s.length * size * 0.58; // the body face
    const apart = (a, b) => a.x + a.w <= b.x + 0.5 || b.x + b.w <= a.x + 0.5 || a.y + a.h <= b.y + 0.5 || b.y + b.h <= a.y + 0.5;
    for (const v of VIEWS) {
      const { W, H } = R.LAYOUTS[v.layout];
      for (const t of points) {
        const list = R.frameAt(model, t, v), at = `t=${t} ${v.layout}`;
        const solid = [], decos = [];
        for (const i of list) {
          if (i.type === 'glyph') {
            const w = i.kind === 'capability' ? i.label.length * i.size * 0.62 + 12 : 0;
            solid.push({ id: i.id, what: `glyph ${i.id}`, x: i.x - Math.max(i.r, w / 2), y: i.y - i.r, w: 2 * Math.max(i.r, w / 2), h: 2 * i.r });
            if (!w) { const lw = wide(i.label, i.size); solid.push({ id: i.id, what: `the name ${i.label}`, x: i.x - lw / 2, y: i.y + i.r + 6, w: lw, h: i.size }); }
          } else if (i.type === 'deco') decos.push({ id: i.host, what: `${i.deco} of ${i.host}`, x: i.x, y: i.y, w: i.w, h: i.h });
        }
        for (const s of solid) assert.ok(s.x >= -0.5 && s.x + s.w <= W + 0.5 && s.y >= -0.5 && s.y + s.h <= H + 0.5, `${at}: ${s.what} leaves the stage`);
        solid.forEach((a, k) => solid.slice(k + 1).forEach((b) => assert.ok(a.id === b.id || apart(a, b), `${at}: ${a.what} covers ${b.what}`)));
        // A region says who is in it, so nobody else may stand in it.
        for (const g of list.filter((i) => i.type === 'domain' || i.type === 'group')) {
          const members = R.stateAt(model, t).members[g.id] || (model.header.domains || []).find((d) => d.id === g.id).members;
          for (const n of list) if (n.type === 'glyph' && !members.includes(n.id)) assert.ok(apart(g, { x: n.x - n.r, y: n.y - n.r, w: 2 * n.r, h: 2 * n.r }), `${at}: ${n.id} stands inside ${g.id} and is no member`);
        }
        decos.forEach((a, k) => {
          assert.ok(a.x >= 0 && a.x + a.w <= W && a.y >= 0 && a.y + a.h <= H, `${at}: ${a.what} leaves the stage`);
          for (const s of solid) assert.ok(apart(a, s), `${at}: ${a.what} covers ${s.what}`);
          for (const b of decos.slice(k + 1)) assert.ok(apart(a, b), `${at}: ${a.what} covers ${b.what}`);
        });
      }
    }
  });

  test(`${name}: the SVG is well formed for a frame mid-glide`, () => {
    const m = model.msgs.find((x) => x.kind !== 'kv_write' && x.kind !== 'install');
    const svg = R.toSVG(R.frameAt(model, m.t + 300, {}), 'landscape');
    assert.ok(svg.includes('flow-glide'), 'a glide is drawn');
    assert.equal((svg.match(/<g\b/g) || []).length, (svg.match(/<\/g>/g) || []).length, 'groups balance');
  });
}

// ── The legend shows the whole vocabulary ──────────────────────────────────────────────────────────────
if (!process.argv[2]) test('the legend shows every glyph kind, motion, outcome, decoration, state and event the renderer accepts', () => {
  const seen = { glyph: new Set(), motion: new Set(), outcome: new Set(['delivered']), decoration: new Set(), state: new Set(), event: new Set(['keyframe', 'note', 'add', 'remove']), fill: new Set(), route: new Set(['direct']), layer: new Set() };
  for (const file of files.filter((x) => x.includes('/legend-'))) {
    const { header, events } = parseTrace(readFileSync(file, 'utf8'));
    for (const c of header.components) { seen.glyph.add(c.kind); seen.layer.add(c.layer); }
    for (const d of [...header.components, ...(header.groups || [])].flatMap((c) => c.decorations || [])) { seen.decoration.add(d.deco); if (d.fill && d.deco === 'chip') seen.fill.add(d.fill); }
    for (const e of events) {
      seen.event.add(e.ev);
      if (e.ev === 'msg') { seen.motion.add(e.kind); seen.outcome.add(e.outcome || 'delivered'); if (e.route) seen.route.add(e.route); }
      if (e.ev === 'state') { if (e.deco) { seen.decoration.add(e.deco); if (e.deco === 'chip' && e.set.fill) seen.fill.add(e.set.fill); } else for (const k of Object.keys(e.set)) seen.state.add(k); }
    }
  }
  const lacks = (what, all) => all.filter((x) => !seen[what].has(x)).map((x) => `${what} ${x}`);
  // A rule is written on its event in every scene, so `rule` as a state property needs no picture of its own.
  const missing = [...lacks('glyph', R.GLYPH_KINDS), ...lacks('motion', R.MSG_KINDS), ...lacks('outcome', R.OUTCOMES), ...lacks('decoration', Object.keys(R.DECORATIONS)),
    ...lacks('state', R.STATE_PROPS.filter((x) => x !== 'rule')), ...lacks('event', R.EVENT_KINDS), ...lacks('fill', R.CHIP_FILLS), ...lacks('route', R.ROUTES), ...lacks('layer', R.LAYERS)];
  assert.deepEqual(missing, [], 'a mark no legend scene shows');
});

// ── Refusals: the closed lists hold ────────────────────────────────────────────────────────────────────
const base = () => ({
  header: { format: 'mycelium-flow-trace', version: 2, source: 'authored', title: 't',
    components: [{ id: 'a', kind: 'node', x: 0.2, y: 0.5 }, { id: 'b', kind: 'node', x: 0.8, y: 0.5 }],
    steps: [{ n: 1, label: 'one', t: 0, alt: 'A sends to b.' }] },
  events: [{ t: 0, seq: 1, ev: 'step', n: 1 }, { t: 10, seq: 2, ev: 'msg', kind: 'gossip', from: 'a', to: 'b' }],
});
for (const [what, mutate, msg] of [
  ['an unknown message kind', (s) => { s.events[1].kind = 'teleport'; }, /not a message kind/],
  ['an unknown outcome', (s) => { s.events[1].outcome = 'lost'; }, /not an outcome/],
  ['an unknown decoration', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', deco: 'halo', set: {} }); }, /not a decoration/],
  ['a decoration property not in the table', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', deco: 'chip', set: { glow: 1 } }); }, /no property glow/],
  ['a state property not in the list', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', set: { star: true } }); }, /not a state property/],
  ['a property of the wrong type', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', deco: 'quorum', set: { filled: 'two' } }); }, /filled cannot be "two"/],
  ['a state of the wrong type', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', set: { dead: 'yes' } }); }, /dead cannot be "yes"/],
  ['a decoration on a host that does not carry it', (s) => { s.events.push({ t: 20, seq: 3, ev: 'state', on: 'a', deco: 'chain', set: { length: 1 } }); }, /a node does not carry chain/],
  ['a refusal with no reason', (s) => { s.events[1].outcome = 'refused'; }, /a refusal says its reason/],
  ['a rung on anything but a receipt', (s) => { s.events[1].rung = 2; }, /only a receipt carries rung/],
  ['a rung that is not on the ladder', (s) => { s.events[1].kind = 'receipt'; s.events[1].rung = 5; }, /rung 5 is not/],
  ['an unknown route', (s) => { s.events[1].kind = 'signal'; s.events[1].route = 'pigeon'; }, /route "pigeon" is not/],
  ['an unknown scope', (s) => { s.events[1].kind = 'signal'; s.events[1].scope = 'System'; }, /scope "System" is not/],
  ['a partition of an edge the header does not have', (s) => { s.events.push({ t: 20, seq: 3, ev: 'partition', edges: ['x'] }); }, /edges must name edges/],
  ['a domain with a member that is not there', (s) => { s.header.domains = [{ id: 'd', members: ['z'] }]; }, /domain d: a member is not/],
  ['a group whose layer is no colour token', (s) => { s.header.groups = [{ id: 'g', members: ['a'], layer: 'I" onload="x' }]; }, /group g: layer/],
  ['a title of two lines', (s) => { s.header.title = 'one\n  a --> b'; }, /title is not one line/],
  ['a step label of two lines', (s) => { s.header.steps[0].label = 'one\ntwo'; }, /label of step 1 is not one line/],
  ['a reason of two lines', (s) => { s.events[1].reason = 'one\ntwo'; }, /reason is not one line/],
  ['an unknown glyph kind', (s) => { s.header.components[0].kind = 'robot'; }, /not a glyph kind/],
  ['a step with no alt', (s) => { s.header.steps[0].alt = ' '; }, /no alt text/],
  ['time going backwards in seq order', (s) => { s.events[1].t = -1; }, /no time|backwards/],
  ['a keyframe that is not the fold of the events before it', (s) => {
    s.events.push({ t: 20, seq: 3, ev: 'keyframe', state: { comps: { a: { visible: true }, b: { visible: false } }, decos: {}, members: {}, cut: {}, step: 1, labels: {}, note: null } });
  }, /keyframe at seq 3 is not the fold/],
  ['thirteen glyphs at once', (s) => { for (let i = 0; i < 11; i++) s.header.components.push({ id: `n${i}`, kind: 'node', x: 0.5, y: 0.5 }); }, /cap is 12/],
]) {
  test(`refused: ${what}`, () => {
    const s = base(); mutate(s);
    assert.throws(() => R.prepare(s), msg);
  });
}
test('accepted: the base scene', () => { R.prepare(base()); });
test('accepted: a keyframe that is the fold of the events before it', () => {
  const s = base();
  s.events.push({ t: 20, seq: 3, ev: 'keyframe', state: { comps: { a: { visible: true }, b: { visible: true } }, decos: {}, members: {}, cut: {}, step: 1, labels: {}, note: null } });
  R.prepare(s);
});

if (failures) { console.log(`${failures} failed`); process.exit(1); }
console.log('generic renderer: all passed');
