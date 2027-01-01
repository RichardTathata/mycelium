#!/usr/bin/env node
// The static figure of every page whose animated diagram is a scene is made from that scene.
//
//   node scripts/scene-to-mermaid.mjs --check            each page's figure is what its scene gives (make check, CI)
//   node scripts/scene-to-mermaid.mjs --write [page …]   write the figures
//   node scripts/scene-to-mermaid.mjs scene.jsonl        print one scene's figure
//
// A page names its scene at the player's mount point (data-flow-scene="examples/scenes/x.scene.jsonl", a path under
// docs/); the first ```mermaid fence after it is the figure. A page with no scene keeps a figure written by hand.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseTrace } from '../docs/assets/flow-player.js';
import { prepare } from '../docs/assets/viz/generic.js';
import { toMermaid } from '../docs/assets/viz/mermaid.js';

const ROOT = resolve(fileURLToPath(new URL('.', import.meta.url)), '..');
export const figure = (scenePath) => toMermaid(prepare(parseTrace(readFileSync(scenePath, 'utf8'))));

const MOUNT = /data-flow-scene="([^"]+)"/g;
const FENCE = /^```mermaid\n([\s\S]*?)\n```$/m;

/** The page's text with each scene's figure in place, or an Error that says what is missing. */
export function withFigures(text, docs) {
  let out = '', at = 0;
  for (const m of text.matchAll(MOUNT)) {
    const rest = text.slice(m.index), fence = rest.match(FENCE);
    const next = rest.slice(1).search(/data-flow-scene="/);
    if (!fence || (next >= 0 && fence.index > next)) throw new Error(`no \`\`\`mermaid fence follows the scene ${m[1]}`);
    const start = m.index + fence.index;
    out += `${text.slice(at, start)}\`\`\`mermaid\n${figure(join(docs, m[1]))}\n\`\`\``;
    at = start + fence[0].length;
  }
  return out + text.slice(at);
}

function pages(dir) {
  return readdirSync(dir, { recursive: true }).map((f) => join(dir, String(f))).filter((f) => f.endsWith('.md') && !f.includes('/docs/templates/'));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [mode, ...args] = process.argv.slice(2);
  if (mode !== '--check' && mode !== '--write') {
    if (!mode) { console.error('usage: scene-to-mermaid.mjs --check | --write [page …] | scene.jsonl'); process.exit(2); }
    console.log(figure(mode));
  } else {
    let bad = 0, n = 0;
    for (const page of args.length ? args : pages(join(ROOT, 'docs'))) {
      const text = readFileSync(page, 'utf8');
      if (!text.includes('data-flow-scene="examples/')) continue;
      n++;
      try {
        const want = withFigures(text, join(ROOT, 'docs'));
        if (want === text) continue;
        if (mode === '--write') { writeFileSync(page, want); console.log(`wrote ${page}`); } else { bad++; console.log(`${page}: the figure is not its scene's: run node scripts/scene-to-mermaid.mjs --write`); }
      } catch (e) { bad++; console.log(`${page}: ${e.message}`); }
    }
    if (bad) process.exit(1);
    console.log(`scene-to-mermaid: ${n} page(s) with a scene, each figure is its scene's`);
  }
}
