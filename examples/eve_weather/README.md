# An Eve agent, unchanged, on a fleet

[Eve](https://www.npmjs.com/package/eve) is a framework for agents in TypeScript. Here its own small example, an agent that asks for the weather, runs on three Mycelium nodes, and not a line of it is changed.
[Use a tool that was written for something else](../../docs/examples/eve-weather.md) shows this run as a moving diagram, walks through its code, and says what it does not show. Start there.

**This is a demonstration, and no promise that Eve agents run on Mycelium.** Eve is a preview. The loader reads one version, 0.80.0, and refuses others.

```sh
npm ci --prefix examples/eve_weather
npm ci --prefix mycelium-ts && npm run build --prefix mycelium-ts
cargo build --example eve_fleet_node --features compliance,llm
cargo build --bin mycelium --features cli,tls,compliance,llm
node examples/eve_weather/run_demo.mjs                    # Node 24 or later; ends with EVE FLEET OK
```

## With a person's approval

A second program runs the same tool, and this time each call needs a grant from the treasurer. The one who calls has a certificate and signs every call.

```sh
cargo build --bin mycelium --features cli,tls,compliance,a2a,llm,metrics
node examples/eve_weather/run_client_grant.mjs            # ends with CLIENT GRANT OK
```

It shows that a call without a grant is refused, that a grant is good for one call, that it survives a restart of the gateway, and that a grant that was taken back, a foreign key and an old key are refused. CI runs both programs.

## How each slot of an Eve agent directory lands

An Eve agent is a directory in which each name has a meaning. What the loader cannot carry over, it **refuses by name**. It never leaves something out in silence, so that no agent looks as if it worked while a part of it is missing.

| Slot | Status | On the fleet |
|---|---|---|
| `agent.ts` | loaded | the unit; its `model` is read and not routed, because the fleet routes inference through its own router; any other key is refused by name |
| `instructions.md` | loaded | a prompt skill `<agent>/instructions`, the text as its system prompt |
| `instructions.ts` | not built | a module-backed instructions source; the Markdown form is the one loaded |
| `instructions/` | not built | a directory of instruction fragments; the single Markdown file is the one loaded |
| `instrumentation/` | not built | Eve's telemetry providers; the fleet's records are its own |
| `channels/` | not built | maps to the gateway and the A2A door, by hand; this loader does not translate a channel (Slack does not map) |
| `connections/` | not built | maps to tool discovery, by hand; this loader does not translate a connection |
| `extensions/` | not built | mounted packages; the loader reads only the agent's own files |
| `hooks/` | does not map | lifecycle and stream-event subscribers; the fleet has nothing they could subscribe to |
| `skills/` | loaded | each flat `skills/<name>.md` a prompt skill `<agent>/<name>`; a module-backed or packaged skill is refused by name |
| `lib/` | loaded | nothing declared: helper code the tools import, as in Eve |
| `memory.ts` | not built | cross-session memory; the fleet's KV could hold it, and this loader does not translate it |
| `memory/` | not built | cross-session memory; the fleet's KV could hold it, and this loader does not translate it |
| `sandbox.ts` | does not map | the Vercel Sandbox API has no counterpart; a confined command is a host's, not a tool's |
| `sandbox/` | does not map | the Vercel Sandbox API has no counterpart; a confined command is a host's, not a tool's |
| `tools/` | loaded | each `defineTool` module an MCP tool, its schema the tool's, served for a node to bridge; a workflow tool (`task`, `serve`) does not map, and a tool with `approval` is refused — declare a `[[rule]]` with `requires_grant` instead |
| `schedules/` | loaded | each `schedules/<name>.md` (frontmatter `cron`, the body its prompt) or `<name>.ts` (`defineSchedule`) a `[[schedule]]` run through the gateway, when its cron is a period and a phase in UTC; any other cron, a nested schedule or a `.ts` key besides `cron`, `markdown` and `run` is refused by name |
| `subagents/` | not built | maps differently: another unit found by capability, discovery rather than a parent calling a child; this loader does not translate one |

Within these:

- of a tool, only `description`, `inputSchema` and `execute` are carried over. Any other field is refused. So is a tool with an `approval`: say in a [rule](grant-rules.toml) that it needs a grant;
- two files that name the same tool are both refused;
- only the directory `agent/` is read, and its name comes from the `package.json` beside it;
- tests, generated directories and names that begin with a dot are left out at the root, as Eve does it. In `tools/` and `skills/` a name with a dot is refused.

## What this does not show

- Eve itself does not run. A tool gets an empty context, so one that asks Eve for its session or a token fails when it is called. No model runs either.
- One library under Eve, `undici`, is newer here than in Eve, since the older one has known weaknesses.
- The server that holds the tools decides nothing. It listens on this machine only, and the gateway in front of it decides. Leave it so.
- A node asks for the tools once, when it connects. A tool that you add later is seen after the next start.
