/**
 * A refusal by the tuple or board gateway shows the reason the node gave, its limit included. No node needed: `fetch`
 * is replaced.
 */
import { Blackboard } from "../src/blackboard";
import { TupleSpace } from "../src/tuple";

const REASON = "payload of 11534336 bytes does not fit a frame; the limit here is 10420196";
const x = new Uint8Array([1]);

const calls: Array<[string, () => Promise<unknown>]> = [
  ["put", () => new TupleSpace("127.0.0.1", 1).put("s", x)],
  ["putKeyed", () => new TupleSpace("127.0.0.1", 1).putKeyed("s", "k", x)],
  ["complete", () => new TupleSpace("127.0.0.1", 1).complete("00000000000000000000000000000001.0", "s", x)],
  ["post", () => new Blackboard("127.0.0.1", 1).post({ k: "v" }, x)],
];

const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });
const answerWith = (body: string, status: number) => {
  globalThis.fetch = (async () => new Response(body, { status })) as typeof fetch;
};

test.each(calls)("%s shows the node's reason", async (_name, call) => {
  answerWith(JSON.stringify({ error: REASON }), 413);
  await expect(call()).rejects.toThrow(`413: ${REASON}`);
});

test("a body that is not the gateway's JSON is shown as it is", async () => {
  for (const body of ["length limit exceeded", JSON.stringify(["length limit exceeded"])]) {
    answerWith(body, 413);
    await expect(calls[0][1]()).rejects.toThrow("length limit exceeded");
  }
});

test("an empty body leaves the status", async () => {
  answerWith("", 502);
  await expect(calls[0][1]()).rejects.toThrow(/failed: 502$/);
});
