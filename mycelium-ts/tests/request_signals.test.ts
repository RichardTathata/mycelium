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
import { Blackboard, MyceliumAgent, PromptSkillClient, TupleSpace, Wiki, sseStream } from "../src/index";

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
  "Blackboard.ack": () => new Blackboard("127.0.0.1", 1).ack("00000000000000000000000000000001.1"),
  "Blackboard.release": () => new Blackboard("127.0.0.1", 1).release("00000000000000000000000000000001.1"),
  "Blackboard.depth": () => new Blackboard("127.0.0.1", 1).depth(),
  "TupleSpace.put": () => new TupleSpace("127.0.0.1", 1).put("s", new Uint8Array()),
  "TupleSpace.putKeyed": () => new TupleSpace("127.0.0.1", 1).putKeyed("s", "k", new Uint8Array()),
  "TupleSpace.complete": () => new TupleSpace("127.0.0.1", 1).complete("00000000000000000000000000000001.0", "s2", new Uint8Array()),
  "TupleSpace.ack": () => new TupleSpace("127.0.0.1", 1).ack("00000000000000000000000000000001.0"),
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

// ── review round 1 (ER27) ──────────────────────────────────────────────────────

test("PromptSkillClient.updatePrompt against a stalled gateway rejects at its timeout", async () => {
  // What declareEveAgent writes through: with no signal a stalled gateway held it for ever, and EveDeclareError
  // (which carries the unit's handle) was never thrown.
  stall();
  const c = new PromptSkillClient("127.0.0.1", 1, 50);
  const p = c.updatePrompt("a", "b", { system: "s", userTemplate: "{{input}}" } as never);
  const r = await Promise.race([
    p.then(() => "settled", () => "rejected"),
    new Promise((res) => setTimeout(() => res("still pending after 2s"), 2000)),
  ]);
  expect(r).toBe("rejected");
});

test.each(["list", "get", "delete"])("PromptSkillClient %s sends its request with an AbortSignal", async (verb) => {
  stub({ prompts: [], system: "s", user_template: "u" });
  const c = new PromptSkillClient("127.0.0.1", 1);
  if (verb === "list") await c.list();
  if (verb === "get") await c.get("a", "b");
  if (verb === "delete") await c.deletePrompt("a", "b");
  expect(seen[seen.length - 1].signal).toBeInstanceOf(AbortSignal);
});

test("an abort while a refused stream's body is read: the typed refusal or a quiet end, never a hang", async () => {
  // The abort listener was removed before `resp.text()`, so the caller's abort no longer reached a stalled
  // refusal body.
  const abort = new AbortController();
  globalThis.fetch = (async (_i: unknown, init?: RequestInit) => {
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        init?.signal?.addEventListener("abort", () => c.error(init.signal!.reason), { once: true });
        setTimeout(() => abort.abort(), 10);
      },
    });
    return new Response(body, { status: 409 });
  }) as typeof fetch;
  const outcome = await Promise.race([
    (async () => {
      try {
        for await (const _ of sseStream("http://x/y", JSON.parse, { signal: abort.signal, refusal: () => new Error("typed") })) { /* */ }
        return "ended";
      } catch (e) {
        return (e as Error).message;
      }
    })(),
    new Promise<string>((res) => setTimeout(() => res("hung"), 2000)),
  ]);
  expect(["ended", "typed"]).toContain(outcome);
});

test("a reset connection with no abort still throws (a pin)", async () => {
  const abort = new AbortController();
  globalThis.fetch = (async () => {
    const body = new ReadableStream<Uint8Array>({
      start(c) { c.enqueue(new TextEncoder().encode("data: 1\n\n")); setTimeout(() => c.error(new TypeError("terminated")), 10); },
    });
    return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
  }) as typeof fetch;
  const got: unknown[] = [];
  await expect((async () => { for await (const e of sseStream("http://x/y", JSON.parse, { signal: abort.signal })) got.push(e); })()).rejects.toThrow("terminated");
  expect(got).toEqual([1]);
});

type StreamCall = (a: MyceliumAgent, signal: AbortSignal) => AsyncGenerator<unknown>;
const CALLER_SIGNAL_STREAMS: Record<string, StreamCall> = {
  grantsStream: (a, signal) => (a.grantsStream as (o: unknown) => AsyncGenerator<unknown>)({ signal }),
  onSignal: (a, signal) => (a.onSignal as (k: string, o: unknown) => AsyncGenerator<unknown>)("k", { signal }),
  mailbox: (a, signal) => (a.mailbox as (k: string, o: unknown) => AsyncGenerator<unknown>)("k", { signal }),
  subscribeLog: (a, signal) => a.subscribeLog("s", { signal } as never),
  subscribeLogGroup: (a, signal) => (a.subscribeLogGroup as (s: string, g: string, o: unknown) => AsyncGenerator<unknown>)("s", "g", { signal }),
};

test.each(Object.keys(CALLER_SIGNAL_STREAMS))("%s takes the caller's signal: aborted first, it asks for nothing", async (verb) => {
  const f = sse(["data: {}\n\n"]);
  const abort = new AbortController();
  abort.abort();
  const got: unknown[] = [];
  for await (const ev of CALLER_SIGNAL_STREAMS[verb](new MyceliumAgent("127.0.0.1", 1, 1000), abort.signal)) got.push(ev);
  expect(got).toEqual([]);
  expect(f.fetched()).toBe(0);
});

// ── review round 2 (ER27) ──────────────────────────────────────────────────────

test("call() with a timeoutMs above the client's default is not cut at the default", async () => {
  // The gateway answers the LLM call after 300 ms; the client's default is 100 ms, the call's own 2 s. Round 1 put
  // the client's default on every request, so the call's own timeout never reached the HTTP deadline.
  globalThis.fetch = ((_i: unknown, init?: RequestInit) => new Promise<Response>((resolve, reject) => {
    const t = setTimeout(() => resolve(new Response(JSON.stringify({ output: "ok", provider: "p" }), { status: 200 })), 300);
    init?.signal?.addEventListener("abort", () => { clearTimeout(t); reject(init.signal!.reason); }, { once: true });
  })) as typeof fetch;
  const c = new PromptSkillClient("127.0.0.1", 1, 100);
  await expect(c.call("a", "b", "in", {}, 2_000)).resolves.toMatchObject({ output: "ok" });
});

test("call() against a stalled gateway still rejects, at its own timeout and the margin", async () => {
  stall();
  const c = new PromptSkillClient("127.0.0.1", 1, 60_000);
  const t0 = Date.now();
  await expect(c.call("a", "b", "in", {}, 10)).rejects.toThrow();
  expect(Date.now() - t0).toBeLessThan(10_000);
}, 15_000);
