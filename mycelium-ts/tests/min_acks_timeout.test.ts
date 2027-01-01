/** `setWithMinAcks` outlives the node's own waits: it is given the ack wait it asked for and ten seconds more. */

import { MyceliumAgent, TooFewReplicasError, WriteSupersededError } from "../src";

const realFetch = globalThis.fetch;
const realTimeout = AbortSignal.timeout;
afterEach(() => { globalThis.fetch = realFetch; AbortSignal.timeout = realTimeout; });

test.each([[undefined, 15_000], [60, 70_000]])("setWithMinAcks with timeoutSecs %p waits %p ms", async (timeoutSecs, expected) => {
  const waits: number[] = [];
  AbortSignal.timeout = (ms: number) => { waits.push(ms); return realTimeout.call(AbortSignal, 1_000); };
  globalThis.fetch = (async () => new Response(JSON.stringify({ ok: true, acks_received: 1 }))) as typeof fetch;
  const agent = new MyceliumAgent("127.0.0.1", 1, 2_000);
  expect(await agent.setWithMinAcks("k", Buffer.from("v"), 1, { timeoutSecs })).toBe(1);
  expect(waits).toEqual([expected]);
});

test("too few replicas is said apart from a timeout", async () => {
  const said = { ok: false, application: "applied", acks_received: 1, unknown_peers: 2, peers_without_persistence: 2 };
  let error = "too_few_replicas";
  globalThis.fetch = (async () => new Response(JSON.stringify({ ...said, error }))) as typeof fetch;
  const agent = new MyceliumAgent("127.0.0.1", 1, 2_000);
  const thrown = await agent.setWithMinAcks("k", Buffer.from("v"), 3).catch((e: unknown) => e);
  expect(thrown).toBeInstanceOf(TooFewReplicasError);
  expect(thrown).toMatchObject({ name: "TooFewReplicasError", acksReceived: 1, unknownPeers: 2, peersWithoutPersistence: 2 });
  error = "timeout";
  await expect(agent.setWithMinAcks("k", Buffer.from("v"), 3)).rejects.toMatchObject({ name: "TimeoutError", acksReceived: 1 });
});

test("a write that finds a newer value has an error of its own", async () => {
  const said = { ok: false, error: "superseded", application: "superseded", acks_received: 0, detail: "a newer value stands at the key" };
  globalThis.fetch = (async () => new Response(JSON.stringify(said))) as typeof fetch;
  const thrown = await new MyceliumAgent("127.0.0.1", 1, 2_000).setWithMinAcks("k", Buffer.from("v"), 1).catch((e: unknown) => e);
  expect(thrown).toBeInstanceOf(WriteSupersededError);
  expect(thrown).toMatchObject({ name: "WriteSupersededError", application: "superseded", message: "a newer value stands at the key" });
});
