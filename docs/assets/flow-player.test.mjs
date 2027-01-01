// node docs/assets/flow-player.test.mjs [recorded-trace.jsonl] — no framework, no DOM. Exits non-zero on a failure.
// With a path, the seek checks also run over that recorded trace (CI passes the one it just recorded).
//
// Seeking is reproducible: for every walkthrough step k, seek(k) (from a fresh timeline, and from the end of
// the run) leaves the same scene and draws the same frame, call for call, as stepping forward from the start
// to k. Also: the player refuses a trace of an unknown format or version, and reads the current one.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as R from './viz/microgrid.js';
import { Timeline, parseTrace, TraceError, provenanceLabel, stepLinkTarget, ownKey } from './flow-player.js';

let failures = 0;
function test(name, fn) {
  try { fn(); console.log(`ok   ${name}`); } catch (e) { failures++; console.log(`FAIL ${name}\n     ${e.message}`); }
}

// A synthetic run in the recorder's shape: posts every other frame, claims that are held, then acked.
function syntheticTrace() {
  const header = { format: 'mycelium-flow-trace', version: 1, example: 'microgrid_viz', git_sha: 'abcdef1234567', steps: 5 };
  const frames = [];
  let posted = 0, nextId = 1, battery = 0, charger = 0;
  const pool = [], recent = [], holding = [];
  const steps = { 1: 1, 3: 4, 9: 2 + 1, 14: 4, 40: 5 };
  for (let i = 0; i < 48; i++) {
    if (i < 30 && i % 2 === 1) { pool.push({ id: nextId, kwh: 1 + (nextId % 4) }); nextId++; posted++; }
    if (i % 3 === 0 && pool.length) {
      const f = pool.shift();
      holding.push({ ...f, by: f.id % 2 ? 'community-battery' : 'ev-charger' });
    }
    if (i % 5 === 4 && holding.length) {
      const h = holding.shift();
      if (h.by === 'community-battery') battery++; else charger++;
      recent.unshift(h); recent.length = Math.min(recent.length, 8);
    }
    const f = {
      t: i * 200, generation: i + 1, posted_total: posted, available: pool.length, pool: pool.map((p) => ({ ...p })),
      battery_claimed: battery, charger_claimed: charger, forecaster_sees: pool.length, tariff_sees: pool.length,
      recent: recent.map((r) => ({ ...r })), holding: holding.map((h) => ({ ...h })), exactly_once_ok: true,
    };
    const k = Object.entries(steps).find(([at]) => Number(at) === i);
    if (k) { f.step = k[1]; f.note = `step ${k[1]}`; }
    frames.push(f);
  }
  // Keep the steps 1..5 in frame order.
  let n = 0;
  for (const f of frames) if (f.step) { f.step = ++n; f.note = `step ${n}`; }
  return [header, ...frames].map((x) => JSON.stringify(x)).join('\n') + '\n';
}

// A 2D context that records every call and property write, so two frames can be compared exactly.
function recordingCtx() {
  const log = [];
  const target = { canvas: { width: R.WIDTH, height: R.HEIGHT } };
  const ctx = new Proxy(target, {
    get(t, prop) {
      if (prop in t) return t[prop];
      return (...args) => { log.push([prop, ...args]); };
    },
    set(t, prop, value) { log.push(['=', prop, value]); return true; },
  });
  return { ctx, log };
}

function frameOf(tl) {
  const { ctx, log } = recordingCtx();
  tl.draw(ctx, { palette: R.LIVE_PALETTE, motion: true });
  return log;
}

function sceneOf(tl) {
  const { random, ...rest } = tl.scene;
  return JSON.parse(JSON.stringify({ ...rest, seenRecent: [...rest.seenRecent], slots: [...rest.slots] }));
}

const trace = parseTrace(syntheticTrace());

test('the synthetic trace marks steps 1 to 5', () => {
  const tl = new Timeline(trace.frames, R);
  assert.deepEqual([...tl.steps.keys()], [1, 2, 3, 4, 5]);
});

// The seek check, for every step of a trace: from a fresh timeline and from the end, seek(k) leaves the scene
// and draws the frame that stepping forward from the start draws.
function seekChecks(name, trace) {
  const steps = [...new Timeline(trace.frames, R).steps.keys()];
  for (const k of steps) test(`${name}: seek to step ${k} equals playing forward to it`, () => {
    const played = new Timeline(trace.frames, R);
    const idx = played.steps.get(k);
    for (let i = 1; i <= idx; i++) played.advanceTo(i);

    const fresh = new Timeline(trace.frames, R);
    fresh.seek(idx);

    const back = new Timeline(trace.frames, R);
    back.seek(trace.frames.length - 1);
    back.seek(idx);

    for (const [name, tl] of [['fresh seek', fresh], ['backward seek', back]]) {
      assert.equal(tl.index, played.index, `${name}: index`);
      assert.equal(tl.time, played.time, `${name}: time`);
      assert.deepEqual(sceneOf(tl), sceneOf(played), `${name}: scene`);
      assert.deepEqual(frameOf(tl), frameOf(played), `${name}: drawn frame`);
    }
  });
}
seekChecks('synthetic', trace);
if (process.argv[2]) {
  const recorded = parseTrace(readFileSync(process.argv[2], 'utf8'));
  test(`${process.argv[2]}: a recorded trace with every step`, () => {
    assert.equal(recorded.header.source, 'recorded');
    assert.ok(recorded.frames.length > 10, 'more than a handful of snapshots');
  });
  seekChecks(process.argv[2], recorded);
}

test('a claim pulls its packet when the fact is first held, not when it is acked', () => {
  const base = { posted_total: 1, pool: [], recent: [], holding: [], exactly_once_ok: true };
  const scene = R.createScene(R.WIDTH, { random: () => 0.5 });
  R.ingest(scene, { ...base, t: 0, pool: [{ id: 7, kwh: 2 }] }, { animate: true, at: 0 });
  R.ingest(scene, { ...base, t: 200, holding: [{ id: 7, kwh: 2, by: 'ev-charger' }] }, { animate: true, at: 200 });
  assert.equal(scene.pulls.length, 1, 'the claim (fact held) starts the pull');
  assert.equal(scene.pulls[0].start, 200);
  R.ingest(scene, { ...base, t: 400, recent: [{ id: 7, kwh: 2, by: 'ev-charger' }] }, { animate: true, at: 400 });
  assert.equal(scene.pulls.filter((p) => p.start === 400).length, 0, 'the ack starts no second pull');
});

test('a frame with transients in flight draws them (the comparison is not vacuous)', () => {
  const tl = new Timeline(trace.frames, R);
  tl.seek(trace.frames.findIndex((f, i) => i > 0 && f.posted_total > trace.frames[i - 1].posted_total && trace.frames[i - 1].posted_total > 0));
  assert.ok(tl.scene.drops.length > 0, 'a post just happened, so a packet is falling');
  const still = frameOf(tl).length;
  const { ctx, log } = recordingCtx();
  tl.draw(ctx, { palette: R.LIVE_PALETTE, motion: false });
  assert.ok(still > log.length, 'with motion the frame draws more than the still');
});

test('drawing does not change the scene', () => {
  const tl = new Timeline(trace.frames, R);
  tl.seek(trace.frames.length - 1);
  const before = sceneOf(tl);
  frameOf(tl); frameOf(tl);
  assert.deepEqual(sceneOf(tl), before);
});

test('an unknown format is refused', () => {
  assert.throws(() => parseTrace('{"format":"something-else","version":1}\n{"t":0}\n'), TraceError);
});

test('an unknown version is refused', () => {
  assert.throws(() => parseTrace('{"format":"mycelium-flow-trace","version":3}\n{"t":0}\n'), /version 3/);
});

test('version 2 reads events, and refuses a line that is not one', () => {
  const v2 = '{"format":"mycelium-flow-trace","version":2}\n';
  const ok = parseTrace(v2 + '{"t":0,"seq":1,"ev":"step","n":1}\n{"t":5,"seq":2,"ev":"msg","kind":"gossip"}\n');
  assert.equal(ok.events.length, 2);
  assert.throws(() => parseTrace(v2 + '{"t":0,"generation":1}\n'), /not an event/);
  assert.throws(() => parseTrace(v2 + '{"t":0,"seq":2,"ev":"step"}\n{"t":1,"seq":2,"ev":"step"}\n'), /does not rise/);
});

test('a trace with no header is refused', () => {
  assert.throws(() => parseTrace('{"t":0,"generation":1}\n'), TraceError);
});

test('time going backwards is refused', () => {
  assert.throws(() => parseTrace('{"format":"mycelium-flow-trace","version":1}\n{"t":5}\n{"t":3}\n'), /backwards/);
});

test('the browser keeps its keys, and a link and a disclosure keep theirs', () => {
  const on = (match) => ({ closest: (s) => (match && s.split(', ').includes(match) ? {} : null) });
  assert.ok(ownKey({ target: on(null) }));
  for (const k of ['altKey', 'ctrlKey', 'metaKey']) assert.ok(!ownKey({ target: on(null), [k]: true }), k);
  for (const tag of ['a', 'summary']) assert.ok(!ownKey({ target: on(tag) }), tag);
});

test('the label names the commit', () => {
  assert.equal(provenanceLabel(trace.header), 'Recorded illustration of one run; not a replay. (commit abcdef1)');
  assert.equal(provenanceLabel({}), 'Recorded illustration of one run; not a replay. (commit unknown)');
});

test('a step link finds its player by the fragment, whether its href is relative or absolute', () => {
  const page = 'https://example.org/mycelium/examples/microgrid/';
  assert.equal(stepLinkTarget('#microgrid-flow', page), 'microgrid-flow');
  // What the theme leaves in the DOM under instant navigation: the same link, made absolute.
  assert.equal(stepLinkTarget('https://example.org/mycelium/examples/microgrid/#microgrid-flow', page), 'microgrid-flow');
  assert.equal(stepLinkTarget('https://example.org/mycelium/examples/microgrid/', page), '');
  // The same page under its other name.
  assert.equal(stepLinkTarget('https://example.org/mycelium/examples/microgrid/index.html#microgrid-flow', page), 'microgrid-flow');
  assert.equal(stepLinkTarget('#microgrid-flow', page + 'index.html'), 'microgrid-flow');
  // A step link to another page navigates there; it does not jump this page's player of the same id.
  assert.equal(stepLinkTarget('../other/#microgrid-flow', page), '');
  assert.equal(stepLinkTarget('https://elsewhere.org/mycelium/examples/microgrid/#microgrid-flow', page), '');
});

test('step marks out of order, repeated, or not what the header says are refused', () => {
  const h = '{"format":"mycelium-flow-trace","version":1,"steps":2}\n';
  assert.throws(() => parseTrace(h + '{"t":0,"step":2}\n{"t":1,"step":1}\n'), /step 2 marked where step 1 was due/);
  assert.throws(() => parseTrace(h + '{"t":0,"step":1}\n{"t":1,"step":1}\n{"t":2,"step":2}\n'), /step 1 marked where step 2 was due/);
  assert.throws(() => parseTrace(h + '{"t":0,"step":1}\n'), /names 2 steps; 1 are marked/);
  assert.equal(parseTrace(h + '{"t":0,"step":1}\n{"t":1}\n{"t":2,"step":2}\n').frames.length, 3);
});

if (failures) { console.log(`${failures} failed`); process.exit(1); }
console.log('flow-player: all passed');
