# Round 22 validation (7 tickets) — by reading, against HEAD 01bb75b2

Method: read the round README, bridge/README, sdk/README, the seven tickets, `tests/tool_bridge.rs`, and grepped
`sdk/check.cjs`. Nothing of the reviewer's was executed. Nothing was built or run in the repo. All verdicts are from
code reading; live timings (32.5 s, HTTP 502) are the reviewer's observation, consistent with the code but not re-run.

Files unchanged between 542df4ae and HEAD (`git diff --stat 542df4ae HEAD`): `mycelium-wasm-host/src/runtime.rs`,
`mycelium-ts/src/eve.ts`, `mycelium-ts/src/prompt_skill.ts`, `mycelium-core/src/decision.rs`, `src/agent/llm_handle.rs`.
`src/agent/mcp.rs` and `src/agent/http/mcp_bridge.rs` changed, but the two lines at issue are present at v2.40.0,
542df4ae and HEAD (checked with `git show`). So all seven hold at all three revisions.

No GitHub issue found for any of the seven (`gh issue list --search`, five term sets, all empty).

---

## 1. mcp-discovery-schema — CONFIRMED · MEDIUM (theirs: Medium)

- Writer: `mycelium-wasm-host/src/runtime.rs:673-678` builds `{"description", "inputSchema"}` and passes it as the
  `schema` argument of `register_mcp_tool_unstoppable` (:686). `src/agent/mcp_handle.rs:164` writes that value verbatim
  to `tools/{name}/{node}`.
- Reader: `src/agent/http/mcp_bridge.rs:66-72` — `json!({"name": name, "inputSchema": schema})` with the whole KV value,
  then copies `schema["description"]` up. Result: `inputSchema.inputSchema`.
- The reviewer's cause is accurate. The envelope is deliberate on the writer side (comment runtime.rs:603-606) and
  pinned by the project's own test `mycelium-wasm-host/src/provisioner.rs:2387`
  (`schema["inputSchema"]["properties"]["expression"]`), but it contradicts the namespace contract
  `src/lib.rs:130` ("value: JSON Schema bytes") and `mcp_handle.rs:46` ("`schema` — MCP `inputSchema` JSON Schema
  object"). `connect_mcp_server` (mcp_handle.rs:255) writes the flat form. So the WASM bridge is the odd writer.
- Realistic: every self-describing or generic WASM tool through the ordinary `/mcp` door. Calls work; only a
  schema-driven client (or an LLM API that requires `type: object` at the top) is misled.
- Sibling: `scan_kv_prefix("tools/")` has one schema reader (mcp_bridge.rs:54). Any remote node/SDK that reads
  `tools/` directly gets the envelope too.
- Criteria care: fix site matters. Flattening at the host (description merged in as the JSON Schema `description`
  keyword) repairs old gateways in a mixed fleet and restores the lib.rs contract, but changes a KV value shape the
  project test pins. Unwrapping only at the gateway leaves the KV contract broken and needs a heuristic. No wire change
  either way.

## 2. mcp-replacement-withdrawal — CONFIRMED · MEDIUM (theirs: Medium)

- `src/agent/mcp_handle.rs:153-164`: both registrations compute the same key `tools/{name}/{node}`; `kv_set` is
  synchronous at registration.
- `src/agent/mcp.rs:213-227`: the task tombstones `kv_key` unconditionally when its loop ends (cancel or shutdown). No
  ownership check. Nothing refreshes a `tools/` entry, so the loss is permanent until re-registration.
- `WasmInstalled::uninstall` (runtime.rs:740) consumes the box, dropping `_mcp_tool` → cancel → tombstone.
- Gateway `tools/list` and `tools/call` both resolve through `tools/`, so via the gateway the replacement is not
  callable; a direct `mcp.invoke` still is (as the reviewer saw).
- Same family as the previously confirmed shared-key tombstone-on-drop. Note `llm_handle.rs:79-91` already guards the
  *backend registry* by `Arc::ptr_eq`; the MCP path has no equivalent.
- Sibling surfaces (by reading, not run):
  - `run_mcp_client_task` cleanup, `src/agent/mcp.rs:538-550`: same blind tombstone for every bridged tool key — a
    bridged server and a native tool of one name, or two bridges, collide the same way.
  - **Drop-then-re-register without overlap**: the tombstone is written by the spawned task after it observes the
    cancel (and after any in-flight handler, which runs inline in the loop), with an HLC drawn then. A caller doing
    `drop(h); register_mcp_tool(same name)` writes the new entry first and the old task's tombstone lands after it.
    More ordinary than the reviewer's overlap case; their control waits for absence so does not cover it.
  - Provisioner "superseded while installing" teardown, `mycelium-wasm-host/src/provisioner.rs:852-856`: an old
    install finishing after a newer one of the same tool registered would tombstone it. Narrow ordering; plausible.
  - During overlap both tasks are registered for `mcp.invoke` and filter on the same name, so one call likely runs in
    both guests. Not verified (depends on handler fan-out).
- Criteria care: "reject the second registration explicitly" would make `register_mcp_tool` fallible — a public API
  change. An ownership guard must be node-local (a per-name generation), not a Layer I write guard, and not a
  check-then-act on a stale KV read.

## 3. eve-partial-unit-registration — CONFIRMED · MEDIUM-to-LOW (theirs: Medium)

- `mycelium-ts/src/eve.ts:757-773`: `declareUnits` is awaited first, then the `updatePrompt` loop; a rejection in the
  loop leaves the function with `unit` unreturned and undropped. No try/catch.
- `mycelium-ts/src/agent.ts:465-473, 513`: without `leaseSecs` the node keeps the advert alive "until `.drop()` or
  node shutdown — which outlives a crashed client". The reviewer's harness passes no `leaseSecs`
  (`sdk/check.cjs:30,66,78`). With `leaseSecs` the orphan retracts after one window (`src/agent/http/caps.rs:185,298`).
- So: real handle leak in the SDK helper; the caller cannot recover the handle id. Documented mitigation exists
  (lease) but the helper's default path does not use it. Trigger is a transient failure on the last write — realistic,
  though the 503 was proxy-injected.
- Sibling: no other acquire-then-loop helper found in `eve.ts` (`runEveSchedules` closes its streams on failure). No
  Python equivalent of `declareEveAgent`.
- Criteria care: automatic cleanup issues a DELETE during the same outage and may itself fail, so the error should also
  carry the handle. Do not delete prompts on failure (they may pre-exist).

## 4. eve-void-tool-result — CONFIRMED · MEDIUM (theirs: Medium)

- `mycelium-ts/src/eve.ts:511-520`: `call` returns `d.execute(...)`'s value as-is, `undefined` for a void tool.
- `eve.ts:706`: `text: typeof output === "string" ? output : JSON.stringify(output)` → `undefined`; `eve.ts:644`
  `JSON.stringify(reply)` drops the property → `{"type":"text"}`.
- A void side-effecting tool is the common case. A node bridging the server relays the reply unchanged, so a strict MCP
  client downstream sees an invalid `TextContent`. Retry-duplicates is the reviewer's inference; they say they did not
  exercise it.
- Rust side is not affected: `src/agent/mcp.rs` `serve_mcp_call` uses `val.to_string()` (always a string).
- Criteria fine. Empty `content` or `"null"`/`""` text all valid.

## 5. replay-omitted-provenance — CONFIRMED, latent · LOW (theirs: Medium)

- `mycelium-core/src/decision.rs:672-674`: `attributable` looks only at inputs still present; `compare` (:715) uses it.
  `explain` (:785-787) likewise.
- It contradicts the type's own rule, decision.rs:114: "A reader treats every `true` as *unknown*, never as *none*."
- But no production writer sets `inputs_dropped`: the only setter is the builder (:225), with no caller in `src/`,
  `mycelium-wasm-host/src/` or `mycelium-core/src/` outside decision.rs; the sink truncates values (:469) and never
  drops inputs. The reviewer's case is via the public builder. The docs (`docs/reference/cli-json.md:66`) describe a
  sink input bound that the code does not have.
- Direction of the error: a wrongly "attributable" divergence makes `reproduces()` false — the one production consumer
  (`src/faults.rs:1540`, `mycelium test --faults`) fails loudly rather than passing wrongly. Diagnostic cost only.
- Related plan promise: `docs/plans/adopter-surface.md:512-513` — "a decision whose inputs are incomplete is reported
  *unattributable*" (said of `policy-diff`). I did not trace whether `policy-diff` honours it.
- Criteria care: a third "indeterminate" state changes `Divergence.attributable: bool` and the documented `explain`
  JSON. Treating dropped inputs as unattributable keeps the bool but makes `reproduces()` pass on such a divergence.

## 6. deleted-prompt-advertisement — CONFIRMED (doc contradiction) · LOW (theirs: Low)

- `src/agent/llm_handle.rs:194-203`: `delete_prompt` is a `kv_delete` of the template only; its doc says "The skill
  becomes unreachable once all serving nodes' capability entries expire (≤30s)".
- `llm_handle.rs:75-76`: the live handle re-asserts the capability every 30 s, so entries never expire while a handle
  (e.g. a `[[serve]]` declaration) lives. Same sentence in `mycelium-ts/src/prompt_skill.ts:172-176`; the Python doc
  (`mycelium-py/src/mycelium/prompt_skill.py:151-153`) adds the "drop the handles first" caveat.
- Behaviour is by design; the Rust and TS doc sentences are wrong for a live handle. Callers get `template_not_found`,
  nothing reaches the model. The 502 and 32.5 s are the reviewer's observation.
- Criteria fine; the doc route is the cheap one. Withdrawing the route on delete would mean the serving node watching
  the template key — a behaviour change.

## 7. replay-field-equality — CONFIRMED · LOW (theirs: Low)

- `decision.rs:664-666`: `canonical` formats `rule@rev | trigger | target-or-"-" | {:?} | reason`; `compare` (:713)
  compares the strings. Absent target equals literal `-`; ` | ` inside a field shifts the boundary.
- Engineered inputs: production targets are capability names and node ids. Fix is cheap; `Divergence.left/right` can
  stay strings.

---

## Could not verify by reading
- Live timings and HTTP statuses (tickets 3, 6); the validator's seven acceptances (ticket 1) — consistent with code.
- Whether a call during same-name overlap runs in both handlers (ticket 2 sibling).
- Whether the provisioner ever holds two live installs of one tool name in normal upgrade flow.
- Whether `policy-diff` treats `inputs_dropped` as its plan line promises.
