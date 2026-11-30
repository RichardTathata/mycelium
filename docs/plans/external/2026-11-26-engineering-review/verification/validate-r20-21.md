# Validation of the third-party review, Rounds 20 and 21 (8 tickets)

Validated by reading code only. Nothing was built, run or checked out. Reviewed commit `542df4ae`; HEAD `01bb75b2`.

**Diff check.** Between `542df4ae` and HEAD, of all the files the tickets cite, only
`langgraph-checkpoint-mycelium/.../saver.py` changed (hunks at lines 66, 338, 367: the serde default and bearer
work, not `list`). `host.rs`, `artifact.rs`, `tools.rs`, `object_store_source.rs`, `runtime.rs`, `catalog.rs`,
`stem.rs`, `src/agent/llm.rs`, `capability_handle.rs`, `emergent.rs` and the Strands `store.py` are byte-identical
(`git diff --stat 542df4ae HEAD -- <files>` shows only saver.py and `__init__.py`). `provisioner.rs` changed in a
test only. So every Rust line number below is the same at both commits; all 8 findings still hold at HEAD.

**Tracking.** `gh issue list --search` on each ticket's terms returned nothing; no row in
`docs/operations/what-is-proven.md` or `docs/plans/` covers any of them. None is already known.

---

## Round 20

### R20-1 host-instantiation-counter — CONFIRMED — LOW (their Low)

- `mycelium-wasm-host/src/host.rs:451`: `self.instantiations.fetch_add(1, …)` is the second statement of
  `instantiate_compiled`, before the linker (453-456), the store limiter (459), `set_fuel` (463) and
  `CapabilityComponent::instantiate` (474). Each of those returns `Err` through `?` after the increment.
- Accessor doc `host.rs:392`: "How many instances this host has made (each runs the guest's start-up code)". A
  refused instantiation made no instance, so the count contradicts its own doc. Cause as stated.
- Only readers in the tree: two test assertions (`runtime.rs:1113`, `1126`). No metric, no production decision.
- Sibling: `compiles` at `host.rs:401` is incremented before `Component::new`, so a failed compile is counted too.
  Same shape, the ticket does not mention it.
- Criteria are fine and free. Reproduction (`with_memory_limit(0)`) is engineered but legitimate.

### R20-2 publish-retry-damaged-blob — CONFIRMED — MEDIUM, low end (their Medium)

- `mycelium-wasm-host/src/artifact.rs:267-272`: `store` computes the id from the *supplied* bytes and returns
  `Ok(id)` when `path.exists()`. The existing file is never read. `tools.rs:169-185` (`publish`) then reports
  `size_bytes: bytes.len()` of the input. `object_store_source.rs:172-180` (`put_blob`) always `put`s. Cause exact.
- Doc position: the `store` doc says "Idempotent — storing bytes the library already holds is a no-op"
  (`artifact.rs:265-266`), and `docs/operations/artifacts.md:221` says "idempotent: the same bytes are one line
  and one blob". Both assume name implies content. `docs/design/artifact-library.md:401` calls `store` a
  "write-verify helper", which it is not on this path. Not documented as by-design.
- Fail-safe holds: consumers hash before use (`runtime.rs:875-888`), `mycelium-artifact verify` names the
  mismatch (`tools.rs:~281`). No wrong bytes run. The harm is availability plus a false "published".
- Realism: the library's own writes are temp + rename, so a damaged hex-named file only comes from outside
  (interrupted `cp`/`rsync` of a library directory, disk fault, hand edit). Narrow, but the natural repair
  ("publish again") silently does nothing, and the error on the stem points at the source, not the library.
- Criteria need care: "check same-length damage" means hashing the existing blob on every republish. For a
  multi-GB model that is a full read per publish. Unstated cost; a length check first, then hash, bounds it for
  the truncation case only.
- Sibling (more important than the ticket): `runtime.rs:937-939`, `BlobRuntime::install`: `if dest.exists()` then
  "Content-addressed name ⇒ already placed and verified; reactivate only". A placed blob damaged on disk after
  placement is handed to activation with no re-hash, and the default probe is `path.exists()` (`runtime.rs:788`).
  That path can bring damaged bytes live, which the library path cannot. Not in the ticket; not verified by
  running.

### R20-3 serve-missing-completion — CONFIRMED — MEDIUM (their Medium)

- `src/agent/llm.rs:187-190`: `json["choices"][0]["message"]["content"].as_str().unwrap_or("")`, then
  `Ok(LlmResult { … })` at 200. serde_json indexing returns `Null` for a missing choice, a `null` content or a
  non-string content, so `choices: []`, a refusal, a tool-call-only message and a `content: null` cut-off all
  become `Ok("")`. `tokens_used` and `model_used` default the same way (191-197). Cause exact.
- The project already states the opposite contract one layer up: `src/agent/http/llm_bridge.rs:393-394`, "A reply
  that reports an error is the stream's error event, never a `done` with an empty output". The backend defeats it
  by never producing the error.
- Sibling: `llm_bridge.rs:404` `v["output"].as_str().unwrap_or("")` (a reply with no `output` and no `error` is a
  `done` with an empty string). Not a sibling: `src/bin/skillrunner/llm.rs:243` already returns
  `LlmError::NoChoices`, so the fix has a precedent in the tree.
- Criteria: "missing first choice is an error" and "empty string stays success" are cheap and safe. The refusal
  criterion ("documented, machine-readable non-completion outcome") is a response-shape change on
  `/gateway/llm/call` and the SSE path: a feature-page and SDK change, to be decided, not just patched.
- Realistic: any OpenAI-compatible provider returns `content: null` with a refusal or a content filter.

## Round 21

### R21-1 activation-callback-executor — CONFIRMED — MEDIUM, low end (their Medium, qualified)

- `mycelium-wasm-host/src/runtime.rs:965-967`: `activate(&dest)` is called inline in the `async fn install`.
  `runtime.rs:968-978`: the entry-aware hook goes through `tokio::task::spawn_blocking`. Cause exact.
- Docs: `with_entry_activation` says "run on the blocking pool" (`runtime.rs:790-792`); `with_activation`
  (`runtime.rs:814-816`) says nothing about where it runs. Not documented as by-design. The project holds itself
  to this standard elsewhere (`a_long_guest_call_does_not_block_another_task_on_a_current_thread_runtime`,
  `provisioner.rs:2276`).
- Realism: `examples/coop/src/bin/model_deploy.rs:254-282` runs `ollama create` with
  `std::process::Command::output()` inside this hook, which can take minutes. Both examples use
  `#[tokio::main(flavor = "multi_thread", worker_threads = 4)]` (`model_deploy.rs:125`, `reheal_deploy.rs:344`),
  so there it pins one worker of four. The stem binary does not use this hook (`stem.rs:432` uses the entry form).
  The reviewer's current-thread runtime is the worst case, and on it gossip would stall for the hook's duration.
- Criteria are fine. The ordering one (path hook, then entry hook) is easy to keep.
- Sibling: the blocking `std::fs` calls in the same async fn (`create_dir_all` 915, `rename` 962, disk probe 924)
  are short and inline; not worth a ticket.

### R21-2 blob-retry-progress — CONFIRMED — LOW (their Low)

- `runtime.rs:937-939`: reuse branch calls `progress(entry.size_bytes, entry.size_bytes)`. `catalog.rs:77-78`:
  `size_bytes` is "Optional ranking hints (0 = unknown)". `ProgressFn` doc `runtime.rs:94`:
  `(bytes_fetched, bytes_total)`, 0 = unknown.
- The second implementation is real: `runtime.rs:637` (`WasmComponentRuntime::install`, the Round 12 site) and
  `runtime.rs:939` (blob reuse) are the only two callers that pass the hint. The fresh pulls (871, 885) pass
  measured lengths.
- Does it add anything? One more call site for the same fix, nothing more. In-tree effect is nil: the only
  consumer (`provisioner.rs:797-799`) returns on `total == 0` and otherwise computes a percentage, which is 100
  for any `(n, n)`. Only a Rust embedder reading the raw numbers sees the wrong size. Fold into the Round 12
  ticket.
- Criteria: fine (`std::fs::metadata(&dest).len()` is free).

### R21-3 checkpoint-cursor-across-namespaces — CONFIRMED — LOW, upper end (their Medium)

- `saver.py` at `542df4ae`: cursor `if before_id and checkpoint_id >= before_id` (line 689), sort
  `sorted(self._kv_keys(prefix), reverse=True)` (719), on keys `ckpt/{thread}/{ns}/{id}`. At HEAD the same code
  is at 747, 779 and 807 (async). The sort groups by namespace; the cursor is a global id comparison. Cause exact.
- The code's own comment scopes the claim: "Newest first within each (thread, ns)" (HEAD 777-778), while the
  public docstring says "List checkpoints, newest first" (HEAD 702). Docstring and behaviour disagree; the
  internal comment shows the author knew the order was per namespace.
- Trigger: `config` with a `thread_id` and no `checkpoint_ns` key, plus `before`/`limit`. The reviewer's fixture
  does exactly that. I believe LangGraph's own `get_state_history` passes `checkpoint_ns` (default `""`), which
  takes the single-namespace path that pages correctly; that is from memory of LangGraph, not read here.
- The reviewer is candid that LangGraph's reference `InMemorySaver` has the same omission. I did not read the
  upstream package.
- Sibling: `config=None` (all threads) sorts by thread first, so the same cursor skips across threads.
- Criteria need care: a global newest-first order across namespaces means sorting on the id segment, and it then
  diverges from the upstream reference saver's order. That is a deliberate choice to state in the README.

### R21-4 strands-read-reserves-session — CONFIRMED — MEDIUM (their Medium)

- `strands-session-mycelium/src/strands_session_mycelium/store.py` (unchanged at HEAD, package now 0.1.1):
  - `_generation` 353-368: when `_decided(key)` is `None` it calls `_claim(key, uuid4().hex)`, a
    `consistent_set`, i.e. a permanent consensus decision. Its docstring: "established by whoever needs it first".
  - Reached from reads: `_read_versioned` 425 (`read_agent`, `read_multi_agent`), `read_message` 649.
  - `create_session` 480-486 refuses when the claim is decided: "was created before … or deleted".
- The README (lines 121-127) says a session's claim is permanent and a deleted id is not reused. It does not say
  a read establishes one. So the lazy establishment is intended for writers; its reach into reads is a defect
  against the README's own "a reader … writes nothing" (line ~131).
- Consequence is permanent: the id is burned for the fleet, no API releases it.
- Realism: Strands' session manager reads the session first (no claim), so the ordinary flow is safe. The
  trigger is a caller that probes an agent, message or workflow under an id before creating the session.
  Narrow trigger, irreversible effect.
- Siblings the ticket does not list: `list_messages` (`store.py:691`) also calls `_generation` on an unused id;
  and any of these reads under a token without `consensus:write` raises the non-transient `SessionException`
  from `_claim` (341-345) instead of returning absent.
- Criteria are consistent with the design (a read-only `_decided` lookup on read paths; keep pending-record
  recovery when a generation exists).

### R21-5 two-editions-hide-requirement-gap — CONFIRMED — MEDIUM (their Medium)

- `src/agent/capability_handle.rs:277-282`: `kv_key = "req/{node}/{ns}/{name}"`, opacity key
  `"sys/load/{node}/req/{ns}/{name}"`. The filter (schema, attributes) is in the value only (285-288).
- `mycelium-wasm-host/src/stem.rs:324-327`: one `declare_requirement` per `[[requirement]]`, no duplicate check.
  `src/capability_config.rs:1306` refuses a duplicate `[[activation]]` ("declared twice"); nothing equivalent for
  requirements.
- `src/agent/emergent.rs:175-188` (`detect_coverage_gaps`): resolves the filter in the one value present. Two
  persist tasks write the same key on the same interval, so which filter is visible is last-writer-wins, which
  matches the reviewer's run-to-run variation (2/4, 4/4, 3/4). Cause exact.
- Key shape is documented (`src/lib.rs:125`, `docs/wiki/dev/owner-signed-records.md:238`) but nowhere is "one
  requirement per name per node" stated, and the loader accepts two.
- Wider than the ticket:
  - It is not specific to `schema_id`. Any two `declare_requirement` calls on one node with the same ns/name and
    different filters collide, from the public Rust API as well as the unit file.
  - Each `RequirementHandle` owns a persist task that tombstones the key on drop (`mycelium-core/src/kv_persist.rs`
    84-143). Dropping one handle withdraws the shared record until the survivor's next tick.
  - `demand_snapshot` (`src/agent/demand.rs:27-39`) counts demanders by ns/name only, by stated design, so demand
    scoring is not hidden by the collision. I did not trace the provisioner's whole path; the ticket's scope
    (fleet view and diagnosis) is what I confirmed.
- Criteria: the second option (refuse conflicting declarations at load, as `[[activation]]` does) is cheap and
  needs no wire change. The first (retain both) needs a key that carries the filter's identity, which changes
  the `req/` key shape every reader parses (`parse_cap_key_or_warn`, `authz.rs:2373`, the shutdown sweep):
  a compatibility decision, though `shed_band` (`provisioner.rs:1288-1300`) already hashes a filter for a name.
  Neither conflicts with detection-not-prevention: the check sits in the loader or the capability layer, not
  Layer I.

---

## Could not verify by reading

- The run-to-run counts in R21-5 (which filter wins) and every timing or HTTP observation: these need a run.
- That LangGraph's `InMemorySaver` 4.3.0 shares the R21-3 behaviour, and that `get_state_history` always passes
  `checkpoint_ns`: upstream package not read.
- That the R20-2 sibling (`runtime.rs:937`) really activates damaged bytes end to end: read, not run.
- The reviewer's published-binary results (the v2.40.0 macOS tools): binaries not executed, by instruction.
