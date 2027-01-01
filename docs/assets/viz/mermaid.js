// A version-2 scene as a Mermaid flowchart: the figure GitHub, a reader with reduced motion and a screen reader
// get. Each message of a step becomes one arrow that carries the step's numeral, so the numbers are the scene's.
// A plain ES module with no DOM access; scripts/scene-to-mermaid.mjs writes the result into the page.

const NUMERALS = ['①', '②', '③', '④', '⑤', '⑥', '⑦', '⑧', '⑨'];

// Mermaid reads quotes, angle brackets and a leading `>_` itself, so they go in as entities inside a quoted label.
const label = (s) => `"${String(s).replace(/&/g, '#amp;').replace(/"/g, '#quot;').replace(/</g, '#lt;').replace(/>/g, '#gt;')}"`;
const SHAPES = {
  node: (l) => `((${l}))`, provider: (l) => `((${l}))`, gateway: (l) => `{{${l}}}`, capability: (l) => `([${l}])`,
  store: (l) => `[(${l})]`, operator: (l) => `[${l}]`, client: (l) => `[${l}]`,
};
// How an arrow is drawn for each outcome: solid, crossed at its head, or dotted.
const ARROWS = { delivered: '-->', superseded: '-.-x', refused: '--x', suppressed: '-.->', timeout: '-.->', empty: '-.->' };
const ENDING = { superseded: 'superseded', suppressed: 'suppressed', timeout: 'no answer: unknown', empty: 'nothing there' };
// Said after the step's name where a step sends more than one kind of message.
const WORDS = { kv_write: 'write', gossip: 'gossip', anti_entropy: 'compare', signal: 'signal', propose: 'propose', vote: 'vote', decide: 'decide',
  install: 'install', call: 'call', receipt: 'answer', seal: 'seal', deposit: 'put in', withdraw: 'take out', command: 'command' };
// `end`, `graph` and the like are words of Mermaid's own, so every id gets a prefix.
const nodeId = (id) => `c_${id.replace(/[^A-Za-z0-9_]/g, '_')}`;

/** The Mermaid source for a prepared scene (generic.js's prepare()). Throws when the scene has no `descr`. */
export function toMermaid(model) {
  const { header, steps, events, comps } = model;
  if (typeof header.descr !== 'string' || !header.descr.trim()) throw new Error('the header has no descr: one or two sentences that say what the whole scene shows');
  if (steps.length > NUMERALS.length) throw new Error(`${steps.length} steps: a figure has at most ${NUMERALS.length}`);
  const out = ['flowchart LR', `  accTitle: ${header.title}`, `  accDescr: ${header.descr.replace(/\s+/g, ' ').trim()}`];
  const drawn = new Set();
  const node = (c, indent) => {
    if (drawn.has(c.id)) return;
    drawn.add(c.id);
    out.push(`${indent}${nodeId(c.id)}${SHAPES[c.kind](label(c.kind === 'operator' ? `>_ ${c.label || c.id}` : c.label || c.id))}`);
  };
  for (const g of [...(header.domains || []), ...(header.groups || [])]) {
    const mine = g.members.filter((m) => !drawn.has(m));
    if (!mine.length) continue;
    out.push(`  subgraph ${nodeId(g.id)}[${label(g.label || g.id)}]`);
    for (const m of mine) node(comps.get(m), '    ');
    out.push('  end');
  }
  for (const c of header.components) node(c, '  ');

  let n = 0;
  const arrows = new Map(); // one arrow for a step's messages of one kind between the same two
  for (const e of events) {
    if (e.ev === 'step') { n = e.n; continue; }
    if (e.ev !== 'msg' || !n) continue;
    const key = [n, e.from, e.to, e.kind, e.outcome].join('|');
    if (arrows.has(key)) continue;
    const ending = e.outcome === 'refused' ? `refused: ${e.reason}` : ENDING[e.outcome];
    arrows.set(key, { n, from: e.from, to: e.to, arrow: ARROWS[e.outcome || 'delivered'], ending, kind: e.kind });
  }
  for (const s of steps) {
    const mine = [...arrows.values()].filter((a) => a.n === s.n);
    const host = s.at && comps.has(s.at) ? s.at : ((header.groups || []).find((g) => g.id === s.at)?.members[0] ?? header.components[0].id);
    // A step that sends nothing still has its numeral, on a loop at the glyph where it happens.
    if (!mine.length) mine.push({ n: s.n, from: host, to: host, arrow: '-->' });
    const mixed = new Set(mine.map((a) => a.kind)).size > 1;
    for (const a of mine) out.push(`  ${nodeId(a.from)} ${a.arrow}|${label(`${NUMERALS[s.n - 1]} ${s.label}${mixed ? `: ${WORDS[a.kind]}` : ''}${a.ending ? ` (${a.ending})` : ''}`)}| ${nodeId(a.to)}`);
  }
  return out.join('\n');
}
