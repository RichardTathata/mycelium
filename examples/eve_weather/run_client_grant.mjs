// Identity-and-lifecycle I1's exit: Eve's weather tool (adopter-surface Y6) called through `/mcp` under a grant held by
// a service, `token:fleet/forecaster`, on a three-node fleet whose gateway is the `mycelium` binary.
//
//   npm ci --prefix examples/eve_weather
//   npm ci --prefix mycelium-ts && npm run build --prefix mycelium-ts
//   cargo build --release --bin mycelium --features cli,tls,compliance,a2a,llm,metrics   # the release's NODE_FEATURES
//   cargo build --release --example eve_fleet_node --features compliance,llm
//   MYCELIUM_BIN=target/release/mycelium EVE_FLEET_NODE=target/release/examples/eve_fleet_node \
//     node examples/eve_weather/run_client_grant.mjs                                       # ends with CLIENT GRANT OK
//
// The fleet: node 1 is the `mycelium` binary — the gateway — with `[authority]` over a unit that makes `get_weather`
// grant-required for the forecaster and lets the treasurer issue and revoke; `gateway_identity_issuer = "fleet"`;
// `[persistence]`. Node 2 is the binary as a plain member. Node 3 serves the tool: the binary hosts no tool of its own,
// so the provider is `eve_fleet_node`, which bridges the loader's MCP server (as `run_demo.mjs` runs it).
//
// The service: a client certificate from `mycelium tls issue --client forecaster --issuer fleet`, published at
// `POST /gateway/identity/client-cert`; `mycelium-ts`'s `McpClient` with a `ClientSigner` over its key, so every call
// carries `cs`/`cn` and a grant is presented with a possession proof.
//
// The supervisor: the treasurer holds a client certificate too, and signs every decision and revocation it sends. The
// run also sends one unsigned, and checks that the gateway refuses it.
//
// Each step prints one line; the run ends with CLIENT GRANT OK and a JSON summary of the measured steps.

import { spawn, execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { generateKeyPairSync } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

import { logTailLines, printLogTails, printNodeStats } from "./diagnostics.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "..", "..");
const require = createRequire(import.meta.url);
const sdk = require(path.join(repo, "mycelium-ts", "dist", "index.js"));

const target = process.env.CARGO_TARGET_DIR ?? path.join(repo, "target");
const profile = process.env.EVE_PROFILE ?? "debug";
const nodeBin = path.resolve(repo, process.env.EVE_FLEET_NODE ?? path.join(target, profile, "examples", "eve_fleet_node"));
const myceliumBin = path.resolve(repo, process.env.MYCELIUM_BIN ?? path.join(target, profile, "mycelium"));
// The member node's binary: the same by default; another release's to show an older node on the fleet.
const memberBin = path.resolve(repo, process.env.MYCELIUM_MEMBER_BIN ?? myceliumBin);
const base = Number(process.env.CLIENT_GRANT_BASE_PORT ?? 9550);
const work = fs.mkdtempSync(path.join(os.tmpdir(), "client-grant-"));
const children = new Map();
const measured = { date: new Date().toISOString().slice(0, 10), mycelium: myceliumBin, version: "", steps: {} };

function fail(message) {
  console.error(`FAILED: ${message}\n(work directory: ${work})`);
  // Each live node's drop counters, then the tail of each node's log, so a failure in CI can be diagnosed from the
  // job's output (#794's review, E2; #990). Best-effort: the exit below is this message's, whatever they do.
  try {
    printNodeStats([...children].map(([i, c]) => ({ label: `node-${i}`, port: base + 10 + i, alive: c.exitCode === null && c.signalCode === null })));
    printLogTails(work, logTailLines("CLIENT_GRANT_LOG_TAIL"));
  } catch (e) {
    console.error(`(diagnostics failed: ${e})`);
  } finally {
    for (const c of children.values()) c.kill("SIGTERM");
    process.exit(1);
  }
}
process.on("unhandledRejection", (e) => fail(e instanceof Error ? e.stack : String(e)));
process.on("exit", () => { for (const c of children.values()) c.kill("SIGTERM"); });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, cond, ms = 60_000) {
  const deadline = Date.now() + ms;
  for (;;) {
    try { if (await cond()) return; } catch { /* not yet */ }
    if (Date.now() > deadline) fail(`${what} within ${ms} ms`);
    await sleep(100);
  }
}
async function timed(name, fn) {
  const t = Date.now();
  const out = await fn();
  measured.steps[name] = Date.now() - t;
  return out;
}

measured.version = execFileSync(myceliumBin, ["--version"], { encoding: "utf8" }).trim();
const node = (i) => ({ gossip: base + i, http: base + 10 + i });
const gw = `http://127.0.0.1:${node(1).http}`;
const provider = `127.0.0.1:${node(3).gossip}`;
const resource = `tool:get_weather@${provider}`;

// ── The fleet CA, the unit, the configurations ──────────────────────────────
const ca = path.join(work, "ca");
execFileSync(nodeBin, ["ca-init", ca], { stdio: "inherit" });
const units = path.join(work, "units");
fs.mkdirSync(units, { recursive: true });
fs.writeFileSync(path.join(units, "weather.toml"), [
  'principal = "weather"',
  "",
  "# The forecaster may call the tool only under a grant; the treasurer issues and revokes. The tool is served by",
  "# node 3, so the resource names it (a bare `tool:` resource in a unit means this node).",
  "[[rule]]", 'actor = "token:fleet/forecaster"', 'operation = "tools/call"', `resource = "${resource}"`, "requires_grant = true", "",
  "[[rule]]", 'actor = "token:fleet/treasurer"', 'operation = "grant.issue"', `resource = "${resource}"`, "",
  "[[rule]]", 'actor = "token:fleet/treasurer"', 'operation = "grant.revoke"', `resource = "${resource}"`, "",
].join("\n"));
function nodeToml(i, { authority }) {
  const dir = path.join(work, `node-${i}`);
  fs.mkdirSync(path.join(dir, "tls"), { recursive: true });
  for (const f of ["ca-cert.pem", "ca-key.pem"]) fs.copyFileSync(path.join(ca, f), path.join(dir, "tls", f));
  const lines = [
    'profile = "dev"',
    'bind_address = "127.0.0.1"',
    `bind_port = ${node(i).gossip}`,
    `http_port = ${node(i).http}`,
    'gateway_identity_issuer = "fleet"',
    "reconnect_backoff_secs = 1",
    i === 1 ? "bootstrap_peers = []" : `bootstrap_peers = ["127.0.0.1:${node(1).gossip}"]`,
    "",
  ];
  for (const [name, scopes] of [["forecaster", ["mcp:invoke"]], ["treasurer", ["grant:read", "grant:issue"]], ["publisher", ["identity:write"]], ["prober", ["kv:read", "kv:write"]]]) {
    lines.push("[[gateway_named_tokens]]", `name = "${name}"`, `token = "${name}-token"`, `scopes = [${scopes.map((s) => `"${s}"`).join(", ")}]`, "");
  }
  lines.push("[tls]", `auto_cert_dir = "${path.join(dir, "tls")}"`, "", "[persistence]", `base_path = "${path.join(dir, "kv")}"`, "");
  if (authority) lines.push("[authority]", `declarations = "${units}"`, 'unit = "weather"', `journal = "${path.join(dir, "evidence.log")}"`, "");
  const file = path.join(dir, "node.toml");
  fs.writeFileSync(file, lines.join("\n"));
  return file;
}
const configs = { 1: nodeToml(1, { authority: true }), 2: nodeToml(2, { authority: false }) };

function startBinary(i) {
  // stdout and stderr go straight to the log file (appended: a restart keeps the first run's lines), not through a
  // pipe, so a line the node wrote is on disk when fail() reads the log (#990).
  const logFd = fs.openSync(path.join(work, `node-${i}.log`), "a");
  const child = spawn(i === 2 ? memberBin : myceliumBin, ["-c", configs[i]], { env: { ...process.env, RUST_LOG: process.env.RUST_LOG ?? "warn" }, stdio: ["ignore", logFd, logFd] });
  fs.closeSync(logFd);
  children.set(i, child);
  return child;
}
// The gateway sends a call only to a provider whose caller-context marker it holds, and answers `no_provider` until then
// (#802). Node 3's `ready` says node 3 holds its own marker, not that the gateway does; the tool's listing and a KV round
// trip are other keys, which can arrive first (#809). The gateway lists the marker's name, not its value.
const promised = () => until(`node 1 holding node 3's caller-context marker`, async () => {
  const at1 = new sdk.MyceliumAgent("127.0.0.1", node(1).http, 5_000, { token: "prober-token" });
  return (await at1.keys("sys/caller-context/")).includes(`sys/caller-context/${provider}`);
});
const readyAt = (i) => until(`node ${i} ready`, async () => (await fetch(`http://127.0.0.1:${node(i).http}/ready`)).ok);
// The gateway dispatches to the provider over the mesh, so a call is sent only once a write at the gateway reaches the
// provider. `/stats`'s peer count is not enough: after the gateway's restart it reads 2 while the gateway's writers to
// its peers are still being re-established, and a call sent then times out (measured: the restart's window below).
let probes = 0;
async function meshed() {
  const key = `probe/${++probes}`;
  const at1 = new sdk.MyceliumAgent("127.0.0.1", node(1).http, 5_000, { token: "prober-token" });
  const at3 = new sdk.MyceliumAgent("127.0.0.1", node(3).http, 5_000, { token: "prober-token" });
  await until(`a write at node 1 reaching node 3 (${key})`, async () => {
    await at1.set(key, Buffer.from(String(Date.now())));
    return (await at3.get(key)) !== null;
  }, 120_000);
  // And back: the provider's reply travels on its own writer to the gateway. CLIENT_GRANT_NO_BACK_PROBE=1 skips it, to
  // measure O2 (plan §9) with the provider's writer left as it is.
  if (process.env.CLIENT_GRANT_NO_BACK_PROBE === "1") return;
  await until(`a write at node 3 reaching node 1 (${key}/back)`, async () => {
    await at3.set(`${key}/back`, Buffer.from(String(Date.now())));
    return (await at1.get(`${key}/back`)) !== null;
  }, 120_000);
}

// ── The tool's provider: Eve's agent, loaded and served, bridged by node 3 ───
const agent = await sdk.loadEveAgent(path.join(here, "agent"));
const server = await sdk.serveEveTools(agent);
startBinary(1);
await readyAt(1);
startBinary(2);
const eveLogPath = path.join(work, "node-3.log");
const eveLogFd = fs.openSync(eveLogPath, "a");
const eve = spawn(nodeBin, [], {
  env: {
    ...process.env, NAME: "eve-3", DATA_DIR: path.join(work, "node-3"), CA_DIR: ca, PORT: String(node(3).gossip),
    HTTP_PORT: String(node(3).http), PEERS: `127.0.0.1:${node(1).gossip}`, PROVIDER: provider, EVE_MCP_URL: server.url,
    // Ready only once it trusts a key for the gateway and the member, so it can verify the gateway's caller context.
    FLEET: [1, 2, 3].map((i) => `127.0.0.1:${node(i).gossip}`).join(","),
    TOKENS: "forecaster:forecaster-token:mcp:invoke,prober:prober-token:kv:read+kv:write",
    ...(process.env.PROVIDER_WRITER_IDLE_TIMEOUT_SECS ? { WRITER_IDLE_TIMEOUT_SECS: process.env.PROVIDER_WRITER_IDLE_TIMEOUT_SECS } : {}),
    RUST_LOG: process.env.RUST_LOG ?? "warn",
  },
  // stderr straight to the log file (#990); stdout is read for `ready` below and appended to the same file. Both
  // append, so neither overwrites the other's lines.
  stdio: ["ignore", "pipe", eveLogFd],
});
fs.closeSync(eveLogFd);
children.set(3, eve);
eve.stdout.on("data", (d) => fs.appendFileSync(eveLogPath, d));
await new Promise((resolve, reject) => {
  let out = "";
  eve.stdout.on("data", (d) => { out += d; if (out.includes("ready eve-3")) resolve(); });
  eve.on("exit", (code) => reject(new Error(`node 3 exited ${code}`)));
});
await readyAt(2);
const plain = new sdk.McpClient(gw, { token: "forecaster-token" });
await until("node 1 lists get_weather", async () => (await plain.listTools()).some((t) => t.name === "get_weather"));
await promised();
await meshed();
console.log(`fleet: ${measured.version} — node 1 the gateway with [authority], node 2 a member, get_weather served from ${provider}`);

// ── The service's certificate, published ─────────────────────────────────────
const clientDir = path.join(work, "client");
function issueClient(name, force) {
  execFileSync(myceliumBin, ["tls", "issue", "--ca-dir", ca, "--client", name, "--issuer", "fleet", "--out", clientDir, ...(force ? ["--force"] : [])], { stdio: "ignore" });
  return {
    cert: fs.readFileSync(path.join(clientDir, `client-fleet-${name}.cert.pem`), "utf8"),
    key: fs.readFileSync(path.join(clientDir, `client-fleet-${name}.key.pem`), "utf8"),
  };
}
async function publish(cert) {
  const resp = await fetch(`${gw}/gateway/identity/client-cert`, {
    method: "POST", headers: { "content-type": "application/json", authorization: "Bearer publisher-token" }, body: JSON.stringify({ cert_pem: cert }),
  });
  const body = await resp.json();
  if (!resp.ok) fail(`publishing the client certificate: ${resp.status} ${JSON.stringify(body)}`);
  return body;
}
const first = issueClient("forecaster", false);
const published = await publish(first.cert);
const signer = new sdk.ClientSigner(first.key, "token:fleet/forecaster");
const mcp = new sdk.McpClient(gw, { token: "forecaster-token", signer });
const supervisor = new sdk.MyceliumAgent("127.0.0.1", node(1).http, 30_000, { token: "treasurer-token" });
const treasurer = issueClient("treasurer", false);
const treasurerPublished = await publish(treasurer.cert);
const decider = new sdk.ClientSigner(treasurer.key, "token:fleet/treasurer");
for (const p of [published, treasurerPublished]) console.log(`published: ${p.principal}, key ${p.key.slice(0, 16)}…`);

async function refusal(call) {
  try { await call(); } catch (e) { return e; }
  fail("the call was not refused");
}
const reason = (e) => e?.data?.reason ?? e?.reason ?? e?.message;
function expectReason(e, want, what) {
  if (reason(e) !== want) fail(`${what}: expected ${want}, got ${reason(e)} (${e?.message})`);
}
// The provider checks `cs` at its receive boundary against its own fold of client certificates, which can lag the
// gateway's: it answers `client_key_unknown`, before anything ran, and the gateway gives the grant's use back — so the
// call is retried, under the same grant, until the record has reached the provider. Counted on the summary.
measured.key_unknown_retries = 0;
async function callRetrying(client, name, args, opts) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await client.callTool(name, args, opts);
    } catch (e) {
      if (reason(e) !== "client_key_unknown" || attempt >= 100) throw e;
      measured.key_unknown_retries++;
      await sleep(50);
    }
  }
}
async function issued(args) {
  const asked = await mcp.requestGrant("get_weather", args);
  await until(`request ${asked.request} pending at the supervisor`, async () => (await supervisor.grantsPending()).some((r) => r.request === asked.request));
  const row = (await supervisor.grantsPending()).find((r) => r.request === asked.request);
  await supervisor.grantDecide(row, "issue", { signer: decider });
  const answer = await mcp.waitForGrant(asked.request, { timeoutMs: 30_000 });
  return { asked, row, grant: answer.grant };
}
const text = (result) => result?.content?.[0]?.text ?? JSON.stringify(result);

// ── Without a grant, refused; under the forecaster's grant, it runs ─────────
const leeds = { city: "Leeds" };
const without = await timed("refused_without_a_grant_ms", () => refusal(() => mcp.callTool("get_weather", leeds)));
expectReason(without, "authority_not_established", "without a grant");
console.log(`without a grant: REFUSED — ${reason(without)}`);
const g1 = await timed("request_issue_read_ms", () => issued(leeds));
const ran = await timed("granted_call_ms", () => callRetrying(mcp, "get_weather", leeds, { grant: g1.grant }));
if (!text(ran).includes("Sunny")) fail(`the granted call: ${JSON.stringify(ran)}`);
console.log(`under token:fleet/forecaster's grant: PERMITTED — ${text(ran)}`);
const again = await refusal(() => mcp.callTool("get_weather", leeds, { grant: g1.grant }));
expectReason(again, "action_denied", "the same grant again");
if (!String(again.message).includes("already used")) fail(`the same grant again: ${again.message}`);
console.log(`the same grant again: REFUSED — ${reason(again)}, already used at the gateway`);

// ── The supervisor's decision without its signature, refused ────────────────
const asked0 = await mcp.requestGrant("get_weather", { city: "Oslo" });
await until("the unsigned request pending", async () => (await supervisor.grantsPending()).some((r) => r.request === asked0.request));
const row0 = (await supervisor.grantsPending()).find((r) => r.request === asked0.request);
const unsigned = await refusal(() => supervisor.grantDecide(row0, "issue"));
if (!String(unsigned.message).includes("decision_unsigned")) fail(`an unsigned issue: ${unsigned.message}`);
await supervisor.grantDecide(row0, "issue", { signer: decider });
console.log("the treasurer's decision without its signature: REFUSED — decision_unsigned; signed, it is answered");

// ── A foreign key's signature, refused at the gateway's own check ───────────
const foreign = new sdk.ClientSigner(generateKeyPairSync("ed25519").privateKey.export({ format: "pem", type: "pkcs8" }), "token:fleet/forecaster");
const foreignRefused = await refusal(() => new sdk.McpClient(gw, { token: "forecaster-token", signer: foreign }).callTool("get_weather", leeds));
if (reason(foreignRefused) !== "client_key_unknown") fail(`a foreign key: ${reason(foreignRefused)}`);
console.log(`a foreign key's cs: REFUSED — ${reason(foreignRefused)}`);

// ── A grant across a restart of the gateway ──────────────────────────────────
// Two grants issued before the restart: a first call after it can time out (plan §9 O2, issue #746 — the provider's
// reply lost until it notices the gateway's previous process is gone), and a timed-out call has spent its grant. The
// second grant, also issued before the restart, is presented then; each such timeout is counted on the summary.
const paris = { city: "Paris" };
const lyon = { city: "Lyon" };
const g2 = await issued(paris);
const g2b = await issued(lyon);
measured.o2_timeouts = 0;
const restarted = Date.now();
const gwChild = children.get(1);
const exited = new Promise((r) => gwChild.on("exit", r));
gwChild.kill("SIGTERM");
await exited;
startBinary(1);
await readyAt(1);
await promised();
await until("node 1 lists get_weather after its restart", async () => (await plain.listTools()).some((t) => t.name === "get_weather"));
await meshed();
// CLIENT_GRANT_SETTLE_MS: a wait after the probes, to measure O2's window (plan §9).
await sleep(Number(process.env.CLIENT_GRANT_SETTLE_MS ?? 0));
let afterRestart;
try {
  afterRestart = await callRetrying(mcp, "get_weather", paris, { grant: g2.grant });
} catch (e) {
  if (!String(e?.message).includes("timed out")) throw e;
  measured.o2_timeouts++;
  console.log("the first call after the restart timed out (O2, #746): presenting the second grant issued before the restart");
  afterRestart = await callRetrying(mcp, "get_weather", lyon, { grant: g2b.grant });
  // O2's cost, observed: the timed-out call spent its grant at the gateway, so presenting it again is refused as used.
  const spent = await refusal(() => mcp.callTool("get_weather", paris, { grant: g2.grant }));
  expectReason(spent, "action_denied", "the grant of the call that timed out");
  if (!String(spent.message).includes("already used")) fail(`the timed-out call's grant: ${spent.message}`);
  console.log("the grant of the call that timed out, presented again: REFUSED — already used (O2's cost)");
  measured.o2_grants_spent = (measured.o2_grants_spent ?? 0) + 1;
}
measured.steps.restart_to_granted_call_ms = Date.now() - restarted;
if (!text(afterRestart).includes("Sunny")) fail(`the grant after the restart: ${JSON.stringify(afterRestart)}`);
console.log(`a grant issued before the gateway's restart, presented after it: PERMITTED — ${text(afterRestart)}`);

// ── Revoked, refused ─────────────────────────────────────────────────────────
const york = { city: "York" };
const g3 = await issued(york);
await supervisor.grantRevoke(g3.row.agent, g3.row.request, { reason: "exit run", signer: decider });
const revoked = await refusal(() => mcp.callTool("get_weather", york, { grant: g3.grant }));
expectReason(revoked, "authority_not_established", "a revoked grant");
if (!JSON.stringify(revoked.data ?? {}).includes("revoked")) fail(`the revoked grant names no revocation: ${JSON.stringify(revoked.data)}`);
console.log(`a revoked grant: REFUSED — ${reason(revoked)}, the grant's term revoked`);

// ── A newer certificate supersedes the older key ─────────────────────────────
await sleep(5); // the serial is the issue time in ms: a second certificate in the same ms would tie
const second = issueClient("forecaster", true);
await publish(second.cert);
const superseded = await refusal(() => mcp.callTool("get_weather", leeds));
if (reason(superseded) !== "client_key_superseded") fail(`the superseded key: ${reason(superseded)}`);
console.log(`the older key after a newer certificate: REFUSED — ${reason(superseded)}`);
const newMcp = new sdk.McpClient(gw, { token: "forecaster-token", signer: new sdk.ClientSigner(second.key, "token:fleet/forecaster") });
const madrid = { city: "Madrid" };
const asked4 = await newMcp.requestGrant("get_weather", madrid);
await until("request 4 pending", async () => (await supervisor.grantsPending()).some((r) => r.request === asked4.request));
const row4 = (await supervisor.grantsPending()).find((r) => r.request === asked4.request);
await supervisor.grantDecide(row4, "issue", { signer: decider });
const g4 = await newMcp.waitForGrant(asked4.request, { timeoutMs: 30_000 });
const ranNew = await callRetrying(newMcp, "get_weather", madrid, { grant: g4.grant });
if (!text(ranNew).includes("Sunny")) fail(`the current key's call: ${JSON.stringify(ranNew)}`);
console.log(`the current key, under its own grant: PERMITTED — ${text(ranNew)}`);

for (const c of children.values()) c.kill("SIGTERM");
await server.close();
console.log(`measured: ${JSON.stringify(measured)}`);
console.log("CLIENT GRANT OK");
process.exit(0);
