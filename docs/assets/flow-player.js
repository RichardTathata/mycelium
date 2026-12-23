// The flow player: plays a recorded run of an example back through that example's own canvas renderer.
// A plain ES module, no framework.
//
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
export const TRACE_VERSIONS = [1];

/** A trace this player cannot read: the message is shown to the reader as it is. */
export class TraceError extends Error {}

/** Parse a JSON-lines trace into { header, frames }; throws TraceError on anything it cannot read. */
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
    if (e.target === this.selSpeed || e.target === this.scrub) return; // native keys there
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
    requestAnimationFrame((n) => this.tick(n));
  }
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
  for (const root of document.querySelectorAll('[data-flow-trace]')) mount(root);
}

/**
 * The player id a step link points at: the fragment of its resolved href. With instant navigation the theme
 * rewrites an in-content `href="#id"` into an absolute URL, so the attribute is not read as written.
 */
export function stepLinkTarget(href, base) {
  try {
    const to = new URL(href, base), here = new URL(base);
    // A link to another page is left to navigate: only a link to this page names a player here.
    if (to.origin !== here.origin || to.pathname !== here.pathname) return '';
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
