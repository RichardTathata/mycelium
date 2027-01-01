// Food matching in TypeScript: a bakery and a pantry, each with a node next to it.
//
//   npm ci --prefix mycelium-ts && npm run build --prefix mycelium-ts
//   examples/sdk_quickstart/with_two_nodes.sh node examples/sdk_quickstart/quickstart.mts     # Node.js 24
//
// Both parts are in this one program, so that it can check what each of them sees. In a real fleet they are two
// programs on two machines. The run stops with an error unless every `assert` holds.

import assert from "node:assert/strict";
import { setTimeout as sleep } from "node:timers/promises";
import { MyceliumAgent, type RpcRequest, type Signal } from "../../mycelium-ts/dist/index.js";

function connect(variable: string, token: string): MyceliumAgent {
  const [host, port] = process.env[variable]!.split(":");
  return new MyceliumAgent(host, Number(port), 30_000, { token });
}

async function until(what: string, check: () => Promise<boolean>): Promise<void> {
  for (let i = 0; i < 100; i++) {
    if (await check()) return;
    await sleep(200);
  }
  assert.fail(`not within 20 s: ${what}`);
}

// ANCHOR: ask
/** Ask again when nothing was sent, or when no answer comes: this question may be asked twice. */
async function ask(caller: MyceliumAgent, provider: string, question: string): Promise<string> {
  for (let i = 0; i < 10; i++) {
    try {
      return (await caller.rpcCall(provider, "match.bread", Buffer.from(question), { timeoutSecs: 3 })).toString();
    } catch (e) {
      const notSent = /provider_without_caller_context|not_sent/.test((e as Error).message);
      if (!notSent && (e as Error).name !== "TimeoutError") throw e;
      await sleep(500);
    }
  }
  return assert.fail("no answer after ten questions");
}
// ANCHOR_END: ask

// ANCHOR: connect
const bakery = connect("BAKERY", "bakery-token");
const pantry = connect("PANTRY", "pantry-token");
const bakeryNode = (await bakery.health()).node_id;
const pantryNode = (await pantry.health()).node_id;
// ANCHOR_END: connect
console.log("1. each program has reached the node next to it");

// ANCHOR: state
await pantry.set("match/pantry/needs", Buffer.from("bread"));
await until("the bakery reads the need", async () => (await bakery.get("match/pantry/needs"))?.toString() === "bread");
// ANCHOR_END: state
console.log("2. the pantry wrote that it needs bread, and the bakery read it at its own node");

const askedBy: RpcRequest["caller"][] = [];

// ANCHOR: serve
async function serve(): Promise<void> {
  for await (const request of bakery.rpcServe("match.bread")) {
    askedBy.push(request.caller);
    const crates = Math.min(Number(request.payload), 6);
    await bakery.rpcRespond(request, Buffer.from(`${crates} crates`));
  }
}
// ANCHOR_END: serve

void serve();
// ANCHOR: offer-and-call
const offer = await bakery.advertiseCapability("match", "bread", { leaseSecs: 60 });
await until("the pantry finds the offer", async () => (await pantry.resolveCapability("match", "bread")).length > 0);
const provider = (await pantry.resolveCapability("match", "bread"))[0]!.node_id as string;
assert.equal(provider, bakeryNode);
assert.equal(await ask(pantry, provider, "9"), "6 crates");
await offer.drop();
// ANCHOR_END: offer-and-call
// ANCHOR: who
assert.equal(askedBy.at(-1)?.principal, `token:${pantryNode}/pantry`);
// ANCHOR_END: who
console.log("3. the pantry asked for 9 crates and got 6; the bakery saw that the pantry had asked");

// ANCHOR: signal
let heard: Signal | undefined;
const stop = new AbortController();
const hearing = (async () => {
  for await (const signal of pantry.onSignal("match.ready", { signal: stop.signal })) {
    heard = signal;
    return;
  }
})();
for (let i = 0; i < 20 && !heard; i++) { // a signal is not kept for a late listener, so say it until it is heard
  await bakery.emit("match.ready", Buffer.from("at the back door"), { scope: `node:${pantryNode}` });
  await sleep(500);
}
assert.ok(heard, "the pantry heard nothing in 10 s");
await hearing;
assert.deepEqual([heard.sender, heard.payload.toString()], [bakeryNode, "at the back door"]);
// ANCHOR_END: signal
console.log("4. the bakery said that the bread is ready, and the pantry heard it");

// ANCHOR: refused
await assert.rejects(bakery.set("match/pantry/needs", Buffer.from("nothing")), /403/);
assert.equal((await pantry.get("match/pantry/needs"))?.toString(), "bread");
// ANCHOR_END: refused
console.log("5. the bakery's token may not write, and its node refused");
console.log("TYPESCRIPT QUICKSTART OK");
process.exit(0); // the stream of questions is still open
