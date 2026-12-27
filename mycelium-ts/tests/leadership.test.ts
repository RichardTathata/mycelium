/**
 * Until when a leadership holds (`electLeaderReceipt`, #1201): never past the lease's end, whatever the answer took. The
 * gateway answers `lease_ends_in_ms`, counted from when it received the request.
 */

import { Leadership, MyceliumAgent } from "../src";

const realFetch = globalThis.fetch;
const realNow = performance.now;
let now = 0;
beforeEach(() => { now = 1_000; performance.now = () => now; });
afterEach(() => { globalThis.fetch = realFetch; performance.now = realNow; });

const answer = {
  ok: true, leader: "127.0.0.1:1", epoch: "9007199254740993", basis: "decided",
  expires_at_ms: 1_767_225_600_000, lease_ends_in_ms: 30_000 as number | null,
};

/** The election against `reply`, which arrives `took` ms after the request left at 1000. */
async function elect(reply: object, took = 0, options?: { ttlSecs?: number }): Promise<[Leadership, unknown]> {
  let sent: unknown;
  globalThis.fetch = (async (_url: string, init: RequestInit) => {
    sent = JSON.parse(String(init.body));
    now += took;
    return new Response(JSON.stringify(reply));
  }) as typeof fetch;
  return [await new MyceliumAgent("127.0.0.1", 1).electLeaderReceipt("g", options), sent];
}

test("the deadline counts from the request, and not from the answer", async () => {
  const [l, sent] = await elect(answer, 12_000, { ttlSecs: 29.5 });
  expect(sent).toEqual({ group: "g", ttl_secs: 30 });
  expect([l.leader, l.epoch, l.basis, l.expiresAtMs]).toEqual(["127.0.0.1:1", 9007199254740993n, "decided", 1_767_225_600_000]);
  expect(l.deadline).toBe(31_000);
  expect([l.msLeft(), l.isOver()]).toEqual([18_000, false]);
  now = 31_000;
  expect([l.msLeft(), l.isOver()]).toEqual([0, true]);
});

test("a permanent leadership has no end", async () => {
  const [l, sent] = await elect({ ...answer, expires_at_ms: null, lease_ends_in_ms: null });
  expect(sent).toEqual({ group: "g" });
  now = 1e12;
  expect([l.deadline, l.msLeft(), l.isOver()]).toEqual([null, Infinity, false]);
});

test("a gateway that does not say is not read as permanent", async () => {
  await expect(elect({ ok: true, leader: "127.0.0.1:1" })).rejects.toThrow(/older than 3\.0\.0.*may have become the leader/);
});
