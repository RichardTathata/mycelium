/**
 * `consistentSet` / `crossGroupPropose` surface the gateway's `local_durability`: what the commit established on the
 * gateway node's own disk.
 * No node needed — `fetch` is stubbed with the JSON shapes the gateway emits.
 */
import { MyceliumAgent } from "../src/agent";

const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });

function stub(body: Record<string, unknown>, status = 200): void {
  globalThis.fetch = (async () =>
    new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } })
  ) as typeof fetch;
}

const groups = [{ group: "a", quorum: 0.5 }];

test.each([
  [{ ok: true, local_durability: "on_disk" }, "on_disk", null],
  // No persistence on that node: nothing was promised. Not a failure, and not on disk.
  [{ ok: true, local_durability: "not_configured" }, "not_configured", null],
  // The node should have written it and could not say it had: a disk fault there, and a committed value.
  [{ ok: true, local_durability: "failed", local_durability_error: "no ack" }, "failed", "no ack"],
  // The node's log had not answered when the write stopped waiting: neither on disk nor failed, so no error.
  [{ ok: true, local_durability: "unknown", local_durability_detail: "no answer yet" }, "unknown", null],
  // A 2.x gateway older than 2.8.0 says `persisted` alone, which cannot tell the first two apart: not read.
  [{ ok: true, persisted: true }, null, null],
])("local durability is the only durability answer: %j → %s", async (body, durability, error) => {
  stub(body);
  const a = new MyceliumAgent("127.0.0.1", 1, 1000);
  // The whole result: a `persisted` beside these two would fail the comparison.
  const detail = (body as { local_durability_detail?: string }).local_durability_detail ?? null;
  const want = { localDurability: durability, localDurabilityError: error, localDurabilityDetail: detail };
  expect(await a.consistentSet("k", Buffer.from("v"))).toStrictEqual(want);
  expect(await a.crossGroupPropose("slot", Buffer.from("v"), groups)).toStrictEqual(want);
});

test("a failed commit still rejects", async () => {
  stub({ ok: false, error: "superseded" }, 409);
  const a = new MyceliumAgent("127.0.0.1", 1, 1000);
  await expect(a.consistentSet("k", Buffer.from("v"))).rejects.toThrow(/409/);
});
