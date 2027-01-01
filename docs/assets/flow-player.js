// The flow player: draws an example's animated diagram from a trace. A plain ES module, no framework.
//
// Two kinds of trace (docs/examples/traces/FORMAT.md):
//   * version 1 — a recorded run as /state snapshots, drawn by the example's own canvas renderer (FlowPlayer,
//     below; the microgrid page);
//   * version 2 — a scene of components, messages and state changes, drawn by the generic SVG renderer
//     (docs/assets/viz/generic.js) as a pure function of time (ScenePlayer, further below; a mount point with
//     `data-flow-scene`). An authored scene leads unless the mount asks for the recording and it loads.
//
// Version 1:
// Mount point, on any page:
//   <div class="flow-player" id="microgrid-flow"
//        data-flow-trace="examples/traces/microgrid.jsonl"   (relative to the site root)
//        data-flow-renderer="microgrid"                       (docs/assets/viz/<name>.js)
//        data-flow-label="A recorded run of the microgrid example"></div>
// Step links, anywhere on the page:
//   <a href="#microgrid-flow" data-flow-step="3">▶ show this step</a>
//
// The trace format is docs/examples/traces/FORMAT.md: a header line naming the format and version, then
// JSON lines, one /state snapshot each, with a rising `t` (ms); a line that carries `"step": k` (and a
// `"note"`) marks walkthrough step k. An unknown format or version is refused with a visible message.
// A renderer module exports createScene, ingest, render, describe and paletteFrom, and optionally
// prepare (docs/assets/viz/microgrid.js is the reference).
//
// Seeking is reproducible: the scene is derived state that the Timeline rebuilds by re-running ingest
// from the first snapshot, with a seeded jitter source, and the renderer draws from (snapshot, scene,
// time) without changing the scene. So seek(k), from anywhere, draws what playing forward to k draws
// (docs/assets/flow-player.test.mjs checks it for every step).
//
// Accessibility: every control is a native button, select or range input with an ARIA label; the
// player also takes Space (play/pause), ←/→ (step), Home/End and 1–9 (jump to a step) when focused.
// With prefers-reduced-motion it starts paused on step 1, draws no transient motion, and shows each
// step's frame as a still below the player. Colours come from CSS variables, so both themes work.

const SITE_ROOT = new URL('../', import.meta.url);
const SPEEDS = [0.5, 1, 2];
export const TRACE_FORMAT = 'mycelium-flow-trace';
// Version 1: one `/state` snapshot per line, drawn by the example's own renderer (FlowPlayer).
// Version 2: a header with components and steps, then events, drawn by the generic renderer (ScenePlayer).
export const TRACE_VERSIONS = [1, 2];

/** A trace this player cannot read: the message is shown to the reader as it is. */
export class TraceError extends Error {}

/**
 * Parse a JSON-lines trace: version 1 into { header, frames }, version 2 into { header, events }. Throws
 * TraceError on anything it cannot read. (A version-2 trace's events are checked against the vocabulary's
 * closed lists by the renderer's prepare(), not here.)
 */
export function parseTrace(text) {
  const lines = text.split('\n').map((l, i) => [l, i + 1]).filter(([l]) => l.trim());
  if (!lines.length) throw new TraceError('it is empty');
  let header;
  try { header = JSON.parse(lines[0][0]); } catch (e) { throw new TraceError(`line 1 is not JSON: ${e.message}`); }
  if (!header || header.format !== TRACE_FORMAT) {
    throw new TraceError(`it is not a ${TRACE_FORMAT} (its first line names format ${JSON.stringify(header && header.format)})`);
  }
  if (!TRACE_VERSIONS.includes(header.version)) {
    throw new TraceError(`it is ${TRACE_FORMAT} version ${JSON.stringify(header.version)}; this player reads version ${TRACE_VERSIONS.join(', ')}`);
  }
  if (header.version === 2) {
    const events = [];
    lines.slice(1).forEach(([line, i]) => {
      let e;
      try { e = JSON.parse(line); } catch (err) { throw new TraceError(`line ${i} is not JSON: ${err.message}`); }
      if (typeof e !== 'object' || e === null || typeof e.t !== 'number' || typeof e.seq !== 'number' || typeof e.ev !== 'string') {
        throw new TraceError(`line ${i}: not an event with a numeric "t", a numeric "seq" and an "ev"`);
      }
      events.push(e);
    });
    for (let i = 1; i < events.length; i++) {
      if (events[i].seq <= events[i - 1].seq) throw new TraceError(`line ${i + 2}: "seq" does not rise`);
    }
    return { header, events };
  }
  const frames = [];
  lines.slice(1).forEach(([line, i]) => {
    let f;
    try { f = JSON.parse(line); } catch (e) { throw new TraceError(`line ${i} is not JSON: ${e.message}`); }
    if (typeof f !== 'object' || f === null || typeof f.t !== 'number') {
      throw new TraceError(`line ${i}: not a snapshot with a numeric "t"`);
    }
    frames.push(f);
  });
  if (!frames.length) throw new TraceError('it has a header and no snapshots');
  for (let i = 1; i < frames.length; i++) {
    if (frames[i].t < frames[i - 1].t) throw new TraceError(`line ${i + 2}: "t" goes backwards`);
  }
  // Steps are marked once each, in order from 1, and the header says how many (FORMAT.md).
  let marked = 0;
  frames.forEach((f, i) => {
    if (f.step === undefined) return;
    if (f.step !== marked + 1) throw new TraceError(`line ${i + 2}: step ${f.step} marked where step ${marked + 1} was due`);
    marked = f.step;
  });
  if (typeof header.steps === 'number' && header.steps !== marked) {
    throw new TraceError(`the header names ${header.steps} steps; ${marked} are marked`);
  }
  return { header, frames };
}

// A small seeded PRNG (mulberry32), so the renderer's jitter is the same on every playback.
function seeded(seed) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * The DOM-free half of the player: which snapshot is current, the playback time, and the renderer's
 * derived scene. seek() rebuilds the scene from the first snapshot; advanceTo() continues it.
 */
export class Timeline {
  constructor(frames, renderer, { seed = 0x5eed } = {}) {
    this.frames = frames;
    this.R = renderer;
    this.seed = seed;
    this.steps = new Map(); // step number → frame index
    frames.forEach((f, i) => { if (typeof f.step === 'number' && !this.steps.has(f.step)) this.steps.set(f.step, i); });
    this.seek(0);
  }

  reset() {
    this.scene = this.R.createScene(this.R.WIDTH, { random: seeded(this.seed) });
    if (this.R.prepare) this.R.prepare(this.scene, this.frames);
    this.index = -1;
  }

  ingestNext() {
    this.index++;
    const f = this.frames[this.index];
    this.R.ingest(this.scene, f, { animate: true, at: f.t });
  }

  /** Jump to snapshot i: ingest every snapshot from the first, so the scene is what playing would give. */
  seek(i) {
    const target = Math.min(Math.max(i, 0), this.frames.length - 1);
    this.reset();
    while (this.index < target) this.ingestNext();
    this.time = this.frames[target].t;
  }

  /** Move forward to snapshot i through every snapshot in between. */
  advanceTo(i) {
    const target = Math.min(i, this.frames.length - 1);
    while (this.index < target) this.ingestNext();
    this.time = Math.max(this.time, this.frames[this.index].t);
  }

  /** Draw the current snapshot at the current time. */
  draw(ctx, opts = {}) {
    this.R.render(ctx, this.frames[this.index], { ...opts, scene: this.scene, now: this.time });
  }
}

/** "Recorded illustration of one run; not a replay. (commit abc1234)", from the trace header. */
export function provenanceLabel(header) {
  const sha = typeof header.git_sha === 'string' && header.git_sha ? header.git_sha.slice(0, 7) : 'unknown';
  return `Recorded illustration of one run; not a replay. (commit ${sha})`;
}

function el(tag, attrs = {}, text) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Whether a key is the player's: not with Alt, Ctrl or Meta, which are the browser's, nor on a link or a disclosure. */
export function ownKey(e) {
  return !(e.altKey || e.ctrlKey || e.metaKey) && !(e.target.closest && e.target.closest('a, summary'));
}

export class FlowPlayer {
  constructor(root, trace, renderer) {
    this.root = root;
    this.header = trace.header;
    this.R = renderer;
    this.tl = new Timeline(trace.frames, renderer);
    this.frames = this.tl.frames;
    this.steps = this.tl.steps;
    this.reduced = matchMedia('(prefers-reduced-motion: reduce)');
    this.playing = false;
    this.speed = 1;
    this.lastNow = null;
    this.build();
    this.seek(0);
    if (this.reduced.matches) {
      this.buildStills();
      if (this.steps.has(1)) this.jumpTo(1, { scroll: false });
    } else {
      this.play();
    }
    requestAnimationFrame((now) => this.tick(now));
  }

  build() {
    const r = this.root;
    r.textContent = '';
    r.classList.add('flow-player--ready');
    r.tabIndex = -1;
    const label = `${r.dataset.flowLabel || 'A recorded run'}. ${provenanceLabel(this.header)}`;
    this.provenance = el('p', { class: 'flow-player__provenance' }, provenanceLabel(this.header));
    this.canvas = el('canvas', {
      width: this.R.WIDTH, height: this.R.HEIGHT, role: 'img', class: 'flow-player__canvas', 'aria-label': label,
    });
    this.ctx = this.canvas.getContext('2d');

    const bar = el('div', { class: 'flow-player__controls', role: 'group', 'aria-label': `${label}: playback controls` });
    this.btnBack = el('button', { type: 'button', 'aria-label': 'Step back one frame' }, '⏮');
    this.btnPlay = el('button', { type: 'button', 'aria-label': 'Play' }, '▶');
    this.btnFwd = el('button', { type: 'button', 'aria-label': 'Step forward one frame' }, '⏭');
    this.selSpeed = el('select', { 'aria-label': 'Playback speed' });
    for (const s of SPEEDS) {
      const o = el('option', { value: String(s) }, `${s}×`);
      if (s === 1) o.selected = true;
      this.selSpeed.append(o);
    }
    this.scrub = el('input', {
      type: 'range', min: '0', max: String(Math.max(this.frames.length - 1, 0)), step: '1', value: '0',
      'aria-label': 'Position in the recorded run', class: 'flow-player__scrub',
    });
    this.clock = el('span', { class: 'flow-player__clock', 'aria-hidden': 'true' });
    bar.append(this.btnBack, this.btnPlay, this.btnFwd, this.selSpeed, this.scrub, this.clock);

    const chips = el('div', { class: 'flow-player__steps', role: 'group', 'aria-label': 'Jump to a walkthrough step' });
    for (const k of [...this.steps.keys()].sort((a, b) => a - b)) {
      const b = el('button', { type: 'button', 'data-step': String(k), 'aria-label': `Jump to step ${k}: ${this.frames[this.steps.get(k)].note || ''}` }, String(k));
      b.addEventListener('click', () => this.jumpTo(k, { scroll: false }));
      chips.append(b);
    }
    this.chips = chips;

    this.caption = el('p', { class: 'flow-player__caption', 'aria-live': 'polite' });
    this.summary = el('p', { class: 'flow-player__summary' });

    r.append(this.provenance, this.canvas, bar, chips, this.caption, this.summary);

    this.btnBack.addEventListener('click', () => { this.pause(); this.seek(this.index - 1); });
    this.btnFwd.addEventListener('click', () => { this.pause(); this.advanceTo(this.index + 1); });
    this.btnPlay.addEventListener('click', () => (this.playing ? this.pause() : this.play()));
    this.selSpeed.addEventListener('change', () => { this.speed = Number(this.selSpeed.value) || 1; });
    this.scrub.addEventListener('input', () => { this.pause(); this.seek(Number(this.scrub.value)); });
    r.addEventListener('keydown', (e) => this.onKey(e));
  }

  // Reduced motion: each step's frame as a still, captioned, under the player.
  buildStills() {
    const box = el('div', { class: 'flow-player__stills' });
    for (const k of [...this.steps.keys()].sort((a, b) => a - b)) {
      const f = this.frames[this.steps.get(k)];
      const fig = el('figure');
      const c = el('canvas', { width: this.R.WIDTH, height: this.R.HEIGHT, role: 'img', 'aria-label': `Step ${k}: ${this.R.describe(f)}` });
      const still = new Timeline(this.frames, this.R);
      still.seek(this.steps.get(k));
      still.draw(c.getContext('2d'), { palette: this.R.paletteFrom(this.root), motion: false });
      fig.append(c, el('figcaption', {}, `Step ${k}: ${f.note || ''}`));
      box.append(fig);
    }
    this.root.append(box);
    this.stills = box;
  }

  onKey(e) {
    if (!ownKey(e) || e.target === this.selSpeed || e.target === this.scrub) return; // native keys there
    if (e.key === ' ' && e.target.tagName !== 'BUTTON') { e.preventDefault(); this.playing ? this.pause() : this.play(); }
    else if (e.key === 'ArrowLeft') { e.preventDefault(); this.pause(); this.seek(this.index - 1); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); this.pause(); this.advanceTo(this.index + 1); }
    else if (e.key === 'Home') { e.preventDefault(); this.pause(); this.seek(0); }
    else if (e.key === 'End') { e.preventDefault(); this.pause(); this.seek(this.frames.length - 1); }
    else if (/^[1-9]$/.test(e.key) && this.steps.has(Number(e.key))) { e.preventDefault(); this.jumpTo(Number(e.key), { scroll: false }); }
  }

  play() {
    if (this.index >= this.frames.length - 1) this.seek(0);
    this.playing = true;
    this.lastNow = null;
    this.btnPlay.textContent = '⏸';
    this.btnPlay.setAttribute('aria-label', 'Pause');
  }

  pause() {
    this.playing = false;
    this.btnPlay.textContent = '▶';
    this.btnPlay.setAttribute('aria-label', 'Play');
  }

  /** Show step `k`'s frame, paused; scrolls the player into view unless `scroll` is false. */
  jumpTo(k, { scroll = true } = {}) {
    if (!this.steps.has(k)) return false;
    this.pause();
    this.seek(this.steps.get(k));
    if (scroll) {
      this.root.scrollIntoView({ behavior: this.reduced.matches ? 'auto' : 'smooth', block: 'center' });
      this.root.focus({ preventScroll: true });
    }
    return true;
  }

  get index() { return this.tl.index; }

  // Jump: the timeline re-ingests from the first snapshot, so this draws what playing forward draws.
  seek(i) {
    this.tl.seek(i);
    this.update();
  }

  // Move forward through every frame in between, so each post and claim animates.
  advanceTo(i) {
    this.tl.advanceTo(i);
    this.update();
  }

  update() {
    const f = this.frames[this.index];
    this.scrub.value = String(this.index);
    this.scrub.setAttribute('aria-valuetext', `frame ${this.index + 1} of ${this.frames.length}`);
    this.clock.textContent = `${(f.t / 1000).toFixed(1)} s`;
    // The caption names the step this frame belongs to (the latest marked at or before it).
    let current = null;
    for (const [k, idx] of this.steps) if (idx <= this.index && (!current || idx >= this.steps.get(current))) current = k;
    const text = current ? `Step ${current}: ${this.frames[this.steps.get(current)].note || ''}` : 'Before the first step.';
    if (this.caption.textContent !== text) this.caption.textContent = text;
    for (const b of this.chips.querySelectorAll('button')) {
      b.setAttribute('aria-pressed', String(Number(b.dataset.step) === current));
    }
    this.summary.textContent = this.R.describe(f);
    this.canvas.setAttribute('aria-label', `${provenanceLabel(this.header)}. ${this.R.describe(f)}`);
  }

  tick(now) {
    if (!this.root.isConnected) return; // the page navigated away (instant navigation)
    if (this.playing && this.lastNow !== null) {
      this.tl.time += (now - this.lastNow) * this.speed;
      let next = this.index;
      while (next + 1 < this.frames.length && this.frames[next + 1].t <= this.tl.time) next++;
      if (next !== this.index) this.advanceTo(next);
      if (this.index >= this.frames.length - 1) this.pause();
    }
    this.lastNow = now;
    this.tl.draw(this.ctx, { palette: this.R.paletteFrom(this.root), motion: !this.reduced.matches });
    markPainted(this.root);
    requestAnimationFrame((n) => this.tick(n));
  }
}

// ── Version 2: a scene drawn by the generic renderer, as a pure function of time ─────────────────────────
//
// Mount point:
//   <div class="flow-player" id="fleet-flow" data-flow-renderer="generic"
//        data-flow-scene="examples/scenes/x.scene.jsonl"      (authored, checked in; always there)
//        data-flow-trace="examples/traces/x.jsonl"            (recorded at site-build time; may be absent)
//        data-flow-lead="recorded"                            (which leads when both load; default authored)
//        data-flow-size="small"                                (beside other text: play, the step's name, and no more)
//        data-flow-label="…"></div>
// A recording that is missing or refused leaves the authored scene leading, with the reason shown; when
// both load, a switch shows the other. The current step's text is the caption, visible and announced politely; every
// step's text is an ordered list in a "Text description" disclosure, closed while motion is allowed and open under
// prefers-reduced-motion. A reader who opens or closes it keeps that choice.

const REPLAY_GUIDE = new URL('guide/19-replay-and-simulation/', SITE_ROOT).href;
const PAUSE_KEY = 'mycelium-flow-paused';
const remembered = () => { try { return localStorage.getItem(PAUSE_KEY) === '1'; } catch (e) { return false; } };
const remember = (paused) => { try { if (paused) localStorage.setItem(PAUSE_KEY, '1'); else localStorage.removeItem(PAUSE_KEY); } catch (e) { /* convenience only */ } };

/** The label a version-2 trace carries: authored scenes and recordings are told apart, never "replay". */
export function sceneLabel(header) {
  if (header.source === 'recorded') {
    const sha = header.build && typeof header.build.commit === 'string' && header.build.commit ? header.build.commit.slice(0, 7) : 'unknown';
    return `Recorded illustration of one run; not a replay. (commit ${sha})`;
  }
  return 'Illustration of the pattern.';
}

/** The DOM-free half of a version-2 player: the time, the step, and the frame at that time. */
export class SceneTimeline {
  constructor(model, R) { this.model = model; this.R = R; this.t = 0; }
  get duration() { return this.model.duration; }
  get step() { return this.R.stepAt(this.model, this.t); }
  seek(t) { this.t = Math.min(Math.max(t, 0), this.duration); }
  seekStep(n, { still = false } = {}) {
    const s = this.model.steps[n - 1];
    if (s) this.seek(still ? this.R.endOfStep(this.model, n) : s.t);
  }
  frame(opts) { return this.R.frameAt(this.model, this.t, opts); }
}

export class ScenePlayer {
  constructor(root, sources, R, { lead = 0, refused = null } = {}) {
    this.root = root; this.R = R; this.sources = sources; this.refused = refused;
    this.reduced = matchMedia('(prefers-reduced-motion: reduce)');
    this.playing = false; this.speed = 1; this.lastNow = null; this.stillTimer = null; this.shownStep = -1;
    this.build();
    this.use(lead);
    this.observe();
    requestAnimationFrame((now) => this.tick(now));
  }

  build() {
    const r = this.root;
    r.textContent = '';
    r.classList.add('flow-player--ready', 'flow-player--scene');
    this.small = r.dataset.flowSize === 'small';
    if (this.small) r.classList.add('flow-player--small');
    r.setAttribute('role', 'group');
    r.setAttribute('aria-roledescription', 'animated diagram');
    r.tabIndex = 0;
    this.provenance = el('p', { class: 'flow-player__provenance' });
    r.append(this.provenance);
    if (this.sources.length > 1) {
      const sw = el('div', { class: 'flow-player__sources', role: 'group', 'aria-label': 'Which run to show' });
      this.sourceButtons = this.sources.map((s, i) => {
        const b = el('button', { type: 'button', 'aria-pressed': 'false' }, s.kind === 'recorded' ? 'Recorded run' : 'Illustration');
        b.addEventListener('click', () => this.use(i));
        sw.append(b);
        return b;
      });
      r.append(sw);
    }
    this.stage = el('div', { class: 'flow-player__stage' });
    this.svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    this.svg.setAttribute('class', 'flow-player__svg');
    this.svg.setAttribute('role', 'img');
    this.stage.append(this.svg);
    r.append(this.stage);

    const bar = el('div', { class: 'flow-player__controls', role: 'group', 'aria-label': 'Playback controls' });
    this.btnBack = el('button', { type: 'button', 'aria-label': 'Previous step' }, '◀ Step');
    this.btnPlay = el('button', { type: 'button', 'aria-label': 'Play' }, '▶ Play');
    this.btnFwd = el('button', { type: 'button', 'aria-label': 'Next step' }, 'Step ▶');
    this.selSpeed = el('select', { 'aria-label': 'Playback speed' });
    for (const s of SPEEDS) {
      const o = el('option', { value: String(s) }, `${s}×`);
      if (s === 1) o.selected = true;
      this.selSpeed.append(o);
    }
    this.scrub = el('input', { type: 'range', min: '0', step: '10', value: '0', 'aria-label': 'Position in the scene', class: 'flow-player__scrub' });
    this.clock = el('span', { class: 'flow-player__clock', 'aria-hidden': 'true' });
    bar.append(this.btnBack, this.btnPlay, this.btnFwd, this.selSpeed, this.scrub, this.clock);
    this.rail = el('div', { class: 'flow-player__steps', role: 'group', 'aria-label': 'Jump to a step' });
    this.caption = el('p', { class: 'flow-player__caption', 'aria-live': 'polite' });
    this.alts = el('ol', { class: 'flow-player__alts', 'aria-label': 'What happens at each step' });
    this.text = el('details', { class: 'flow-player__text' });
    const summary = el('summary', {}, 'Text description');
    summary.addEventListener('click', () => { this.textChosen = true; });
    this.text.open = this.reduced.matches;
    this.text.append(summary, this.alts);
    r.append(bar, this.rail, this.caption, this.text);

    this.btnBack.addEventListener('click', () => this.stepBy(-1));
    this.btnFwd.addEventListener('click', () => this.stepBy(1));
    this.btnPlay.addEventListener('click', () => (this.playing ? this.pause(true) : this.play(true)));
    this.selSpeed.addEventListener('change', () => { this.speed = Number(this.selSpeed.value) || 1; });
    this.scrub.addEventListener('input', () => { this.pause(true); this.tl.seek(Number(this.scrub.value)); this.paint(); });
    r.addEventListener('keydown', (e) => this.onKey(e));
    this.resize = new ResizeObserver(() => this.paint());
    this.resize.observe(this.stage);
    this.reduced.addEventListener('change', () => {
      if (!this.textChosen) this.text.open = this.reduced.matches;
      this.pause(false); this.paint();
    });
  }

  /** Show source i (recorded or authored), from its first step. */
  use(i) {
    const src = this.sources[i];
    this.current = i;
    this.pause(false);
    this.tl = new SceneTimeline(src.model, this.R);
    const h = src.model.header;
    this.root.setAttribute('aria-label', h.title || this.root.dataset.flowLabel || 'Animated diagram');
    this.provenance.textContent = '';
    this.provenance.append(document.createTextNode(sceneLabel(h) + ' '));
    if (h.source === 'recorded') this.provenance.append(el('a', { href: REPLAY_GUIDE }, 'What a replay is'));
    if (this.refused && h.source !== 'recorded') this.provenance.append(el('span', { class: 'flow-player__note' }, ` No recording in this build: ${this.refused}`));
    (this.sourceButtons || []).forEach((b, k) => b.setAttribute('aria-pressed', String(k === i)));
    this.scrub.max = String(this.tl.duration);
    this.rail.textContent = ''; this.alts.textContent = '';
    for (const s of src.model.steps) {
      const b = el('button', { type: 'button', 'data-step': String(s.n), 'aria-label': `Step ${s.n}: ${s.label}` }, `${s.n} · ${s.label}`);
      b.addEventListener('click', () => this.jumpTo(s.n, { scroll: false }));
      this.rail.append(b);
      this.alts.append(el('li', { 'data-step': String(s.n) }, s.alt));
    }
    this.shownStep = -1;
    if (this.reduced.matches) this.tl.seekStep(1, { still: true });
    this.paint();
  }

  observe() {
    if (typeof IntersectionObserver === 'undefined') return;
    const io = new IntersectionObserver((entries) => {
      if (!entries.some((e) => e.isIntersecting)) return;
      io.disconnect();
      if (!this.reduced.matches && !remembered()) this.play(false);
    }, { threshold: 0.5 });
    io.observe(this.root);
  }

  onKey(e) {
    if (!ownKey(e) || e.target === this.selSpeed || e.target === this.scrub) return;
    const n = this.tl.model.steps.length;
    if (e.key === ' ' && e.target.tagName !== 'BUTTON') { e.preventDefault(); this.playing ? this.pause(true) : this.play(true); }
    else if (e.key === 'ArrowLeft') { e.preventDefault(); this.stepBy(-1); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); this.stepBy(1); }
    else if (e.key === 'Home') { e.preventDefault(); this.jumpTo(1, { scroll: false }); }
    else if (e.key === 'End') { e.preventDefault(); this.jumpTo(n, { scroll: false }); }
    else if (/^[1-9]$/.test(e.key) && Number(e.key) <= n) { e.preventDefault(); this.jumpTo(Number(e.key), { scroll: false }); }
    else if (e.key === '[' || e.key === ']') {
      e.preventDefault();
      const k = Math.min(Math.max(SPEEDS.indexOf(this.speed) + (e.key === ']' ? 1 : -1), 0), SPEEDS.length - 1);
      this.speed = SPEEDS[k]; this.selSpeed.value = String(this.speed);
    }
  }

  stepBy(d) {
    this.pause(true);
    const cur = this.tl.step || 1, s = this.tl.model.steps[cur - 1];
    // Back from inside a step returns to its start first; reduced motion moves between end-of-step stills.
    let target = cur + d;
    if (d < 0 && !this.reduced.matches && s && this.tl.t - s.t > 400) target = cur;
    target = Math.min(Math.max(target, 1), this.tl.model.steps.length);
    this.tl.seekStep(target, { still: this.reduced.matches });
    this.paint();
  }

  play(byUser) {
    if (byUser) remember(false);
    if (this.tl.t >= this.tl.duration) this.tl.seek(0);
    this.playing = true; this.lastNow = null;
    this.btnPlay.textContent = '❚❚ Pause'; this.btnPlay.setAttribute('aria-label', 'Pause');
    if (this.reduced.matches) this.stillStep();
  }

  pause(byUser) {
    if (byUser) remember(true);
    this.playing = false; clearTimeout(this.stillTimer);
    if (!this.btnPlay) return;
    const end = this.tl && this.tl.t >= this.tl.duration;
    this.btnPlay.textContent = end ? '↺ Again' : '▶ Play';
    this.btnPlay.setAttribute('aria-label', end ? 'Play again from the start' : 'Play');
  }

  // Reduced motion: no glides; play shows one still per step, held, then the next.
  stillStep() {
    const n = this.tl.step || 1, end = this.R.endOfStep(this.tl.model, n);
    if (this.tl.t < end) this.tl.seek(end);
    else if (n < this.tl.model.steps.length) this.tl.seekStep(n + 1, { still: true });
    else { this.tl.seek(this.tl.duration); this.paint(); this.pause(false); return; }
    this.paint();
    this.stillTimer = setTimeout(() => { if (this.playing) this.stillStep(); }, 2600 / this.speed);
  }

  /** Show step k, paused; scrolls the player into view unless `scroll` is false. */
  jumpTo(k, { scroll = true } = {}) {
    if (!this.tl.model.steps[k - 1]) return false;
    this.pause(true);
    this.tl.seekStep(k, { still: this.reduced.matches });
    this.paint();
    if (scroll) {
      this.root.scrollIntoView({ behavior: this.reduced.matches ? 'auto' : 'smooth', block: 'center' });
      this.root.focus({ preventScroll: true });
    }
    return true;
  }

  paint() {
    const w = this.stage.clientWidth || this.R.LAYOUTS.landscape.W;
    const layout = this.R.layoutFor(w);
    const { W, H } = this.R.LAYOUTS[layout];
    const list = this.tl.frame({ layout, scale: w / W, motion: !this.reduced.matches });
    this.svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
    this.svg.setAttribute('data-layout', layout);
    this.svg.innerHTML = this.R.toSVG(list, layout);
    markPainted(this.root);
    this.scrub.value = String(Math.round(this.tl.t));
    this.scrub.setAttribute('aria-valuetext', `${(this.tl.t / 1000).toFixed(1)} seconds of ${(this.tl.duration / 1000).toFixed(1)}`);
    this.clock.textContent = `${(this.tl.t / 1000).toFixed(1)} s`;
    const cap = list.find((i) => i.type === 'caption');
    const n = cap ? cap.step : 0;
    const said = cap && this.small ? this.tl.model.steps[n - 1]?.label : cap?.text;
    const text = n ? `Step ${n} of ${this.tl.model.steps.length}: ${said}${cap.rules.length && !this.small ? ` (${cap.rules.join(', ')})` : ''}` : 'Before the first step.';
    if (this.caption.textContent !== text) this.caption.textContent = text;
    this.svg.setAttribute('aria-label', `${sceneLabel(this.tl.model.header)} ${text}`);
    if (n !== this.shownStep) {
      this.shownStep = n;
      for (const b of this.rail.querySelectorAll('button')) b.setAttribute('aria-pressed', String(Number(b.dataset.step) === n));
      for (const li of this.alts.children) li.classList.toggle('flow-player__alt--current', Number(li.dataset.step) === n);
    }
  }

  tick(now) {
    if (!this.root.isConnected) return;
    if (this.playing && !this.reduced.matches) {
      if (this.lastNow !== null) this.tl.seek(this.tl.t + (now - this.lastNow) * this.speed);
      this.lastNow = now;
      try { this.paint(); } catch (e) {
        // The static figure comes back when a later frame cannot be drawn.
        this.root.classList.remove('flow-player--painted');
        showMissing(this.root, `The renderer failed at ${Math.round(this.tl.t)} ms: ${e.message}.`, 'Scene not drawn.');
        throw e;
      }
      if (this.tl.t >= this.tl.duration) this.pause(false);
    }
    requestAnimationFrame((n) => this.tick(n));
  }
}

async function fetchTrace(path) {
  const res = await fetch(new URL(path, SITE_ROOT));
  if (!res.ok) throw new Error(`${res.status}`);
  return parseTrace(await res.text());
}

/** A version-2 mount: the authored scene, and the recording when this build has one that passes. */
async function mountScene(root) {
  const R = await import(new URL(`viz/${root.dataset.flowRenderer || 'generic'}.js`, import.meta.url).href);
  const sources = [];
  let refused = null;
  for (const [kind, path] of [['recorded', root.dataset.flowTrace], ['authored', root.dataset.flowScene]]) {
    if (!path) continue;
    try {
      const trace = await fetchTrace(path);
      if (trace.header.version !== 2) throw new TraceError(`it is version ${trace.header.version}; a scene is version 2`);
      sources.push({ kind, model: R.prepare(trace) });
    } catch (e) {
      const why = e instanceof TraceError || e instanceof R.SceneError ? `${path} was refused: ${e.message}` : `this build has no ${path}`;
      if (kind === 'recorded') { refused = why; continue; }
      showMissing(root, `${why}.`, 'Scene not loaded.');
      return null;
    }
  }
  if (!sources.length) { showMissing(root, 'The mount point names no scene.', 'Scene not loaded.'); return null; }
  const want = root.dataset.flowLead === 'recorded' ? 'recorded' : 'authored';
  const lead = Math.max(0, sources.findIndex((s) => s.kind === want));
  root.flowPlayer = new ScenePlayer(root, sources, R, { lead, refused });
  return root.flowPlayer;
}

/** The first frame has drawn: the page's static figure may now step aside (`flow-player--ready` only says that the
 *  player started, and a renderer can still throw before anything is drawn). */
function markPainted(root) {
  if (!root.classList.contains('flow-player--painted')) root.classList.add('flow-player--painted');
}

function showMissing(root, why, title = 'Trace not built.') {
  const cmd = root.dataset.flowRecord || '';
  root.textContent = '';
  root.classList.add('flow-player--missing');
  const p = el('p', { role: 'status' });
  p.append(el('strong', {}, title + ' '), document.createTextNode(why + ' '));
  if (cmd && title !== 'Trace not loaded.') {
    p.append(document.createTextNode('Run the recorder, then rebuild the site: '));
    p.append(el('code', {}, cmd));
  }
  root.append(p);
}

/** Load a mount point's trace and renderer, and start a player in it. */
export async function mount(root) {
  if (root.flowPlayer || root.dataset.flowMounting) return root.flowPlayer;
  root.dataset.flowMounting = '1';
  if (location.protocol === 'file:') {
    showMissing(root, 'A page opened from disk cannot load it: serve the site (python3 -m http.server -d site) and open it over http.', 'Trace not loaded.');
    return null;
  }
  if (root.dataset.flowScene) return mountScene(root);
  const traceUrl = new URL(root.dataset.flowTrace, SITE_ROOT);
  const rendererUrl = new URL(`viz/${root.dataset.flowRenderer}.js`, import.meta.url);
  let text;
  try {
    const res = await fetch(traceUrl);
    if (!res.ok) throw new Error(`${res.status}`);
    text = await res.text();
  } catch (e) {
    showMissing(root, `This build has no ${root.dataset.flowTrace}.`);
    return null;
  }
  let trace;
  try {
    trace = parseTrace(text);
  } catch (e) {
    const why = e instanceof TraceError ? e.message : `it could not be parsed (${e.message})`;
    showMissing(root, `${root.dataset.flowTrace} was refused: ${why}.`, 'Trace refused.');
    return null;
  }
  const renderer = await import(rendererUrl.href);
  root.flowPlayer = new FlowPlayer(root, trace, renderer);
  return root.flowPlayer;
}

/** Ask the player that `link` targets (its href's #id) to show `step`. */
export function jumpTo(step, target) {
  const root = typeof target === 'string' ? document.getElementById(target) : target;
  return Boolean(root && root.flowPlayer && root.flowPlayer.jumpTo(step));
}

function mountAll() {
  for (const root of document.querySelectorAll('[data-flow-trace], [data-flow-scene]')) mount(root);
}

/**
 * The player id a step link points at: the fragment of its resolved href. With instant navigation the theme
 * rewrites an in-content `href="#id"` into an absolute URL, so the attribute is not read as written.
 */
export function stepLinkTarget(href, base) {
  try {
    const to = new URL(href, base), here = new URL(base);
    // A link to another page is left to navigate: only a link to this page names a player here.
    const page = (u) => u.origin + u.pathname.replace(/index\.html$/, '');
    if (page(to) !== page(here)) return '';
    return decodeURIComponent(to.hash.slice(1));
  } catch (e) { return ''; }
}

// One delegated handler for every "▶ show this step" link, so it survives instant navigation.
// (Guarded so the module also loads in node, for flow-player.test.mjs.)
if (typeof document !== 'undefined') document.addEventListener('click', (e) => {
  const a = e.target.closest && e.target.closest('a[data-flow-step]');
  if (!a) return;
  const id = stepLinkTarget(a.href || a.getAttribute('href') || '', location.href);
  if (jumpTo(Number(a.dataset.flowStep), id)) e.preventDefault();
});

// Before printing, the text of every step opens; afterwards it is as the reader had it.
if (typeof window !== 'undefined') {
  let closed = [];
  window.addEventListener('beforeprint', () => { closed = [...document.querySelectorAll('.flow-player__text:not([open])')]; for (const d of closed) d.open = true; });
  window.addEventListener('afterprint', () => { for (const d of closed) d.open = false; closed = []; });
}

// Material's instant navigation swaps the page without reloading scripts; document$ fires per page.
if (typeof document === 'undefined') {
  // node: nothing to mount
} else if (window.document$ && typeof window.document$.subscribe === 'function') {
  window.document$.subscribe(mountAll);
} else if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', mountAll);
} else {
  mountAll();
}
