/** The loop that keeps a log group's worker going, run as the README and `subscribeLogGroup` print it. */

import { readFileSync } from "fs";
import { createServer, Server, ServerResponse } from "http";
import { AddressInfo } from "net";
import { join } from "path";
import { ScriptTarget, transpile } from "typescript";
import { LogEntry, MyceliumAgent } from "../src";

const LOOP = /#### `subscribeLogGroup.*?```ts\n(.*?)```/s.exec(readFileSync(join(__dirname, "../README.md"), "utf8"))![1];
const AsyncFunction = Object.getPrototypeOf(async () => undefined).constructor;

let server: Server | undefined;
afterEach(() => { server?.closeAllConnections(); server?.close(); });

type Answer = (res: ServerResponse) => void;
const entry = (hlc: number) => `data: {"hlc": ${hlc}, "value_b64": "eA=="}\n\n`;
const open = (res: ServerResponse) => res.writeHead(200, { "content-type": "text/event-stream" });
const ended = (hlc: number): Answer => (res) => { open(res).end(entry(hlc)); };
const cut = (hlc: number): Answer => (res) => { open(res).write(entry(hlc), () => setTimeout(() => res.destroy(), 50)); };

/** The loop against a gateway that gives each request the next of `answers`; it stops at the pause after the last. */
async function run(answers: Answer[], handle: (e: LogEntry) => Promise<void>): Promise<{ asked: number; error: unknown }> {
  let asked = 0, paused = 0;
  const enough = new Error("enough");
  server = createServer((_req, res) => answers[Math.min(asked++, answers.length - 1)](res));
  await new Promise<void>((up) => server!.listen(0, "127.0.0.1", up));
  const agent = new MyceliumAgent("127.0.0.1", (server.address() as AddressInfo).port);
  const pause = (go: () => void) => { if (++paused === answers.length) throw enough; go(); };
  const error = await new AsyncFunction("agent", "handle", "setTimeout", transpile(LOOP, { target: ScriptTarget.ES2022 }))(agent, handle, pause).then(() => undefined, (e: unknown) => e);
  return { asked, error: error === enough ? undefined : error };
}

test("it subscribes again after an end and after a connection that failed", async () => {
  const seen: bigint[] = [];
  const { asked, error } = await run([ended(1), cut(2), ended(3)], async (e) => { seen.push(e.hlc); });
  expect([asked, error, seen]).toEqual([3, undefined, [1n, 2n, 3n]]);
});

test("a refusal leaves the loop", async () => {
  const { asked, error } = await run([(res) => { res.writeHead(401).end(); }, ended(1)], async () => undefined);
  expect(asked).toBe(1);
  expect(String(error)).toContain("401");
});

test("a page in place of the stream leaves the loop", async () => {
  const page: Answer = (res) => { res.writeHead(200, { "content-type": "text/html" }).end("login"); };
  const { asked, error } = await run([page, page], async () => undefined);
  expect(asked).toBe(1);
  expect(String(error)).toContain("text/html");
});

test.each([["Error", new Error("no")], ["TypeError", new TypeError("the handler's own")]] as const)("the handler's error leaves the loop: %s", async (_name, thrown) => {
  const { asked, error } = await run([ended(1), ended(2)], async () => { throw thrown; });
  expect(asked).toBe(1);
  expect(error).toBe(thrown);
});

test("the doc comment prints the same loop", () => {
  const source = readFileSync(join(__dirname, "../src/agent.ts"), "utf8").replace(/^ {3}\* ?/gm, "");
  expect(source).toContain(LOOP.trim());
});
