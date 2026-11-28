/**
 * Every request has a deadline, and a stream honours its caller's signal (ER27; the review's R8-03 and R8-05, with
 * the companion-client sibling the verification found). No node needed — `fetch` is stubbed.
 *
 * - **`shardFor` and the companion clients pass an `AbortSignal`.** Before ER27 `shardFor` and every `Blackboard`,
 *   `TupleSpace` (bar the two takes) and `Wiki` request called `fetch` with none, so a stalled gateway held the
 *   caller for ever; `MyceliumAgent`'s other verbs already passed `AbortSignal.timeout(timeout)`.
 * - **An SSE stream reads its signal before it asks and before each event it hands out.** A signal aborted before
 *   the stream started was never seen (the listener is added to an aborted signal, which does not fire again), so
 *   the request went ahead; and events parsed from one chunk were all yielded after an abort.
 */
import { Blackboard, MyceliumAgent, TupleSpace, Wiki, sseStream } from "../src/index";

const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });

type Seen = { url: string; signal: AbortSignal | null | undefined };
let seen: Seen[] = [];

function stub(reply: Record<string, unknown>): void {
  seen = [];
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    seen.push({ url: String(input), signal: init?.signal });
    return new Response(JSON.stringify(reply), { status: 200, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
}

/** A gateway that answers nothing: the request ends only when its signal aborts. */
function stall(): void {
  seen = [];
  globalThis.fetch = ((input: unknown, init?: RequestInit) => {
    seen.push({ url: String(input), signal: init?.signal });
    return new Promise<Response>((_resolve, reject) => {
      const s = init?.signal;
      if (!s) return; // never settles: the defect
      if (s.aborted) return reject(s.reason);
      s.addEventListener("abort", () => reject(s.reason), { once: true });
    });
  }) as typeof fetch;
}

const REPLY = {
  owner: "n1", id: 1, facts: [], claimed: false, available: 0, inflight: 0, next_id: 2, stages: [],
  page: null, hits: [], proposal: "p", section: "s", summary: { applied: 0, refused: 0, findings: [] },
};

const CALLS: Record<string, () => Promise<unknown>> = {
  "MyceliumAgent.shardFor": () => new MyceliumAgent("127.0.0.1", 1, 1000).shardFor("ns", "name", "k"),
  "Blackboard.post": () => new Blackboard("127.0.0.1", 1).post({ k: "v" }, new Uint8Array()),
  "Blackboard.read": () => new Blackboard("127.0.0.1", 1).read(),
  "Blackboard.claim": () => new Blackboard("127.0.0.1", 1).claim(),
  "Blackboard.ack": () => new Blackboard("127.0.0.1", 1).ack(1),
  "Blackboard.release": () => new Blackboard("127.0.0.1", 1).release(1),
  "Blackboard.depth": () => new Blackboard("127.0.0.1", 1).depth(),
  "TupleSpace.put": () => new TupleSpace("127.0.0.1", 1).put("s", new Uint8Array()),
  "TupleSpace.putKeyed": () => new TupleSpace("127.0.0.1", 1).putKeyed("s", "k", new Uint8Array()),
  "TupleSpace.complete": () => new TupleSpace("127.0.0.1", 1).complete(1, "s2", new Uint8Array()),
  "TupleSpace.ack": () => new TupleSpace("127.0.0.1", 1).ack(1),
  "TupleSpace.depth": () => new TupleSpace("127.0.0.1", 1).depth(),
  "Wiki.read": () => new Wiki("127.0.0.1", 1).read("p"),
  "Wiki.query": () => new Wiki("127.0.0.1", 1).query(),
  "Wiki.propose": () => new Wiki("127.0.0.1", 1).propose({ page: "p", body: "b" }),
  "Wiki.ingest": () => new Wiki("127.0.0.1", 1).ingest("batch/1"),
};

test.each(Object.keys(CALLS))("%s sends its request with an AbortSignal", async (verb) => {
  stub(REPLY);
  await CALLS[verb]();
  expect(seen).toHaveLength(1);
  expect(seen[0].signal).toBeInstanceOf(AbortSignal);
});

test("shardFor against a gateway that never answers rejects at the agent's timeout", async () => {
  stall();
  const t0 = Date.now();
  await expect(new MyceliumAgent("127.0.0.1", 1, 50).shardFor("ns", "name", "k")).rejects.toThrow();
  expect(Date.now() - t0).toBeLessThan(5_000);
});

test("a companion client's timeout is its option, 30 s by default", async () => {
  stall();
  await expect(new Blackboard("127.0.0.1", 1, "board", { timeoutMs: 50 } as never).depth()).rejects.toThrow();
  await expect(new TupleSpace("127.0.0.1", 1, "pipeline", { timeoutMs: 50 } as never).depth()).rejects.toThrow();
  await expect(new Wiki("127.0.0.1", 1, "wiki", { timeoutMs: 50 } as never).read("p")).rejects.toThrow();
});

// ── The SSE reader and its caller's signal ─────────────────────────────────────

/** An SSE body that sends `chunks` and then stays open; `fetched` counts the requests made. */
function sse(chunks: string[]): { fetched: () => number } {
  let n = 0;
  globalThis.fetch = (async (_input: unknown, init?: RequestInit) => {
    n += 1;
    const enc = new TextEncoder();
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        for (const ch of chunks) c.enqueue(enc.encode(ch));
        init?.signal?.addEventListener("abort", () => c.error(init.signal!.reason), { once: true });
      },
    });
    return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
  }) as typeof fetch;
  return { fetched: () => n };
}

test("a signal aborted before the stream starts: no request is made and the stream ends", async () => {
  const f = sse(["data: 1\n\n"]);
  const abort = new AbortController();
  abort.abort();
  const got: unknown[] = [];
  for await (const ev of sseStream("http://127.0.0.1:1/x", JSON.parse, { signal: abort.signal })) got.push(ev);
  expect(got).toEqual([]);
  expect(f.fetched()).toBe(0);
});

test("an abort while events from one chunk are buffered: none of the rest is handed out, the stream ends", async () => {
  sse(["data: 1\n\ndata: 2\n\ndata: 3\n\n"]);
  const abort = new AbortController();
  const got: unknown[] = [];
  for await (const ev of sseStream("http://127.0.0.1:1/x", JSON.parse, { signal: abort.signal })) {
    got.push(ev);
    abort.abort();
  }
  expect(got).toEqual([1]);
});

test("an abort while the reader waits on the connection ends the stream, as the signal's doc says", async () => {
  sse(["data: 1\n\n"]);
  const abort = new AbortController();
  const got: unknown[] = [];
  const done = (async () => {
    for await (const ev of sseStream("http://127.0.0.1:1/x", JSON.parse, { signal: abort.signal })) got.push(ev);
  })();
  await new Promise((r) => setTimeout(r, 20));
  abort.abort();
  await expect(done).resolves.toBeUndefined();
  expect(got).toEqual([1]);
});

test("a schedule worker whose signal is already aborted is never made a candidate", async () => {
  const f = sse(["event: run\ndata: {}\n\n"]);
  const abort = new AbortController();
  abort.abort();
  const runs: unknown[] = [];
  await new MyceliumAgent("127.0.0.1", 1, 1000).runSchedule(
    { id: "s", periodSecs: 60, holders: { ns: "n", name: "m" } } as never,
    (run) => void runs.push(run),
    { signal: abort.signal },
  );
  expect(runs).toEqual([]);
  expect(f.fetched()).toBe(0);
});
