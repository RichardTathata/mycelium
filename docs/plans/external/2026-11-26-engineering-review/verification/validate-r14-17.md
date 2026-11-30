# Validation of the third-party review, Rounds 14-17 (12 tickets)

Validated by reading code only. Nothing was built or run; the reviewer's scripts, tests and binaries were read, not executed.
Repo: `the repository`, HEAD `542df4ae`; release compared with `git show v2.40.0:<path>`.

Files unchanged between v2.40.0 and HEAD (`git diff --stat v2.40.0 HEAD` empty): `mycelium-wasm-host/src/activation.rs`, `serve.rs`, `gateway.rs`, `activation_sandbox.rs`, `mycelium-core/src/kv_handle.rs`, `mycelium-core/src/ops.rs`. So every ticket in those files holds identically on both revisions. `stem.rs`, `runtime.rs`, `provisioner.rs` changed since the release, but none of the changes touches the code paths below (checked per ticket).

No GitHub issue or PR tracks any of the twelve (`gh issue list` / `gh pr list --search`, state all, about a dozen term sets). Nearest neighbours are named per ticket.

Not verified: the reviewer's observed outputs (I did not run anything), the exact response bytes in R14-01, the macOS status-71 cause in R15-02 / R16, and the coverage figures.

---

## R14-01 · A retired component handles a request after replacement (theirs: High)

1. **Verdict: CONFIRMED.** Defect, and the stated cause is accurate.
2. **Evidence.**
   - `Stem::stop` (`mycelium-wasm-host/src/stem.rs:675-691`) signals the ticker and awaits it. The ticker's exit path is `drop(prov)` (`stem.rs:538`).
   - `Provisioner` has no `Drop` impl (no `impl Drop` in `provisioner.rs` or `runtime.rs`). Dropping it drops `hosted: Arc<Mutex<HashMap<ArtifactId, HostedState>>>` (`provisioner.rs:203`), hence each `LiveHosted { _cap, installed, .. }` (`provisioner.rs:108-117`). `_cap` drops, which tombstones the advertisement (so discovery goes to zero, as observed). `installed: Box<dyn Installed>` is dropped without `uninstall()`.
   - `WasmInstalled` (`runtime.rs:723-733`) holds `serve: JoinHandle<()>`. Only `uninstall` (`runtime.rs:740-743`) sets `gone` and aborts it. A dropped `JoinHandle` detaches, so `serve_loop` (`runtime.rs:493`) keeps its `rpc_rx` on `cap.invoke/{ns}/{name}` (`runtime.rs:647-648`) for the life of the node.
   - The code says so itself, at the one place that handles it: `provisioner.rs:827-829`, "Dropping `installed` would NOT stop the serve path (JoinHandle drop detaches) — uninstall must be explicit." `withdraw` (`provisioner.rs:678-688`) does call it; the stop path does not.
   - The replacement stem registers a second receiver on the same kind. `provisioner.rs:1004-1008` documents that `deliver_to_handlers` fans out to both, "so every invocation executes on both components (double side effects)". That is the reviewer's observation: the old edition writes its receipt, and which reply the caller gets is a race.
3. **Holds at HEAD and v2.40.0.** `git show v2.40.0:.../stem.rs` has `drop(prov)` at 538; v2.40.0's `uninstall` is at `runtime.rs:603` (the ticket says 740 "applies to both revisions" — 740 is HEAD only; a citation slip, not a substantive one).
4. **Critique.** High is fair. The reproduction is realistic: public API only (`Stem::start` → `Stem::stop().await` → `Stem::start` on one running node), sequential, no test clock. The doc on `stop` ("Stop the provisioner's ticker and wait for it; declarations are retracted on drop") promises less than the reviewer assumes, but a retired component executing a new request with side effects is a defect under any reading. Acceptance criteria are proportionate and conflict with no invariant.
5. **Known?** Not tracked. The mechanism is acknowledged only in the comment at `provisioner.rs:827-829`.
6. **Sibling surface.**
   - Implicit drop: `impl Drop for Stem` (`stem.rs:694-703`) aborts the ticker, which drops `prov` the same way — same leak without even the awaited stop.
   - In-flight install: the install task (`provisioner.rs:775`) holds its own `Arc` of `hosted`; an install that completes after the provisioner is gone inserts `Live` into the orphaned map, then the map drops and the serve loop is detached again (the reviewer's first acceptance bullet covers this).
   - `Drop for Stem` does not abort `reprobe`, `serve` or `_peer_serve` either (only `stop()` does, `stem.rs:682-690`): a dropped stem keeps its `[[serve]]` reconcile task and re-probe task running.
   - The bridged MCP tool handle (`_mcp_tool`, `runtime.rs:732`) does drop, so the MCP door closes while the mesh door stays open: the two doors disagree.

## R14-02 · Queued readiness commands start after shutdown (theirs: Medium)

1. **Verdict: CONFIRMED.** Cause accurate.
2. **Evidence.** `Stem::stop` aborts the re-probe task (`stem.rs:685-686`). `reprobe_round` (`activation.rs:469-488`) creates one `tokio::spawn` per watched entry (`activation.rs:475`), each waiting on a semaphore of `REPROBE_CONCURRENCY = 8` (`activation.rs:370`). Aborting the outer task drops the `JoinHandle`s in `probes`, which detaches the inner tasks; they acquire permits as the running eight finish and call `spawn_blocking(reprobe_one)`, which forks the probe command. With 12 entries, 4 start after `stop()` returned — the reviewer's number.
3. **Holds on both** (file unchanged).
4. **Critique.** Medium is slightly high; I rate it Low-Medium. The effect is bounded (one round's queue, at most `PROBE_TIMEOUT` = 30 s each × `REPROBE_ATTEMPTS`), the commands are the operator's own probes, and their verdicts land in health flags nobody reads. It matters where a probe has side effects or runs against a replaced stem's runtime. The reproduction is realistic (public lifecycle; a 2 s `reprobe_every` and a gated shell probe). Criteria are reasonable; "define how shutdown handles probes already executing" is a fair design question — a `spawn_blocking` child cannot be cancelled without a kill path.
5. **Known?** No. #641's review (findings 7 and D) introduced the semaphore; shutdown was not in its scope.
6. **Sibling.** `Drop for Stem` never aborts `reprobe` at all (`stem.rs:694-703`), so on an implicit drop the whole loop — not just one round's queue — runs for the life of the runtime (it idles once `retain` prunes entries whose install is gone, `activation.rs:456`, but only after the installs are actually dropped).

## R14-03 · An unrelated transfer stalls a ready install (theirs: Medium)

1. **Verdict: CONFIRMED.** Cause accurate.
2. **Evidence.** The ticker loop (`stem.rs:495-536`) awaits `m.try_stage(&id, size_hint)` for every catalogue entry of a declared kind, one after another (`stem.rs:513-519`), and only then calls `prov.provision_round()` (`stem.rs:529`). `try_stage` (`http_source.rs:422-492`) pulls the whole artifact in ranges inline (`http_source.rs:455-467`), each range an RPC with the source's timeout (`mesh_source.rs:162`; default 5 s, `stem.rs:93`).
3. **Holds on both** (v2.40.0 `stem.rs:517` is the same await).
4. **Critique.** Medium is fair, and the reviewer understates it. The loop does not only delay "ready placements": everything `provision_round` does waits — the health pass that withdraws an unhealthy install (`provisioner.rs:953-971`), shadow promotion, the shed for a band over its ceiling — and so does `Stem::stop()`, which awaits the ticker. For a multi-GB blob the stall is the whole transfer, not one timeout. The reproduction (a holder that answers the size and holds a range behind a gate) is artificial in mechanism but equivalent to slow I/O. Stage-before-round is a recorded decision (`docs/plans/zero-gaps.md` D1, lines 102-103: "the ticker stages every catalogue entry before `provision_round`"), so the *order* is by design; nothing records that it is done inline on the provisioning task. Criteria are sensible (bounded concurrency, no duplicate transfer per content address).
5. **Known?** Adjacent, not the same: critique row L17 / CR7 (`docs/plans/external-critique-2026-11-12.md:123`, `:515`) — "Stems stage blobs before checking provenance", same lines `stem.rs:505-517`. CR7 will rework this loop, so the two should be fixed together. Combined with L17 the stall is reachable by any admitted member: an unsigned catalogue line of a declared kind is staged before provenance, so a peer advertising itself a librarian can hold every stem's provisioning for its timeout per attempt (the back-off, `stem.rs:711-739`, spaces attempts but each attempt still blocks).
6. **Sibling.** `StemSource::Store` (object store) goes through the same `DiskStagedSource::try_stage` and the same loop (`stem.rs:382-395`).

## R14-04 · Withdrawing one model removes a second model's live skill (theirs: Medium)

1. **Verdict: CONFIRMED.** Cause accurate; the root is one layer below where the ticket puts it.
2. **Evidence.** `serve::spawn` keeps `held: HashMap<usize, PromptSkillHandle>` by declaration index (`mycelium-wasm-host/src/serve.rs:28-33`) and drops a handle when its dependency goes (`serve.rs:60-61`). `register_prompt_skill` keys everything by `ns/name`: the backend registry insert overwrites the earlier backend (`src/agent/llm_handle.rs:59-60`), and it advertises `Capability::new(ns, name)` again (`llm_handle.rs:75-76`). Dropping the second handle removes the registry entry (the Arc-identity guard at `llm_handle.rs:88-92` matches, because the second backend is the current one) and drops its `CapabilityReg`, tombstoning the shared `cap/` key. The first declaration is still in `held`, so `serve.rs:32` never re-registers it. Validation refuses "two `[[activation]]`s for one `ns/name`" but has no such check for `[[serve]]` (`src/capability_config.rs:1266-1297`; the refusal list at `:156-157`).
3. **Holds on both** (`serve.rs` unchanged).
4. **Critique.** Medium is fair for the outcome, though I rate it Low-Medium on likelihood: two `[[serve]]` sections for one skill name in one unit is a configuration the docs never show. The asymmetry with the activation check makes this read as an omitted validation; the first of the ticket's two options (refuse at load, naming both sections) fits the project's "refused by name" convention and is the smaller change. Needs the `llm` feature. Reproduction uses the public parser and stem API — realistic.
5. **Known?** No.
6. **Sibling.** The core API itself: any embedder calling `agent.llm().register_prompt_skill` twice for one `ns/name` and dropping the later handle gets the same result — the Arc-identity guard protects "drop the OLD handle" only, and nothing protects the shared `cap/` advertisement.

## R14-05 · Activation rewrites literal text in a placement path (theirs: Low)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `expand` (`activation.rs:65-81`) chains `.replace("{path}")`, `{dir}`, `{artifact}`, `{ns}`, `{name}`, then `{rendered}`; each later pass re-scans text the earlier ones inserted. A placement directory containing `{name}` is rewritten inside the substituted `{path}`.
3. **Holds on both.**
4. **Critique.** Low is fair. A directory named with a literal placeholder is contrived, but the fix is small and the failure (activation fails with a wrong path, floor never met) is confusing. No invariant conflict.
5. **Known?** No.
6. **Sibling.** The same function expands probe argv (`activation.rs:276`, `:424`). A capability `ns`/`name` cannot contain braces? Not checked. The confine path expansion in `activation_sandbox.rs` (`{dir}`/`{path}` prefixes only) was not traced.

## R14-06 · Generated activation files survive uninstall (theirs: Low)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `render` writes `{path}.rendered` (`activation.rs:184-185`). `BlobInstalled::uninstall` removes only `self.path` (`runtime.rs:996-998`; v2.40.0 `:859-861`). Nothing else in `runtime.rs`, `provisioner.rs` or `stem.rs` removes a `.rendered` file (grep).
3. **Holds on both.**
4. **Critique.** Low is fair. The files are small text; they accumulate one per profile revision. One caution on the criterion "account for any remaining users of the same path": the rendered path is derived from the content address, so it has exactly one owner — unless R17-01 is resolved by aliasing, when two names would share it.
5. **Known?** No; the unit-file reference (`docs/reference/unit-file.md:339`, `:349`) describes the rendered copy and is silent on its lifetime.
6. **Sibling.** A failed activation also leaves the rendered file (render at `activation.rs:252` precedes the command; documented behaviour is that the placed file stays for the retry, `runtime.rs:795-796`, so this one is arguably consistent). Staging temp files were not examined.

## R14-07 · A process exit is recorded as a host timeout (theirs: Low)

1. **Verdict: CONFIRMED.**
2. **Evidence.** The hook classifies by substring: `if e.contains(DID_NOT_FINISH) { "command_timed_out" } else { "command_failed" }` (`activation.rs:262`), where `DID_NOT_FINISH = "did not finish within"` (`:93`). An ordinary exit's error embeds the child's stderr tail: `format!("{cmd} exited {status}: {}", err.trim())` (`:148`). A child that prints that phrase is recorded as a timeout.
3. **Holds on both.**
4. **Critique.** Low is fair. It is a trace-accuracy defect in a decision record, and the project sells that record ("records what it decided; a recorded run replays"), so it is worth fixing despite the contrived trigger. The constant's own comment (`:91-92`) shows the string match was a deliberate fix for an earlier drift; a typed runner outcome is the right repair.
5. **Known?** No.
6. **Sibling.** The same pattern one line earlier: `if e.contains("not placed") { "reference_not_placed_yet" } else { "render_failed" }` (`activation.rs:255`), where the render error embeds a path (`:163`, `:185`) — a placement path containing "not placed" turns an I/O failure into `reference_not_placed_yet`. Confined runs use the same runner (`activation_sandbox.rs:650`, `:882`), so they share the flaw.

## R14-08 · The loader accepts readiness qualifiers the stem ignores (theirs: Low)

1. **Verdict: CONFIRMED** (and the ticket states the by-design part correctly: name-only matching is what the reference documents).
2. **Evidence.** `ServeDecl::while_live: Option<CapDecl>` (`src/capability_config.rs:302`); `CapDecl` carries `schema_id` and `attrs` (`:812-819`). `is_live_here` builds `CapFilter::new(w.ns, w.name)` only (`serve.rs:14-18`). The reference says "`ns` and `name` of the install this skill waits for" (`docs/reference/unit-file.md:657`).
3. **Holds on both.**
4. **Critique.** Low is fair. It contradicts the project's own precedent rather than a contract: "Unknown keys are refused (review finding 3, #636)" for `[[activation]]` (`capability_config.rs:353`, tests at `:1906-1928`, `:2042-2043`; deprecations §49). "Reject with a field-specific error" is the option consistent with that.
5. **Known?** No.
6. **Sibling.** Neither `ServeDecl` (`:294`) nor `CapDecl` (`:811`) is `#[serde(deny_unknown_fields)]`, so a misspelt `[[serve]]` key (`max_token`, `while_liv`) is dropped silently — a misspelt `while_live` table makes the skill serve *always*. That is the same class #636 closed for activations and is worse than the ticket's case.

## R15-01 · The gateway returns `503 not written` for an applied publication (theirs: Medium)

1. **Verdict: CONFIRMED.** Cause accurate.
2. **Evidence.** `gw_publish` maps `false` to 503 `"not written"`, detail "the KV write was refused (size gate or a stopped node)" (`mycelium-wasm-host/src/gateway.rs:94-95`). `publish_installable` returns `kv.set(..)` (`catalog.rs:374-375`). `KvHandle::set` documents that `false` also means "the gossip channel was full or the shard has died (the local store is still updated in those cases)" (`mycelium-core/src/kv_handle.rs:64-73`); `kv_set` applies before the try-send (`mycelium-core/src/ops.rs:310-327`).
3. **Holds on both.**
4. **Critique.** The defect is real and it contradicts a stated project contract, which the reviewer did not cite: the hot invariant "An ack is a receipt that names its rung and nothing above it … a timeout is `DeliveryUnknown`, never a negative", and `docs/design/contracts-receipts.md:21`, which records exactly this conflation for `KvHandle::set`. The core gateway's KV route already uses the receipt path (`src/agent/http/kv.rs:84-97`, `kv_set_with_receipt`); the artifact gateway is a door that was not moved. On priority I rate it Low-Medium, below theirs: the reproduction sets `gossip_channel_capacity = 1` (default 1024, `src/config.rs:2262`) and injects a write on the same worker, the retry is idempotent and returns 200, and the reviewer says frequency is unmeasured. Criteria are right and align with the ack-rung rule ("a response need only promise the propagation state it can actually establish").
5. **Known?** The conflation is documented in the ADR (row 21); that this route reports it as a negative is not listed anywhere I found.
6. **Sibling.** `librarian.rs:140` ignores the same bool (harmless: the next sync re-diffs). The stated detail text is also wrong for the shard-dead case. The `mycelium-artifact publish` CLI (`src/bin/mycelium-artifact.rs:79`) was not traced.

## R15-02 + R16 update · Seatbelt startup status overstates backend readiness (theirs: Medium "for deployment diagnostics", kept at Medium in Round 16)

1. **Verdict: CONFIRMED as a diagnostics gap; the safety property holds.**
2. **Evidence.** For Seatbelt, `backend_for` checks the OS and that `/usr/bin/sandbox-exec` exists, nothing more (`activation_sandbox.rs:140-154`); `assess` turns that into `Confined` (`:132-138`); `confinement_guarantee` reads `Enforced` when no activation is `Unconfined` or `Refused` (`:910-935`). The Landlock arm does ask the kernel (`linux::available(..)`, `:164`), so the two backends differ, and `assess`'s doc ("as built and as the kernel answers now", `:129-131`) is true only of Linux. When the launcher fails, the activation goes through the ordinary runner (`:650`) and is recorded as `command_failed`, not `confinement_unavailable`.
   - Against the docs: `docs/features/confined-activations.md` says `enforced` "when every `[[activation]]` names a profile **this node can apply**", and `docs/reference/unit-file.md:470-472` defines `confinement_unavailable` as "the platform cannot apply the profile". In the reviewer's environment both statements are false as reported.
   - What still holds: the what-is-proven row ("runs under the confinement profile its unit file names, **or not at all**", `docs/operations/what-is-proven.md:51`). Nothing ran unconfined; the provider stayed unpublished.
3. **Holds on both** (file unchanged).
4. **Critique.** I rate it Low. The environment is the weak point: `sandbox_apply: Operation not permitted` with status 71 from Apple's own reference invocation is what a process sees when it is *already inside* a Seatbelt sandbox (profiles do not nest). The same host also refused the socket-table and TCP-owner queries (Round 14 and 17 READMEs), which fits a sandboxed test harness rather than an ordinary Mac. The reviewer says the cause is not established; I cannot establish it by reading either. So the realistic exposure is a stem launched from inside another sandbox (an agent harness, an App-Sandbox parent), not a stock deployment. The criteria are reasonable in shape, but "report backend availability separately" implies a launch probe at start (run `sandbox-exec` on a trivial profile) — cheap, and it would mirror what `linux::available` already does.
   - **Does Round 16 change the picture?** It narrows it and does not raise it. It adds (a) the project's own hosted macOS CI logs showing live Seatbelt enforcement at both commits — closing the reviewer's own Round 15 gap, and confirming the backend works on a capable Mac; (b) the official v2.40.0 binary reporting `enforced` in the restricted context — the same code path, so no new information about the defect. Net: the finding is confirmed as environment-specific. Keeping it at Medium is not supported by the new evidence; Low is.
5. **Known?** No. No doc mentions nested sandboxes or a launcher that cannot apply a profile.
6. **Sibling.** `Stem::activation_confinement` and the start-up log line (`stem.rs:547-566`) report from the same `assess`. `native_backend_or_skip` (`activation_sandbox.rs:941+`) uses `assess` too, so a CI runner in that state would run the live tests and fail them rather than skip — the safe direction.

## R17-01 · Two signed capability names for one content address; only the first is served (theirs: Medium)

1. **Verdict: CONFIRMED.** Cause accurate. The restriction is deliberate in code; that it is silent is the defect.
2. **Evidence.** The catalogue key includes ns, name and digest (`catalog.rs:362-369`), so both rows are kept. The provisioner's state is `hosted: Arc<Mutex<HashMap<ArtifactId, HostedState>>>` (`provisioner.rs:203`), and `is_hosted` asks by digest alone (`:712-714`). The presence floor: `if candidates.iter().any(|e| self.is_hosted(&e.artifact))` → record `already_hosted`, `continue` (`:1141-1146`). The demand path does the same (`:1012-1017`), and `try_start_install_as` again (`:750-752`, `:760-762`). The record's reason says "already hosted" for a capability no one provides. A test comment acknowledges the restriction: "one node hosts one content address once, so the same bytes cannot be catalogued twice here" (`provisioner.rs:2149-2150`).
3. **Holds on both** (v2.40.0 lines 203, 712, 1141 identical).
4. **Critique.** Medium is fair. The reproduction is realistic (two valid signed rows, public provisioner, also the shipped binary). Of the ticket's two options, supporting aliases is the larger one: `BlobRuntime` places at `{place_dir}/{artifact-hex}` (`runtime.rs:915`) and `uninstall` removes that file (`:997`), and `withdraw` is keyed by digest (`provisioner.rs:678`), so two names would share one placed file and one teardown — the ticket's third bullet sees this. Naming the conflict in the trace (a distinct reason, the other capability named) is the small, honest fix. No conflict with an invariant; "detection, not prevention" favours exactly that.
5. **Known?** Partly. #738 (`fix-stem-kinds-and-floor`, review of #736, defect B) fixed the *untrusted* form — "an untrusted line naming an artifact this node already hosts for something else, which held the floor at `already_hosted`" (`provisioner.rs:1138-1140`, test doc `:1711-1716`). The trusted form was left. Not in `what-is-proven.md`, `artifact-library.md` or any feature page.
6. **Sibling the reviewer missed.** The floor check is `any`, taken before the cheapest-candidate choice. So if name X has two trusted candidates, X→D1 (hosted here as Y) and X→D2 (not hosted), the floor for X stops at `already_hosted` and D2 is never tried. One trusted publisher re-using another capability's bytes under X therefore blocks X on every node hosting Y, even where a different valid artifact exists. That is the #736 defect B shape with a trusted signer.

---

## The reviewer's method

**Strengths.** Every ticket's cause checked out against the source, with correct file and (nearly always) line citations on both revisions. Reproductions use the public API, pair each failure with a passing control, and state their own limits (frequency unmeasured, scheduling-dependent reply, cause of the macOS restriction unknown). Tickets separate symptom, cause and acceptance, and several acceptance lists anticipate the sibling case (implicit drop, shared placed bytes).

**Weaknesses.**
- Priorities lean high where the trigger is engineered: a one-slot gossip queue (R15-01), a host that cannot apply any Seatbelt profile (R15-02), a directory named `{name}` (R14-05). These are valid inputs, but the tickets rate the outcome, not the likelihood.
- The reviewer's macOS host looks sandboxed (three separate OS refusals across rounds). That makes R15-02 a finding about that context and leaves Round 16's "keep at Medium" unsupported by its own new evidence.
- Tickets stop at the reproduced path. Larger siblings sit one grep away: `Drop for Stem` aborting nothing but the ticker (R14-01/02), the whole provisioning round and `stop()` blocked by staging, not only a ready install (R14-03), `[[serve]]` taking any unknown key (R14-08), the `any`-candidate floor block (R17-01), the second substring classifier (R14-07).
- The project's own documents are barely used. R15-01 does not cite the ack-rung contract it violates (`contracts-receipts.md` row 21), R14-03 does not connect to L17/CR7 in the critique plan, and R17-01 does not mention #738, which fixed the untrusted half of the same defect.
- One citation slip: R14-01 gives `runtime.rs:740` for both revisions; at v2.40.0 it is `:603`.
