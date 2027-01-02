/**
 * The tuple space's and the blackboard's clients against a node that serves both.
 *
 *   cargo run --example companions_node --features gateway,compliance -- 9331 9332
 *   MYCELIUM_COMPANIONS_PORT=9332 npx jest tests/live/companions
 *
 * What only a node can show: that an id and a claim come back as the node reads them, and what it refuses. Skips itself without
 * MYCELIUM_COMPANIONS_PORT; with MYCELIUM_LIVE_REQUIRED set that is an error instead.
 */
import { randomUUID } from "crypto";
import { auditStands, Blackboard, BlackboardNotFoundError, MyceliumAgent, TupleNotFoundError, TupleSpace } from "../../src/index";

const PORT = process.env.MYCELIUM_COMPANIONS_PORT;
if (process.env.MYCELIUM_LIVE_REQUIRED && !PORT) {
  throw new Error("MYCELIUM_LIVE_REQUIRED is set but MYCELIUM_COMPANIONS_PORT is not: the live suite would skip");
}
const describeLive = PORT ? describe : describe.skip;
const bytes = (s: string) => new TextEncoder().encode(s);
const text = (b: Uint8Array) => new TextDecoder().decode(b);

describeLive("the companions on a node", () => {
  const space = new TupleSpace("127.0.0.1", Number(PORT), "live");
  const board = new Blackboard("127.0.0.1", Number(PORT), "live");

  test("an item keeps its id and goes up a hop", async () => {
    const [one, two] = [randomUUID(), randomUUID()];
    const put = await space.put(one, bytes("one"));
    expect(put).toMatch(/^[0-9a-f]{32}\.0$/);
    const [taken, payload] = await space.take(one, 5);
    expect([taken, text(payload)]).toEqual([put, "one"]);
    const after = await space.complete(put, two, bytes("two"));
    expect(after).toBe(put.replace(/0$/, "1"));
    await expect(space.ack(put)).rejects.toThrow(TupleNotFoundError);
    expect((await space.take(two, 5))[0]).toBe(after);
    expect((await space.depth(two))[two]).toEqual({ depth: 0, waiters: 0, inflight: 1 });
    await space.ack(after);
  });

  test("an item that no worker had is not finished", async () => {
    const stage = randomUUID();
    const put = await space.putKeyed(stage, "k", bytes("x"));
    await expect(space.ack(put)).rejects.toThrow(TupleNotFoundError);
    expect((await space.takeByKey(stage, "k", 5))[0]).toBe(put);
    await space.ack(put);
  });

  test("a claim acks a fact and its id does not", async () => {
    const kind = randomUUID();
    const fact = await board.post({ kind }, bytes("3.2 kWh"));
    expect(fact).toMatch(/^[0-9a-f]{32}$/);
    expect((await board.read({ kind })).map((f) => f[0])).toEqual([fact]);
    await expect(board.ack(`${fact}.1`)).rejects.toThrow(BlackboardNotFoundError); // made up: nobody has claimed it
    const claimed = await board.claim({ kind });
    if (!claimed) throw new Error("nothing was claimed");
    const [claim, attributes, payload] = claimed;
    expect([claim.startsWith(`${fact}.`), attributes, text(payload)]).toEqual([true, { kind }, "3.2 kWh"]);
    expect(await board.claim({ kind })).toBeNull();
    await expect(board.ack(fact)).rejects.toThrow("not the id of the fact");
    await board.release(claim);
    const again = await board.claim({ kind });
    expect(again?.[0].startsWith(`${fact}.`)).toBe(true);
    expect(again?.[0]).not.toBe(claim);
    await board.ack(again?.[0] ?? "");
    await expect(board.ack(again?.[0] ?? "")).rejects.toThrow(BlackboardNotFoundError);
    expect(await board.read({ kind })).toEqual([]);
  });

  test("a 2.x id is refused by name", async () => {
    const old = 1734000000000123 as unknown as string;
    for (const refused of [() => space.ack(old), () => board.ack(old), () => board.release(old)]) {
      await expect(refused()).rejects.toThrow("2.x");
    }
  });
});

describeLive("a node with an identity", () => {
  it("a request nobody made has no rows", async () => {
    expect(await new MyceliumAgent("127.0.0.1", Number(PORT)).grantsIssued("no-such-request")).toEqual([]);
  });

  it("the node's record stands on its current key", async () => {
    const answer = await new MyceliumAgent("127.0.0.1", Number(PORT)).audit({ limit: 100 });
    expect(answer.streams).toHaveLength(1);
    const [stream] = answer.streams;
    const record = stream.records.find((r) => r.principal === "node:companions" && r.target === "live")!;
    expect(auditStands(record)).toBe(true);
    expect([record.standing.basis, record.standing.key]).toEqual(["current_key", "current"]);
    expect(stream.standing).toEqual({ "attested:current_key": stream.count });
    expect(answer.refusals_not_recorded.presenters).toBe(0);
  });
});
