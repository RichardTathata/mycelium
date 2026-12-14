/**
 * Providing an MCP tool through the gateway (#974). No node needed: `fetch` is stubbed with what a node sends on
 * `POST /gateway/mcp/provide` and answers on `POST /gateway/mcp/provide/respond`, and records what was sent.
 *
 * - `serveTool` opens the stream with a JSON body — the name, the schema, the description and `stops_on_cancel` (not
 *   the URL: #974's review) — yields each `call` event as a `ToolCall`, skips `provided` and `withdrawn`, and a
 *   `cancel` event marks the call it names.
 * - A refused stream throws its typed error: `409` `ToolNameHeldError`, `403` `ToolProvideForbiddenError` naming the
 *   scope, `400`, `413` and `429` `ToolProvideRefusedError`.
 * - `respondTool` sends `{call_id, result}` or `{call_id, error}`; `404 unknown_call` throws `UnknownToolCallError`,
 *   `403 not_your_stream` `ToolProvideForbiddenError`.
 */
import {
  MyceliumAgent,
  ToolNameHeldError,
  ToolNameSettlingError,
  ToolProtocolError,
  ToolWithdrawnError,
  ToolProvideForbiddenError,
  ToolProvideRefusedError,
  UnknownToolCallError,
} from "../src/index";
import type { ToolCall } from "../src/index";

const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });

const CALL = { call_id: "0".repeat(31) + "a", tool: "lookup", principal: "anonymous", carried_mandate: null, arguments: { q: "moss" } };
const CANCEL = { call_id: CALL.call_id, reason: "cancelled", message: "the call was cancelled" };

let broken = false;
let brokenAtOnce = false;
let badCall: string | null = null;
let last: [string, unknown] | null = ["withdrawn", { tool: "lookup", reason: "taken_over", message: "taken over" }];
let seen: Array<{ url: string; method: string; body: Record<string, unknown> }> = [];

function stub(open: { status: number; body?: unknown } = { status: 200 }, respond: { status: number; body: unknown } = { status: 200, body: { ok: true } }, end: [string, unknown] | null = ["withdrawn", { tool: "lookup", reason: "taken_over", message: "taken over" }]): void {
  seen = [];
  last = end;
  broken = false;
  brokenAtOnce = false;
  badCall = null;
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const url = String(input instanceof URL ? input.toString() : input);
    let body: Record<string, unknown> = {};
    try { body = JSON.parse(String(init?.body ?? "{}")); } catch { /* not JSON */ }
    const method = init?.method ?? "GET";
    seen.push({ url, method, body });
    const json = (status: number, b: unknown) => new Response(JSON.stringify(b), { status, headers: { "content-type": "application/json" } });
    if (new URL(url).pathname === "/gateway/mcp/provide") {
      if (open.status !== 200) return json(open.status, open.body ?? {});
      const enc = new TextEncoder();
      const frame = (event: string, data: unknown) => enc.encode(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
      const stream = new ReadableStream<Uint8Array>({
        start(c) {
          if (badCall !== null) {
            c.enqueue(enc.encode(`event: call\ndata: ${badCall}\n\n`));
            c.close();
            return;
          }
          if (brokenAtOnce) {
            setTimeout(() => c.error(new TypeError("terminated")), 20);
            return;
          }
          c.enqueue(frame("provided", { tool: "lookup", node: "127.0.0.1:7000" }));
          c.enqueue(frame("call", CALL));
          c.enqueue(frame("cancel", CANCEL));
          if (broken) {
            // After the queued events are read: an error, not a close.
            setTimeout(() => c.error(new TypeError("terminated")), 50);
            return;
          }
          if (last) c.enqueue(frame(last[0], last[1]));
          c.close();
        },
      });
      return new Response(stream, { status: 200, headers: { "content-type": "text/event-stream" } });
    }
    return json(respond.status, respond.body);
  }) as typeof fetch;
}

const opened = () => seen.find((s) => new URL(s.url).pathname === "/gateway/mcp/provide")!;
const aCall = (): ToolCall => ({ callId: CALL.call_id, tool: "lookup", principal: "anonymous", carriedMandate: null, arguments: {}, cancelled: false });

test("serveTool opens the stream with its declaration, yields the call, and a cancel marks it", async () => {
  stub();
  const agent = new MyceliumAgent("127.0.0.1", 1);
  const schema = { type: "object", properties: { q: { type: "string" } } };
  const calls: ToolCall[] = [];
  await expect((async () => {
    for await (const c of agent.serveTool("lookup", { schema, description: "Look a thing up", stopsOnCancel: true })) calls.push(c);
  })()).rejects.toBeInstanceOf(ToolWithdrawnError);
  expect(calls.map((c) => c.callId)).toEqual([CALL.call_id]);
  expect([calls[0].tool, calls[0].principal, calls[0].arguments, calls[0].carriedMandate]).toEqual(["lookup", "anonymous", { q: "moss" }, null]);
  expect([calls[0].cancelled, calls[0].cancelReason]).toEqual([true, "cancelled"]);
  const o = opened();
  expect(o.method).toBe("POST");
  expect(new URL(o.url).search).toBe("");
  expect(o.body).toEqual({ name: "lookup", schema, description: "Look a thing up", stops_on_cancel: true });
});

test("an undeclared stream sends no stops_on_cancel and a default schema", async () => {
  stub();
  await expect((async () => {
    for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* drain */ }
  })()).rejects.toBeInstanceOf(ToolWithdrawnError);
  expect(opened().body).toEqual({ name: "lookup", schema: { type: "object" } });
});

test.each([
  [409, { error: "tool_name_held", detail: "held" }, ToolNameHeldError],
  [409, { error: "tool_name_settling", detail: "retry" }, ToolNameSettlingError],
  [400, { error: "invalid_tool_name", detail: "bad" }, ToolProvideRefusedError],
  [413, { error: "request_too_large", detail: "too big" }, ToolProvideRefusedError],
  [429, { error: "too_many_provided_tools", detail: "a cap" }, ToolProvideRefusedError],
  [403, { error: "insufficient scope", required_scope: "mcp:provide" }, ToolProvideForbiddenError],
])("a refused stream (%p, %j) throws its typed error", async (status, body, raised) => {
  stub({ status, body });
  const read = async () => { for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* drain */ } };
  const err = await read().then(() => undefined, (e: unknown) => e);
  expect(err).toBeInstanceOf(raised);
  if (status === 403) expect((err as ToolProvideForbiddenError).requiredScope).toBe("mcp:provide");
  else expect((err as ToolProvideRefusedError).status).toBe(status);
});

test("respondTool sends the result or the error", async () => {
  stub();
  const agent = new MyceliumAgent("127.0.0.1", 1);
  await agent.respondTool(aCall(), { found: true });
  await agent.respondTool(aCall(), undefined, "nothing found");
  const posts = seen.map((s) => [new URL(s.url).pathname, s.body]);
  expect(posts).toEqual([
    ["/gateway/mcp/provide/respond", { call_id: CALL.call_id, result: { found: true } }],
    ["/gateway/mcp/provide/respond", { call_id: CALL.call_id, error: "nothing found" }],
  ]);
});

test.each([
  [404, { error: "unknown_call", detail: "gone" }, UnknownToolCallError],
  [403, { error: "not_your_stream", detail: "another principal's" }, ToolProvideForbiddenError],
])("a refused answer (%p) throws its typed error", async (status, body, raised) => {
  stub({ status: 200 }, { status, body });
  const err = await new MyceliumAgent("127.0.0.1", 1).respondTool(aCall(), "late").then(() => undefined, (e: unknown) => e);
  expect(err).toBeInstanceOf(raised);
  if (status === 403) expect((err as ToolProvideForbiddenError).error).toBe("not_your_stream");
  else expect((err as UnknownToolCallError).callId).toBe(CALL.call_id);
});

test.each([
  [["withdrawn", { tool: "lookup", reason: "taken_over", message: "taken over" }], "taken_over"],
  [["withdrawn", { tool: "lookup", reason: "shutting_down", message: "shutting down" }], "shutting_down"],
  [null, "stream_ended"],
])("the stream's end throws its reason (%#)", async (end, reason) => {
  stub({ status: 200 }, { status: 200, body: { ok: true } }, end as [string, unknown] | null);
  const ids: string[] = [];
  const err = await (async () => {
    for await (const c of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) ids.push(c.callId);
  })().then(() => undefined, (e: unknown) => e);
  expect(ids).toEqual([CALL.call_id]);
  expect(err).toBeInstanceOf(ToolWithdrawnError);
  expect((err as ToolWithdrawnError).reason).toBe(reason);
});

test("an aborted signal ends the iteration without an error", async () => {
  stub({ status: 200 }, { status: 200, body: { ok: true } }, null);
  const ac = new AbortController();
  const ids: string[] = [];
  for await (const c of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup", { signal: ac.signal })) {
    ids.push(c.callId);
    ac.abort();
  }
  expect(ids).toEqual([CALL.call_id]);
});

test("a connection that breaks mid-stream throws stream_ended, its cause the read error", async () => {
  stub();
  broken = true;
  const ids: string[] = [];
  const err = await (async () => {
    for await (const c of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) ids.push(c.callId);
  })().then(() => undefined, (e: unknown) => e);
  expect(ids).toEqual([CALL.call_id]);
  expect(err).toBeInstanceOf(ToolWithdrawnError);
  expect((err as ToolWithdrawnError).reason).toBe("stream_ended");
  expect((err as Error & { cause?: unknown }).cause).toBeInstanceOf(TypeError);
});

test.each([
  [429, "provide_rate_limited", true],
  [409, "tool_name_settling", true],
  [429, "too_many_provided_tools", false],
  [409, "tool_name_held", false],
])("a refusal (%p %s) says whether it is retryable", async (status, error, retryable) => {
  stub({ status, body: { error, detail: "d" } });
  const err = await (async () => {
    for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* drain */ }
  })().then(() => undefined, (e: unknown) => e);
  expect(err).toBeInstanceOf(ToolProvideRefusedError);
  expect((err as ToolProvideRefusedError).retryable).toBe(retryable);
});

test("a connection that breaks after the 200 but before any event throws stream_ended", async () => {
  stub();
  brokenAtOnce = true;
  const err = await (async () => {
    for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* none */ }
  })().then(() => undefined, (e: unknown) => e);
  expect(err).toBeInstanceOf(ToolWithdrawnError);
  expect((err as ToolWithdrawnError).reason).toBe("stream_ended");
});

test("a request that fails before any answer is the request's own error, not stream_ended", async () => {
  globalThis.fetch = (async () => { throw new TypeError("fetch failed"); }) as typeof fetch;
  const err = await (async () => {
    for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* none */ }
  })().then(() => undefined, (e: unknown) => e);
  expect(err).toBeInstanceOf(TypeError);
  expect(err).not.toBeInstanceOf(ToolWithdrawnError);
});

test.each([["not json"], ["[1]"], [JSON.stringify({ call_id: "x" })]])(
  "a malformed call event (%s) throws a typed protocol error, not skipped", async (data) => {
    stub();
    badCall = data;
    const err = await (async () => {
      for await (const _ of new MyceliumAgent("127.0.0.1", 1).serveTool("lookup")) { /* none */ }
    })().then(() => undefined, (e: unknown) => e);
    expect(err).toBeInstanceOf(ToolProtocolError);
    expect((err as ToolProtocolError).event).toBe("call");
  },
);
