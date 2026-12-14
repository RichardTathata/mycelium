// Failure diagnostics shared by the Eve fleet drivers (run_demo.mjs, run_client_grant.mjs; #990): each live node's
// drop counters from `/stats`, then the tail of each node's log. Called only from a driver's fail(), so the success
// path never waits on it; every step is best-effort and synchronous, so fail() still exits with its own message and
// code whatever happens here.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

/** The number of log lines to print: `process.env[name]` if it is a positive integer, else 200. */
export function logTailLines(name) {
  const n = Number.parseInt(process.env[name] ?? "", 10);
  return Number.isInteger(n) && n > 0 ? n : 200;
}

// `/stats` fields that say where frames went: drops and their kinds, frames of unknown fate, Individual frames with no
// peer, refused frames and handshakes, the peer count and the RPC reply mismatches.
const STATS_FIELDS = /drop|fate_unknown|flood_fallback|refused|^peers$|reply_sender_mismatch/;
// A child node process does the fetch, so fail() stays synchronous; it is bounded twice (the fetch, and the process).
const FETCH = "const r = await fetch(process.argv[1], { signal: AbortSignal.timeout(2000) }); process.stdout.write(await r.text());";

/** Print each live node's drop counters. `nodes` is `[{ label, port, alive }]`, `port` the node's HTTP port. */
export function printNodeStats(nodes) {
  for (const { label, port, alive } of nodes) {
    if (!alive) {
      console.error(`--- ${label} /stats: the node is not running`);
      continue;
    }
    try {
      const body = execFileSync(process.execPath, ["--input-type=module", "-e", FETCH, `http://127.0.0.1:${port}/stats`], {
        encoding: "utf8", timeout: 3000, stdio: ["ignore", "pipe", "ignore"],
      });
      const fields = Object.entries(JSON.parse(body)).filter(([k]) => STATS_FIELDS.test(k));
      console.error(`--- ${label} /stats: ${JSON.stringify(Object.fromEntries(fields))}`);
    } catch (e) {
      console.error(`--- ${label} /stats: unavailable (${e?.signal ? "no answer within 3 s" : e instanceof SyntaxError ? "not JSON" : "fetch failed"})`);
    }
  }
}

/** Print the last `tailLines` lines of each `node-N.log` in `work`. */
export function printLogTails(work, tailLines) {
  let names = [];
  try {
    names = fs.readdirSync(work).filter((f) => /^node-\d+\.log$/.test(f)).sort();
  } catch (e) {
    console.error(`--- node logs: ${work} unreadable (${e.message})`);
  }
  for (const name of names) {
    try {
      const text = fs.readFileSync(path.join(work, name), "utf8");
      const lines = text === "" ? [] : text.replace(/\n$/, "").split("\n");
      console.error(`--- ${name}: last ${Math.min(tailLines, lines.length)} of ${lines.length} lines ---\n${lines.slice(-tailLines).join("\n")}`);
    } catch (e) {
      console.error(`--- ${name}: unreadable (${e.message})`);
    }
  }
}
