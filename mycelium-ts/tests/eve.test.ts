/**
 * The Eve loader (adopter-surface Y6): the README's slot table is the loader's, every slot the loader does not load
 * is refused by name, and the tools are served as MCP answers. The directories are written per test under the OS
 * temp directory; tool and `agent.ts` modules are imported with jest's own `require` (ts-jest compiles them), so no
 * `eve` package is needed here — the real one runs in the `eve-fleet` CI job.
 */
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

import {
  EVE_PINNED_VERSION,
  EVE_SLOTS,
  EveRefusedError,
  answer,
  classifyEveDirectory,
  cronAsPeriod,
  declareEveAgent,
  eveUnitToml,
  installedEveVersion,
  loadEveAgent,
  runEveSchedules,
  scheduleIdProblem,
  serveEveTools,
  type EveAgent,
  type LoadOptions,
} from "../src/eve";
import * as eve from "../src/eve";

// A stand-in when the module predates the error, so the fail-first run reaches the behaviour instead of stopping at
// the import.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const EveDeclareError: any = (eve as any).EveDeclareError ?? class EveDeclareErrorMissing extends Error {};
type EveDeclareError = { unit: unknown; skills: unknown; failedSkill: string; cause: unknown; message: string };

const README = path.join(__dirname, "..", "..", "examples", "eve_weather", "README.md");

const dirs: string[] = [];
afterAll(() => {
  for (const d of dirs) fs.rmSync(d, { recursive: true, force: true });
});

/** A fresh `<tmp>/<project>/agent/` holding `files` (a path ending in `/` is a directory). */
function agentDir(files: Record<string, string>): string {
  const project = fs.mkdtempSync(path.join(os.tmpdir(), "eve-loader-"));
  dirs.push(project);
  const dir = path.join(project, "agent");
  fs.mkdirSync(dir);
  for (const [rel, body] of Object.entries(files)) {
    const at = path.join(dir, rel);
    if (rel.endsWith("/")) {
      fs.mkdirSync(at, { recursive: true });
    } else {
      fs.mkdirSync(path.dirname(at), { recursive: true });
      fs.writeFileSync(at, body);
    }
  }
  return dir;
}

/** Load with jest's `require` and the pinned version, unless a test overrides either. */
const opts = (more: LoadOptions = {}): LoadOptions => ({
  name: "weather",
  importModule: async (file) => require(file),
  resolveEveVersion: () => EVE_PINNED_VERSION,
  ...more,
});

/** A Standard Schema that states itself as JSON Schema: one required string field. */
const SCHEMA = `{
  "~standard": {
    version: 1,
    vendor: "test",
    validate: (v: any) => (v && typeof v.city === "string" ? { value: v } : { issues: [{ message: "expected string", path: ["city"] }] }),
    jsonSchema: { input: () => ({ type: "object", properties: { city: { type: "string" } }, required: ["city"] }) },
  },
}`;
const WEATHER_TOOL = `export default {
  description: "Get the current weather for a city.",
  inputSchema: ${SCHEMA},
  async execute(input: any) { return { city: input.city, condition: "Sunny", temperatureF: 72 }; },
};
`;
const WEATHER = {
  "instructions.md": "You are a weather-focused assistant.\n",
  "agent.ts": 'export default { model: "openai/gpt-5.4-mini" };\n',
  "tools/get_weather.ts": WEATHER_TOOL,
};

async function refusal(dir: string, more: LoadOptions = {}): Promise<EveRefusedError> {
  try {
    await loadEveAgent(dir, opts(more));
  } catch (e) {
    expect(e).toBeInstanceOf(EveRefusedError);
    return e as EveRefusedError;
  }
  throw new Error(`${dir} was loaded, not refused`);
}

test("the README's table is the loader's: every slot, its status and what it is on the fleet", () => {
  const rows = [...fs.readFileSync(README, "utf8").matchAll(/^\| `([^`]+)` \| ([a-z ]+) \| (.+) \|$/gm)].map((m) => ({
    slot: m[1],
    status: m[2],
    onTheFleet: m[3],
  }));
  expect(rows).toEqual(EVE_SLOTS.map((s) => ({ slot: s.slot, status: s.status, onTheFleet: s.onTheFleet })));
});

test("a directory holding every slot is named slot by slot, an unknown entry as unknown", () => {
  const files: Record<string, string> = { "notes/": "" };
  for (const s of EVE_SLOTS) files[s.slot] = s.slot.endsWith("/") ? "" : "x";
  const entries = classifyEveDirectory(agentDir(files));
  for (const s of EVE_SLOTS) {
    expect(entries.find((e) => e.entry === s.slot)?.status).toBe(s.status);
  }
  expect(entries.find((e) => e.entry === "notes/")?.status).toBe("unknown");
  expect(entries).toHaveLength(EVE_SLOTS.length + 1);
});

test("every slot the loader does not load is refused by name, never skipped", async () => {
  const refusedSlots = EVE_SLOTS.filter((s) => s.status !== "loaded");
  expect(refusedSlots.map((s) => s.slot)).toEqual(expect.arrayContaining(["sandbox/", "sandbox.ts", "hooks/", "subagents/"]));
  for (const s of refusedSlots) {
    const e = await refusal(agentDir({ ...WEATHER, [s.slot]: s.slot.endsWith("/") ? "" : "x" }));
    expect(e.refused.map((r) => r.entry)).toEqual([s.slot]);
    expect(e.refused[0].status).toBe(s.status);
    expect(e.message).toContain(s.slot);
  }
});

// ── schedules/ (adopter-surface Y12) ─────────────────────────────────────────

test("a cron that is a period and a phase is read as one, in UTC from the epoch", () => {
  const cases: [string, number, number][] = [
    ["* * * * *", 60, 0],
    ["*/5 * * * *", 300, 0],
    ["*/30 * * * *", 1800, 0],
    ["15 * * * *", 3600, 900],
    ["@hourly", 3600, 0],
    ["30 */6 * * *", 21_600, 1800],
    ["0 9 * * *", 86_400, 9 * 3600],
    ["@daily", 86_400, 0],
    ["0 0 * * 0", 604_800, 3 * 86_400],
    ["@weekly", 604_800, 3 * 86_400],
  ];
  for (const [cron, periodSecs, phaseSecs] of cases) {
    expect([cron, cronAsPeriod(cron)]).toEqual([cron, { periodSecs, phaseSecs }]);
  }
  // A weekly slot starts on the cron's own day and time: Monday 09:30 UTC.
  const monday = cronAsPeriod("30 9 * * 1") as { periodSecs: number; phaseSecs: number };
  const start = new Date((3 * monday.periodSecs + monday.phaseSecs) * 1000);
  expect([start.getUTCDay(), start.getUTCHours(), start.getUTCMinutes()]).toEqual([1, 9, 30]);
  expect(cronAsPeriod("0 9 * * 7")).toEqual(cronAsPeriod("0 9 * * 0"));
});

test("a cron that is not one period is refused, saying why", () => {
  const cases: [string, string][] = [
    ["0 9 * * 1-5", "day of the week"],
    ["0 9,17 * * *", "hour"],
    ["*/7 * * * *", "does not divide the hour"],
    ["0 */5 * * *", "does not divide the day"],
    ["0 0 1 * *", "calendar"],
    ["0 0 * 6 *", "calendar"],
    ["0-30 * * * *", "minute"],
    ["60 * * * *", "minute"],
    ["0 9 * *", "5-field"],
    ["@yearly", "5-field"],
  ];
  for (const [cron, why] of cases) {
    const got = cronAsPeriod(cron);
    expect([cron, "refused" in got]).toEqual([cron, true]);
    expect((got as { refused: string }).refused).toContain(why);
  }
});

test("schedules/ loads a Markdown and a module schedule as the fleet's [[schedule]] ids", async () => {
  const dir = agentDir({
    ...WEATHER,
    "schedules/daily.md": '---\ncron: "0 9 * * *"\n---\n\nSummarise the forecast.\n',
    "schedules/sweep.ts": 'export default { cron: "*/15 * * * *", async run() {} };\n',
    "schedules/sweep.test.ts": "x",
  });
  const agent = await loadEveAgent(dir, opts());
  expect(agent.schedules.map((sc) => [sc.id, sc.name, sc.periodSecs, sc.phaseSecs, sc.form])).toEqual([
    ["weather.daily", "daily", 86_400, 9 * 3600, "markdown"],
    ["weather.sweep", "sweep", 900, 0, "run"],
  ]);
  expect(agent.schedules[0].markdown).toBe("Summarise the forecast.\n");
});

test("a schedule the fleet cannot run is refused by name, every one in one error", async () => {
  const e = await refusal(agentDir({
    ...WEATHER,
    "schedules/weekdays.md": "---\ncron: 0 9 * * 1-5\n---\nGo.\n",
    "schedules/billing/": "",
    "schedules/.hidden.md": "---\ncron: 0 9 * * *\n---\n",
    "schedules/extra.md": "---\ncron: 0 9 * * *\ntimezone: Europe/London\n---\nGo.\n",
    "schedules/bare.md": "Go.\n",
    "schedules/notes.txt": "x",
    "schedules/twice.md": "---\ncron: 0 9 * * *\n---\nGo.\n",
    "schedules/twice.ts": 'export default { cron: "0 9 * * *", markdown: "Go." };\n',
  }));
  expect(e.refused.map((r) => r.entry).sort()).toEqual([
    "schedules/.hidden.md",
    "schedules/billing/",
    "schedules/notes.txt",
    "schedules/twice.md",
    "schedules/twice.ts",
  ]);
  // The classification refuses first; the files it takes are then read, and refused by name in their turn.
  const read = await refusal(agentDir({
    ...WEATHER,
    "schedules/weekdays.md": "---\ncron: 0 9 * * 1-5\n---\nGo.\n",
    "schedules/extra.md": "---\ncron: 0 9 * * *\ntimezone: Europe/London\n---\nGo.\n",
    "schedules/bare.md": "Go.\n",
    "schedules/both.ts": 'export default { cron: "0 9 * * *", markdown: "Go.", async run() {} };\n',
    "schedules/keyed.ts": 'export default { cron: "0 9 * * *", markdown: "Go.", name: "x" };\n',
    "schedules/Upper.md": "---\ncron: 0 9 * * *\n---\nGo.\n",
  }));
  const why = Object.fromEntries(read.refused.map((r) => [r.entry, r.reason]));
  expect(Object.keys(why).sort()).toEqual([
    "schedules/Upper.md", "schedules/bare.md", "schedules/both.ts", "schedules/extra.md", "schedules/keyed.ts", "schedules/weekdays.md",
  ]);
  expect(why["schedules/weekdays.md"]).toContain("not a period and a phase");
  expect(why["schedules/extra.md"]).toContain("`timezone`");
  expect(why["schedules/bare.md"]).toContain("frontmatter");
  expect(why["schedules/both.ts"]).toContain("exactly one of");
  expect(why["schedules/keyed.ts"]).toContain("`name`");
  expect(why["schedules/Upper.md"]).toContain("key segment");
});

test("runEveSchedules refuses a Markdown schedule it has nothing to run with, before opening a stream", async () => {
  const agent = await loadEveAgent(agentDir({ ...WEATHER, "schedules/daily.md": "---\ncron: 0 9 * * *\n---\nGo.\n" }), opts());
  const never = { runSchedule: () => { throw new Error("no stream should open"); } } as unknown as Parameters<typeof runEveSchedules>[1];
  await expect(runEveSchedules(agent, never)).rejects.toThrow(/schedules\/daily .*pass `onMarkdown`/);
});

test("an entry no slot names is refused as unknown, and every refusal is named in one error", async () => {
  const e = await refusal(agentDir({ ...WEATHER, "notes.md": "x", "hooks/": "" }));
  expect(e.refused.map((r) => [r.entry, r.status])).toEqual([
    ["hooks/", "does not map"],
    ["notes.md", "unknown"],
  ]);
});

test("another eve version, or none, is refused", async () => {
  const dir = agentDir(WEATHER);
  expect((await refusal(dir, { resolveEveVersion: () => "0.81.0" })).message).toContain(`reads eve ${EVE_PINNED_VERSION} only; 0.81.0 is installed`);
  expect((await refusal(dir, { resolveEveVersion: () => null })).message).toContain("none is installed");
});

test("the installed version is read from node_modules, upward from the directory", () => {
  const dir = agentDir(WEATHER);
  const manifest = path.join(dir, "..", "node_modules", "eve", "package.json");
  fs.mkdirSync(path.dirname(manifest), { recursive: true });
  fs.writeFileSync(manifest, JSON.stringify({ name: "eve", version: "0.80.0" }));
  expect(installedEveVersion(path.join(dir, "tools"))).toBe("0.80.0");
});

test("instructions.md is required on the root", async () => {
  const { "instructions.md": _, ...rest } = WEATHER;
  expect((await refusal(agentDir(rest))).refused[0].entry).toBe("instructions.md");
});

test("agent.ts: the model string is read; any other key is refused by name", async () => {
  expect((await loadEveAgent(agentDir(WEATHER), opts())).model).toBe("openai/gpt-5.4-mini");
  const e = await refusal(agentDir({ ...WEATHER, "agent.ts": 'export default { model: "m", reasoning: "high" };\n' }));
  expect(e.refused.map((r) => r.entry)).toEqual(["agent.ts: reasoning"]);
});

test("a tool that does not map, or carries what the fleet does not translate, is refused naming its file", async () => {
  const cases: [string, string, string][] = [
    ["workflow", `export default { description: "d", inputSchema: ${SCHEMA}, async task() { return 1; } };`, "does not map"],
    ["approve", `export default { description: "d", inputSchema: ${SCHEMA}, approval: "always", async execute() { return 1; } };`, "requires_grant"],
    ["disabled", `export default { kind: "eve:disabled-tool" };`, "removes a framework default"],
    ["no_execute", `export default { description: "d", inputSchema: ${SCHEMA} };`, "no `execute`"],
    ["labelled", `export default { description: "d", inputSchema: ${SCHEMA}, label: "L", async execute() { return 1; } };`, "sets `label`, which the fleet does not carry"],
    [
      "shaped",
      `export default { description: "d", inputSchema: ${SCHEMA}, outputSchema: ${SCHEMA}, toModelOutput: () => "", async execute() { return 1; } };`,
      "sets `outputSchema`, `toModelOutput`",
    ],
    ["plain_schema", `export default { description: "d", inputSchema: { type: "object" }, async execute() { return 1; } };`, "not a Standard Schema"],
    [
      "no_json",
      `export default { description: "d", inputSchema: { "~standard": { version: 1, vendor: "v", validate: (v: any) => ({ value: v }) } }, async execute() { return 1; } };`,
      "cannot state itself as JSON Schema",
    ],
  ];
  for (const [name, body, says] of cases) {
    const e = await refusal(agentDir({ ...WEATHER, [`tools/${name}.ts`]: body }));
    expect(e.refused.map((r) => r.entry)).toEqual([`tools/${name}.ts`]);
    expect(e.message).toContain(says);
  }
});

test("two tool modules with one name are each refused by name, as Eve refuses a slot collision", async () => {
  const e = await refusal(agentDir({ ...WEATHER, "tools/get_weather.js": "exports.default = {};" }));
  expect(e.refused.map((r) => r.entry)).toEqual(["tools/get_weather.js", "tools/get_weather.ts"]);
  expect(e.message).toContain("two tool modules name one tool: get_weather.js, get_weather.ts");
});

test("at the root, never-authored entries are skipped as Eve skips them: dotfiles and its generated directories", async () => {
  const dir = agentDir({ ...WEATHER, ".DS_Store": "x", ".eve/": "", "node_modules/": "", "skills/": "" });
  expect(classifyEveDirectory(dir).map((e) => e.entry)).toEqual(["agent.ts", "instructions.md", "skills/", "tools/"]);
  expect((await loadEveAgent(dir, opts())).tools.map((t) => t.name)).toEqual(["get_weather"]);
});

test("inside tools/ and skills/, a dot entry is refused by name, as Eve's discovery errors on it", async () => {
  const e = await refusal(agentDir({ ...WEATHER, "tools/.DS_Store": "x", "skills/.hidden.md": "x" }));
  expect(e.refused.map((r) => [r.entry, r.status])).toEqual([
    ["skills/.hidden.md", "not built"],
    ["tools/.DS_Store", "not built"],
  ]);
  expect(e.message).toContain("a name starting with `.` is no tool or skill name");
});

test("a nested directory or a module-backed skill is refused by its path; colocated tests are skipped, as Eve skips them", async () => {
  const e = await refusal(agentDir({ ...WEATHER, "tools/nested/x.ts": "", "skills/packed.ts": "" }));
  expect(e.refused.map((r) => r.entry)).toEqual(["skills/packed.ts", "tools/nested/"]);
  const agent = await loadEveAgent(
    agentDir({ ...WEATHER, "tools/get_weather.test.ts": "throw new Error('imported');", "tools/__tests__/f.json": "{}" }),
    opts(),
  );
  expect(agent.tools.map((t) => t.name)).toEqual(["get_weather"]);
});

test("the weather example loads: its name, skills and tool, and the unit it is declared as", async () => {
  const dir = agentDir({ ...WEATHER, "skills/forecast.md": "Read the forecast aloud.\n", "lib/": "" });
  fs.writeFileSync(path.join(dir, "..", "package.json"), JSON.stringify({ name: "@acme/weather" }));
  const agent = await loadEveAgent(dir, opts({ name: undefined })); // the name from package.json, its scope dropped
  expect(agent.name).toBe("weather");
  expect(agent.skills).toEqual([
    { name: "instructions", text: "You are a weather-focused assistant.\n" },
    { name: "forecast", text: "Read the forecast aloud.\n" },
  ]);
  expect(agent.tools.map((t) => [t.name, t.description, t.inputSchema])).toEqual([
    ["get_weather", "Get the current weather for a city.", { type: "object", properties: { city: { type: "string" } }, required: ["city"] }],
  ]);
  const unit = eveUnitToml(agent, { principal: "weather" });
  expect(unit).toContain('principal = "weather"');
  expect(unit).toContain('runtime = "typescript"');
  expect(unit).toContain('name = "weather"');
  expect(unit).toContain('tools       = "get_weather"');
});

describe("the MCP answers", () => {
  let agent: EveAgent;
  beforeAll(async () => {
    agent = await loadEveAgent(agentDir(WEATHER), opts());
  });
  const rpc = (method: string, params?: unknown, id: unknown = 1) => answer(agent, JSON.stringify({ jsonrpc: "2.0", id, method, params }));

  test("initialize, tools/list", async () => {
    expect((await rpc("initialize"))?.result).toMatchObject({ protocolVersion: "2024-11-05", capabilities: { tools: {} } });
    expect((await rpc("tools/list"))?.result).toEqual({
      tools: [{ name: "get_weather", description: "Get the current weather for a city.", inputSchema: agent.tools[0].inputSchema }],
    });
  });

  test("tools/call runs execute on validated arguments; a schema refusal is a result with isError", async () => {
    expect((await rpc("tools/call", { name: "get_weather", arguments: { city: "Leeds" } }))?.result).toEqual({
      content: [{ type: "text", text: '{"city":"Leeds","condition":"Sunny","temperatureF":72}' }],
      structuredContent: { city: "Leeds", condition: "Sunny", temperatureF: 72 },
    });
    const bad = (await rpc("tools/call", { name: "get_weather", arguments: { city: 7 } }))?.result as { isError: boolean; content: { text: string }[] };
    expect(bad.isError).toBe(true);
    expect(bad.content[0].text).toBe("get_weather: the arguments do not match its schema: city: expected string");
  });

  test("a body that is JSON but not one request object — null, a scalar, a batch — is an invalid request, answered", async () => {
    for (const [body, says] of [["null", "the body is not a request object"], ["7", "the body is not a request object"], ["[]", "a batch is not supported"]]) {
      expect((await answer(agent, body))?.error).toEqual({ code: -32600, message: `invalid request: ${says}` });
    }
  });

  test("a streamed result is not carried: an isError result naming the tool", async () => {
    const streaming = await loadEveAgent(
      agentDir({
        ...WEATHER,
        "tools/get_weather.ts": `export default { description: "d", inputSchema: ${SCHEMA}, async execute() { return (async function* () { yield 1; })(); } };`,
      }),
      opts(),
    );
    const r = (await answer(streaming, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "x" } } })))
      ?.result as { isError: boolean; content: { text: string }[] };
    expect(r.isError).toBe(true);
    expect(r.content[0].text).toBe("get_weather: a streamed result (an async iterable) is not carried; return one value");
  });

  test("an unknown tool, an unknown method, a notification and a body that is not JSON", async () => {
    expect((await rpc("tools/call", { name: "nope" }))?.error).toEqual({ code: -32602, message: "unknown tool: nope" });
    expect((await rpc("resources/list"))?.error).toMatchObject({ code: -32601 });
    expect(await answer(agent, JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }))).toBeNull();
    expect((await answer(agent, "{"))?.error).toEqual({ code: -32700, message: "parse error" });
  });

  test("served over HTTP on loopback, as a node's bridge reaches it", async () => {
    const server = await serveEveTools(agent);
    try {
      expect(server.url).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/$/);
      const resp = await fetch(server.url, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 9, method: "tools/call", params: { name: "get_weather", arguments: { city: "Hull" } } }),
      });
      expect(resp.status).toBe(200);
      expect(((await resp.json()) as { result: { structuredContent: unknown } }).result.structuredContent).toEqual({
        city: "Hull",
        condition: "Sunny",
        temperatureF: 72,
      });
      expect((await fetch(server.url)).status).toBe(405);
      // A browser's simple cross-origin POST: text/plain, with an Origin. Neither reaches a tool.
      const call = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "Hull" } } });
      expect((await fetch(server.url, { method: "POST", headers: { "content-type": "text/plain" }, body: call })).status).toBe(415);
      expect((await fetch(server.url, { method: "POST", headers: { "content-type": "application/json", origin: "http://evil.example" }, body: call })).status).toBe(403);
      // A null body is answered, and the server is still there for the next request.
      const nul = await fetch(server.url, { method: "POST", headers: { "content-type": "application/json" }, body: "null" });
      expect(((await nul.json()) as { error: { code: number } }).error.code).toBe(-32600);
      expect((await fetch(server.url, { method: "POST", headers: { "content-type": "application/json; charset=utf-8" }, body: call })).status).toBe(200);
    } finally {
      await server.close();
    }
  });

  test("a request the server cannot answer is a 500, and the server goes on serving", async () => {
    let broken = true;
    const flaky = {
      ...agent,
      get tools() {
        if (broken) throw new Error("the tool list is unreadable");
        return agent.tools;
      },
    } as EveAgent;
    const server = await serveEveTools(flaky);
    try {
      const post = () =>
        fetch(server.url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }) });
      const failed = await post();
      expect(failed.status).toBe(500);
      expect(((await failed.json()) as { error: { code: number; message: string } }).error).toEqual({ code: -32603, message: "the tool list is unreadable" });
      broken = false;
      expect((await post()).status).toBe(200);
    } finally {
      await server.close();
    }
  });

  test("declareEveAgent declares the unit and writes each skill, the text as the system prompt", async () => {
    const units: string[] = [];
    const prompts: [string, string, unknown][] = [];
    const mycelium = { declareUnits: async (toml: string) => (units.push(toml), { handleId: "h" }) };
    const promptClient = { updatePrompt: async (ns: string, name: string, t: unknown) => void prompts.push([ns, name, t]) };
    const declared = await declareEveAgent(agent, { mycelium: mycelium as never, prompts: promptClient as never });
    expect(units).toEqual([eveUnitToml(agent)]);
    expect(declared.skills).toEqual([[agent.name, "instructions"]]);
    expect(prompts[0][2]).toMatchObject({ system: "You are a weather-focused assistant.\n", userTemplate: "{{input}}" });
  });

  // ER27 (the review's R22 eve-partial-unit): a prompt write that fails after the unit is declared used to lose the
  // unit's handle with the error, so the caller could neither drop it nor keep it.
  test("an interrupted declareEveAgent's error carries the unit handle and the skills written; no prompt is removed", async () => {
    const withSkill = await loadEveAgent(agentDir({ ...WEATHER, "skills/forecast.md": "Forecast.\n" }), opts());
    const handle = { handleId: "unit-1" };
    const calls: string[] = [];
    const mycelium = { declareUnits: async () => (calls.push("declare"), handle) };
    const promptClient = {
      updatePrompt: async (_ns: string, name: string) => {
        calls.push(`put ${name}`);
        if (name === "forecast") throw new Error("503 from the gateway");
      },
      deletePrompt: async (_ns: string, name: string) => void calls.push(`delete ${name}`),
    };
    let err: unknown;
    try {
      await declareEveAgent(withSkill, { mycelium: mycelium as never, prompts: promptClient as never });
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(EveDeclareError);
    const d = err as EveDeclareError;
    expect(d.unit).toBe(handle);
    expect(d.skills).toEqual([[withSkill.name, "instructions"]]);
    expect(d.failedSkill).toBe("forecast");
    expect((d.cause as Error).message).toBe("503 from the gateway");
    expect(d.message).toContain("unit-1");
    // Nothing removed: a prompt written before the failure may have existed before this call.
    expect(calls).toEqual(["declare", "put instructions", "put forecast"]);
  });

  // ER27 (the review's R22 eve-void-tool-result): `JSON.stringify(undefined)` is `undefined`, so a void tool's text
  // block had no `text` and the reply serialised as `{"type":"text"}` — not a valid MCP TextContent.
  // Review round 1 (ER27): `JSON.stringify` throws on a BigInt, so a tool returning one was reported as failed.
  test("a tool returning a BigInt answers it as a decimal string, not as a failure", async () => {
    const big = await loadEveAgent(
      agentDir({
        ...WEATHER,
        "tools/get_weather.ts": `export default { description: "d", inputSchema: ${SCHEMA}, async execute() { return { id: 9007199254740993n, n: 1 }; } };`,
      }),
      opts(),
    );
    const reply = await answer(big, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "x" } } }));
    const r = (reply as { result: { content: { text: string }[]; isError?: boolean; structuredContent?: unknown } }).result;
    expect(r.isError).toBeUndefined();
    expect(r.content[0].text).toBe('{"id":"9007199254740993","n":1}');
    expect(JSON.parse(JSON.stringify(reply)).result.structuredContent).toEqual({ id: "9007199254740993", n: 1 });
    const bare = await loadEveAgent(
      agentDir({ ...WEATHER, "tools/get_weather.ts": `export default { description: "d", inputSchema: ${SCHEMA}, async execute() { return 42n; } };` }),
      opts(),
    );
    const r2 = (await answer(bare, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "x" } } }))) as { result: { content: { text: string }[] } };
    expect(r2.result.content[0].text).toBe("42");
  });

  // Review round 2 (ER27): a result whose `toJSON` answers `undefined` stringifies to nothing, like a void result.
  test("a result whose toJSON returns undefined is answered as a void result, not a failure", async () => {
    const odd = await loadEveAgent(
      agentDir({
        ...WEATHER,
        "tools/get_weather.ts": `export default { description: "d", inputSchema: ${SCHEMA}, async execute() { return { toJSON() { return undefined; } }; } };`,
      }),
      opts(),
    );
    const reply = await answer(odd, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "x" } } }));
    const wire = JSON.parse(JSON.stringify(reply)) as { result: { content: { text?: unknown }[]; isError?: boolean; structuredContent?: unknown } };
    expect(wire.result.isError).toBeUndefined();
    expect(wire.result.content).toEqual([{ type: "text", text: "" }]);
    expect(wire.result.structuredContent).toBeUndefined();
  });

  test("a void tool's result is a text block that has its text", async () => {
    const voidAgent = await loadEveAgent(
      agentDir({
        ...WEATHER,
        "tools/get_weather.ts": `export default { description: "d", inputSchema: ${SCHEMA}, async execute() { return undefined; } };`,
      }),
      opts(),
    );
    const reply = await answer(voidAgent, JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "get_weather", arguments: { city: "x" } } }));
    const wire = JSON.parse(JSON.stringify(reply)) as { result: { content: { type: string; text?: unknown }[]; isError?: boolean } };
    expect(wire.result.isError).toBeUndefined();
    expect(wire.result.content).toEqual([{ type: "text", text: "" }]);
  });
});

test("a schedule whose fleet id the gateway would refuse is refused at load, by the server's rule", async () => {
  expect(scheduleIdProblem("weather.holder")).toContain(".holder");
  expect(scheduleIdProblem("a..b")).toContain("..");
  expect(scheduleIdProblem(".a")).toContain("`.`");
  expect(scheduleIdProblem("a/b")).toContain("key segment");
  expect(scheduleIdProblem("weather.daily")).toBeNull();
  const e = await refusal(agentDir({ ...WEATHER, "schedules/holder.md": "---\ncron: 0 9 * * *\n---\nGo.\n" }));
  expect(e.refused.map((r) => r.entry)).toEqual(["schedules/holder.md"]);
  expect(e.refused[0].reason).toContain("`weather.holder` ends in `.holder`");
});

test("runEveSchedules closes every stream when one fails, and rejects with that failure", async () => {
  const agent = await loadEveAgent(agentDir({
    ...WEATHER,
    "schedules/a.ts": 'export default { cron: "* * * * *", async run() {} };\n',
    "schedules/b.ts": 'export default { cron: "* * * * *", async run() {} };\n',
  }), opts());
  const seen: Record<string, AbortSignal> = {};
  const refused = new Error("409 schedule_running");
  const fake = {
    runSchedule: (decl: { id: string }, _work: unknown, o: { signal: AbortSignal }) => {
      seen[decl.id] = o.signal;
      if (decl.id === "weather.a") return new Promise((_, reject) => setTimeout(() => reject(refused), 10));
      // The other stream runs until it is closed.
      return new Promise<void>((resolve) => o.signal.addEventListener("abort", () => resolve(), { once: true }));
    },
  } as unknown as Parameters<typeof runEveSchedules>[1];
  await expect(runEveSchedules(agent, fake)).rejects.toBe(refused);
  expect(seen["weather.b"].aborted).toBe(true);
});
