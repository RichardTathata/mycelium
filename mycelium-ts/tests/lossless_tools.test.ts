/** Numbers beyond 2^53 in a tool call: exact both ways, for the caller and for the tool. No node: fetch is replaced. */
import { McpClient, MyceliumAgent } from "../src/index";
import { answer, type EveAgent } from "../src/eve";
import { stringifyLossless } from "../src/json";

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

test("a long text costs no more than its length, and no mark is ever sent", () => {
  const long = "x".repeat(100_000) + "bigint:5";
  const start = Date.now();
  expect(stringifyLossless({ long })).toBe(JSON.stringify({ long }));
  expect(stringifyLossless({ long, n: -5n, more: [7n, "7", { [long]: 2n ** 64n }], end: '"' }))
    .toBe(`{"long":"${long}","n":-5,"more":[7,"7",{"${long}":18446744073709551616}],"end":"\\""}`);
  expect(Date.now() - start).toBeLessThan(1_000);
});

test("a mark that stands in a text is drawn again", () => {
  const draws = [0.1, 0.1, 0.1, 0.1, 0.7, 0.3, 0.9, 0.6, 0.8];
  const first = draws.slice(0, 4).map((d) => d.toString(36).slice(2)).join("").slice(0, 24);
  const random = jest.spyOn(Math, "random").mockImplementation(() => draws.shift() ?? 0.123456789);
  try {
    expect(stringifyLossless({ text: first + "5", n: 5n })).toBe(`{"text":"${first}5","n":5}`);
    expect(random.mock.calls.length).toBeGreaterThan(Math.ceil(24 / (0.1).toString(36).slice(2).length));
  } finally {
    random.mockRestore();
  }
});

test("an answer that does not say whether a key was found is an error, and never an absent key", async () => {
  answers('{"status":"a proxy\'s own page"}');
  const agent = new MyceliumAgent("gw");
  await expect(agent.get("k")).rejects.toThrow("does not say");
  await expect(agent.consistentGet("k")).rejects.toThrow("does not say");
});
