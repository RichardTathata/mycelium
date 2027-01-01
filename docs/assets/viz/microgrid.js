// The community-microgrid canvas renderer, shared by two pages:
//   - the live dashboard, mycelium-blackboard/examples/microgrid_viz.html, which polls /state
//     (the example serves this file at /microgrid.js with include_str!);
//   - the docs site's flow player, docs/assets/flow-player.js, which plays a recorded trace back
//     (cargo run -p mycelium-blackboard --example microgrid_viz -- --record <path> --ticks <n>).
//
// A plain ES module, no framework. The contract the player relies on:
//   createScene(width, o)    derived state: transients (falling packets, claim pulls), each stamped with the
//                            time it started, and stable dot slots; o.random is the jitter source
//   prepare(scene, frames)   optional: give every fact id its slot up front, so a seek never moves a dot
//   ingest(scene, state, o)  feed the next /state snapshot at time o.at (ms); o.animate = false skips transients
//   render(ctx, state, o)    draw one frame at time o.now (ms); o = { scene, palette, now, motion }.
//                            It does not change the scene (beyond giving a new id its slot), so the same
//                            scene, snapshot and time always draw the same frame: the player rebuilds the
//                            scene by running ingest again from the start, and a seek equals playing forward.
//   describe(state)          one sentence for a screen reader
//   paletteFrom(element)     colours from CSS variables (--mg-*), for light and dark themes

export const WIDTH = 1300;
export const HEIGHT = 720;

// The live dashboard's colours. `inverter` is left unset there, as it always was: the inverter box
// takes whatever stroke and fill the canvas last held.
export const LIVE_PALETTE = {
  bus: '#30363d',
  muted: '#8b949e',
  nodeFill: '#1c2128',
  reader: '#58a6ff',
  battery: '#3fb950',
  charger: '#d2a8ff',
  inverter: undefined,
};

const CSS_VARS = {
  bus: '--mg-bus', muted: '--mg-muted', nodeFill: '--mg-node', reader: '--mg-reader',
  battery: '--mg-battery', charger: '--mg-charger', inverter: '--mg-inverter',
};

/** Read the palette from CSS variables on `el` (falling back to the live colours). */
export function paletteFrom(el) {
  const cs = getComputedStyle(el);
  const p = { ...LIVE_PALETTE };
  for (const [key, name] of Object.entries(CSS_VARS)) {
    const v = cs.getPropertyValue(name).trim();
    if (v) p[key] = v;
  }
  return p;
}

function layout(W, H, pal) {
  return {
    INVERTER: { x: W / 2, y: 70, color: pal.inverter },
    FEEDER_Y: 250,
    FEEDER_X0: 150,
    FEEDER_X1: W - 150,
    BATTERY: { x: W * 0.30, y: 560, color: pal.battery, name: 'community-battery' },
    CHARGER: { x: W * 0.70, y: 560, color: pal.charger, name: 'ev-charger' },
    FORECASTER: { x: 150, y: 400, color: pal.reader, name: 'forecaster' },
    TARIFF: { x: W - 150, y: 400, color: pal.reader, name: 'tariff' },
  };
}

const DROP_MS = 700;   // a falling packet's flight
const PULL_MS = 600;   // a claimed packet's slide to its executor

export function createScene(width = WIDTH, { random = Math.random } = {}) {
  return {
    width,
    random,
    drops: [],          // {x, start}: an energy packet falling from the inverter
    pulls: [],          // {fromX, to, start, kwh}: a claimed packet sliding to its executor
    seenRecent: new Set(),
    lastPosted: 0,
    slots: new Map(),   // fact id → stable horizontal slot, so dots don't jump around
    nextSlot: 0,
  };
}

function slotFor(scene, id) {
  if (!scene.slots.has(id)) scene.slots.set(id, scene.nextSlot++);
  return scene.slots.get(id);
}

// Horizontal position on the feeder for a pool slot.
function feederXFor(scene, id) {
  const FEEDER_X0 = 150, FEEDER_X1 = scene.width - 150;
  const slot = slotFor(scene, id);
  const span = FEEDER_X1 - FEEDER_X0 - 40;
  return FEEDER_X0 + 30 + (slot % 18) * (span / 18);
}

/** Assign every fact id in a recorded trace its slot, in order of first appearance. */
export function prepare(scene, frames) {
  for (const f of frames) {
    for (const r of f.recent || []) slotFor(scene, r.id);
    for (const p of f.pool || []) slotFor(scene, p.id);
    for (const h of f.holding || []) slotFor(scene, h.id);
  }
}

/** Feed the next snapshot: new posts drop packets, new claims pull them to their executor. */
export function ingest(scene, data, { animate = true, at = performance.now() } = {}) {
  const invX = scene.width / 2;
  const newPosts = data.posted_total - scene.lastPosted;
  if (animate && scene.lastPosted !== 0) {
    for (let i = 0; i < Math.min(newPosts, 6); i++) {
      scene.drops.push({ x: invX + (scene.random() - 0.5) * 60, start: at });
    }
  }
  scene.lastPosted = data.posted_total;

  // A claim pulls its packet when the fact is first seen claimed: in `holding` (a recorded run, which acks
  // later) or, failing that, in `recent` (the live dashboard, which claims and acks at once). So the pull
  // shows at the claim, never at the ack.
  for (const r of [...(data.holding || []), ...(data.recent || [])]) {
    const key = r.id + ':' + r.by;
    if (!scene.seenRecent.has(key)) {
      scene.seenRecent.add(key);
      if (animate) {
        const to = r.by === 'community-battery' ? 'battery' : 'charger';
        scene.pulls.push({ fromX: feederXFor(scene, r.id), to, start: at, kwh: r.kwh });
      }
    }
  }
  if (scene.seenRecent.size > 200) scene.seenRecent = new Set([...scene.seenRecent].slice(-100));
  // Transients that have finished by `at` are dropped here, never while drawing.
  scene.drops = scene.drops.filter((d) => at - d.start < DROP_MS);
  scene.pulls = scene.pulls.filter((p) => at - p.start < PULL_MS);
}

// kWh → dot radius + colour (small/cool → large/warm)
function kwhRadius(k) { return 5 + Math.min(k, 5) * 3.2; }
function kwhColor(k) {
  const t = Math.min(k / 5, 1);
  const r = Math.round(255), g = Math.round(200 - t * 70), b = Math.round(120 - t * 80);
  return `rgb(${r},${g},${b})`;
}

/** Draw one frame of `state`. Without a scene it draws a still with fresh slots. */
export function render(ctx, state, opts = {}) {
  const scene = opts.scene || createScene(ctx.canvas.width);
  const pal = opts.palette || LIVE_PALETTE;
  const motion = opts.motion !== false;
  const now = opts.now ?? performance.now();
  const W = ctx.canvas.width, H = ctx.canvas.height;
  const L = layout(W, H, pal);
  const { INVERTER, FEEDER_Y, FEEDER_X0, FEEDER_X1, BATTERY, CHARGER, FORECASTER, TARIFF } = L;


  function roundRect(x, y, w, h, r) {
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  function node(n, title, sub, glow) {
    const w = 210, h = 74, x = n.x - w / 2, y = n.y - h / 2;
    ctx.save();
    if (glow > 0) {
      ctx.shadowColor = n.color;
      ctx.shadowBlur = 4 + glow * 26;
    }
    ctx.fillStyle = pal.nodeFill;
    roundRect(x, y, w, h, 12); ctx.fill();
    ctx.restore();
    ctx.strokeStyle = n.color; ctx.lineWidth = 1.5;
    roundRect(x, y, w, h, 12); ctx.stroke();
    ctx.fillStyle = n.color;
    ctx.font = '600 15px -apple-system, sans-serif';
    ctx.textAlign = 'center';
    ctx.fillText(title, n.x, n.y - 6);
    ctx.fillStyle = pal.muted;
    ctx.font = '12px "SF Mono", monospace';
    ctx.fillText(sub, n.x, n.y + 16);
  }

  function dashedLine(x1, y1, x2, y2, color) {
    ctx.save();
    ctx.strokeStyle = color; ctx.globalAlpha = 0.4; ctx.lineWidth = 1.4;
    ctx.setLineDash([6, 6]);
    ctx.beginPath(); ctx.moveTo(x1, y1); ctx.lineTo(x2, y2); ctx.stroke();
    ctx.restore();
  }

  ctx.clearRect(0, 0, W, H);

  // Feeder bus.
  ctx.strokeStyle = pal.bus; ctx.lineWidth = 6;
  ctx.beginPath(); ctx.moveTo(FEEDER_X0, FEEDER_Y); ctx.lineTo(FEEDER_X1, FEEDER_Y); ctx.stroke();
  ctx.fillStyle = pal.muted; ctx.font = '11px "SF Mono", monospace'; ctx.textAlign = 'left';
  ctx.fillText('feeder 4  ·  shared blackboard pool', FEEDER_X0, FEEDER_Y - 16);

  // Inverter → feeder trunk.
  ctx.strokeStyle = pal.bus; ctx.lineWidth = 3;
  ctx.beginPath(); ctx.moveTo(INVERTER.x, INVERTER.y + 30); ctx.lineTo(INVERTER.x, FEEDER_Y); ctx.stroke();

  // Dashed observer lines (non-destructive reads).
  dashedLine(FORECASTER.x, FORECASTER.y - 30, FORECASTER.x, FEEDER_Y, FORECASTER.color);
  dashedLine(TARIFF.x, TARIFF.y - 30, TARIFF.x, FEEDER_Y, TARIFF.color);
  // Storage trunk lines.
  ctx.strokeStyle = pal.bus; ctx.lineWidth = 2;
  ctx.beginPath(); ctx.moveTo(BATTERY.x, FEEDER_Y); ctx.lineTo(BATTERY.x, BATTERY.y - 40); ctx.stroke();
  ctx.beginPath(); ctx.moveTo(CHARGER.x, FEEDER_Y); ctx.lineTo(CHARGER.x, CHARGER.y - 40); ctx.stroke();

  // Falling energy packets from the inverter (progress t from 0 to 1 over DROP_MS).
  let dropsInFlight = 0;
  for (const d of motion ? scene.drops : []) {
    const t = (now - d.start) / DROP_MS;
    if (t < 0 || t >= 1) continue;
    dropsInFlight++;
    const y = INVERTER.y + 30 + (FEEDER_Y - INVERTER.y - 30) * t;
    ctx.fillStyle = `rgba(255,166,87,${0.85 * (1 - t) + 0.15})`;
    ctx.beginPath(); ctx.arc(d.x, y, 4, 0, Math.PI * 2); ctx.fill();
  }

  // Pool dots on the feeder (glowing, sized by kWh).
  for (const f of state.pool) {
    const x = feederXFor(scene, f.id);
    const r = kwhRadius(f.kwh);
    const col = kwhColor(f.kwh);
    const pulse = motion ? 0.6 + 0.4 * Math.sin(now / 400 + (f.id % 10)) : 0.8;
    ctx.save();
    ctx.shadowColor = col; ctx.shadowBlur = 8 + pulse * 8;
    ctx.fillStyle = col;
    ctx.beginPath(); ctx.arc(x, FEEDER_Y, r, 0, Math.PI * 2); ctx.fill();
    ctx.restore();
  }

  // Claim pulls: packet sliding from feeder to storage node.
  let batteryGlow = 0, chargerGlow = 0;
  for (const p of motion ? scene.pulls : []) {
    const t = (now - p.start) / PULL_MS;
    if (t < 0 || t >= 1) continue;
    const to = p.to === 'battery' ? BATTERY : CHARGER;
    const x = p.fromX + (to.x - p.fromX) * t;
    const y = FEEDER_Y + (to.y - 40 - FEEDER_Y) * t;
    ctx.save();
    ctx.shadowColor = to.color; ctx.shadowBlur = 12;
    ctx.fillStyle = to.color;
    ctx.beginPath(); ctx.arc(x, y, kwhRadius(p.kwh) * (1 - t * 0.4), 0, Math.PI * 2); ctx.fill();
    ctx.restore();
    const g = 1 - t;
    if (p.to === 'battery') batteryGlow = Math.max(batteryGlow, g);
    else chargerGlow = Math.max(chargerGlow, g);
  }

  // Claimed, not yet acked (a recorded run fills `holding`; the live dashboard acks at once).
  for (const h of state.holding || []) {
    const to = h.by === 'community-battery' ? BATTERY : CHARGER;
    const y = to.y - 74;
    ctx.save();
    ctx.shadowColor = to.color; ctx.shadowBlur = 10;
    ctx.fillStyle = to.color;
    ctx.beginPath(); ctx.arc(to.x, y, kwhRadius(h.kwh) * 0.8, 0, Math.PI * 2); ctx.fill();
    ctx.restore();
    ctx.fillStyle = pal.muted; ctx.font = '12px "SF Mono", monospace'; ctx.textAlign = 'left';
    ctx.fillText(`claimed #${h.id} · charging`, to.x + 22, y + 4);
    if (h.by === 'community-battery') batteryGlow = Math.max(batteryGlow, 0.3);
    else chargerGlow = Math.max(chargerGlow, 0.3);
  }

  // Nodes.
  node(INVERTER, '☀ inverter', 'posts surplus', dropsInFlight ? 0.5 : 0);
  node(FORECASTER, 'forecaster', `rd · sees ${state.forecaster_sees}`, 0.12);
  node(TARIFF, 'tariff', `rd · sees ${state.tariff_sees}`, 0.12);
  node(BATTERY, '🔋 community-battery', `claimed ${state.battery_claimed}`, batteryGlow);
  node(CHARGER, '⚡ ev-charger', `claimed ${state.charger_claimed}`, chargerGlow);

  // Availability caption under the feeder.
  ctx.fillStyle = pal.muted; ctx.font = '12px "SF Mono", monospace'; ctx.textAlign = 'center';
  ctx.fillText(`${state.available} surplus fact${state.available === 1 ? '' : 's'} available  ·  gen ${state.generation}`,
    W / 2, FEEDER_Y + 34);
}

/** One sentence for a screen reader. */
export function describe(state) {
  const held = (state.holding || []).map((h) => `${h.by} holds fact ${h.id}`).join(', ');
  return `${state.posted_total} surplus facts posted, ${state.available} available; ` +
    `forecaster sees ${state.forecaster_sees}, tariff sees ${state.tariff_sees}; ` +
    `community-battery consumed ${state.battery_claimed}, ev-charger ${state.charger_claimed}` +
    (held ? `; ${held}` : '') +
    (state.exactly_once_ok ? '; every fact consumed at most once.' : '; a fact was consumed twice.');
}
