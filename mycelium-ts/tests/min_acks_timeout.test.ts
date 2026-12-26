/** `setWithMinAcks` outlives the node's own waits: it is given the ack wait it asked for and ten seconds more. */

import { MyceliumAgent } from "../src";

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
