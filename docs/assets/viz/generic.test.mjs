// node docs/assets/viz/generic.test.mjs [scene.jsonl …] — no framework, no DOM. Exits non-zero on a failure.
//
// For each version-2 scene named (default: every authored scene under docs/examples/scenes/):
//   * seeking reproduces playback, as whole frames: at every step start, every event's t and t + 1, every
//     glide's midpoint, every keyframe's t and t ± 1, and 50 seeded random points, the display list drawn from
//     the nearest keyframe equals the one drawn from 0 — in both layouts, with and without motion. Keyframes
//     are added at each step start (where a step event sits at exactly the keyframe's t) and every 2 s, so a
//     glide straddling a keyframe and an event at exactly a keyframe's t are sampled by construction;
//   * the layout holds (vocabulary §2.6): every glyph inside the stage and no two closer than two radii, in
//     landscape and portrait; no text below 11 CSS px and no radius below 16 at the narrowest width of each
//     layout; no rule label past the stage's edge; at most 12 glyphs;
//   * the scene reaches every step, and draws at least one glide (no example opens on a still).
// Then the refusals: an unknown message kind, decoration, property or glyph kind, and a step with no alt.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import * as R from './generic.js';
import { parseTrace } from '../flow-player.js';

// The coverage gate reads one case for the suite (scripts/ci-test-coverage.py); --list names it and runs nothing.
const CASE = 'docs/assets/viz/generic.test.mjs::suite';
if (process.argv[2] === '--list') { console.log(`@@case-list@@ ${CASE}`); process.exit(0); }
console.log(`@@case@@ ${CASE}`);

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

// The narrowest container each layout is drawn at: 560 CSS px for landscape, a 360 px phone less its 16 px
// gutters for portrait. Scales above these only make text larger.
const NARROWEST = { landscape: 560, portrait: 360 - 32 };
const VIEWS = Object.keys(R.LAYOUTS).flatMap((layout) => [true, false].map((motion) => ({ layout, motion, scale: NARROWEST[layout] / R.LAYOUTS[layout].W })));

for (const file of files) {
  const name = file.split('/').pop();
  const trace = parseTrace(readFileSync(file, 'utf8'));
  let model;
  test(`${name}: the renderer accepts it`, () => { model = R.prepare(trace); });
  if (!model) continue;

  const stepTimes = model.steps.map((s) => s.t);
  const every2s = []; for (let t = 2000; t < model.duration; t += 2000) every2s.push(t);
  const keyed = R.withKeyframes(model, [...new Set([...stepTimes.filter((t) => t > 0), ...every2s])]);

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
    const straddle = keyed.keyframes.find((k) => model.msgs.some((m) => m.t < k.t && k.t < m.t + R.GLIDE_MS));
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
      const ps = model.header.components.map((c) => ({ id: c.id, ...R.position(c, layout) }));
      for (const p of ps) assert.ok(p.x >= r && p.x <= W - r && p.y >= r && p.y <= H - r, `${layout}: ${p.id} at ${p.x},${p.y} leaves the stage`);
      for (let i = 0; i < ps.length; i++) for (let j = i + 1; j < ps.length; j++) {
        const d = Math.hypot(ps[i].x - ps[j].x, ps[i].y - ps[j].y);
        assert.ok(d >= 2 * r, `${layout}: ${ps[i].id} and ${ps[j].id} are ${d.toFixed(0)} apart, under two radii (${2 * r})`);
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

  test(`${name}: the SVG is well formed for a frame mid-glide`, () => {
    const m = model.msgs[0];
    const svg = R.toSVG(R.frameAt(model, m.t + 300, {}), 'landscape');
    assert.ok(svg.includes('flow-glide'), 'a glide is drawn');
    assert.equal((svg.match(/<g\b/g) || []).length, (svg.match(/<\/g>/g) || []).length, 'groups balance');
  });
}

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
  ['an unknown glyph kind', (s) => { s.header.components[0].kind = 'robot'; }, /not a glyph kind/],
  ['a step with no alt', (s) => { s.header.steps[0].alt = ' '; }, /no alt text/],
  ['time going backwards in seq order', (s) => { s.events[1].t = -1; }, /no time|backwards/],
  ['a keyframe that is not the fold of the events before it', (s) => {
    s.events.push({ t: 20, seq: 3, ev: 'keyframe', state: { comps: { a: { visible: true }, b: { visible: false } }, decos: {}, step: 1, labels: {}, note: null } });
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
  s.events.push({ t: 20, seq: 3, ev: 'keyframe', state: { comps: { a: { visible: true }, b: { visible: true } }, decos: {}, step: 1, labels: {}, note: null } });
  R.prepare(s);
});

if (failures) { console.log(`${failures} failed`); process.exit(1); }
console.log('generic renderer: all passed');
