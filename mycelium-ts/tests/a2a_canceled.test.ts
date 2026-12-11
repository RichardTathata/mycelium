/**
 * Engineering review ER26: a cancelled task is reported as cancelled, not as an empty answer, and the stream's
 * pre-0.2 "cancel not recorded" event (no `status`) ends the stream. No node: fetch is replaced.
 */
import { A2aClient, A2aError, TaskCanceledError } from "../src/a2a";

let reply: () => Response;
const realFetch = globalThis.fetch;
beforeAll(() => {
  globalThis.fetch = (async () => reply()) as typeof fetch;
});
afterAll(() => { globalThis.fetch = realFetch; });

const json = (v: unknown) => new Response(JSON.stringify(v), { status: 200, headers: { "content-type": "application/json" } });
const sse = (events: unknown[]) =>
  new Response(events.map((e) => `event: task_status_update\ndata: ${JSON.stringify(e)}\n\n`).join(""), {
    status: 200,
    headers: { "content-type": "text/event-stream" },
  });

test("a cancelled send rejects with TaskCanceledError, not an empty answer", async () => {
  reply = () => json({ jsonrpc: "2.0", id: 1, result: { id: "t-1", status: { state: "canceled" } } });
  const client = new A2aClient("http://127.0.0.1:8300");
  const sent = client.send("depot/dispatch", "go");
  await expect(sent).rejects.toBeInstanceOf(TaskCanceledError);
  await expect(client.send("depot/dispatch", "go")).rejects.toBeInstanceOf(A2aError);
  await expect(client.send("depot/dispatch", "go")).rejects.toMatchObject({ taskId: "t-1", code: 0 });
});

test("a completed send with no text is still an empty answer", async () => {
  reply = () => json({ jsonrpc: "2.0", id: 1, result: { id: "t-2", status: { state: "completed" }, artifacts: [] } });
  await expect(new A2aClient("http://127.0.0.1:8300").send("depot/dispatch", "go")).resolves.toBe("");
});

test("the stream ends at the event that claims no state (a cancel not recorded)", async () => {
  reply = () => sse([
    { id: "t-3", status: { state: "submitted" } },
    { id: "t-3", error: "cancel_not_recorded", detail: "a cancel of this task began and was not recorded" },
    { id: "t-3", status: { state: "working" } },
  ]);
  const seen = [];
  for await (const e of new A2aClient("http://127.0.0.1:8300").stream("depot/dispatch", "go")) seen.push(e);
  expect(seen).toHaveLength(2);
  expect(seen[1].status).toBeUndefined();
  expect(seen[1].error).toBe("cancel_not_recorded");
});
