/**
 * A call that waits on consensus outlasts the gateway's own answer: 36 s at most with the substrate's defaults, 37 for an
 * election (`docs/guide/deprecations.md` §278). At the 30 s of every other request the client gave up first.
 */

import { MyceliumAgent } from "../src";

const realFetch = globalThis.fetch;
const realTimeout = AbortSignal.timeout;
afterEach(() => { globalThis.fetch = realFetch; AbortSignal.timeout = realTimeout; });

const consensus: Array<[string, (a: MyceliumAgent) => Promise<unknown>]> = [
  ["consistentSet", (a) => a.consistentSet("k", Buffer.from("v"))],
  ["distributedLock", (a) => a.distributedLock("l")],
  ["electLeader", (a) => a.electLeader("g")],
  ["crossGroupPropose", (a) => a.crossGroupPropose("s", Buffer.from("v"), [{ group: "g" }])],
];
// The controls: one that proposes nothing, and one that reads.
const others: typeof consensus = [
  ["append", (a) => a.append("s", Buffer.from("v"))],
  ["consistentGet", (a) => a.consistentGet("k")],
];

async function waits(call: (a: MyceliumAgent) => Promise<unknown>, timeout?: number): Promise<number[]> {
  const seen: number[] = [];
  AbortSignal.timeout = (ms: number) => { seen.push(ms); return realTimeout.call(AbortSignal, 1_000); };
  globalThis.fetch = (async () => { throw new Error("not dialled"); }) as typeof fetch;
  await expect(call(new MyceliumAgent("127.0.0.1", 1, timeout))).rejects.toThrow("not dialled");
  return seen;
}

test.each(consensus)("%s waits 45 s by default", async (_, call) => { expect(await waits(call)).toEqual([45_000]); });
test.each(others)("%s keeps the general 30 s", async (_, call) => { expect(await waits(call)).toEqual([30_000]); });
// 30_000 too: a caller who writes the default's number has still chosen it.
test.each([...consensus, ...others])("%s keeps the timeout the caller set", async (_, call) => {
  for (const ms of [2_000, 30_000, 120_000]) expect(await waits(call, ms)).toEqual([ms]);
});
