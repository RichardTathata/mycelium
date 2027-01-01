// Browser checks on the built documentation site, in headless Chrome over the DevTools protocol (Node 22+, no
// packages). It serves the site directory itself, on a port the OS assigns, and holds that socket open.
//
//   node scripts/check-docs-site.mjs <site-dir> [--self-test] [--shots DIR]
//
// It asserts:
//   - every page at 360 px: no sideways scrolling, and no visible text under 11 px (SVG text scaled by its transform);
//   - the pages in LOOKED_AT at 360, 768 and 1280 px, light and dark: the same, and on a page with a player that it has
//     drawn, no glyph has a radius under 16 px, no printed output is cut off, and every button of the player is at least 40 by 40. --shots keeps a
//     picture of each for a person to look at;
//   - first-stem-fleet, motion allowed: exactly one diagram visible (the player has drawn; the Mermaid figure is
//     clipped to 1 px), and the "Text description" disclosure is closed;
//   - first-stem-fleet, reduced motion: the Mermaid figure is visible and the disclosure is open;
//   - no page sends a request to another host;
//   - printed, first-stem-fleet shows its static figure, and the text of every step is open;
//   - microgrid (the canvas player), motion allowed: it paints, and its Mermaid figure is clipped. Its trace is
//     recorded in CI; where the build has none, this check says so and is left out.
// --self-test also serves the site with a fault planted in each renderer (generic.js's toSVG, microgrid.js's render
// throws), and asserts each page's Mermaid figure is visible: a player that fails before its first frame must not
// hide the fallback.
// Chrome: $CHROME, else google-chrome / chromium on PATH, else the macOS application.
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, existsSync, writeFileSync } from 'node:fs';
import { join, extname, resolve } from 'node:path';
import { tmpdir } from 'node:os';

const [siteArg, ...flags] = process.argv.slice(2);
if (!siteArg) { console.error('usage: check-docs-site.mjs <site-dir> [--self-test]'); process.exit(2); }
const SITE = resolve(siteArg);
const SELF_TEST = flags.includes('--self-test');
const SHOTS = flags.includes('--shots') ? resolve(flags[flags.indexOf('--shots') + 1]) : null;
const ALL = readdirSync(SITE, { recursive: true }).map(String).filter((f) => /(^|\/)index\.html$/.test(f)).map((f) => f.slice(0, -'index.html'.length)).sort();
const LOOKED_AT = ['', 'start-here/', 'journey/', 'examples/redistribution-cn/', 'examples/first-stem-fleet/', 'examples/microgrid/',
  'examples/reading-the-diagrams/', 'develop/', 'operate/', 'secure/', 'audit/', 'guide/01-gossip-kv/', 'reference/configuration/', 'repo/examples/'];
const WIDTHS = [360, 768, 1280];
const PLAYER_PAGE = 'examples/first-stem-fleet/';   // the scene player (an SVG stage)
const CANVAS_PAGE = 'examples/microgrid/';         // the recorded-trace player (a canvas)
const WIDTH = 360;
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.css': 'text/css',
  '.svg': 'image/svg+xml', '.json': 'application/json', '.jsonl': 'application/json', '.png': 'image/png',
  '.woff2': 'font/woff2' };

function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  for (const name of ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser']) {
    const r = spawnSync('which', [name], { encoding: 'utf8' });
    if (r.status === 0 && r.stdout.trim()) return r.stdout.trim();
  }
  const mac = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  if (existsSync(mac)) return mac;
  throw new Error('no Chrome found: set CHROME');
}

function serve(root) {
  const server = createServer((req, res) => {
    let p = join(root, decodeURIComponent(new URL(req.url, 'http://x').pathname));
    if (!p.startsWith(root)) { res.writeHead(403).end(); return; }
    try { if (statSync(p).isDirectory()) p = join(p, 'index.html'); res.writeHead(200, { 'content-type': TYPES[extname(p)] || 'application/octet-stream' }); res.end(readFileSync(p)); }
    catch { res.writeHead(404).end(); }
  });
  return new Promise((ok) => server.listen(0, '127.0.0.1', () => ok(server)));
}

const wait = (ms) => new Promise((r) => setTimeout(r, ms));

async function browser() {
  const prof = mkdtempSync(join(tmpdir(), 'docs-site-chrome-'));
  const proc = spawn(findChrome(), ['--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check',
    '--remote-debugging-port=0', `--user-data-dir=${prof}`, '--hide-scrollbars', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
  const wsUrl = await new Promise((ok, fail) => {
    let buf = '';
    proc.stderr.on('data', (d) => { buf += d; const m = buf.match(/DevTools listening on (ws:\/\/\S+)/); if (m) ok(m[1]); });
    proc.on('exit', (c) => fail(new Error(`chrome exited ${c}: ${buf.slice(-400)}`)));
  });
  const port = new URL(wsUrl).port;
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
  await new Promise((r) => ws.addEventListener('open', r));
  let id = 0; const pending = new Map(); const handlers = [];
  ws.addEventListener('message', (m) => {
    const d = JSON.parse(m.data);
    if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } else if (d.method) handlers.forEach((h) => h(d));
  });
  const send = (method, params = {}) => new Promise((r) => { const i = ++id; pending.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
  const evaluate = async (expr) => {
    const r = await send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description || 'evaluate failed');
    return r.result?.result?.value;
  };
  const close = () => { ws.close(); proc.kill(); try { rmSync(prof, { recursive: true, force: true }); } catch {} };
  return { send, evaluate, close, on: (h) => handlers.push(h) };
}

const TEXT_FLOOR = `(() => { let min = 1e9, at = null;
  for (const el of document.querySelectorAll('body *')) {
    if (el.closest('[hidden], .md-visually-hidden, .md-search, .md-tooltip, .md-tooltip2, details:not([open]) > :not(summary)')) continue;
    if (![...el.childNodes].some((c) => c.nodeType === 3 && c.textContent.trim())) continue;
    const r = el.getBoundingClientRect(); const cs = getComputedStyle(el);
    if (r.width <= 1 || r.height <= 1 || cs.visibility === 'hidden' || cs.display === 'none' || +cs.opacity === 0) continue;
    let px = parseFloat(cs.fontSize);
    if (el.closest('svg') && el.getScreenCTM) { const m = el.getScreenCTM(); if (m) px *= Math.hypot(m.a, m.b); }
    if (px < min) { min = px; at = el.tagName + ' "' + el.textContent.trim().slice(0, 30) + '"'; }
  }
  const over = document.documentElement.scrollWidth > innerWidth;
  const wide = over ? [...document.querySelectorAll('body *')].filter((e) => e.getBoundingClientRect().right > innerWidth + 1).slice(-1)[0] : null;
  return { min: Math.round(min * 100) / 100, at, overflow: over, widest: wide ? wide.tagName + '.' + wide.className + ' "' + wide.textContent.trim().slice(0, 40) + '"' : null }; })()`;

const DIAGRAMS = `(async () => {
  const deadline = Date.now() + 8000;
  while (Date.now() < deadline && !document.querySelector('.flow-player--painted, .flow-player--missing')) await new Promise((r) => setTimeout(r, 100));
  await new Promise((r) => setTimeout(r, 600));
  const m = document.querySelector('.mermaid'); const mr = m.getBoundingClientRect();
  const svg = document.querySelector('.flow-player__svg'); const d = document.querySelector('details.flow-player__text');
  const canvas = document.querySelector('canvas.flow-player__canvas');
  return { painted: !!document.querySelector('.flow-player--painted'), stageDrawn: !!(svg && svg.childElementCount),
    stageWidth: svg ? Math.round(svg.getBoundingClientRect().width) : 0,
    canvasWidth: canvas ? Math.round(canvas.getBoundingClientRect().width) : 0, mermaid: [Math.round(mr.width), Math.round(mr.height)],
    details: d ? d.open : null, caption: (document.querySelector('.flow-player__caption') || {}).textContent || null };
})()`;

const PLAYER = `(() => { const svg = document.querySelector('.flow-player__svg');
  const k = svg ? svg.getScreenCTM().a : 1;
  const radii = [...document.querySelectorAll('.flow-player__svg .flow-glyph circle[r]')].filter((c) => +c.getAttribute('r') > 12).map((c) => +c.getAttribute('r') * k);
  const small = [...document.querySelectorAll('.flow-player--scene button')].filter((x) => x.offsetParent).map((x) => [x, x.getBoundingClientRect()]).filter(([, r]) => r.width < 39.9 || r.height < 39.9).map(([x]) => x.textContent);
  return { players: document.querySelectorAll('[data-flow-scene]').length, painted: document.querySelectorAll('.flow-player--painted').length,
    cut: [...document.querySelectorAll('.md-content:has(.flow-player) .language-text pre > code')].filter((c) => c.scrollWidth > c.clientWidth + 1).length,
    radius: radii.length ? Math.round(Math.min(...radii) * 10) / 10 : null, small }; })()`;

async function open(b, origin, page, motion, { width = WIDTH, scheme = 'light', quick = false } = {}) {
  await b.send('Page.navigate', { url: 'about:blank' }); await wait(quick ? 30 : 200);
  // The theme remembers the scheme of the last visit: forget it, once that page is gone.
  await b.send('Storage.clearDataForOrigin', { origin, storageTypes: 'all' });
  await b.send('Emulation.setDeviceMetricsOverride', { width, height: 800, deviceScaleFactor: 1, mobile: width < 700 });
  await b.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }, { name: 'prefers-reduced-motion', value: motion }] });
  await b.send('Page.navigate', { url: `${origin}/${page}` });
  for (let i = 0; i < 80; i++) { await wait(100); if (await b.evaluate('document.readyState') === 'complete') break; }
  await b.evaluate('document.fonts.ready.then(() => true)');
  await wait(quick ? 60 : 400);
}

const failures = [], elsewhere = new Set();
const check = (ok, what, got) => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}${got === undefined ? '' : `: ${JSON.stringify(got)}`}`); if (!ok) failures.push(what); };

const server = await serve(SITE);
const origin = `http://127.0.0.1:${server.address().port}`;
const b = await browser();
try {
  await b.send('Page.enable'); await b.send('Runtime.enable'); await b.send('Network.enable');
  b.on((e) => {
    const url = e.method === 'Network.requestWillBeSent' ? e.params.request.url : '';
    if (/^(https?|wss?):/.test(url) && new URL(url).origin !== origin) elsewhere.add(new URL(url).host);
  });
  let bad = 0;
  for (const page of ALL) {
    await open(b, origin, page, 'reduce', { quick: true });
    const t = await b.evaluate(TEXT_FLOOR);
    if (t.overflow) { bad++; check(false, `${page || 'home'} at ${WIDTH} px: no sideways scrolling`, t.widest); }
    if (t.min < 11) { bad++; check(false, `${page || 'home'} at ${WIDTH} px: no visible text under 11 px`, t); }
  }
  check(!bad, `${ALL.length} pages at ${WIDTH} px: no sideways scrolling, no visible text under 11 px`);
  if (SHOTS) mkdirSync(SHOTS, { recursive: true });
  for (const page of LOOKED_AT) {
    if (!ALL.includes(page)) { check(false, `${page} is on the site`); continue; }
    const wrong = [];
    for (const width of WIDTHS) for (const scheme of ['light', 'dark']) {
      await open(b, origin, page, 'no-preference', { width, scheme });
      const t = await b.evaluate(TEXT_FLOOR), p = await b.evaluate(PLAYER), at = `${width} ${scheme}`;
      if ((await b.evaluate('document.body.dataset.mdColorScheme')) !== (scheme === 'dark' ? 'slate' : 'default')) wrong.push(`${at}: the page is in the other scheme`);
      if (t.overflow) wrong.push(`${at}: sideways scrolling, ${t.widest}`);
      if (t.min < 11) wrong.push(`${at}: ${t.min} px text in ${t.at}`);
      if (p.painted < p.players) wrong.push(`${at}: ${p.painted} of ${p.players} players have drawn`);
      if (p.radius !== null && p.radius < 16) wrong.push(`${at}: a glyph of radius ${p.radius}`);
      if (p.cut) wrong.push(`${at}: ${p.cut} block(s) of output cut off at the right`);
      if (p.small.length) wrong.push(`${at}: buttons under 40 px: ${p.small}`);
      if (SHOTS) {
        const shot = await b.send('Page.captureScreenshot', { format: 'jpeg', quality: 70, captureBeyondViewport: true,
          clip: { x: 0, y: 0, width, height: Math.min(2400, await b.evaluate('document.documentElement.scrollHeight')), scale: 1 } });
        writeFileSync(join(SHOTS, `${page.replace(/\/$/, '').replace(/\//g, '_') || 'home'}-${width}-${scheme}.jpg`), Buffer.from(shot.result.data, 'base64'));
      }
    }
    check(!wrong.length, `${page || 'home'} at ${WIDTHS.join(', ')} px, light and dark`, wrong.length ? wrong : undefined);
  }
  check(!elsewhere.size, 'no page asks another host for anything', elsewhere.size ? [...elsewhere] : undefined);
  await open(b, origin, PLAYER_PAGE, 'no-preference');
  let d = await b.evaluate(DIAGRAMS);
  check(d.stageDrawn && d.stageWidth > 100 && d.mermaid[0] <= 1, 'motion allowed: exactly one diagram visible (the player)', d);
  check(d.details === false, 'motion allowed: the text description is closed', d.details);
  check(!!d.caption, 'motion allowed: the current step caption is shown', d.caption);
  await open(b, origin, PLAYER_PAGE, 'reduce');
  d = await b.evaluate(DIAGRAMS);
  check(d.mermaid[0] > 100, 'reduced motion: the Mermaid figure is visible', d.mermaid);
  check(d.details === true, 'reduced motion: the text description is open', d.details);
  await open(b, origin, PLAYER_PAGE, 'no-preference');
  await b.evaluate(DIAGRAMS);
  await b.send('Emulation.setEmulatedMedia', { media: 'print' });
  await b.evaluate("window.dispatchEvent(new Event('beforeprint'))");
  const paper = await b.evaluate(`(() => { const m = document.querySelector('.mermaid').getBoundingClientRect(), v = document.querySelector('.flow-player__stage').getBoundingClientRect();
    return { figure: Math.round(m.width), player: Math.round(v.width), text: document.querySelector('.flow-player__text').open }; })()`);
  check(paper.figure > 100 && paper.player === 0 && paper.text, 'printed: the static figure, the text, and no player', paper);
  await b.evaluate("window.dispatchEvent(new Event('afterprint'))");
  await b.send('Emulation.setEmulatedMedia', { media: '' });
  await open(b, origin, CANVAS_PAGE, 'no-preference');
  d = await b.evaluate(DIAGRAMS);
  const recorded = existsSync(join(SITE, 'examples/traces/microgrid.jsonl'));
  if (!recorded) console.log('left out: this build has no recorded trace for microgrid');
  if (recorded) check(d.painted && d.canvasWidth > 100 && d.mermaid[0] <= 1, 'microgrid, motion allowed: the canvas player paints and is the one diagram', d);

  if (SELF_TEST) {
    // The planted faults: each renderer's draw throws (generic.js's toSVG, microgrid.js's render), as a renderer bug
    // would, after the player has started.
    await b.send('Fetch.enable', { patterns: [{ urlPattern: '*viz/generic.js*', requestStage: 'Response' },
      { urlPattern: '*viz/microgrid.js*', requestStage: 'Response' }] });
    b.on(async (e) => {
      if (e.method !== 'Fetch.requestPaused') return;
      const body = await b.send('Fetch.getResponseBody', { requestId: e.params.requestId });
      const src = body.result.base64Encoded ? Buffer.from(body.result.body, 'base64').toString() : body.result.body;
      const planted = src
        .replace('export function toSVG(', "export function toSVG() { throw new Error('planted renderer fault'); }\nfunction toSVGUnused(")
        .replace('export function render(', "export function render() { throw new Error('planted renderer fault'); }\nfunction renderUnused(");
      if (planted === src) throw new Error(`no renderer entry point to plant a fault in: ${e.params.request.url}`);
      await b.send('Fetch.fulfillRequest', { requestId: e.params.requestId, responseCode: 200,
        responseHeaders: [{ name: 'content-type', value: 'text/javascript' }], body: Buffer.from(planted).toString('base64') });
    });
    await open(b, origin, PLAYER_PAGE, 'no-preference');
    d = await b.evaluate(DIAGRAMS);
    check(!d.stageDrawn, 'self-test: the planted fault stops the player drawing', d);
    check(d.mermaid[0] > 100, 'self-test: with the player failed, the Mermaid figure is visible', d.mermaid);
    await open(b, origin, CANVAS_PAGE, 'no-preference');
    d = await b.evaluate(DIAGRAMS);
    check(!d.painted, 'self-test: the planted fault stops the microgrid player painting', d);
    check(d.mermaid[0] > 100, 'self-test: with the microgrid player failed, its Mermaid figure is visible', d.mermaid);
    await b.send('Fetch.disable');
  }
} finally {
  b.close(); server.close();
}
if (failures.length) { console.log(`check-docs-site: ${failures.length} failure(s)`); process.exit(1); }
console.log('check-docs-site: all passed');
