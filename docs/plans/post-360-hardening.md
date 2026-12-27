# Post-360 hardening — the next batch, and consensus as a protocol, not a service

**Status:** adopted 2026-10-10, rev 1.13 (2026-10-19: the v2.36.0 cut — #641–#651 released in 2.36.0, the step-5b reviewer's corrections applied (L's and M's `env` placement, M's not-built list and seam count, `ae.preflight` revision 4); rev 1.12, 2026-10-18: the four PRs merged after the v2.35.0 tag recorded as delivered, then unreleased on `main` — M's re-probe follow-up (#641), R (#643), the activation egress proxy for L and M (#644) and K2 (#642), K2's block written in §3.5; the OpenShell backend decided *skip for now*, §3.6; rev 1.11, 2026-10-17: rows L and M — the activation-command credential, limits by hostname and a live network allow-list — delivered by the activation egress proxy, #644, §3.5; rev 1.10, 2026-10-16: the v2.34.0 cut — F2, S and T closed on evidence in §3.5 by an independent reviewer, T's block written then, its `dev` log line *not built*; rev 1.9, 2026-10-13: the v2.33.0 cut — every row since 2.32.0 closed on evidence in §3.5, and the table's state markers moved; rev 1.8, 2026-10-12: Φ closed; P5, J, I, H, E and F delivered; rows K, L, M added from the Strands Box comparison; rows N, O, P added — Strands agents on Mycelium, after an `a2a-sdk` probe; Q delivered; rows S and T added). **R0 was released as v2.32.0 (2026-10-11)**, delivering rows **G, P3, C, D,
P1, A (with C1, C2), B (as narrowed 2026-10-11) and P2 (without migration, as decided 2026-10-11)**; R0's private re-pin landed as private #29. **v2.33.0 (cut 2026-10-13) delivers rows Φ (#607), P2's migration (#606, with #604 and #605), J (#608), P5 (#610), H (#609), E (#613), F (#611, with its window — the flip is F2), Q (#616) and, in the private repository on that pin, I (private #30)**; its private re-pin landed as private #31 — each closed on evidence in §3.5. **v2.34.0 (cut 2026-10-16) delivers rows F2 (#624), S (#623) and T (#622)**, with three §3.6 follow-ups (#627–#629) and
the wasmtime/rustls advisories (#625). **v2.35.0 (cut 2026-10-17) delivers rows K (#638), L (#637), M (#636, partly),
N (#633), O (#634) and P (#635).** **v2.36.0 (cut 2026-10-19) delivers** M's re-probe follow-up (#641), R
(#643), L's activation-command half and M's hosts and live allow-list by the activation egress proxy (#644), and K2
(#642) — each in §3.5. Open: each delivered row's own *not built* list (§3.6). It follows the 2026-10-09 360 review and the eleven
PRs that addressed its must-do list (#582–#592, private #28); those are recorded in the CHANGELOG and are not
repeated here. Rows close on evidence (verification policy rule 2): a row is closed by quoting each promise next to
the code or test that delivers it, and a promise that is not delivered is written *not built*.

## 1 · Why one plan

After the 360 review's must-do list was fixed, three sources were left with open items: the review's own lower-tier
findings, the independent adversarial reviews of the fix PRs (each recorded a stated limit or a follow-up), and an
external review of 2026-10-10. This plan puts them in one order, and records one decision about consensus that
shapes several rows (§2).

Every row follows the standing rules: the regression test is written first and seen to fail on the unfixed code;
every entry point that reads or writes the changed thing is enumerated, with the grep; an independent adversarial
review runs before merge; a behaviour change carries a CHANGELOG entry and, where a client can notice, an upgrade
note.

**Out of scope, by decision:** the 100-node nightly scale runner (V1 in [`what-is-proven.md`](../operations/what-is-proven.md)).
It needs a machine rather than a commit, and is deferred, not dropped.

## 2 · Consensus is a protocol, never a service

The question (2026-10-10): is a full Paxos at Layer III counter to the philosophy? **No.** [`philosophy.md`](../philosophy.md)
§ *Anderson — More Is Different* already allows it: an emergent layer adds laws of its own level — "ballots,
quorums, roles, listeners, an explicit lifecycle — protocol machinery is what protocols are made of" — and may hold
transient broken-symmetry states. Coase's firm is the analogy: coordinators emerge where coordination pays and
dissolve when it stops paying. The 2.30.0 prepare phase and the durable acceptor record are inside those bounds.

The constraint is the corrected litmus's *may never* column, not how rich the protocol is. The line this plan draws
explicitly:

- **A consensus protocol is legitimate.** Whichever nodes participate in a group run it; roles form per ballot; the
  coalition dissolves when the decision completes; its state is ordinary keys and signals; Layers I and II know
  nothing of it.
- **A consensus service is the coordinator trap.** A fixed tier of nodes that everyone else must reach in order to
  agree — the etcd or ZooKeeper shape — is "symmetry breaking baked into the laws": permanent, privileged and
  load-bearing. No deployment shape, configuration default or documentation may make a named node set the place
  agreement happens.

Four places strain that line today, and the rows in §3 address each:

| Strain | Why it crosses or approaches the line | Row |
|---|---|---|
| `elect_leader` commits permanently, with no lease and no release path; a dead leader is reported for ever | a role that escapes evaporation | C1 |
| acceptor memory is never collected (and since #585 is durable) | an output that does not decay ("mandate TTL applies to decisions too") | C2 |
| item 2, a fixed electorate for safety-sensitive consensus, could harden into "these nodes are the consensus nodes" | a designed-in privileged node set | P2 |
| the forged-floor finding tempts a Layer I write guard on `consensus/` | the substrate learning a Layer III law | held: #591 added tripwires above, no guard below |

## 3 · The rows

### 3.1 · Before the batch

| Row | Scope | Promises | Depends on |
|---|---|---|---|
| **R0** — *released: v2.32.0 (2026-10-11; private re-pin #29)* | Release **2.32.0** once the merge train (#582–#592) is merged | the release runbook (`RELEASING.md`), step 2b on the branch released from; upgrade notes checked as one set (the deprecation windows from #585 and #587, `SystemStats`/`ConsensusResult` fields, `/api/tuple`, `rpc/respond`, `mycelium-reason` 0.8.0, the three SDK versions); the private companion re-pinned with `COMPATIBILITY.md` updated | the train |
| **Φ** — *delivered 2.33.0 (#607), §3.5* | Philosophy: "protocol, not service" | a paragraph in the corrected-litmus section stating §2's line, and the deployment rule that no shape may make a named node set the place agreement happens; the wiki's runtime-invariants page cites it | — |

### 3.2 · The external review's items (2026-10-10)

| Row | Scope | Promises | Depends on |
|---|---|---|---|
| **P1** — *delivered 2.32.0 (#598), §3.5* | Refuse an exposed, unauthenticated gateway | `start()` refuses by name when the gateway binds a non-loopback address with no credential model (no token, no token table, no `[oidc]`), unless an explicit insecure opt-in is set; the opt-in warns once at start; the guarantee report and the secure profile reflect it; loopback development is unchanged | R0 |
| **P2** — *delivered 2.32.0 without migration (#601); the migration 2.33.0 (#606), §3.5* | A consensus electorate is a governed group | safety-sensitive consensus (the threat model §7 supported profile) requires a governed group, whose membership moves only through a governance route; the secure profile checks it; the electorate is named as a group, never as node identities; versioned electorates with joint-consensus transitions are recorded as protocol work for a later plan, not built here. **Two tensions P2 must resolve** (found while recording the decision, `docs/design/consensus-electorate.md`): (a) *governed is not fixed* — the opt-in `MembershipGovernor` exists to resize a governed group, a membership intent lapses after 5 minutes without re-publication, and the electorate floor after 30 s, so P2 must define an electorate group that does not resize while a slot is open (or exclude the governor from electorate groups); (b) the current §7 profile names voters by node identity (`declare_trust(group, &[NodeId])`), which D1 rules out as the *name* of an electorate — decide whether trust slices stay underneath as the vote filter. The gateway-only governance boundary (an embedded `join_group` or a `grp/` write still moves a governed group) is part of P2's scope. **The maintainer's decisions (2026-10-11), recorded on #601:** after its round-4 review, **freeze membership** — an electorate group's members never change once its genesis is decided (the live one-member steps with a drain before each, rounds 2–3, were removed); and after its round-5 review, **P2 ships in 2.32.0 without migration** — changing an electorate's members (retire into a successor that carries its decisions, built in rounds 4–5) is not built in that release; **delivered after it** as a migration that terminates — close, enumerate, carry, complete — with the default moving by retirement (`docs/design/consensus-electorate.md` §8.3, §4.2). | R0 |
| **P3** — *delivered 2.32.0 (#596), §3.5* | `#![deny(unsafe_code)]` in `mycelium-core` | the one production site (`erasure.rs`'s volatile key wipe) replaced by `zeroize` (already in the tree) or carried as a single scoped `#[allow]` with its justification; test-only `set_var` sites scoped likewise | — |
| **P5** — *delivered 2.33.0 (#610), §3.5* | Split `src/agent/http.rs` (8,394 lines at the review; 9,889 at the split) by route family | behaviour-preserving; one shared authorisation-and-evidence layer every family goes through; the cross-door tests (the C7 bypass matrix, the public-surface check, the scope table) unchanged and green; the lock-order table and `required_scope` still complete | R0; before row E |

### 3.3 · The batch

| Row | Scope | Promises | Depends on |
|---|---|---|---|
| **A** — *delivered 2.32.0 (#600), §3.5* | Locks and leases (with C1, C2) | a released lock whose tombstone was garbage-collected is not re-committed to its old holder; a reopened lease does not adopt the expired holder's value before the decided floor arrives; a late COMMIT does not re-stamp a released lock fleet-wide; **C1** `elect_leader` is lease-based by default with a release path (permanence stays available, opt-in); **C2** acceptor state is collected once its decision or lease is over, without weakening the promise a live slot depends on | #585, #591 merged |
| **B** — *delivered 2.32.0 as narrowed (#602), §3.5* | Core resource bounds | a handshake and idle timeout on the gossip accept path, and read-progress bounds with a 1 KiB/s floor — **the accept path is bounded against silent and slow connections; an attacker that keeps talking can hold the connection slots it obtained from free permits**, mitigated by mTLS (a non-member fails the handshake within `handshake_timeout_ms`) and an opt-in per-source cap (narrowed by the maintainer's decision, 2026-10-11, after review rounds 3–5 of #602 found connection preemption could displace honest peers); connect, write and flush timeouts on the outbound writer, and no unbounded pile of anti-entropy replies behind a stalled peer; one stalled SSE or serve subscriber cannot veto admission of its kind node-wide; the signal log is bounded per sender-chosen kind; a stopped agent leaks no task context (`RpcRequestRx` ends at shutdown, as its doc says) | R0 |
| **C** — *delivered 2.32.0 (#597), §3.5* | Companion WALs (tuple space, blackboard) | compaction is crash-durable (temp file and directory fsynced); a torn or undecodable record poisons the writer and is refused at open rather than silently dropping every later record; one owner per file | R0 |
| **D** — *delivered 2.32.0 (#599), §3.5* | WASM execution limits | epoch interruption bounds a guest call; guest code runs off the runtime's worker threads; a trap does not recompile the component on every call | R0 |
| **E** — *delivered 2.33.0 (#613), §3.5* | Gateway remainder | client-supplied timer periods (`interval_secs`, `lease_secs`) bounded; the log-group subscribe keeps the core's `(hlc, key)` tiebreak and saves the group offset only after the entry is sent (today it saves first, so an entry in flight when a stream drops is never re-sent — found by row G); the mailbox deletes an entry only after the client has it (today it tombstones on entering the 256-slot channel, so a dropped stream loses queued events — #595's review); prompt keys cannot alias across `ns`/`name` (`prompts/{ns}/{name}` with a `/` in either); the caller envelope binds freshness (a replay inside the window *not built* in 2.33.0 — no nonce cache; delivered after 2.34.0, §3.6) | P5 |
| **F** — *delivered 2.33.0 (#611), §3.5 (window; the flip is F2)* | Wire and crypto, one MINOR with a window | a TLS node refuses unsigned `Data` frames; the removal check reads a peer's key structurally, not by byte-scanning the certificate; KV `SignedData` is domain-tagged; each change carries a mixed-fleet window and an upgrade note in the 2.30.0 shape; the #585 and #587 windows close in the same MINOR (#587 opened none — §3.5 F) | R0, ideally its own release |
| **F2** — *delivered 2.34.0 (#624), §3.5* | The refusal unconditional (the MINOR after F) | a TLS node refuses an unsigned `Data` frame and a bare KV `SignedData` signature whatever `kv_require_signed_frames` says (the setting retired or kept as a no-op, stated); the window counters `kv_unsigned_frames_accepted` and `kv_untagged_signatures` stop rising or are removed, stated in `deprecations.md`; `mesh.signed_writes` resolves `enforced` under `[tls]` and is considered for `secure-single-domain`'s required set; the anti-entropy residual (an unsigned, authorless `StateResponse`) is either closed or restated | F released |
| **G** — *delivered 2.32.0 (#595), §3.5* | SDKs | Python whole-second timeouts and a non-truncating tuple `take`; path segments escaped; TypeScript `SupersededError`; one `scatterGather` default, documented; SSE reconnect is designed with a gateway resume point or recorded as not built | R0 |
| **H** — *delivered 2.33.0 (#609), §3.5* | Companions | the commitment deadline judged on the log's clock, not the offerer's — **delivered as the declarer's signed close** (no clock in the log is offerer-proof, §3.5); `award_of` verifies before it reports (the declarer pinned by the caller; the unverified path stated, *not built*); the reason blob store bounded in total (eviction *not built*); caller-chosen `run_id` validated | R0 |
| **I** — *delivered with 2.33.0 (private #30), §3.5; Cedar narrower* | Private repo P3s | RA5 correction chains and competing corrections; attempt keys carry the operation id; a lock-order table; the outbox directory fsynced at create; Cedar policies schema-validated at load; the CI pin check refuses `[patch]`, `rev =` and multi-line tables | R0's re-pin |
| **J** — *delivered 2.33.0 (#608), §3.5* | Hygiene | the sim-seam gate's test-skip bug (the one the KV gate fixed in #591); every feature and bench linted or built by some CI step; the two CI jobs on `stable` pinned; unreferenced public items deprecated, not removed (nothing is removed on the 2.x line); only the duplicates that disagree are unified (`hex_line`'s whitespace, `now_ms` copies outside the seam) | — |
| **K** — *delivered 2.35.0 (#638), §3.5* | Policy over history | the action evaluator can decide on what an actor has already done, not only on the request: a bounded, read-only history view (the actor's recent decisions and executions from the evidence journal — `src/agent/evidence_journal.rs`) reaches `ActionEvaluator::evaluate` beside the envelope (`ActionEnvelope`, `src/agent/action_evaluator.rs:101`, which today carries no history); a rule such as *at most three posts in ten minutes* is expressible and tested in the reference evaluator and the AE contract suite (`mycelium::ae_contract`); the scope of a count is stated by name — **per node** (the journal is node-local and never gossiped) unless the design question in §5 is decided otherwise; a history that cannot be read is `Indeterminate`, never an empty history; replay records the history view as a decision input | design question §5 |
| **K2** — *delivered 2.36.0 (#642), §3.5; not built: signed tally entries; the Cedar adapter's cases met at the v2.36.0 re-pin (private #33); #653's bounds cases wait on the next* | Fleet-wide history scopes | a history-limited rule names its scope, the policy choosing per rule (`Rule::at_most(n, w).scoped(scope)`), and the per-point count (`HistoryScope::EnforcementPoint`) stays the default; **a consensus counter, exact** (`HistoryScope::FleetConsensus`): each permit claims a slot in an agreed counter by a consensus write before it is admitted, so the fleet admits at most N in the window across two or three gateways under concurrent calls, and without a quorum the rule decides `Indeterminate` (fails closed) — a consensus round per limited call; the counter's slots are an owned namespace, decided by the electorate the exclusive verbs use (`exclusive_default` under `consensus_require_electorate`), expire with the window, and their growth is stated exactly (a seat's records are kept for good by row A's design, so the reference evaluator requires a named actor; #642's review, finding 4); a claim holds up no other call (finding 1) and a seat admits at most once a window (finding 2); **a gossiped tally, approximate** (`HistoryScope::FleetTally`): each enforcement point publishes its counts per actor and rule — never the records — and a limit reads the fleet sum, available without a quorum; it is detection, not prevention, stated on every such decision with its freshness and coverage; unknown or stale coverage is not established, never empty (the strict-eligibility house style; the governors' confidence bound reused); what the keys make visible fleet-wide, and to whom, is stated — an opaque, policy-declared counter id and the actor's digest, never the rule's operation or resource (finding 5); every member publishes a heartbeat from start, and a member without one is unknown coverage (findings 3, 6); the scope, the seat or tally, and its coverage are on the evidence record (`HistoryInput`); the AE contract suite's clause and cases extend, and the private Cedar adapter handles the new cases on its next re-pin | K |
| **L** — *delivered 2.35.0 (#637), §3.5; the activation-command half delivered in 2.36.0 by the activation egress proxy (#644), §3.5* | Credentials attached at egress | a secret need not enter a component's or an activation command's environment: an outbound request names a credential binding, and the egress gate (`EgressPolicy`, `mycelium-core/src/config.rs:280`, which today checks the host and every redirect hop) attaches it on the way out — bearer, header and basic forms at least — only to the host the binding names; a redirect off that host drops it; the binding's use is counted and its value never logged, traced or written to the evidence journal; the places a secret is read into the node today (`[[serve]].api_key_env`, federation credentials, an activation command's environment) are listed and each either moved behind a binding or stated as unchanged *From NVIDIA OpenShell (2026-10-12):* the component holds an opaque placeholder and never the value — the gate resolves the placeholder only at an endpoint the binding authorises — so a leaked environment or log carries nothing usable. | — |
| **M** — *delivered 2.35.0 (#636), with the re-probe follow-up (#641) and hosts and the live allow-list by the activation egress proxy (#644) in 2.36.0, §3.5; not built (the OpenShell backend decided *skip for now*, 2026-10-17, §3.6): the OpenShell backend, resource limits, limits by address and by path; under Landlock the proxy's port is open on any address* | Activation commands confined | an `[[activation]]` command — today "not a sandbox: there is no allowlist and no confinement" (`docs/reference/unit-file.md:276`) and run with the stem's privileges — can be run under an OS confinement profile the unit file names (macOS Seatbelt first, Linux namespaces/Landlock or seccomp where available): filesystem access limited to the placed artifact's directory and declared paths, network limited to declared hosts or none; a profile the platform cannot apply refuses the activation by name, never runs it unconfined; the unconfined default stays, stated, and the guarantee report says which applies *From NVIDIA OpenShell (2026-10-12):* a profile's filesystem and syscall limits are fixed for the activation's life and its network allow-list may change live (OpenShell's split: filesystem and process locked at creation, network hot-reloadable); OpenShell itself (containers, seccomp, an unprivileged identity; needs Docker) is a candidate backend for a stem, beside a native Seatbelt/Landlock profile, rather than something to rebuild. | — |
| **N** — *delivered 2.35.0 (#633), §3.5* | A2A at the current specification | an A2A client built on the current `a2a-sdk` (1.2.2, the library Strands Agents uses) reaches Mycelium's skills through `/a2a`, with the same authority as today — **the 2026-10-12 probe found it cannot**: the card is served only at `/.well-known/agent.json` (the SDK reads `/.well-known/agent-card.json`, 404); the card's `url` is the node's **gossip** address, not its gateway, and omits `/a2a` (`src/agent/a2a.rs:445`, so the SDK's `send_message` failed with a network error); the methods are the pre-0.2 `tasks/send` / `tasks/sendSubscribe` / `tasks/get` / `tasks/cancel` (`SendMessage` and `message/send` both answer `-32601`); and the skill is chosen by a Mycelium-only `skillId` parameter that a standard client never sends. Promises: the card at `/.well-known/agent-card.json` (the old path kept for one release), naming the gateway's own URL and scheme (https under `gateway_tls`) with `/a2a` and its supported interfaces and protocol versions; the A2A 1.0 methods (`SendMessage`, `SendStreamingMessage`, `GetTask`, `CancelTask`) and the 0.3 names (`message/send`, `message/stream`) served beside the old ones, which stay for one release with a deprecation entry; a message reaches a skill without `skillId` (a declared default skill, or the skill named in the message's metadata — decided in the PR, stated on the card); every new method runs the same doors as `tasks/send` — the action evaluator, mandates, evidence, task ownership — and the C7 bypass matrix gains each new method; the probe becomes a CI test driving the real `a2a-sdk` client against a node | — |
| **O** — *delivered 2.35.0 (#634), §3.5* | A Strands session store on Mycelium | a companion package (Python, beside `langgraph-checkpoint-mycelium`) implementing Strands Agents' `SessionManager` over the Mycelium Python SDK, so an agent's conversation and state, and a swarm's shared memory, live in the fleet's KV rather than a file or a bucket; a save returns the SDK's receipt and its docs say which rung it names (a local application, not replication — the checkpointer's wording); an incomplete or unreadable session is an error, never an empty one; concurrent agents in one session do not lose each other's writes, or the limit is stated; its live suite runs in CI against a real node; pinned to a Strands release and re-checked when Strands changes the interface | — (N for the cross-host demo) |
| **P** — *delivered 2.35.0 (#635), §3.5* | A Strands fleet, demonstrated | a runnable example, in CI like the co-op demos, in which Strands agents on three Mycelium nodes plan one shared task (a constructive domain — food redistribution or a microgrid), keep their session and swarm memory in the fleet through O, and call fleet skills through `/a2a` (N): a call outside an agent's mandate is refused and the refusal is in the evidence journal; one node is stopped and the work resumes on another from the stored session; the README states what Strands provides and what Mycelium adds, and which properties the run shows versus which it does not | N, O |
| **Q** — *delivered 2.33.0 (#616), §3.5* | Revocation reaches every verifier | a key a node has revoked (`rotate_identity_on_compromise`, `sys/revocation/`) is filtered from the `peer_keys`-based KV `SignedData` verifier, from identity-proof chaining (`validate_and_merge_identity`'s trusted signer) and from the unsigned identity exemption (`connection::self_authenticating_identity`), not only from consensus and `known_verifying_keys`; a test that a `SignedData` signed by a revoked key is refused at a peer that has seen the revocation; `src/agent/revocation.rs`'s `revoke_key` doc made true (corrected in #611 to say what holds today) | — (independent of F2) |
| **R** — *delivered 2.36.0 (#643), §3.5; the Cedar adapter's cases met at the v2.36.0 re-pin (private #33)* | Inference routing as policy (decided a row, §5, 2026-10-17) | the action evaluator sees **where a routed call would go**: for each candidate the router considers, the destination (`llm/{model}@{provider}`) and its **locality** — in-domain (an engine on a fleet node) or external (an endpoint off the mesh), the provider's own declaration in its `llm-meta` ad, and *unknown* when it declares none, which a rule reads as not established, never as in-domain; the request's **data class** reaches the envelope with who declared it — a floor bound to the caller's verified principal, a client declaration that may raise it and never lower it, otherwise the most restrictive configured class; a policy can say *confidential may only reach in-domain models, public may go anywhere* in the reference evaluator's rule types, extended additively, and the AE contract suite states it (the private Cedar adapter handles the new clause, or declines it by name — *not built here; at the next re-pin*, and until then a Cedar-backed fleet has no class or locality enforcement); the preflight runs **per candidate, before the router commits**, so a classified request is routed to a permitted model when one exists and refused, naming every candidate and why, when none does; the evidence record names the class, the destination chosen and the candidates refused; every door by which a model call leaves a node is enumerated and each is covered or stated as not; a door that does not classify cannot pass a class rule; **not built, stated:** content inspection (the class is declared, never detected), observing a provider's backend, exfiltration through a permitted model | — |
| **S** — *delivered 2.34.0 (#623), §3.5* | Identity proofs on by default | `require_identity_proofs` defaults to `true` (today `false`, `mycelium-core/src/config.rs`; the `secure-single-domain` profile already requires it as `id.proofs_required`): a bare `sys/identity/{N}` key list without a proof is refused everywhere a node's keys are learned, closing the identity-poisoning residual rows F and Q state — a member writing its own key into another's identity, which still reaches the verify-only history set (forged audit history, a steered checkpoint anchor) and fully impersonates a node on a legacy certificate; a mixed-fleet window in the 2.30.0 shape (the MINOR that flips it says so; a node from before 2.3.0, which cannot prove, is cut off until upgraded, and `false` stays available as an explicit opt-out for that window and for TLS-less development fleets, where the setting is inert); an upgrade note in `deprecations.md`; the guarantee `id.proofs_required` resolves `enforced` by default; the 2.14.0 attempt that was reverted is re-examined first (the failure it was blamed on was not its doing) | — (best in the MINOR with F2) |
| **T** — *delivered 2.34.0 (#622), §3.5* | Say loudly when the CA key is on the node | the dev posture keeps the fleet CA's private key on every node (`auto_cert_dir`'s `ca-key.pem`, `mycelium-core/src/tls.rs`), so one compromised host yields every node's identity and revocation (row Q) cannot recover it; today this is only the guarantee `id.ca_key_off_node` resolving unmet, one line among the start-time report, worded for member removal alone. Promises: at `start()` a node that holds the CA key and runs no profile, or a profile other than `dev`, logs one prominent warning naming the consequence (a single host compromise compromises every identity in the fleet; key revocation does not recover it) and the remedy (`mycelium tls issue` on a separate CA host, then `[tls] cert_pem` + `key_pem` on the node — `docs/operations/cert-rotation.md`); the `id.ca_key_off_node` guarantee text names identity compromise and revocation, not only removal (catalogue regenerated); `dev` states the trade-off rather than warning; the quick-start and production-readiness pages say which posture they set up; a test pins the warning on and off | — |

### 3.4 · Documentation follow-through

A row is not closed until the documents that describe its subject say what the code now does. Several pages record a
position as *planned* or *not built* (the consensus electorate decision record `docs/design/consensus-electorate.md`,
the proof ledger, the threat model, the guide, the FAQ, the wiki); each must be flipped in the same PR that delivers
the change, or the row stays open. In particular:

| When this lands | Update |
|---|---|
| **P2** (governed electorate required) | the decision record's *enforced today* section; `what-is-proven.md`'s "Agreement across an electorate change" row (move what is now gated); `threat-model.md` §7; `guide/04-consensus.md` § *Discovery is not an electorate*; the FAQ answer; the wiki runtime-invariants page |
| **C1** (leased leadership) and **C2** (acceptor state decays) | the decision record and philosophy's "protocol, not service" paragraph (strike *not built*); `guide/04-consensus.md` on `elect_leader`; `runtime-invariants.md` § *Acceptor memory* |
| **P1** (exposed-gateway refusal) | README's and `positioning.md`'s default-posture sentence; `production-readiness.md`; `configuration.md`; the guarantee catalogue golden |
| **F** (wire and crypto MINOR) | `deprecations.md` (close the #585/#587 windows — #587 opened none, §3.5 F); the threat model's Boundary A; `what-is-proven.md`'s KV `SignedData` residual |
| **every row** | the CHANGELOG entry, a dated wiki `.log/` entry, and any `what-is-proven.md` row the change moves between tables |

The next `doc-coverage` run after each MINOR checks this table: a page still saying *not built* for a delivered row is a
calibration entry.

**P2's row, checked at the cut (2026-10-11):** the decision record's *What is enforced today* (§3) carries a
*Since P2* block — the electorate requirement, identity pinning and freezing, nothing resizing an electorate group, the
cross-group refusal, the profile — and its §4.1 table, which still read *not built* for P2, now reads *delivered in
2.32.0, without migration* (fixed at the cut); `what-is-proven.md` moved "Agreement across an electorate change" out of
the third table, adding the gated row to the first and "Changing an electorate's members — not built" to the third
(its *unreleased* marker moved to 2.32.0 at the cut); `threat-model.md` §7 names the electorate group and
`consensus_require_electorate` as the supported profile; guide 04 § *Discovery is not an electorate* states the
requirement and the frozen membership; the FAQ's electorate answer likewise; `runtime-invariants.md` § Layer III has
the *Since P2* paragraph — all in #601 except the two markers fixed here.

**C1/C2's row, checked at the cut (2026-10-11):** the decision record `consensus-electorate.md` (*Roles and outputs
decay* — "rows C1, C2 — **delivered**, PR #600", and its §4.1 table); philosophy's "A protocol, not a service" paragraph
("post-360 plan rows C1 and C2, delivered" — no *not built* left for them; P2's *not built* stayed, correctly, until #607 struck it once the migration had landed, #606); guide 04
(`elect_leader` "**Leased** (30 s by default, since 2.32.0)", `elect_leader_with`, `release_leadership`);
`runtime-invariants.md` § *Acceptor memory* ("shrinks to a node-owned floor once its decision is over", C2's exact
condition, the code named) — all done in #600.

**P1's row, checked at the cut (2026-10-10):** README's default-posture sentence (§ *Security*: "off loopback it refuses
to start without a credential, unless `gateway_allow_unauthenticated` says otherwise") and `positioning.md`'s ("a
non-loopback one refuses to start without a credential unless `gateway_allow_unauthenticated` is set") — done in #598;
`production-readiness.md` (rev 3's `gw.exposed_closed`, the refusal naming `http_addr`, the opt-in) — done, its
*unreleased* markers moved to 2.32.0 at the cut; `configuration.md` (`http_addr`, `gateway_auth_token`,
`gateway_allow_unauthenticated`, both token tables) — done, likewise re-marked; the guarantee catalogue golden
(`docs/reference/guarantee-catalogue.md` and `.json` carry `gw.exposed_closed`; regenerated and gated by the catalogue
test) — done. Every row: the CHANGELOG entries and dated wiki `.log/` entries landed with each PR.

### 3.5 · Delivered rows (2.32.0 onward) — each promise beside its evidence

Read against the merged code on `main` at `6b675720`, not against the PR descriptions The 2.33.0 rows (P2's migration, Φ, J, P5, I, H, E, F, Q) were re-read at the cut against `main` at `b5e07a9d` (private `b6d6faa`) by reviewers who wrote none of the PRs: every cited test and function exists; the wording fixes they found (a miscount, a mis-cited counter, `sys/revoked/`, the #587 window that never opened, three stale limits) are made in place.

**G — SDKs (#595, with #583 underneath).**
- *Python whole-second timeouts* — `mycelium-py/src/mycelium/_pool.py` `whole_seconds` (rounds up, never below 1,
  refuses negative/non-finite/past-`u64` by name); `mycelium-py/tests/test_sdk_edges.py`
  `test_a_mesh_timeout_is_sent_in_whole_seconds_rounded_up`, `test_wiki_ingest_sends_whole_seconds`,
  `test_a_timeout_the_gateway_cannot_read_is_refused_by_name`, `test_a_lease_or_ttl_is_sent_in_whole_seconds`.
- *A non-truncating tuple `take`* — `test_a_tuple_take_does_not_truncate_its_park` (Python);
  `mycelium-ts/tests/sdk_edges.test.ts` "tuple take(%p) parks for %p whole seconds" (TypeScript).
- *Path segments escaped* — `test_a_caller_supplied_value_stays_one_path_segment`,
  `test_a_segment_that_cannot_travel_is_refused_before_any_request`, `test_update_prompt_escapes_its_segments`;
  the TypeScript "keeps %p one path segment" and "a server-issued handle or guard id is escaped too";
  `langgraph-checkpoint-mycelium/tests/test_blob_path.py` (the blob id that redirected the bearer, dot and
  non-string ids read as `corrupt`).
- *TypeScript `SupersededError`* — `mycelium-ts/src/agent.ts` `export class SupersededError`; "%s that lost throws
  SupersededError" and its plant "%s: other refusals are not SupersededError".
- *One `scatterGather` default, documented* — `mycelium-ts/src/agent.ts` `min_ok: options.minOk ?? 1` with 10 s, its doc
  comment, both READMEs; "scatterGather waits for one reply by default…" and the Python
  `test_scatter_gather_waits_for_one_reply_by_default`.
- *SSE reconnect designed with a resume point, or recorded as not built* — **recorded as not built**: guide 10
  § (line 355, "A dropped stream is not resumed — not built: the gateway has no resume point"),
  `mycelium-py/README.md` and `mycelium-ts/README.md` say the same and what each stream loses. The resume point
  itself is gateway work (row E).

**P3 — `#![deny(unsafe_code)]` in `mycelium-core` (#596).**
- *The attribute in core* — `mycelium-core/src/lib.rs:14`; also every companion library (`-sim`, `-blackboard`,
  `-wiki`, `-wasm-host`, `-agentfacts`, `-reason`, `-guardrails`, `-effects`, `-commitment`, the coop library);
  the root crate and `-tuple-space` already had it.
- *The one production site replaced by `zeroize`* — `mycelium-core/src/erasure.rs` (`dek.zeroize()`, no
  `write_volatile` left); `destroy_wipes_the_key_it_removes`, and `install_key_wipes_the_key_it_replaces` for the
  replaced-key path the PR found.
- *Test-only `set_var` sites scoped* — the workspace's only `#[allow(unsafe_code)]`s are
  `mycelium-core/src/config.rs` `set_test_env` (inside `#[cfg(test)] mod tests`, takes the `env_test_lock()` guard)
  and one statement in `mycelium-wasm-host/src/stem.rs`'s test module, each with its `SAFETY:` comment
  (`grep -rn 'allow(unsafe_code)' --include='*.rs'`). Outside the promise and stated: `examples/conway.rs` still uses
  `unsafe`.

**C — Companion WALs (#597).**
- *Compaction is crash-durable (temp file and directory fsynced)* — tuple space
  `compaction_syncs_the_directory_after_the_rename`, blackboard `compaction_syncs_the_temp_file_and_the_directory`;
  and beyond the promise, compaction folds the log under the WAL lock
  (`a_compaction_between_append_and_apply_keeps_the_acknowledged_put` / `_post`) and keeps the id high-water mark
  (`a_restart_never_reuses_an_acked_id`).
- *A torn or undecodable record poisons the writer and is refused at open rather than silently dropping every later
  record* — a failed append poisons (`a_failed_append_never_strands_a_later_acknowledged_put` / `_post`; on a
  secondary, `a_poisoned_mirror_repairs_and_keeps_every_later_record`); a whole frame that does not decode, with data
  after it, refuses the open with the file untouched (`a_corrupt_middle_record_refuses_the_open_and_leaves_the_file`);
  a frame the file ends inside is still a crash's torn tail and is truncated (`a_valid_kind_followed_by_zeros_is_a_torn_tail`).
  **Not built, stated in the CHANGELOG:** a length prefix corrupted to run past the end of the file still reads as a
  torn tail (the format has no checksum), and there is no `on_unreadable = "quarantine"` counterpart.
- *One owner per file* — `mycelium::OwnershipLock` on `<wal>.lock` (`mycelium-tuple-space/src/store.rs`,
  `mycelium-blackboard/src/wal.rs`); `a_second_owner_of_the_wal_is_refused` in both crates.

**D — WASM execution limits (#599).**
- *Epoch interruption bounds a guest call* — `mycelium-wasm-host/src/host.rs` `cfg.epoch_interruption(true)`,
  `DEFAULT_CALL_DEADLINE` (5 s), `with_call_deadline`, `[hosts].call_deadline_ms`;
  `mycelium-wasm-host/tests/e2e.rs` `a_guest_call_past_its_deadline_is_stopped_by_name`.
- *Guest code runs off the runtime's worker threads* — `runtime.rs` (`spawn_blocking` around each call, and install's
  compile, instantiation and `describe`); `provisioner.rs`
  `a_long_guest_call_does_not_block_another_task_on_a_current_thread_runtime`.
- *A trap does not recompile the component on every call* — a trapped instance is replaced from the install's compiled
  component (`WasmHost::compiles()`); `a_trapping_guest_called_repeatedly_compiles_once`.

**A — Locks and leases, with C1 and C2 (#600; design record `docs/design/lock-lifecycle.md`).** The interleaving tests
withhold real frames with the test-only `test-frame-filter` (enabled in CI's default lib run and in `make check-full`).
- *A released lock whose tombstone was garbage-collected is not re-committed to its old holder* — the decision record
  ends by a release marker no record write can remove (`src/consensus_life.rs`); `row01_a_released_lock_is_not_recommitted_after_collection`
  (`src/agent/lock_lifecycle_tests.rs`), and `growth_a_thousand_acquisitions_leave_constant_keys`.
- *A reopened lease does not adopt the expired holder's value before the decided floor arrives* —
  `row02_a_reopened_lease_does_not_adopt_the_expired_value`; an adopter re-commits the holder's window, never its own
  (`row22_an_adoption_keeps_the_holders_lease`); a legacy value adopted in flight is wrapped in a lease
  (`f1_a_legacy_released_permanent_is_not_resurrected`).
- *A late COMMIT does not re-stamp a released lock fleet-wide* — `CommitTerm` carries the whole envelope and an upgraded
  learner ignores the legacy `Commit`; `row03_a_late_commit_does_not_revive_a_released_lock`,
  `row07_a_legacy_restamp_of_committed_is_not_read`, `row23_a_late_commit_does_not_displace_a_permanent_decision`.
  **Stated, not closed:** an *older* reader still reads the legacy keys the old way until it is upgraded.
- **C1** *`elect_leader` is lease-based by default with a release path (permanence stays available, opt-in)* —
  `DEFAULT_LEADER_LEASE` (30 s), `release_leadership` (`src/agent/consensus_handle.rs`), `elect_leader_with(group,
  LeaderTerm::Permanent)`; gateway `ttl_secs` / `permanent` and `DELETE /gateway/overlay/elect/{group}`;
  `c1_elect_leader_is_leased_by_default_with_a_release_path`, `c1_a_dead_leaders_lease_lapses_and_a_new_election_succeeds`,
  `row08_a_release_ends_every_renewal_of_its_lineage`. **Not built:** an SDK release verb (row G's follow-up).
- **C2** *acceptor state is collected once its decision or lease is over, without weakening the promise a live slot
  depends on* — `run_acceptor_collector` / `collect_finished` / `shrink_acceptor` (`src/consensus.rs`);
  `c2_acceptor_state_shrinks_to_a_floor_once_its_decision_is_over`, `c2_the_shrink_rechecks_the_promise_inside_its_compare_and_set`,
  `c2_collection_is_bounded_per_pass`, `row27_collection_keeps_a_node_owned_floor`. **Not built:** collection on a node
  that proposes without a listener.

**B — Core resource bounds, as narrowed by the maintainer on 2026-10-11 (#602).**
- *A handshake and idle timeout on the gossip accept path, and read-progress bounds with a 1 KiB/s floor* —
  `handshake_timeout_ms`, `inbound_idle_timeout_secs`, `peer_read_stall_timeout_ms`, `peer_min_rate_bytes_per_sec`
  (`mycelium-core/src/config.rs`, `stall.rs` `StallGuard`); `idle_sockets_that_never_speak_are_closed_and_a_new_peer_connects`,
  `a_one_byte_trickle_is_closed_by_the_rate_floor`, `one_byte_then_silence_is_closed_with_the_floor_off`,
  `a_frame_that_stalls_mid_body_is_closed_and_counted_apart`, `a_large_first_frame_trickling_steadily_is_read_past_the_handshake_bound`
  (`src/resource_bounds_tests.rs`); `a_header_claiming_a_large_frame_does_not_reserve_it_upfront` (`framing.rs`).
- *The accept path is bounded against silent and slow connections; an attacker that keeps talking can hold the slots it
  obtained from free permits, mitigated by mTLS and an opt-in per-source cap* — the residual is stated on
  `max_connections` in `configuration.md`, in the CHANGELOG and on `what-is-proven.md`'s third table; the cap:
  `max_connections_per_source`, `the_per_source_cap_closes_a_second_connection_from_one_address`. The mTLS mitigation is
  the existing handshake under `handshake_timeout_ms`; no new test asserts a non-member's handshake failing in time.
- *Connect, write and flush timeouts on the outbound writer* — `WriterTiming` (`mycelium-core/src/writer.rs`: connect +
  TLS under `handshake_timeout_ms`, writes and flush under `peer_write_stall_timeout_ms`, 1 140 s, from the measured
  760 s worst chunk, `worst_case_chunk_apply_with_an_fsync_wal`, `#[ignore]`d, a measurement);
  `a_stalled_write_times_out_and_the_queue_drains`, `a_peer_that_never_reads_does_not_block_eviction` / `…_shutdown`,
  `a_slow_reader_that_keeps_reading_receives_a_large_frame`. **No dedicated test** for the connect timeout itself
  (code: `writer.rs`, the `Connect … timed out` branch).
- *No unbounded pile of anti-entropy replies behind a stalled peer* — one reply in flight per peer;
  `a_peer_that_never_reads_gets_one_anti_entropy_reply_at_a_time`.
- *One stalled SSE or serve subscriber cannot veto admission of its kind node-wide* — `fill_ratio` is the least-full
  work-bearing subscriber, SSE routes are taps (`mycelium-core/src/signal.rs`); `a_stalled_subscriber_does_not_stop_admission_for_another`,
  `a_kind_whose_every_worker_is_full_sheds_while_a_tap_reads`, `a_fast_tap_does_not_hide_a_saturated_worker`.
- *The signal log is bounded per sender-chosen kind* — 4096 kinds, 1024 senders per kind; `the_signal_log_stays_bounded_under_random_kinds`,
  `a_kind_first_seen_after_a_flood_is_still_tracked`, `a_query_pin_expires`; its `sys/quorum/` twin:
  `a_random_kind_flood_writes_no_evidence`, `one_kinds_evidence_is_bounded_by_the_sender_cap` (a rate, not a total —
  the keys are not collected, `deprecations.md` §30).
- *A stopped agent leaks no task context (`RpcRequestRx` ends at shutdown)* — `a_stopped_agent_frees_its_task_context`
  (`src/agent/rpc.rs`).
- **Removed in review, not built:** connection preemption and WAL group commit (rounds 3–5); a write-side rate floor
  (deliberately — the residual is on `what-is-proven.md`).

**P2 — A consensus electorate is a governed group, without migration (#601; decision record §8).**
- *Safety-sensitive consensus requires a governed group* — `consensus_require_electorate` refuses a proposal flagged
  `safety_sensitive`, or in `lock/`, `leader/`, `consistent/`, `capauthz/`, `electorate/` or a commitment award,
  outside an electorate group: `ConsensusResult::ElectorateNotGoverned`, 403 `electorate_not_governed`
  (`src/agent/electorate.rs` `SAFETY_SLOT_FAMILIES`, `src/consensus.rs`); `a_safety_sensitive_proposal_is_decided_only_by_an_electorate_group`,
  `the_exclusive_slot_families_are_safety_sensitive_by_definition`, `an_exclusive_outcome_at_the_gateway_needs_an_electorate_group`.
- *Whose membership moves only through a governance route* — **in 2.32.0, as decided, it did not move at all** (since #606 it changes only by a migration, each step a governance decision at `POST /gateway/govern/electorate`, `govern:write`): a genesis
  (`declare_electorate`, `POST /gateway/govern/electorate`, `govern:write`) is decided by every member it names, and a
  changed roster is `MembershipFrozen` (`409 membership_frozen`); `a_swap_without_a_migration_is_refused` (asserts
  `MembershipFrozen`). An undecided genesis is superseded only by the live roster
  (`an_undecided_genesis_is_superseded_by_one_naming_the_live_roster`, `a_genesis_supersedes_only_the_epoch_before_it_with_a_majority_of_it`).
  **Delivered after 2.32.0: changing an electorate's members by a migration that terminates** — declare the successor
  naming the group, retire the group into it, complete the carry — and the default moving by retirement
  (`docs/design/consensus-electorate.md` §8.3; `a_value_chosen_in_a_retired_group_is_carried_by_its_successor` and
  the sixteen tests beside it in `src/lib_tests.rs`, § *P2's migration*, among them `a_drop_needs_a_retirement_elsewhere_and_a_forced_drop_that_races_a_retirement_is_a_detected_conflict`; `after_the_completion_the_successor_survives_the_predecessors_departure_and_its_own_restart`
  is the acceptance test). **Not built:** disaster recovery of a group that lost its majority.
- *The secure profile checks it* — `cons.safety_profile` (rev 2), required by `secure-single-domain` **rev 4**;
  `the_consensus_safety_profile_resolves_on_the_electorate_requirement`, `the_secure_profiles_required_set_is_pinned`.
- *The electorate is named as a group, never as node identities* — `ElectorateDecl { group, epoch, members, … }`
  decided on `electorate/{group}/{epoch}`; the members are the vote filter, pinned by identity: a roster that differs
  is `ElectorateMismatch` (`electorate_roster_mismatches`); `votes_from_outside_the_electorate_are_not_counted`,
  `an_electorate_is_established_not_inferred`, certificates `a_forged_electorate_record_is_not_adopted`,
  `an_electorate_certificate_verifies_under_tls`.
- *Versioned electorates with joint-consensus transitions recorded as a later plan, not built here* — recorded (decision
  record §4.2, "not built, not scheduled").
- *Tension (a), governed is not fixed* — resolved by freezing; the governor and the emergent watcher leave an electorate
  group alone, `/gateway/mesh/group` refuses it 403 `governed_group`: `the_governor_and_the_watcher_leave_an_electorate_group_alone`.
- *Tension (b), trust slices as the name* — decided: the member set is the vote filter, a trust slice may narrow it and no
  longer names it (decision record §3).
- *The gateway-only boundary (an embedded `join_group` or `grp/` write)* — **detected, not prevented**: such a write
  makes the roster differ from the member set, and every proposal to the group is refused `ElectorateMismatch` and
  counted. Layer I still accepts the write (detection, not prevention).
- *The exclusive default set once* — `a_second_default_is_refused_by_name`, `two_defaults_fail_closed`,
  `a_local_electorate_setting_that_disagrees_with_the_fleet_is_refused` — and since #606 moved only by its holder's retirement (`passes_default`; `a_second_live_default_is_refused_by_name`); cluster-scoped exclusive slots fail closed while
  the default cannot be named: `a_tagged_cluster_proposal_for_an_exclusive_slot_fails_closed`; a cross-group proposal
  decides neither: `a_cross_group_proposal_does_not_decide_for_an_electorate_group`, `…_an_exclusive_slot`.
  `leader/{g}` and `electorate/{g}/…` only under `Group(g)`: `slot_names_group` at the door and the acceptor
  (`src/consensus.rs`) — **no test proposes `leader/{g}` under another group**; the scoping is code-only.
- **Stated limits:** two defaults declared concurrently within gossip lag stopped the exclusive verbs fleet-wide with no
  escape in 2.32.0 (since #606 the escape is to merge them into one successor, `two_defaults_are_merged_into_one_successor`); a lost majority stops the group (for the default, the cluster-scoped exclusive verbs); genesis
  assumes the members agree on the roster; certificates are unauthenticated without `[tls]`.

**Φ — Philosophy: "protocol, not service" (#594 the first paragraph; #607 its full statement; docs only).**
- *A paragraph in the corrected-litmus section stating §2's line* — `docs/philosophy.md` § *The corrected litmus*, the
  blockquote **A protocol, not a service**: "a *protocol* that every member of a group runs — whichever nodes are in
  the group run it, roles form per ballot, the coalition dissolves when the decision completes, its state is ordinary
  keys and signals, and Layers I and II know nothing of it. It is never a *service* that a named node provides" (§2's
  two bullets, and D1).
- *The deployment rule that no shape may make a named node set the place agreement happens* — the same paragraph,
  bold: "no shape — a profile, a configuration default, a unit file, a governance route, a document — may make a named
  node set the place where agreement happens", with how an electorate is named instead (a group, members fixed at
  genesis, changed only by a migration that terminates) and what 2.32.0 enforces of it (P2, C1, C2) and what came
  after (the migration, #606). No *not built* remains in the paragraph: C1/C2's was struck in #600 and P2's here, the
  migration having landed.
- *The wiki's runtime-invariants page cites it* — `docs/wiki/dev/architecture/runtime-invariants.md` § *Layer III
  posture*, the paragraph **Discovery is not an electorate; consensus is a protocol, not a service**: one sentence
  restating the rule with a relative link to `philosophy.md#the-corrected-litmus`.
- **Stated, not a promise of this row:** the rule is a document's; the code that keeps it is P2's, closed above.

**P1 — Refuse an exposed, unauthenticated gateway (#598).**
- *`start()` refuses by name when the gateway binds a non-loopback address with no credential model, unless an explicit
  insecure opt-in is set* — `src/agent/lifecycle.rs` (`GatewayExposure::Refused` → `InvalidField { field: "http_addr" }`,
  naming the credentials and the opt-in), `guarantee::gateway_exposure` / `gateway_credential_model`;
  `src/lib_tests.rs` `an_exposed_gateway_with_no_credential_refuses_to_start` (`0.0.0.0` and `::`, and blank tokens
  refused at `validate()`: `mycelium-core/src/config.rs` `a_blank_gateway_token_is_refused_in_every_form`,
  `src/agent/http/http_tests.rs` `resolve_token_never_matches_an_empty_presented_bearer`).
- *The opt-in warns once at start* — `lifecycle.rs` (`GatewayExposure::Waived` → one `tracing::warn!` in `start()`);
  the opt-in starting and classifying as `Waived` is tested
  (`an_exposed_gateway_starts_with_a_credential_on_loopback_or_with_the_opt_in`); **the warning itself is not asserted
  by a test.**
- *The guarantee report and the secure profile reflect it* — `gw.exposed_closed` (`guarantee.rs`), required by
  `secure-single-domain` **rev 3**; `the_secure_profiles_required_set_is_pinned`,
  `the_secure_profile_names_the_unauthenticated_opt_in`, and the report states in the start test above.
- *Loopback development is unchanged* — the `127.0.0.1` case of the start test (`not_applicable`) and
  `loopback_is_127_slash_8_and_colon_colon_1_and_nothing_else`.

**J — Hygiene (#608, released in 2.33.0).**
- *The sim-seam gate's test-skip bug (the one the KV gate fixed in #591)* — `scripts/check-sim-seams.sh` `count_in`
  takes `check-kv-namespaces.sh`'s brace-counting skip (exactly the item the attribute applies to, at any
  indentation); `scripts/test-check-sim-seams.sh` plants the shapes — `skip_oneline_mod`, `skip_indented_fn`,
  `skip_oneline_body` seen failing on the old gate (counted 0, 1, 0 for 1, 2, 1), `skip_more_attrs` a guard that passes
  on every version, `skip_whole_module` the control. **The review round (findings 1–3):** the first cut ended a skip
  only at a `;` or a body, so a `#[cfg(test)]` on a comma-terminated element hid the next item — live in
  `mycelium-core/src/signal.rs:400–401` (`trim_hook`, #602), which hid all of production `impl SignalLog` (`:671`,
  `:673`, `:693`); the skip also ends at a trailing `,` or an unbalanced `}` and strips block comments and raw strings.
  Plants `skip_field`, `skip_last_field`, `skip_enum_variant`, `skip_match_arm`, `skip_literal_field`,
  `skip_block_comment`, `skip_raw_string`, each seen failing on the first cut (counted 0 for 1); the same six shapes
  in `check-kv-namespaces.sh --self-test`, each seen unnamed before its filter took the fix (latent there). The
  remaining fail-open inputs are stated in both headers. **Follow-up, not built:** a not-yet-started skip ends at the
  first trailing `,`, so a test item whose header spans lines (multi-line parameters, `where`, generics, `let (a,`, a
  const array, `use a::{b,`) is partly scanned as production — a false failure, never a hidden site (one dormant
  instance, `mycelium-core/src/persistence.rs:558–574`); the fix is to balance `()`/`[]`/`<>` across an unstarted
  header before honouring the `,`. **What it caught:** the `#[cfg(test)]` on `ConsensusEngine::shrink_acceptor_for_test`
  (`src/consensus.rs:1592`, #600) hid the five timer sites after it to the `impl`'s close (`:4154`) — the gate
  counted 0 against a baseline of 5 since 2.32.0 and said only *progress*. Baseline rows moved: `capability_ops.rs`
  2→0, `intent.rs` 1→0 (the `now_ms` unification), `http.rs` 15→14 (stale on `main`). `signal.rs` stays 11: the old
  gate's 8 on `main` was the `trim_hook` field hiding three sites since #602, not sites removed.
- *Every feature and bench linted or built by some CI step* — the table is in the PR; the uncovered ones (`otel`,
  `gateway_overhead`; `metrics` on tuple-space, blackboard, effects, wiki; guardrails `gateway`, `metrics-export`;
  reason `compliance`; the coop examples' `metrics`, a `cargo check` in the coop-smoke job) are each on an existing job's line (`.github/workflows/ci.yml`; the two root lines
  also in `make check-full`). **What it caught:** the wiki's `metrics` lint found `mycelium` built with `metrics` and without `gateway` failing `-D warnings` — `mod emergent`'s allowance (`not(any(gateway, metrics))`, `src/agent/mod.rs:106`) lifts under `metrics` alone and the six explain items only `/gateway/explain` reads were dead; each now carries `cfg_attr(not(gateway), allow(dead_code))` and `cargo clippy --lib --no-default-features --features metrics` is a named line (embedded job, `make check`). `mycelium-core/test-support`: the root crate's dev-dependency, every root test step;
  `throughput`: the embedded job's `cargo check --all-targets --no-default-features`. **Not built:** a check that
  derives the table from the manifests and fails when a feature loses its step.
- *The two CI jobs on `stable` pinned* — `effects` and `commitment` → `dtolnay/rust-toolchain@1.96.0`, the
  version `rust-toolchain.toml` and the other seventeen pin; `testing.md`'s toolchain paragraph counts them.
- *Unreferenced public items deprecated, not removed* — nineteen items (eighteen names; `with_max_tokens` is two methods), each with the whole-tree `grep -rnw` in the PR,
  `#[deprecated(since = "2.33.0")]`, `deprecations.md` §37; nothing removed. The sweep found twenty items (nineteen names); the review
  found the private companion calling `AeEvidence::audit_outcome`, which is therefore not deprecated (the private repo
  was then searched for all nineteen names: no other use). `Preflight::is_inert`
  (`src/agent/http.rs`, now `src/agent/http/authz.rs`) is the twentieth, left for row P5's split; row E then deprecated it (§38).
- *Only the duplicates that disagree are unified* — `hex_line`: the wasm-host gateway's copy trimmed, the
  catalogue's did not (its caller did); one `pub(crate)` trimming decoder in `catalog.rs`, pinned by
  `hex_line_ignores_edge_whitespace_and_refuses_everything_else`. `now_ms`: `capability_ops.rs` (`now_ms`,
  `age_now_ms`), `intent.rs`, tuple-space `store.rs`, agentfacts `crdt.rs`/`lib.rs` read `SystemTime::now()`;
  `federation/edge.rs` read the seam; every one reads `sim_seam::wall_now_ms` now. Pinned structurally for the two
  `src/` files only (their baseline rows at 0); the tuple-space and agentfacts copies are outside the gate's scan and
  **pinned by no gate**; `every_now_ms_is_the_seams_wall_clock` checks the clock's unit and agreement but cannot tell
  an old copy from a new one outside `sim`. Under `sim` each read is now a recorded kernel choice (an older recording
  touching these paths would diverge; the checked-in corpus is core-only and unaffected). The agreeing copies in
  `examples/` and `tests/` are left alone.

**P5 — `src/agent/http.rs` split by route family (#610).** Read against the diff, not the description:
a line-map verifier (its script and output are in the PR body) maps every original line to its new file and compares them.
- *Behaviour-preserving* — the split is by **line range** from the original: every moved line is byte-identical
  (the verifier's output is in the PR body); the only token added inside moved code is `pub(super)` on 153
  column-0 items, plus `pub(super)` on `KvKeyQuery::key` (shared by `kv.rs` and the overlay's `consistent/get`).
  The non-moved lines are listed one by one in the PR: `mod.rs`'s module declarations, the sibling-module imports
  that keep `super::x` resolving one level down, the family re-imports and the unchanged re-exports; three
  `include_str!` paths in `http_tests.rs` one directory deeper; and the governance-route enumeration test reading
  `mod.rs` whole (it holds no test module) instead of slicing `http.rs` at its test module. No route added,
  removed or renamed (the router moved as one block), no scope changed (`required_scope` moved as one block).
- *One shared authorisation-and-evidence layer every family goes through* — `src/agent/http/authz.rs`: the
  `gateway_auth` middleware (applied once to `/gateway` and once to the gated node routes in `mod.rs`, exactly as
  before), `required_scope`, `ae_preflight` / `ae_record` / `ae_record_execution`, `refuse_protected_kind`,
  `refuse_unobservable_kind`, `refuse_protected_key`, `refuse_owned_stream`, `dispatch_refused`. Every family
  file reaches them through `use super::*;` — no family carries a copy.
- *The cross-door tests unchanged and green* — `test_c7_the_bypass_matrix_no_door_runs_revoked_work`
  (`src/lib_tests.rs`; the test untouched — the PR changed only two doc-comment paths in that file), `every_listed_public_path_is_mounted_and_public_and_gated_paths_are_not` (the
  public-surface check; `mod.rs`'s comments still cite it as `the_public_surface_is_exactly_the_documented_list`, a name
  no test has had since #587 — left byte-identical here, fixed in row E),
  `required_scope_table_maps_families_and_denies_by_default`, `scope_admits_exact_and_wildcard_only`,
  `every_governance_write_route_audits_its_change`, `node_level_routes_honour_scoped_tokens`, the `gateway_caller_tests`
  and `ae_seam_tests` modules — all moved verbatim (de-indented) and run under
  `cargo test --lib --features tls,metrics,a2a,llm`, `--features compliance` and
  `--no-default-features --features gateway` (results in the PR).
- *The lock-order table still complete* — `HttpCtx`'s three `Mutex` fields (`gateway_caps`, `lock_guards`,
  `served_rpcs`) are rows 15, 16 and 55 of `docs/wiki/dev/concurrency/lock-order.md`, each now naming its file; no
  `Mutex`/`RwLock` was added.
- *`required_scope` still complete* — the table moved as one block (`authz.rs`); `required_scope_table_maps_families_and_denies_by_default`
  and the public-surface test hold it to the router.
- *Every gate that greps the path re-pointed* — `scripts/sim-seams-baseline.txt` (`15 src/agent/http.rs` → four
  rows summing to 14, the count the single file had on the day: the 15 was one site stale before this change);
  `scripts/kv-namespaces-nonkeys.txt`'s three notes; the wiki-lint skill's
  `grep '.route("/govern/' src/agent/http/mod.rs`; `scripts/check-test-inventory.py` walks the new `#[path]`
  test module (a planted unrunnable test in `http_tests.rs` was reported by file); `check-sim-seams.sh` and
  `check-kv-namespaces.sh` exempt the test files by their `*_tests.rs` names, which is why the module `tests`
  lives in `http_tests.rs` under `#[path]`.

**I — the private repository's items (private PR #30, merged `b6d6faa`, 2026-10-12; two independent review rounds).**
Each promise and what delivers it:
- *"RA5 correction chains and competing corrections"* → `mycelium-ra/src/reconcile.rs`: a usage record's key is its
  identity (a readable prefix plus the sha256 of the whole record, citation included), so a self-citation or a cycle
  needs a hash fixed point; the usage in force is worked out by citation, so a chain resolves to its tip in every
  arrival order; `Refusal::CompetingCorrections` names two corrections of one record (equal amounts included) and the
  larger stands; a dangling correction can raise the cost, never lower it; an unmeasured correction supersedes
  nothing; `StubConsumer` refuses a second correction and counts a byte-identical redelivery as a duplicate. Tests,
  each seen failing first: chain, competing, self-citation, two-record cycle, a chain revisiting an amount, equal
  amounts, unmeasured, redelivery. Stated: the key is a wire contract on serde_json's bytes and the exact field set; a
  transport must not re-stamp `at_ms`; a dangling record keeps raising the cost after it is itself corrected.
- *"attempt keys carry the operation id"* → `AttemptGuard` keys on `(operation_id, attempt_id)` in reserve, settle,
  release and restore (two tests, seen failing first); substrate-minted attempt ids already embed the operation
  (`mycelium-core/src/receipt.rs`), so only caller-chosen ids could collide; the AE correlator reports such a
  collision `Finding::Incoherent { field: "operation" }` rather than merging it (`two_operations_sharing_a_caller_chosen_attempt_id_are_reported_not_merged_silently`, a characterisation test — it passed on the unchanged code).
- *"a lock-order table"* → the private `docs/wiki/dev/concurrency/lock-order.md` (five rows, one chain), gated by
  `scripts/check-lock-table.py` matching `Type::field`, tuple fields, aliases and `use … as` names, with a self-test.
  Stated: a struct with nested generics in its header is not parsed.
- *"the outbox directory fsynced at create"* → `Outbox::open`, and `ExporterStore::open` too, sync the new directory
  and its ancestors through an `fsync_dir` seam (two tests, seen failing first). The tests pin the calls; behaviour
  under real power loss is **not built**.
- *"Cedar policies schema-validated at load"* → **delivered narrower: a vocabulary check, not schema validation.**
  `check_vocabulary` refuses a policy naming an action outside the catalogue, or an entity or `is`-type neither a
  request nor the store can supply (ancestors of stored entities count as supplied), as
  `BuildError::UnknownVocabulary`. A Cedar schema type-check of `context.*` is **not built** (the context's types are
  undeclared, and open records need an experimental Cedar feature); template `when` literals are **not built**.
- *"the CI pin check refuses `[patch]`, `rev =` and multi-line tables"* → `scripts/check-pin.py` parses every manifest,
  the cargo config and the lockfile, and recognises the substrate by its git URL whatever the crate's name; its
  self-test refuses every staged bypass, the three named ones among them (the old grep step passed all three). A build directory is skipped
  only when git does not track its `CACHEDIR.TAG`.

**H — Companions (#609; read against the merged code).** The review's claims, each sized against the code:
- *The commitment deadline judged on the log's clock, not the offerer's* — **held, and the first fix was wrong**.
  `plan_award_from` filtered on `o.offered_at_ms <= deadline_ms`, a field the offerer writes. #609's first head judged
  on `hlc::physical_ms` of the offer's log key; the review (comment 6117910561, finding 1) showed that segment is
  offerer-written too — `kv().set("log/cn/closed/offers/0000000000010000/mallory", …)` won an award a minute late, and
  the drift clamp applies to `Hlc::observe`, not stored keys. **No clock of the log is offerer-proof, so the promise is
  delivered as the declarer's close** (`mycelium-commitment/src/lib.rs`: `Close`, `ClosedOffer`, `close`, `close_of`,
  `verify_close`, `choose_award`): the declarer closes at or after the deadline on its own clock, naming every offer
  its node holds by log position and SHA-256; an award counts only named offers, and none is made before a close
  (`NotClosed`). **Round 2** (the review's confirming pass): one LWW key could not hold both a forged and a genuine
  close — a member's unsigned close written first stopped the declarer closing, and an overwrite was permanent. Closes
  now go on a stream `cn/{r}/closes`; the checked path takes the earliest close verifying under the pinned declarer
  (`close_of_verified`), `close` refuses `AlreadyClosed` only for a close verifying under its own key (a local read),
  the unverified path (`close_of`) requires the announcement's declarer, deadline and digest and a date at or after
  the deadline, a close binds its announcement, an award records its close (`close_sha256`), and an oversize close is
  `CloseTooLarge` before writing and read back after (`CloseNotWritten`). Seen failing on 9d4da849:
  `a_forged_close_written_first_does_not_stop_the_declarers_signed_close` (`AlreadyClosed`),
  `an_overwritten_close_is_recovered_by_the_declarer_closing_again` (`AlreadyClosed`),
  `on_the_unverified_path_a_close_dated_before_the_deadline_or_naming_another_declarer_is_refused` (the early forgery awarded),
  `an_oversize_close_is_refused_by_name_not_reported_as_written` (`Ok`, nothing written);
  `an_award_names_its_close_and_a_close_binds_its_announcement` is new API. **Round 3:** the round-2 recovery
  (re-close after an overwrite) recomputed from everything held and admitted a late offer, and "earliest" was by
  stream key, which any member writes. Recovery now **re-asserts** — `close` re-appends the close the handle made,
  byte for byte (`ContractNet::minted`, lock-order row 59), `reassert_close(&kept)` after a restart — and closes are
  ordered by the signed `closed_at_ms`, then digest. Seen failing on d90c2d51:
  `a_reclose_after_an_overwrite_never_admits_an_offer_the_first_close_did_not` (`a-mallory`),
  `a_second_signed_close_at_a_backdated_key_does_not_change_the_award` (`a-mallory`);
  `a_restarted_declarer_reasserts_the_close_it_kept` is new API. **Residual:** a declarer that restarts without
  keeping its close and is overwritten everywhere re-decides (the handle cannot tell an overwritten close from none);
  a declarer that signs two different closes has equivocated — the earlier-dated counts, both are on the stream; a
  forged unsigned close dated at or after the deadline still steers the unverified path; and (the round-3 review,
  stated rather than fixed) a close names offers by log position and hash, and the award re-reads them from the stream — so a member who deletes or rewrites another participant's named offer removes it from the candidates, and the award does not show it (the close and `close_sha256` are untouched). **Follow-up, not built:** carry each named offer's signed bytes inside the close and award from that copy. Tests (round 1, each first seen failing on
  461da69f): `a_backdated_log_key_does_not_make_a_late_offer_a_candidate`
  (the review's key loses; the offer that arrived before the close wins), `an_award_before_the_requirement_is_closed_is_refused`;
  and `no_offers_and_late_offers_are_visible_states_not_awards` pins the close's own refusals (before the deadline,
  not the declarer, closed once). **The residual**: the declarer decides which offers arrived in time — a late close
  admits late offers, an omitting one excludes; a signed close shows which offers it counted and makes that
  attributable, but `closed_at_ms` is the declarer's own claim, not a measurement. The close is unsigned on the plain
  path, like the head, and the plain path is steerable by any member that can append to the close stream. Finding 6 (HLC contagion) no longer applies: no HLC decides lateness.
- *`award_of` verifies before it reports* — **partial, stated**. `award_of` reports only a record whose
  `requirement` and `operation_id` name this requirement (`award_of_reports_only_a_record_that_names_this_requirement_and_its_operation`,
  seen failing on 2933073f). It cannot verify a signature without a key, so verification is
  `award_of_verified(requirement, declarer, resolve)` with the declarer **pinned by the caller** — the first head read
  it from the writable head and fell in two writes (finding 4;
  `award_of_verified_checks_the_declarer_the_caller_pins_not_the_writable_head`, seen failing on 461da69f).
  `plan_award_verified` decides `AlreadyAwarded` only from a verified award, and
  `commit_award_linearizable_verified` reports a slot holding an unproven award as `UnprovenAwardHolds`
  (`the_checked_path_needs_a_signed_close_and_is_not_blocked_by_a_forged_award`, new API); a slot holding another
  requirement's record is `SlotHoldsAnotherRecord`, not `Encoding` (`a_slot_holding_another_requirements_award_says_so`,
  seen failing on 461da69f). **Not built:** on the unverified path (`award_of`, `plan_award_from`, `award`,
  `commit_award_linearizable`) **any member that can write `cn/{r}/award` can block an award** — stated in their docs;
  a linearizable slot a forgery takes first stays taken. Sibling (finding 3): `offers`/`offers_verified`/`reports`/
  `assessments` read only records naming their requirement
  (`an_offer_report_or_assessment_naming_another_requirement_is_not_read_as_this_ones`, seen failing on 461da69f).
- *The reason blob store bounded* — **narrower than stated**: a per-blob ceiling existed (`MAX_BLOB_BYTES`, 8 MiB, at
  `FsBlobStore::put` and the gateway's 413); the **total** did not. `mycelium-reason/src/blob.rs`:
  `DEFAULT_BLOB_QUOTA_BYTES` (1 GiB), `open_with_quota`, `quota_bytes`/`used_bytes`, the reservation **per digest**
  before the write (`begin_write`/`end_write` over `account`, lock-order row 58 — the first head reserved per put and
  grew N×len under racing puts of one blob, finding 2: `concurrent_puts_of_one_digest_reserve_it_once` seen failing
  3/3 on 461da69f, the account at 38.8–50.9 MB against 16.8 MB on disk), released on every failure path
  (`a_failed_write_releases_its_reservation` — a pin; it held on 461da69f too), `.tmp-*` removed at open
  (`an_abandoned_temp_file_is_removed_at_open`, seen failing), each file at least one 4 KiB block
  (`BLOB_FILE_MIN_COST`, round 2 — an 8-byte blob cost 8 bytes of quota and a block, an inode and an account entry:
  `a_tiny_blob_costs_a_block`, seen failing on 9d4da849 at 8), `ErrorKind::QuotaExceeded`; `src/http.rs`
  `gw_blob_put` → 507 `quota_exceeded`. A file added or deleted by hand is credited at the next open (stated).
  Doors enumerated (`grep -rn "\.put(" mycelium-reason/src`): the gateway PUT, `MeshBlobStore::put`, the mesh
  write-back in `MeshBlobStore::fetch` (logged, bytes still returned). Tests
  `a_store_refuses_a_put_past_its_quota_and_counts_what_it_holds` (unit),
  `the_blob_door_answers_507_when_the_store_is_at_its_quota` (gateway) — new API, so seen failing as a missing method.
  **Not built:** eviction.
- *Caller-chosen `run_id` validated* — **held, and wider than a path segment**: `run_id` is read from a client at
  three doors (`grep -rn run_id mycelium-reason/src src mycelium-py/src mycelium-ts/src mycelium-wasm-host/src
  mycelium-effects/src`: `GET /gateway/reason/trace/{run_id}`, `POST /gateway/reason/route` body,
  `POST /gateway/reason/v1/chat/completions` body; the Rust API `TraceRecorder::new` and `replay`; nothing in
  `src/`, the wasm host, effects or the SDKs reads one) and used as a **log-stream segment** `reason/{run_id}/{node}`,
  never a filename — so `victim/x` wrote under `log/reason/victim/` and `replay("victim")` carried the injected event
  (`a_run_id_with_a_slash_cannot_write_into_another_runs_trace`, seen failing first with two events, one mallory's);
  `GET …/trace/victim%2Fx` answered 200 (`every_run_id_door_refuses_an_id_that_is_not_one_bounded_segment`, seen
  failing first). Now `validate_run_id` at every door (400 `bad_run_id`; `TraceRecorder::new` → `Result`), and
  `replay` reads only `{node}/{hlc}/{salt}` under the run, so a raw append under a deeper id (a member bypassing
  the recorder) is skipped — the read side closed as well as the write side. A `..` segment is refused at the door
  (proved with a raw request: a conforming client resolves `%2E%2E` before sending). **Validated, not owned**
  (finding 8): any `llm:invoke` caller can record into another tenant's valid run id — stated in the docs, not in this
  row's promise.

**E — the gateway remainder (#613, released in 2.33.0).** The row's cell runs several items together; read as six promises
(the cell's sentence "the log-group subscribe keeps the core's `(hlc, key)` tiebreak the mailbox deletes…" is two,
and its trailing "and saves the group offset only after the entry is sent" belongs to the log group, as row G found
it). Each test below was run on the code before its fix and failed with the line quoted; the fail-first runs are in the
PR.
- *Client-supplied timer periods (`interval_secs`) bounded* — `src/agent/http/caps.rs` `timer_secs` (absent →
  default; a whole number in `1..=MAX_TIMER_PERIOD_SECS` = 3600; else 400 `timer_out_of_range` naming the field) on
  both routes that read `interval_secs` and `lease_secs` (`gw_cap_advertise`, `gw_units_declare`);
  `NodeCapabilityConfig::validate()` holds a unit file's `ttl_secs` to the same range (`src/capability_config.rs`).
  Tests: `client_timer_periods_are_bounded_at_both_routes` (*was* `left: 200 right: 400 — capability/advertise
  interval_secs=1000000000: past the bound`), `a_unit_files_ttl_is_bounded_by_validate` (*was* `ttl_secs = 0` accepted).
  On the way: a gateway advert now gossips a `CapEntry` carrying its period (`a_gateway_advert_declares_the_period_it_refreshes_at`,
  *was* a bare `Capability` that `CapEntry::decode` refused); both SDKs send `interval_secs` as whole seconds
  (`test_a_lease_or_ttl_is_sent_in_whole_seconds[…interval_secs]`, `advertiseCapability.intervalSecs sends 1.5 as 2`,
  *was* `1.5` sent as given). The other gateway timers were already clamped (`timeout_secs`, `ttl_secs`, `timeout_ms`).
- *The log-group subscribe keeps the core's `(hlc, key)` tiebreak* — `mycelium-core/src/log_cursor.rs`
  (`LogPosition`, `rows_after`, `read_position`, `record`), used by the gateway (`src/agent/http/overlay.rs`
  `log_group_events`) and in process (`KvHandle::subscribe_log_group`); `log/scan` and `log/subscribe` sort the same
  way. Tests: `the_log_group_keeps_the_cores_hlc_key_tiebreak` (*was* `left: ["b", "c"] right: ["a", "b", "c"]`),
  `the_in_process_log_group_keeps_the_tiebreak` (*was* `left: ["a", "c"]`), and `log_cursor`'s two unit tests (the
  order; the cursor read only when at least as far as the legacy offset, which is still written for older nodes).
- *The mailbox deletes an entry only after the client has it, not on entering the 256-slot channel* —
  `src/agent/mailbox.rs` `open_mailbox_acked` / `MailboxAck` / `Sink::Acked`, acked in `mailbox_events`'s `map` as the
  stream yields (`src/agent/http/mesh.rs`). "The client has it" is stated as *handed to the HTTP connection*: written
  to the socket is not received, and guide 10 and both SDK READMEs say what a drop still loses. Test:
  `a_dropped_mailbox_stream_loses_only_what_it_handed_on` (*was* `left: 0 right: 9 — only the event the stream handed
  on is deleted`). **Not changed:** the in-process `ServiceHandle::open_mailbox`, which hands a plain `mpsc::Receiver`
  and still deletes on enqueue (the module doc says so).
- *Prompt keys cannot alias across `ns`/`name`* — `src/agent/prompt.rs` `prompt_key` (an empty part or a `/` →
  `PromptSkillError::InvalidName`), at every door that builds the key: the three `/gateway/prompts/{ns}/{name}` routes
  and `llm/call` (400 `invalid_prompt_name`), `llm/stream` (an error event), `LlmHandle`'s six verbs. Tests:
  `prompt_keys_cannot_alias_across_ns_and_name` (*was* `left: 200 right: 400 — the other pair never reads the first
  pair's template (PUT answered 200 OK)`), `in_process_prompt_names_cannot_alias` (*was* `update_prompt("a/b", "c")`
  accepted).
- *The log-group subscribe saves the group offset only after the entry is sent* — the gateway records in the stream's
  `map` after the channel, behind a `take_while` that stops a consumer that lost the claim; the core records after
  `tx.send` succeeds and exits when idle with its receiver gone. Tests:
  `a_dropped_log_group_stream_saves_only_what_it_handed_on` (*was* `left: Some("0000000000000104") right:
  Some("0000000000000100")`), `the_in_process_log_group_records_only_after_the_send` (*was* `left:
  Some(b"0000000000000100") right: None`).
- *The caller envelope binds freshness* — `src/agent/gateway_caller.rs` `verify`: issued more than
  `CALLER_CONTEXT_MAX_AGE_MS` (300 s) plus `max_clock_drift_ms` ago or more than `max_clock_drift_ms` ahead →
  `CallerError::Stale`; one verifier for every receive path. Test: `a_stale_or_future_envelope_is_refused` (*was*
  `left: Ok(Some(1791791309573)) right: Err("stale") — tls=false: two hours old`). ~~**Not built:** a nonce cache, so a
  replay inside the window is not refused.~~ Delivered in 2.35.0 (§3.6 under E).
- *Left for this row by P5* — `mod.rs` cites `every_listed_public_path_is_mounted_and_public_and_gated_paths_are_not`;
  `GatewayPreflight::is_inert` `#[deprecated(since = "2.33.0")]` (no reference in this repository or
  `mycelium-private`, grepped); the SSE resume point stays *not built* — the guide's and READMEs' loss sentences now
  match what a drop loses.

- *#613's adversarial review, answered in one round* (each code fix with a test seen failing first on `80218501`):
  1. `max_clock_drift_ms = 0` is *no drift bound* for the envelope too — no future bound, the age bound the 300 s
     alone (`a_zero_drift_bound_bounds_only_the_age`, *was* `left: Err("stale") right: Ok(true)` for a gateway 50 ms
     ahead).
  2. Two mailbox streams of one kind share one in-flight set per `(node, kind)` (`TaskCtx::mailbox_in_flight`, held
     weakly; an un-acked event released on drop wakes the others) —
     `two_mailbox_streams_for_one_kind_never_hand_out_one_event_twice` (*was* stream B handed `AQ==`).
  3. The legacy offset is written one below the entry's HLC, so a reader with the offset and not yet the cursor
     re-delivers rather than skips; `record()`'s doc says what holds only on the writing node —
     `an_offset_that_arrives_before_its_cursor_never_skips_a_sibling` (*was* `position ThroughHlc(512)`).
  4. Every `prompts/` key builder goes through `helpers::prompt_kv_key` (`a2a.rs`, `llm.rs` included).
  5. `validate()` refuses a `[[serve]]` name that is empty or holds a `/` — `a_serve_name_that_cannot_be_a_prompt_skill_is_refused_at_load`
     (*was* accepted).
  6. The two `cap/` cases are §3.6's follow-ups, not this row's.
  7. §38 and the constant's doc state that the 300 s window is the gateway's: an in-process caller behind a backlog
     longer than that is refused at dequeue.
  8. "Never clamped" narrowed to the two routes and the unit file; lock/elect `ttl_secs` and `rpc/call`'s
     `timeout_secs` still clamp; both SDKs refuse a period past 3600 locally (*was* sent; 4 py and 4 ts tests).
  9. The `Stale` message's lost line continuation, the test doc's constant name, the `CONSUMER_LOG` doc.

**F — Wire and crypto, one MINOR with a window (#611, delivered in 2.33.0).** Read against the branch's code.
- *A TLS node refuses unsigned `Data` frames* — `mycelium-core/src/connection.rs`, the `Data` arm: under a TLS
  identity and `kv_require_signed_frames` the frame is dropped and counted (`kv_unsigned_refused`; `GET /stats` `kv_unsigned_frames_refused`, `mycelium_kv_unsigned_frames_total{outcome="refused"}`);
  `a_tls_node_requiring_signed_frames_refuses_an_unsigned_data_frame` (seen applying the forged key on the unfixed
  arm). **Not unconditional in this release** — the refusal is the setting, default off, which is the window
  (next bullet but one); the unconditional refusal is row F2's, *not built*. The twenty-three agent write
  sites that sent bare `Data` frames sign (`framing::local_kv_wire_msg`; `scripts/check-signed-dispatch.sh` in
  `make check` and CI, with `--self-test`); `an_agent_write_reaches_a_peer_that_requires_signed_frames` (seen
  failing with the refusal built and the sites unrouted). **Not covered:** anti-entropy entries carry no author.
- *The removal check reads a peer's key structurally, not by byte-scanning the certificate* —
  `mycelium-core/src/tls.rs` `ed25519_key_from_cert_der` (`webpki::EndEntityCert::subject_public_key_info`, compared
  with RFC 8410's header), used by `refuse_if_removed` and `stream.rs` `peer_ed25519_key`;
  `a_planted_key_pattern_in_the_serial_does_not_fool_the_structural_read`,
  `a_removed_member_hiding_its_key_behind_a_planted_pattern_is_still_refused`,
  `a_non_ed25519_certificate_has_no_ed25519_key_whatever_its_serial_carries` — all three seen failing on the scan.
- *KV `SignedData` is domain-tagged* — `framing::kv_signing_message` (`mycelium.kv/update/1 ‖ u32 len ‖ canonical`),
  signed in `make_kv_wire_msg`, verified in `connection.rs`'s `SignedData` arm;
  `a_kv_signature_is_over_the_tagged_message_not_the_bare_bytes`, `a_tagged_kv_signature_is_accepted_at_the_connection`,
  `a_signature_under_another_tag_is_not_a_kv_signature` (seen failing first).
- *Each change carries a mixed-fleet window and an upgrade note in the 2.30.0 shape* — the bare KV signature
  accepted and counted (`kv_untagged_signatures`), the unsigned frame accepted and counted
  (`kv_unsigned_frames_accepted`; `an_unsigned_data_frame_is_applied_and_counted_during_the_window`), both on
  `GET /stats` and as metrics; `deprecations.md` §35 states each direction ("an upgraded node's KV writes reach a
  2.32 peer only by anti-entropy until that peer is upgraded"; "an upgraded node requiring signed frames drops a
  2.32 peer's agent writes until that peer is upgraded"); CHANGELOG `[Unreleased]` § Security. The certificate read
  is local and has no window. The window counters are asserted on `/stats` (`the_row_f_window_counters_are_on_gateway_stats`).
- *The #585 and #587 windows close in the same MINOR* — §23 (#585: the identity proof and the consensus signature)
  is closed: `helpers::validate_and_merge_identity` and `consensus::verify_consensus_signature` accept the tagged
  form only, `SignatureForm`/`sign_payload_as` removed, both counters removed;
  `a_bare_identity_proof_is_refused_now_the_window_is_closed`, `a_bare_proof_signed_by_the_victim_is_refused_and_flagged`,
  `a_consensus_signature_verifies_only_in_the_tagged_form`, `an_acceptor_answers_only_a_tagged_request` (seen
  failing against the allowance). **#587 opened no window** (its commit, CHANGELOG entry and §25 accept nothing
  for one release; the consensus-signature tag the brief attributed to it is #585's second half) — so nothing
  was closed for it.
- *#611's review, fixed before merge* — (1) a signed frame's signer bound to its sender:
  `connection.rs` `SignedData` arm, `kv_signer_mismatch`; `a_signed_frame_whose_signer_is_not_its_sender_is_refused`
  (seen applying V's own `sys/role/` key and an app key under M's signature). (2) the quorum-evidence write
  signed and the gate narrowed to marked receive paths, any spelling, with a three-plant self-test (connection.rs,
  a new agent file, a `use`-spelled `Data(`); `quorum_evidence_reaches_a_peer_that_requires_signed_frames` (seen:
  A never held B's evidence; the 6081c9e6 gate called a tree with all three plants clean). (4) the flip is row F2;
  `mesh.signed_writes` in the guarantee report, not in `secure-single-domain`. (6) the removal check fails closed
  on a certificate with no Ed25519 key; `a_certificate_without_an_ed25519_key_is_refused_by_the_removal_check`
  (seen `Ok(())`). (8) `a_bare_2_32_kv_signature_is_accepted_and_counted_during_the_window`,
  `a_gateway_kv_delete_reaches_a_peer_that_requires_signed_frames` (seen failing with `kv_write` toggled bare),
  `the_row_f_window_counters_are_on_gateway_stats` — the counters are per node now (`TransportBounds`). (9)
  **The second review** reproduced impersonation and silencing through that round's identity exemption (it trusted
  `sender`); the exemption is now a self-authenticating sealed record only (`connection::self_authenticating_identity`,
  counted `kv_identity_exempt_frames`), a node publishes the sealed record first unsigned and its legacy pair signed,
  and an identity tombstone removes no keys — `an_unsigned_identity_forgery_cannot_make_a_member_sign_as_another`,
  `an_identity_tombstone_does_not_erase_a_members_keys` (both postures),
  `only_a_self_authenticating_sealed_identity_is_exempt_from_the_refusal`, all seen failing on 59d86368; the gate
  skips only an inline test module (fourth plant, seen passing the old gate); the per-frame warnings are rate-limited
  (`a_warning_gate_lets_one_through_per_interval_and_counts_the_rest`, a new helper, no fail-first run). **What
  remains with `require_identity_proofs` off:** another member's identity is writable under the writer's own
  signature, detected not prevented. **The third review:** N4 — a replayed pre-rotation sealed record replaced the
  current one; an exempt record must now contain every key held or stored for the node, a stale one refused and counted
  (`kv_identity_stale_refused`; `a_replayed_pre_rotation_sealed_record_does_not_replace_the_current_one`, the
  reviewer's test, seen failing on 884f310f); first sighting stays trust on first use. L1 — the gate blanks string and
  char literals before counting braces (fifth plant, seen passing the old gate; a multi-line string can still miscount,
  stated). L2 — stated in §35. N5 — pre-existing, recorded as row Q, `revoke_key`'s doc corrected. **CI's co-op
  demo 04** exposed a shutdown race the signed retraction made reliable (a provider's capability tombstone, sent as
  its handle dropped during shutdown, never left); graceful shutdown now drains queued frames before signalling —
  `a_capability_retracted_at_shutdown_reaches_the_peers`, seen failing first; the co-op suite 13/13 locally.
  `start()` warns when `kv_require_signed_frames` is inert (`kv_require_signed_frames_without_tls_is_inert`); the
  warning's emission itself is not asserted. (3, 5, 7) answered in the docs: the refusal is bypassable through
  anti-entropy; upgraded nodes sign tagged at once (the 2.32.0 shape) and reach 2.32 peers by anti-entropy only;
  revocation events join the untagged list.
- *Documentation follow-through* — `deprecations.md` §35 and the §23 closure note; `docs/threat-model.md` Boundary A;
  `what-is-proven.md`'s KV residual moved to the CI table (role claims and audit records remain in the third);
  `configuration.md`'s `kv_require_signed_frames` row; the identity-authentication and federated-domains records
  amended; wiki `dev/security.md`; `docs/wiki/dev/.log/2026-10-12-f-wire-crypto.md`.

**F2 — The refusal unconditional (#624, released in 2.34.0).** Read against the branch's code; the doors enumerated first
(`grep -rn 'WireMessage::Data\b\|WireMessage::SignedData\|StateResponse\|apply_inbound('` over `mycelium-core/src`
and `src` — one `Data` arm, one `SignedData` arm, one `StateResponse` arm in `connection.rs`, the codec, the fuzz
harness's decode-only `wire_frame_apply`; `grep -rn 'kv_require_signed_frames\|KV_REQUIRE_SIGNED_FRAMES'` — the field,
`Default`, the env override, `kv_require_signed_frames_is_inert`, the `start()` warning, the guarantee, the
`Data` arm, the tests, the docs; `grep -rn 'kv_unsigned_accepted\|kv_untagged_signatures\|mycelium_kv_'` — the two
`TransportBounds` fields, two `metrics::counter!` sites, `GET /stats`, the tests; no SDK, dashboard or alert reads
either counter).
- *A TLS node refuses an unsigned `Data` frame whatever `kv_require_signed_frames` says* — `connection.rs`, the
  `Data` arm: under a TLS identity every unsigned frame but the exempt ones is dropped and counted
  (`kv_unsigned_refused`), the setting read nowhere; `an_unsigned_data_frame_is_refused_whatever_the_setting_says`
  (seen applying the forged key on 4251d50a); a node without `[tls]` unchanged
  (`a_node_without_tls_still_applies_an_unsigned_frame`, passes on both — not a regression test).
- *… and a bare KV `SignedData` signature* — the `SignedData` arm verifies the tagged form only; a signature that
  verifies bare is counted (`kv_untagged_refused`, `GET /stats` `kv_untagged_signatures_refused`,
  `mycelium_kv_untagged_refused_total`) and named in a rate-limited warning; `a_bare_2_32_kv_signature_is_refused`
  (seen applying the key on 4251d50a).
- *The setting retired or kept as a no-op, stated* — **retired as a no-op**: `#[deprecated(since = "2.34.0")]`, still
  parsed from TOML and `GOSSIP_KV_REQUIRE_SIGNED_FRAMES`, `kv_require_signed_frames_is_inert` true wherever it is set
  and `start()` warns then (`kv_require_signed_frames_is_inert_wherever_it_is_set`, seen failing on 4251d50a: "set with
  [tls]" read as enforcing; the warning's emission itself is not asserted); a node that still sets it refuses the same
  (`a_tls_node_that_sets_the_retired_setting_refuses_an_unsigned_data_frame`). An explicit `false` is not an opt-out
  (stated, `deprecations.md` §40).
- *The window counters stop rising or are removed, stated in `deprecations.md`* — **stop rising**: both
  `TransportBounds` fields kept and reported on `GET /stats` at zero (nothing raises them; the API-shape rule), their
  metrics no longer emitted; asserted at zero in the two refusal tests, and still reported on `/stats` (`the_row_f_window_counters_are_on_gateway_stats`)
  (`the_row_f_window_counters_are_on_gateway_stats`); §40 and the §35 closure note.
- *`mesh.signed_writes` resolves `enforced` under `[tls]`* — rev 2, on `[tls]` alone, names the bare signature;
  `mesh_signed_writes_is_enforced_under_tls_by_default` (seen `not_configured` on 4251d50a). *Considered for
  `secure-single-domain`* — **added**, rev 5: it resolves on exactly what `mesh.tls` does, so rev 5 admits every node rev
  4 admitted (`the_secure_profiles_required_set_is_pinned`, the two refusal tests' revision).
- *The identity and certificate exemptions keep passing* — `only_a_self_authenticating_sealed_identity_is_exempt_from_the_refusal`
  now runs at the default (seen failing on 4251d50a: all five refused frames applied); the certificate record's
  exemption is exercised by row Q's multi-node tests, whose fleets no longer set the flag; the whole `lib_tests`
  module (263 tests, the multi-node set among them) 12× green.
- *Every agent write still reaches a peer* — `an_agent_write_reaches_a_peer_that_requires_signed_frames`,
  `quorum_evidence_reaches_a_peer_that_requires_signed_frames`, `a_gateway_kv_delete_reaches_a_peer_that_requires_signed_frames`,
  `a_capability_retracted_at_shutdown_reaches_the_peers` at the default; the co-op suite locally.
- *#624's review, four low findings* — (1) `advertise_locality()` ran before the TLS install, so its frame left
  unsigned: moved after it (`lifecycle.rs`); the only earlier writes are the two exempt records. A two-node test was
  written and run on 6d97464b and after the move: the frame reached B by gossip in neither (dispatched before any
  connection), so it was not kept — **not deterministic, stated**. (2) a refused frame consumes its nonce —
  pre-existing, stated in §40 and Boundary A, code unchanged. (3) `configuration.md`'s `profile` row says rev 5, 20 ids.
  (4) the bare-signature warning has its own per-connection gate; unsigned refusals stay at `debug`, reason in §40.
- *The anti-entropy residual closed or restated* — **restated, not built**: closing it needs a `SyncEntry` that carries
  its originator's signature — a wire change (v13) with its own window; restated in §40, the threat model's Boundary A,
  `what-is-proven.md`'s third table and the config field's doc.

**Q — Revocation reaches every verifier (#616, released in 2.33.0; decision record `docs/design/revocation-authority.md`
rev 3).** #616's first head (`e5c2c27e`) wired every verifier to one answer and was right about that; its adversarial
review found the *authority* behind it wrong (any held key revoked any other, for ever — a poisoned key, a first
sighting after a restart or any leaked retired key silenced a node, and a restart bypassed the chaining fix). Two design
reviews later (rev 1 narrowed; rev 2 the reviewer's minimal sound set; rev 3 its three named changes, plus links cut as
unproduced), the row closes as follows. The verifiers were enumerated with
`grep -rn "peer_keys\|known_verifying_keys\|revoked_key_set\|verify_bytes" src mycelium-core/src mycelium-*/src` and
`grep -rln "verify_bytes\|\.verify(&"`; the PR body has the table.
- *Filtered from the `peer_keys`-based KV `SignedData` verifier* — `connection.rs`'s arm verifies against
  `CoreCtx::trusted_keys` (an anchored node's anchored, unrevoked keys; a legacy node's retained set);
  `a_kv_write_signed_by_a_revoked_key_is_refused_once_the_revocation_is_seen` (seen failing on 7c967ba3).
- *From identity-proof chaining* — `validate_and_merge_identity_with_revocations` (a revoked signer chains nothing), and
  for an anchored node no chained key verifies unless a certificate anchors it;
  `an_identity_record_chained_through_a_revoked_key_is_not_merged` (7c967ba3) and
  `a_fork_from_a_revoked_key_is_not_trusted_after_the_verifier_restarts` (the review's restart bypass; seen failing on
  e5c2c27e).
- *From the unsigned identity exemption* — `self_authenticating_identity` refuses a sealed record whose signer the node
  revoked or, for an anchored node, has no standing; `a_sealed_record_signed_by_a_revoked_key_is_not_exempt` (7c967ba3).
- *Not only consensus and `known_verifying_keys`* — consensus (`decode_verify`, its raw-KV fallback removed),
  `known_verifying_keys`, caller envelopes, knowledge keys and `mycelium-agentfacts` read `trusted_keys`;
  agentfacts' `a_field_signed_by_a_key_written_into_the_raw_identity_does_not_verify` (seen failing on e5c2c27e);
  `a_tls_only_node_honours_a_revocation` (a `tls` build; passes on e5c2c27e too — the review's finding 7 was coverage).
- *A test that a `SignedData` signed by a revoked key is refused at a peer that has seen the revocation* — the first
  bullet's, and across the verifier's restart `a_revocation_still_filters_after_the_verifier_restarts`, and with the
  revocation hidden while the verifier was down `a_revocation_hidden_while_the_verifier_was_down_still_counts` (the
  journal; seen failing on e5c2c27e).
- *`revoke_key`'s doc made true* — `src/agent/revocation.rs`'s module doc states standing, who may revoke, the records,
  order, restart and hiding; `rotate_identity_on_compromise` and `revoke_identity_key` state what they rely on and do
  not cover.
- **Who may revoke (the review's findings 2 and 3).** Standing only from certificate records
  (`sys/identity-cert/{node}/{key}`, a CA-issued certificate naming the node by URI, issuance in the serial, bounded by
  `wall_now_ms` plus the skew — `identity_cert_future`); an anchored node trusts exactly its anchored keys; a revocation
  of P counts only when signed by an anchored key issued after P's. `a_poisoned_identity_key_neither_revokes_nor_signs_for_an_anchored_member`,
  `a_first_sighted_key_after_a_restart_cannot_revoke_an_anchored_member`, `a_retired_key_cannot_revoke_its_successor_and_rotation_continues`
  (each seen failing on e5c2c27e); `a_certificate_issued_in_the_future_outranks_nothing`, `a_legacy_ip_only_certificate_anchors_nothing`
  (guards on the new path). Revocations keyed `(P, S)`, self-contained, the v1 bytes first (`a_v2_record_is_a_v1_record_followed_by_a_trailer_both_readers_decode`);
  owner republish and the tripwire (`an_owner_republishes_its_overwritten_certificate_record`, seen failing on e5c2c27e).
  `deprecations.md` §39; guarantee `id.revocation_authority`.
- **The final review's round** (`38da0472`; named fixes only, each seen failing there): history verifies under a
  verify-only held-minus-revoked set (`an_audit_chain_sealed_under_a_key_without_a_certificate_record_survives_restarts`);
  first-issuance ranking, counted-stays-counted and the start refusal (`a_revoked_key_restored_at_its_node_does_not_regain_trust_at_a_peer`,
  `a_node_whose_key_pem_names_a_retired_key_refuses_to_start`); the fold's cost bounded before checks
  (`junk_revocation_records_keep_a_fold_bounded`); the clock-step floor (`a_rotation_after_the_clock_steps_back_still_outranks_its_predecessor`);
  adoption only under the node's own keys (`an_owner_does_not_adopt_a_revocation_planted_through_its_raw_identity`);
  idempotent revocation (`revoking_one_key_twice_writes_one_record`); `compute` merges (inspection — a race no test
  reproduces); the three test labels corrected. **The confirming review's N1–N2** (seen failing on 39cfb571):
  provisional revocations of unanchored keys and no signer the node counted as revoked
  (`a_thiefs_revocation_judged_before_the_successors_certificate_does_not_lock_in`), the own certificate anchoring
  first at start (`a_planted_record_does_not_refuse_a_start_whose_own_certificate_record_is_missing`), the start
  history from the node's own records (`a_raw_identity_value_a_member_writes_does_not_enter_the_owners_history`);
  N3 (the certificate cache clears rather than evicting) and N4 (a CA holder can refuse a node's start) stated.
  **The N1/N2 check's NEW-1 and NEW-2** (seen failing on 4908ecd3): audit recovery never seals over an existing record,
  reporting the unverified prefix (`an_audit_genesis_survives_an_upgrade_after_an_old_version_rotation`); the
  revoked-signer rule dropped (`two_compromise_rotations_learned_out_of_order_leave_the_oldest_key_revoked`).
  **The safety net's review, H1/M1/L1/L2** (seen failing on 81b70a2e): strict key/body reading, skip-occupied sealing
  with `checked_add`, the audit prefixes self-owned, segment-by-segment verification, a real unverified count, pruning
  that keeps unverified records (`a_forged_high_seq_record_neither_pushes_nor_wraps_the_numbering`,
  `a_far_away_unverified_record_is_reported_not_followed`, `an_audit_record_whose_key_and_body_disagree_is_ignored`,
  `a_peers_write_into_a_nodes_audit_stream_trips_the_tripwire`, `one_planted_record_does_not_leave_the_rest_of_the_stream_unverifiable`).
  **The H1/M1 review's N-A–N-D**: `verify_linked` public (`a_stream_with_a_skipped_slot_verifies_under_verify_linked`),
  the tripwire test controlled, the seal never refused by planted records, the free slot found outside the lock (`a_planted_run_of_any_length_leaves_the_node_sealing_and_is_reported`), kept
  records' removal documented, and the checkpoint-boundary residual fixed (case (c) of
  `recover_chain_head_anchors_at_a_checkpoint_or_reports_the_gap`).
- **Not built, stated:** no protection against a holder of the fleet CA key (every node in the development posture);
  the secure posture cannot rotate (recovery is re-issue only); a node with a pre-row-Q certificate has no standing
  until re-issued, and keys it revoked before the upgrade verify again at upgraded nodes until then; a retired key that
  never had a URI-SAN certificate stops verifying *live* signatures for a re-anchored node (history — the audit chain —
  verifies under the held-minus-revoked set, the final review's round); unsigned
  `Data` and anti-entropy; ~~the mTLS handshake does not refuse a revoked key~~ (delivered by the follow-up, §3.6 under
  Q); a
  node without persistence forgets a revocation hidden while it was down until the owner republishes; the fold walks
  every node with records on each change (bounded per node, not per-node incremental).

**S — Identity proofs on by default (#623, released in 2.34.0).** Read against the branch's code. The doors were
enumerated with `git grep -n "require_identity_proofs\|resolve_identity_record\|validate_and_merge_identity\|merge_peer_keys\|kv_ns::IDENTITY"`
over `src mycelium-core/src mycelium-*/src`: a node's keys are learned from gossip at two sites, `prewarm_peer_keys`
and `start_identity_watcher`, both through `identity_resync` → `resolve_identity_record` →
`validate_and_merge_identity_with_revocations`, each reading the one config value; besides them a key enters
`peer_keys` only at the handshake anchor (`record_peer_anchor`, CA-validated); `self_authenticating_identity` (the
unsigned exemption) and the own-history build read no flag; `mycelium-agentfacts` reads the raw value for order only,
filtered by trusted keys. The config value has three sources — `Default`, serde, the environment — each tested.
**#623's review found a writer the grep missed** (it searched `kv_ns::IDENTITY`, not `format!("sys/identity/{}")`):
`rotate_identity` built the new history from the raw `sys/identity/{self}` value and signed it with the trusted prior
key into the sealed record, laundering a planted key into C's authenticated history at every peer, with proofs on.
Now built from `revocation::own_history` — `rotation_does_not_launder_a_poisoned_bare_identity_into_the_history`
(seen failing on 1e0a648e: "LAUNDERED: after C rotated, A's poisoned key is in C's history set at B"; its legacy-
certificate twin is a guard, since a rotation re-anchors the node). Re-grep (`"sys/identity/`, `format!("sys/identity/{`,
`kv_ns::IDENTITY`): `lifecycle.rs` start path — writes only, history from `own_history_at_start`; the identity watcher
and prewarm — gated by the flag; `mod.rs` rotation — fixed; `mycelium-agentfacts` `crdt.rs:161` — order only, filtered
by trusted keys; `connection::self_authenticating_identity` (the unsigned exemption's `Stale` check, `connection.rs:308`) — reads the stored bare list only as keys
a new record must *contain*, so it grants nothing, but a member's planted bare list makes a genuine unsigned sealed
record count as `Stale` at gossip (refused; it still arrives by anti-entropy) — a liveness residual since 2.33.0,
read from the code and not reproduced, recorded, not changed here; the rest are tests, examples' wait conditions and the tripwire's prefix list.
- *The 2.14.0 attempt re-examined first* — `8b588c68` (#368) flipped it; `7cb3b872` (#372) reverted it for the
  Docker suite's `S12 leader election … Nodes disagree on leader`; `12a69598` (#373) corrected the diagnosis (the flag
  is inert without TLS and that suite runs none) and shipped the sealed record, the precondition the revert named; the
  S12 log resolved the failure the same day as an election with a quorum of one (S12 joined no group), closed by
  #377. Flipping the default and running every lib suite, the core suite, the co-op demos and `make check` found no
  failure the flag caused (the PR body lists each run).
- *Defaults to `true`* — `GossipConfig::default()`; `the_default_requires_identity_proofs` (seen failing on 4251d50a).
  **Two defects the flip exposed:** the field's field-level `#[serde(default)]` resolved a TOML file that never named
  it to `bool`'s `false` — `a_config_file_that_never_names_identity_proofs_requires_them`, seen failing on 4251d50a
  and again with only `Default` flipped; and `GOSSIP_REQUIRE_IDENTITY_PROOFS` read any value but four as `false`, so a
  typo disabled it — strict now, `the_identity_proofs_setting_parses_strictly_from_the_environment` (seen failing).
- *A bare key list without a proof is refused everywhere a node's keys are learned* — the two gossip sites share one
  function; `a_default_configuration_rejects_an_unsigned_identity_entry` (seen failing on 4251d50a).
- *Closing the residual rows F and Q state* — `by_default_a_poisoned_identity_key_does_not_reach_the_history_set`
  (seen failing on 4251d50a: "HISTORY: … is in C's history set at B" in a `tls` build, "FORGED: A's audit record signed
  by its poisoned key verifies as C's history at B" under `compliance`) and
  `by_default_a_poisoned_identity_key_does_not_sign_for_a_legacy_certificate_node` (C on an IP-only certificate; seen
  failing: "IMPERSONATION: by default, a key A wrote into C's identity signs as C at B").
- *A mixed-fleet window in the 2.30.0 shape, `false` an explicit opt-out* — `deprecations.md` §41.
  **The boundary (the PR's first statement, "before 2.14.0", corrected by #623's review, finding 2):** since 2.33.0
  (row F) only a tagged proof is accepted, in either posture (`helpers::identity_proof_message`), so a 2.3.0–2.31.x
  peer is not learned from gossip with or without the flag. Row S cuts off nobody 2.33.0 did not already cut off
  except a node from **before 2.3.0** (no proof at all), the one node `false` re-admits — as the cell said. A direct
  connection still anchors any peer's certificate key. The strict environment parse refuses an empty value, as
  `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED` does; §41 names the refused spellings (finding 3).
  `an_explicit_false_still_opts_out_of_identity_proofs` (a guard; passes on 4251d50a too). A TLS-less node: inert,
  no warning, no refusal; the report names `[tls]` as missing.
- *`id.proofs_required` resolves `enforced` by default* — `id_proofs_required_resolves_enforced_by_default` (seen
  failing on 4251d50a); its `needs` text changed, catalogue regenerated.
- *Documentation* — CHANGELOG; `deprecations.md` §41 and its table row; `configuration.md`; guide 09, 23, 24;
  `cert-rotation.md`, `production-readiness.md`, `shared-responsibility-matrix.md`, `companions.md`, `audit.md`,
  `observability.md`; `docs/threat-model.md` Boundary A; `what-is-proven.md` (the residual moved from the third table
  to the CI table); the design records that cited the default; wiki `dev/security.md`, `dev/operations.md`,
  `dev/companions/commitment.md`; `docs/wiki/dev/.log/2026-10-13-s-proofs-default.md`.
- *Finding 4* — `examples/identity_one_record.rs`'s "opt-in under test" comment corrected.
- *The confirming check's low finding* — rotation signed the sealed record with the prior key and never re-signed it,
  so on a legacy-certificate node a second rotation's `own_history` ignored that record and dropped the original key.
  `rotate_identity` (and so `rotate_identity_on_compromise`, which calls it) now re-signs and republishes the record
  and proof with the new key after the cut-over, keeping the prior-key record first for the chain;
  `a_double_rotation_keeps_the_original_key_in_the_published_history` (seen failing on 0f9d417b: "k0 dropped: a
  legacy-certificate node's history lost its original key after two rotations (2 keys)"). The start path's loss
  after one rotation and a restart has the same cause and the same fix (`own_history_at_start` now finds a record
  signed by the current key) but no test: restarting a legacy-certificate node after a rotation means reconfiguring
  its pre-issued certificate, which the test helpers do not do.
- **Not built, stated:** first sighting of a node never seen stays trust on first use (anchors close it); a pre-2.3.0
  peer is not learned from gossip; a planted bare list can make a genuine unsigned sealed record `Stale` at gossip
  (`connection::self_authenticating_identity`, anti-entropy still delivers it); an un-upgraded 2.33 peer keeps proofs off until it is upgraded or configured, so
  the residual stays open *at it*; anti-entropy entries carry no author.

**T — Say loudly when the CA key is on the node (#622, released in 2.34.0).** Read against the merged code at the
2.34.0 cut by an independent reviewer. The doors enumerated first (`git grep -n 'log_report\|ca_key_on_node_warning\|CA_KEY_ON_NODE_WARNING\|id.ca_key_off_node'`):
one emission site, `guarantee::log_report`, called once from `start()` (`src/agent/lifecycle.rs:192`) after the
report is resolved and before the profile check (so a `secure-single-domain` node that will refuse still logs it
first); no other caller.
- *At `start()` a node that holds the CA key and runs no profile, or a profile other than `dev`, logs one prominent
  warning* — `guarantee::ca_key_on_node_warning` (`src/agent/guarantee.rs:542`) fires when `id.ca_key_off_node`
  resolves `not_configured` for a reason other than missing `[tls]`: no `cert_pem` (so `start()` re-signs with the CA
  key), `ca-key.pem` in `auto_cert_dir`, or no CA yet (`start()` is about to mint one here) (`guarantee.rs:829-835`).
  Silent only when the profile is explicitly selected as `dev` (an unset profile resolves to `dev` unselected and
  warns). `log_report` emits it once per `start()` at `WARN`, first in the report block (`guarantee.rs:551-553`).
- *… naming the consequence and the remedy* — `CA_KEY_ON_NODE_WARNING` (`guarantee.rs:534`): one compromised host
  can mint a certificate for every node and key revocation cannot recover a stolen identity; issue node certificates
  on a separate CA host with `mycelium tls issue` and give the node `[tls] cert_pem` + `key_pem`
  (`docs/operations/cert-rotation.md`).
- *The `id.ca_key_off_node` guarantee text names identity compromise and revocation, not only removal (catalogue
  regenerated)* — `guarantee.rs:821-823`; `docs/reference/guarantee-catalogue.md:20`, `.json:119-128`, gated by
  `the_checked_in_guarantee_catalogue_is_current`.
- *`dev` states the trade-off rather than warning* — the warning is suppressed under an explicit `dev`; the log then
  carries only the generic `profile dev — nothing required; this is not a production profile` (`guarantee.rs:562`,
  which predates T) and `id.ca_key_off_node`'s `not_configured` line. The trade-off is stated in the documentation
  (`docs/guide/09-security.md:96-100`). *A dev-specific log line stating the trade-off: not built.*
- *The quick-start and production-readiness pages say which posture they set up* — there is no page named
  quick-start; the TLS quick-start is guide 09's snippet, which names `TlsConfig::default()` the development posture
  and the off-node certificate the production one (`docs/guide/09-security.md:96-100`); production-readiness names
  the warning and when `dev` silences it (`docs/operations/production-readiness.md:68`). The deployment page's
  "TLS / identity" snippet, which sets up the CA-key-on-node posture, says so since the 2.34.0 cut
  (`docs/operations/deployment.md`).
- *A test pins the warning on and off* — `a_node_holding_the_ca_key_is_warned_unless_it_chose_dev`
  (`guarantee.rs:1100`, seen failing with the check stubbed out): no profile with a CA key → warned, the text naming
  "every node" and "mycelium tls issue"; `secure-single-domain` → warned; explicit `dev` → none; no `[tls]` → none.
  It tests the predicate, not the emission: that `log_report` logs at `WARN` is not asserted, and the quiet case of
  a pre-issued certificate with no CA key on the node is not asserted.
- **Not built, stated:** the CA key stays on every node in the development posture (the warning says so; it does
  not move the key); no dev-specific log line for the trade-off; the warning's emission is not asserted by a test.

**N — A2A at the current specification (#633, released in 2.35.0).** The doors enumerated first
(`git grep -n 'agent.json\|"/a2a"\|tasks/send\|tasks/sendSubscribe\|tasks/get\|tasks/cancel' -- src examples tests mycelium-py/src mycelium-ts/src`):
the card handler and the one JSON-RPC handler in `src/agent/a2a.rs`; the router's public list
(`http::PUBLIC_PATHS`) and `/a2a`'s optional auth (`authz::gateway_auth_if_gateway_path`, by path, unchanged); the
federation edge's authorisation inside the send; the federation client (`src/federation/client.rs`, sends
`tasks/send` — unchanged, kept); `mycelium-py`'s and `mycelium-ts`' `A2aClient` (old path and methods — not moved,
below); the examples `a2a_skill_authority` (moved to the new card path), `a2a_langchain`, `federated_domains`,
`federation_trust_is_not_transitive`, `confined_fleet_node` and `community/ci_smoke.sh` (old methods, kept for the
window).
- *The card at `/.well-known/agent-card.json` (the old path kept for one release)* — both routes on one handler
  (`a2a_router_full`), both in `PUBLIC_PATHS`, so `every_listed_public_path_is_mounted_and_public_and_gated_paths_are_not`
  asserts each is mounted and public (seen failing with the new route removed: "is mounted");
  `deprecations.md` §46 names the window.
- *naming the gateway's own URL and scheme (https under `gateway_tls`) with `/a2a`* — delivered in 2.34.0 (#621):
  `a2a_endpoint_url`, `the_agent_card_names_the_gateways_a2a_endpoint_not_the_gossip_port`.
- *and its supported interfaces and protocol versions* — `supportedInterfaces`, JSON-RPC `1.0` then `0.3`, each at
  the `/a2a` URL; `the_card_names_a2a_once_per_protocol_version_and_how_a_message_reaches_a_skill`, and the SDK's own
  resolver reading it (`test_the_card_resolves_at_the_sdks_default_path_and_offers_jsonrpc_1_0`).
- *the A2A 1.0 methods (`SendMessage`, `SendStreamingMessage`, `GetTask`, `CancelTask`) and the 0.3 names
  (`message/send`, `message/stream`) served beside the old ones* — the dispatcher's method table in
  `a2a_jsonrpc_full`, each answering in its generation's shapes (`render_task`, `render_send_result`,
  `stream_events`); `tasks/get` / `tasks/cancel`, shared by pre-0.2 and 0.3, answer in the generation that created
  the task. `the_current_a2a_methods_reach_the_skill_and_answer_in_their_generations_shapes` (seen failing first:
  every new name `-32601`).
- *which stay for one release with a deprecation entry* — `deprecations.md` §46 and its table row.
- *a message reaches a skill without `skillId` (a declared default skill, or the skill named in the message's
  metadata — decided in the PR, stated on the card)* — decided: **both**, `metadata.skillId` (the message's or the
  request's, which must agree) first, then the default an embedder declares (`GossipAgent::with_a2a_default_skill`),
  else `-32602` naming `metadata.skillId`; the card's `description` states which applies.
  `a_current_send_names_its_skill_in_metadata_or_reaches_the_default`; with the SDK,
  `test_send_message_reaches_the_default_skill` and `test_a_skill_named_in_metadata_is_called_and_an_unknown_one_is_refused`.
- *every new method runs the same doors as `tasks/send` — the action evaluator, mandates, evidence, task ownership* —
  every send in every generation goes through `dispatch_send` (unary) or `tasks_send_subscribe` (streamed), the paths
  `tasks/send` and `tasks/sendSubscribe` ran: the federation edge (a federated stream, get or cancel refused in every
  generation's name), the reservation and its owner rule, skill resolution, `ae_preflight` with the request's
  `metadata._meta`, the mandate to the provider, `ae_record_execution`. Task ownership:
  `GetTask`/`CancelTask` refuse another identity and an anonymous caller `-32004` in the end-to-end test; the
  federated refusals in `a_federated_call_crosses_and_the_meshes_still_never_merge` (5a-bis, 5g, and 6b — a federated
  `SendMessage` crosses and is authorised against `metadata.skillId`'s export; seen failing first, `-32601`). *The
  evidence record per new method is not asserted separately:* it is the shared call in the shared path.
- *and the C7 bypass matrix gains each new method* — `test_c7_the_bypass_matrix_no_door_runs_revoked_work` tries all
  six send names, plant (each reaches the skill once, seen failing first on `message/send`) and revocation (none
  does). `GetTask`/`CancelTask` dispatch nothing and are not rows.
- *the probe becomes a CI test driving the real `a2a-sdk` client against a node* — CI job `a2a-sdk`:
  `a2a-sdk[http-server]==1.2.2` (pinned; `test_the_sdk_is_the_version_the_row_names`) against
  `examples/a2a_sdk_node.rs`, `tests/a2a-sdk/test_a2a_sdk.py` — the card resolver at its default path, a client from
  `ClientFactory`, `send_message` unary and streamed, `get_task`, and the 0.3 compatibility transport; collected by
  the test universe, `MYCELIUM_A2A_LIVE_REQUIRED` in the step that starts the node. Its failing-first is the probe's
  own output (`docs/plans/external/2026-10-12-a2a-sdk-probe/probe-output.txt`).
- *The independent review (#633)* — five findings, no blocker. Fixed: a card skill lacked `tags`, which 0.3's card
  schema requires, so a 0.3 client refused the card (`tags` = the namespace;
  `test_the_card_validates_as_an_a2a_0_3_card`, seen failing with the field omitted); a `tasks/send` naming a task a
  0.3/1.0 method created re-ran the skill and replaced the task (refused `-32004`, `Unclaimable::NotResendable`;
  seen failing in the end-to-end test); the confined-fleet suite's doors (`examples/confined_fleet_node.rs`, C7's
  real-process sibling) try all six send names, its plant floor six. Documented: a `data` part is re-serialised
  (keys sorted; an integer beyond 64 bits, or a decimal, through an `f64`) and the mandate digest is over that form; the guide's SDK
  snippet runs as a script. Answered, kept: federation refusals stay `-32003`/`-32004` on every generation (the
  federation client and partners match those codes; the message names the reason).
- **Not built, stated:** `mycelium-py`'s and `mycelium-ts`' `A2aClient` still use `/.well-known/agent.json` and
  `tasks/send` (they move before the old names are removed); a message naming a `taskId` is refused rather than
  continuing a task (a task here is complete when its send returns); push notifications, `ListTasks`,
  `SubscribeToTask`, the extended card, a task's `history`, and the HTTP+JSON and gRPC bindings are not served;
  `A2A-Version` is not checked.

**O — A Strands session store on Mycelium (#634, released in 2.35.0).** The doors enumerated first: Strands'
`SessionRepository` (`strands/session/session_repository.py` in `strands-agents` 1.61.1, twelve methods, and the
`delete_session` its own file and S3 managers add) and the SDK verbs the store reaches the node with
(`MyceliumAgent.get`/`set`/`delete`/`keys`, `mycelium-py/src/mycelium/agent.py`, behind `kv:read`/`kv:write`,
`authz.rs`). The KV routes refuse owned namespaces (`refuse_protected_key`); `strands/` is an application namespace.
- *a companion package (Python, beside `langgraph-checkpoint-mycelium`) implementing Strands Agents' `SessionManager`
  over the Mycelium Python SDK* — `strands-session-mycelium/`, `MyceliumSessionManager` (a
  `RepositorySessionManager`) over `MyceliumSessionRepository`, every method of the interface implemented
  (`test_every_method_is_implemented_here`).
- *so an agent's conversation and state, and a swarm's shared memory, live in the fleet's KV rather than a file or a
  bucket* — `test_a_conversation_and_its_state_resume_in_another_manager` (a real `Agent`, a scripted model; the
  messages and `agent.state` back in a new manager) and `test_a_swarms_shared_state_lives_in_the_session` (a real
  `Swarm`; its serialized state is the session's `multi/` row). Across two nodes:
  `test_a_session_written_on_one_node_resumes_on_another`.
- *a save returns the SDK's receipt and its docs say which rung it names (a local application, not replication — the
  checkpointer's wording)* — every write returns the SDK's `KvReceipt` (`_write`), kept on `last_receipt` and passed
  to `on_receipt` (`test_every_write_hands_back_the_sdks_receipt`; against a node, the live test asserts an
  `operation_id` and a `local_durability`); the README's "What a save's receipt names" and the module doc say rung 1 and
  the gateway node's disk, not replication. `require_on_disk` added (`test_require_on_disk_refuses_a_write_that_is_not`).
  Strands' interface returns `None` from its writes, so the receipt is on the manager, not the return value.
- *an incomplete or unreadable session is an error, never an empty one* — `IncompleteSession` (a `SessionException`,
  with `missing`): a session row absent while its agents are present, an agent row absent while its messages are, a
  message missing below the larger of the stored count and the highest index present, a missing count. Five tests,
  seen failing first with the checks removed (the store then returned the rows it had, as Strands' own managers do):
  the middle message, the last message, the agent row, the session row, the count. Unreadable: a row that is not a
  JSON object, and a gateway error, raise `SessionException` (`test_an_unreadable_row_is_an_error_not_an_absent_one`,
  `test_a_gateway_refusal_is_an_error_and_creates_nothing`, the latter also showing nothing is created over a 401), and
  so does a row that is JSON but not its record, a `message_id` that disagrees with its key included (review finding
  6). A failed message write leaves no hole: the store holds it and writes it, in order, before any later message
  (review finding 1). **Not detectable, stated:** a node behind as a whole (an older count, none of the later
  messages) reads an older, complete conversation; claims (below) stop it writing over the newer one.
- *concurrent agents in one session do not lose each other's writes, or the limit is stated* — both: different agent
  ids write disjoint rows (`test_two_agents_in_one_session_keep_each_others_writes`; across two nodes at once,
  `test_two_agents_on_two_nodes_in_one_session_keep_both_conversations`), and, since the claims below, two writers of
  *one* agent or swarm cannot write over each other either (refused, `StaleWriter`). A count row that lags its
  messages reads them rather than overwriting them (`test_messages_ahead_of_a_lagging_count_are_read_and_not_overwritten`).
- *its live suite runs in CI against a real node* — `tests/test_live.py` in the `python-sdk` job's own step against
  three meshed `mycelium` nodes, which vote (the store's claims are consensus writes), with
  `MYCELIUM_STRANDS_LIVE_REQUIRED`; collected by the test
  universe (its skip is a `skipif` mark, so `--collect-only` lists it — it was a module-level skip, which listed
  nothing, until review finding 4); the inventory check and its mutation suite pass with the new directory.
- *pinned to a Strands release and re-checked when Strands changes the interface* — `strands-agents==1.61.1` in the
  package's dependencies (so CI installs exactly it); `tests/test_interface.py` asserts the installed version and
  records each `SessionRepository` method's parameters, so a release that changes the interface fails before the pin
  moves.
- *The independent review (#634)* — nine findings. Fixed, each with a test seen failing first: (1) a failed message
  write left a hole no retry filled, because Strands has moved to the next index by then — every later resume raised
  `IncompleteSession` for a row that would never arrive (now held and written in order;
  `test_a_failed_message_write_is_held_and_written_before_the_next`,
  `test_a_message_that_cannot_be_stored_holds_every_later_one_back`); (2) the row limit was stated as
  `MAX_KV_WRITE_BYTES` (about 9.94 MiB) while the gateway's 2 MiB request body, carrying the row base64-encoded,
  refused anything over about 1.5 MiB with a 413 — the store now computes the request's size (`request_bytes`), and
  the live suite writes the largest row it allows through a real gateway
  (`test_the_largest_row_the_store_sends_is_one_the_gateway_takes`; a probe found the gateway's limit within a few
  bytes of it); (4) the live suite's module-level skip hid it from the test universe; (6) a JSON row missing its
  fields raised `TypeError`, and a `message_id` was not checked against its key. Documented: (3) "never a shorter
  conversation" overclaimed — a node behind as a whole reads an older one; (8) a swarm's or graph's state that has not
  arrived is recreated, named beside sessions and agents; `delete_session` racing a writer is unsupported. (5) The
  README's install line installs `./mycelium-py` too; (7) `make check-full` runs the directory and `src/lib.rs`'s KV
  table names `strands/`. Answered: (9) the interface record covers `SessionRepository`'s signatures; the
  `RepositorySessionManager` behaviour the store relies on (the index advanced before `create_message`, the offset
  from `removed_message_count`) is exercised by the behaviour tests under the exact pin, and a resumed swarm is
  Strands' (it resets a completed swarm) — the store's half, its row, is tested. The reviewer confirmed 1, 2, 4–7 and
  accepted 3, 8, 9, and found two more of finding 1's family, fixed with tests seen failing first: (A) a failed
  count write at `create_agent` left the agent unresumable — a missing count with no messages now reads as zero
  (`test_a_failed_count_write_at_creation_leaves_the_agent_resumable`); (B) an agent row ahead of its messages (a
  sliding window's removed count at or past the messages here) read as empty, and Strands restarted at message 0,
  overwriting it — now `IncompleteSession` (`test_an_offset_past_the_messages_here_is_incomplete_not_empty`,
  `test_an_agent_whose_window_moved_on_resumes_only_once_its_messages_have`). (C) The held-message error no longer
  says an applied write is unstored, and the README says `require_on_disk` fails every turn on a node without
  `[persistence]`. The second confirmation found both new rules too broad, fixed with tests seen failing first: the
  offset rule refused a sliding window of 0, which legitimately removes every message (now strictly *past* the
  messages here; `test_a_window_of_zero_resumes_where_it_was_written`, which also records that Strands then restarts
  at index 0, as its `FileSessionManager` does); and reading a missing count as zero let an agent row that arrived
  alone read as empty (now `create_agent` writes the count first, and `read_agent` reads a lone `count == 0` as no
  agent; `test_an_agent_row_that_arrived_alone_is_incomplete_not_empty`,
  `test_a_failed_agent_row_write_at_creation_leaves_the_agent_creatable`). Stated: an agent row exactly level with
  an older count reads as an empty tail.
- *The stated limits, closed for writes (on the user's direction, 2026-10-17)* — the review rounds left three edges
  stated: a node behind as a whole, a record none of which has arrived, and one agent id on two writers. Each ends in
  a write over something the writing node has not seen, which no read on that node can detect. **Claims**: every
  message index, and every version of an agent's or a swarm's or graph's record, is claimed once, fleet-wide, by
  `consistent_set` before it is written; a claim another writer holds is refused (`StaleWriter`, which fences the
  writer; `IncompleteSession` when a record was created elsewhere), never overwritten. A record's update claims the
  version after the one the writer's object was read at, so a writer resumed from an older version is refused at its
  first write. A claim names its write: the row goes under `pending/{token}` first and the claim's value is the
  writer and the token, so a reader that finds a claimed write whose row has not arrived serves it from the pending
  copy and writes nothing — a writer that claims and dies blocks no one, and no writer id is a licence to rewrite (the
  first claims round let a restarted writer "take back" an index judged unwritten by its own node's view: review
  finding 1). A session's claim fixes its generation, which scopes the rest; a deleted session's id is refused by
  name. A sliding window of 0, which makes Strands number from 0 again after the store answers an empty tail, moves to
  the next free index instead of writing over message 0 (independent of claims; Strands' own `FileSessionManager`
  writes over it). Tests: `tests/test_claims.py` — two fakes sharing one set of decisions, each with its own view,
  the losing node learning the decision as the real gateway's does — a node behind as a whole, one holding a later
  claim but not its row, the same writer restarted behind its own writes, an agent and a swarm not arrived, two
  writers of one agent, two creators of one session, a deleted id, a message and an agent claimed and never written
  (read from the claim by the same writer and by another), a swarm resumed behind its newer state. With claims forced
  off, ten tests fail; against the first claims round (57e405d5), seven fail. Live, on three voting nodes: two writers
  of one agent on two nodes at once never write over each other, and a window of 0 resumes on another node without
  writing over its history (20 of 20 runs of the live file). Cost, stated: a consensus round and a pending row per
  message and per update, a quorum for every write, voters that persist; `claims=False` is last-writer-wins with the
  old limits.
- *The claims round's review (57e405d5)* — a fresh reviewer: (1, high) the orphan-reclaim rule trusted the writing
  node's view, so a writer restarted behind its own writes wrote over them — removed, replaced by claims that name
  their write; (2, high) a swarm's or graph's updates were neither claimed nor fenced — versioned; (3, medium) a
  claimed-and-never-written message index or agent blocked every other writer for good, and host names change on a
  container restart — read from the claim's pending copy now; (4) voters without `[persistence]` can decide a claim
  twice across a restart — stated, and a consensus refusal that is configuration (an electorate without an
  `exclusive_default`, a missing scope) is reported as such, not as "retry"; (5) the two-writer live test could fail
  on a claim that timed out under contention — it now counts that as the writer stopping; (6) the count of tests
  failing with claims off was wrong (it said eight; it was seven) and stale text named the reason-node pair; (7) the
  fake now teaches a losing node the decision, as the gateway does, and a `writer` with a newline is refused. Each
  defect's test was seen failing first.
- *Its confirmation (0887326f)* — the reviewer confirmed findings 1–3 fixed (its reproductions now wait, resume or
  refuse) and found one more (N1, high): a reader that took a claimed write from its pending copy also wrote it as
  the row, a last-writer-wins write with a newer clock from a lagging view, which could bury a newer version (the
  record then read incomplete for good) or write an unredacted message back over its redaction. A reader now serves a
  claimed write from its pending copy and writes nothing (`test_a_reader_serving_a_claimed_version_writes_nothing_over_a_newer_one`,
  `test_a_reader_serving_a_claimed_message_writes_nothing_over_its_redaction`, both seen failing first). Stated: a
  node that holds a message's pending copy and neither its row nor the copy's tombstone serves the message as it was
  first written, without a later redaction, until the row arrives — a read, nothing written. The reviewer confirmed
  N1 fixed, no reader path writing (only `_generation`'s first claim), and nothing regressed; its note, recorded at
  `_pending_key`: an orphaned write lives only in its pending copy, so a future cleanup of `pending/` must keep a copy
  whose claim has no row.
- *Found on the way — a substrate defect* — the `mycelium` binary never started a consensus listener, so on a mesh of
  two or more binaries every `/gateway/overlay/{consistent/set,lock/acquire,elect}` timed out (`consensus timed out
  after 3 ballot(s)`, measured on three local binaries; milliseconds with the listener). `src/main.rs` now starts one
  after `start()` under `consensus`. The store's live suite runs in its own CI step on three such binaries.
- **Not built, stated:** a session's rows are replicated by gossip only (no `set_with_min_acks` option); a message
  listing reads one row per message; a row over about 1.5 MiB is refused rather than moved to the blob tier; no async
  variant (Strands' repository interface is synchronous); not published to PyPI; claims are permanent (a consensus
  decision is not released through the gateway), so a deleted session's id is not reused; a node behind still
  *reads* an older conversation without error — claims stop it writing, not reading.

**P — A Strands fleet, demonstrated (#635, released in 2.35.0).** The surfaces it stands on, enumerated: `/a2a` and its card
(row N, `src/agent/a2a.rs`), the action evaluator and the gateway's mandate establishment
(`src/agent/gateway_authority.rs`: a `PresentedMandate` in `metadata._meta.mandate`, the grant's holder = the caller's
principal, possession bound to the call), the evidence journal (`src/agent/evidence_journal.rs`, node-local, read by
`read_evidence_journal`), the session store (row O) and its claims, and the voter (`start_consensus_listener`). Found
on the way, and the shape of the demonstration follows from it: **a mandate is an appointment** — at each gateway's
verifier a scope has one holder at an epoch (`GrantVerifier`: two grants at one scope and epoch are
`ConflictingAppointments`; its memory is per node, so one holder fleet-wide is the authority's to keep by issuing one
grant), and a node's execution authority guards one scope. So dispatching is the mandated role (scope `dispatch`, appointed to the
courier); asking the bakery and the kitchen is allowed by policy to the fleet's three principals.
- *a runnable example, in CI like the co-op demos* — `examples/strands_fleet/run_demo.py` over
  `examples/strands_fleet_node.rs` (an operator and three nodes), CI job `strands-fleet`, ending `STRANDS FLEET OK`;
  the examples matrix row is checked (`check-example-matrix.py`: the driver starts the built example as a process).
- *in which Strands agents on three Mycelium nodes plan one shared task (a constructive domain — food redistribution
  or a microgrid)* — food redistribution: each agent attached to a node of its own (collector → kitchen, planner → hub,
  courier → hub then depot); a Strands `Swarm` (collector → planner, a scripted model's handoff) asks the bakery's
  skill on the hub and the kitchen's on the kitchen node, and plans two runs; the courier dispatches them on the
  depot's skill. The models are scripted, stated in the README.
- *keep their session and swarm memory in the fleet through O* — the swarm's session and the courier's, through
  `MyceliumSessionManager` with claims; act 4 reads the swarm's state (completed, collector then planner) on the depot
  after the hub is gone.
- *and call fleet skills through `/a2a` (N)* — every call is A2A 1.0 `SendMessage` with `metadata.skillId`
  (`fleet.FleetCaller`); the `a2a-sdk` job drives the SDK itself.
- *a call outside an agent's mandate is refused and the refusal is in the evidence journal* — the planner's
  `depot/dispatch`: `-32031 authority not established`, and the hub's journal holds one record for it, `indeterminate`,
  `execution: none`; the planner presenting the courier's grant with its own key is refused too; the courier's
  permitted call's record names `mandate scope=dispatch holder=token:fleet/courier term=t1 epoch=1`.
- *one node is stopped and the work resumes on another from the stored session* — the hub is terminated; the courier is
  re-created through the depot from its session, with its four messages (van 1 in them), and dispatches van 2; the
  depot's journal holds its own decision. The claims keep a quorum on two of three voters.
- *the README states what Strands provides and what Mycelium adds, and which properties the run shows versus which it
  does not* — `examples/strands_fleet/README.md`, both tables.
- *Seen failing:* two broken variants of the driver — the planner appointed to dispatch (act 2's refusal check fails:
  nothing refused) and the courier resumed into a fresh session (act 4 fails: 0 messages).
- *The independent review (#635)* — no blocker; the Python grant digest and possession proof match `grant.rs` and
  `gateway_authority.rs` byte for byte, and the demo passes with the hub killed by SIGKILL. Fixed: (M1) the operator
  signed a grant for any holder on request, so the appointment was the driver's choice and each re-fetch made a
  conflicting appointment — it now appoints from configuration (`APPOINT`), signs one grant at start and answers
  anyone else 403 (checked in the run); (L1) the cross-node check now asserts the kitchen's own answer and the
  kitchen node's journal resolving the bakery's skill to the hub; (L2) the borrowed-grant refusal is asserted on its
  cause, the holder binding, and the README says so; (L3) each agent attaches to a node of its own (collector →
  kitchen, planner → hub, courier → hub, then depot); (L4, L5, L6) the docstring, the depot check's filter, closed
  managers, a removed work directory, a CI timeout. Stated: (M2) one holder per scope and epoch is checked per gateway
  verifier, not by the fleet — the wiki, plan and example doc now say so; and the run never shows an agent holding a
  mandate and calling outside it. The confirmation found everything fixed or stated, and one low race of the original's:
  a node printed `ready` before it held a revocation checkpoint issued since its start (closure plan C8), so a
  mandated call sent at once was refused "revocation standing unknown"; readiness now includes the first accepted
  checkpoint (the reviewer's no-delay variant, seen refused, now permitted at the hub and the depot, 3 of 3).
- **Not built, stated:** a model's judgement (scripted); a node failing mid-call (stopped between turns); revocation
  (shown by `authority_drain` and the confined-fleet suite); Strands' own A2A classes; scale; fleet-wide enforcement of
  one holder per scope.
**K — Policy over history (#638, released in 2.35.0).** The doors enumerated first
(`git grep -n "ae_preflight\|preflight(\|evaluator_facts\|\.evaluate(" -- src`): every gateway decision goes through
`http::ae_preflight` (`src/agent/http/authz.rs`) — `/mcp` (through `gateway_preflight`), `/a2a`'s unary and streamed
sends (`a2a.rs`), and provider enforcement (`provider_enforcement.rs`) — so one change reaches all of them; the public
`preflight` (for an adopter's own enforcement point) and the contract suite's `run_cases`/`outcome_of` call the seam
directly. The evidence journal is written only by `ae_record`.
- *the action evaluator can decide on what an actor has already done, not only on the request: a bounded, read-only
  history view (the actor's recent decisions and executions from the evidence journal) reaches
  `ActionEvaluator::evaluate` beside the envelope* — `ActionEvaluator::history_request` (what it needs) and
  `evaluate_with_history(envelope, &History)` (what the seam calls; the default calls `evaluate`, so no evaluator
  changes); `History::View(HistoryView)` — the actor's records in the window, oldest first, each with its decision and
  last-recorded execution — or `History::Unavailable`. Built by `HistoryIndex` (`evidence_journal.rs`): read from the
  journal in the background once an evaluator that asks for history is attached (`HistoryIndex::start_loading`;
  unavailable until then), fed by `ae_record` after each append (an execution record updates its attempt),
  bounded at 24 hours and 1 024 records per actor, a view past a dropped record `complete: false`. Tests
  `a_history_is_loaded_from_the_journal`, `a_journal_not_yet_written_is_an_empty_history`,
  `the_journal_record_of_an_admitted_permit_is_not_counted_twice`, `completeness_is_judged_per_window`,
  `a_window_longer_than_the_horizon_is_never_complete`.
- *a rule such as at most three posts in ten minutes is expressible and tested in the reference evaluator and the AE
  contract suite (`mycelium::ae_contract`)* — `Rule::at_most(3, 600_000)`
  (`at_most_three_in_ten_minutes_denies_the_fourth_naming_the_scope`, `only_permits_inside_the_window_and_matching_the_rule_count`);
  the contract suite's clause `PolicyClause::AllowAtMost` and cases `history_below_limit`, `history_at_limit`,
  `history_outside_window`, `history_unavailable`, `history_incomplete_below_limit`, passed by the reference evaluator,
  the derived-revision wrapper (which had to forward the new methods — the upgrade note says so) and the suite's
  independent `TableEvaluator`, which implements the limit its own way. End to end through `/mcp`:
  `at_most_three_posts_in_ten_minutes_counted_at_this_gateway` — the fourth post denied (`-32030`) and never run.
- *the scope of a count is stated by name — per node … unless the design question in §5 is decided otherwise* —
  decided per enforcement point, scope named (§5): `HistoryScope::EnforcementPoint` — the gateway's doors count together
  (`gateway`), provider enforcement apart (`provider`) — named in every history decision's `checked`
  (`history scope=enforcement_point … counted=n limit=m`), its denial's reason, and the evidence record's `history.scope`.
- *a history that cannot be read is `Indeterminate`, never an empty history* — an unreadable journal makes every view
  `Unavailable` (`an_unreadable_journal_makes_every_history_unavailable`), no journal makes it `Unavailable` at the gateway,
  a decision through plain `preflight` gets `Unavailable`; a limited rule decides `Indeterminate` on each
  (`an_unavailable_history_is_not_established_never_empty`), and below the limit on an incomplete view too
  (`an_incomplete_history_establishes_a_denial_but_not_a_permit`).
- *replay records the history view as a decision input* — the gateway's decisions are not in the decision trace
  (`ae.preflight` is *catalogue only*), so the input is recorded where the decision is: the evidence record's `history`
  (`HistoryInput`: scope, window, the attempts the view held by attempt id, completeness, or why none was available),
  from which a replay finds the attempts in the journal and decides again
  (`the_history_a_decision_read_is_on_its_evidence_record`, and the end-to-end test asserting the refusal's three
  attempts). The rule catalogue's `ae.preflight` (revision 2) lists the history as an input with its scope.
- *Found on the way* — a check-then-count race: two concurrent calls by one actor could each read *two posts so far*
  and both be permitted. One actor's history-limited decisions are made one after another (a striped async lock, row 61),
  a permit is counted as it is decided and taken back if its evidence is not recorded; ten concurrent calls under a
  limit of three admit three. And a view capped near the limit was filled by the actor's other records, so the
  reference evaluator asks for the whole window.
- *Seen failing:* with the gate and the admit removed, the burst admitted more than three; with an unreadable journal
  read as empty, and with the journal not loaded at attach, the unreadable and reload tests failed.
- *The independent review (#638)* — fixed, each with a test seen failing first where it is a defect: (1) the index was
  per node across every enforcement point, so provider enforcement on the gateway's node counted each call twice and
  `at_most(3)` ran one — now keyed by point (`gateway`, `provider`), the label true; keying by point is shown by
  `each_enforcement_point_counts_its_own_decisions`, and the end-to-end test runs without provider enforcement
  (corrected at the 2.35.0 cut: an earlier line here said it ran with it on); (2) the clock was read before the per-actor gate and views dropped
  records stamped after it, so a call that waited could count from before permits admitted meanwhile — the clock is read
  under the gate and later-stamped records count; (3) completeness was judged for the widest window, so a week-long
  rule left a ten-minute one never established — a view now says the newest record it omits and each rule judges its own
  window; (4) attaching a journal read all of it synchronously, and actors were unbounded — the history is read in the
  background, page by page, only once an evaluator asks for history (until then not established), and capped at 65 536
  actors per point with evictions tracked; (5) a journal repaired at open, or a lenient append that failed, loaded as a
  complete shorter history — the journal reports a truncation (`truncated_at_open`) and both mark older history as not
  held; (7) `at_most(n, 0)` permitted without limit — not established now, and `at_most(0, w)` documented as never.
  Stated: (6) a permit whose client went away, or that a downstream check refused, stays counted; (8) the private Cedar
  adapter passes the five new cases on its v2.35.0 re-pin (private #32, `5e807a2`; all sixteen, none declined — §47), and the evidence schema is unchanged; (9) the history input
  is recorded, and no replay consumes it yet.
- *Its confirmation* — F1 and F2 confirmed fixed, F3–F7 fixed or stated; four more, fixed: (N1) the actor cap counted the
  whole map and an eviction marked every actor's views incomplete at every point, after an O(actors) scan under the
  lock per new actor — now per point, evicted a sixteenth at a time, and only an actor appearing after an eviction is
  bounded by it (`an_actor_evicted_for_room_leaves_older_views_incomplete` now also asserts one that stayed and another
  point are untouched); (N2) an admitted permit's journal record moved its time back to the envelope's — it keeps the time
  it was counted at (`an_admitted_permit_keeps_the_time_it_was_counted_at`); (N3) `admit` skipped the cap — it goes
  through the same path; (N4) an execution observed during the read was lost at the merge
  (`an_execution_seen_during_the_read_survives_the_merge`). Stated: a window longer than 24 hours never permits; a
  crash's torn tail makes limited rules not established for one window.
- **Not built, stated:** a fleet-wide count (§5); the decision trace does not carry `ae.preflight`, so the history input
  lives on the evidence record and nothing replays it yet; a history across more than 24 hours, 1 024 records per actor or
  65 536 actors per point reads as incomplete.

**L — Credentials attached at egress (#637, released in 2.35.0).** The doors enumerated first. Every outbound HTTP client
(`git grep -n "egress_client::\|reqwest::Client::builder\|reqwest::Client::new\|Client::builder()" -- '*.rs'`, test
modules and examples set aside): `OpenAiBackend` (`src/agent/llm.rs`), the MCP bridge (`mcp_handle.rs`), capability
probes (`capability_config.rs`), OIDC (`oidc.rs`), the federation client (`federation/client.rs`), the bulk peer fetch
(`bulk.rs`), SkillRunner (`src/bin/skillrunner/`), `HttpLibrarySource` (`mycelium-wasm-host/src/http_source.rs`), the
object-store fetcher (`object_store_source.rs`), the Ollama probe (`mycelium-reason/src/ollama.rs`) and the wiki's git
push (`mycelium-wiki/src/sink.rs`, a `git` process). Every place a secret is read into a node
(`git grep -n -i "api_key\|bearer_auth\|basic_auth\|AUTHORIZATION\|x-api-key\|client_secret\|\.header(" -- src mycelium-*/src`
and `git grep -n "env::var" -- src mycelium-*/src`): `[[serve]]`'s `api_key` / `api_key_env` (`capability_config.rs`,
`stem::resolve_serve_key`), `OpenAiBackend::api_key`, SkillRunner's `api_key`, `HttpLibrarySource::with_header`, the
federation call header (a per-call signature, `federation/client.rs`), the object store's environment
(`object_store::parse_url_opts`), `mycelium-artifact`'s `--key`/`--key-env` (local signing), the gateway's inbound
tokens, and an `[[activation]]` command's inherited environment.
- *a secret need not enter … an activation command's environment* — **delivered by the activation egress proxy
  (#644, released in 2.36.0)**; at 2.35.0 it was *not built* (the command had no path to the gate and inherited the stem's whole
  environment). An `[activation.confine]` profile may name `[activation.confine.egress]` (`EgressDecl`,
  `src/capability_config.rs`): `hosts` and `credentials` (bindings the command may name); passed-through variables are `[activation.confine] env`. The stem starts one
  forward proxy per such activation on `127.0.0.1` (`mycelium-wasm-host/src/activation_egress.rs`,
  `stem::start_egress_proxies`), confines the command and probe to its port (`activation_sandbox::prepare_with`) and
  starts them in a **cleared environment** (`EgressProxy::command_env`, `activation::run_with_env`): a base set, the
  `env` names, and the proxy URL with a per-proxy token. A header placeholder goes out through
  `EgressCredentials::send_once` (the gate's first hop; no redirect followed). Evidence:
  `a_placeholder_is_replaced_only_at_the_bound_host_and_the_value_is_never_in_the_commands_environment` (live): the bound
  host receives `Bearer <value>` and never the placeholder or the proxy token; another listed host is refused (the
  binding does not authorise it), as is a binding the activation was not given, and that host sees nothing; the
  command's whole environment holds neither the value nor its `value_env` variable, which the stem's holds. Seen
  failing first twice: with the proxy forwarding headers as written, the upstream received the placeholder; with the
  environment inherited, the variable and value were in it. `a_placeholder_the_activation_may_not_name_is_refused_and_never_sent`;
  `send_once_attaches_at_the_bound_host_and_follows_no_redirect` (seen failing first with `send_once` delegating to
  `send`: the redirect was followed). At the stem's start: an `env` entry passing a binding's `value_env`, a
  credential the node has no binding for, a host its allow-list denies — each refuses by name
  (`a_misconfigured_activation_egress_refuses_the_start_and_a_reload_applies_hosts`). A per-proxy token keeps other
  local processes from having a credential attached (`the_proxy_requires_its_token_and_limits_by_host`, seen failing
  first with the check removed: the token-less request was forwarded). **HTTPS, decided:** both (a) and (b) — a
  credential travels only on plain HTTP to the proxy, which originates TLS to an `https://` entry; `CONNECT` tunnels
  for URLs the command dials as `https://`, allow-list only, no rewrite; no TLS interception (a minted CA is a key
  that impersonates every host). The crown-jewel table's activation row now says *yes, with
  `[activation.confine.egress] credentials`*. **Not built:** a credential inside a `CONNECT` tunnel; a placeholder in
  a URL or body; a value an upstream returns transformed rather than as its bytes; a proxy for an unconfined
  activation. (A value the command could read from a file or another variable, and an upstream's echo of it, were
  closed by the review — the block below row M's proxy bullets.)
- *a secret need not enter a component's … environment: an outbound request names a
  credential binding* — `CredentialBinding` (`mycelium-core/src/config.rs`): a host, an optional path prefix, a form
  and a value source (`value_env` / `value_file`), **never the value**; a caller names it by an opaque placeholder,
  `credential_placeholder(name)` = `mycelium-credential:<name>`. The value is read once at `start()`
  (`EgressCredentials::load`, `lifecycle.rs`) into the agent's gate (`GossipAgent::egress_credentials()`). TOML
  `[[egress_credentials]]` and env `GOSSIP_EGRESS_CREDENTIALS` load the same bindings
  (`credential_bindings_load_from_toml_and_env_and_are_validated`; `egress_credentials_come_from_the_environment`, seen
  failing first without the override); `validate()` refuses each malformed shape by name, including a bound host the
  allow-list denies. With `value_file` the secret is in no environment; with `value_env` it stays in the process's
  (stated below).
- *and the egress gate (`EgressPolicy`, …, which today checks the host and every redirect hop) attaches it on the way
  out — bearer, header and basic forms at least* — `EgressCredentials::send` (`src/agent/egress_credentials.rs`)
  replaces each header carrying a placeholder with the form's header (`Authorization: Bearer`, the named header,
  `Authorization: Basic`), still under `EgressPolicy::permits_url` and `redirect_verdict` on every hop.
  `a_binding_attaches_its_value_at_its_host_in_place_of_the_placeholder`,
  `the_header_and_basic_forms_attach_their_own_header`, `the_allow_list_still_gates_the_first_url_and_every_hop`.
- *only to the host the binding names* — `CredentialBinding::authorises_url`: the host exactly (never a suffix), the
  normalised path under the prefix, https or loopback unless `allow_plaintext`; anywhere else the request is
  **refused before it is sent** (`a_request_the_binding_does_not_authorise_is_refused_and_never_sent` — another host,
  `/v10`, `/v1/../admin`; the listener sees nothing; `a_binding_authorises_its_host_exactly_under_its_prefix_over_https`
  — look-alikes, `\@`, plaintext), and a placeholder naming no binding is refused
  (`an_unknown_placeholder_is_refused_and_never_sent`).
- *a redirect off that host drops it* — the gate follows redirects itself and resolves each hop afresh: a hop the
  binding does not authorise gets neither the value nor the placeholder, counted
  (`a_redirect_off_the_bound_host_drops_the_credential`; its plant, a redirect within the binding, re-attaches).
- *the binding's use is counted* — `EgressCredentials::uses()` (attached, refused, dropped on redirect, per binding),
  and under `metrics` `mycelium_egress_credential_total{binding, event}`, the label the binding's name; asserted in the
  tests above and end to end (`a_served_skill_sends_its_binding_value_which_the_stem_never_held`). *The metric's emission
  is not asserted by a test.*
- *and its value never logged, traced or written to the evidence journal* — held only as a sensitive `HeaderValue`
  inside the gate; hand-written `Debug` for the gate and its bindings; no error variant carries it; the one log line
  (a drop) names the binding. `the_value_is_in_no_debug_display_or_error` checks the gate's, a binding's, the counts',
  each refusal's and a load refusal's `Debug` and `Display`, and a resolved request's `Debug` (the header sensitive).
  The gate writes nothing to the evidence journal (it has no handle to one). Found on the way and fixed: a `{:?}` of a
  unit printed a `[[serve]]`'s literal `api_key` (`a_serve_names_one_key_form_and_its_debug_prints_no_literal_key`,
  seen failing first with the derived `Debug`), and `OpenAiBackend` gained a redacting `Debug`.
- *the places a secret is read into the node today (`[[serve]].api_key_env`, federation credentials, an activation
  command's environment) are listed and each either moved behind a binding or stated as unchanged* — the table in
  `docs/operations/crown-jewel.md` § Credentials attached at egress. **Moved:** `[[serve]]` gains
  `credential = "<binding>"` (`stem::resolve_serve_key` yields the placeholder; `Stem::start` refuses a binding the
  node lacks — `a_serve_naming_a_binding_the_node_lacks_refuses_the_start`, seen failing first without the check;
  `serve::spawn` hands the backend the gate — the end-to-end test above, seen failing first without it), and
  `OpenAiBackend::with_credentials` (a placeholder `api_key` without a gate is refused, never sent —
  `an_llm_backend_holding_a_placeholder_sends_the_value_only_through_the_gate`). **Unchanged, with the reason:**
  `api_key` / `api_key_env` (kept; `credential` is the new form); SkillRunner (its own binary and config); a
  `HttpLibrarySource` header (a companion without the gateway's client; it follows no redirect while it holds one);
  the federation credential (a signature over each call, not a static secret; its client follows no redirect); the
  object store (request signing inside `object_store`'s client); the git mirror (git's credential helpers); OIDC (sends
  none); `mycelium-artifact` keys (signing locally, never sent); inbound gateway tokens (not egress); an
  `[[activation]]` command's environment (unchanged here — confining it is row M).
- *From NVIDIA OpenShell: the component holds an opaque placeholder and never the value — the gate resolves the
  placeholder only at an endpoint the binding authorises — so a leaked environment or log carries nothing usable* —
  the placeholder is the binding's name; the end-to-end test asserts the unit's `Debug` holds no value and the
  endpoint never sees the placeholder.
- Guarantee `egress.credentials` (`guarantee.rs`; `docs/reference/guarantee-catalogue.md` regenerated): `enforced` with a
  binding, `not_configured` without (asserted in `start_loads_the_gate_and_refuses_an_unreadable_binding`). A build
  without `gateway` refuses every binding at `start()` and reads `not_in_build`
  (`a_credential_binding_refuses_the_start_and_reads_not_in_build`, `mycelium-gateway-free-tests`; seen failing first
  without the refusal). Fail-first: seven of the gate's eleven tests failed with its
  attachment stubbed out (the placeholder went out as written, to every host, through every redirect); the core tests
  and the field were written before the types existed and failed to compile.
- *The independent review (#637)* — eleven findings, no blocker; each defect's test seen failing first on the PR's
  code. (1) The activation-command half was marked delivered — now *not built*, above. (2) A start-time refusal could
  echo a value pasted into the wrong field: `parse_egress_credentials_env` printed the whole entry,
  `EgressCredentials::load` the `value_env` name and the `value_file` path, and `resolve_serve_key` (Z2's message) the
  `api_key_env` name — each now names the entry by index and binding name (or the `[[serve]]` section) and which field
  failed, never its contents (`a_refusal_never_echoes_a_field_that_could_hold_the_value`,
  `a_secret_in_a_source_field_is_not_echoed_by_a_refusal`, `a_served_skill_reads_its_key_from_the_environment`;
  `deprecations.md` §48 records Z2's message change). (3) Matching ignored the port, so `localhost:A` → `localhost:B`
  re-attached: `CredentialBinding.port` (matched when set, the scheme's default counted) and **a loopback binding must
  name its port** — chosen over pinning to the first use's port, which would make what a binding authorises depend on
  request order, invisible to the operator and to a replay; on loopback each port is a different process
  (`a_redirect_to_another_port_on_the_bound_host_drops_the_credential`, `a_binding_matches_its_port_and_a_loopback_binding_must_name_one`,
  and another-port refusal in `a_request_the_binding_does_not_authorise_is_refused_and_never_sent`). (4) Two bindings
  setting one header were both counted, one sent — refused, `CredentialError::ConflictingBindings`, nothing counted
  (`two_bindings_that_would_set_one_header_are_refused`). (5) Any 3xx with a `Location` was followed, and a 300 replayed
  the body — only 301, 302, 303, 307 and 308 are (`a_300_is_not_followed`). (6) §3.6 fixed. (7) `deprecations.md` §48.
  (8) `load()` validated a whole default `GossipConfig` — it calls `validate_credential_bindings`, which
  `GossipConfig::validate` calls too. (9) A `[[serve]]` endpoint its binding does not authorise now refuses the stem's
  start by name (`a_serve_whose_endpoint_its_binding_does_not_authorise_refuses_the_start`). (10) Documented, not
  changed: a placeholder request goes out under the node's egress policy as the gate captured it at `start()`, not
  the backend's own `with_egress` policy (`OpenAiBackend::with_credentials`' doc, crown-jewel). (11) The proxy, stated
  below.
- *The review's confirmation* — findings 1–11 confirmed; two follow-ups, fixed with tests seen failing first: the
  loopback-port rule read the host's spelling, so `localhost.`, `[::ffff:127.0.0.1]`, `0.0.0.0` and `[::]` validated
  without a port — now any `localhost` spelling and **any IP literal** needs one (`every_spelling_of_this_host_needs_a_port`);
  and a secret pasted into `name` was echoed by an env refusal, and `value_env` / `value_file` by a binding's `Debug` —
  an env refusal names its entry by index alone, and the `Debug` redacts both sources
  (`neither_an_env_refusal_nor_a_bindings_debug_prints_a_pasted_secret`). The residual is stated in crown-jewel.
- **Not built, stated:** for the activation-command half, what its bullet above lists; a `ServeDecl`'s `Debug` prints `api_key_env` as written
  (`src/capability_config.rs`), so a key pasted into that field is echoed by a `{:?}` of the unit (found at the 2.35.0 cut);
  with `value_env` the value stays in the node's process environment (`value_file` avoids it); a binding whose `name` or `header` is itself a secret is
  printed and used as a metric label or a header name; a placeholder in a query string or a request body is not
  resolved (sent as written); the value is not zeroised when the gate is dropped; a `value_env` variable stays in the
  process environment, which a child process inherits (`value_file` avoids it); no SkillRunner, `HttpLibrarySource` or
  MCP-bridge binding; the gate compares names, not resolved addresses (the allow-list's limit); the gate sends on its
  own client, so a client-level timeout on the caller's builder does not carry (a per-request one does); the gate's
  client honours `HTTP_PROXY` / `HTTPS_PROXY`, so a configured proxy sees a plaintext or loopback request's header (an
  https request's header is inside the tunnel).

**M — Activation commands confined (#636, released in 2.35.0; partly delivered — three promises not built, below; hosts and the live allow-list since delivered by #644, and the re-probe follow-up by #641, both released in 2.36.0).** The doors enumerated first
(`git grep -n -i 'activation' -- src mycelium-wasm-host/src mycelium-core/src docs/reference scripts .github`, the
core hits in `connection.rs`/`swim.rs` being SWIM's fan-out "activation", unrelated): the unit-file parse and
`validate()` (`src/capability_config.rs`, `ActivationDecl`); the stem's activation runner, `activation::hook` (command,
render, initial probe) and `activation::spawn_reprobe` (every re-probe) — the only two places an activation's argv is
run (`git grep -n 'run(&expand' mycelium-wasm-host/src`); the hook's registration in `Stem::start` and
`BlobRuntime::with_entry_activation` (`runtime.rs`, which calls the hook on `spawn_blocking`); `mycelium wire-check`,
which does not read `[[activation]]` (`src/wire_check.rs` — unchanged, the unit-file table says so);
`POST /gateway/units/declare`, which refuses the section 422 (`src/agent/http/caps.rs:208` — unchanged, so a profile
cannot arrive there); the guarantee report (`src/agent/guarantee.rs`; a companion registers through
`GossipAgent::register_guarantee` before `start()` — `mycelium-stem` is the one place a stem's agent is built before
start); the rule catalogue's `prov.activation` and `prov.probe` (`mycelium-wasm-host/src/rules.rs`); and the docs
(`docs/reference/unit-file.md`, `operations/capability-lifecycle.md`, `operations/shared-responsibility-matrix.md`
CC8, `docs/capabilities.md`, the crate README). The example units with `[[activation]]` (`examples/units/model_deploy`,
`reheal_deploy`, `llm_agent`) name no profile and run as before.
- *an `[[activation]]` command … can be run under an OS confinement profile the unit file names* —
  `[activation.confine]` (`ConfineDecl`: `backend`, `read`, `write`, `connect`; `deny_unknown_fields`), parsed and
  checked at load (`ConfineDecl::check` in `validate()`): `an_activation_confinement_profile_parses_and_a_bad_one_is_refused_by_name`
  (seen failing to compile — the table was an unknown key the loader dropped). The stem resolves it per activation
  (`activation_sandbox::prepare`) and runs the command **and the probe** under it (`run_confined`), the re-probe
  reusing the resolved profile (`Watched::profile`).
- *(macOS Seatbelt first, Linux namespaces/Landlock or seccomp where available)* — Seatbelt: `/usr/bin/sandbox-exec`
  with a generated `deny default` profile, every path a `-D` parameter, never profile text
  (`seatbelt_profile`, `seatbelt_argv`; `a_seatbelt_profile_names_paths_by_parameter_and_ports_by_number`). Linux:
  Landlock (filesystem rights at ABI 3, TCP connect/bind at ABI 4, a **hard requirement** — an older kernel refuses
  rather than sandboxes less) and a seccomp filter (no socket without `connect`; with it none but an `AF_INET`/`AF_INET6`
  stream over TCP; no `io_uring_setup`), applied to a dedicated thread that spawns the command, so the stem's other
  threads stay unrestricted and nothing runs between `fork` and `exec`. **Namespaces: not used** — `unshare` with
  `CLONE_NEWUSER` is refused in a multi-threaded process and Ubuntu 24.04 restricts unprivileged user namespaces;
  seccomp covers the network instead. New dependencies, Linux-only: `landlock` 0.4.7 (the Landlock maintainers' crate)
  and `seccompiler` 0.5 (rust-vmm); `cargo audit` clean (below).
- *filesystem access limited to the placed artifact's directory and declared paths* — the placement directory
  readable, `read` readable, `write` readable and writable, beyond a fixed system set
  (`SEATBELT_SYSTEM_READ`, `LANDLOCK_SYSTEM_READ`, `SYSTEM_DEVICES`, all in `unit-file.md`);
  `a_confined_activation_reads_and_writes_only_what_its_profile_names` — the placed blob and the declared paths
  usable; a secret outside unreadable; the placement directory, a read path and an undeclared path unwritable; a
  probe reading outside fails the activation. Seen failing first (unconfined, the secret was read and every write
  landed); run on macOS (Seatbelt) and in a Linux 6.8 container (Landlock ABI 4) with `MYCELIUM_CONFINE_LIVE_REQUIRED=1`.
- *network limited to declared hosts or none* — **declared TCP ports or none (2.35.0); hosts by the activation egress
  proxy (#644).** `connect` takes `localhost:<port>` or `*:<port>`; empty is no network. A hostname or an address
  in `connect` is still refused at load (`parse_confine_connect`, its message now pointing at `egress`): Seatbelt
  limits to `localhost` or any address, Landlock to a port only. Hosts go in `[activation.confine.egress] hosts`
  (`https://host[:port]` / `http://host[:port]`, `parse_activation_egress_host`), held **by name** by the stem's
  proxy: `a_confined_command_reaches_an_allowed_host_through_its_proxy_and_is_refused_another` (live) — the listed
  host reached through the proxy, another port and the same address under another name refused (the upstream sees
  nothing), `CONNECT` to the listed host only, and a direct connection to the listed upstream refused by the
  confinement (plant: unconfined it connects); seen failing first with the proxy ignoring `hosts` (the other host was
  reached). Under Landlock the proxy's port is open on any address, so `stem.activation_egress` reads
  `not_configured` there (`the_egress_guarantee_says_which_applies`); under Seatbelt, `enforced`. `a_confined_activation_reaches_only_its_declared_tcp_ports` — two
  listening ports (a plant shows both answer unconfined): no `connect` reaches neither, `*:<a>` reaches `a` and not
  `b`, UDP is refused; `localhost:<a>` holds under Seatbelt and is refused by name under Landlock. Seen failing first
  (unconfined, every connection opened). On Linux a `*:<port>` profile resolves names only through `/etc/hosts` (DNS
  is UDP); on macOS the resolver's socket is allowed with a `*` entry.
- *a profile the platform cannot apply refuses the activation by name, never runs it unconfined* — `backend_for`
  (backend absent, the wrong OS, a kernel below the ABI, an unsupported architecture, `localhost:` under Landlock) and
  `prepare` (a declared path missing) return a `Refusal`; the hook records `confinement_unavailable` or
  `confinement_failed` (`prov.activation` revision 2) and returns an error naming the activation, the backend and
  "refused, not run unconfined", before the render or the command. `a_profile_the_platform_cannot_apply_refuses_the_activation_by_name`
  forces the backend this platform lacks, so it runs on macOS and Linux alike (seen failing first: the command ran);
  `a_missing_declared_path_refuses_by_name`; in a stem, `a_confined_activation_runs_in_a_stem_and_the_stem_says_which_applies`
  — confined under `auto` (`{dir}` expanding to the real placement root), and under the foreign backend nothing
  hosted and the command never run (planted: with the hook ignoring the profile, it hosts).
- *the unconfined default stays, stated* — `confine` absent is `Confinement::Unconfined` (`assess`), the existing
  activation tests unchanged; `unit-file.md`'s **Security** paragraph now says *by default it is unconfined*, beside
  the `[activation.confine]` section; the stem logs each activation's answer at start.
- *and the guarantee report says which applies* — `confinement_guarantee(&units)` → `stem.activation_confined`,
  registered by `mycelium-stem` before `start()`: `enforced` when every activation is confined here, `not_configured`
  naming *unconfined* or *refused* otherwise, `not_applicable` with none;
  `the_guarantee_report_says_confined_unconfined_or_refused` (planted: with the check answering `enforced`, it fails).
  Per activation: `Stem::activation_confinement`. An embedder that builds its own agent and calls `Stem::start` after
  `start()` cannot register it then (the lifecycle boundary refuses) — it registers `confinement_guarantee` before
  its own `start()`, as the binary does.
- *a profile's filesystem and syscall limits are fixed for the activation's life and its network allow-list may
  change live* — the first half delivered in 2.35.0: the profile is resolved once when the activation runs and every
  re-probe reuses it. **The second half by the activation egress proxy (#644):** the list is the proxy's, behind
  one lock (lock-order row 64), replaced by `Stem::set_activation_egress_hosts` or `mycelium-stem`'s `SIGHUP`
  (`Stem::reload_egress_hosts`, the unit file re-read and only `hosts` applied), checked before it changes —
  `an_allow_list_change_takes_effect_without_a_restart` (live: one hook, one proxy, one port; an added host reached, a
  bad list refused with the old one standing, a removed host refused again; seen failing first with `set_hosts` a
  no-op) and `a_misconfigured_activation_egress_refuses_the_start_and_a_reload_applies_hosts`; the binary's signal
  path by `mycelium-wasm-host/tests/stem_sighup.rs` (the real `mycelium-stem`, a confined activation behind its proxy:
  an unlisted host refused, the unit file rewritten and `kill -HUP` sent, the host served by the same process and
  proxy; a rewrite that does not load leaves every list standing; seen failing first with the SIGHUP branch a no-op;
  CI's `wasm-host` job and `wasm-host-macos`, added after v2.36.0's review found the path untested). #646's review
  closed four lows at the root: the handler is installed before anything slow and for every unit file, so SIGHUP
  never takes its default and terminates the stem (`a_stem_without_an_egress_table_survives_sighup`, seen failing
  first: `signal: 1 (SIGHUP)`); the per-activation refusal reached through the binary (a host the node's
  `egress.allow_hosts` denies; seen failing first with that branch silent); atomic replacement and a vanished table's
  fail-closed narrowing documented in `unit-file.md`. Why not KV or a gateway
  route: KV is fleet-writable (detection, not prevention — any member could widen a stem's list), and a route would be
  a door, with a scope and an audit, for a node-local concern the unit file already owns. `credentials` and `env` stay
  fixed for the stem's life.
- *OpenShell … is a candidate backend for a stem … rather than something to rebuild* — **not built**; `backend`
  is an enum with room for it.
- *Found on the way* — the hook recorded every timeout as `command_failed`: it matched `"timed out"`, and the runner
  says `did not finish within` (now one constant both read; `a_hung_activation_is_recorded_as_a_timeout`, seen
  failing first).
- *CI* — the `wasm-host` job sets `MYCELIUM_CONFINE_LIVE_REQUIRED`, so the confinement tests fail rather than skip on
  a runner that cannot confine (`native_backend_or_skip`); they are not feature- or `cfg`-gated, so the default-feature
  and `stem,gateway,llm` steps both run them. The `wasm-host-macos` job (added for review finding 8) runs them on Seatbelt.
- *The independent review (#636)* — ten findings; each fixed or answered, the defects with a test seen failing
  first (on macOS and in the Linux 6.8 container, `MYCELIUM_CONFINE_LIVE_REQUIRED=1`). (1, high) On Linux, TCP Fast
  Open (`sendto`/`sendmsg` with `MSG_FASTOPEN`) reached an undeclared port past Landlock's connect hook, and
  `listen()` auto-bound one: the filter now refuses a send carrying `MSG_FASTOPEN` (`sendto`, `sendmsg`, `sendmmsg`),
  the `TCP_FASTOPEN`/`TCP_FASTOPEN_CONNECT` options and `listen` —
  `a_confined_activation_cannot_reach_an_undeclared_port_by_fast_open_or_listen`, by the syscalls themselves from
  Python (seen failing first on Linux: the Fast Open send succeeded; on macOS Seatbelt already refused). (2) The
  always-readable set held `/etc` whole (Linux) and `/private/etc` and all of `/usr` (macOS): now exactly the
  executables and libraries, and from `/etc` what the loader, a resolver, a user lookup, the time zone,
  `alternatives` and TLS read — listed in `unit-file.md` and in the guarantee's promise;
  `a_confined_activation_cannot_read_the_hosts_unlisted_configuration` (a world-readable unlisted `/etc` file stands
  in for `/etc/mycelium/node.key`; seen failing first on both platforms) and
  `the_always_readable_sets_hold_no_whole_configuration_tree`. (3) A misspelt `[activation.confined]` loaded as no
  profile: `ActivationDecl` is `deny_unknown_fields` (`a_misspelt_confinement_table_is_refused_not_dropped`, seen
  failing first; every example unit still loads — `wire-check-examples.sh`, the stem tests). `NodeCapabilityConfig`
  itself is left tolerant: a misspelt top-level section runs nothing rather than something unconfined, and the
  SDK's declare route reads the same files. (4) x32: on x86_64 a second, raw cBPF filter refuses every syscall
  with the x32 bit (`EACCES`); `an_x32_syscall_is_refused_by_the_filter` (x86_64 only — not applicable on aarch64,
  where the container ran; seen failing first in CI on x86_64 with the filter planted off, commit 36a24eae: errno 38,
  `ENOSYS` — that runner's kernel has x32 disabled, so the bypass was not open there, and the filter now answers first). (5) A symlink planted by one confined run
  widened the next: each profile is now resolved once per declaration and placed file and kept for the stem's life
  (`ResolvedProfiles`, lock-order row 63), its Linux paths held open `O_PATH` and the Landlock rules made from those
  descriptors; and a declared path that is a symlink, or passes through one below the placement root or a write
  path, is refused — `a_symlink_planted_by_one_run_does_not_widen_the_next` (seen failing first: the next run read
  the secret). (6) `{dir}` is the placement root, shared by every blob — **stated, not changed**: placement is flat
  by content address, so there is no per-artifact directory to give; `unit-file.md` says what `{dir}` is and warns
  against `write = ["{dir}"]`. (7) This block and the row say *partly delivered*. (8) A macOS CI job,
  `wasm-host-macos`, runs the confinement tests on Seatbelt with the guard. (9) The stem test's foreign-backend half
  now waits for the `confinement_unavailable` record in the trace. (10) Admitted in the sim-seam baseline and the inventory, the `Path` methods the gate cannot see stated below.
- *The review's confirmation (#636)* — findings 1–5 and 8–10 confirmed fixed, 6 and 7 accepted; three follow-ups,
  each with a test seen failing first. (1) A pinned descriptor outlived its path: a declared directory removed and
  recreated (a cleaned scratch directory, a re-heal's new inode) left every later run denied until a restart,
  recorded as `command_failed`. Each kept profile now records its paths' device and inode and is re-resolved —
  every check repeated — when one differs (`Profile::is_current`, `ResolvedProfiles::get_or_resolve`); a re-probe
  that finds one fails, so the install is withdrawn and re-resolved; profiles of placed files that are gone are
  forgotten, and at most 1024 are kept. `a_declared_path_removed_and_recreated_between_runs_is_the_new_one` (seen
  failing first on Linux; Seatbelt matched by name and passed) and
  `resolved_profiles_forget_a_removed_placement_and_are_bounded` (seen failing first: 3 kept, none forgotten). (2) The
  symlink check compared spellings: roots and prefixes are compared canonically now —
  `a_symlink_behind_another_spelling_of_a_write_root_is_refused` (seen failing first on both platforms). (3) macOS
  `/private/etc/ssl` narrowed to `cert.pem`, `certs` and `openssl.cnf`; and a misspelt top-level section is refused —
  `NodeCapabilityConfig` is `deny_unknown_fields` (`a_misspelt_top_level_section_is_refused_not_dropped`, seen failing
  first; every unit file in the repository loads — the mesh presets and artifact descriptions beside them are other
  formats, never loaded as units; `deprecations.md` §49). Confirmed by the reviewer at `a1161463` (macOS and Linux 6.8;
  every door that parses a unit file refuses an unknown key; 91 unit-bearing TOML files load). **Follow-up, delivered
  (#641):** a declared path replaced legitimately (a model file by atomic rename, a rotated directory) failed the next
  re-probe, so the install was withdrawn and reinstalled — a flap if the path churned. The re-probe now takes its profile
  from the hook's resolved profiles, re-resolved inside the re-probe with every check repeated, and runs under the fresh
  one; only a refused re-resolution withdraws, named in the trace (§3.6).
- *No silent fallback for the proxy* (#644) — a proxy that cannot start refuses its activation by name,
  `prov.activation`'s `egress_proxy_unavailable` (revision 3), and nothing runs: `a_proxy_that_cannot_start_refuses_the_activation`
  (its address taken; and a hook with no proxy at all), seen failing first with the hook ignoring the missing proxy
  (the command ran). The proxy's decisions are catalogued as `prov.activation_egress` (catalogue-only: counted and
  logged by reason, not traced).
- *The independent review (#644, round 1)* — nine findings, each fixed at the root where it could be; each code
  defect's test seen failing first with its plant applied alone. (1) `stem.activation_egress` read `enforced` for a
  confined activation that inherited the stem's environment: **every confined command now starts with a cleared
  environment** (`activation_egress::confined_env`; `env` moved to `[activation.confine]`; `stem.activation_confined`
  revision 2; a behaviour change in `deprecations.md` §51) — `a_confined_activation_starts_with_a_cleared_environment`
  (live; failing first, the environment was the stem's). (2) A SIGHUP reload never narrowed a proxy whose activation
  the file no longer named: narrowed to an empty list and logged by name (`Stem::reload_egress_hosts`; the stem test,
  failing first with the narrowing removed). (3) Three ways a value could reach the command, each closed: a
  `value_file` the command can read, and an `env` entry whose value is a binding's value, refuse the start for every
  confined activation (`stem::check_confined_secrets`, `activation_sandbox::readable_roots`,
  `EgressCredentials::holds_value`; `no_credential_reaches_a_confined_command_another_way`, failing first: both
  started); an echoing upstream's copy is masked in every relayed header and body, across chunk boundaries and keeping
  `Content-Length` (`mycelium::Redactor`; `a_redactor_masks_every_value_across_chunk_boundaries_and_keeps_the_length`,
  failing first with nothing withheld between chunks; `an_https_entry_gets_the_credential_over_tls_and_an_echo_of_it_is_masked`,
  failing first with the redactor off), an encoded answer is refused where a value could hide
  (`an_encoded_response_is_refused_where_a_value_could_hide_in_it`, failing first: relayed), and a `CONNECT` to a
  granted binding's host is refused (the https test, failing first: tunnelled). (4) A `localhost:<port>` `connect`
  entry now reads `not_configured` (a local service may forward) — chosen over refusing the combination, since a
  local runtime is the common case and the report is where the trade is stated (`the_egress_guarantee_says_which_applies`,
  failing first: `enforced`). (5) The proxy is bounded — 64 connections, a 10 s header read, a 5-minute idle tunnel,
  4 buffered bodies (`ProxyLimits`; `the_proxy_bounds_connections_header_reads_tunnels_and_bodies`, failing first with
  the limits widened). (6) The https origination path is exercised against a loopback TLS upstream signed by a test CA
  (`EgressCredentials::load_trusting_root`, built only under `cfg(test)` / `test-util`). (7) The unit-file example
  loads as written (`unit_file_md_egress_example_loads_as_written`, reading the page; failing first on the old
  example). (8) `egress.credentials` names `send_once`; `stem.activation_confined` names the proxy port and the cleared
  environment. (9) Two `[[activation]]`s for one `ns/name` are refused at load
  (`a_duplicate_activation_is_refused_and_env_is_a_confinement_key`, failing first: validated).
- *The confirmation review (#644, round 2)* — round 1 confirmed fixed; seven new findings, each fixed with a test
  seen failing first. (N1) The body cap counted requests in flight: a permit only while a body is buffered
  (`bodiless_requests_in_flight_are_not_counted_as_buffered_bodies`, failing first: the fifth answered 503). (N2)
  Token-less connections could fill the cap: only a connection that presented the token counts against it; one that
  has not is closed after 2 s, on its 407, or — past 16 — to make room for a newer one (`Conn`, lock-order row 65;
  `token_less_connections_cannot_lock_the_command_out`, failing first: the command's request was refused). (N3) A
  tunnel held no place: it holds its connection's until it closes, closed 2 s after the command's side closes
  (`a_tunnel_counts_against_the_connection_cap_until_it_closes`, failing first: served past the cap). (N4) Values are
  masked longest first (`a_value_that_prefixes_another_leaves_nothing_of_the_longer_one`, failing first: the tail
  leaked). (N5) Every `Content-Encoding` and `Transfer-Encoding` header and coding is read
  (`every_encoding_header_is_read_before_a_body_is_relayed`, failing first on two headers and, planted alone, on
  `Transfer-Encoding: gzip, chunked`). (N6) §51's table row (§50 at the review) says *Partly*. (N7) A `value_file` with a second hard link,
  and an `env` value holding a binding's value inside a longer string, refuse the start (the stem test, failing first:
  both started); a file moved or linked into a readable path after start is not seen, stated, and the guarantee says
  so. The librarian tests use the bind-verified port allocator. Stated then: a local process that opens token-less
  connections faster than they are closed can still crowd the command out — closed for other users in round 3.
- *The third review (#644, round 3)* — N1–N6 and both rebases confirmed. (1) A symlinked `value_file` was judged
  by the link's own link count: `hard_links` follows it now (`a_symlinked_value_file_is_judged_by_the_file_it_names`,
  failing first: the start went through). (The crowding limit) **closed for other users at the root:** at accept
  the proxy asks the kernel which user owns the connecting socket — `/proc/net/tcp{,6}` on Linux,
  `sysctl -b net.inet.tcp.pcblist_n` on macOS (`peer_uid.rs`, no `unsafe`) — and closes a connection another
  user's process opened, or one whose owner cannot be read, before it holds any place
  (`a_connection_another_user_owns_or_no_one_can_name_is_closed_at_accept`, through an injected lookup, failing first
  with admission skipped: answered 200; `the_kernel_names_this_users_own_loopback_connection` on both platforms —
  in CI on macOS only since v2.36.0's review added `peer_uid` to `wasm-host-macos`'s filter, which had skipped it and
  the `pcblist_n` parser tests;
  `another_users_connection_is_closed_at_accept`, live as user `nobody` under passwordless `sudo` in CI's Linux job).
  Same-user crowding stays, stated: that user is inside the stem's trust boundary. (2) The 2 s half-close grace is
  stated in `unit-file.md`. (3) An answer with no body (a `HEAD`'s, 1xx, 204, 304) is relayed whatever its
  `Content-Encoding`, and repeated `identity` headers pass (`a_bodiless_answer_or_repeated_identity_is_relayed`,
  failing first: 502).
- *The fourth review (#644, round 4)* — round 3 confirmed. (1, a regression of round 3) Each connection waited for
  one of eight lookup slots with no cap on waiters, and each lookup read the whole table, so a flood held
  descriptors without bound: now one read of the kernel's table answers every connection accepted before it began
  (`PeerGate`, lock-order row 66, `loopback_peer_uids`), at most `max_unchecked` (64) wait and the oldest is closed
  past it, and one proxy holds at most `max_open` (256) sockets (`OpenSlot`, carried by a tunnel's `Conn`) —
  `a_flood_of_other_users_connections_is_bounded_and_batched` (150 connections, 150 ms reads: at most 16 wait,
  under 30 reads, the command served within 2 s; failing first on the per-connection checks) and
  `a_proxy_holds_at_most_max_open_sockets` (failing first: the fifth was held). (2) The macOS parser matches local
  and foreign addresses as well as ports, and (6) refuses a socket record that is not a TCP stream
  (`a_pcblist_n_group_is_matched_on_both_addresses_and_ports`, failing first on each). (3) The Linux parser reads only
  ESTABLISHED rows (`a_proc_net_tcp_row_is_matched_on_both_addresses_when_established`, failing first: a `TIME_WAIT`
  row's uid 0). (4) Every drop-the-listener port allocation in the wasm-host tests uses `test_util::alloc_port`. (5)
  The live other-user test asserts the `peer_uid_other` count and `sudo`'s exit status. (6) The live other-user step
  runs on macOS too (`wasm-host-macos`). Stated: more than 64 connections within one table read can close the
  command's waiting connection — closed at the root in round 5.
- *The fifth review (#644, round 5)* — round 4 confirmed. (5, the stated limit) The proxy stops accepting while
  `max_unchecked` (64) wait to be named, so newer connections wait in the kernel's first-in, first-out listen
  backlog; no waiter is closed, and `peer_check_evicted` is gone — the residue is a sustained flood filling the
  backlog faster than reads drain it, which costs a SYN retry rather than a refusal
  (`the_oldest_waiter_is_never_closed_to_make_room`: the command first, then 80 others within one 300 ms read;
  failing first on round 4: the command was closed). (1) Linux looks an IPv4 pair up under its IPv4-mapped spelling
  in `/proc/net/tcp6` too — a dual-stack (JVM) client — and macOS compares mapped and plain addresses as one
  (`half_closed_and_dual_stack_clients_are_named`, failing first with the mapped lookup removed;
  `a_live_dual_stack_client_is_named`, live on macOS and in a Linux container). (2) One descriptor budget for the
  whole stem, a quarter of the soft `RLIMIT_NOFILE` (at least 32, not raised), shared by every proxy and counting
  upstream sockets (`FdBudget`; `two_proxies_share_one_descriptor_budget`, failing first with the budget unchecked:
  16 held against 10). (3) A kernel-table read is bounded (`peer_read_timeout_ms`, 2 s; macOS kills `sysctl` at
  1.5 s), its batch refused and the next served (`a_hung_table_read_is_bounded_and_the_next_batch_is_served`,
  failing first: the hung read stalled the next connection; `a_command_past_its_bound_is_killed`, failing first
  with the kill removed). (4) Linux names a client in FIN_WAIT1/2 or CLOSE_WAIT too, never TIME_WAIT (the same
  parser test, failing first with ESTABLISHED only).
- *The sixth review (#644, round 6)* — round 5 confirmed. (1, medium) One proxy's flood could spend the shared
  budget: each proxy now draws on its **share** (the budget over the proxies, at least `MIN_SHARE` = 8 — a proxy
  that would push it lower is refused at start), a quarter of each share is reserved for upstream sockets, and a
  proxy at its share or at `max_open` **pauses accepting** instead of accepting and closing (`open_cap` is gone)
  (`a_flood_on_one_proxy_leaves_every_other_proxy_its_share`: another user floods A; B's command is served and A's
  admitted command reaches its upstream; failing first on round 5: 25 of A's flood accepted and closed, B's
  command closed; planted again with the share removed and with the reserve removed). (2) No idle upstream socket:
  the proxy's client and the gate's `send_once` keep no pool (`no_idle_upstream_socket_outlives_its_answer`,
  failing first with 6 idle; `send_once_keeps_no_idle_upstream_socket` in the core crate, failing first with 8).
  (3) A table read that has not returned is never doubled — later batches are refused while it is out
  (`a_read_that_never_returns_leaves_one_read_outstanding`, failing first: 4 reads for 4 batches). (4) The
  two-proxy budget test is replaced by the flood test, its header-read bound 60 s. Not done, with the reason:
  draining every ready connection per read — accepting past the share would hold descriptors, which (1) forbids.
- *The seventh review (#644, round 7)* — clear to merge; three lows closed first. (1) The one-read flag is
  cleared by a drop guard inside the read, so a read abandoned past its bound that then panics no longer refuses
  every later batch (`a_read_that_panics_after_its_bound_does_not_stop_later_reads`, failing first with the flag
  cleared only on return). (2) On Linux the owner comes from a `sock_diag` query for the exact 4-tuple, answered
  from the kernel's connection hash — its cost does not grow with the TCP table another user can inflate — built
  and parsed as bytes over `rustix`'s netlink socket, no `unsafe`; `/proc/net/tcp{,6}` only where a netlink
  socket cannot be opened, still fail-closed (`a_sock_diag_request_and_its_answer_are_the_kernels_bytes`;
  `sock_diag_names_own_dual_stack_and_half_closed_clients_and_not_time_wait`, live in a Linux container). On macOS
  no per-socket query is known; that another user can push the `sysctl` read past its bound, failing closed, is
  stated in `unit-file.md`. (3) `stem_budget` is a pure function, its quarter and both clamps tested
  (`the_stem_budget_is_a_quarter_of_the_soft_limit_clamped`).
- **Not built, stated:** limits by address (names are compared, not what they resolve to) and by path; under Landlock,
  a limit on the proxy's port by address; an OpenShell backend; resource
  limits (CPU, memory); on Linux below Landlock ABI 6, a limit on signals to the stem user's processes; device
  `ioctl`s (Landlock ABI 5); metadata (`stat`) of any path stays readable on both backends; a socket inherited across
  `exec` is not looked at; an **unconfined** command inherits the stem's environment (row L's concern). Confinement narrows what an operator's command can reach; it does not make an untrusted
  command safe to run. Activation, like any spawned process, is outside the replay seams: `activation_sandbox.rs`'s
  16 `std::fs` sites are admitted in the baseline and the nondeterminism inventory (review finding 10); its
  `Path::canonicalize`/`exists`/`is_dir` calls are ones `scripts/check-sim-seams.sh` does not see.

**R — Inference routing as policy (#643, merged `ab8ff686` after the v2.35.0 tag; released in 2.36.0).** The doors enumerated first — every path by which a model call
leaves a node: `git grep -ln 'LLM_INVOKE\|"llm.invoke"' -- src mycelium-*/src` (who sends or names `llm.invoke`),
`git grep -n 'LlmBackend for' -- src mycelium-*/src` (`OpenAiBackend`, `EchoBackend`),
`git grep -ln 'register_prompt_skill' -- src mycelium-*/src` (who serves one), `git grep -ln 'chat/completions' -- src
mycelium-*/src` (who calls an OpenAI-compatible endpoint), and `ae_preflight(`'s callers. Each, and whether R covers it:

| Door | Covered? |
|---|---|
| `/gateway/reason/route`, `/gateway/reason/v1/chat/completions` (`InferenceRouter::call_as`) | **yes** — the destination's locality and the request's class reach the preflight per candidate |
| `/gateway/llm/call`, `/gateway/llm/stream` (`llm_bridge.rs`) | **fails closed** — they establish no class and no destination, so any rule about class or locality decides not established (`a_door_that_does_not_classify_cannot_pass_a_class_rule`); no routing there |
| raw RPC routes (`/gateway/rpc/call`, `scatter`, …) | **refused already** — `llm.invoke` is a protected kind (`403 protected_kind`, C1) |
| `/a2a`, `/mcp` | **not a model door** — `/a2a` does not send `llm.invoke` (a prompt skill is pointed at `/gateway/llm/call`), `/mcp` sends `mcp.invoke` |
| `InferenceRouter::call`, `LlmHandle::call_prompt_skill` (the node's own action, in process) | **not covered** — no preflight runs on a node's own call, so neither class nor locality is consulted |
| a provider's backend — `OpenAiBackend` behind `serve_model` or a `[[serve]]` skill (`mycelium-wasm-host/src/serve.rs`) | **not covered as a decision** — it is the egress itself; what it may reach is the provider's `[egress]` allow-list; its locality is what the provider declares (`[[serve]]` advertises no `llm-meta` ad, so *unknown*) |
| `SkillRunner` (`src/bin/skillrunner/llm.rs`, its own OpenAI-compatible client) | **not covered** — a separate binary calling its configured endpoint |
| `GET /gateway/rpc/serve/{kind}` — the kind arrives in the URL path, so the greps above could not find it (round-1 review, finding 1; re-enumerated with `git grep -n 'Path(kind)' -- src/agent/http`, which finds it and `/gateway/mailbox/{kind}`, and the route table's `{kind}` rows, which add the two signal SSE doors) | **refused** for `llm.invoke`, `mcp.invoke`, `skill.invoke` and the reply kinds — those fan out to every receiver, so a client serve stream received every confidential prompt routed to its node and could answer first (`an_rpc_serve_stream_cannot_receive_a_routed_prompt`); an operator-listed protected kind stays servable under provider enforcement (the C7 matrix's SDK stream). **Round 2 (finding B), at the root:** any kind the node already serves **in process** — a hosted component's `cap_invoke_kind`, an embedder's `rpc_rx` — is refused `403 served_in_process`, and a client stream holding a kind is evicted (its stream ends, counted in `client_evictions`) when an in-process receiver registers; the handler table decides it (`SignalHandlers::register_client`, `mycelium-core/src/signal.rs`; `a_client_serve_stream_never_shares_a_kind_with_an_in_process_receiver`). Client streams may share a kind with each other; SSE taps neither block nor are evicted. **Round 3:** a *transient* listener — `signal_once`, a request's result kind (`request`, `route_to`) — is the node waiting, not serving: it neither evicts nor blocks a client stream (decided: no leak — the client already receives that kind's traffic, and the listener answers nothing; an answering node uses `rpc_rx`, which is in-process; `register_transient`, `a_transient_listener_does_not_end_a_client_serve_stream`, the reviewer's probe, seen failing first: the worker's stream ended after a 100 ms `signal_once`); an evicted stream gets a terminal `evicted` event and both SDKs raise `ServeEvictedError`; evictions are counted on `/stats`, `SystemStats` and `/metrics` (`signal_client_evictions`). Not narrowed further: no pattern in the tree serves one kind both in process and over a client stream (C7's `depot.custom` has no in-process receiver). `/gateway/mailbox/{kind}` reads the mailbox store, not the handler table (and `mailbox/deliver` refuses protected kinds); the signal SSE doors already refuse protected and reply kinds |
| the doors that **establish the facts** — `capability/advertise` and `units/declare`, which write ads under the gateway's key for a client (found by the internal review; widened in round 1) | **refused** — any `llm-meta` ad from a client is `403 reserved_namespace`, with or without `locality`, so a client neither declares a locality nor replaces the node's own ad (`a_gateway_client_cannot_declare_a_models_locality`, `the_node_keeps_its_own_model_ad`) |
| the provisioner's `provides` (`mycelium-wasm-host/src/provisioner.rs`, a trusted publisher's manifest) — round-1 finding 5 | **refused** (the closed option; no demo provides `llm-meta`) — an entry providing `llm-meta/…` is ineligible, `reserved_namespace` (`an_entry_providing_a_model_metadata_ad_is_never_installed`; `prov.eligible` revision 2) |
| a fleet member writing another node's `cap/{node}/llm-meta/…` | **not covered** — an ad's key is not bound to its writer |
| provider enforcement (`with_provider_enforcement`) | **fails closed** — the re-check sees no class or destination (neither travels), so a class rule there decides not established |

- *the action evaluator sees where a routed call would go: the destination and its locality … unknown when it declares
  none, read as not established, never as in-domain* — `RouteFacts` / `Destination` / `Locality`
  (`src/agent/route_facts.rs`), handed in by `GossipAgent::gateway_preflight_routed` (`authz.rs`) and carried on
  `ActionEnvelope::destination`; the locality is `llm_meta::LOCALITY` on the provider's `llm-meta/{model}` ad
  (`ModelProfile::in_domain` / `external`, read by `InferenceRouter::localities`). Tests
  `an_unknown_locality_is_not_established_never_in_domain`, `a_declared_locality_is_read_strictly`, and end to end
  `with_no_permitted_destination_a_classified_request_is_refused_naming_every_candidate` (the undeclared provider
  `unknown`, `authority_not_established`).
- *the request's data class reaches the envelope with who declared it — a floor bound to the caller's verified
  principal, a client declaration that may raise it and never lower it, otherwise the most restrictive configured
  class* — `DataClassPolicy::classify` (`mycelium-reason/src/classify.rs`; `ClassSource::{Principal, Declared,
  Default}`), the header `x-mycelium-data-class`, on `ActionEnvelope::data_class`. Tests
  `an_unclassified_request_is_the_most_restrictive_class`, `a_declaration_raises_a_credential_floor_and_never_lowers_it`,
  `a_floor_for_every_caller_holds_for_anonymous_too`, `an_unknown_class_is_refused_never_guessed`,
  `a_declared_class_on_a_node_that_classifies_nothing_is_refused`, and since round 1 the default as every unbound
  caller's floor (`the_default_is_a_floor_a_declaration_cannot_lower`,
  `the_default_class_is_a_floor_a_client_cannot_declare_below`) and the header given once (`a_repeated_class_header_is_refused`).
  *What is verified:* the principal (the gateway's auth layer); the declared class is the client's assertion, used
  only to raise. **No SDK declares a class** (`mycelium-py`'s `reason.route()` and `mycelium-ts` have no parameter): an
  SDK caller is classified by its floor.
- *a policy can say confidential may only reach in-domain models, public anywhere, in the reference evaluator's rule
  types, extended additively, and the AE contract suite states it* — `Rule::for_class`, `Rule::at_locality`
  (`route_policy_tests`, eight tests); the suite's `PolicyClause::ForbidClassAt` and cases
  `route_class_forbidden_at_locality`, `route_class_permitted_elsewhere`, `route_other_class_unaffected`,
  `route_locality_unknown`, `route_class_absent`, passed by the reference evaluator, the derived-revision wrapper and
  the independent `TableEvaluator`. **The private companion's Cedar adapter: *not built here; at the next re-pin*** — it
  must express the clause or decline the five cases in `declared_limits` (`deprecations.md` §52); the private
  repository is not touched here, and **until that re-pin a Cedar-backed fleet has no class or locality enforcement**.
  *(Met 2026-10-19 at the v2.36.0 re-pin, private #33 `0d654fd`: the clause expressed, all twenty-seven cases pass.)*
- *per candidate, before the router commits: routed to a permitted model when one exists, refused naming every
  candidate and why when none does* — `call_inner` (`mycelium-reason/src/route.rs`): a refused candidate is passed over
  without counting as an attempt; all refused → `RouteError::Refused` with `data.refused_destinations` and
  `data.data_class` (`refusal_of`); an unrecorded decision stops the route. Tests
  `a_confidential_request_is_routed_to_an_in_domain_model_and_the_external_one_is_passed_over` (confidential and
  unclassified to the in-domain model with the external one named as refused; public to the external one; both doors)
  and `with_no_permitted_destination_a_classified_request_is_refused_naming_every_candidate`.
- *the evidence record names the class, the destination chosen and the candidates refused* — `AeEvidence::route`
  (`with_route`, also filling `destination`); each refused candidate its own `Decided` record with `execution: none`.
  Tests `the_route_is_on_the_evidence_record` and the end-to-end test's journal assertions.
- *a door that does not classify cannot pass a class rule* — a class or locality not established matches the rule and
  is reported not established (`a_request_with_no_class_cannot_pass_a_class_rule`,
  `a_door_that_does_not_classify_cannot_pass_a_class_rule` through `/gateway/llm/call`). `ae.preflight` is catalogue
  revision 3 (4 after K2), listing the route as an input.
- *Seen failing:* with the router telling the preflight a destination and class other than the ones it established, the
  confidential request answered `200` from the external provider, and the no-permitted-destination request `200`; with
  the router stopping at the first refused candidate, `403` although an in-domain model existed; with the reference
  evaluator's class and locality match removed, eight `route_*`/`ae_contract` tests failed.
- **Not built, stated:** content inspection — the class is declared, never detected; observing where a provider's
  backend sends a prompt — the locality is its declaration; exfiltration through a permitted model or its output; the
  node's own in-process calls; a class or destination at the provider's re-check (neither travels); a `[[serve]]`
  skill's locality; a bound on how many candidates are evaluated (one denied record per candidate tried). Two
  routing residuals: an attempt gets the short `failover_timeout` while untried candidates remain, even when the
  policy then refuses all of them (the policy is asked lazily, so the router cannot know in advance); and a route
  where some candidates failed and the rest were refused answers `Exhausted` with the failures, the refusals only in
  the evidence. Binding an ad's key to its writer (a member can write another node's `llm-meta` ad); a class rule
  covering "this class or stricter" (a rule names one class, so the guide writes policies as allow-lists); a provider
  refreshing its ad reads as unknown meanwhile (closed).
- *The independent review (rule 4)* — fixed: (1, high) a `cap:write` client could declare any model in-domain, or
  overwrite the gateway node's own ad, through `capability/advertise` or `units/declare` — refused at both, test seen
  failing first; the authenticity wording ("signed", "authenticated as that member's ad") corrected; (6) the candidates'
  records shared no `operation_id` — one per call now, asserted end to end; (5) a refused candidate traced as a failed
  call — now traced *refused by policy, not dispatched*. Answered in the docs: (2) a class rule names one class — the
  guide's policy is an allow-list, so an unlisted or stricter class is refused; (3) the refresh gap; (4) the timeout and
  mixed-outcome residuals; (7) the header's new `400` in `deprecations.md` §52; (8) floor keys exact, the topology a
  refusal discloses, `at_locality(Unknown)` never deciding.
- *Round-3 confirmation review (#643)* — round 2's A–E confirmed fixed; new: (1) the eviction rule evicted on short-lived
  listeners too, and the SDKs ended silently — fixed both halves, above (seen failing first: the core test's transient
  case, the gateway's transient and terminal-event assertions, and both SDKs' eviction tests against 0.2.12/0.2.6 as of
  round 2); (2) `client_evictions` unobservable — `/stats`, `SystemStats::signal_client_evictions`,
  `gossip_signal_client_evictions_total`; (3) CI lost the reason suite's run without `compliance` — both runs now;
  (4) `mycelium-ts/README.md` gained its 0.2.6 note.
- *Round-2 confirmation review (#643)* — round 1's 1–5 and 7 confirmed fixed, 6 and 8 answered; new: (A) a
  classifying router dispatched before its evaluator was attached (the guide's order: attach after `start()`) — it
  now refuses `authority_not_established` while `GatewayPreflight::is_inert` (undeprecated, §52), and the guide's
  snippet and the tests attach journal and evaluator before `start()`
  (`a_classifying_router_routes_nothing_without_an_evaluator`, the reviewer's probe, seen answering 200 from the
  external model first); (B) the in-process sibling of finding 1, above (seen failing first: the client stream was
  admitted beside the in-process receiver and kept receiving after one registered); (C) `refuse_unservable_kind`'s
  placement — each refusal function now has its own doc comment, the pre-existing C1 paragraph moved to
  `refuse_protected_kind`; (D) a bound floor below the default through a real named token
  (`a_floor_bound_below_the_default_lets_that_credential_send_lower`; the reason job's gateway suite now runs with
  `compliance`, which the token table needs); (E) both SDKs' `rpc_serve` raise `ProtectedKindError` on `protected_kind`
  and `served_in_process` (`mycelium-py` 0.2.12, `mycelium-ts` 0.2.6; seen failing first against 0.2.11 / 0.2.5 with
  an SSE content-type error).
- *Round-1 independent review (#643)* — each fixed with the reviewer's probe as the fail-first test: (1, high)
  `GET /gateway/rpc/serve/llm.invoke` received every `llm.invoke` the node was sent, a confidential prompt routed
  in-domain included, and could answer first — `refuse_unservable_kind` (`src/agent/http/authz.rs`) refuses the
  node-served protected kinds and the reply kinds there (`an_rpc_serve_stream_cannot_receive_a_routed_prompt`);
  (2) a client `llm-meta` ad without `locality` replaced the node's own — the namespace is refused at both client doors
  (`the_node_keeps_its_own_model_ad`); (3) the default class was not a floor, so any caller could declare `public` —
  it is now every unbound caller's floor (`the_default_class_is_a_floor_a_client_cannot_declare_below`,
  `the_default_is_a_floor_a_declaration_cannot_lower`); (4) a repeated header took the first value — `400`
  (`a_repeated_class_header_is_refused`); (5) the provisioner's `provides` could write `llm-meta` — ineligible
  (`an_entry_providing_a_model_metadata_ad_is_never_installed`). Answered: (6) Cedar marked *not built here* with its
  consequence; (7) guide 20's snippet is now `guide_20_routing_policy`, compiled and run in CI, with an evidence
  journal; (8) no SDK can declare a class — stated.

**K2 — Fleet-wide history scopes (#642, merged `3f21e4a1` after the v2.35.0 tag; released in 2.36.0; upgrade note
`deprecations.md` §53).** The doors enumerated first, as for K (`git grep -n "ae_preflight\|preflight(\|\.evaluate(" --
src`), and then every serve loop that runs provider enforcement (`git grep -n "DeferredChecks::new" -- src`): every
gateway decision goes through `http::ae_preflight` (`src/agent/http/authz.rs`) — `/mcp`, `/a2a`, and since R the routed
calls (`gateway_preflight_routed`) — now split into `ae_decide` (the decision from the real envelope, up to releasing
the per-actor gate) and `Settling::finish` (the seat claims and the record); provider enforcement
(`provider_enforcement::check`) runs in four serve loops — `rpc_rx` (`service_handle.rs`), the MCP tool loop and the
bridged MCP loop (`mcp.rs`), and the `rpc/serve` SSE stream (`http/mesh.rs`, `serve_stream_loop`) — each holding its
deferred claims in a `DeferredChecks`. The fleet state is read and written only by `src/agent/fleet_history.rs`; the
tests are `src/agent/fleet_history_tests.rs`, with the reference evaluator's in `action_evaluator.rs` and the contract
suite's in `ae_contract.rs`.
- *a history-limited rule names its scope, the policy choosing per rule (`Rule::at_most(n, w).scoped(scope)`), and the
  per-point count (`HistoryScope::EnforcementPoint`) stays the default* — `Rule::scoped(scope, counter)`
  (`src/agent/action_evaluator.rs`; the signature gained an opaque counter id in review, finding 5), `Rule::at_most`
  still setting `HistoryScope::EnforcementPoint`; `HistoryScope::{FleetConsensus, FleetTally}` labelled
  `fleet_consensus` / `fleet_tally` in every decision. `ActionEvaluator::fleet_counters` (a third method, default none)
  names the counter a decision would rely on, and the enforcement point puts its state in `HistoryView::fleet` before the
  evaluator decides. Tests `a_fleet_scoped_rule_names_its_counter`, `a_fleet_rule_is_not_satisfied_by_the_points_count`,
  `a_wrapper_that_hides_the_fleet_counters_is_not_established` (a wrapper that does not forward `fleet_counters` decides
  `Indeterminate`, §53).
- *a consensus counter, exact: each permit claims a slot in an agreed counter by a consensus write before it is
  admitted, so the fleet admits at most N in the window across two or three gateways under concurrent calls* —
  `fleet_history::claim_seat`: `count` seats, each a consensus slot `ae-seat/{counter}/{actor}/{i}` claimed by
  `exclusive_propose` before the work is admitted. Tests
  `the_consensus_scope_admits_at_most_n_across_three_gateways_under_concurrent_calls`,
  `the_consensus_scope_admits_exactly_n_spread_over_gateways`, `the_consensus_scope_decides_on_the_seats_and_names_itself`,
  and through a door, `the_mcp_door_counts_into_the_fleet_counter` (three posts over `/mcp` at one gateway, the next at
  another denied naming `fleet_consensus`) and `a_routed_call_claims_a_seat_and_carries_its_route`.
- *without a quorum the rule decides `Indeterminate` (fails closed) — a consensus round per limited call* —
  `without_a_quorum_the_consensus_scope_is_not_established`; a claim slower than `SEAT_LEASE_MARGIN_MS` is
  `Indeterminate` too. Since 2026-10-19 the margin is derived from a claim's bounds, so only local work past its
  allowance or a wall-clock step reaches it (`a_claim_that_loses_a_ballot_to_its_timeout_is_admitted`). The round per call (more when seats are contended) is stated in the module doc and §53.
- *the counter's slots are an owned namespace, decided by the electorate the exclusive verbs use (`exclusive_default`
  under `consensus_require_electorate`), expire with the window* — the seats are decision records under
  `consensus/life/` (an owned namespace the raw KV routes refuse; `ae-seat/` is listed in
  `scripts/kv-namespaces-nonkeys.txt` as a slot name, not a key family), leased for the window plus
  `SEAT_LEASE_MARGIN_MS` (2 s at merge; 19 225 ms since 2026-10-19, the claim's bounded duration, §3.6). Since
  2026-10-19 the holder also releases a seat one window after admission, so the lease is only the crash fallback
  (`a_saturating_actor_gets_its_limit_each_short_window`). Tests `under_a_required_electorate_the_seats_are_decided_in_it`,
  `a_seat_is_reclaimed_after_its_window`.
- *their growth is stated exactly (a seat's records are kept for good by row A's design, so the reference evaluator
  requires a named actor; finding 4)* — the module doc's *Growth* paragraph (at most `count` slots of three to five keys
  per counter, kind of point and actor, on every member, plus `count` shrunk acceptor entries on every voter), and
  `fleet_limit`'s refusal of `*` (`an_exact_fleet_limit_over_a_wildcard_actor_is_not_established`).
- *a claim holds up no other call (finding 1)* — the claim runs after the per-actor gate is released, the permit counted
  provisionally under it and taken back if the claim fails (`RetractOnDrop`):
  `a_claim_waiting_on_a_quorum_holds_up_no_other_call`.
  At the provider only a permit that must claim is deferred, settled beside the loop in a `DeferredChecks` bounded at
  `MAX_DEFERRED_CHECKS` (64), every check answered on a panic and when its loop ends, and aborted when abandoned:
  `a_provider_claim_does_not_stall_its_tool_loop`, `a_bridged_mcp_claim_does_not_stall_its_loop`,
  `the_rpc_serve_stream_does_not_stall_on_a_claim`, `a_full_set_of_deferred_checks_stops_draining_the_channel`,
  `a_deferred_check_that_panics_is_answered`, `a_serve_loop_that_ends_answers_its_deferred_checks`,
  `an_abandoned_check_records_nothing_and_counts_nothing`,
  `the_rpc_serve_stream_answers_what_it_took_when_the_client_goes`, `an_abort_after_the_record_keeps_the_permit_counted`.
  The head-of-line limit with 64 claims pending is stated in §53.
- *a seat admits at most once a window (finding 2)* — `seat_admissible`: a seat is admitted only if its remaining lease
  covers a whole window from admission (`a_seat_decided_too_late_for_its_window_is_not_admitted`).
- *a gossiped tally, approximate: each enforcement point publishes its counts per actor and rule — never the records —
  and a limit reads the fleet sum, available without a quorum* — `fleet_history::publish_permit` writes, per counter and
  actor, the times of its recent permits under `sys/ae-tally/{node}/c/{counter}/{actor}` (self-owned), withdrawn once aged
  out (`withdraw_aged_entries`, under the leaf lock `TaskCtx::ae_tally_lock`, lock-order row 67); `establish` reads the
  sum. Tests `the_tally_scope_converges_and_refuses_after_convergence`, `an_aged_tally_entry_is_withdrawn`,
  `a_permit_published_during_a_withdrawal_is_not_lost`.
- *it is detection, not prevention, stated on every such decision with its freshness and coverage* —
  `FLEET_TALLY_CAVEAT` and the publishers and `stalest_ms` on every tally decision's line
  (`the_tally_scope_states_it_is_approximate_on_every_decision`).
- *unknown or stale coverage is not established, never empty (the strict-eligibility house style; the governors' confidence bound reused)* —
  `control_max_staleness_ms` and `control_min_peers_heard` bound the tally (`tally_state_counted`); a peer with no
  heartbeat, a stale one, one beyond `max_clock_drift_ms` in the future, or an unreadable entry is unknown coverage:
  `an_isolated_node_does_not_establish_a_tally`, `a_stale_publisher_makes_the_tally_not_established`,
  `a_peer_with_no_heartbeat_makes_the_tally_not_established`, `a_heartbeat_from_the_future_makes_the_tally_not_established`,
  `an_unreadable_tally_entry_makes_the_tally_not_established`, `without_tls_a_non_peers_absence_is_not_established`.
  A non-peer counts only as a verified member, and its entries count until they age out:
  `a_dead_members_permits_count_and_a_fabricated_id_counts_nothing`.
- *what the keys make visible fleet-wide, and to whom, is stated — an opaque, policy-declared counter id and the actor's
  digest, never the rule's operation or resource (finding 5)* — the module doc's *What is visible fleet-wide* paragraph and
  `src/lib.rs`'s namespace row; keys carry the first 128 bits of a SHA-256 of the counter id with the kind of point, and
  of the actor (`digest16`, `counter_at`; `the_gateway_and_the_provider_count_apart`).
- *every member publishes a heartbeat from start, and a member without one is unknown coverage (findings 3, 6)* —
  `fleet_history::start_heartbeat` from `start()` (`lifecycle.rs`) on every node built with `gateway` and `tls`, a last
  heartbeat marked departed at a graceful shutdown (`depart`), and the node's own heartbeat re-asserted before its
  connections come up (`reassert_own`): `a_restarted_node_keeps_its_heartbeat_fresh_without_permits`,
  `a_graceful_leave_keeps_the_tally_established`. A non-peer's keys past the horizon are tombstoned at the stamp of the
  record held (`collect_residue` through `mycelium_core::ops::kv_delete_held`), so a newer write wins:
  `residue_is_collected_and_a_decision_does_not_read_it`, `a_returning_nodes_newer_records_survive_a_collector`,
  `a_collectors_tombstone_loses_to_a_newer_write_it_had_not_seen`, `the_owners_reassert_makes_a_collectors_tombstone_lose`,
  `a_held_delete_never_writes_a_tombstone_newer_than_the_record`; the read visits only the tally's scopes
  (`KvStore::scope_roster`, `scopes_under_a_registered_prefix_visits_only_its_own_scopes` in `mycelium-core/src/store.rs`).
- *the scope, the seat or tally, and its coverage are on the evidence record (`HistoryInput`)* — `HistoryInput::fleet`
  and `HistoryInput::seats` (`SeatClaim`), `history.scope` naming the fleet scope; absent when empty, so the evidence
  schema stays `mycelium.ae/evidence/1` (`the_fleet_count_and_the_seat_are_on_the_evidence_record`).
- *the AE contract suite's clause and cases extend* — `PolicyClause::AllowAtMostAcross` (with a counter id) and six cases,
  `fleet_consensus_below_limit`, `fleet_consensus_at_limit`, `fleet_tally_below_limit`, `fleet_tally_at_limit`,
  `fleet_coverage_not_established`, `fleet_rule_not_satisfied_by_the_point`, passed by the reference evaluator
  (`the_reference_evaluator_is_conformant`), the independent `TableEvaluator`
  (`a_replacement_evaluator_passes_the_same_fixtures`) and the derived-revision wrapper
  (`an_evaluator_with_a_derived_revision_passes_the_same_fixtures`). Documented in guide 20 (*Deciding on what an actor
  has already done*, "Across the fleet (row K2)") and `deprecations.md` §53. `ae.preflight` is catalogue revision 4.
- *the private Cedar adapter handles the new cases on its next re-pin* — **met at the v2.36.0 re-pin** (private #33,
  `0d654fd`): R's and K2's cases pass there. Only the bounds cases #653 adds (`deprecations.md` §55) wait on the next
  re-pin.
- *Seen failing:* each review round's fixes were planted out together and exactly their target tests failed (the plant
  runs are recorded on #642's thread); round 1's plant C (no heartbeat at start) also failed every multi-node readiness
  wait, which now waits for heartbeats.
- *The review rounds (#642, six)* — round 1 (twelve findings): the claim ran under the per-actor gate, so a claim
  waiting on a quorum held up the actor's other calls, and at the provider the whole serve loop — released before the
  claim, deferred beside the loop; a seat's lease started before its call was admitted — leased for the window plus
  2 s and `seat_admissible`; a restarted publisher stalled the tally fleet-wide — a heartbeat from `start()` on every
  node; growth — aged tallies
  withdrawn, seats kept, a named actor required; keys exposing the operation and resource — the opaque counter id;
  a peer with no heartbeat, or one from the future — unknown coverage; the evidence record's scope. Round 2 (N1–N9):
  the provider's deferral built an envelope with no scopes, so a rule requiring scopes was still checked inline — the
  preflight split into `ae_decide` and `Settling::finish`, deciding from the real envelope; an
  unbounded deferred set — 64, every check answered; a graceful shutdown left the tally not established fleet-wide —
  a departed heartbeat;
  an unreadable entry read as zero; a publish racing a withdrawal — `ae_tally_lock`. Round 3: the SSE serve stream and
  the bridged MCP loop still awaited inline — every serve loop defers; a collector deleting another node's keys could
  erase a newer permit — no foreign deletes; abandoned checks kept running — aborted, `RetractOnDrop`; a dead
  member's permits stopped counting — counted until they age out. Round 4: residue unbounded — collected by a
  tombstone at the held record's stamp; fabricated node ids — verified members only; a retraction racing the record —
  disarmed before the await; the SSE loop running ahead — pulled one event at a time; the door-test flake recorded
  open and instrumented. Round 5: the tally read walked every scope — `KvStore::scope_roster`; `kv_delete_at` could
  write a tombstone newer than the record held — `kv_delete_held`; the `/mcp` timeout leaked mesh diagnostics to the
  caller — the warning only; without `[tls]` a non-peer was ignored — `Indeterminate`; the unsigned-entry forgery
  residual — stated. Round 6: clear; merged after the rebase onto #644 (the tally lock renumbered to lock-order row 67).
- *a fleet limit is bounded (after the release, from the review of the private Cedar adapter: a denial of service by
  misconfiguration)* — **delivered in 2.37.0 (`deprecations.md` §55).** `seats_state` read every seat, a slot
  digest and a KV read each, on every request a rule covered, under the actor's history gate on an async worker, so a
  limit of `u32::MAX` pinned a worker for minutes; a fleet window had no horizon. Entry points enumerated (`git grep -n
  "FleetCounter::new\|fleet_counters(\|\.scoped(\|AllowAtMostAcross\|fleet_history::" -- src`): `Rule::at_most` /
  `Rule::scoped` and `fleet_limit` (the reference evaluator), `FleetCounter::new` (any adapter's `fleet_counters`),
  `PolicyClause::AllowAtMostAcross` (the contract suite's three builders), and the enforcement point's uses in
  `http/authz.rs` — `establish`, `publish_permit`, `claim_seat`; no configuration, unit-file or HTTP path builds a
  policy (an evaluator is attached in code, `with_action_evaluator`). Bounds: `MAX_FLEET_SEATS` = 1 024 (what the
  history keeps per actor at a point, and what the Cedar adapter accepts) and a window in `1..=MAX_FLEET_WINDOW_MS`, the
  history horizon (24 h; `evidence_journal::HORIZON_MS` is now defined as it). Refused, not clamped, at each: `fleet_limit`
  decides `Indeterminate` naming the bound, beside its refusal of `*`; `establish` gives `NotEstablished` before reading
  anything, `claim_seat` proposes nothing and `publish_permit` writes nothing; and the seam (`preflight_with_history`)
  turns any evaluator's permit relying on such a counter into *not established* — its sixth check. Typed:
  `FleetBoundsError`, `check_fleet_bounds`, `FleetCounter::try_new` / `check_bounds`, so an adapter can refuse at load.
  Tests, each seen failing on the unfixed code first: `a_fleet_limit_past_the_seat_cap_or_the_horizon_is_not_established`
  (both scopes; the cap and the horizon themselves admitted), `the_seam_refuses_a_permit_on_an_unbounded_fleet_counter`
  (a permissive evaluator; the bounds admitted), `a_fleet_counter_past_the_bounds_is_not_established_at_the_enforcement_point`
  (a live node: `establish` and `claim_seat` read and propose nothing, `u32::MAX` included, and a gateway call is refused,
  then admitted at the bounds); and three contract cases, `fleet_limit_past_the_seat_cap`,
  `fleet_window_past_the_horizon`, `fleet_limit_at_the_bounds`. Review round 1 (#653): an adapter that refuses an
  out-of-bounds policy at load was counted as declining — the suite now lets a case accept a refusal at load
  (`ContractCase::accepts_refusal_at_load`, `Report::refused_at_load`;
  `a_refusal_at_load_passes_an_out_of_bounds_case_and_nothing_else`); a stored tally entry's window is clamped to the
  horizon when it is aged and when residue is collected (`stored_window`;
  `an_oversized_stored_window_ages_out_and_its_residue_is_collected`); the `publish_permit` guard has its own test
  (`publish_permit_writes_nothing_for_a_counter_outside_the_bounds`, seen failing with the guard removed); and the
  seam's refusal names the counter as *named for this action*, since the permit may come from another rule. Round 2:
  the credit needs `fleet_limit_at_the_bounds` passed by building (`REFUSAL_AT_LOAD_WITNESS`, decided after every case
  has run), so an adapter that cannot express `AllowAtMostAcross` at all declines the two cases rather than passing them.
- **Not built, stated:** tally entries are unsigned, so a forgery under a dead member's namespace is not detected (while
  the owner is alive its `sys/` tripwire counts the foreign write and its next publish overwrites it); without `[tls]` a
  non-peer inside the horizon cannot be verified, so a tally rule reads `Indeterminate` until it leaves the horizon, and
  with `require_identity_proofs = false` a fabricated id's entries can count; the exact bound holds to within the
  nodes' wall-clock skew, and without a declared `exclusive_default` electorate the counter is decided over the peers a
  node currently sees, so a partitioned minority can decide alone; a claim that times out may still hold a seat no call
  used (fewer admitted, never more); a seat's release marker is not checked against its owner (any mesh member can
  write one, as for a lock: consensus here tolerates crashes, not lies, row A); the `/mcp` door test's flake is closed, a reply lost to registration after the emit (§3.6); the private Cedar
  adapter's `fleet_*` / `AllowAtMostAcross` cases, and R's `route_*` / `ForbidClassAt`, are met at the v2.36.0 re-pin
  (private #33, `0d654fd`); only #653's bounds cases wait on the next re-pin.

### 3.6 · State of play and the next iteration (2026-10-12; updated at the 2.35.0 cut, 2026-10-17, and after #641–#644 merged, 2026-10-18)

Where the work stood at the end of 2026-10-12 (the paragraphs from *Delivered after v2.35.0* onward bring it to 2026-10-18), so the next session starts here rather than from a conversation.

**In flight:** nothing. Every PR in the batch is merged — E as #613, F as #611 (each after its independent reviews;
CI on F also caught a co-op demo regression its own changes caused, fixed in the PR by draining outbound
queues before the shutdown signal), and N, O, P recorded by #614 with the `a2a-sdk` probe's evidence
(`docs/plans/external/2026-10-12-a2a-sdk-probe/`).

**Delivered in v2.34.0 (2026-10-16):** F2 (#624 — the unsigned-frame and bare-signature refusal unconditional, `kv_require_signed_frames` retired, `secure-single-domain` rev 5; §3.5), T (#622), S (#623 — identity proofs required by default; §3.5); the wasmtime 49.0.3 / rustls 0.23.46 advisories (#625).

**Delivered in v2.35.0 (2026-10-17):** K (#638 — policy over history, counted per enforcement point), L (#637 — credentials attached
at egress; its activation-command half *not built* at the cut, since delivered by #644), M (#636 — activation commands confined,
partly: hosts, a live allow-list and OpenShell *not built* at the cut — the first two since delivered by #644), N (#633), O (#634 — `strands-session-mycelium` 0.1.0), P (#635), and the follow-ups to E (the caller
envelope's nonce cache) and Q (the handshake refuses a revoked key's certificate; no TLS resumption); §3.5 and below.

**Delivered after v2.35.0, released in 2.36.0 (merged 2026-10-18):** all four PRs that were in flight or in review
at the cut have landed — M's re-probe follow-up (#641, `3981947c` — a replaced declared path re-resolved rather than
withdrawn; below, under M), R (#643, `ab8ff686` — inference routing as policy; §3.5), the activation egress proxy
(#644, `1c0daa4e` — L's activation-command half and M's hosts and live allow-list; §3.5, rows L and M) and K2 (#642,
`3f21e4a1` — history limits counted across the fleet, a consensus counter and a gossiped tally; §3.5). All are
released in 2.36.0 (cut 2026-10-19) with #646–#651; their upgrade notes are `deprecations.md` §50–§54. Every row K–P is released in 2.35.0; the rows' own
*not built* lists stand. (Q, revocation at every verifier, is delivered — #616, §3.5; S, identity proofs on by default,
is delivered in 2.34.0 — #623, §3.5.)

**Decided 2026-10-17 (the user): the OpenShell backend — skip for now.** Row M's candidate backend (OpenShell's
containers, seccomp and an unprivileged identity, which need Docker) is not built; the native Seatbelt and Landlock
profiles and the activation egress proxy stand in its place. It stays on M's *not built* list.

**Known flake, closed (K2, #642; root-caused 2026-10-19):** `the_mcp_door_counts_into_the_fleet_counter`
(`src/agent/fleet_history_tests.rs`). Four times in CI (at `098f6f3c`, `518283e4` and `2c960486`, and in #646's run 39181781180, a PR that changes nothing
under `src/agent/`) a `/mcp` call
timed out after 30 s in the dispatch, after its preflight admitted it. The instrumentation named the case: the handler
ran, the dispatch was to the gateway node itself (`to_self=true`), and no frames were dropped. The cause is in
`rpc_call_framed` (`src/agent/rpc.rs`), not in the door or #642's seat claim. The caller emitted the request and
*then* registered for its reply in `rpc_pending`. The comment there said that was safe because registration came
before the caller's first yield, which holds only on one thread. `emit_signal` delivers a self-addressed request to the
provider's channel synchronously, so the provider's serve task can run on another worker at once. When it answered
first, the reply interceptor found no pending call and the reply was dropped. Every request-reply call shared this
path, `bulk_call` included. Seen deterministically by the regression `a_reply_sent_before_the_caller_waits_still_reaches_it`,
which holds the caller after its emit until the provider has answered. With a 1 ms pause after the emit, the door test
itself fails with CI's exact message. 800 runs without the pause, in 32 parallel processes, did not reproduce it on
macOS. Fixed by `PendingReply`: register before the emit, remove on drop (a cancelled call no longer leaves its entry).
The instrumentation stays. #647's review, round 1, closed beside it: `bulk_call` has its own regression on the same
hook; a timed-out call is shown to leave nothing registered; a guard removes only its own entry (a nonce no live call
holds, re-drawn on a collision, and a registration id compared on drop); `emit_signal_async` now runs the reply
interceptor as the other two emitters do, so a co-located reply sent through it is claimed rather than lost; and a SWIM
probe dropped mid-flight no longer leaves its `seq` pending.

**Known flake, closed (K2, found and fixed 2026-10-19): "seat decided too late".** Under 16–32 parallel test
processes, about 1 fleet-history run in 50 refused a call `NotEstablished`: *"seat N was decided too late: its lease
ends 5999xx ms from now, less than the 600000 ms window"*. The lease is stamped when the claim's decision envelope is
built, before the first ballot (`src/consensus.rs` `build_carry`). The call is admitted only if the lease still covers a
whole window (`seat_admissible`). So the margin `SEAT_LEASE_MARGIN_MS` is exactly the latency a claim is allowed.

The margin was 2 s, the length of one `CLAIM_PHASE_TIMEOUT`. A claim that lost one ballot to its prepare timeout and won
the next was therefore always refused; every observed shortfall was 27–60 ms.

The margin is now derived from the claim's own bounds: 4 ballots × (2 phases × 2 s + 50 ms jitter) + the 1 s
convergence poll + 2 s of local work, 19 225 ms in all. Only local work past that allowance, or the wall clock stepping
forward, still reaches the refusal, which fails closed.

Why it is sound: a seat admits only while its lease covers a whole window, so two admissions on one seat are at least a
window apart whatever the margin. The count stays at most `count` per window. A longer margin only holds a used seat
longer past its window, which admits fewer, never more. The review of #648 (M1) found that cost large at short
windows: about 5 % of the limit at a one-second window. So the holder now releases the seat one window after
admission, timed on its monotonic clock (`fleet_history::release_after_window`, through
`consensus::release_envelope`). The release path needs no clock agreement, since the holder writes the marker at least
a window after admission. A node reading the lease lapse on its own wall clock is covered for skew of up to about the
margin, so the bound holds, as before, to within the nodes' wall-clock skew. The lease remains the fallback if the holder crashes.

The same review added three changes. The admission check is also made on the monotonic clock (Q1, a backward
wall-clock step). A decision whose lease ended before it was read is refused "too late" at once (L1). A test covers
two lost ballots (L2). Every `admitted(…).is_some()` assertion in `fleet_history_tests.rs` now prints the refusal.
The bare one in `the_gateway_and_the_provider_count_apart` failed in #647's CI with no reason given; under load with the
old margin it failed 2 times in 480 runs, both "decided too late", and 0 times in 480 with the fix. With the release,
`a_seat_is_reclaimed_after_its_window` reads the seat on the node that posts next, since a released seat is seen free
only once the marker arrives.

Restamping the lease at commit was rejected. The stamp is inside the envelope the acceptors agree on, and a later ballot
may have to adopt an earlier ballot's envelope.

Fail-first: `a_claim_that_loses_a_ballot_to_its_timeout_is_admitted`. A hook (`consensus::TEST_SWALLOW_PREPARES`) makes
the peer leave the first prepare unanswered. The test failed with the CI message (*"lease ends 599974 ms from now"*) and
passes with the fix.

**Two more K2 test flakes, closed (2026-10-19). Neither was a product defect.**

`an_abort_after_the_record_keeps_the_permit_counted` failed once in main run 39219310547, with *"the recorded permit
stays counted: []"*. The test waited for *any* journal record of alice's before aborting. A seat claim refused under
load records a decision too, and the old 2 s margin refused every claim that lost a ballot (closed by #648). In that
case the test went on and found nothing counted, because nothing had been admitted.

That mechanism was seen directly. With the margin set back to 2 s and one prepare left unanswered, alice's record is
`indeterminate` ("the fleet-wide count at scope fleet_consensus could not be claimed"). Under 32 parallel processes,
the unmodified test failed 1 in 480 runs with the 2 s margin, and 0 in 480 with the current one. The test now loses one prepare on every run, which pins the
margin. Before the abort it asserts that alice's record is a permit, so a refused claim names itself instead of
reading as `[]`.

`an_aged_tally_entry_is_withdrawn` failed 2 in 160 fleet-history runs under 16 parallel processes, with *"still
inside its window"*. It used a 300 ms window and the node's own clock. A test thread descheduled for more than 300 ms
between the permit and the check saw the entry already aged. A 400 ms pause inserted there reproduces the failure
exactly (`left: 1`, `right: 0`).

The product's boundary is consistent: `counted_in` counts a time `t > now - w`, and `aged` withdraws when every
`t <= now - w`. The test now passes the entry's own instants, so it reads no clock. It checks the exact boundary:
kept at `t + w - 1`, withdrawn at `t + w`. It uses a ten-minute window so that neither the clock nor the node's
withdrawal tick can reach the entry while the test runs. With the same 400 ms pause, the new test passes.

After the fix: 0 failures in 160 fleet-history runs (16 × 10), and 0 in 480 for each test alone.

**Known flake, closed (root-caused 2026-10-19; not K2's):** `a_fast_reassert_does_not_undo_the_shutdown_sweep`
(`src/lib_tests.rs`, #627/#628) failed on `main` at 98a311fc: B kept A's `svc/` key in one round of five. It is not a
regression. Under 24–32 parallel test processes it failed 5 times in 496 runs on `main` and 3 times in 464 on v2.35.0,
keeping `svc/` or `cap/` alike. Nor is it the soft-state gate. A probe on a failing run showed the shutdown flush find
nothing queued (`saw_queue false`), then the signal stop A's writer to B mid-write with an empty queue. The sweep's
tombstone was in the writer's hand, where `flush_outbound_before_shutdown`'s queue check cannot see it.

#650's first fix let the writer finish that batch after the signal. Its independent review found three holes:
- nothing awaited that drain, so a process that exits after `shutdown()` cut the write off;
- the connect arm still broke with a frame in hand;
- a frame between a shard worker's dequeue and its hand-off was still invisible.

The fix that landed counts frames instead (`mycelium-core/src/outbound.rs`, `Unsent`):
- a producer raises the count before it enqueues;
- a shard worker raises it per writer hand-off before releasing its own copy;
- a writer lowers it once the frame is flushed to its socket or dropped by any path, including abort.

The flush waits, bounded at 250 ms, for zero, so delivery precedes the signal and `shutdown()`. The post-signal drain
was removed: it delivered nothing the count does not, and nothing awaited it. The senders are wrapped (`GossipTxs`,
`WriterTx`), so a send that skips the count does not compile (`deprecations.md` §54).

Each regression test was seen failing first:
- `a_frame_a_writer_holds_at_shutdown_still_reaches_the_peer` failed 10/10 on the pre-PR writer;
- `…_is_written_before_shutdown_returns` (A on its own runtime, `shutdown_background()` straight after) failed 10/10
  on the first fix;
- `a_frame_in_a_slow_connect_at_shutdown_still_reaches_the_peer` failed 10/10 on the first fix;
- `a_frame_a_shard_worker_holds_at_shutdown_still_reaches_the_peer` failed 18/20 on the first fix;
- `frames_dropped_to_a_dead_peer_do_not_hold_shutdown` failed with the backoff drop's release removed;
- `an_undeliverable_frame_holds_shutdown_only_for_the_bound` shows the wait stays bounded.

They run in a strict CI step, by name, with no retry, beside `a_busy_pair_returns_its_outbound_count_to_zero` (the
count returns to zero on an idle pair; it failed at `(1212, 1210)` with the shard's release removed). Three of the ten
are the older probabilistic tests of the same contract, so a residual flake there turns `main` red, deliberately.
After the fix, 0 failures in 320 runs of the shutdown tests and in 320 runs of the original test, each at 32 processes
in parallel (PR #650).

The second review's low items, closed in the same PR: an over-release saturates at zero and is counted
(`Unsent::underflows`, `gossip_outbound_count_underflows_total`) instead of wrapping; the flush stops at a deadline
on the monotonic seam rather than after a count of sleeps; the counter is `Relaxed` (the argument is on `Unsent`).
Contention was measured with `benches/throughput.rs` against `main` at 67ef7f90, all within noise: `kv/set` 262/267 ns
on `main` against 242/267 ns, `signal_fanout/handlers/16` 895/885 ns against 512/872 ns, and a temporary eight-thread
`kv().set` bench 5.73/5.78/5.91 ms on `main` against 5.72/5.59/5.66 ms. So the counter is not striped.
The test pauses were cut to 30 ms when the flush got a real deadline: with counted sleeps a loaded runtime overslept
the bound, and with the deadline a 100 ms pause under 32 parallel processes reached it (47 failures in 320 runs, each
a shutdown of 250 ms or more). At 30 ms the four were re-run on the first fix (10/10, 10/10, 9/10 fail) and the
writer test on the pre-PR writer (10/10 fail), then 0 failures in 320 runs of all ten under the same load.

**Known flake, closed (K2, 2026-10-20): a product leak, not a test race.** `residue_is_collected_and_a_decision_does_not_read_it`
failed on #654's CI (run 39352060488) with *"sys/ae-tally/…/c/…/… collected"*: one departed id's tally entry survived
the collection pass, its heartbeat gone. `collect_residue` dated a non-peer by its heartbeat and skipped a node with
none (`let Some(hb) = … else { continue }`), so an entry that reached the collector after its node's heartbeat was
collected was never collected: in the store and the scope roster for ever. A probe on failing runs showed the
mechanism each time: the node's own collector tick collected an id with one key — the heartbeat, planted a moment
before its entry — and the test's pass then found that id with one key and no heartbeat, and skipped it. In
production the same shape arises when an entry arrives by anti-entropy or gossip after the heartbeat's collection.
The fix dates such an entry by its own times: collected once every one is past its window plus the staleness and
clock-drift bounds (the heartbeat horizon's margin); an unreadable key — an entry, or a heartbeat that cannot be read —
goes once no entry of the node could still count (the PR's adversarial review, finding 2: kept, it held the node's
roster row for ever). Fail-first:
`an_entry_outliving_its_collected_heartbeat_is_collected` (plants a heartbeat alone, collects it, then plants its
entries) failed on the unfixed collector and passes with the fix. Under 32 parallel processes the original test failed
7 in 6 400 runs before the fix and 0 in 7 680 after; the `agent::fleet_history` module 90 of 90 under 6 (#656).

**Closed in #656 (its adversarial review, finding 1, predating it): a member's entries without its heartbeat read as
zero.** `tally_state_counted`'s non-peer loop skipped a non-peer it held entries for but no readable heartbeat — neither
counted nor unknown — so a reader receiving a crashed member's entries before its heartbeat (restarted without
persistence, catching up by anti-entropy) under-counted, failing open, against the row's "a member without one is
unknown coverage". Now a verified member's entry for the counter, inside the window plus the staleness and drift bounds
or unreadable, is unknown coverage naming the node; a fabricated id is ignored (`verified_member`, as since round 4);
without `[tls]` any such node is unknown. The bound is the collector's (`collect_residue` dates the same entry by the
same margin), so a node stops being consulted when its orphaned entry is collected — exactly so when the writer's
window is the counter's, as `publish_permit` writes it; an entry written under a shorter window for the same counter
id is collected earlier. Fail-first:
`a_members_entries_without_its_heartbeat_are_unknown_coverage` failed on the unfixed reader (*"a member's entry without
its heartbeat is not counted as zero"*), and its fabricated-id half failed with the membership check removed; the
extended `without_tls_a_non_peers_absence_is_not_established` failed on the unfixed reader. `deprecations.md` §56.

**Closed in #656 (its second review, 2026-10-20; four items, each with a test seen failing first).**
1. *A forged time held a counter for ever.* Tally keys are unsigned; a time past now + `max_clock_drift_ms`
   (`t: [u64::MAX]`) never aged — counted as a permit for ever, kept by its owner's `publish_permit`, and, under a
   heartbeat-less node, `Indeterminate` and a roster row for ever. Now it dates nothing: the reader reads such an entry
   as unreadable (`counted_in`), the owner drops such times (`publish_permit`) and does not wait for them (`aged`), the
   collector dates an entry by its honest times so one holding nothing else is collected **at once** — as the owner's
   own withdrawal takes an unreadable entry; waiting a margin would wait on a time that is not a time. A heartbeat
   from the future is no heartbeat (reader and collector). `a_forged_future_time_dates_nothing` failed on 13aaf897
   (*"a forged time is not counted as a permit"*); dropping the collector's future-heartbeat filter fails it
   (*"and it is collected"*).
2. *"Exactly" qualified:* the reader's and the collector's bounds agree when the writer's window is the counter's
   (CHANGELOG, `deprecations.md` §56, guide 20, this section).
3. *The heartbeat path's root:* `collect_residue` takes each entry by its own times and the heartbeat last — once
   none of the node's entries here is live and its `as_of` is past `MAX_FLEET_WINDOW_MS` plus both bounds, since a
   collector cannot see the windows of entries held only elsewhere. Cost: a departed node's heartbeat stays up to
   24 hours plus the bounds (one key per node). `a_collector_without_a_members_entry_keeps_its_heartbeat` failed on
   13aaf897 (*"the heartbeat stays"*). Three tests that waited on the old early removal now collect as of a time past
   every window (`past_every_window`); the returning-node test collects once `a` has been silent past the staleness
   and drift bounds, the dwell its restart was written against (an immediate restart was not re-admitted as `b`'s peer
   while the test's hand-removed peer entry left `b`'s old connection standing — a test artefact, measured: 3/3
   failed without the dwell, passing with it).
4. *Reader tests that survived mutation:* the extended `without_tls_a_non_peers_absence_is_not_established` now fails
   with `.unwrap_or(true)` → `false` (*"an unreadable entry without a heartbeat is unknown"*) and with the horizon
   replaced by `c.window_ms` (*"an entry between the window and the horizon is still pending"*). (This round also
   collected an unreadable entry at once; round 2 reverted that — it fails closed, below.)

**Closed in #656 (its second review, round 2, 2026-10-20; each with a test seen failing first or a mutation it kills).**
1. *A forged time in a live member's entry:* the owner's `withdraw_aged_entries`, under the tally lock, rewrites its
   own entries without forged times and withdraws one with nothing honest left. A forged `t: [now, u64::MAX]` in a live
   peer's entry now holds its counter `Indeterminate` for one tick (a third of `control_max_staleness_ms`) plus
   propagation, not up to its window. `a_forged_time_in_a_live_members_entry_is_scrubbed_by_its_owner` failed on
   e3b69e0b (*"the owner scrubs the forged time"*). Not closed, stated: forged times inside the window (honest-looking)
   inflate a count — the unsigned-entries limit (K2's *not built*).
2. *Unreadable entries fail closed again:* kept until their node's heartbeat goes (or, with none, until nothing of the
   node is live) — a count that cannot be read is not zero, and an older collector must not erase a newer node's
   entries in a format it does not know. `an_entry_outliving_its_collected_heartbeat_is_collected` failed on e3b69e0b
   (*"an unreadable entry is kept while its node has a live one"*); it now also shows one kept beside a current
   heartbeat and going with it.
3. *The linger's cost:* a departed node's heartbeat stays up to 24 hours plus the bounds — one key per node, and about
   one extra KV read per tally decision for each node id that departed in that time (read, found past the counter's
   horizon, skipped). Bounded by the departures in a day.
4. *Mutations killed:* `publish_permit` keeping forged times (*"the forged time is dropped by the publish"*), `aged`
   waiting on them (*"a forged time does not keep an entry from ageing"*), the reader's future-heartbeat filter with a
   **verified** non-peer (*"a member with a heartbeat from the future is not counted on it"*), and `!live` in the
   heartbeat rule (*"a heartbeat is kept while an entry of its node is live"* — a collector holding an entry newer than
   its heartbeat; the comment at the rule says when `!live` is implied and when it is not).

**Known flake, closed (row M's egress proxy, #644 round 6; 2026-10-20): a test race, not a cap violation.**
`a_flood_on_one_proxy_leaves_every_other_proxy_its_share` (`mycelium-wasm-host/src/activation_egress_tests.rs`)
failed once in CI's macOS confinement job (run 39392016584 on `3a7d5042`): *"A holds no more than its share: 8"*. The
assertion read `FdBudget::used()` — the whole budget, A's and B's — straight after both commands were answered. A
socket is counted until it is closed: B's served connection holds its `OpenSlot` until its connection task ends,
after hyper has sent the answer and the FIN, and an upstream `BudgetSlot` is dropped by the body-relay task after its
last chunk. So the client can see its answer while one of those is still held — a descriptor really open, correctly
counted. Probed: in 200 runs at 16–20 parallel processes (120 of them beside CPU load), one sample read `used=8 a_held=6 b_held=2 b_open=1` (B's
connection not yet closed) and none had A past 6. A cannot over-take: `Share::try_take` checks `held < limit` and
`used < cap` each in one `fetch_update` (`mycelium-wasm-host/src/activation_egress.rs:352-361`), and the test's two
proxies join before any connection. Seen deterministically by holding an answered connection open 300 ms before
close: the old assertion fails with CI's exact message at `:535`. The test now samples A's `held` for the whole run
(at most its share, 8), asserts A's accepted sockets at most 6 and the whole budget at most 7 at the one moment with
nothing in flight (the flood settled, before either command), and waits up to 5 s for the closing sockets before the
same bound at the end, and for A to hold only accepted sockets (its command's upstream slot given back — #657's
review, Q1: a leaked upstream slot left `used` at 7). It passes with the 300 ms hold, fails with A's accept limit
raised by one, the reserve removed or the upstream slot leaked, and passed 200 of 200 under load (macOS) and 10 of 10 in a `rust:1.96` container.

**Found beside it, open (not the flake's cause): a proxy that joins after another has taken its share gets less than
its own.** A share is the budget over the proxies joined *now*, and descriptors already held are not given back when
it shrinks. With a budget of 16, a lone proxy may hold 12 accepted sockets; a second that joins then has a share of 8
but finds only 4 descriptors in the budget, and none for its upstream reserve (probed: `a=12 b_accept=4
b_upstream=0`). Bounded in time — the flood's sockets are released at their pre-auth and peer-read deadlines — but
a later activation's command can be refused `fd_budget` meanwhile. Not built: holding back, per joined proxy, the
descriptors its share needs.

**Known flake, closed (R7, #722, fixed by #727, 2026-11-07): a product window, shown sufficient by a plant.**
`agent::bulk::tests::a_bulk_call_completes_between_two_plaintext_gateways` failed once on CI run 42371240189 (job
128411960663, the strict `compliance,a2a` lib run, 1704 tests in parallel) with `Err(Timeout)`, and passed on isolated
retry. `bulk_serve` (`src/agent/service_handle.rs`) spawned `bulk_serve_task`, which registered its `invoke.bulk`
receiver as its first act — so until the runtime first ran that task, a ticket reaching the node found no receiver
and `deliver_to_handlers` dropped it. A ticket is sent once, so the caller waited out its 10 s. The test calls
`bulk_call` straight after `bulk_serve` returns, and any peer that calls as soon as it learns of a provider meets the
same window. **What is shown and what is not:** CI's log does not show the ticket arriving before the task ran — the
run records no tracing for it. The window is shown to be *sufficient* for CI's failure, not observed causing it: not
reproduced unplanted (0 in 240 runs of the test at 24 parallel processes on macOS); with a 300 ms
`std::thread::sleep` planted ahead of the old registration, both pair tests (plaintext and TLS) fail with CI's exact
`Err(Timeout)`, and with the same plant on the fixed code (the sleep at the task's start, after registration) both
pass. Fixed by registering the receiver in `bulk_serve` before the spawn (`bulk_serve_rx`). The regression
`a_ticket_sent_as_soon_as_bulk_serve_returns_is_served` (current-thread runtime, a self-call, so the spawned task
cannot run first) failed on the unfixed code.

Enumerated (`grep` for `signal_handlers.register*`, `rpc_rx` and `signal_rx` in `src/`, `mycelium-core/src/`,
`mycelium-*/src/`, `examples/` and every `tests/`), and fixed the same way — each receiver now registered before its
task is spawned **and before the capability that names it is advertised**:
- the LLM dispatch loop (`spawn_llm_dispatch_loop`), which registered inside the task it spawned, after
  `register_prompt_skill` had already handed the skill's ad to its persist task. The receiver is registered before the
  spawn, and the ad is now the last of the registration's steps. Two regressions, each seen failing first:
  `the_llm_invoke_receiver_exists_when_a_prompt_skill_is_registered` (a `register_client` probe, refused exactly when
  an in-process receiver serves the kind) and `the_llm_invoke_receiver_exists_before_the_skill_is_advertised` (the same
  probe from a test-only hook run as the ad is handed off, `capability_handle::on_advertise`; `[false]` on the old order);
- the `sys.explain` responder (`run_explain_responder`), which registered inside a task `start()` spawned: probe
  regression `the_explain_receiver_exists_when_start_returns`, seen failing first;
- `mycelium-guardrails`' `guarded_rpc_serve`: self-call regression
  `a_call_made_as_soon_as_guarded_rpc_serve_returns_is_served`, which timed out on the unfixed code;
- `mycelium-wiki`'s curator (`become_curator`): the store-access broker's and bulk-ingest responder's receivers are
  registered before the curator ad. **No regression test**: the curatorship is reached only through an election, which
  yields, so a test cannot hold the window open without a plant;
- the `skillrunner` binary: `skill.invoke` is registered before the skill is advertised and handed to
  `SkillRunner::run` (it registered inside `run()`, after the ad). No regression test (a binary);
- `examples/three_node_demo.rs`'s `echo-scatter` responder, the one such site in `examples/` or any `tests/`;
- three lib-test responders (`scatter.rs`, `rpc.rs` ×2).

Every other site registers before it spawns, or inside the function that awaits the receiver. After the fix, 0 in 240
runs of the whole `agent::bulk` module at 24 parallel processes.

**Known flake, closed (2026-11-20): a test client, not the gateway.** `agent::http::substrate_kind_tests::an_ordinary_kind_passes_every_door`
— *"/gateway/signal/emit [secret] gave no response for `repair.request` in 20s"* on PR #812's CI (run 44752877045, attempt
2, the strict `compliance,a2a` lib line; it was the only occurrence in the 45 failed CI runs searched). Reproduced: 17 of
200 runs under load (40 parallel, 12 spinning cores), 14 of them a send door — `signal/emit`, `mailbox/deliver`,
`overlay/emit_reliable` — answering nothing, for no particular kind or token. The request never reached the gateway: a
counter in its auth layer read one request fewer than the test sent, and the gateway's per-connection byte counts showed
no connection holding it. The test's one pooled `reqwest` client holds event streams open and sends beside them; its
pool trace showed, once in each failing run and in none of 2 407 passing batches, a connection put back in the pool
before the request it had been taken for was answered — so a later request was handed a connection carrying a stream.
With the pool off (`pool_max_idle_per_host(0)`, the module's `door_client`) 0 of 200 failed under the same load. No
timeout, sleep or retry changed. `the_door_client_keeps_no_connection_between_requests` pins the client: seen failing
first with the pool on (*"1 connection(s) still open"*). **Not fixed, the same hazard (rule 1):** the hazard is a stream
**held open** while the test sends on the same pooled client. `grep -ln "reqwest::Client" src mycelium-*/tests tests`
crossed with the streaming routes finds these that do so: `http/http_tests.rs`, `lib_tests.rs`, `http/schedule_run_tests.rs`,
`call_admission_tests.rs`, `http/log_read_tests.rs`, `fleet_history_tests.rs`, `http/grant_tests.rs`,
`hosted_capability_door_tests.rs`, `http/kv_read_tests.rs`, `tests/exposure_doors.rs`, and the tuple-space and
reason companions' `tests/gateway.rs`; none is a recorded flake. Checked and not affected (#817's review), because each
reads a stream to its end before the next request: `client_sig_tests.rs`, `http/ae_seam_tests.rs`,
`gateway_caller_tests.rs`, `http/marker_race_tests.rs`, `llm_door_tests.rs`, `oidc_exchange_tests.rs`, the in-module
tests of `a2a.rs`, and `capability_config.rs`. Whether the re-pooling is `hyper-util`'s defect
(0.1.20) is not established; no product code holds a stream on a pooled client.

**Known flake, closed (2026-11-20): the `governed-call` scaffold waited for one side.** The Scaffold job's
`governed-call` run ended *"Error: Timeout"* 8 s after starting (PR #812, run 44752877045, attempt 1, job 136344972540);
attempt 2 passed. `templates/governed-call/src/main.rs` waited for `b.connected_peers()` — B's own writer to A, which
exists before A has heard of B — and then made B's 5 s `rpc_call` to A. A has no bootstrap peers, so its reply goes only
to a peer in its own table (`src/agent/tasks.rs`, the gossip shard's dispatch: no targets, the frame is dropped). In the
plant below A's table was empty when B called and held B before B's 5 s were up, and the call still timed out: a reply
dropped this way is not sent again — the shape of O2 (`identity-and-lifecycle.md` §9), here on a first meeting rather
than a restart. The product gap behind it, closed 2026-12-26 (A holds the reply up to 10 s for a route), is [what-is-proven.md, *a reply to a caller the provider has not yet learned*](../operations/what-is-proven.md#reply-to-unlearned-caller-is-dropped);
the template's two-sided wait works around it in one process, not across two. Not reproduced as CI saw it (60 runs under 24 spinning cores and 12 under disk-write load, all
green; A learned B within ~10 ms of B's first connection). Shown by a plant: with SWIM off on A, so that A learns B only
from B's first ping, the shipped wait failed 9 of 9 with the same *"Error: Timeout"*, and the new wait — both nodes list
the other, bounded at 30 s — passed 13 of 14 (the fourteenth, the first run of a fresh binary, was killed by its 40 s
watchdog; it is not explained). A scaffold made by 2.40.0 keeps the old wait (CHANGELOG). **Not the same cause as**
`mycelium-wasm-host` `stem_compliance::a_compliance_stem_starts_with_a_token_table_and_attaches_its_authority` (*"the
stem's gateway never answered"* at its 60 s deadline, once locally on PR #815, 2 s alone): that test is a fixed-time
wait for a separate debug process to start. Its stderr pipe, unread until exit, is not what holds it — the stem writes
nothing to stderr — and a debug stem on this machine took about 5.4 s from launch to its gateway, 3.6 s of it before
`[authority]` attached, so a 60 s miss is a tenfold slowdown under load. Open, not investigated further.

**Known hang, closed (2026-11-21): a product livelock, a waiter and a running fold.**
`agent::succession_tests::an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget` (I2 PR 2b-1, #812) started and
never finished, so the `Test` job ran to the six-hour limit, twice: `main` at 7e9486f7 (job 136652193426) and PR #820
(run 44855899111, job 136697921560), both in the second lib binary, the line with `provisional-consent-grade` and
`provisional-ca-generation` (the test is gated on the latter); `main` at 9d6ae084 passed. Not the compaction and not
#816. The test's `refold` helper, like `GossipAgent::change_roots`, waited for a fold of its own with
`while !revocation::refresh_now(ctx) { yield }`, and `refresh_now` answered `true` only when **that call** ran the fold.
When the identity watcher's fold (woken by the test's record put) took `running` first, every retry set `again`, the
watcher's fold re-ran on each pass and never released `running`, and the waiter never ran one: a livelock, ended only
if the waiter's thread is descheduled for a whole fold, which an idle runner never does. Shown deterministically:
`agent::revocation::tests::a_waiter_is_answered_by_a_fold_another_thread_is_running` slows the fold with a plant (20 ms)
and waits on another thread; with the old waiter it failed with 382 folds run in 10 s and neither thread returned.
The full test as shipped did not hang here in 560 runs (200 with 8 parallel and 6 spinning cores, 360 with 24 and 12):
on this machine the test's thread wins the race to the fold after its put. With a 2 ms sleep planted between the put
and `refold` (the test's thread descheduled, as a loaded runner does), the shipped code stalled in 4 of 4 parallel runs
(36–45 s, where a run takes 5 s) and one lone run spun at 199% CPU for 4 min 49 s until killed. `sample` of it: the
test's main thread in `succession_tests::refold` → `cthread_yield`, a `tokio-rt-worker` in
`start_identity_watcher` → `revocation::refresh` → `refresh_now` → `refresh_once`, and nothing else running — the CI
shape (the cancelled jobs' last line is the test's *"has been running for over 60 seconds"*). The fixed code under the
same plant: 40 of 40 runs (4 parallel) passed in 3–5 s. Fixed: a waiter takes a ticket
(`revocation::fold_ticket`) and `refresh_answers` is `true` once a fold that read the ticket at its start ran to the end,
whichever thread ran it; the running fold re-runs for it a bounded number of times (at most three in the test). Bounds added (`src/agent/succession_tests.rs`):
`refold` fails after 30 s, and every `anchors_durable_for` wait there goes through `durable_for` / `all_durable`, a
30 s `tokio::time::timeout`. **Siblings (rule 1):** `grep -rn "\.swap(true" src mycelium-core/src mycelium-*/src` for
single-flight flags, and `grep -rn -B2 "yield_now()" src mycelium-core/src | grep "while !"` for waiters that retry:
`client_cert::refresh` has the same `running` / `again` pair, and no caller retried it (one call each), so no
livelock — but `change_roots` called it once while documenting that the client marks are re-judged, so a client fold
already running made it return before they were (#822's review, C; it now waits on a client ticket);
`Compaction::spawned` (the budget's compaction) was reset on every return of `compact` — it stayed set if `compact`
panicked or the task was dropped at a runtime's shutdown (harmless: the ledger is per agent), and a drop guard now
clears it on every exit; the other flags (`call_issuer`'s collector and watcher, `capability_handle`'s registry,
`llm_dispatch_spawned`, `a2a_mounted`, the tuple space's metrics writer, the wiki sink's push) are spawn-once, with no
waiter. The only retrying waiters were the two in `change_roots` and the test's `refold`, all three moved to tickets.
**#822's review found three more of the family, fixed in the PR.** (A) Nothing tested that a fold cut short by a
change of roots answers no ticket: `a_fold_cut_short_by_a_change_of_roots_answers_no_ticket` (a narrowing planted in
the first fold's merge) and `tickets_are_answered_under_a_busy_fold_and_changing_roots` (six waiters, 150 tickets
each, a continuous folder, the roots re-activated every 15 ms), which catches a fold that reads its ticket late. *(Note,
2026-11-28: from #822 that test hung about one CI run in eleven. A waiter that held the fold kept folding for the
continuous folder and never returned to its answered ticket; a ticketed holder now hands the run on once answered,
`SingleFlight::run_for`, wiki `lock-free-and-atomics`.)*
(B) A lost request, released in 2.40.0, in both folds: a call tried `running` and then set `again`; between the two
the holder could release `running`, find `again` clear and return, and the request waited for the next trigger (60 s
or more). Both folds now share `src/agent/single_flight.rs`: ask first, then try `running`; release `running`, then
read `again`; `SeqCst` on that two-variable handshake; a guard clears `running` on every exit, a panic included.
`single_flight::tests::a_request_made_while_a_run_ends_is_run` plants the window. (D) Tests that called `refresh` or
`client_cert::refresh` once and then read the result (`lib_tests.rs` ×4, `client_grant_tests.rs`, `client_cert_tests.rs`
×3, `consent_decision_tests.rs`) could read before any fold had run while the watcher's fold held `running`. They now
use `refresh_through_for_test`, a bounded ticket wait. **The confirm round added two.** The holder's half of the
handshake (re-reading `again` after releasing `running`) had no test: a mutant without it passed every test.
`a_request_that_finds_the_run_held_as_it_ends_is_run_by_the_holder` plants a second call between the holder's last
pass and its release, and was seen failing first on that mutant. And `revoke_key` folded once after writing the
record, so with a fold already running, the revoked key stayed trusted on this node until that fold ended. It now
waits on a ticket (`refresh_through`); `a_revocation_is_in_force_here_when_revoke_returns_while_another_fold_runs`.
In `revocation.rs`'s own tests the `anchors_durable_for` waits behind a planted hold were already bounded
(`tokio::time::timeout`); the rest wait on an unplanted append, which settles within the journal's 5 s `ACK_TIMEOUT`
(`SettleAppend` settles it on every exit), and none of them retries a fold.

**Known flake, closed (2026-11-23): a counter read before its pass had added to it, a test race.**
`agent::call_soak_tests::a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` (#816, the I4 soak)
— *"two records a call were collected: 1979 (the gateway held 1499 at the last collection)"*, on PR #830's CI (run
45077884612, job 137379118818, the strict `compliance,a2a,provisional-consent-grade,provisional-ca-generation` lib
line); its retry passed. The branch changed no Rust. `call_issuer::collect` adds what it deleted to
`call_records_collected` once, when the pass ends, and the node's own collector runs the same pass each minute on
another task; the soak read the counter straight after its own pass. The run's figures add up to exactly that: the
1 000/1 000 line had the gateway holding 1 520 `call/` records, so earlier passes had counted 480; 21 more were gone
when the soak's pass began (1 499 held), and the soak's pass deleted and counted those 1 499 — 480 + 1 499 = 1 979,
the 21 deleted by a minute pass that had not yet added its count. Nothing was lost: the KV assertion just before it
(`call_keys() == 0`) held. On a runner where the soak takes 100 s the first minute pass falls inside it, and a later one
can overlap the soak's own; here the soak takes 17 s and none did. Fixed in the test: the KV is still asserted at once,
and the counter is asserted as the promise — every record collected is counted once its pass has ended — by waiting
for it (bounded at 60 s) instead of reading it once; the failure message gives the count before the soak's pass and
that pass's own. Seen failing first with a plant (the collector's interval at 1 s and a pass's count added 5 s late,
from a task of its own): the old read, run with the new message, failed — *"1240 (before the last collection 1240, the gateway holding 0 …)"*;
the fixed test under the same plant passed (2 000 counted). **Rule 1:**
`grep -rn "call_records_collected\|grant_records_collected" src` — the soak is the only test that reads either; the
node's status route (`http/node.rs`) reports them as running totals.

**Seen beside it, the same test, not this race (open; a product finding already recorded).** The same test failed
twice more on 2026-11-22 at bound 1 — *"outside bound 1 (2358 ms … against F = 2000 ms): call 661 (A2a) … revocation
signed +3 ms, stop asked at the provider +2342 ms"* (run 45056106389, job 137311572579) and *"(2819 ms …): call 643
(A2a) … revocation signed +9 ms, stop asked at the provider +2828 ms"* (#828, run 45079033934, job 137382736706), each
passing on retry. Both at batches 640 and 660, where on runners this slow the gateway's first collector pass falls (each run passed 400 calls at 42–43 s; on
#830's run, which got further, no `call/` record was collected by 400 calls and 480 by 800, at 85 s); the gateway signed the revocation in
milliseconds and the provider was asked to stop 2.3–2.8 s later, with no transport drop. That is the open finding of
[what-is-proven.md, *a cancel reaches the provider without waiting its turn*](../operations/what-is-proven.md#call-cancel-behind-collector):
a cancel-forward travels on the gateway's gossip connection behind what was sent before it — here the collector's
tombstones, each signed and verified — and its sibling there, the collector's own cost: a synchronous pass on a runtime
worker. Measured here (debug, Apple M2 Max, the soak with the collector's interval planted at 10 s, 4 000 calls): a pass
deleting 760–1 742 records took 1.1–1.6 s on one worker, and bound 1 held (8 ms max) — this machine does not reach the
CI runner's slowdown, so it was not reproduced. Not fixed here; bound 1 is the soak's promise and is not relaxed.

**Root-caused and fixed (2026-11-29): the collector's pass, not the connection's order.** Four more CI failures of the
same shape on 2026-11-29 (4 runs of about 9; calls 563, 601, 835, 589 at 2.1–3.2 s; every one 66–70 s into the soak,
transport drops 0). Probed on the soak at 6 000 calls (debug, Apple M2 Max), a pass deleting 3 880 records ran 3.4 s on
one worker with no await; ten forwards sent 2.7 s into it reached the provider's `rpc_rx` **2 ms after the pass ended**,
their 500 ms re-sends with them: the forwards' arrival at the provider waited for the pass to end, not the tombstones queued on the connection (every other forward
sent during the pass arrived within ~30 ms). Which task on the held worker they waited behind is not established. `call_issuer::collect` is now async and yields every
64 terms; with it, every forward sent during a pass arrived promptly and bound 1's maximum in that run fell from 95 to
25 ms. Test: `a_collection_pass_yields_to_the_runtime_while_it_deletes_a_backlog`, seen failing first with the yield
planted out. Bound 1 is unchanged. The sibling, fixed in the same PR: the re-assertion's two walks, its queue drain and
its fallback after an overflow, re-signed one held term per key with no yield, and now yield every 64 terms
(`call_issuer::start_reassertion`; `the_reassertion_yields_to_the_runtime_while_it_drains_its_queue`,
`…_when_it_falls_back_to_every_held_call`). The pass also no longer deletes blind: each delete is held to the stamp it
read (`a_value_written_at_a_collected_key_during_the_pass_is_left_alone`). A known limit, not changed:
`ExecutionAuthority::sweep`'s synchronous reclaim, about 89 ms at the caps, which `begin_revoke` and the provider's
`answer` also run inline.

**Known flake, closed (#951, 2026-12-10): a model expectation wrong in one interleaving, not a product defect.**
`consensus_vote_cost_tests::vote_sends_in_a_full_mesh_are_the_models` (#916, #874 PR 2) failed at
*"the proposer's own listener votes both forms"* with `own_votes` short by exactly one ballot's two frames:
- on `main` 1d718dcc (run 48491484013, the `tls,metrics,a2a,llm,…` lib line), g=7 individual, 12 of 14;
- run 48392206376 (branch design-platform-sketch), g=3 individual, 4 of 6;
- PR #950's run 48509291704 (the strict compliance line, which failed the job), g=3 individual, 4 of 6.

Each retry passed. Reproduced locally (debug, Apple M2 Max, four `cargo test` loops at once with three CPU burners each,
other work keeping the load average at 40–170): **6 failures in 58 runs**. Five were in the `group` arm, g=3 and g=7,
and one at g=7 individual.

The cause: the proposer counts itself (`voters.insert(self…)`), commits on `⌊g/2⌋` remote votes and records the
decided floor (`record_decided`) before `group_propose` returns. Its own listener answers the same `PROPOSE` from its
queue. When the queue runs behind the remote votes, `claim` refuses (`ballot > floor`), and the listener sends a
`PromiseTerm` and a `Nack` to itself, no vote. A refusal at the decided ballot is the floor's rule. The decision is not
affected, so nothing in the product changes. The test's settle also never waited for the proposer's own answer, so a
late own vote could fall outside the snapshot.

Fixed in the test. The settle waits for the proposer's own answer, both vote forms or the `Nack`, and for every
answer already begun to be whole (`answers`, `answer`). The own answer is counted on the proposer's node, so no
transport loss can withhold it. The model pins that the proposer's own listener votes both forms unless it refused at the
decided ballot. A refusal at any other ballot is no answer (#954's review). Across the run's 30 ballots the own listener
may refuse on at most 5 (`assert_own_votes_carried`; p ≈ 0.0062 a ballot under load gives P(≥ 6) ≈ 3e-8). Under heavy load (156 runs, load average 61–144) the
measured maximum was 2 of 30, and 129 runs had none. A listener held on every ballot (the review's mutation) refuses on all 30 and fails here. The remote-vote floor is
the old `votes ≥ 2(⌊g/2⌋ + 1)` less the own two frames, so it is not loosened.

A first version also waited for every member's answer and pinned `votes / 2 + refusals = g`. In 200 runs it failed 5
times, all *"the votes never settled"* during a load spike (load average about 200). Each time a frame had been sent and
was never delivered, or delivered without being relayed. Waiting for late remote answers let those losses into the
snapshot, so that version was dropped.

Fail-first: a test-only hook, `consensus::hold_proposals` (a guard that releases on drop, with a `reached` count), holds a listener before its claim until the proposal
ends. `a_proposers_own_listener_that_hears_its_proposal_after_the_decision_refuses_it` failed on the old assertions
with CI's message: *"g=3 group: the proposer's own listener votes both forms … own_votes: 1.33"*, left 1.33, right 2.0. It passes on the fix.

After the fix, the same loop (four loops of 50, three burners each; load average 11–174, median 91) gave **199 of 200
passing and no own-vote failure**. The one failure is the residual below.

After #954's review round 1, with the aggregate pin and refusals counted only at the decided ballot, the loop ran four
loops of 40 with three burners each (load average 61–144). There was no own-vote failure and no aggregate failure in
160 runs. 4 runs failed with the residual below.

**Residual, open (#953): a vote frame lost on the way under load.** The one failure was *"the votes never settled"* at
g=7 `group`, with no frame dropped by a writer (`dropped_frames`, `frames_fate_unknown` both 0). The proposer's own
`bound` and `legacy` frames for one ballot were delivered at all six other members, but one of them did not relay
them: 6 shard entries of 7, 31 sends of 36. It is not a relay refused by a full gossip shard: two more
`group` cases in round 1's loop showed `SignalDropDoor::ForwardFull` at 0. Which door skips the relay is not yet
known. Either way, the frame is lost on the way, which the model's exact counts leave out.
The settle's message now names the frames lost on each door. A diagnostic loop (six burners a loop) then caught the
`individual` form: one voter's two frames were handed to its writer and never delivered, with 14 frames dropped by
writers over the case (`dropped_frames`: reconnect backoff, failed connect or eviction, #867/#868). The original
settle has the same exposure for every frame emitted before its snapshot; it was not seen in the 58 baseline runs.

**#953 (2026-12-11): the uncounted doors are counted; the `group` mode is not yet attributed.** Enumerating every door
between a received frame and a writer queue found five that only logged, now counted: a relay into a stopped shard
(`forward_closed`), a received write's forward its shard refuses (`dropped_frames`), and three in the shard worker — no
writer for a peer on the first lookup or the respawn, and a respawned writer closed at once (`dropped_frames`). It also
found a non-loss that fits the symptom exactly: a signal that reaches a member first with its hop budget spent (TTL ≤
1, a four-hop path beating the direct ones under load) is delivered there and relayed to no one, and both of a ballot's
frames take the same route. That is counted apart (`relays_hops_spent`). The settle's never-settled message now names
all of them (dropped, fate unknown, full shard, stopped shard, hops spent), so the next `group` failure names its door.
If it is hops spent, the model's full-mesh shard count, not the product, is what needs changing.

**Rule 1:** `grep -rn "proposer_heard\|own listener\|own_votes" src/*_tests.rs`. `Nodes::proposer_heard`
(`consensus_votes_to_proposer_tests.rs`: five tests each call it once, plus the new sixth) waited for both vote forms from members the quorum did not need.
Those members can refuse the same way, once the gossiped `consensus/decided/` key reaches them first. It now waits for
an answer and returns the voters. `a_member_that_hears_the_proposal_after_the_decision_refuses_it_and_is_not_waited_for`
failed first on the old wait: *"node 0 did not admit both vote forms from each of [1, 2]"*, with only node 1's two admitted. The relay test now holds B, so A's relayed vote is the one the quorum
needs. Without the hold, A was the member most likely to refuse, which would have left its scope check vacuous.

**Known flake, closed (#952, 2026-12-10): the control lane's connect ran inside bound 1, a product defect.**
`agent::call_cancel_tests::under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`
(§9 O13's flood test, B1's T1b) — *"the provider's stop came 2.47 s after `cancel_call` began, outside bound 1 (F =
2000 ms), behind 6630 Mints (the cancel's task first ran 1.60 s after its spawn, not counted; …)"* on PR #950's CI (run
48509291704, the strict `compliance,a2a` line); on main 46968426836 (2.03 s), 46951604858 (2.32 s), 46795887362
(2.20 s), 46431141753 — about 4 of the 58 main CI runs from 2026-11-30 to 2026-12-10. (fix-917's 47720830057, 12.8 s,
was #868's SWIM `Dead`, closed by §9 O15.) **The counted interval, attributed:** the gateway's lane to the provider
opened with the cancel's own frame, so its TCP dial and mTLS handshake ran inside bound 1 on a runtime saturated by
the gateway's own mints, each await of the handshake waiting its turn behind thousands of ready tasks. The test's own
`B1 T1b` line on run 48509291704: `lanes open 0` at the round's call, `connect 2317 ms` in a 2 467 ms stop. Probed
locally (stamps at the revoke, the forward task's and the attempt's first polls, the emit, the lane writer's spawn,
dial, handshake and frame, the provider's receipt and sweep; debug, Apple M2 Max, load average up to 129 with the
full compliance suite beside it; 165 asserted rounds, none failing, the longest stop 1 729 ms): the forward task, its
attempt and the lane writer each ran within 1 ms of the revoke (a task spawned from a worker takes its LIFO slot), and
in every round that opened the lane the stop came 18 ms p50, 117 ms max after the lane's handshake completed — the
1 729 ms stop had a 1 713 ms connect. One round that found the lane open stopped in 32.6 ms behind 5 808 mints, its
cancel's task first polled 644 ms late. So the spawns, the revoke write and the provider's side were not the cost; the
lane's connect was, and nothing requires it to happen at the cancel. **Fixed in the product:** the gateway opens the
lane when it dispatches a cancellable (minted) call (`ControlLane::warm`, called in `gateway_caller.rs` after
`cancelled_before_sent`). As revised by #955's review round 1 (the maintainer's decision: *a warm-up never occupies
the lane's queue and never races the call it precedes*): only beside a connected data writer to the provider, and only
where no lane writer is live, it spawns the lane writer flagged to connect at once — nothing queued, nothing counted —
and the lane's first frame is an empty `StateResponse` (`deprecations.md` §209). Test: `a_cancel_does_not_wait_for_its_lanes_connect`
(`call_cancel_lane_tests.rs`; the lane's connect held unless it began before the cancel, the data writer held, the
stop asserted inside *F* of `cancel_call`'s entry), seen failing first with the dispatch's `warm` removed — *"LATE: the
call still ran 5.009s after `cancel_call` began … (the dispatch opened the lane: false)"*; and
`a_lanes_warm_up_counts_nothing`. **Found by the after-fix load run, fixed in the same PR:** a lane that only
connected was closed by the provider at its first-frame bound (`handshake_timeout_ms`, 10 s; counted
`inbound_connections_timed_out`), and a cancel asked after that met the closed lane at its write — `dropped 1`, the
first attempt lost, a 1.93 s stop after a reconnect on the retry. The warm-up now writes a first frame
(`a_lane_opened_ahead_of_its_cancel_outlives_the_providers_first_frame_bound`, seen failing first with it removed) —
first the gateway's `Ping`, which the review found hit the provider's TCP ping arm (a write to the SWIM-owned peers
table, and for an unknown sender a ping-back and `request_state`), so now an empty `StateResponse`, which changes
nothing at the provider but its anti-entropy round counter. **Found by #955's review, fixed:** warm-ups were queued
empty frames, so 64 of them filled the lane ahead of a cancel (`Full`) and a lane stopped in its connect counted them
`dropped`; and under a per-source cap of 1 a warm-up's connect, made with no data writer yet, could take the slot the
call's own data connection needed (`warm_ups_take_no_slot_of_the_lane_ahead_of_a_control_frame`,
`a_lane_stopped_in_its_warm_up_counts_nothing_dropped`, `no_warm_up_without_a_connected_data_writer`, each seen failing
first against the first head). **Rule 1:** `git grep -n "frame_minting(\|forward_once(\|emit_signal_control(\|rpc_call_framed_control(\|rpc_respond_control(" -- src mycelium-core/src ':!*tests*'`
— one mint site, so one dispatch, opens the lane for every cancellable call through `/mcp`, `/a2a` and the gateway's
dispatch; the three cancel doors (`cancel` for `cancel_call`; `cancel_at_door` for `/mcp` `notifications/cancelled`
and `/a2a` `tasks/cancel`) reach the lane only through `forward_once` → `attempt` → `rpc_call_framed_control`; the one
control kind is `sys.call-cancel.v1`. **Not fixed, stated:** a cancel's frame still meets the lane's connect inside
bound 1 where the lane closed for want of a cancellable dispatch to its provider (since round 2 of #955's review a warm-up on a
live lane holds it open, with a keepalive, while calls keep coming; it closes between 30 and 60 s after the last warm-up),
where the gateway had no connected data writer to the provider at the dispatch, or where the cancel is asked before the
warm-up's own connect completes; the provider's answer lane back to the gateway still opens with its first answer (the
receipt's latency, not the stop). **Rates:** before the
fix, 0 of 165 asserted rounds failed locally (the longest stop 1 729 ms; the CI runner is slower, about 4 failures in 58
main runs); after it, under the same load, 56 runs of 56 passed (57 asserted rounds), the stop 29 ms p50, 167 ms p90,
498 ms max, no lane frame dropped; with the warm-up as revised by #955's review, 32 of 32, 18 ms p50, 161 ms max ([what-is-proven](../operations/what-is-proven.md#call-cancel-behind-collector)).

**Known flake, closed (#958, 2026-12-11): the test assumed its fill was faster than the window, not a product defect.**
`agent::call_cancel_tests::the_mcp_cancel_table_is_bounded_and_counts_what_it_refuses` failed twice at *"full"* on PR
#950's CI (run 48739343248, the strict `compliance,a2a` lib line). The test set `call_mandate_ttl_secs = 1`, filled the
`/mcp` cancel table to `MAX_MCP_CANCEL_ENTRIES` (65 536) through `call_cancel::register_mcp_call`, and expected the next
registration refused. A full table evicts entries older than the window before it refuses (at most one scan a second,
and the first scan always runs), so on a runner where the fill took longer than 1 s its first entries were stale: the
one-over-the-cap call evicted them and was registered. The product does what its doc says. **Fixed in the test:** a
test-only hook, `call_cancel::test_hooks::MCP_TABLE_NOW_MS`, sets the time the table stamps and evicts by, per node;
the test holds it at one instant through the fill and steps it one millisecond past the window for the eviction, which
replaces the test's 1.2 s sleep. It keeps every promise (the cap and `full`, `collisions`, a dropped registration's
removal, stale eviction making room) and adds that the eviction keeps the fresh entry. Fail-first: the old body with the
clock stepped 1.5 s halfway through the fill failed with CI's message, *"full"*; the fixed test passed 20 of 20.
**Rule 1:** `grep -rn "ttl_secs: Some(" src mycelium-*/src` and `grep -rnE "in 0\.\.\(?MAX_[A-Z_]+" src mycelium-*/src`,
then the large loops (`grep -rnE "for [a-z_]+ in 0\.\.[0-9][0-9_]{4,}" src mycelium-*/src`). The one sibling with the
same fill, `the_mcp_tables_eviction_leaves_a_fresh_call_registered_at_a_stale_key`, wants every entry stale, so a slow
fill cannot fail it. Its 1.2 s sleep stays. The `ttl_secs: Some(2)` tests (`no_cancel_forward_is_sent_past_the_calls_window_or_after_shutdown`
and exit 13 in `call_mint_tests.rs`) time one call's window and fill nothing. The other bounded fills
(`gateway_authority.rs`'s window and hold caps, `evidence_journal.rs`'s actors, `grant_spent.rs`'s prune, `collect`'s
4 000 terms) pass their times explicitly or hold hour-long windows.

**Known flake, closed (PR #1000's CI, 2026-12-15): a stall under a held write, not a product defect.**
`agent::call_cancel_tests::a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept`
panicked *"the cancel is answered: Elapsed(())"* (run 49552826569, job 152571390633, the strict `compliance,a2a` lib
run) on a branch that changed no Rust; not seen in the 200 failed CI runs before it. Once its held revoke write is
released, the cancel's answer waits only on the gateway's WAL `fdatasync`. The four tests then in flight reported
together after an 18 s silence, two of them 1–2 s tests, and the failure 0.6 ms before the next `ok` — consistent with
a disk stall (the runtime's drop waits for the blocking sync, so the timeout fired mid-stall and was reported when the
disk returned); a VM freeze would look the same, and the fix is harmless there. **Fixed in the tests:** the ten tests
that hold the revoke write and bound the released answer, the every-door test among them (#1006's review), run their
gateway without `[persistence]` and without an evidence journal; the gate stands in for the write, and their "on disk"
assertions read the gate. Fail-first: a 16 s sleep planted in `finish_revoke` when a WAL is attached failed all ten
with the WAL, and they pass with it planted. The two `…_while_the_revoke_write_is_held` modes keep the WAL (`mode` is
its sync mode; 30 s bound, passed under the plant). Persist-before-apply for a required-sync write is pinned in core
(`a_refused_required_sync_write_leaves_nothing_visible`, the `hold_after_sync_under` test in `src/lib_tests.rs`); no
test pins it for the revoke write itself — the crash test aborts the cancel before its write, so it pins only that a
crash before the write leaves no record. The harness's directories are named by process id as well as port.
Rule: [testing](../wiki/dev/testing/testing.md), *A held write needs no disk under it*.

**Known flake, closed (#962, 2026-12-11): two sleeps ordered the calls, not a product defect.**
`agent::fleet_history::tests::a_full_set_of_deferred_checks_stops_draining_the_channel` failed intermittently in local
gate runs under parallel load; no log was kept. The test pins N2 of #642's review: with the deferred-check bound at 1
(`TEST_DEFERRED_BOUND`), `a`'s MCP tool loop stops draining its channel while one check is deferred, so `b`'s uncovered
call waits for `alice`'s claim to run out its ballots (about 8 s, since `b` never votes), and the test asserts it took
over 2 s. Two 200 ms sleeps after spawning `alice`'s calls were all that put her first call in the deferred set before
`b`'s reached the channel. A spawned call starved past them arrives behind `b`'s, the set is not yet full, and `b` is
answered at once. The loop serves in arrival order and the bound holds once a check is deferred, so the product is
right. **Fixed in the test:** a test-only count, `provider_enforcement::test_deferred_spawned` (per node, bumped in
`DeferredChecks::spawn` once the check is in the set). The test waits until it reads 1, then until the tool channel's
`fill_ratio` shows `alice`'s second call waiting, before `b` calls. It also now asserts `b`'s call ran and that each of
`alice`'s claims found no quorum. Fail-first: a plant that starts each of `alice`'s calls 600 ms late (a starved task)
failed the old body with *"b's call waited behind the full set: 7.73275ms"*, and the fixed body passed with the same
plant. The bug did not reproduce naturally: the module passed 20 of 20 at 10 parallel processes (load average about 10
on 12 cores). The fixed test passed 20 of 20. **Rule 1:** the deferred set exists only for a `FleetConsensus` seat
claim at the provider. `grep -rl "FleetConsensus" src | xargs grep -l "tokio::test"` finds only
`fleet_history_tests.rs`. In it, `grep -n "sleep(Duration::from_millis(300))" src/agent/fleet_history_tests.rs` finds
the same stand-in for "alice's check is deferred" in six more tests, all now on the same poll (`until_deferred`):
- Three end the loop next (`drop(tool)`, a dropped `rpc_rx`, the `rpc/serve` client gone), so a late `alice` was never
  answered and the test would time out: `a_serve_loop_that_ends_answers_its_deferred_checks`,
  `an_abandoned_check_records_nothing_and_counts_nothing` and
  `the_rpc_serve_stream_answers_what_it_took_when_the_client_goes`.
- Three call `b` next, so a late `alice` made them pass without testing anything:
  `a_provider_claim_does_not_stall_its_tool_loop`, `a_bridged_mcp_claim_does_not_stall_its_loop` and
  `the_rpc_serve_stream_does_not_stall_on_a_claim`.

The `rpc_rx` half's 800 ms `timeout(rx.recv())` now selects `recv` against the poll. The timeout dropped a request
unanswered only if, at 800 ms, `recv` had taken the request off the channel and was still awaiting its inline check
(`ae_decide`). That happens under load, not routinely. That half's *"answered when the receiver was dropped"* clock
used to start before the deferral, so it also counted how long deferring took. It now starts at `drop(rx)`, as the MCP
half's starts at `drop(tool)` (#964's review). Fail-first: a plant delaying `alice`'s call 3.5 s failed the old placement
with *"answered when the receiver was dropped: 3.505706875s"*, and the moved clock passed under the same plant.

Three smaller changes came from the same review:
- `provider_pair` resets `a`'s count (`test_deferred_reset`), so a port reused from an earlier test cannot satisfy the
  poll at once.
- The two `rpc/serve` tests lose their 200 ms sleep after the stream opens. `gw_rpc_serve` registers the subscriber
  before it answers 200, so the status is the readiness signal.
- The gateway-side `a_claim_waiting_on_a_quorum_holds_up_no_other_call` keeps its 300 ms sleep. It has no deferred set,
  and a late claim there passes it vacuously but cannot fail it.

**Known flake, closed (#1092, 2026-12-22): a fixed default port in the ephemeral range, not a product defect.**
`scripts/example-case.sh cargo run --example identity_one_record --features tls,compliance` panicked *"start a:
Io(Custom { kind: AddrInUse, error: \"the gossip listener cannot bind 127.0.0.1:57500: Address already in use (os
error 98)\" })"* on PR #1075's CI (run 50853947656, attempt 3, the Test job), a PR that does not touch the example;
attempts 1 and 2 of the same head passed. With `PORT` unset the example bound 57500 and 57501, inside Linux's
ephemeral range (32768–60999), after the lib suites had drawn source ports from it, so a live or TIME_WAIT socket could
already hold the port. Five siblings in the same job had the same shape: `coordination_integrity` (57310),
`auditor_questions` (57700), `mcp_tool_authority` (57800, 57801), `a2a_skill_authority` (57840, 57841),
`composed_commit` (57900, 57901). **Fixed in the examples:** unset, each port comes from `tests/support/ports.rs`'s
`alloc_port`, one call per port; `PORT` still pins the port and the next one up. Fail-first: with a listener on each
old default, the six old examples panicked `AddrInUse` at start; the fixed six exited 0 with the same listeners held.
**Gated:** `scripts/check-port-release.py` R8 refuses a literal in 32768..60999 used as a port in any `.rs` under an
`examples/` directory (on `main` it names the six); the documented-address demos it keeps are in
`scripts/port-release-baseline.txt` with their reasons.
Rule: [testing](../wiki/dev/testing/testing.md), § Ports, *The same holds for an example's default port*.

**Known flake, closed (#1084, 2026-12-22): a single-shot control behind a forgery, not a product defect.**
`lib_tests::a_revocation_still_filters_after_the_verifier_restarts` failed at `assert!(a_reaches && after, …)` during
a loaded local `make check`. After B restarts, A's writer to B holds the connection the restart broke (O2, #746), and
the test sent the forgery and the `after` control behind it once each: one lost copy failed it, or, with the forgery the
lost one, left `!landed` read over a frame B never saw. The sibling `a_fork_from_a_revoked_key_is_not_trusted_after_the_verifier_restarts`
had the same single-shot `after`, and `a_revocation_hidden_while_the_verifier_was_down_still_counts` a single-shot
forgery and a 500 ms settle. **Fixed in the tests:** `forgery_reaches` re-sends the forgery until its own nonce is in
B's seen-set, then the verdict is read with no settle sleep; the controls, `direct_lands`, `send_direct` and
`same_shard_key` are gone. Fail-first, with B's frame filter dropping the first copy: the old revocation test failed at
`a_reaches && after` (the control dropped, #1084's line) and at `received` (the forgery dropped), the old fork test at
`a_reaches && after`; with the forgery dropped, the old fork and hidden tests passed without B having read it. The new
three passed on the second round, and failed at `received` with every copy dropped. With B's revoked keys planted back
into its verifying set, all three new tests fail at `!landed`; with the revoked-key count planted off (the forgery dropped
as a plain bad signature), the revocation and hidden tests fail at the count, which the hidden test did not read before
(review round 1). Two live tests of the same shape, `a_kv_write_signed_by_a_revoked_key_is_refused_once_the_revocation_is_seen`
and `a_tls_only_node_honours_a_revocation`, were converted too (with every copy dropped both had passed); the rest are #1117. Which value the
issue's run saw is not known (its message was lost); a false `a_reaches` would also be gone, since that control is.
Rule: [testing](../wiki/dev/testing/testing.md), § Structural polling, *After a restart, a negative assertion waits
on the frame's own receipt*.

**Known flakes, open (seen during the v2.36.0 work, 2026-10-19; not yet investigated):**
- `agent::exposure::tests::doors::the_shadow_profile_counts_and_holds_nothing` (Y5/Y11, the exposure policy's shadow
  rung) — *"legacy held: … the actor's history kept changing while this decision was made on it"*, once on PR #765's
  first CI run (run 43191033407, attempt 1, the strict `compliance,a2a` lib line, 2026-11-12); attempt 2 was green.
  The branch touched only gate scripts and documentation. **Fixed, 2026-11-17 (#811), a product defect:** the history
  index gave version 0 with every history it could not give, so while the journal was being read an actor's later
  permits were never admitted; the test's two calls straight after start lost to a slow read (`deprecations.md` §119).
- `lib_tests::a_second_live_default_is_refused_by_name` (P2's migration) — *"the lock decides in the successor:
  Superseded"* at its closing `distributed_lock` (`src/lib_tests.rs`), once on `main`'s CI for the v2.40.0 release
  commit (run 43158368410, attempt 1, the strict `compliance,a2a` lib run, 2026-11-12), beside `row18` below; attempt 2
  was green. The release commit changed only versions and documentation.
- `lib_tests::a_drop_needs_a_retirement_elsewhere_and_a_forced_drop_that_races_a_retirement_is_a_detected_conflict` (P2's
  migration) — panicked at its `group_propose` on `g2` once, in the `tls,metrics,a2a,llm,test-frame-filter` lib run
  while `make check` loaded the same machine (#741, 2026-11-08); passed 3 of 3 alone. The branch touches no consensus
  or electorate code. Its other failure, `p`'s retirement refused because the drop was visible, was the test's: the
  drop's records, taken out of A's and B's stores, came back (#1113, fixed 2026-12-26). This one is not explained.
- `mycelium-wasm-host` `stem_shutdown` — "the stem never bound its port" at its 30 s bind deadline, 2 of 11 runs under
  load average 4–5 (#738's review, 2026-11-08); the binary run by hand binds in 0.16–0.3 s, 15 of 15. Load-sensitive
  wall-clock bound, stdout and stderr discarded so a failure leaves no log; named in no CI step of its own.
- `overlay_consistent::tests::distributed_lock_grants_single_holder_under_race` — 0 winners (a liveness timeout), never
  2; failed 4 of 256 runs on `main` under 32-process load (#882). Two causes read from the code. The first, the pair's
  readiness poll (`peered`) passing while one node's writer was in its reconnect backoff after dialling the other before
  it listened, was latent and not shown to contribute: a node's first dial comes about 5 s after its start (the
  2026-09-13 marker grace), so it needed B to lag A by more than that. #882's first PR makes it structural
  (`test_util::linked_pair`, tests only) and its assertion now names each door's error, the link state, both nodes'
  slot records and consensus signal drops. With the new helper the race still fails about 1 in 84 under parallel load
  (2 in 168), fully linked with zero drops, and the diagnostics tell its two shapes apart: (a) one node returns
  `Timeout` while the other commits the first node's own envelope, so nobody holds the lock for its TTL (#1116, a
  product defect, built separately); (b) both return `Timeout` with no record for the slot, two proposers drawing
  ballots from the shared key and pre-empting each other through all three ballots, which waited on the maintainer's
  decision on a proposer yield (#877/#882). **Built 2026-12-27**, on the decision of 2026-12-22 and its extension of
  2026-12-26: a proposer that loses a ballot stands back for its rival, at most 500 ms; one whose ballots are spent reads
  the slot, and waits for the decision after any refusal, in the vote as well as before it (the extension). Of 480
  elections by every member at once, 1 had no leader with three members and 9 with five, where it was 42 and 70 of 120;
  the lock race of this row's test failed 0 of 640 loaded runs, where it was 6. #1125 and #1127 stay open: a record that
  names a decision carries no votes, and neither a seat nor a policy rests on one
  (`members_that_elect_at_once_learn_who_leads`; [the record](../wiki/dev/.log/2026-12-26-contended-proposals.md)).
- the Strands fleet demo — `IncompleteSession`: `msg/3` was missing when its count arrived, a race in the demo; passed
  on rerun.
- `a_seat_decided_too_late_for_its_window_is_not_admitted` — failed once, under machine load.
- `lock_lifecycle_tests::row02` — failed once, under machine load.
- `lock_lifecycle_api_tests::row18_a_release_cannot_address_a_newer_decision` — *"A's release ended the newer
  leader: left None, right Some([67])"*, once on PR #672's first CI run (run 40033968663, the 187-second Test job),
  on a branch that touches no consensus code; green on every recent `main` run (2026-10-23). Seen again on `main`'s CI for the v2.40.0 release commit (run 43158368410, attempt 1, the `test-frame-filter` lib run, 2026-11-12), with the same message; attempt 2 was green. The read of
  `leader/r18` after A's stale release found no value yet — C's decision not yet in A's view under load.
- `a_saturating_actor_gets_its_limit_each_short_window` (K2, `FleetConsensus` seats) — *"about one admission a second
  over 4.5 s, got 2"*, once in 60 `agent::fleet_history` module runs at 6 parallel processes (2026-10-20, during #656);
  0 in 240 alone at 16 processes, on #656's branch and on `main` at 23fd7bfe alike. A throughput floor under CPU
  contention, on a path #656 does not touch.
- `lib_tests::test_ballot_reacts_to_opacity_change` — *"should commit once B goes opaque and quorum drops to 1; got
  Timeout { … votes_last_ballot: 0, quorum_required: 2 }"*, once on the v2.38.0 release PR's CI (#682, run
  40246229265, the strict `compliance,a2a` lib run, 2026-10-26), a branch whose only code change is a test comment;
  not seen in the 39 CI runs before it. The test's spawned task sleeps 100 ms before writing B's opaque pheromone and
  emitting `BOUNDARY_OPAQUE`; if `group_propose` has not reached its opacity subscription by then, it waits its 2 s
  phase 1 at quorum 2 — the shape of a fixed sleep standing in for a readiness poll (CLAUDE.md's consensus-test rule).
- `provisioner::tests::a_long_guest_call_does_not_block_another_task_on_a_current_thread_runtime` (`mycelium-wasm-host`)
  — *"the call was too short to show anything: 298.426749ms"*, on #716's CI (run 42131289429, the WASM-host job,
  2026-11-05), a docs-only branch; failed on its retry too, and passed on `main`'s next run. The test's 300 ms floor is
  a guess at how long the spin guest takes to burn a 3 × 10⁹ fuel budget, and a fast runner came in 1.6 ms under it — a
  floor on the guest's speed, not on the heartbeat gap the test is about. **Fixed, 2026-11-17 (#811):** the guest now
  runs until a 600 ms call deadline stops it, which cannot come early, so the call is long on any runner; the 300 ms
  assertion is unchanged.
- `agent::lock_lifecycle_api_tests::row13_a_release_ends_an_adopted_recommit` (`src/agent/lock_lifecycle_api_tests.rs:105`)
  — *"the re-commit is the top"*, once under the strict `compliance,a2a` lib run on #718's CI (run 42250860966,
  attempt 2, 2026-11-06); attempts 1 and 3 of the same head passed. Its node has no persistence, so #718's directory
  syncs do not run in it. `deliver` emits the higher-ballot `COMMIT` and a probe `COMMIT` back to back and waits only
  for the probe to apply, so on a multi-threaded runtime the probe can land first and the assertion read the slot
  before the re-commit — the shape of a readiness signal that is not the event under test. Seen again, same message,
  once in the `test-frame-filter` lib run on #775's successor branch (I4's PR 1b, 2026-11-13, a loaded machine); the
  re-run of the line passed, 1 615 of 1 615. The branch touches no consensus or lock code.
- three tests on one stalled CI disk (#980's CI, run 49096523411, job 151024695752, the strict `compliance,a2a` lib
  run and the `test-frame-filter` lib run, 2026-12-13), each needing a journal ack or a phase inside a few seconds;
  #926's family. **Fixed in the tests, 2026-12-13 (flake-disk-stall):**
  `a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` (*evidence_not_recorded*; the soak's
  journal is now `Lenient`) and `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog` (*left 1002,
  right 1000*; it collects at the instant its backlog's wait ended) and
  `a_change_of_roots_compacts_the_anchor_journal_before_it_answers` (*journaled before the change of roots returned*:
  a compaction ack past 5 s). The last runs on a current-thread runtime, where the journal writer's blocking rewrite
  acks before the timeout is polled, and its fold runs on the caller. `call_mint_tests`' journal is `Lenient` too.
  Whether `change_roots` should answer `Ok` while a kept anchor is not durable is open for I2's PR 2b
  (`docs/wiki/dev/testing/testing.md`).

**Open next:**
- each delivered row's *not built* list, in its §3.5 block and below — for K2: signed tally entries (a forgery under a
  dead member's namespace is not detected), a membership check without `[tls]` (a non-peer inside the horizon reads
  `Indeterminate`); for R: content inspection, a provider's backend observed, the node's own in-process calls, a class
  at the provider's re-check, an ad's key bound to its writer; for M: the OpenShell backend (skipped for now, above),
  resource limits, limits by address and by path, a limit on the proxy's port by address under Landlock; for K: a
  history beyond 24 hours, 1 024 records per actor or 65 536 actors per point, and a replay of the history input;
- the egress descriptor budget's late joiner (above): a proxy that starts after another has taken its pre-join share
  is held below its own share until the earlier proxy's sockets close;
- (every recorded K2 flake is closed: the `/mcp` door test's lost reply, #647; the seat lease's "decided too late", #648; the abort and aged-tally tests, test races, #651; the residue test, a collector leak, #656;)
- the private Cedar adapter's re-pin onto v2.36.0 is **done** (private #33, `0d654fd`). Open is the **next** re-pin,
  after K2's bounds (§55) are released: nine `fleet_*` cases, two of which (`fleet_limit_past_the_seat_cap`,
  `fleet_window_past_the_horizon`) the adapter passes by refusing the policy at load — which the suite counts as a pass
  only since #653's round 1 (`ContractCase::accepts_refusal_at_load`); before it, that refusal read as an undeclared
  decline and the adapter's conformance test would have failed.

**Follow-ups recorded as not built in delivered rows (each in its §3.5 block):**
- **M:** ~~a declared path replaced legitimately (atomic rename, rotated directory) fails the next re-probe, so the
  install is withdrawn and reinstalled — a flap if the path churns~~ — *delivered (#641):* the re-probe re-resolves a
  profile whose declared path was replaced, every check repeated (symlinks, the canonical comparison, existence), and
  runs the probe under the fresh profile (`reprobe_one`, the hook's `ResolvedProfiles` shared through each `Watched`);
  only a refused re-resolution withdraws the install, named as `prov.probe`'s `confinement_failed` /
  `confinement_unavailable`; a profile no longer current after the run is not trusted — re-resolved and run once more,
  and a change under both attempts refuses as `confinement_changed`
  (`a_replaced_write_directory_keeps_the_install_live_across_a_reprobe`,
  `a_declared_path_replaced_by_a_symlink_is_refused_at_the_reprobe_by_name`,
  `a_declared_path_swapped_during_the_probe_fails_closed`, each seen failing first on macOS under
  `MYCELIUM_CONFINE_LIVE_REQUIRED=1`). A probe that itself replaces one of its declared paths on every run now fails
  as `confinement_changed`. *Its review (round 1):*
  - **(1, high) Narrowed in round 1, closed in round 2 (A).** A symlink planted while a profile resolves was
    followed. The race windows lay between the symlink check and `canonicalize`, and between that and the pin. The bug
    predates #641, which made it reachable on every re-probe. Round 1 did two things:
    - it opened the last component without following a symlink and checked the resolution twice;
    - it made a probe run only under a profile that is current before it.

    That covered the last component and not one between. The round-2 fix, under (A), resolves every component below a
    writable root by a walk. Test: `a_symlink_planted_while_prepare_resolves_is_refused`, which plants the swap
    through a test-only stage hook. It was seen failing first at both stages: the profile named the link's target, then
    pinned the link.
  - **(2, medium) Fixed.** A rotation by flipping an ancestor symlink (`current` → `v2`) left the v1 profile
    "current", which wedged the install. Currency now also re-canonicalises the declared path and compares it with
    what the profile names. The flip is seen and re-resolved, with every check. Ancestor symlinks outside every root
    stay allowed (`/tmp` is one on macOS). This keeps the sandbox closed because the profile only ever names the
    re-resolved target. Test: `a_flipped_ancestor_symlink_makes_the_profile_not_current`, seen failing first.
  - **(3, low) Stated.** A rotation that is not atomic (`mv out out.old && mkdir out`), caught between its two steps,
    finds the path missing. It refuses as `confinement_failed`, and the install is withdrawn and reinstalled. Rotate
    by `rename(2)` over the old path, or by flipping a symlink above it.
  - **(4, low) Fixed.** The activation's initial probe takes the same check on both sides of the run. The `command`
    before it may replace its own declared paths, and the probe re-resolves them. Test:
    `a_declared_path_swapped_during_the_initial_probe_fails_the_activation`, seen failing first.
  - **(7, low) Fixed.** A round runs every entry's probe concurrently, so one churning entry delays only the next
    round. Test: `one_slow_reprobe_does_not_delay_the_others`, seen failing first. Findings 5 and 6, the documents,
    were fixed in place (`deprecations.md` §47, §50).

  *Its review (round 2):*
  - **(A, medium) Fixed.** An intermediate component below a write root could still be toggled between a directory
    and a symlink, timed so that each check saw the directory and the resolution saw the link. `O_NOFOLLOW` covered
    only the last component, and currency did not repeat the component check. Each declared path is now resolved by
    a walk (`activation_sandbox::walk`):
    - the anchor is the part of the path outside every writable root, which is the operator's and may hold a
      symlink; it is canonicalised and opened;
    - every component after it, at least the last, is opened from its parent's descriptor with `O_NOFOLLOW`. That is
      `O_PATH` on Linux and `O_SEARCH` on macOS for directories. The last component is opened `O_PATH` on Linux and
      only `fstatat`-ed elsewhere;
    - the identity comes from what the walk opened, and on Linux Landlock's rule comes from the walk's final
      descriptor;
    - `is_current` walks every path again.

    The name the profile carries, which Seatbelt matches, is the canonical spelling. It is accepted only if it lies
    under the anchor at the walked depth and names the walked identity. Test:
    `an_intermediate_component_toggled_during_prepare_never_widens_the_profile` tries all 64 combinations of six
    stages. It was seen failing first on `bd22b544`'s logic, with the stage hooks placed the same way: link at
    `checked`, directory at `resolved` and `pinned`, link at `rechecked`.
  - **(B, medium) Fixed.** On macOS a declared path spelt in another case, or another Unicode normalisation, was
    refused (round 1 compared spellings). The profile now names the on-disk spelling, and identity decides. Test:
    `a_declared_path_spelt_in_another_case_or_normalisation_is_accepted`, seen failing first (`Models` against
    `models`).
  - **(C, low–medium) Fixed.** On macOS round 1's `O_RDONLY | O_NOFOLLOW` open hung on a FIFO and refused a socket
    and a write-only file. The last component is no longer opened there; it is `fstatat`-ed without following. Test:
    `a_declared_fifo_socket_or_write_only_file_resolves_without_hanging`, seen failing first (the FIFO hit the 5 s
    deadline).
  - **(D, low) Fixed.** A round runs at most `REPROBE_CONCURRENCY` (8) probes at once. Test:
    `a_reprobe_round_runs_a_bounded_number_of_probes_at_once`, seen failing first (20 at once).
  - **Stated:**
    - `..` below a writable root is refused, not resolved.
    - The placement directory is the operator's and may be reached through a symlink. Round 3 narrows this to
      outside every write root; see H2.
    - The walk's `rustix` calls were invisible to the seam gate. Round 3 closes this; see L2.

  *Its review (round 3):*
  - **(H1, high) Fixed.** The walk decided its anchor by spelling and canonicalised it by name. An operator
    symlink outside every root that pointed into a write root's interior (`shortcut` → `out/sub`) was therefore
    followed through components the confined command controls. Replacing `out/sub` with a link out of the root then
    widened the profile, and `is_current` kept it. The walk now resolves every path from `/`, one component at a time
    from its parent's descriptor:
    - a symlink is followed, by `readlinkat`, only while the walk has not yet entered a writable root;
    - roots are recognised by identity (device and inode), not spelling. The starting set is confirmed: each root
      is itself walked and must reach the same identity;
    - from the first root entered, nothing is followed, including a symlink target's components, and a `..` is
      refused;
    - `is_current` walks again by the same rule.

    Test: `an_operator_symlink_into_a_write_roots_interior_cannot_be_redirected`, the reviewer's shape. It was seen
    failing first on `656388c0`: the profile named `outside/m` and `outside/w`, and the old profile stayed current.
  - **(H2, high) Fixed.** The placement directory was canonicalised by name even inside a write root. It is now
    walked by the same rule, so its own last component may be the operator's symlink only outside every root.
    Test: `a_placement_directory_inside_a_write_root_cannot_be_redirected`. It was seen failing first: the placement
    directory resolved to the link's target.
  - **(L1, low) Fixed.** The 64-combination test now asserts that combination 0, untouched, resolves. H1's and H2's
    shapes are tests of their own (above).
  - **(L2, low) Fixed.** `rustix::fs::` is in the seam gate's pattern. `activation_sandbox.rs` is baselined at 16
    sites, in the open, and the inventory §6 records this as the gate's fourth gap.
  - **Optional, done:** `stem_shutdown`'s spawned stem is killed on drop, so a panic leaves no process behind. The
    test's exec hang also happens on `main` and is not addressed here.

  *Its review (round 4):*
  - **(N1, medium, Linux) Fixed by a mount rule.** A write root's filesystem mounted a second time (a bind mount
    of `data/models` at `/models`) showed the root's interior under a path whose walk never met the root's inode. A
    symlink the command wrote through the root was therefore followed.
    - The rule: a symlink found in a directory on a device that holds a write root **and** is mounted more than
      once (`shared_devices`, from `/proc/self/mountinfo`) is not followed, and the path is refused by name.
    - Unreadable mount information, or a device not listed exactly once, counts as shared, so the rule fails
      closed (btrfs subvolumes can trigger this).
    - On a device mounted once, every directory has one path from `/`, so a walk that never met a root's inode is
      outside the root.
    - The plain device rule (refuse any symlink on a write root's device) was not taken. It would refuse the
      common single-filesystem layout with an operator rotation link (`/opt/models/current` beside a write root on
      `/`), which round 1's finding 2 exists to support.
    - macOS has no bind mounts, so the rule is Linux-only.
    - Not detected on either platform: a view through another filesystem (FUSE `bindfs`, overlayfs, NFS or SMB
      loopback). Stated in `unit-file.md`.

    Test: `a_symlink_on_a_second_mount_of_a_write_roots_filesystem_is_not_followed`. It mounts only under
    `MYCELIUM_CONFINE_MOUNT_LIVE_REQUIRED`, alone in its own mount namespace. CI's `wasm-host` job runs it with
    `sudo unshare -m --propagation private <test binary> --exact …`. It was seen failing first at `9bb6cd3f` in a
    Linux 6.8 container (`docker run --privileged rust:1.96`, the same command): the profile named `outside/m`.
  - **(L-a, low) Stated.** The seam gate's §6 now says that a bare call under an existing
    `use rustix::fs::{…}` or `use std::fs::…` import passes it.
  - **(L-b, low) Answered.** It fails closed: a relative operator link through a root and back out is refused,
    and the refusal names the cause.

  Not built: an OpenShell backend (decided *skip for now*, 2026-10-17, above), resource limits; limits by hostname and a
  live allow-list are delivered by the activation egress proxy (#644, 2.36.0), with its own *not built* list (§3.5, rows L and M).
- **H:** carry each named offer's signed bytes inside the close and award from that copy (today a member who deletes a
  named offer steers the checked path); a declarer that restarts without keeping its close can re-decide.
- **J:** the seam and KV gates end an unstarted skip at the first trailing `,`, so a test item with a multi-line header
  is partly scanned as production (fails safe) — balance `()`/`[]`/`<>` across the header.
- **I (private):** a Cedar schema type-check of `context.*` and template `when` literals; behaviour under real power
  loss behind the fsync pins.
- **E:** ~~a nonce cache for the caller envelope~~ — *delivered 2.35.0:* each envelope carries an
  id and its target signed with the rest, and a provider admits each `(gateway, issue time, id)` once at every receive
  boundary (`gateway_caller::verify_received`, `ReplayWindows`; `receive_gateway_caller` for an embedder), refuses one
  signed for another provider, refuses one with the id stripped from a gateway whose signed, fresh `sys/caller-context-id/`
  marker it holds,
  and drops each replay unanswered
  (`a_replayed_envelope_is_refused_at_the_receive_boundary`,
  `an_envelope_id_and_target_are_signed_and_stripping_them_is_refused`,
  `a_captured_envelope_is_refused_at_another_provider_and_stripped`, `only_a_gateways_own_fresh_id_marker_is_honoured`,
  `rpc_rx_drops_a_replay_unanswered`,
  `the_mcp_tool_loop_drops_a_replay_unanswered`, `the_mcp_bridge_refuses_a_replayed_or_failed_context`,
  `every_receive_boundary_drops_a_replay_unanswered`, `the_replay_window_is_bounded_and_fails_closed`,
  `an_empty_replay_window_is_swept`); the MCP bridge now verifies the caller context. *Not built:* an
  id-less envelope from a gateway without the marker is accepted for one release (counted); an unsigned mesh keeps no
  window; a provider's window does not survive its restart; a tombstoned id marker reopens the id-less path for that
  gateway until its next re-assertion (counted by the `sys/` tripwire); a gateway rolled back to 2.34 is dropped until
  its marker lapses (up to 12 minutes). Still open: an acknowledged in-process mailbox; and the SSE resume point (recorded since row G). **Fixed (2026-10-16):**
  the two `cap/` cases outside the row (#613's review, finding 6) — a `/` or an empty `ns`/`name`, which built an advert
  no reader parses, and `locality`/`self`, which overwrote the node's own locality entry — are refused at every door
  that writes a `cap/`, `req/` or `gcap/` key: `capability/advertise` (400 `invalid_capability_name`), the unit-file
  loader (`units/declare` and node config; a group name holding a `/` too), and in process `advertise_capability`,
  `declare_requirement` and `define_capability_group`, which write nothing and warn; `[[serve]]` and
  `register_prompt_skill` refuse the locality pair; and the emergent-group projector skips a gossiped `cap-group/`
  definition whose names fail the check (`capability::capability_name_problem`;
  `a_capability_name_that_is_not_a_key_segment_is_refused_at_every_door`,
  `the_group_projector_skips_a_definition_whose_names_are_not_key_segments`; `deprecations.md` §43). Not checked at
  load: a catalogue manifest's `provides` (it installs; its advert is refused in process).
- **F:** the shutdown drain is best effort (it reads queue emptiness, so a frame between a shard queue and a writer
  queue can be missed). **Fixed (2026-10-16):** the pre-existing gap #611's review found — keys the shutdown sweep did
  not cover were tombstoned only when the signal woke their tasks, after the drain, so a live handle's entry was never
  retracted at its peers — now covers `svc/{kind}/{self}`, `tools/{name}/{self}` and, found by enumerating every
  soft-state task, `gcap/{group}/{ns}/{name}/{self}` (`shutdown_with_timeout`;
  `soft_state_with_a_live_handle_at_shutdown_is_retracted_at_the_peers`, seen failing on all three). Not swept, as
  before: `cap-group/{name}` (ownership not readable from the key), `grp/` membership entries and `sys/health/{self}`.
  **The re-assert residual (#627's review, finding 1) is closed (2026-10-16):** shutdown closes
  `CoreCtx::soft_state_gate` before the sweep, so no task re-writes a swept key between the sweep and the signal
  (`a_fast_reassert_does_not_undo_the_shutdown_sweep`, every round failing before on `svc/` and `cap/`;
  `deprecations.md` §42). Only `run_kv_persist_task`'s path and `write_opacity_key` are shown by a test; the
  emergent-group and load-opacity writes are gated by the same call and not separately tested. Also
  stated in F's §3.5 block: first sighting is trust on first use; with identity proofs off another member's identity
  is writable under the writer's own signature; anti-entropy entries carry no author; role claims, audit records and
  revocation events are signed untagged.
- **N:** `mycelium-py`'s and `mycelium-ts`' `A2aClient` move to `/.well-known/agent-card.json` and `SendMessage`
  (with a fallback for a node before this release) before the pre-0.2 `tasks/send` / `tasks/sendSubscribe` and the
  old card path are removed — as do `examples/a2a_langchain` and `examples/community`'s smoke.
  Also found by #633's confirming review, pre-existing (2.32.0's owner rule): two **anonymous** callers share the
  owner `None`, so one's `tasks/send` under the other's caller-chosen id re-sends over it — decide whether an
  anonymous pre-0.2 task is ever re-sendable.
- **B:** connection preemption and WAL group commit, removed in review.
- **Q:** ~~the mTLS handshake does not refuse a revoked key's certificate~~ — *delivered 2.35.0:*
  both sides of the handshake refuse a certificate whose key its owner revoked by a revocation this node counted (kept
  past the anchored set's cap and saturation, `NodeStanding::counted`) — the owner being the node its URI SAN names, or
  for a URI-less certificate the node that counted a revocation of its key (`refuse_if_revoked`,
  `mycelium-core/src/tls.rs`; `a_revoked_keys_certificate_is_refused_at_a_peers_handshake`,
  `a_revoked_keys_certificate_is_refused_at_the_handshake_both_ways`,
  `a_revoked_key_is_refused_behind_a_certificate_that_names_no_node`,
  `a_key_revoked_long_ago_stays_refused_at_the_handshake_past_the_anchor_cap`), and the mesh resumes no TLS session — found on
  the way: a resumed session re-ran no verifier, so a removed member could reconnect on one (C5, since 2.15.0;
  `a_removed_member_cannot_reconnect_on_a_resumed_session`). *Not built:* a connection already open when the revocation
  is counted is not closed; a key that never had a certificate record naming its node is not refused at the
  handshake; a provisional revocation refuses no handshake (deliberately: a rotated node must connect). Still open: revocation authority rests on the CA key's custody (the development posture gives every node the CA key); the fold is
  not per-node incremental.

**Sources compared on 2026-10-12** (rows K–P and the open question came from these):
[Strands Box and Dogwood](https://aws.amazon.com/blogs/opensource/introducing-strands-box-ai-agent-sandboxes-powered-by-dogwood/)
(policy over an agent's history; credentials attached at egress; OS containment) ·
[NVIDIA OpenShell](https://docs.nvidia.com/openshell/latest/about/overview.html) (credential placeholders; fixed versus
live policy; the privacy router) ·
[Strands Agents 1.0](https://aws.amazon.com/blogs/opensource/introducing-strands-agents-1-0-production-ready-multi-agent-orchestration-made-simple/)
(`SessionManager`, swarms and graphs, A2A — the framework rows N–P put on Mycelium).

**Release:** v2.33.0 is cut on 2026-10-13 (branch `release/v2.33.0`; tagged only on the maintainer's word) with the rows merged
since v2.32.0 — P2's migration #606 (with #604, #605), Φ, P5, J, H, E, F and Q, and the private row I on its pin;
upgrade notes `deprecations.md` §34–§39. **v2.34.0 is cut on 2026-10-16** (branch `release/v2.34.0`; tagged only on the
maintainer's word) with F2, S and T, the follow-ups #627–#629 and #625; upgrade notes §40–§43. Recorded by F2 as not
built: an authenticated anti-entropy entry (a wire change).

**Observed once, not reproduced (2026-11-21, #824's review): the 10³ call soak's "two records a call were
collected".** `agent::call_soak_tests::a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` failed
once on the reviewer's local `compliance,a2a` lib line — *"two records a call were collected: 1453"* — and passed in
its other runs and in the author's. That soak runs with `persist: false` on both nodes, so no WAL is involved, and it is
not O11's (inferred; not re-run on `main`). The line runs strict in CI (`CI_RETEST_STRICT=1`), so a recurrence there
turns `main` red: if it does, the count the collector reports at the pass against the records it should hold is where
to start. **Open, a flake to watch.**

## 4 · Decisions taken

| # | Decision | Recorded |
|---|---|---|
| D1 | Consensus is a Layer III protocol and never a service (§2) | 2026-10-10 |
| D2 | Unreferenced public items are deprecated, not removed | 2026-10-10 |
| D3 | No blanket dedupe; only disagreeing duplicates are unified | 2026-10-10 |
| D4 | SSE reconnect and the wire/crypto changes are features with windows, not patches | 2026-10-10 |
| D5 | The scale runner is deferred | 2026-10-10 |
| D6 | P5 lands before row E, so gateway fixes are written once | 2026-10-10 |
| D7 | History counts across the fleet by two named scopes, chosen per rule — a consensus counter (exact, `Indeterminate` without a quorum) and a gossiped tally (approximate, detection not prevention); per enforcement point stays the default (row K2, §5) | 2026-10-17 |

## 5 · Open questions

- Should a consensus `Timeout` result carry its cause (today only a metric label)? Doc-coverage run 23, code gap 1.
- Should the MCP bridge and LLM backend clients get timeouts? PR #590's review.
- Versioned electorates with joint-consensus transitions: a later plan, under D1.
- **Inference routing as policy (from OpenShell's privacy router, 2026-10-12).** `mycelium-reason` routes a model
  call by capacity and reservation; nothing decides whether a request *may* leave the domain, or to which model, by the
  data it carries. The façade already runs the action preflight, so it is the natural enforcement point. Decide whether
  this becomes a row (the evaluator sees the route's destination and a data classification) or stays out of scope.
  *Decided 2026-10-17 (the user): a row* — row **R** (§3.3). Built so that the router only dispatches to candidates
  the policy permits (the preflight per candidate, in the router's order, before it commits), the class declared and
  never detected (a principal floor a client cannot lower; the most restrictive class by default), the locality the
  provider's declaration. The evidence and the not-built list are R's §3.5 block.
- **Row K: what does "history" mean in a fleet?** *Decided 2026-10-17 (the user): per enforcement point, the scope
  named.* A history-conditioned rule counts what *this* enforcement point's evidence journal recorded
  (`HistoryScope::EnforcementPoint`): exact there, no quorum; an actor spreading calls over N gateways can be admitted up
  to N times a limit, and every history decision names the scope. *Decided later the same day (the user): build both
  fleet scopes, as two named variants, the policy choosing per rule — row K2.* **The consensus counter**
  (`HistoryScope::FleetConsensus`) is exact: each history-limited permit claims a slot in an agreed counter by a
  consensus write before it is admitted, so the fleet admits at most N in the window; without a quorum the rule decides
  `Indeterminate`; it costs a consensus round per limited call. **The gossiped tally** (`HistoryScope::FleetTally`) is
  approximate: each enforcement point publishes its counts and a limit reads the fleet sum; available without a quorum;
  detection, not prevention — concurrent calls at different gateways can exceed the limit before the tallies converge,
  stated on every such decision with its freshness and coverage, and unknown coverage is not established. Per-point
  stays the default. The private repository's Cedar adapter meets the contract suite's new clause
  (`PolicyClause::AllowAtMostAcross`) and six `fleet_*` cases, expressed, at its v2.36.0 re-pin (private #33,
  2026-10-19).

## 6 · Recorded limits that stay limits

Single-decree safety rather than a proof of the whole protocol; DNS rebinding outside the egress claim; a member that
*signs* consensus messages at the ballot ceiling; a forgery that reaches a node only through anti-entropy before it
holds its own record.
