/** Numbers beyond 2^53 in a tool call: exact both ways, for the caller and for the tool. No node: fetch is replaced. */
import { McpClient, MyceliumAgent } from "../src/index";
import { answer, type EveAgent } from "../src/eve";

const BIG = "12345678901234567890";
const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });
let sent = "";
function answers(body: string, type = "application/json"): void {
  globalThis.fetch = (async (_: unknown, init?: RequestInit) => {
    sent = String(init?.body ?? "");
    return new Response(body, { headers: { "content-type": type } });
  }) as typeof fetch;
}

test("a tool is handed the number it was called with", async () => {
  answers(`event: provided\ndata: {}\n\nevent: call\ndata: {"call_id":"c","tool":"t","principal":"p","arguments":{"account":${BIG},"n":7}}\n\n`, "text/event-stream");
  for await (const call of new MyceliumAgent("gw").serveTool("t")) {
    expect(call.arguments).toEqual({ account: BIG, n: 7 });
    break;
  }
});

test("a caller reads the number the tool answered, and sends the one it has", async () => {
  answers(`{"jsonrpc":"2.0","id":1,"result":{"structuredContent":{"account":${BIG},"n":7}}}`);
  const client = new McpClient("http://gw");
  expect(await client.callTool("t", { account: BigInt(BIG) })).toEqual({ structuredContent: { account: BIG, n: 7 } });
  expect(sent).toContain(`"arguments":{"account":${BIG}}`);
  await client.requestGrant("t", { account: BigInt(BIG) });
  expect(sent).toContain(`"arguments":{"account":${BIG}}`);
});

test("a tool of an Eve agent is handed it too", async () => {
  let got: unknown;
  const agent = { name: "a", eveVersion: "1", tools: [{ name: "t", description: "", inputSchema: {}, call: async (args: unknown) => { got = args; return "ok"; } }] };
  await answer(agent as unknown as EveAgent, `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"t","arguments":{"account":${BIG}}}}`);
  expect(got).toEqual({ account: BIG });
});

test("a text that looks like the writer's own mark stays a text", async () => {
  answers('{"jsonrpc":"2.0","id":1,"result":{}}');
  const args = { a: "\u0000bigint:5", b: "bigint:5", c: 5n, d: [-7n, "7"] };
  await new McpClient("http://gw").callTool("t", args);
  expect(JSON.parse(sent).params.arguments).toEqual({ a: "\u0000bigint:5", b: "bigint:5", c: 5, d: [-7, "7"] });
});

test("an answer that does not say whether a key was found is an error, and never an absent key", async () => {
  answers('{"status":"a proxy\'s own page"}');
  const agent = new MyceliumAgent("gw");
  await expect(agent.get("k")).rejects.toThrow("does not say");
  await expect(agent.consistentGet("k")).rejects.toThrow("does not say");
});
