/** An SDK and a node of another generation: refused before the first call, naming both; silence is no mismatch. */
import { readFileSync } from "fs";
import { createServer, type Server } from "http";
import { type AddressInfo } from "net";
import { join } from "path";
import { A2aClient, API, IncompatibleNodeError, McpClient, MyceliumAgent, TupleSpace, VERSION } from "../src/index";
import { resetLooks } from "../src/version";

const NODE = { status: "ok", node_id: "127.0.0.1:7946" };
type Answer = { status: number; body: unknown };
let health: Answer;
let guarantees: Answer;
let seen: string[] = [];
let agents = new Set<string | undefined>();
let server: Server;
let port = 0;
/** `/health` is cut off while it is read. */
let cut = false;

afterEach(async () => {
  server.closeAllConnections?.();
  await new Promise((ok) => server.close(ok));
});
beforeEach(async () => {
  delete process.env.MYCELIUM_GATEWAY_TOKEN;
  health = { status: 200, body: { ...NODE, api: 3 } };
  guarantees = { status: 403, body: {} };
  seen = [];
  cut = false;
  agents = new Set();
  server = createServer((req, res) => {
    const path = (req.url ?? "").split("?")[0];
    seen.push(path);
    agents.add(req.headers["user-agent"]);
    if (cut && path === "/health") return void req.socket.destroy();
    const a = path === "/health" ? health : path === "/gateway/guarantees" ? guarantees : { status: 200, body: { ok: true, keys: ["k"], id: "1.1", result: {} } };
    req.resume();
    res.writeHead(a.status, { "content-type": "application/json" });
    res.end(typeof a.body === "string" ? a.body : JSON.stringify(a.body));
  });
  await new Promise<void>((ok) => server.listen(0, "127.0.0.1", ok));
  port = (server.address() as AddressInfo).port;
});

test("a node of this API is asked once", async () => {
  const agent = new MyceliumAgent("127.0.0.1", port);
  await agent.keys("");
  await agent.keys("");
  expect(seen).toEqual(["/health", "/gateway/kv/keys", "/gateway/kv/keys"]);
  expect([...agents]).toEqual([`mycelium-ts/${VERSION}`]);
});

test.each([
  [NODE, { status: 200, body: { version: "2.46.0" } }, "2.46.0"],
  [NODE, { status: 403, body: {} }, null],
  [{ ...NODE, api: 4 }, { status: 200, body: { version: "4.0.0" } }, "API 4"],
  [{ ...NODE, api: 2 }, { status: 200, body: { version: "3.0.0" } }, "API 2"],
])("another generation is refused and nothing is sent: health %j, guarantees %j", async (body, report, named) => {
  health = { status: 200, body };
  guarantees = report;
  const agent = new MyceliumAgent("127.0.0.1", port);
  const base = `http://127.0.0.1:${port}`;
  const calls: Array<() => Promise<unknown>> = [
    () => agent.keys(""),
    () => agent.set("k", Buffer.from("v")),
    () => agent.shardFor("a", "b", "k"),
    () => agent.federation().partners(),
    () => new TupleSpace("127.0.0.1", port, "ns").depth(),
    () => new A2aClient(base).send("a/b", "hi"),
    () => new McpClient(base).callTool("t", {}),
    () => agent.onSignal("k").next(),
  ];
  for (const call of calls) {
    const e = await call().then(() => undefined, (e: unknown) => e);
    expect(e).toBeInstanceOf(IncompatibleNodeError);
    expect((e as IncompatibleNodeError).nodeVersion).toBe(named);
    expect((e as Error).message).toContain(VERSION);
    expect((e as Error).message).toContain(named ?? "older than 3.0");
  }
  expect(seen.filter((p) => p !== "/health" && p !== "/gateway/guarantees")).toEqual([]);
  expect((await agent.health()).node_id).toBe(NODE.node_id);
  health = { status: 200, body: { ...NODE, api: 3 } };
  await agent.keys("");
});

test("a node that names its version alone is taken", async () => {
  health = { status: 200, body: NODE };
  guarantees = { status: 200, body: { version: "3.0.0" } };
  await new MyceliumAgent("127.0.0.1", port).keys("");
});

test.each([[404, {}], [502, "<html>"], [200, "<html>login"], [200, { status: "ok" }], [200, [1]]])(
  "a health that cannot be read is no mismatch: %j %j", async (status, body) => {
    health = { status, body };
    const agent = new MyceliumAgent("127.0.0.1", port);
    await agent.keys("");
    await agent.keys("");
    expect(seen.filter((p) => p === "/health")).toHaveLength(1);
  });

test("one look serves every handle on an address", async () => {
  for (let i = 0; i < 3; i++) await new MyceliumAgent("127.0.0.1", port).keys("");
  expect(seen.filter((p) => p === "/health")).toHaveLength(1);
});

test("a health that is cut off is asked again, and not at every call", async () => {
  cut = true;
  const agent = new MyceliumAgent("127.0.0.1", port);
  for (let i = 0; i < 3; i++) await agent.keys("");
  expect(seen.filter((p) => p === "/health")).toHaveLength(1);
  resetLooks(false, 0);
  await agent.keys("");
  cut = false;
  health = { status: 200, body: { ...NODE, api: 4 } };
  await expect(agent.keys("")).rejects.toBeInstanceOf(IncompatibleNodeError);
});

test("a node replaced behind an address is asked after a failed connection", async () => {
  resetLooks(false, 0);
  const agent = new MyceliumAgent("127.0.0.1", port);
  await agent.keys("");
  const listener = server.listeners("request")[0] as Parameters<typeof createServer>[1];
  server.closeAllConnections();
  await new Promise((ok) => server.close(ok));
  await expect(agent.keys("")).rejects.toThrow();
  health = { status: 200, body: { ...NODE, api: 4 } };
  server = createServer(listener!);
  await new Promise<void>((ok) => server.listen(port, "127.0.0.1", ok));
  await expect(agent.keys("")).rejects.toBeInstanceOf(IncompatibleNodeError);
  await expect(agent.onSignal("k").next()).rejects.toBeInstanceOf(IncompatibleNodeError);
});

test("a node that is not there gives the call's own error, and is asked again", async () => {
  const agent = new MyceliumAgent("127.0.0.1", 1);
  await expect(agent.keys("")).rejects.not.toBeInstanceOf(IncompatibleNodeError);
});

test("the version is the package's", () => {
  expect(JSON.parse(readFileSync(join(__dirname, "../package.json"), "utf8")).version).toBe(VERSION);
  expect(API).toBe(3);
});
