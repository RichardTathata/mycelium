# Deprecations — what is on the way out, and what to do about it

**Nothing on this page is removed on the 2.x line**, except where an entry says it is a source break outside the
ledger ([§233](#233-every-gateway-route-is-closed-unless-declared-public-unreleased-sr1)). Every entry is a *replacement added beside the
old thing*, with removal deferred to the `3.0.0` removal ledger. The ledger exists so that a major
release, if one ever happens, removes only things that were announced — and the announcement is this
page, on the day of deprecation rather than the day of removal.

The authoritative ledger is [`docs/plans/v3-contracts-axis.md`](../plans/v3-contracts-axis.md) §6.6.
This page is its adopter-facing half: what to change, and whether the compiler will tell you.

## The one compatibility rule

The substrate ships compatible additions on 2.x, by Rust's definition: **a public field or type never
changes shape**. When a verb's answer gains meaning, the new representation is added *beside* the old
one and the old one goes on this page. Read the entry, adopt the replacement, keep compiling.

## Will the compiler tell me?

Honest answer: **usually not**. Only four entries carry `#[deprecated]` (1, 3, 37 and 40), so for the rest this page is
the notice.

| # | What | Since | Replacement | Compiler warns? |
|---|---|---|---|---|
| 1 | `system_propose` | 2.1.0 | `cluster_propose` | **Yes** — `#[deprecated]` |
| 2 | `cluster_name` as an isolation boundary | — | `DomainId` (item 2) | No — it stays as a display label |
| 3 | the inferred `>=` ack in `set_with_min_acks` | — | exact-identity (`content_hash`) ack | **Yes** — `#[deprecated]` *(resolved 2026-09-15)* |
| 4 | `ConsensusResult::Committed { persisted: bool }` | 2.4.2 | `cluster_propose_receipt` / `group_propose_receipt` | No |
| 5 | node-as-caller gateway dispatch (`GatewayCallerProfile::Legacy`) | 2.5.0 | `GatewayCaller` (item 7) | No — a `warn!` at startup |
| 6 | `BoardConfig` not `#[non_exhaustive]` | 2.8.0 | `..Default::default()` | No — it breaks at 3.0.0 |
| 7 | `GossipConfig` (and sibling config structs) not `#[non_exhaustive]` | — | `default()` plus assignment | **Resolved in 2.41.0** for `GossipConfig`, `TlsConfig`, `GatewayTlsConfig` and `OidcConfig` — `#[non_exhaustive]`, §109; the other config structs as below |
| 8 | exhaustive `match` on `RecordKind` | 2.10.0 | add a `_` arm | **Yes** — `#[non_exhaustive]` from 2.10.0 |
| 9 | exhaustive `match` on `Execution` | 2.10.0 | add a `_` arm that reads as **unknown**, not as *nothing ran* | **Yes** — `#[non_exhaustive]` from 2.10.0 |
| 10 | `FederationEdge::authorize(presented, export, now_ms)` | 2.12.0 | `authorize(presented, export, **body**, now_ms)` | **Yes** — it will not compile |
| 11 | `mesh:read` / `mesh:write` admitted on the serve routes | 2.15.0 (window closed 2.18.2) | a token holding `mesh:serve` | No — `403 {"required_scope": "mesh:serve"}` at the route |
| 12 | `POST /gateway/kv` without `value_b64` | 2.14.0 | send `value_b64` always (`""` for empty) | No — HTTP 400 |
| 13 | exhaustive `match` on `TracePolicy` / the federation `ClientError` | 2.20.0 | a `_` arm that fails closed | No — a `_` arm takes the new variant silently |
| 14 | a two-argument `with_entry_activation` closure | 2.21.0 | a three-argument closure (`&ActivationCtx` third) | **Yes** — the arity is in the trait bound |
| 15 | exhaustive `match` on `WalMsg`; a second owner or a failed startup snapshot | 2.23.0 | a `_` arm; `OwnershipLock::acquire` before replay | For the `match`, **yes**; the refusals are `InvalidField` at `start()` |
| 16 | outbound clients following an unchecked redirect | 2.23.0 | `.with_egress(agent.egress_policy())`; list the endpoint host for an object store | No — the redirect fails at request time |
| 17 | the live timing setters returning `()` | 2.25.0 | `set_health_check_interval_secs(30)?` | **Warns** — `unused_must_use`, an error under `-D warnings` |
| 18 | `govern_timing` returning `bool`; `sys/` or `consensus/` keys on the KV doors | 2.26.0 | `govern_timing(…)?`; the route that owns the key | `unused_must_use` for the verb; HTTP 400 / 403 for the routes |
| 19 | the raw KV routes writing an owned namespace | 2.27.0 | the route that owns the namespace | No — HTTP 403 `protected_key` (typed in both SDKs) |
| 20 | `/gateway/mesh/group` on a governed group | 2.29.0 | `/gateway/govern/group` (`govern:write`) | No — HTTP 403 `governed_group` |
| 21 | consensus without a prepare phase (a mixed fleet) | 2.30.0 | upgrade a quorum of each group's acceptors; handle `Superseded` | No — wire behaviour; `Timeout` until a quorum is upgraded |
| 22 | an alert keyed on one consensus-timeout `reason`; a second stop signal that waits; an untyped lost write | 2.31.0 | match the new reason set (§22); allow the grace period; catch `SupersededError` | No — a metric label, an exit code, a Python subclass |
| 23 | a bare (untagged) identity proof or consensus signature | 2.32.0 (accepted for one release) — **refused since 2.33.0** (§35) | the tagged form every 2.32 node writes — upgrade the fleet to 2.32 before 2.33 | No — refused; the two counters are removed (§35) |
| 24 | a group proposal from a node outside the group's roster | 2.32.0 | join the group first | No — `#[non_exhaustive]` enums gain `NotAMember`; HTTP 403 `not_a_member` |
| 25 | protected kinds on the SSE doors; `rpc/respond` for a request not yours; another identity's A2A task; `/api/tuple`; a policy-free LLM door | 2.32.0 | the decision trace or evidence journal; one bearer per serve loop; the creating bearer; `/gateway/tuple/overview` | No — HTTP 403 / 404 and JSON-RPC `-32004`; `SystemStats` and `RouteError` grow (an exhaustive literal or `match` breaks) |
| 26 | an open gateway on a non-loopback `http_addr` | 2.32.0 | a credential (`gateway_auth_token`, a token table or `[oidc]`), a loopback `http_addr`, or `gateway_allow_unauthenticated = true` | No — `start()` refuses, `InvalidField { field: "http_addr" }` |
| 27 | an unbounded, unconfined hosted WASM call; a `[hosts]` table with no `trusted_publishers` | 2.32.0 | `[hosts].call_deadline_ms`; `with_emit_kinds`; `accept_unsigned = true` on purpose | Partly — `WasmHostError`, `InvocationOutcome`, `ConfinementError` gain variants; `HostsDecl`, `StemOptions`, `RuntimeCtx` gain fields |
| 28 | a WAL append after a failed one; a corrupt companion WAL record; `sync_mode = "os"` under the secure profile; two new consensus-timeout reasons | 2.32.0 | read the receipt; move a corrupt WAL aside; `sync_mode = "flush"`; alert on the new reasons | No — `Err`/refusal at open/start; `SystemStats` gains fields (an exhaustive literal breaks) |
| 29 | fractional SDK timeouts; raw path segments; TypeScript `scatterGather` waiting for every target | 2.32.0 (`mycelium-py` 0.2.10, `mycelium-ts` 0.2.4, checkpointer 0.3.3) | whole seconds; pass `minOk: targets.length` to wait for all | No — values rounded up, bad ones refused by name |
| 30 | `sys/quorum/` evidence from every node that relays a kind | 2.32.0 | subscribe to the kind (a worker) or query it — `quorum_persistent(kind, window)` pins it for the window | No — fewer keys under `sys/quorum/` |
| 31 | an exclusive outcome (lock, leader, consistent write) on the whole cluster or an undeclared group, under the secure profile | 2.32.0 | declare an electorate group (`declare_electorate`, one `exclusive_default`), sized for its lifetime — its members are fixed at genesis | Partly — new `ConsensusResult`/`CommitError`/`ConsistencyError` variants (a `_` arm must fail closed); otherwise `start()` refuses rev 4 without `consensus_require_electorate`, and proposals are refused by name |
| 32 | an accept path, a writer and a signal log with no bound | 2.32.0 | `handshake_timeout_ms`, `inbound_idle_timeout_secs`, `peer_read_stall_timeout_ms`, `peer_write_stall_timeout_ms`, `peer_min_rate_bytes_per_sec`, `max_connections_per_source` | Partly — `GossipConfig`, `SystemStats` and `CoreCtx` gain fields; `WriterTiming` replaces a `Duration` in three `writer` functions; `validate()` refuses an idle timeout at or below the writer's |
| 33 | a permanent `elect_leader`; a lock or leadership read from the three legacy keys | 2.32.0 (legacy keys still written; they stop at a later, governed MINOR) | renew by calling again, or `elect_leader_with(group, LeaderTerm::Permanent)`; `release_leadership`; upgrade every node | No — a leadership lapses after 30 s; an upgraded proposer times out until a quorum is upgraded |
| 34 | "declare a new group and move the work yourself" as the way to change an electorate's members; a default that cannot move | 2.33.0 | `declare_successor_electorate` → `retire_electorate` → `complete_migration` (`POST /gateway/govern/electorate` with `predecessors` / `retire_to` / `complete`; `drop_predecessor` for one that never retires) | Partly — `ElectorateDecl` and `Retirement` gained fields, `ElectorateError` gained `Retired` (`#[non_exhaustive]`; a `_` arm must fail closed); otherwise refusals by name |
| 35 | an unsigned KV `Data` frame at a TLS node; a bare KV `SignedData` signature; a signed frame whose signer is not its sender; a certificate whose key was read by a byte-scan, or with no Ed25519 key | 2.33.0: unsigned and bare accepted for one release, counted; the scan removed — **refused since 2.34.0** (§40) | the tagged form every upgraded node writes — upgrade the fleet to 2.33 before 2.34 | No — counted (`kv_unsigned_frames_refused`, `kv_untagged_signatures_refused`, `kv_signer_mismatch`); `GossipConfig` gains a field (an exhaustive literal breaks) |
| 36 | an award without a close; an offer, report or assessment read from another requirement's stream; `award_of_verified` against the writable head; an unbounded blob store; any string as a run id | 2.33.0 (`mycelium-reason` 0.9.0) | `close(requirement, key, now_ms)` then award; `award_of_verified(requirement, declarer, resolve)`; `open_with_quota`; one bounded segment per run id | Partly — `TraceRecorder::new` returns `Result`, `award_of_verified` gained a parameter, `CommitmentRefusal` gained variants (`#[non_exhaustive]`); otherwise refusals by name (`NotClosed`, 507, 400) |
| 37 | nineteen public items (eighteen names) nothing in the repository references | 2.33.0 (deprecated, not removed) | none needed; open an issue to keep one — it is undeprecated in the next MINOR | **Yes** — `#[deprecated(since = "2.33.0")]` |
| 38 | a fractional, zero or past-an-hour `interval_secs`/`lease_secs`; a prompt `ns`/`name` that is empty or holds `/`; a caller envelope older than 300 s plus the drift bound; `GatewayPreflight::is_inert` | 2.33.0 (`mycelium-py` 0.2.11, `mycelium-ts` 0.2.5) | whole seconds in `1..=3600`; a one-segment prompt name; a fresh envelope (keep a provider's backlog under 300 s) | Partly — `PromptSkillError` gained `InvalidName`, `CallerError` `Stale`, `is_inert` warns; otherwise HTTP 400 `timer_out_of_range` / `invalid_prompt_name`, `stale` |
| 39 | a revoked key verifying at a KV, identity, consensus, envelope or knowledge verifier; a revocation signed by any key the node held; a certificate without `mycelium://<node>` | 2.33.0 | re-issue every node's certificate (`mycelium tls issue`, or a development node's next start); rotate before `identity/revoke` | Partly — `CoreCtx` and `RotationMaterial` gained fields; otherwise behaviour (a pre-row-Q certificate has no standing until re-issued; 422 on revoking the current key) |
| 40 | `kv_require_signed_frames` (an unsigned KV frame or a bare KV signature accepted at a TLS node); the counters `kv_unsigned_frames_accepted` / `kv_untagged_signatures` | 2.34.0 — §35's window closed | nothing: a TLS node refuses both whatever the setting says; read `kv_unsigned_frames_refused` / `kv_untagged_signatures_refused`; upgrade from 2.33.x, not 2.32 | **Yes** for code naming the field — `#[deprecated]`; otherwise no — a no-op, warned at `start()` when set; the two counters stay at zero |
| 41 | an identity this node cannot authenticate merged by default (a bare `sys/identity/{n}` key list, a legacy pair without a sealed record); `GOSSIP_REQUIRE_IDENTITY_PROOFS` read leniently | 2.34.0 (post-360 row S) | nothing from 2.33.x (2.3.0–2.31.x peers are unlearnable since 2.33.0 either way); `require_identity_proofs = false` re-admits only a node from before 2.3.0 | No — behaviour: a proofless (pre-2.3.0) peer's key is not learned (counted, `identity_anchor_conflicts`); a `GOSSIP_REQUIRE_IDENTITY_PROOFS` value other than `1`/`true`/`TRUE`/`yes`/`0`/`false`/`FALSE`/`no` (empty included) refuses by name |
| 42 | a soft-state re-assert written after shutdown began (between the sweep and the signal) | 2.34.0 | nothing — shutdown closes `CoreCtx::soft_state_gate` before its sweep | Only for an exhaustive struct literal of `CoreCtx` (it gained `soft_state_gate`) |
| 43 | a capability, requirement or group-provides `ns`/`name` that is empty, holds a `/`, or is `locality`/`self`; a group name holding a `/` | 2.34.0 | rename it: one segment each, and not the locality pair | No — behaviour: 400 at `capability/advertise` (`invalid_capability_name`) and `units/declare`; a node config fails to load; in process the handle writes nothing and a warning names it |
| 44 | `mycelium_core::tls::load_or_generate` / `generate_rotation` / `generate_rotation_after` without the key standing; `NodeStanding` without `counted`; TLS session resumption on the mesh | 2.35.0 (post-360 row Q's follow-up) | pass `Arc::clone(&ctx.key_standing)` (or `Default::default()` outside an agent) after the removed set | **Yes** for a direct caller of the three functions — one more argument — and an exhaustive `NodeStanding` literal; otherwise no — a reconnect is a full handshake, and a certificate whose key its node revoked is refused |
| 45 | a gateway caller envelope without an id (`n`), target (`o`) and v2 signature (`sn`) — a pre-row-E gateway's | 2.35.0 (post-360 row E) — accepted and counted for one release from a gateway without a fresh, signed `sys/caller-context-id/` marker | upgrade every gateway node; watch `caller_envelopes_without_id` (`GET /stats`) stop rising on every provider; a raw-signal loop calls `receive_gateway_caller` once per signal | No — behaviour: an envelope is served once, at its target; a replay (repeated, misaddressed, id stripped) is dropped unanswered and counted (`caller_envelopes_replayed`); two subscribers verifying one kind on one node no longer both serve; a bridged MCP call whose context fails verification is refused `-32022` |
| 46 | the A2A card at `/.well-known/agent.json`; the pre-0.2 `/a2a` methods `tasks/send` and `tasks/sendSubscribe`, and `skillId` as a send's parameter | 2.35.0 (post-360 row N) — served beside the replacements for one release | read the card at `/.well-known/agent-card.json`; send with `SendMessage` / `SendStreamingMessage` (or 0.3's `message/send` / `message/stream`), the skill in `metadata.skillId` and a mandate in `metadata._meta` | No — behaviour: the old path and methods answer as before; a task created by `message/send` answers `tasks/get` in 0.3's shapes; the refusal for another identity's task names `GetTask`/`CancelTask` too |
| 47 | an exhaustive `Rule { .. }` or `ContractCase { .. }` literal; an evaluator that wraps another and forwards only `evaluate` | 2.35.0 (post-360 row K) | build a `Rule` with `Rule::new` and its builders, and give a `ContractCase` `history: None` (or a history); a wrapping evaluator forwards `history_request` and `evaluate_with_history` | Yes for the literals (a new field); no for a wrapper — it compiles, and its limited rules decide `Indeterminate` |
| 48 | an exhaustive struct literal of `GossipConfig`, `OpenAiBackend` or `ServeDecl`; a `{:?}` of a `ServeDecl` showing its `api_key`; Z2's `api_key_env` refusal naming the variable | 2.35.0 (post-360 row L) | `..Default::default()` (or the new fields: `egress_credentials`, `credentials`, `credential`); read the section name in the refusal | **Yes** for an exhaustive literal — it will not compile; otherwise no — `Debug` prints `api_key: Some("<redacted>")`, and the refusal names the `[[serve]]` section and the field, not the variable |
| 49 | a unit file with a key or section the loader does not know — at the top level or in an `[[activation]]` | 2.35.0 (post-360 row M) | correct the spelling, or remove the key | No — behaviour: the file is refused at load, naming the key (`units/declare` answers 400, `wire-check` and a stem refuse it); it was silently dropped |
| 50 | a trace consumer or alert keyed on `prov.probe`'s `probe_failed` for a confined re-probe; a probe that replaces one of its own declared paths on every run | 2.36.0 (post-360 row M's follow-up, #641; `prov.probe` rule revision 3) | read the three new refusal reasons — `confinement_unavailable`, `confinement_failed` and `confinement_changed` — beside `probe_failed`, which now means only that the probe failed; move a step that replaces a declared path into the activation `command` | No — behaviour: a confined re-probe re-resolves a replaced path, a refused re-resolution is recorded by its own reason, and a probe that replaces its own declared path fails as `confinement_changed` ([§50](#50-provprobe-is-rule-revision-3-a-confined-re-probe-re-resolves-and-three-new-refusal-reasons-2360-post-360-plan-row-ms-follow-up-641)) |
| 51 | an exhaustive `ConfineDecl { .. }` literal; an exhaustive `match` on `activation_sandbox::Refusal`; a confined command relying on the stem's environment; two `[[activation]]`s for one `ns/name` | 2.36.0 (post-360 rows L and M, the activation egress proxy, #644) | `..Default::default()` for `ConfineDecl` (or `egress: None, env: Vec::new()`); a `_` arm, or `Refusal::EgressUnavailable`; name a needed variable in `[activation.confine] env`; merge duplicate activations | **Partly** — the literals and the `match` fail to compile; the behaviour changes do not ([§51](#51-an-activation-egress-proxy-confinedecl-gained-two-fields-and-profile-one-refusal-a-variant-2360-post-360-plan-rows-l-and-m)) |
| 52 | an exhaustive `Rule { .. }` literal; an evaluator adapter held to the contract suite that cannot express `PolicyClause::ForbidClassAt`; a `mycelium-reason` caller matching `RouteError` exhaustively or building `Routed`; a client relying on the façade answering `403` at the first refused provider | 2.36.0 (post-360 row R) — also: an `llm-meta` ad from a gateway client is `403 reserved_namespace`; `GET /gateway/rpc/serve/{kind}` for `llm.invoke`, `mcp.invoke`, `skill.invoke`, `rpc.result` or `bulk.result` is `403 protected_kind`, for a kind the node serves in process `403 served_in_process`, and an in-process registration closes client streams on its kind; a classifying router routes nothing without an evaluator; a catalogue entry providing `llm-meta/…` is never installed; on a classifying router a caller with no bound floor cannot declare below the default class, and the header given twice or to a router that classifies nothing is `400` | `Rule::new` and its builders; decline the five `route_*` cases in `declared_limits` or express them; a `RouteError::Unclassifiable` arm; read `refused` / `data.refused_destinations` | Yes for the literals and the `match`; no for the façade — a refused provider is now passed over for the next, and `403` comes only when every candidate is refused |
| 53 | an exhaustive `Rule`, `HistoryLimit`, `HistoryView`, `HistoryInput` or `mycelium-core` `KvStore` literal; an evaluator that wraps another and forwards only `evaluate`, `history_request` and `evaluate_with_history`; a fleet-consensus-limited request's position in an `rpc_rx` stream under provider enforcement | 2.36.0 (post-360 row K2; `ae.preflight` is catalogue revision 4) | `Rule::at_most(..)` and `.scoped(scope, counter_id)`; `fleet: Vec::new()` (and `seats: Vec::new()`) in a view or input literal; a wrapper forwards `fleet_counters` too | **Yes** for the literals (a new field); `HistoryScope` was already `#[non_exhaustive]`, so a `_` arm takes the new scopes; no for a wrapper — it compiles, and its fleet-limited rules decide `Indeterminate`; no for the order — behaviour |
| 54 | `mycelium_core`'s `CoreCtx::gossip_txs`, `WriterEntry::tx`, `writer::get_or_spawn_writer` / `request_state`, `run_peer_writer`, and `framing::dispatch_gossip_send` / `dispatch_gossip_try_send` / `gossip_shard_fill` in their old shapes | 2.36.0 (the shutdown-sweep fix, #650) | `GossipTxs::new(senders, Unsent::default())`; pass `gossip_txs.unsent()`; wrap a shard receiver in `CountedRx::new(rx, unsent)` | **Yes** — every use is a type error; code that only uses `GossipAgent` is unaffected ([§54](#54-mycelium-cores-outbound-path-is-counted-its-channel-types-changed-shape-2360-the-shutdown-sweep-fix)) |
| 55 | a fleet-scoped limit (`HistoryScope::FleetConsensus` / `FleetTally`) over more than 1 024 seats, or over a window of zero or more than 24 hours | 2.37.0 (row K2's bounds) | a per-point limit, or a fleet limit within `MAX_FLEET_SEATS` / `MAX_FLEET_WINDOW_MS`; check a policy at load with `check_fleet_bounds` or `FleetCounter::try_new` | **No** — it builds, and every request its rule covers decides `Indeterminate`; **yes** for a `ContractCase` or `Report` literal (a new field) ([§55](#55-a-fleet-limit-is-bounded-at-most-1-024-seats-a-window-of-at-most-24-hours-2370-post-360-plan-row-k2s-bounds)) |
| 56 | a `FleetTally` rule reading a member's entries this node holds without its heartbeat as zero, or counting a forged (future) time as a permit | 2.37.0 (row K2, #656) | nothing to migrate: such a member is unknown coverage while its entry is inside the window plus the staleness and drift bounds | **No** — a tally rule can decide `Indeterminate` where it admitted before, for at most that window ([§56](#56-a-members-tally-entries-without-its-heartbeat-are-unknown-coverage-not-zero-2370-post-360-plan-row-k2)) |
| 109 | a struct literal of `GossipConfig`, `TlsConfig`, `GatewayTlsConfig` or `OidcConfig` outside `mycelium-core`, with or without `..Default::default()` | 2.41.0 (critique plan CR12) | `let mut c = X::default();` and assign the fields | **Yes** — `E0639`; a field added later then breaks nothing ([§109](#109-gossipconfig-tlsconfig-gatewaytlsconfig-and-oidcconfig-are-non_exhaustive-build-one-with-default-and-assignment-2410-critique-plan-row-cr12)) |
| 126 | a `SystemStats`, `CoreCtx` or `WriterEntry` literal; a direct `run_peer_writer` call; `max_connections_per_source` at 1 per address for nodes running the control lane | 2.41.0 (B1, PR 1) | add the new fields and arguments; a per-source cap of at least 2 per node, or `control_lane = false` | **Yes** for the literals and the call; **no** for the cap — a refused lane falls back to the shared path, counted ([§126](#126-a-control-lane-a-second-connection-per-peer-for-the-closed-set-of-control-kinds-behind-control_lane-on-by-default-max_connections_per_source-must-allow-two-per-node-behind-one-address-2410-b1-pr-1)) |
| 128 | a live log consumer (`subscribe_log`, `GET /gateway/overlay/log/subscribe`, the SDKs' `subscribe_log` / `subscribeLog`) that assumes stamps only rise, or resumes from `entry.hlc + 1` | 2.41.0 (engineering review ER8) | dedupe by what you handled, not by "stamp went up"; resume from `entry.hlc` inclusive | **No** — entries it used to miss now arrive, some with a lower stamp ([§128](#128-a-live-log-subscription-delivers-every-entry-once-a-late-entry-arrives-out-of-stamp-order-2410-engineering-review-er8)) |
| 129 | code that parses `mailbox/` keys itself, or a receiver older than its senders | 2.41.0 (engineering review ER1) | parse `{hlc:016x}` then an optional `/{sender}`; upgrade receivers before or with senders | **No** — an older receiver delivers a new writer's event with `hlc_ts == 0` ([§129](#129-a-mailbox-key-names-its-sender-mailboxtargetkindhlc016xsender-a-consumed-events-delete-is-handed-to-the-wal-2410-engineering-review-2026-11-26-er1)) |
| 130 | code or dashboards that assume a governed or electorate group's members never project into `gcap/` or write group-requirement opacity, or that a node left by hand keeps projecting | 2.41.0 (engineering review ER9) | read group providers from `gcap/` as members' own projections; under `abstain_when_opaque` or `count_opaque_as_absent`, expect such members' opacity to count | **No** — a behaviour change only ([§130](#130-a-governed-groups-member-projects-its-provides-and-tracks-its-requires-a-drained-member-stops-an-ineligible-member-does-not-project-2410-engineering-review-er9-r10-01)) |
| 131 | code, tests or dashboards that expect a fresh tuple space or blackboard's ids to start at 0, or to be small | 2.41.0 (engineering review ER3) | treat ids as opaque `u64`s (they stay below 2^53); assert relative to the first id | **No** — a behaviour change only ([§131](#131-a-fresh-tuple-space-or-blackboard-does-not-start-its-ids-at-0-2410-engineering-review-er3-r4-01)) |
| 132 | an `Installed` implementation whose `Drop` does not stop serving; code that drops a `Provisioner` (or a stem) and expects its installs to keep serving | 2.41.0 (engineering review ER5, PR 1) | stop serving on drop, or override `Installed::retire`; keep the `Provisioner` alive for as long as its installs should serve | **No** — `retire` is defaulted; the change is behaviour ([§132](#132-a-dropped-or-shut-down-provisioner-stops-what-it-installed-installedretire-defaulted-an-installed-must-stop-serving-when-dropped-2410-er5-pr-1-r14-01)) |
| 133 | code or dashboards that read a schedule's `sched/{id}/last/{node}` entry and expect it never to go down; a destination that keys a schedule's effect by slot across a phase change | 2.41.0 (engineering review ER2) | expect a replaced entry when no reader would count it; `mycelium_core::ops::kv_set_reporting` is new | **No** — a behaviour change and one additive function ([§133](#133-a-schedules-own-last-entry-is-replaced-when-no-reader-would-count-it-never-lowered-holds-within-one-declaration-2410-the-engineering-review-of-2026-11-26-er2)) |
| 134 | code or dashboards that expect a second `put_keyed` / `complete_keyed` under one key to replace the first, `taken <= admitted`, or `waiters` to exclude `take_by_key` workers | 2.41.0 (engineering review ER7) | expect a FIFO queue per key; read `taken` as deliveries (redeliveries included); `waiters` now counts keyed waiters | **No** — a behaviour change only ([§134](#134-tuple-space-items-and-workers-under-one-correlation-key-queue-in-arrival-order-taken-counts-each-delivery-once-keyed-workers-count-in-waiters-2410-engineering-review-er7--r11-03-r11-10-r11-11)) |
| 135 | a node, or code driving `Provisioner::provision_round`, that ran two builds of one capability name side by side (two catalogue lines for one `{ns}/{name}`, each a different artifact); a decision-trace reader matching `already_started_this_round` | 2.41.0 (engineering review ER4, R12-01) | one line per name, or expect the second line to wait — it installs once the first build's entry leaves the map (a withdraw, a shed, a probe failure, a failed install, a stop); read `capability_already_held` | **No** — behaviour and trace reasons ([§135](#135-one-capability-name-runs-one-build-per-provisioner-a-second-catalogue-line-for-the-name-waits-2410-er4-r12-01)) |
| 136 | code that calls `BoardStore::discard` or `post_with_id` directly and relies on an absent id being forgotten, on a re-post of a held id being logged again, or on a post of an acked id being applied | 2.41.0 (engineering review ER6) | read `remembers_acked` / `refused_acked`; a board that must take an id again needs a new id, which is the rule | **No** — a behaviour change only ([§136](#136-a-blackboard-remembers-the-ids-it-acked-and-a-mirror-acts-on-them-2410-engineering-review-er6-r11-01-r11-04)) |
| 137 | code that registered one name twice on one node — two `declare_requirement`s of one filter, a replacement `advertise_capability`, `register_prompt_skill` or `register_mcp_tool` before dropping the old handle — and relied on the first drop withdrawing the name; a stem or `units/declare` given a unit with two `[[requirement]]`s of one name and different filters; a `CoreCtx` literal | 2.41.0 (engineering review ER10; R6-06, R10-03, R21, R22) | drop every handle of the name to withdraw it; one filter per name in a unit file; add `soft_state_holders` to the literal; build `run_kv_persist_task`'s future where you spawn it | **No** — behaviour, and a refusal by name at the declaring doors; **yes** for the literal ([§137](#137-a-handle-withdraws-only-its-own-registration-of-a-name-the-last-one-tombstones-it-2410-er10)) |
| 138 | TypeScript code that caught `AbortError` from an `sseStream` (or `scheduleRuns`, or a signal, mailbox, grant or log stream given a `signal`) to learn it was aborted; a `PromptSkillClient` call that ran longer than its timeout; a tool result holding a BigInt; a `Blackboard`, `TupleSpace` or `Wiki` call that ran longer than 30 s; a void Eve tool's reply read as `{"type":"text"}`; code that read a failed `declareEveAgent`'s error as a plain `Error` | 2.41.0 (engineering review ER27; `mycelium-ts`) | read the stream's end as the abort; pass `timeoutMs` to the client; read `EveDeclareError.unit` | **No** — behaviour, one option and one error class ([§138](#138-the-typescript-sdk-every-request-has-a-deadline-an-aborted-stream-ends-eves-void-result-and-interrupted-declaration-2410-engineering-review-er27)) |
| 139 | code that read a `langgraph-checkpoint-mycelium` tuple's `pending_writes` in `(task_id, idx)` order, or paged `list(before=…)` across namespaces or threads and relied on rows newer than the cursor being left out; a Strands deployment that read an id to reserve it | 2.41.0 (engineering review ER28) | expect LangGraph's own order; read `before` as a position in the scan; create a session to reserve its id | **No** — behaviour only ([§139](#139-the-python-adapters-langgraph-pending-writes-in-writes_sort_key-order-and-a-before-cursor-on-the-full-key-a-strands-read-claims-nothing-2410-engineering-review-er28)) |
| 140 | an exhaustive `match` on `schema_evolution::MigrationError`; code that relied on `migrate_value` / `migrate_payload` returning `Ok` for a payload a `Rename` or `Default` does not fit, on `Coerce` to `number` giving a float, on `list_schemas` listing `migrations/…`, on publishing a schema id under `migrations/`, or on every `FsStore::write_page` moving the CAS versions | 2.41.0 (engineering review ER30) | add a `_` arm (and a `RuleConflict` one); read integers as integers; keep schema ids out of `migrations/` | **Partly** — a new `MigrationError` variant, and the enum `#[non_exhaustive]` (an exhaustive match breaks); otherwise behaviour ([§140](#140-schema-migrations-report-a-rule-the-payload-does-not-fit-an-integer-string-coerces-to-an-integer-migration-records-are-not-schemas-an-identical-wiki-rewrite-publishes-nothing-2410-engineering-review-er30)) |
| 141 | a client of `POST /gateway/artifacts/publish` that read `503 not written` as "the line is not in the catalogue" | 2.41.0 (engineering review ER12, R15-01) | read the receipt fields on the `200`; `503` now means nothing was applied; `409 superseded` that a newer value holds the key — do not retry blindly (*corrected 2026-12-05:* a store at its entry cap is `507 store_full`, ER43, [§175](#175-a-write-the-nodes-own-store-refuses-is-answered-store_full-and-is-neither-appended-nor-gossiped-2410-engineering-review-er43)) | **No** — additive fields, and a `503` that was wrong is a `200` ([§141](#141-the-artifact-publish-route-answers-with-its-receipt-2410-er12)) |
| 142 | code that reads a hosted WASM tool's `tools/{name}/{node}` value as `{description, inputSchema}`; an MCP client of a hosted tool whose output begins `component-error:` or `host-error:` | 2.41.0 (engineering review ER23, R22, R12-04) | read the value as the arguments' JSON Schema, its `description` at the top level; a gateway's `tools/list` unwraps the old envelope | **No** — a value shape, read either way by the gateway ([§142](#142-a-hosted-tools-registration-is-its-arguments-schema-and-its-result-is-classed-by-its-outcome-2410-er23)) |
| 143 | code that called `OpenAiBackend::complete` and took `Ok("")` for a completion with no choice or a null `content` (a refusal); a client of `/gateway/llm/call` or `/gateway/llm/stream` that read `output: null` or an empty `done` | 2.41.0 (engineering review ER24, R20; decision D7's first PR) | expect `LlmError::Api` from the backend, `502 no_output` from the call and a `no_output` error event from the stream; a refusal's text is relayed in D7's second PR | **No** — an error where an empty answer was invented ([§143](#143-an-llm-reply-with-no-content-is-an-error-not-an-empty-answer-2410-er24)) |
| 144 | a node whose catalogue carries several lines of one name (editions, attributes) and whose requirements ask for one; a decision-trace reader of `prov.demand_response` | 2.41.0 (engineering review ER20, R12-02) | expect the line a requirement's filter matches to be installed, and `no_matching_demand` (rev 3) for a line no requirement asks for; `CapabilitiesHandle::requirement_filters` is new | **No** — behaviour, a trace reason and one additive method ([§144](#144-the-demand-pass-installs-the-line-a-requirement-asks-for-2410-er20)) |
| 145 | an operator who withdrew a librarian's whole catalogue by deleting its manifest; code that read a stage directory's `.part-{hex}-{pid}-{seq}` names; two stems on one host or one placement root sharing a default stage; a stem whose existing stage is `<placement_root>/stage` | 2.41.0 (engineering review ER18, R13-01–R13-05) | withdraw with an **empty** manifest (an absent one is skipped and counted, `mycelium_artifact_librarian_manifest_absent_total`); parts are `.part-{hex}-{nonce}-{seq}`; the default stages are per node, `$TMPDIR/mycelium-librarian-stage-<node>` and `<placement_root>/stage-<node>` (what was staged under `<placement_root>/stage` is pulled again once; remove that directory) | **No** — behaviour and a file name ([§145](#145-an-absent-manifest-is-skipped-not-a-withdrawal-a-stage-sweeps-an-earlier-runs-parts-2410-er18)) |
| 146 | a filter whose `ne` constraint relied on matching an attribute of another type; code that relied on a ranked resolve keeping scan order for a NaN, an integer beside a float, or values of several types | 2.41.0 (engineering review ER14; R10-11, R7-07; `cap.match` revision 4) | give the constraint the attribute's type; expect a ranking to order numbers by value, NaN after them, other types after numbers in a fixed order, missing last | **No** — behaviour only ([§146](#146-a-ranking-is-a-total-order-and-ne-fails-across-types-2410-engineering-review-er14)) |
| 147 | a script or dashboard reading `mycelium declare`'s output that treats a 5xx from the gateway as `rejected`, expects a `retracted` event to hold only `retracted` and `failed`, or expects a skill template to outlive Ctrl-C | 2.41.0 (engineering review ER13; R10-02, R10-05, R10-12) | read a transient gateway failure as `error` (retried at the next tick); read `skills_deleted` / `skills_failed`; keep a template that should outlive the watch out of `skills/` | **Yes** for a pattern naming every field of `declare::Tick::Rejected` (it gained `not_enforced` and `warnings`); otherwise behaviour, and additive fields within `mycelium.declare/1` ([§147](#147-mycelium-declare-keeps-track-of-what-it-declared-2410-engineering-review-er13)) |
| 148 | code that reads `watch_capabilities`, `watch_requirement`, `watch_wiring` or `watch_demand` and relied on a quiet provider staying until another write | 2.41.0 (engineering review ER15; R10-07) | expect a `Removed` (or an unwired, unsatisfied or provider-less status) once a quiet provider's three-interval window passes | **No** — behaviour; `RequirementStatus` gains `PartialEq` ([§148](#148-a-standing-watch-learns-of-an-expiry-2410-engineering-review-er15)) |
| 149 | a fleet tuning or timing intent published to adjust one field while relying on an earlier intent's other fields staying applied; a dashboard reading `governed_group_thrash` for a steady group beside a flapping one; a publisher of a membership intent with `min > max` | 2.41.0 (engineering review ER31; R9-03, R9-06, R9-10) | publish the whole intent you want in force each time; read `GroupStatus.flaps`; give the band `min <= max` | **No** — behaviour; `publish_membership_intent` answers `false` and the route 400 for an inverted band ([§149](#149-the-governors-a-fleet-intent-replaces-a-thrash-is-per-group-an-inverted-band-governs-nothing-2410-engineering-review-er31)) |
| 150 | code that counts a key subscriber's or prefix watcher's wake-ups as changes, or that reads `apply_and_notify_reporting`'s answer for a re-applied tombstone | 2.41.0 (engineering review ER17) | expect no wake-up and `AlreadyCurrent` for the identical tombstone | **No** — a behaviour change only ([§150](#150-an-identical-tombstone-is-not-a-new-change-alreadycurrent-and-no-watcher-wakes-2410-engineering-review-er17-r8-06)) |
| 151 | a reader of `agent/{node}/policy` that parses `state_timeouts` keys with serde's derived enum form | 2.41.0 (engineering review ER11) | read each key with `ExecutionState::from_kv_str`; `AgentPolicy`'s own `Deserialize` does | **No** — the keys of unit states are unchanged; data-carrying states, never published before, now appear ([§151](#151-the-agents-own-records-reach-the-wal-a-policys-timeouts-on-data-carrying-states-are-published-under-the-states-kv-form-2410-engineering-review-er11)) |
| 152 | a blackboard read or claim that put `eq` and `present` (or two `eq`s) on one key and relied on the later winning; a primary older than its clients | 2.41.0 (engineering review ER29) | one constraint per key, or expect all of them to hold; upgrade primaries with clients | **No** — a behaviour change; an older primary reads two different equalities on one key as the last ([§152](#152-a-blackboard-predicates-constraints-on-one-key-all-hold-2410-engineering-review-er29-r11-02)) |
| 153 | a `match` on `ConsensusResult` from `cluster_propose` / `group_propose` / `propose` that reads `Superseded` for a re-proposal of the decided value | 2.41.0 (engineering review ER29) | handle `AlreadyDecided` as "the slot holds my value; nothing was proposed" | **No** — the enum is `#[non_exhaustive]`, so a `_` arm takes it silently ([§153](#153-an-identical-consensus-re-proposal-is-consensusresultalreadydecided-2410-engineering-review-er29-r11-06)) |
| 154 | a `Divergence` or `Comparison` struct literal; code that reads `Record::index` as a count of accepted records; a reader of `explain`'s JSON with a closed schema | 2.41.0 (engineering review ER32) | add `indeterminate` to the literal; read `index` as the line or frame from 0; accept the additive `other_attempt` and `indeterminate` keys | **Yes** for the literals; **no** otherwise ([§154](#154-the-evidence-readers-a-chain-joins-on-the-attempt-an-index-is-a-position-a-comparison-keeps-its-fields-a-dropped-input-is-indeterminate-2410-engineering-review-er32)) |
| 155 | an exhaustive `match` on `mycelium_sim::TraceError`; a directory holding a bundle plus files the bundle format owns but this bundle does not write | 2.41.0 (engineering review ER33) | add the `Unwritable` arm; keep foreign files out of `witness.json` and the attachment names | **Yes** for the `match`; **no** otherwise ([§155](#155-the-simulator-a-bundle-replaces-a-used-directory-a-trace-refuses-what-it-cannot-write-2410-engineering-review-er33)) |
| 156 | a provisioner install, or a stem's, that runs longer than an hour; a `HostsDecl` struct literal without `..Default::default()`; an `HttpLibrarySource` request that waits more than 30 s between reads | 2.41.0 (engineering review follow-up ER4-F1) | set `[hosts].install_deadline_secs` (or `Provisioner::set_install_deadline`) above the longest install you run; `HttpLibrarySource::with_read_timeout` for a slower store | **No** — a behaviour change, an additive field and two constants ([§156](#156-an-install-is-bounded-by-a-deadline-an-hour-by-default-the-http-source-bounds-each-read-2410-engineering-review-follow-up-er4-f1)) |
| 157 | a catalogue line whose capability name ends `.shadow`; a trace reader of `prov.demand_response` rev 3 or `prov.presence_floor` rev 4 | 2.41.0 (engineering review follow-up ER4-F2) | rename the capability; read `reserved_name` and `prov.install`'s `panicked` | **No** — behaviour and trace reasons ([§157](#157-a-capability-name-ending-shadow-is-refused-an-install-task-that-panics-releases-its-reservation-2410-engineering-review-follow-up-er4-f2)) |
| 158 | code that relied on a withdrawn blob install's late `uninstall` removing `{place}/{hex}` whatever else had placed it since | 2.41.0 (engineering review follow-up ER5-F2) | nothing: the file is removed by the install that owns it | **No** — a behaviour change only ([§158](#158-a-stale-blob-install-removes-only-the-file-it-owns-2410-engineering-review-follow-up-er5-f2)) |
| 159 | code that calls `ArtifactRuntime::install` itself (`WasmComponentRuntime`) and expects the returned install to serve; an `Installed` implemented outside this crate that serves from `install` | 2.41.0 (engineering review follow-up ER5-F1) | call `Installed::activate()` on the install to start serving; move start-of-serving into `activate` | **No** — `activate` is defaulted; the change is behaviour ([§159](#159-an-install-serves-only-once-its-reservation-is-confirmed-installedactivate-defaulted-2410-engineering-review-follow-up-er5-f1)) |
| 160 | a stem unit with two `[[serve]]` sections of one `ns/name` whose `endpoint`, `model`, key, `max_tokens` or `temperature` differ | 2.41.0 (engineering review, bucket C) | give both sections the same settings, or different names | **No** — the stem refuses to start, by name ([§160](#160-two-serve-sections-of-one-name-with-different-settings-are-refused-at-a-stems-start-2410-engineering-review-bucket-c)) |
| 161 | code that builds a `KvState` literal or inserts into `KvState::subscriptions` directly | 2.41.0 (engineering review ER8-F1) | wrap the sender in an `Arc`; subscribe through `KvHandle::subscribe`, `ops::kv_subscribe` or `store::subscribe_key_watch` | **Yes** for a direct insert; **no** for the subscribe paths ([§161](#161-the-per-key-watch-map-holds-arc-wrapped-senders-a-per-key-subscription-survives-an-eviction-and-starts-from-the-stores-value-2410-engineering-review-er8-f1)) |
| 162 | code or dashboards that write a live `grp/` entry with an empty value and expect the governor or the fleet snapshot not to count it; a reader that expects no `sys/load/{self}/group-req/…` tombstone for a requirement never opaque | 2.41.0 (engineering review ER9-F2) | write a tombstone to leave; ignore the extra tombstone | **No** — a behaviour change only ([§162](#162-a-groups-projection-keys-are-registrations-a-live-empty-grp-value-is-a-member-everywhere-2410-engineering-review-er9-f2)) |
| 163 | code that joins an emergent group by hand and expects the watcher to leave it when the node's capabilities stop matching | 2.41.0 (engineering review ER9-F3) | leave it by hand | **No** — a behaviour change only ([§163](#163-the-emergent-group-watcher-leaves-only-the-membership-it-projected-2410-engineering-review-er9-f3)) |
| 164 | code or tests that expect a fresh tuple space or blackboard's first id to be the clock's ms × 1024 exactly; a mirror fed records naming ids at or past 2^53; code that matches on `TupleError` or `BlackboardError` (each gains `IdSpaceExhausted`) | 2.41.0 (engineering review ER3-F1) | treat ids as opaque; ids stay below 2^53 | **No** — a behaviour change only ([§164](#164-a-fresh-id-base-carries-a-discriminator-an-id-past-253-is-refused-2410-engineering-review-er3-f1)) |
| 165 | a deployment that relied on a `GitStore` `publish` after another writer's push keeping a page this store had removed, or laying every one of this store's files over the remote's (a whole-tree store reverted the other writer's edits) | 2.41.0 (engineering review ER39; R23 wiki) | nothing to do: a removal reaches the tip; to bring a page back, write it again | **No** — behaviour only ([§165](#165-a-git-stores-publish-keeps-its-removals-and-the-other-writers-edits-2410-engineering-review-er39)) |
| 166 | code that parsed a wiki proposal key as `{node}-{n}`, relied on `Wiki::new_section_id` returning the same id until the next `propose`, or on a curator merging a creation into a section that already had its id | 2.41.0 (engineering review ER40; R27 wiki) | treat proposal keys and section ids as opaque; mint one id per new section, or call `Wiki::propose_new` | **No** — behaviour; `Wiki::propose_new`, `Wiki::propose_create`, `Wiki::section_id_remints` and the proposal's `create` field are additive ([§166](#166-a-wiki-section-id-and-a-proposal-key-are-fresh-a-creation-is-never-merged-2410-engineering-review-er40)) |
| 167 | an `FsStore` caller that wrote a page with a `sec` path component, a component shaped like `name.v1.json`, or a section id `manifest`; an `FsStore` caller that wrote pages differing only in case (`Notes`, `notes`); a `GitStore` caller that wrote a page under a directory component ending in `.md`; a reader that relied on such a page missing from `list_pages` and `query` | 2.41.0 (engineering review ER41; R23 wiki) | rename the page (copy it, then `remove_page` the old path — for a rename that changes only case, `remove_page` the old page first, then write the new one, since the new spelling is refused while the old one is there); give the section another id | **No** — behaviour; the write is refused with `WikiError::BadPath`; `WikiStore::check_write_path` (defaulted), `Wiki::path_refusals`, `Wiki::check_proposal_path` and `FsStore::case_refusals` are additive ([§167](#167-fsstore-refuses-a-page-path-that-names-its-own-layout-2410-engineering-review-er41)) |
| 168 | a deployment that relied on the no-LLM curator skipping a proposal whose text occurs inside the section, or trimming the whitespace at a proposal's start and end | 2.41.0 (engineering review ER42; R27 wiki) | nothing to do; send a repeat as the same whole paragraphs to have it skipped | **No** — behaviour only ([§168](#168-the-append-merge-dedupes-by-whole-paragraph-and-keeps-indentation-2410-engineering-review-er42)) |
| 169 | a fleet that cancels calls: each gateway opens a second connection to a provider it cancels a call at, and a provider one back | 2.41.0 (B1, PR 2) | a `max_connections_per_source` of at least 2 per node, or `control_lane = false` on both ends (gateways and providers) | **No** — behaviour; a cancel can now overtake its call and is answered `NotRegistered` there ([§169](#169-the-cancel-forward-and-its-reply-ride-the-control-lane-a-gateways-cancel-opens-a-second-connection-to-the-provider-2410-b1-pr-2)) |
| 170 | code or dashboards that relied on one WAL sync per synced record, or on a failed `sync()` leaving the KV WAL's writer accepting appends | 2.41.0 (identity-and-lifecycle §9 O11, PR 1) | nothing to change; after a failed sync the writer refuses appends until a snapshot repairs the file — watch `/health`'s `persistence.wal_refusing_appends` | **No** — a behaviour change only ([§170](#170-the-kv-wals-writer-commits-what-is-queued-under-one-sync-a-failed-sync-poisons-it-2410-identity-and-lifecycle-9-o11-pr-1)) |
| 171 | a reader of `mycelium doctor`'s effective configuration (text or `mycelium.doctor/1`) that took `default` to mean "not set": a field the file writes at its default value now reads `file`, and one a set `GOSSIP_*` variable overrides with the value it already had reads `env` | 2.41.0 (engineering review ER46; R25) | nothing to do; read `source` as the layer that set the field | **No** — behaviour; `doctor::Presence`, `doctor::file_keys`, `doctor::effective_fields_present` and `GossipConfig::ENV_OVERRIDES` are additive ([§171](#171-doctor-names-the-layer-that-set-a-field-not-the-layer-whose-value-differs-2410-engineering-review-er46)) |
| 172 | a script that runs a `mycelium` subcommand, `mycelium-artifact`, `mycelium-stem` or `skillrunner` with an option that takes a value and has none (last on the line, or followed by another option: `--…`, or `-` and one ASCII letter such as `-c`; a negative number and a lone `-` are values) — `wire-check … --library` checked without the library; a script that reads exit 2 from `mycelium tls … --help` or `mycelium dev … --help`; a script that ran `mycelium-artifact verify` or `list` on a directory or store URL with no manifest and read exit 0; a script that passed a value spelt `-` and one letter (`--host -c`) | 2.41.0 (engineering review ER47; R24, R26) | give the option its value, or drop it | **No** — the run is now refused, exit 2 (the node's own `-c`/`-p`/`--host`/`-r`: its error, exit 1), naming the option; `--help` is exit 0 ([§172](#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47)) |
| 173 | a reader of `mycelium wire-check --format dot` that matched node ids by the unit's bare name (`"planner"`), `"group g"`, `"artifact …"`, `"lane l"` or one shared `"∅"`; a reader of `mycelium rules`' Markdown that followed a link to a rule another crate registers | 2.41.0 (engineering review ER47's low items; R24, R27) | match the ids `unit:`, `group:`, `artifact:`, `lane:` and `unbound:…`; the labels still show the names | **No** — output only ([§173](#173-wire-checks-dot-node-ids-name-their-kind-and-mycelium-rules-links-only-to-rules-it-holds-2410-engineering-review-er47)) |
| 174 | a `skillrunner` manifest with `[capability.policy] max_concurrent = 0`, or above tokio's `Semaphore::MAX_PERMITS` | 2.41.0 (engineering review ER48; R28) | omit `max_concurrent` for no limit, or give it a value from 1 | **No** — the manifest is refused at load, by name, before the node starts; an omitted `max_concurrent` (which panicked after advertising) is now no limit ([§174](#174-skillrunner-an-omitted-max_concurrent-is-no-limit-0-and-a-value-past-the-limit-are-refused-at-load-2410-engineering-review-er48)) |
| 175 | a client of `POST /gateway/kv` or `/gateway/kv/quorum` (or `govern/topology-override`, the prompt `PUT`, an MCP call whose mint is refused) that read success or `call_mandate_not_durable` on a node with `max_store_entries`; code that builds a `KvStore` literal (new field `reserved_slots`); an operator relying on a restart to drop entries over a lowered cap; Rust code that read `set_with_receipt`'s, `set_requiring_sync`'s or `commit_prepared`'s `Ok` with `application: Refused`; code that relied on a write the store refused still being appended to the WAL or gossiped | 2.41.0 (engineering review ER43) | handle `507 store_full` (or `ReceiptError::StoreFull`) as *not written here*: make room, or write elsewhere | **Yes** for a `KvStore { … }` literal (missing field `reserved_slots`, a compile error); **no** otherwise — a behaviour change, and `ReceiptError` and `GatewayDispatchError` are `#[non_exhaustive]`, so a match already has a wildcard arm ([§175](#175-a-write-the-nodes-own-store-refuses-is-answered-store_full-and-is-neither-appended-nor-gossiped-2410-engineering-review-er43)) |
| 176 | a client of `POST /gateway/scatter` that sent a `targets` list with an entry that is not a node address, an empty list, or a `min_ok` above the list's length | 2.41.0 (engineering review ER44) | send only `host:port` strings, at least one | **No** — a `400 invalid_targets` where a `504` or a partial scatter was answered ([§176](#176-a-scatter-with-a-bad-or-no-address-is-refused-whole-400-invalid_targets-2410-engineering-review-er44)) |
| 177 | a recording replayed under the scheduler seam's paused clock (feature `sim`) that read a ticker's tick times | 2.41.0 (engineering review ER45) | nothing: the times are now the recording's | **No** — off in every shipped build ([§177](#177-a-replayed-ticker-keeps-tokios-deadlines-2410-engineering-review-er45)) |
| 178 | code that matched `RpcError` exhaustively, or read every failed RPC as `Timeout`; a client of `/mcp`, `/a2a` or the raw gateway routes that read every failed call as `-32000` / `504` timeout; a dashboard of a gateway's `dropped_frames` that read a call's lost request there | 2.41.0 (#864) | handle `RpcError::NotSent` (a `_` arm already does) and `not_sent` (`-32028`, `503`) as *nothing ran, safe to retry*; read `GET /stats` `rpc_requests` | No — `RpcError` is `#[non_exhaustive]`; a client sees a new code |
| 179 | code that drops a `Stem` and expects its `[[activation]]` re-probes, its `[[serve]]` skills or its mesh peer-serve to keep running | 2.41.0 (engineering review ER5, PR 2) | keep the `Stem` alive for as long as they should run | **No** — a behaviour change only ([§179](#179-a-dropped-stem-ends-its-re-probe-serve-and-peer-serve-tasks-an-aborted-re-probe-round-starts-no-queued-probe-2410-engineering-review-er5-pr-2)) |
| 180 | a reader of a gateway's cancel-forward counters, or a test, that expected an attempt every 500 ms (four inside *F* = 2 s, ten while the receipt waits) and up to 24 attempts; a reader of a provider's `control_late_duplicates` or `caller_envelopes_replayed` that counted a gateway's re-sent cancel-forwards there | 2.41.0 (identity-and-lifecycle §9 O14) | read the back-off (500 ms doubling to 30 s, at most 16 attempts; three inside *F*) and the new `call_cancel_forwards` counters | **No** — behaviour; `MAX_CANCEL_FORWARD_ATTEMPTS` is crate-private ([§180](#180-a-cancel-forward-is-signed-once-and-re-sent-on-a-back-off-a-provider-answers-an-exact-repeat-from-its-own-answer-2410-identity-and-lifecycle-9-o14)) |
| 181 | a client of `/gateway/llm/call`, `/gateway/llm/stream`, the raw doors of a registered door kind (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`), `/gateway/shard/emit`, `/gateway/federation/call` or a companion's door that read a grant as spent after the gateway refused the call before sending; a federation client that read `sent: false` after a repeatable call's egress refusal or pin mismatch | 2.41.0 (#872) | retry under the same grant, once, at the same gateway; read a repeatable call's egress or pin refusal as `delivery: "unknown"` | **No** — behaviour only ([§181](#181-a-grants-use-is-given-back-at-the-llm-doors-the-raw-doors-the-federation-call-and-a-companions-door-when-the-gateway-refused-before-sending-2410)) |
| 182 | code that builds `SystemStats` with a struct literal; a dashboard or alert on `gossip_signals_rejected_total` (the Grafana panel's `rate(...)`) tuned to its old near-zero reading | 2.41.0 (#873) | add the five fields (`signals_shed_inbound`, `signals_shed_local`, `signal_forwards_dropped`, `signal_emits_unqueued`, `consensus_signal_drops`); re-baseline the rate against a loaded node — it now counts every load-shed | Yes for the literal; no for the metric's meaning |
| 183 | a reader of `consensus_signal_drops` or `signals_shed_*` that expected consensus kinds to be shed under load; a test that forced a consensus shed | 2.41.0 (stacked on #873) | nothing: consensus messages are no longer shed; a full channel still drops one, counted (`handler_full`, `forward_full`, `outbound_unqueued`) | No |
| 184 | a dashboard or alert on `dropped_frames` (or `gossip_frames_dropped_total`) tuned to its old, narrower meaning; code that builds `WriterTiming` or `WriterEntry` with a struct literal, or calls `mycelium_core::writer::run_peer_writer` | 2.41.0 (#867's enumeration) | read `frames_fate_unknown` beside `dropped_frames`; add `fate_unknown` / `dropped_on_evict` (or start from `WriterTiming::from_config`) and `WriterEntry::fate_unknown`; pass `run_peer_writer` its `peer_fate_unknown` | Yes for the literals and the call; no for the counters' meaning |
| 185 | a build that enables `provisional-consent-grade` or `provisional-ca-generation` (on `mycelium` or `mycelium-core`); a release check that expected a provisional OID constant to block a release by itself | 2.41.0 (#885) | append `--cfg mycelium_unstable_provisional_oids` to `RUSTFLAGS`/`RUSTDOCFLAGS` where either feature is enabled; never enable either in a shipped build | **Yes** — a `compile_error!` names the feature and the cfg ([§185](#185-the-provisional-oid-features-need---cfg-mycelium_unstable_provisional_oids-a-provisional-oid-no-longer-blocks-a-release-by-itself-2410-885)) |
| 186 | a decider (service or consent) or a script that re-sent a signed grant issue or refusal after a member — or its own cleanup — deleted the answer's KV record, and expected it admitted again; an operator of a gateway with no `[persistence]`, or at its first start under `[persistence]`, that answers signed issues right after it starts; a reader of `already_revoked` from a checkpoint it planted | 2.41.0 (identity-and-lifecycle I7-S, PR 2) | nothing for an honest decider: a decision is answered once; at a gateway with no `[persistence]`, sign again once `max_clock_drift_ms` has passed since the start (or give it `[persistence]`); read `/stats` `grant_decision_memory` | No — a behaviour change |
| 187 | an operator or publisher whose hosted WASM component uses the wide-arithmetic proposal (`i64.add128`, `i64.sub128`, `i64.mul_wide_s`, `i64.mul_wide_u`; a guest built with `+wide-arithmetic`) | 2.41.0 (#896, wasmtime 49.0.7 → 48.0.11) | rebuild the component without `+wide-arithmetic` | **No** — the install fails to compile the component, by name (`wide arithmetic support is not enabled`) ([§187](#187-a-hosted-component-that-uses-wide-arithmetic-is-refused-at-compile-2410-896)); **lifted in 2.42.0:** wasmtime 51 compiles it again ([§200](#200-the-wasm-host-runs-on-wasmtime-51-wide-arithmetic-compiles-again-threads-are-refused-the-memory-cap-is-the-instances-total-and-the-hosts-floor-is-rust-197-2420)) |

| 188 | a dashboard, alert or script that reads the entry figure — `gossip_store_entries`, `GET /stats` `store_entries`, the fleet snapshot's `store_entries` (`/gateway/fleet`, `diagnose_fleet`), a `sys/health/` report's `store_entries` — as the store's slot count, tombstones included; code that builds `SystemStats` or `FleetSnapshot` with a struct literal | 2.42.0 (engineering review 2026-11-26, §9, R27) | read `store_entries` as live entries and the new `store_tombstones` / `gossip_store_tombstones` beside it (their sum is the old figure); add `store_tombstones` to a literal | **Yes**, for a struct literal; **no** for the figure: it reads lower by the tombstones held ([§188](#188-the-entry-figure-counts-live-entries-and-tombstones-are-counted-beside-it-2420-engineering-review-2026-11-26-9-r27)) |
| 189 | a query on `gossip_rpc_latency_ms` or `gossip_control_lane_connect_ms` with a `quantile` label (the summary the recorder exported) | 2.42.0 (engineering review 2026-11-26, §9, R27) | `histogram_quantile(q, sum(rate(<name>_bucket[5m])) by (le))`; the bundled Grafana panel already queries `_bucket` | No — the `quantile` series are gone, `_bucket` series appear ([§189](#189-the-two-latency-metrics-are-prometheus-histograms-2420-engineering-review-2026-11-26-9-r27)) |
| 190 | an alert or panel on `mycelium_emergent_max_staleness_ms` that read `0` as fresh, or `absent()` of it as "detectors off" | 2.42.0 (engineering review 2026-11-26, §9, R25) | read a missing sample as unknown; alert on `mycelium_emergent_peers_heard == 0` for the isolated node | No — the sample is absent while no peer is heard ([§190](#190-no-staleness-sample-while-no-peer-is-heard-2420-engineering-review-2026-11-26-9-r25)) |
| 191 | a rate or alert on `gossip_kv_writes_total` or `gossip_kv_deletes_total` tuned to their old, narrower count | 2.42.0 (engineering review 2026-11-26, §9, R27) | re-baseline the two rates | No — the counters read higher, by the node's own direct writes ([§191](#191-every-local-kv-write-and-delete-is-counted-2420-engineering-review-2026-11-26-9-r27)) |
| 192 | code that read a bridged MCP server's error text (`connect_mcp_server`'s `McpError`, or a forwarded call's `-32000`/`-32603` message), expecting the HTTP client's message with the URL; a bridged call that ran longer than 30 s; a server whose answers exceed 10 MiB | 2.42.0 (#905) | read the class (`data.reason` on a forward's error; the error's text names `scheme://host:port` and the class); keep a bridged call under 30 s, the `/mcp` door's own wait | **No** — a behaviour change at run time ([§192](#192-a-bridged-mcp-servers-errors-are-classes-a-forward-waits-at-most-30-s-an-answer-is-read-up-to-10-mib-2420-905)) |
| 193 | an operator or script that relied on a peer writer's dial to a down peer on the same host *succeeding* now and then (a self-connect, #895); code that builds `SystemStats` or `mycelium_core::writer::WriterTiming` with a struct literal | 2.42.0 (#895) | nothing for the dial (the socket was never the peer); add `outbound_self_connects_refused` / `self_connects` to a struct literal | **Yes**, for the struct literals; no, for the dial ([§193](#193-a-dial-that-connects-to-itself-is-refused-and-counted-2420-895)) |
| 196 | a fleet holding a consent certificate whose grade sits under `1.3.6.1.4.1.32473.7.1`, or a CA certificate carrying `caGeneration` under `1.3.6.1.4.1.32473.2.1` (minted by a test build with `provisional-consent-grade` or `provisional-ca-generation`, or written by hand); an operator who relied on a shipped binary refusing `tls issue --consent`, a `gateway_consent_principals` table, a consent decision, `mycelium dev consent` or `tls commit` | 2.42.0 (identity-and-lifecycle I7 and I2; the registered IANA PEN 67762) | re-issue such a certificate under the registered arc (`tls issue --consent`; a successor from a fresh CA with `tls commit`); leave `gateway_consent_principals` empty where no consent principal should decide; upgrade every node before any succession | **Yes**, for an exhaustive `match` on `CaGenerationError` or `CaCommitError` (now `#[non_exhaustive]`; `CaGenerationError` gains `Retired`); otherwise **no** — a behaviour change: a certificate under the retired arc is refused by name in every build, and every build now issues and reads the registered one ([§196](#196-the-consent-grade-and-cageneration-extensions-are-issued-and-read-under-the-registered-iana-pen-67762-a-certificate-under-the-documentation-pen-arc-32473-is-refused-2420-identity-and-lifecycle-i7-and-i2)) |
| 197 | an embedder whose in-process Rust code subscribes to `consensus.vote` and reads other proposers' phase-2 votes; a dashboard or alert on `individual_flood_fallbacks` (`/stats`) or on `gossip_signals_delivered_total{kind="consensus.vote"}`; a recording replayed across the switch; code that builds `GossipConfig` with an exhaustive struct literal (it is `#[non_exhaustive]`, §109) | 2.42.0 (#874, PR 2); on by default from 2.44.0 (PR 4) | read votes only at their proposer; re-baseline the two counters; in a partial mesh, check the electorate's sends first (the design note's § Measured), and opt out with `consensus_votes_to_proposer = false` where they matter | No — from 2.44.0 a behaviour change at run time on every node that does not opt out ([§197](#197-phase-2-votes-addressed-to-the-proposer-behind-consensus_votes_to_proposer-off-by-default-2420-874)) |
| 198 | code that passes an `ed25519_dalek::SigningKey` (or `VerifyingKey`) built with `ed25519-dalek` 2 to a Mycelium function — `ClientSigner::new` / `with_instance`, `mycelium_core::tls::sign_bytes`, `CaCommitment::sign`, `PresentedCall::sign`, `CatalogReply::signed`, `FederationEdge::with_signing_key`, the audit and role-claim `sign`s, a companion's `Award::signed`, `ContractNet::offer_signed` / `close` / `assess`, `InstallableEntry::signed_by` / `accepted_by`, `Provisioner::with_install_rights` or the wasm host's `tools` functions (the full list with lines in §198) — or that reads `NodeTls::signing_key()` into an `ed25519-dalek` 2 type | 2.42.0 (rust-ecosystem-watch W10) | depend on `ed25519-dalek = "3"`; build keys with `SigningKey::from_bytes` as before; for random keys, fill 32 bytes from the OS (`getrandom::fill`) and call `from_bytes`, or `SigningKey::generate` with a `rand_core` 0.10 RNG | **Yes** — a type mismatch between the two major versions; no signature, key encoding or acceptance changes ([§198](#198-ed25519-dalek-3-the-signing-key-in-the-public-api-is-ed25519-dalek-3s-signatures-and-acceptance-are-unchanged-2420)) |
| 199 | a capacity plan or alert that assumed a seed every node bootstraps to carries no inbound forwarding connection or anti-entropy pull once SWIM has de-pinned it | 2.42.0 (#917) | budget three inbound connections and three pulls per resync window per bootstrap peer (about `3/q` with membership views holding a fraction *q*) | No — a behaviour change at run time ([§199](#199-a-seed-every-node-bootstraps-to-keeps-three-inbound-forwarders-through-the-de-pin-2420-917)) |
| 200 | building `mycelium-wasm-host` (or `examples/coop` with `wasm`) on Rust older than 1.97; a hosted component that uses the threads proposal (a shared memory, an atomic instruction); one whose linear memories together pass the memory cap, or whose tables pass 1 000 000 elements; a metered component with no room in its budget for one unit of fuel per page it grows | 2.42.0 (rust-ecosystem-watch W4, wasmtime 48.0.11 → 51.0.1) | build with 1.97 or later; rebuild a component without atomics or shared memory; raise `with_memory_limit` for the total; leave fuel for the pages a call grows. A component that uses wide arithmetic (§187) compiles again | For the floor, **yes** (cargo names the `rust-version`); the rest are behaviour changes at install and at run time ([§200](#200-the-wasm-host-runs-on-wasmtime-51-wide-arithmetic-compiles-again-threads-are-refused-the-memory-cap-is-the-instances-total-and-the-hosts-floor-is-rust-197-2420)) |
| 201 | a holder of a signed `mycelium-agentfacts` document or CRDT field, or a `mycelium-reason` trace anchor, whose content holds a float of 1e16 or more; a fleet mixing 2.41.0 and a release with serde_json 1.0.157 during the upgrade | 2.41.1 (RUSTSEC-2026-0650, serde_json 1.0.143 → 1.0.157) | re-sign (or re-anchor) such a document after the upgrade; upgrade every node of a fleet that gossips signed agentfacts fields before relying on them; carry such a number as a string | **No** — a signature over such a float made by one version fails at the other ([§201](#201-serde_json-10157-writes-a-positive-exponent-with-a--and-bytes-signed-over-its-encoding-change-with-it-2411)) |
| 202 | a node with SWIM off (`swim_failure_detector = false`, which `domain_profile = "enforced"` requires) that sent no anti-entropy pull to a settled peer; a capacity plan or alert that assumed so; code that waited out a dropped write with a re-write of its own | 2.42.0 (#927) | budget one `StateRequest` per node per resync window (`health_check_interval_secs × peer_eviction_intervals`), about N/k answered per responder on average, an empty exchange when the stores agree; end a call to `mycelium_core::writer::request_state` whose value must be `()` with `;` | For `request_state` used as a `()` value, **yes** (it now returns `bool`); otherwise no — a behaviour change at run time ([§202](#202-with-swim-off-a-node-re-syncs-from-one-forwarding-member-per-resync-window-in-turn-2420-927)) |
| 203 | a dashboard or runbook that expects SWIM to declare a peer `Dead` exactly `swim_suspicion_timeout_ms` after its suspicion; code that builds `SystemStats` or `mycelium_core::CoreCtx` with a struct literal | 2.42.0 (identity-and-lifecycle §9 O15, #868) | nothing for a healthy node (it detects as before); allow up to `4 × swim_suspicion_timeout_ms + swim_probe_interval_ms + 8 × swim_probe_timeout_ms` (18.9 s at the defaults) on a node whose own timers run late, and read `swim_local_health_multiplier`; add `swim_local_health_multiplier` / `swim_suspicions_held_by_traffic` / `swim_gossiped_dead_held` and `swim_health` to a struct literal; expect a peer this node still hears to stay up here when another member reports it dead | **Yes**, for the struct literals; no, for the detection time — a behaviour change at run time ([§203](#203-a-swim-observer-that-measures-itself-late-stretches-its-timeouts-and-a-suspect-whose-frames-still-arrive-is-not-declared-dead-2420-868)) |
| 204 | code that builds `SystemStats` with a struct literal; an operator who wants to see a removed member that keeps sending or redialling | 2.42.0 (closure plan C5, the follow-up to #936) | add `removed_member_frames_refused`, `mesh_handshakes_refused` and `sessions_closed_by_removal` to a struct literal; read them (and `_by_frame`, `_by_reason`) on `/stats` or in metrics; expect a removed member's live TLS session to close on its next frame | **Yes**, for the struct literal; no, for the session close — a behaviour change at run time ([§204](#204-a-removed-members-refused-frames-and-every-refused-mesh-handshake-are-counted-and-a-removal-closes-the-members-live-tls-session-2420-c5-the-follow-up-to-936)) |
| 205 | an embedder that installs its own rustls process-default provider and expected the mesh or gateway to use it; an embedder whose own `ClientConfig::builder()` relied on Mycelium installing `ring` as the process default; a build that must not compile aws-lc-rs; an operator who pins TLS key-exchange groups or reads them in a packet capture | 2.42.0 (post-quantum plan PQ1) | nothing for a fleet: the mesh, gateway, bulk fetch and federation edge now offer `X25519MLKEM768` first and still accept X25519; to build your own configs to the same floor use `mycelium_core::tls::crypto_provider()`; a FIPS build enables rustls's `fips` feature (the hybrid group stays) | No — a behaviour change at the handshake; no public signature changes ([§205](#205-every-tls-config-is-built-on-an-explicit-aws-lc-rs-provider-that-offers-x25519mlkem768-first-and-mycelium-installs-it-as-the-process-default-instead-of-ring-2420-post-quantum-pq1)) |
| 206 | a dashboard or alert on `control_lane_yielded` (or `gossip_control_lane_yielded_total`) tuned to its old reading, which could count one yield twice, or count as a yield a lane that stopped idle or on a failed write; code that builds `mycelium_core::writer::WriterEntry` with a struct literal, or calls `mycelium_core::writer::run_peer_writer` | 2.43.0 (#944) | nothing for the counter (it reads at most the old figure: lanes closed beside an unconnected data writer, each once); add `yielded: Arc::default()` to a `WriterEntry` literal, and pass `Arc::default()` after `connected` to `run_peer_writer` | **Yes**, for a struct literal or a direct call; no for the counter, which reads lower by the over-counts ([§206](#206-a-control-lanes-yield-is-counted-once-2430-944)) |
| 207 | a `flush` node's operator or code that relied on the connection reader holding each received record's sync before it read the next frame — or on a received record being on this node's disk before the node forwarded it; quorum evidence written at the store's live-entry cap | 2.43.0 (identity-and-lifecycle §9 O11, PR 2) | nothing: every received record is still synced under `flush`, in the writer's batch, and the readers stay within a bounded lead of the disk; a forwarded record's durability was never claimed | **No** for the behaviour; **yes** for a `WalMsg::Append` literal or exhaustive match, which gains a `lead` field ([§207](#207-under-sync_mode--flush-the-connection-reader-queues-each-received-record-and-does-not-wait-for-its-sync-quorum-evidence-the-store-refuses-is-not-persisted-2430-identity-and-lifecycle-9-o11-pr-2)) |
| 208 | an A2A client that, after `tasks/cancel` answered `canceled`, read the task's send or stream for the skill's result, or read `tasks/get` `-32001` as "cancelled"; a client whose send waited less than a cancel's durable write; a client that sent `configuration.blocking: false` or `configuration.returnImmediately: true` and was served a blocking send; a `mycelium-py` or `mycelium-ts` caller of `A2aClient.send` that read `""` for a cancelled task | 2.43.0 (engineering review ER26, decision D13) | read `canceled` wherever the task is read: the send's result (`status.state` `canceled`, no artifact), the stream's terminal status (`final`), `tasks/get`; treat a send's `-32603` after a cancel as the cancel's own `-32603` (not recorded, or the outcome unknown; cancel again); catch `TaskCanceledError` from the SDKs' `send`; read `event.status?.state` in TypeScript; drop the non-blocking option, or stream | **No** for `/a2a` (a behaviour change); **yes** for `mycelium-ts` under `strictNullChecks`: `TaskStatusUpdate.status` becomes optional ([§208](#208-a-cancelled-a2a-task-reads-canceled-at-its-send-its-stream-and-tasksget-a-streams-working-is-what-a-poll-reads-a-non-blocking-send-is-refused-2430-engineering-review-er26)) |
| 209 | an operator who sized a provider's `max_connections` or `max_connections_per_source`, a firewall or a conntrack table on a gateway's second (control lane) connection opening only while a cancel is forwarded; a dashboard reading `control_lanes_open` (or `gossip_control_lanes_connected`) as cancels in progress | 2.43.0 (#952) | nothing, where §169's requirement already holds (`max_connections_per_source` allows 2 per node behind one source address, or `control_lane = false`); read the lane gauge as the providers this gateway has dispatched cancellable calls to and not been idle toward for 30 s | **No** ([§209](#209-a-gateway-opens-its-control-lane-to-a-provider-when-it-dispatches-a-cancellable-call-not-at-the-calls-cancel-2430-952)) |
| 210 | a dashboard, alert or scale baseline on `dropped_frames` (`/stats`, `SystemStats`; the baselines' `seed_dropped_frames`) — a `delta(dropped_frames) > 0` alert, a run compared with one before the change; a reader of `consensus_signal_drops` that lists its doors | 2.43.0 (#953) | re-baseline: `dropped_frames` now also counts a received write's forward refused by a full or dead shard, a local write refused by a dead shard, and a shard copy no peer writer took or a respawned writer closed at once; a clean shutdown counts none of them. Read the new door `forward_closed` and `/stats` `signal_forwards_closed`, `signal_relays_hops_spent` | **No** ([§210](#210-dropped_frames-counts-every-frame-lost-between-a-received-or-local-write-and-a-peer-writer-a-relay-into-a-dead-shard-has-its-own-door-2430-953)) |
| 211 | an A2A client that read `-32002` *"task already completed"* from a repeated `tasks/cancel` as the task's result; a caller of `GossipAgent::cancel_call` that matched `CancelClass::NotRunning` on a repeated cancel, or on an answer to a re-send; a dashboard over `call_cancel_receipts` (or `mycelium_gateway_call_cancel_receipts_total`) that expects no `forgotten` class | 2.43.0 (#956) | read `-32603` from a repeated cancel as *not known*, the task kept, as §208 says for a lost answer; read `CancelClass::Forgotten` as not known, never a negative and never a completion (`CancelClass` is `#[non_exhaustive]`: a wildcard arm already covers it); add `forgotten` beside `delivery_unknown` | **No** ([§211](#211-a-cancels-not_running-is-read-only-from-a-first-forward-a-provider-answers-a-stop-it-no-longer-keeps-forgotten-2430-956)) |
| 212 | a fleet whose nodes run different `default_ttl` values and that relied on a larger value reaching further for a signal than the smaller nodes' own; a sender or test that builds a `Signal` frame with a `ttl` above the receiver's `default_ttl` | 2.43.0 (#960) | give every node of a fleet the same `default_ttl` (or raise the smaller ones): a received signal is now relayed with at most the relaying node's own `default_ttl` hops, as a received KV write always was; read `/stats` `signal_ttl_clamped` (`gossip_signal_ttl_clamped_total`) for a peer that asks for more | **No** — a behaviour change at run time; nothing changes in a fleet that shares one `default_ttl` ([§212](#212-a-received-signal-is-relayed-with-at-most-this-nodes-own-default_ttl-hops-as-a-received-write-is-2430-960)) |
| 213 | code that kept the receiver of a dropped `MailboxHandle` and relied on its watcher still draining into it; a `quorum_persistent` or `last_signal_persistent` threshold that left out the reading node's own emissions; a node restarted without the `locality_path` it ran with, whose peers read its old locality | 2.43.0 (engineering review ER38) | hand the receiver over with the handle, or open a new mailbox; recount a `quorum_persistent` threshold to include a node that emits the kind itself; nothing for the locality (the node withdraws the stale entry) | **No** — behaviour changes at run time; no wire, key or format change ([§213](#213-four-small-behaviour-fixes-in-the-core-crate-a-mailbox-watcher-stops-while-blocked-a-failed-span-collection-keeps-its-batch-a-local-delivery-writes-quorum-evidence-a-restart-retracts-a-locality-it-no-longer-has-2430-engineering-review-er38)) |
| 214 | a `ModelQuery` with two constraints on one attribute that relied on only the last bound holding; code that read `OllamaModelState` from a failing Ollama daemon as "nothing loaded"; a `ModelProfile` that set one key twice; a caller of `pull_artifact` or a mesh fetcher that read an empty reply as "not held" for a held zero-byte artifact; an activation template whose placement path contains a placeholder name; a stem whose relative placement root did not exist yet and was read as unmeasured, skipping the disk-headroom check (it is now measured at its nearest existing ancestor); a blob uninstall that left the activation's `{path}.rendered` copy behind (it is now removed with the placed file) | 2.43.0 (engineering review ER38, PR B) | nothing, unless you relied on a defect: a range now keeps both bounds, and a failing daemon reads `Err` | **No** — each is a defect against the item's own doc; new and additive: `mycelium_wasm_host::activation::rendered_path` ([§214](#214-small-fixes-in-the-companions-a-model-querys-range-keeps-both-bounds-an-ollama-error-reply-keeps-the-last-good-ad-a-repeated-profile-key-replaces-in-either-order-a-held-empty-artifact-crosses-the-mesh-activation-placeholders-expand-once-uninstall-removes-the-rendered-copy-2430-engineering-review-er38-pr-b)) |
| 215 | a caller that set `CapFilter::max_age` (`with_max_age`) and read wiring, a wired dispatch, demand or a standing watch expecting providers past the bound — that is, relied on `max_age` binding only `resolve` | 2.43.0 (engineering review ER35, R10-04, decision D12) | nothing, if the bound was meant as stated; otherwise drop `max_age` from the filter you pass to those entry points | **No** — a behaviour change at run time; a filter without `max_age` reads as before ([§215](#215-a-filters-max_age-bounds-every-local-entry-point-that-takes-it-not-only-resolve-2430-engineering-review-er35)) |
| 216 | an application that set a capability-authorization policy (`set_capability_authz`, `sys/capauthz/{ns}/{name}`) and relied on an unauthorised advertiser still being wired, dispatched to, counted as demand, resolved by the gateway or `/a2a`, offered on the A2A card, counted eligible for a governed group or covering a requirement; a policy written by an older node or a node without `tls` (unsigned); a dashboard on `cap_authz_violations`; a `SystemStats` struct literal | 2.43.0 (engineering review ER35 PR B) | nothing by default (with no capauthz authorities configured every policy applies at `resolve` only, as before); to widen a policy's reach, configure authorities (`with_capauthz_authorities`) and re-issue each policy signed by one once the fleet runs this release (any other policy applies at `resolve` only and is counted on `cap_authz_unsigned_policies`); re-baseline `cap_authz_violations` (caller-facing reads only); add the new field to a literal | **Yes** for a `SystemStats` literal; otherwise **no** — a behaviour change at run time; nothing changes without a policy ([§216](#216-a-capability-authorization-policy-signed-by-a-configured-authority-is-enforced-at-every-resolver-door-not-only-resolve-2430-engineering-review-er35-pr-b)) |
| 217 | a readiness check, dashboard or test that read `connected_peers()` as every writer, dialling ones included; an alert on a cross-group timeout's `quorum_required`; code that parsed `RequiredCapabilityMissing`'s text, or the `strength_report` detail, as `ns/name` (or split it on `, `), and a script that parsed `mycelium wire-check`'s `unwired requirement` or `single provider` finding as `ns/name`; a reader of install progress, `WasmHost::instantiations()` / `compiles()` or an activation's recorded reason; a stem started inside another Seatbelt sandbox on macOS; code that pattern-matched `Stem::activation_confinement()` as a slice | 2.43.0 (engineering review ER36) | wait for a handshake where `connected_peers()` was read; compare `quorum_required` with `votes_last_ballot` as for one group; read the text before ` where `; call `activation_sandbox::settle_seatbelt().await` before `Stem::start` in an embedded stem; add `.as_slice()` to a slice pattern | **Yes** for `Stem::activation_confinement()`, which returns a `Vec`; otherwise **no** — figures and messages change at run time, and Seatbelt's availability reads `not_configured` inside another sandbox ([§217](#217-diagnostics-that-misled-an-operator-say-what-happened-connected_peers-a-cross-group-timeouts-quorum_required-a-required-capabilitys-name-install-progress-the-wasm-hosts-counters-an-activations-recorded-reason-seatbelts-availability-2430-engineering-review-er36)) |
| 218 | a config with `swim_gossip_updates` of `0` or `1` (file, `GOSSIP_SWIM_GOSSIP_UPDATES`, or code) and the failure detector on; a unit file with an unknown key in `[[serve]]`, `while_live` or `[[group.provides]]`, an artifact description with an unknown key anywhere, or a `schema_id` / `attrs` in `while_live`; a script that read wire-check's exit `1` from a type-cross an artifact could satisfy | 2.43.0 (engineering review ER34, ER37) | set `swim_gossip_updates` to `2` or more; remove or correct the key; name the `while_live` install by `ns` and `name` only; read the type-cross finding's severity | **No** — the file or config refuses to load, naming the field ([§218](#218-refusals-at-the-door-a-swim-gossip-budget-below-two-unknown-keys-in-serve-and-a-capability-table-while_live-qualifiers-wire-checks-type-cross-warns-where-an-artifact-could-satisfy-it-2430-engineering-review-er34-er37)) |
| 219 | a unit file (or a `units/declare` body, or a `schedules/run` query) with an unknown or misspelt key in `[hosts]`, `[[presence]]`, `[[capability]]`, `[[requirement]]`, `[[group]]` (its `filter`, `requires` or `topology_policy`), `[schedule.holders]`, a `ranking` table or `[[lane]]`; a script that read wire-check's exit `0` over a proposed artifact no host could accept; one that read exit `1` from an `unhostable entry` beside an artifact that binds the edge | 2.43.0 (engineering review ER37 follow-up) | remove or correct the key; name a `trusted_reviewers` key on a host meant to accept the proposal, or read the new error `unacceptable proposal` | **No** — the file refuses to load, naming the key ([§219](#219-every-unit-file-section-refuses-an-unknown-key-in-wire-check-a-proposal-no-host-can-accept-binds-nothing-2430-engineering-review-er37-follow-up)) |
| 220 | a `SystemStats` struct literal; a dashboard or log filter that matched the per-withdrawal `no locality configured` info line | 2.43.0 (housekeeping after ER38) | add `locality_withdrawals` to a literal (or build with `..`); read the count from `/stats` `locality_withdrawals` | **Yes** for a `SystemStats` literal; otherwise **no** — the log line is rate-limited at run time ([§220](#220-a-withdrawal-of-this-nodes-own-locality-is-counted-and-its-log-line-rate-limited-2430-housekeeping-after-er38)) |
| 221 | a node configuration file with a misspelt key, or a key only a newer release reads; a set `GOSSIP_*` environment variable no reader consumes (misspelt, or a newer release's); a log filter or alert that treats every `warn` at start as a fault; a `Doctor` struct literal | 2.43.0 (node-configuration unknown keys) | correct or remove the key or variable the warning names; a newer release's can stay; build a `Doctor` only with `doctor::run` / `run_attached`, and match it with `..` | **Yes** for a `Doctor` literal or exhaustive destructure; otherwise **no** — each key is a `warn!` at load, and the node starts as before ([§221](#221-an-unknown-key-in-the-node-configuration-is-warned-about-by-its-dotted-path-2430)) |
| 222 | an SDK application that could not provide an MCP tool since §19 (raw `tools/` writes refused) and §52's serve door (`rpc/serve/mcp.invoke` refused) | 2.43.0 (#974) | `POST /gateway/mcp/provide` + `POST /gateway/mcp/provide/respond` (scope `mcp:provide`); `mycelium-py` `serve_tool` / `arespond_tool` / `respond_tool`, `mycelium-ts` `serveTool` / `respondTool` | No — an addition; the tool is callable only through its own node's gateway, so it takes no other node's calls and is unreachable from other nodes ([§222](#222-an-sdk-application-provides-an-mcp-tool-through-the-gateway-mcpprovide-scope-mcpprovide-2430-974)) |
| 223 | an embedder that attaches `EvidenceJournal::open(.., EvidenceProfile::Lenient)` and reads the guarantee report, starts under `secure-single-domain` / `secure-multi-domain`, or reads `confinement_report().evidence_journal` | 2.43.0 (guarantee `ae.recorded_before_dispatch` rev 2) | open the journal `EvidenceProfile::Strict` (`[authority]` already does), or run under a profile that does not require the guarantee and read it as `not_configured` | **No** — a run-time resolution: the report reads `not_configured`, a profile requiring the guarantee refuses `start()` by name, and the confinement setting reads `Unset` ([§223](#223-a-lenient-evidence-journal-no-longer-reads-as-enforcing-aerecorded_before_dispatch-2430)) |
| 224 | an operator who sets a `Hard` entry in `topology_policies` and drives that group's consensus through the gateway (`POST /gateway/overlay/elect`, or `/overlay/lock/acquire`, `/overlay/consistent/set` and `/overlay/log/group/subscribe` when the group is the fleet's exclusive electorate) | 2.43.0 (gateway topology gate) | expect **409** `topology_unsatisfied` where the voters do not span the policy's domains; restore the missing domains, or engage `POST /gateway/govern/topology-override` | **No** — a run-time refusal on routes that committed before ([§224](#224-the-gateways-group-consensus-routes-apply-the-nodes-topology-gate-2430)) |
| 225 | a gateway node built with `compliance`, running `[tls]` with a non-zero `max_store_entries` (or `GOSSIP_MAX_STORE_ENTRIES`), that reads `audit.chain` or starts under `secure-single-domain` / `secure-multi-domain`; an embedder calling `GossipAgent::audit` on such a node; a reader of `audit.sink` or `ae.authorised_at_seam` who took rev 1's text (every sealed record mirrored; every gateway dispatch checked) as kept | 2.43.0 (#989) | set `max_store_entries = 0` to start under a profile that requires `audit.chain`; handle the `Err` from `GossipAgent::audit`; read `/stats` `audit_sink_unmirrored` for the sink's counted losses | **No** — run-time resolutions and an `Err` the signature already had ([§225](#225-auditchain-reads-not_configured-under-a-store-cap-a-seal-the-store-refuses-is-an-error-auditsink-promises-a-counted-best-effort-mirror-aeauthorised_at_seam-names-its-doors-2430-989)) |
| 226 | an embedder or companion that pins a peer (`connect_peer`), as `mycelium-tuple-space` does between its primary and secondary, or that pins an electorate before turning on `consensus_votes_to_proposer` (§197); a dashboard or alert on `individual_flood_fallbacks` or `dropped_frames` (`/stats`); code that builds a `mycelium_core::writer::WriterEntry` by struct expression or calls `run_peer_writer` | 2.44.0 (§226) | add `backing_off` to a `WriterEntry` literal and to a `run_peer_writer` call; re-baseline the two counters: an Individual frame to a pinned peer or forwarding target whose writer is backing off now floods (a bounded flood per frame to a dead peer) instead of being lost | **Yes** for the `WriterEntry` literal and the `run_peer_writer` call; **no** for the routing change ([§226](#226-an-individual-frame-skips-a-direct-route-whose-writer-is-backing-off-and-floods-2440)) |
| 227 | an operator or embedder running `consensus_votes_to_proposer` on (§197); a dashboard or alert on `individual_flood_fallbacks`, `dropped_frames` or a node's outbound connection count; a proposer near its `max_connections` or `max_connections_per_source`; code that builds a `SystemStats` by struct expression | 2.44.0 (#874 PR 3a) | add `electorate_routes` and `electorate_route_floods` to a `SystemStats` literal (or build with `..`); re-baseline `individual_flood_fallbacks` (it falls for consensus traffic) and the connection counts: with the switch on, a node opens up to `k` more outbound connections (plus orphans of a removal race, brief with a non-zero `writer_idle_timeout_secs`), to proposers of its groups of at most `k` members | **Yes** for the `SystemStats` literal; **no** for the routes ([§227](#227-electorate-routes-a-voter-holds-a-direct-route-to-a-proposer-it-heard-while-consensus_votes_to_proposer-is-on-2440))  |
| 228 | an operator who reads `commit_conflicts`, `mycelium_electorate_carry_conflicts_total`, the carry-conflict warning or a completion's `conflicts` while migrating between overlapping electorates with `consensus_record_acceptance_group` off at the carrier | unreleased (#1009) | read a new carry conflict as the stranded acceptance §107 describes; turn `consensus_record_acceptance_group` on at the carrier to prevent it | **No** — a counter and a report; nothing that is decided or read changes ([§228](#228-a-carry-superseded-at-the-live-record-counts-a-conflict-when-the-carriers-own-acceptor-holds-another-value-above-it-unreleased-1009)) |
| 229 | every operator or embedder of a node that does not set `consensus_votes_to_proposer` (file, `GOSSIP_CONSENSUS_VOTES_TO_PROPOSER`, or code); an operator who set it on in 2.42.0 or 2.43.0 (a plain group's votes return to the group's scope); an embedder whose in-process code reads other proposers' phase-2 votes; a dashboard or alert on `individual_flood_fallbacks`, `gossip_signals_delivered_total{kind="consensus.vote"}`, `electorate_route_floods` or a node's outbound connection count; a proposer near its `max_connections`; a verified electorate whose voters cannot dial its proposer | 2.44.0 (#874 PR 4) | nothing, to take the default; re-baseline those counters and connection counts; where an electorate's proposer cannot be dialled from its voters (about 1.7× the group scope's sends, measured), or to keep 2.43.0's default behaviour, set `consensus_votes_to_proposer = false` on the nodes concerned, in any order; to get one-send votes for a plain group, declare it an electorate | **No** — a behaviour change at run time on every node that does not opt out ([§229](#229-consensus_votes_to_proposer-is-on-by-default-votes-go-to-the-proposer-only-for-a-cluster-or-groups-proposal-or-a-verified-electorate-2440-874)) |
| 233 | an embedder or operator whose gateway has a credential model and that merges, with `with_http_routes`, a route or a fallback meant to answer without a bearer (in a `tls` build, also one under `/federation/`); an embedder whose routers register one path and method twice; an operator of `skillrunner` who opens `/mgmt` without a bearer; a tool that pins `secure-single-domain` rev 5 or `secure-multi-domain` rev 1; a caller of `mycelium_agentfacts::agent_facts_router` | unreleased (SR1) | declare such a route public with `GossipAgent::with_declared_routes` and `DeclaredRoutes::public`, with its reason; handle `start()`'s error for a route conflict (an abort under `panic = "abort"`); send a bearer to `/mgmt`; read the profiles at rev 6 and rev 2; call `mycelium_agentfacts::mount_agent_facts` | **No** — a behaviour change at run time, except `agent_facts_router`'s removal, a source break outside the ledger (a deprecated alias would compile into a silent `401`; the crates ship as git tags, not published) ([§233](#233-every-gateway-route-is-closed-unless-declared-public-unreleased-sr1)) |
| 234 | an operator of a stem whose `[hosts]` names `wasm-component` and whose catalogue holds an entry that declares `mem_bytes`; a dashboard or alert on `mycelium_artifact_ineligible_skips_total{reason}` or on rule `prov.eligible`'s revision | unreleased (SR3) | declare each wasm entry's `mem_bytes` as what it needs (or `0`), and set `[hosts].memory_limit_bytes` at or above the largest you host; read the new reason `memory_cap` and `prov.eligible` rev 4 | **No** — a behaviour change at install and at election ([§234](#234-the-capability-hosts-confinement-unreleased-sr3)) |

**Entry 10 is the loud kind**, and deliberately so: a signature change, caught by the compiler, not
a behaviour change to discover at runtime. You cannot authorise a federated call without saying
which body it is — see §10 below.

Entries 6 and 7 are the inverse of the usual case: nothing is deprecated *today*, but a future
`#[non_exhaustive]` will break one specific pattern, so the pattern is worth abandoning now. **Entry 7 arrived early
for four structs**: `GossipConfig`, `TlsConfig`, `GatewayTlsConfig` and `OidcConfig` are `#[non_exhaustive]` from
2.41.0, so `..Default::default()` stops compiling for them too (§109).
**Entry 8 is that same case already done**: `RecordKind` was marked `#[non_exhaustive]` in 2.10.0
*before* AE0 §5's remaining record kinds arrive, so their arrival costs nothing. Add the `_` arm
once; that is the whole of it.

---

## 1. `system_propose` → `cluster_propose`

Renamed 2026-07-10 so the consensus verb matches its scope (`SignalScope::Cluster`). The old name is
a `#[deprecated]` alias with identical behaviour; the gateway still accepts `"system"` on the wire.

```rust
// before
agent.consensus().system_propose(slot, value, config).await;
// after — same arguments, same result
agent.consensus().cluster_propose(slot, value, config).await;
```

**Unrelated, and a common confusion:** `system_stats()` is *not* this. It reports node-local runtime
state and is not a scope.

## 2. `cluster_name` is a label, not a boundary

`cluster_name` never provided isolation. A Mycelium cluster is emergent from network reachability —
peer exchange plus CA admission — so two nodes with *different* `cluster_name`s that can reach each
other and pass admission will gossip, and two with the *same* name that cannot will not.

If you were relying on `cluster_name` to keep deployments apart, that separation does not exist. The
mechanism that does is a **federated domain** ([chapter 17](17-federation.md)): a `DomainId`, a trust
bundle, and per-partner authorisation — with the invariant that federation never joins the
transports.

```rust
// not a boundary: a display label that happens to differ
cfg.cluster_name = Some("prod".into());
// the boundary: separate meshes, explicit trust between them
let domain = DomainId::new("prod.example")?;
```

`cluster_name` keeps working as a display name. What is deprecated is **reading isolation into it**.

## 3. The inferred `>=` acknowledgement — resolved

`set_with_min_acks` used to count acknowledgements by inference. It now matches on exact identity
(`content_hash`), so an ack names the write it is for. **Resolved 2026-09-15**: no migration flag was
needed, because the success path a flag would have preserved turned out to be unreachable. See
[chapter 18](18-contracts-and-receipts.md) and `docs/design/contracts-receipts.md` §1a.

## 4. `Committed { persisted: bool }` → the receipt verbs

A `bool` cannot distinguish *"the bytes are on disk"* from *"the write was queued and nothing is
promised"*, and the field's own documentation has to spend a paragraph saying so. Ask for a receipt
instead, which names its rung and nothing above it.

```rust
// before — one bit, and `false` does NOT mean "absent from the WAL"
if let ConsensusResult::Committed { persisted, .. } = result {
    if persisted { /* ... */ }
}
// after — a typed rung
let receipt = agent.consensus().cluster_propose_receipt(slot, value, config).await;
```

The field still works and still means what it documents. Two things to keep in mind while you have
it: add `..` to any exhaustive `Committed` destructure (it gained fields in 2.4.2), and never read
`false` as "absent from the WAL" — it means durability was *not established*, which is a different
claim. [Chapter 18](18-contracts-and-receipts.md) is the full ladder.

**Why the compiler does not warn here, costed rather than asserted** *(2026-09-22)*. It *could*:
Rust does support `#[deprecated]` on a struct-variant field, and it warns on both construction and
destructuring — checked, not assumed, because the first draft of this note claimed the opposite and
was wrong.

The cost is that the field is **still produced by this crate**, in about fifty places across ten
files. Marking it would mean an `#[allow(deprecated)]` beside each one — `make check` runs
`-D warnings` — so the substrate would be suppressing a warning about itself, permanently, and every
future internal use would need the same. That is a lot of noise to buy a nudge for the one pattern
already spelled out above.

So it is left unmarked **deliberately**, and this paragraph is the reason. It is a judgement about
signal-to-noise, not an oversight, and it is worth revisiting if the internal uses shrink — the
day this crate stops producing the field is the day marking it costs nothing.

## 5. Node-as-caller gateway dispatch → `GatewayCaller`

Before item 7, every gateway-originated dispatch ran under the **node's** identity, so a provider's
`authorized_callers` saw the gateway node and never the HTTP client — a confused deputy. A provider
now receives a verified `GatewayCaller`: the originating principal, the gateway acting for it, and
the scopes granted for that request.

The old behaviour survives only under an explicit profile, for a rolling-upgrade window:

```toml
# deprecated: dispatch as the node. Logged at warn! on every start.
gateway_caller_profile = "legacy"
```

**Migration:** upgrade providers first (each writes `sys/caller-context/{self}` when it enforces),
then drop the `legacy` profile. A secure-profile gateway refuses to dispatch to a provider that has
not published the marker, rather than silently falling back. Note that `authorized_callers` now
judges the **client principal**, not the gateway node — so an entry naming a node id stops matching,
which is the point. Operational detail: [`operations/rbac.md`](../operations/rbac.md).

## 6 & 7. Exhaustive struct literals over config structs

`GossipConfig`, `BoardConfig` and the operator-constructed config structs beside them are **not**
`#[non_exhaustive]` today. Every release adds config fields, and each addition silently breaks an
exhaustive struct literal — 2.5.0, 2.7.0, 2.8.0, 2.19.0 (`GossipConfig.profile`), 2.20.0
(`PersistenceConfig.on_unreadable`, which has no `Default`, so the literal must list it; `StemOptions.trace`)
and 2.21.0 (`RuntimeCtx.trace` + `install_token`) each did. Marking them `#[non_exhaustive]` at
`3.0.0` trades that series of unannounced breaks for one announced one.

```rust
// breaks on any release that adds a field
let cfg = GossipConfig { bind_port: 7000, bootstrap_peers: peers, /* ...every field... */ };
// unaffected, now and after 3.0.0
let mut cfg = GossipConfig::default();
cfg.bind_port = 7000;
cfg.bootstrap_peers = peers;
```

The `Default` + assignment pattern is the supported one. **Since 2.41.0 it is the only one for `GossipConfig`,
`TlsConfig`, `GatewayTlsConfig` and `OidcConfig`**, which are `#[non_exhaustive]`: a literal with
`..Default::default()` is refused for them as well (§109). For `BoardConfig` and the other config structs,
`..Default::default()` still compiles.

---

## What this page does not cover

Wire-format compatibility, which is versioned separately (`mycelium-core/src/framing.rs`) and
described under [rolling upgrades](../operations/deployment.md#rolling-upgrades). Companion crates
version on their own lines and carry their own notes.

## 10. `FederationEdge::authorize` takes the request body

The credential's signature covered the origin domain, the principal, the export and the validity
window — **and nothing about the payload**. An attacker on the path between two domains could
rewrite a call's body, leave the credential header untouched, and the receiving gateway would accept
the altered call as authentic, then run the authorisation preflight and record an evidence decision
about the attacker's text.

```rust
// before — authorises a caller and an export, and nothing about what was asked
edge.authorize(&presented, skill_id, now_ms)?;
// after — the bytes as they arrived, before parsing
edge.authorize(&presented, skill_id, &raw_body, now_ms)?;
```

**Why a break rather than a second method.** An `authorize_with_body` beside the old one would have
left the *insecure* call still compiling, still public, and still the shorter name. The point of the
change is that you cannot authorise a federated call without saying which body it is, and only the
signature can enforce that.

**Pass the bytes as received**, not a re-serialisation: two encodings of the same JSON are the same
request and different bytes, so digesting a parsed-then-re-encoded body compares your serialiser
against your partner's. `POST /a2a` reads the body as `Bytes` and parses afterwards for exactly this
reason.

**You also choose when to require it.** `CallPolicy::require_body_binding` defaults to `false` so a
partner that predates the binding keeps working — and that default gives **no integrity guarantee
against an active attacker**, because an absent binding is indistinguishable from a stripped one.
Turn it on once every partner has upgraded. `BodyNotBound` means upgrade the partner;
`BodyMismatch` means someone is on the path.

## 11. `mesh:read` / `mesh:write` admitted on the serve routes — one release (2.15.0) — **removed in 2.18.2**

**What changes.** Registering to serve an RPC kind — `GET /gateway/rpc/serve/{kind}` and
`/gateway/rpc/respond` — requires the new scope **`mesh:serve`**. From 2.15.0 a token holding
`mesh:read` or `mesh:write` was still admitted there, **with a warning in the gateway log**. The
window was promised for one release and stayed open through 2.18.1; **2.18.2 closes it** — such a
token now gets `403 {"required_scope": "mesh:serve"}`.

**Why.** Serving and calling were one scope, so a token that could serve could also reach the
raw call routes; separating them is what lets a skill server hold *only* `mesh:serve` (closure plan
C1, `src/agent/http/authz.rs`).

**Migration.** Reissue every serving client's token with `mesh:serve` (a named token,
[rbac.md §1](../operations/rbac.md)); grep the gateway log for the warning to find the ones you
missed. A caller that only *calls* needs no change.

## 12. `POST /gateway/kv` without `value_b64` is 400 (2.14.0)

**What changes.** The gateway KV write requires `value_b64`. A body without it answers **400
`missing 'value_b64'`** and mutates nothing; before 2.14.0 it stored an **empty value** and answered
`{"ok": true}`, so a client bug looked like success.

**Why.** A write that succeeds at writing nothing is the silent failure the receipt vocabulary exists
to remove; `""` is the explicit way to write an empty value.

**Migration.** Send `value_b64` always (`""` for empty). `mycelium-py` ≥ 0.2.4 and `mycelium-ts`
≥ 0.1.1 already do; a raw HTTP client is the one to check.

## 13. `#[non_exhaustive]` enums gain variants — 2.20.0 (`TracePolicy::Partial`, `ClientError::Egress`)

**What changes.** Two enums that were already `#[non_exhaustive]` gained a variant: `TracePolicy`
(`mycelium_core::rule`) gained `Partial(&'static str)` — a decision point traced in part, the missing
part named — and the federation `ClientError` gained `Egress` — a partner `base_url` the node's
`egress.allow_hosts` denies, refused before any byte is sent.

**Will the compiler tell me?** Only if your `match` was already exhaustive without a `_` arm, in which
case it never compiled against a `#[non_exhaustive]` enum from another crate. A `_` arm compiles and
silently takes the new variant.

**Migration.** The same rule as `CallRefusal` (§9): a `_` arm over a refusal **fails closed** — treat an
unrecognised `ClientError` as *not delivered*, never as success. For `TracePolicy`, `Partial` reads as
*instrumented, with a stated gap*; `mycelium rules` prints the gap beside the entry.

## 14. `BlobRuntime::with_entry_activation` takes a three-argument closure (2.21.0)

**What changes.** The activation hook's closure is `Fn(&InstallableEntry, &Path, &ActivationCtx) ->
Result<Option<Arc<AtomicBool>>, String>` (`mycelium-wasm-host/src/runtime.rs`); a two-argument closure no
longer compiles. `ActivationCtx { install_token, trace }` carries the install token and the decision trace,
so `prov.activation` and `prov.probe` record under the install that placed the blob. `RuntimeCtx` gained
`trace` and `install_token` — an exhaustive literal breaks; use `..`. `prov.probe` is catalogue rev 2
(new reason `probe_failed`: a failing *initial* probe is an activation error, never a live install).

**Will the compiler tell me?** Yes — the closure's arity is in the trait bound.

**Migration.** Ignore the context: `|entry, path, _ctx| …`. Use it to record: `_ctx.trace.as_ref()`.

## 15. `WalMsg` gained `HoldOwnership`; a second owner and a failed startup snapshot refuse the start (2.23.0)

**What changes.** `mycelium_core::persistence::WalMsg` has a new variant, so an exhaustive `match` on it no
longer compiles. Behaviour changes with it: `start()` takes a lock on `wal.bin.lock` and refuses a second
agent on the same `{base_path}/{node_id}`, refuses if the startup snapshot that repairs a torn WAL tail
fails, and `WalHandle::shutdown` now waits for the writer to exit.

**Will the compiler tell me?** For the `match`, yes. For the refusals, no — they are `InvalidField {
field: "persistence" }` at `start()`; `docs/operations/deployment.md` § *Persistence start refusals*.

**Migration.** Add a `_` arm. A direct embedder of `replay` + `spawn_wal_writer` takes
`OwnershipLock::acquire` before replay, hands it to `WalHandle::hold_ownership`, and awaits
`trigger_snapshot()` before its first append — the two functions' rustdocs say so.

## 16. Outbound clients follow no unchecked redirect (2.23.0)

**What changes.** Every outbound client the substrate builds re-checks each redirect hop against
`egress.allow_hosts` (at most five, never https → http). `OpenAiBackend::new` follows **no** redirect;
attach the node's policy to follow allowed ones. An `s3://` / `gs://` library under a non-empty allow-list
is gated on the **endpoint host it dials**, not the bucket.

**Will the compiler tell me?** No — a redirect that used to be followed now fails at request time.

**Migration.** `.with_egress(agent.egress_policy())` on each — since 2.26.0 all four (`OpenAiBackend`,
`OllamaProbe`, `HttpLibrarySource`, `FederationClient`) take the policy by reference or by value. For object
stores list the endpoint
(`docs/operations/artifacts.md` § *Remote blob stores*).

## 17. The live timing setters return `Result` (2.25.0)

**What changes.** `set_health_check_interval_secs` and `set_reconnect_backoff_secs` return
`Result<(), GossipError>` and refuse a value above 3600 / 300, changing nothing.

**Will the compiler tell me?** It warns (`unused_must_use`) where a call ignores the result — an error under
`-D warnings`.

**Migration.** `agent.set_health_check_interval_secs(30)?;` — or `.expect(…)` where the value is a constant
you know is in range.

## 18. `govern_timing` returns `Result`; `with_egress` takes either form (2.26.0)

**What changes.** `GossipAgent::govern_timing` returns `Result<bool, GossipError>` and refuses an intent above
3600 / 300, or one governing neither setting. The three `POST /gateway/govern/*` routes answer **400** for the
same, and for a body that is not an object, an unknown field, a field that is not the type it names (`"30"` for
a number, `"true"` for a boolean), a `target` that is not a node-id string, and — membership — a missing `min`.
The KV doors (`POST`/`DELETE /gateway/kv`, `POST /gateway/kv/quorum`, `POST /gateway/overlay/consistent/set`)
answer **403** `protected_key` for any key under `sys/` or `consensus/` except `sys/topology-override/{group}`.
Every client's `with_egress` now takes `impl Into<EgressPolicy>`: a reference or a value.

**Will the compiler tell me?** For `govern_timing`, it warns (`unused_must_use`) where the result is ignored, an
error under `-D warnings`. A `with_egress` call with an `EgressPolicy` or a `&EgressPolicy` compiles unchanged; one that relied on deref coercion (`&Arc<EgressPolicy>`, `&Box<…>`) or inference (`with_egress(Default::default())`, `with_egress(x.into())`) now needs the type spelled — `&*arc`, `EgressPolicy::default()`.

**Migration.** `agent.govern_timing(30, 5, None)?;`. An HTTP client that relied on `"30"` being accepted sends
`30`; one that released governance by publishing zeros stops publishing (the intent lapses with its lease); one
that wrote a `sys/` or `consensus/` key through the KV routes uses the route that owns it — the governance
routes for `sys/govern/`; for a member removal, `GossipAgent::offer_member_removal` (the record is verified on
ingest, so only the door changes); the rest are written only by the substrate.

## 19. The raw KV routes write application keys only; the topology override has a route (2.27.0)

**What changes.** `POST`/`DELETE /gateway/kv`, `POST /gateway/kv/quorum` and `POST /gateway/overlay/consistent/set`
refuse **403** `protected_key` for every key in a namespace the substrate or a companion owns (`src/lib.rs` § KV
namespace ownership) — 2.26.0 refused `sys/` and `consensus/`; 2.27.0 refuses the rest, with
`sys/topology-override/` no longer excepted. The LangGraph checkpointer's `ckpt/`/`ckptw/` rows, the mesh
manifest (`manifest/`), the schema registry (`schemas/`) and an application's `agent/{node}/provision/…` report
are unaffected, as is every key outside the table. The log routes refuse a stream under `cn/`, `wiki/` or
`reason/` (403 `protected_stream`).

**Will the compiler tell me?** No — it is an HTTP status. The 403's `message` names the route to use where the namespace has one.
The SDKs raise it typed: `ProtectedKeyError` (`.key`) and `ProtectedStreamError` (`.stream`), carrying that
message (`mycelium-py` 0.2.7, where each is also the `httpx.HTTPStatusError` it raised before; `mycelium-ts` 0.2.2).

**Migration.** Use the route that owns the namespace: `POST /gateway/govern/topology-override` (`govern:write`) for
the topology escape hatch; `/gateway/prompts/{ns}/{name}` for prompt templates; `/gateway/overlay/log/append` for
logs; `POST /gateway/mesh/group` on the node that joins a group (`DELETE /gateway/mesh/group?group=G` to leave);
`POST /gateway/capability/advertise` (and `DELETE /gateway/capability/{handle_id}`) for capabilities;
`POST /gateway/units/declare` for requirements; `/gateway/mailbox/deliver`;
`/gateway/artifacts/publish` for catalogue lines; `/gateway/overlay/lock/acquire` for locks. A namespace with no
gateway route of its own is written by the substrate or the companion that owns it.

## 20. A governed group's membership moves through a governance route (2.29.0)

**What changes.** `POST`/`DELETE /gateway/mesh/group` (`mesh:write`) refuse **403** `governed_group` for a group under a
live membership intent (`POST /gateway/govern/membership`): its members are the roster and quorum its elections count,
so changing them is governance. `POST`/`DELETE /gateway/govern/group` (`govern:write`) does it, for any group. Every
membership change through `/gateway/govern/group` is audited (or counted on `/stats` as `governance_unaudited`); a plain group's `mesh:write`
join is audited, not counted, and a join or leave that changes nothing is not recorded. `POST /gateway/units/declare`
refuses a `[[group]]` whose name is governed (403 `governed_group`): its filter decides whom the governor can elect.
"Governed" lasts while the intent is live — re-published within `MEMBERSHIP_INTENT_TTL_MS` (5 min) — and an intent
`target`ed at one node governs the group fleet-wide. A group with no membership intent is unaffected.

**Will the compiler tell me?** No — it is an HTTP status; the 403's `message` names the route.

**Migration.** A client that joins or leaves a governed group over HTTP uses `/gateway/govern/group` with a
`govern:write` token. The membership governor's own moves (the embedded API) are unaffected.

## 21. Consensus asks before it proposes: a mixed fleet times out rather than commits (2.30.0)

**What changes.** A proposer now runs a prepare phase — `Prepare`, answered by `PrepareAck` — before it proposes,
and carries the highest-ballot value its promise quorum reports. An acceptor older than 2.30.0 ignores `Prepare`,
so **an upgraded proposer cannot assemble a promise quorum until a quorum of the group's acceptors is upgraded**:
its proposals time out (`ConsensusResult::Timeout`) rather than commit. A proposer older than 2.30.0 keeps working
against upgraded acceptors, without the guarantee. The acceptor's durable record (`sys/consensus-accepted/`) now
carries the promise: an upgraded node reads the old record, and a node **downgraded** below 2.30.0 reads the new
one as no record — it forgets what it promised and accepted for in-flight slots.

Three storage changes ride with it. The acceptor's record is **kept** after a slot commits (it was removed, which
dropped promises), so `sys/consensus-accepted/{node}/` holds one record per slot this node has voted on;
`consensus/ballot/{slot}` is no longer tombstoned at commit, so ballots rise across a leased slot's successive
decisions; and a commit writes `consensus/decided/{slot}`, the ballot it was decided at.

A proposal that ends by committing **another caller's** value — adopted in the prepare phase from what a quorum had
already accepted — now returns `ConsensusResult::Superseded`, not `Committed`; `consistent_set` returns
`Err(Superseded)` and `set_capability_authz_via_consensus` applies nothing. Before, it returned `Committed` with the
other value, and callers that ignored the value acted on their own.

The acceptor's record now carries an accepted value of up to 4 KiB, gossiped cluster-wide: a value proposed to a group
and never committed is readable outside it. A slot left **undecided** by a proposal that timed out before the
upgrade keeps a 40-byte record that names its value only by digest; while such acceptors hold the top acceptance in a
promise quorum, a proposal of any other value for that slot is refused (`Timeout`) rather than risk overwriting it.

**Will the compiler tell me?** No — it is wire behaviour; the API is unchanged.

**Migration.** Upgrade a group's nodes before relying on consensus from upgraded proposers, or expect timeouts
while fewer than a quorum are upgraded — the same shape as 2.14.0's value-bound votes. Do not downgrade a node
mid-slot.

## 22. Consensus timeout reasons say who answered; a second stop signal exits; a lost write is typed (2.31.0)

**What changes.**
- **`mycelium_consensus_timeouts_total{reason}`** is labelled by what *other* acceptors answered on the last attempt:
  `no_voters` (none — a partition, or mid-upgrade every acceptor older than 2.30.0), `promise_short` (some
  promised, too few), `contended` (another proposer is ahead), `blocked` (the slot's top acceptance is known only by
  digest), `quorum_short` (some voted, too few). `contended` and `blocked` are new. A partition inside a group
  proposal used to read `quorum_short` (the proposer's own vote counted) and now reads `no_voters`; a refusal used
  to read `no_voters` or `quorum_short` and now reads `contended`.
- **A second SIGINT/SIGTERM during shutdown exits at once** with `128 + signal` (130, 143) — the node binary,
  `mycelium-stem` and the long-running examples (`mycelium::shutdown::ShutdownSignal`). A shutdown that hung used
  to wait for SIGKILL. The first signal still runs the orderly shutdown, including one that arrives during
  startup.
- **`mycelium-py` 0.2.8:** `consistent_set`, `cross_group_propose`, `distributed_lock` and `elect_leader` raise
  `SupersededError` for a 409 `superseded` — still an `httpx.HTTPStatusError`. Python only: the TypeScript SDK
  still rejects with its generic error.

**Will the compiler tell me?** No — a metric label, an exit code and a Python subclass.

**Migration.** An alert keyed on a single `reason` value should match the new set — for "consensus is
stalling", `reason=~"no_voters|promise_short|quorum_short"`; `contended` is contention, not failure. A supervisor
that sends a second signal to hurry a stop now gets an immediate exit with 130/143 rather than a wait; send one and
allow the grace period if the orderly shutdown matters (the stem's trace and its withdrawals, unsynced
persistence). Existing
`except httpx.HTTPStatusError` handlers keep catching a lost write; catch `SupersededError` to tell it apart.

## 23. Identity proofs and consensus signatures are domain-tagged: the bare form is accepted for one release (2.32.0) — closed in 2.33.0 (§35)

> **Closed.** The allowance below held for 2.32.0 only. From the release after it (§35) a bare identity proof is
> refused whatever `require_identity_proofs` says, a bare consensus signature does not verify, an acceptor no longer
> answers in the bare form, and the counters `identity_untagged_proofs` / `consensus_untagged_signatures`
> (`mycelium_identity_untagged_proofs_total`, `mycelium_consensus_untagged_signatures_total`) are removed — nothing in
> the SDKs or the shipped dashboards read them. **Upgrade a 2.31 fleet to 2.32 before going further**: a 2.31 node and
> a node past 2.32 cannot verify each other's proofs or consensus messages at all.

**What changes.** An identity proof is a signature over `mycelium.identity/proof/1 ‖ len ‖ history`, and a
consensus payload's signature is over `mycelium.consensus/msg/1 ‖ len ‖ bytes`; before 2.32.0 both were bare
signatures over the bytes themselves, which let one be presented as the other (CHANGELOG, 2.32.0 § Fixed). The
frames are unchanged — wire **v12** — so this is a rolling-upgrade allowance, not a wire bump:

- **A 2.32 node accepts the bare form of both for one release**, and counts each acceptance
  (`mycelium_identity_untagged_proofs_total`, `mycelium_consensus_untagged_signatures_total`; `GET /stats`
  `identity_untagged_proofs`, `consensus_untagged_signatures`; a warning per identity proof). These count
  **validations, not peers**: the identity watcher re-validates every record on every `sys/identity*` change, so
  one un-upgraded peer raises the identity counter repeatedly. The identity allowance holds **only while
  `require_identity_proofs` is off**. With the flag on, a bare proof is refused like an unsealed one: that flag
  already requires the whole fleet to write proofs, and a bare signature over 32-aligned bytes is what any other
  signing path could have produced.
- **Consensus, 2.31 proposer → 2.32 acceptors: works.** A 2.32 acceptor answers in the signature form of the
  request it verified, so a bare `Prepare`/`Propose` gets a bare `PrepareAck`, `Promise`/`Nack` or vote, which the
  2.31 proposer verifies; its rounds, lease renewals included, complete.
- **Consensus, 2.32 proposer → 2.31 acceptors: times out.** A 2.31 node verifies bare only, so it drops a 2.32
  proposer's `Prepare`/`Propose`/`Commit` as *bad signature*; until a quorum of the group's acceptors is upgraded,
  an upgraded proposer times out (`ConsensusResult::Timeout`) rather than commits, and a 2.31 learner takes the
  committed value from anti-entropy rather than the COMMIT. The same shape as §21.
- **Identity, at a 2.31 verifier: a 2.32 peer's proof does not verify.** The tagged proof takes the *present but
  not verifying* branch: the keys are **not merged**, `identity_anchor_conflicts` increments, and the identity
  watcher re-raises it on every `sys/identity*` event for every 2.32 peer. Expect an un-upgraded node's
  `identity_anchor_conflicts` to **climb for the whole window** — it is not a poisoning signal there. A 2.32
  peer's handshake key still enters that node's `peer_keys` through the TLS anchor (`record_peer_anchor`), so
  directly connected peers stay verifiable; a 2.32 peer's **rotated** keys do not enter until the node upgrades,
  so do not rotate a 2.32 node's identity while 2.31 nodes must verify it.

**Will the compiler tell me?** No — it is signing behaviour; the API is unchanged. `sign_with_identity` is
unchanged too, but its doc now states the contract it always needed: the caller tags its own message.

**Migration.** Upgrade the fleet before relying on consensus from upgraded proposers, with
`require_identity_proofs` off until every node is on 2.32.0 (the flag's own rule), and without rotating a 2.32
node's identity while 2.31 nodes remain. Watch the two counters on upgraded nodes: a value still rising means a
peer still signs the old way; and read `identity_anchor_conflicts` on un-upgraded nodes as the window's noise
until they are upgraded. **The allowance closes in the next MINOR**, after which a bare signature is refused
everywhere.

## 24. `ConsensusResult`, `CommitError` and `ConsistencyError` gain `NotAMember` (2.32.0)

**What changes.** A group proposal from a node that is not in the group's roster is refused by name —
`ConsensusResult::NotAMember { slot, group }`, `CommitError::NotAMember { slot, group }`,
`ConsistencyError::NotAMember { group }`, and **403 `not_a_member`** from `POST /gateway/overlay/elect` and every
gateway route that reaches a group proposal — where it used to run, counting the proposer's own vote toward a
quorum drawn from a roster it was not in (CHANGELOG, 2.32.0 § Fixed). `cluster_propose` is unaffected.

**Will the compiler tell me?** Only if you matched without a `_` arm — all three enums are `#[non_exhaustive]`
(§13), so an exhaustive `match` inside this crate's dependants already needed one. **That arm must fail closed:**
a refusal read as a commit is the class of bug `ElectorateUnavailable` ended, one door over.

**Migration.** Join the group before proposing to it — `mesh().join_group(..)`, `POST /gateway/mesh/group`, or
`/gateway/govern/group` (`govern:write`) for a governed group. A client that elected a leader for a group its
node had not joined was never electing anything the group's members agreed to.

## 25. The gateway's doors answer only what they were asked by whom (2.32.0)

**What changes.**
- **The signal SSE streams refuse a protected kind.** `GET /signals/{kind}` and `GET /gateway/signal/sse/{kind}`
  answer `403 {"error": "protected_kind"}` for `mcp.invoke`, `skill.invoke`, `llm.invoke` and anything in
  `protected_rpc_kinds` — the body the raw routes have sent since 2.15.0. They used to stream every such request's
  frame (caller envelope, carried mandate, nonce) to any `mesh:read` holder. They refuse `rpc.result` and
  `bulk.result` the same way: a reply nobody claimed (late, or misrouted) used to stream to them.
- **`POST /gateway/rpc/respond` answers only a request your own `rpc/serve` stream delivered**: another principal's
  request, a nonce never streamed, or one older than the gateway's 300 s window is `403 {"error":
  "unserved_request"}` and nothing is emitted. The first answer is delivered; **a repeat from the same principal is
  `200 {"ok": true, "duplicate": true}`** and dropped (counted, `/stats` `rpc_respond_duplicates`) — so replicated
  serve loops under one bearer, which all receive each request, keep running. Any `mesh:serve` holder used to be
  able to answer any in-flight call by nonce. The 300 s window is the gateway's RPC ceiling: every gateway door
  waits at most that long (`/gateway/llm/call`'s `timeout_ms` is now clamped to it); an **in-process**
  `rpc_call` to an SDK-served kind with a longer timeout gets no reply past 300 s. On the mesh side a reply that
  carries a pending call's nonce from a node the call was not sent to is ignored and counted
  (`SystemStats::rpc_reply_sender_mismatches`, `/stats`); it used to consume the pending call and time the caller
  out. The sender is written by the emitter, so this closes the accidental case — a stray or late reply — not a
  peer that writes the target's id as its sender.
- **`mycelium-reason` 0.8.0: the façade routes act as the HTTP client.** `POST /gateway/reason/route` and
  `/gateway/reason/v1/chat/completions` carry the resolved principal to the provider and run the gateway's action
  preflight; a denial is `403` (`{"error": "policy"}` / OpenAI `permission_error`). Under the secure profile a
  provider without a caller-context marker at the gateway is failed over rather than called as the node.
- **An A2A task belongs to the identity that created it.** `tasks/get` and `tasks/cancel` answer only the bearer's
  principal that sent the task, and a `tasks/send` / `tasks/sendSubscribe` under an id another identity owns is
  refused — `-32004` — after any federation authorisation and before anything is dispatched (the id is reserved
  atomically, so two senders racing one new id cannot both run). An anonymous caller's task is answered only on the
  response (or stream) that created it. Any client used to be able to read or cancel any task by its caller-chosen
  id. `-32001` (not found) and `-32004` (another identity's) stay distinct: a send under a taken id must be refused
  anyway, so hiding existence on `get` would buy nothing.
- **`mycelium-tuple-space`: `GET /api/tuple` is `GET /gateway/tuple/overview`**, behind `tuple:read`; the old path
  answers 404. It sat outside the gateway's auth boundary and answered without a bearer.
- **`/gateway/llm/call` and `/gateway/llm/stream` run the action evaluator**: a denial is `403 policy` on `/call`
  and an in-stream `{"type": "error", "error": "policy"}` on `/stream`. Inert without an evaluator attached.
- **The OIDC key refresh is single-flight and rate-limited.** A token whose `kid` the node has not seen forces at
  most one JWKS refresh per 30 s (`JWKS_REFRESH_COOLDOWN`), and the fetch has a 10 s deadline; inside the cooldown
  such a token is refused without a fetch. After an IdP key rotation, tokens under the new key can therefore be
  refused for **up to 30 s** if an unknown `kid` was seen just before.

**Will the compiler tell me?** `SystemStats` gained a field, so an exhaustive struct literal breaks, and an
exhaustive `match` on `mycelium_reason::RouteError` needs the `Refused` arm; otherwise no — HTTP status codes and
JSON-RPC error codes.

**Migration.** A reader subscribed to a protected kind should read the decision trace (`mycelium explain`) or the
evidence journal instead; nothing in the SDKs subscribed to one by default. An SDK agent that serves and responds
under one bearer (every SDK does) needs nothing — replicas included: the losing replica's answer is accepted as a
duplicate. One that split serving and responding across two credentials must use one. Alert on
`rpc_reply_sender_mismatches > 0`: it names a misbehaving or misrouted peer (not every forger — see above). An A2A client that polls
`tasks/get` sends it under the same bearer as its `tasks/send`; an anonymous one reads the result it was already
given. A dashboard reading `/api/tuple` reads `/gateway/tuple/overview` with a `tuple:read` bearer.

## 26. A gateway off loopback needs a credential (2.32.0)

**What changes.** A node whose gateway binds a **non-loopback** `http_addr` — `0.0.0.0`, `::`, a LAN or pod
address — with **no credential model** (no `gateway_auth_token`, no `gateway_named_tokens` /
`gateway_scoped_tokens`, no `[oidc]`) **refuses to start**: `InvalidField { field: "http_addr" }`, the reason naming
the credential settings this build honours and the opt-in. It used to start and serve every gateway route to anyone
who could reach the port. Loopback is `127.0.0.0/8`, `::1` and an IPv4-mapped loopback; development on the default
`127.0.0.1` is unchanged. **A blank token anywhere is refused at `validate()`**, by the field's name: an empty or
whitespace-only `gateway_auth_token` (including `GOSSIP_GATEWAY_AUTH_TOKEN=""`), or a `token` in any
`gateway_scoped_tokens` / `gateway_named_tokens` entry — on every address and in every profile; such a node used to
start and, over HTTP/2, admit an empty bearer. Under
`profile = "secure-single-domain"` the profile is now **rev 4** (rev 3 added `gw.exposed_closed`, rev 4 adds `cons.safety_profile` — §31). Rev 3's addition, `gw.exposed_closed` (with `gw.not_open` at rev 2), refuses one node rev 2 admitted — a gateway whose only credential was a blank `gateway_auth_token`, which `gw.not_open` rev 1 read as enforced (and which `validate()` now refuses in every profile) — and otherwise names the waiver when `gateway_allow_unauthenticated` is set.

**Will the compiler tell me?** No — a start-time refusal. `GossipConfig` gained a field
(`gateway_allow_unauthenticated`), so an exhaustive struct literal breaks; `..Default::default()` is unaffected.

**Migration.** Check before upgrading: a node with `http_addr = "0.0.0.0"` (or `GOSSIP_HTTP_ADDR`) and no
credential, and any blank token (an empty env variable included — unset it instead). Set `gateway_auth_token` (or, in a `compliance` build, a token table or `[oidc]`) — the fix — or bind
`http_addr = "127.0.0.1"` behind a proxy. Where the network in front of the port really is the boundary (a private
Docker network, a demo), set `gateway_allow_unauthenticated = true` or `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED=1`;
the node then warns once at start, and its guarantee report reads `gw.exposed_closed: not_configured`. The
environment variable is a strict boolean: a value other than `true/false/1/0/yes/no` is refused.

## 27. Hosted WASM components are bounded in time and memory, confined on the mesh, and installed only from named publishers (2.32.0)

**What changes.**
- **Every guest call and instantiation has a wall-clock deadline**, `DEFAULT_CALL_DEADLINE` (5 s), metered or not and
  whoever signed the entry; past it the call ends `WasmHostError::DeadlineExceeded { deadline_ms }` /
  `InvocationOutcome::DeadlineExceeded` (counter outcome `deadline_exceeded`). Set it per host with
  `[hosts].call_deadline_ms` or `WasmHost::with_call_deadline` (`0` is refused by name; `with_call_deadline(None)`
  removes it). The serve loop and install run the guest on `spawn_blocking`; a trapped instance is re-instantiated
  from the compiled component rather than recompiled.
- **A component's linear memory is capped** at `DEFAULT_MEMORY_LIMIT_BYTES` (256 MiB; `HostState::with_memory_limit`
  per instance): a grow past it is answered no, and an initial allocation past it refuses instantiation.
- **`mesh.emit` is confined**: a component emits only under `comp/{namespace}/…` or a kind the host listed
  (`HostState::with_emit_kinds`), and never a protected kind (`mcp.invoke`, `skill.invoke`, `llm.invoke`, the node's
  `protected_rpc_kinds`). A refused emit is dropped, logged and counted
  (`mycelium_wasm_host_emits_refused_total{reason}`) — the WIT signature has no error channel.
- **A `[hosts]` table with no `trusted_publishers` refuses to load** (`hosts.trusted_publishers`); it used to install
  anything any peer published. `[hosts] accept_unsigned = true` keeps the old behaviour on purpose, and warns once.
- **A shadow-lane `tool/*` proposal is not an MCP tool** until it is accepted (it used to appear in `tools/list`).
- **The staging pull is bounded before its first byte** by the stage's ceiling (`DEFAULT_MAX_STAGE_BYTES`, 64 GiB;
  `StemOptions::max_stage_bytes`) and the entry's `size_bytes` hint; a failed stage backs off.

**Will the compiler tell me?** Partly. `WasmHostError` and `InvocationOutcome` each gain a variant and neither is
`#[non_exhaustive]`, so an exhaustive `match` needs the arm; `ConfinementError` gains `ProtectedKind`, `ForeignKind`
and `MalformedNamespace`, and `HostState::emit` now returns `Result`; `HostsDecl` (`call_deadline_ms`), `StemOptions`
(`max_stage_bytes`) and `RuntimeCtx` (`shadow`) gain fields, so an exhaustive struct literal breaks
(`..Default::default()` is unaffected). The deadline, the memory cap, the emit refusal and the `[hosts]` refusal are
runtime behaviour.

**Migration.** A guest call that legitimately runs past 5 s: raise `call_deadline_ms`. An embedder calling
`Instance::invoke` (still synchronous) from async code: move it to `spawn_blocking`, as the serve loop now does. A
component that emitted a kind outside its namespace: list the kind with `with_emit_kinds` if it is not protected work
(code-only for now — no unit-file field yet). A unit file with `[hosts]` and no publishers: add the publisher keys, or
`accept_unsigned = true` if unsigned installs are what you mean.

## 28. Durability: a failed append is not followed, a corrupt companion record refuses the open, and consensus records its answers first (2.32.0)

**What changes.**
- **A failed KV WAL append poisons the writer** until a snapshot repairs the file: every later append is answered
  `Err` (`LocalDurability::Failed` on the receipt path) or counted in `dropped_appends()`, and `/health` carries a
  `persistence` block (`wal_refusing_appends`, `reason`, `dropped_appends`). It used to acknowledge the next record
  behind a torn frame, and the next restart refused (or quarantined) the WAL.
- **The companion WALs (`mycelium-tuple-space`, `mycelium-blackboard`)** poison the same way; a corrupt record with
  data after it **refuses the open** (`InvalidData`, naming the file and the byte) — so the node does not become
  primary, and an Auto-mode node withdraws its candidacy — where every later record used to be truncated silently;
  a second store on one `wal_path` is refused (`WouldBlock`), with a `<wal_path>.lock` file beside each WAL; a
  secondary now syncs and compacts its WAL too; a compacted WAL may end in a lone `Ack` (older builds replay it as
  a no-op).
- **`persist.sync_mode` reads `not_configured` under `sync_mode = "os"`**, which is buffered like `async`, so a
  `secure-single-domain` node running it refuses to start.
- **The audit chain continues across a restart** with `[persistence]`: the head resumes after the longest verified
  prefix of the node's own stream, where a restarted node used to re-seal seq 0 over its genesis record. An exporter
  sees sequence numbers continue rather than restart.
- **Consensus records an acceptor's promise and vote before it answers** (a forced `fdatasync` per answer); one that
  cannot is not sent. `mycelium_consensus_timeouts_total{reason}` gains **`unrecorded`** (this node could not make its
  answer durable) and **`ballot_exhausted`** (the slot's decided floor is at the ballot ceiling — a forged floor,
  counted on `consensus_decided_floor_anomalies`).

**Will the compiler tell me?** `SystemStats` gains three fields (`consensus_decided_floor_anomalies`,
`consensus_ballot_space_exhausted`, `rpc_reply_sender_mismatches`), so an exhaustive struct literal breaks; the rest is
runtime behaviour.

**Migration.** Treat a `Failed` receipt as *not durable* and alert on `wal_refusing_appends`. A companion WAL that
refuses its open holds a corrupt record before its last: move the file aside to start empty (there is no
`on_unreadable = "quarantine"` counterpart), and do not delete a `.lock` file while a node runs. A secure-profile node
on `sync_mode = "os"`: set `flush`. An alert keyed on a consensus-timeout `reason` (§22): add `unrecorded` — read the
node's `/health` `persistence` block when it fires — and `ballot_exhausted`.

## 29. The SDKs send whole seconds and one path segment per value; TypeScript `scatterGather` waits for one reply (2.32.0)

**What changes** (`mycelium-py` 0.2.9 → 0.2.10, `mycelium-ts` 0.2.3 → 0.2.4, `langgraph-checkpoint-mycelium` 0.3.2 →
0.3.3).
- **Every client takes a scheme** (`scheme="https"` / `{ scheme: "https" }`, default `http`) and Python and the
  checkpointer a CA file (`ca_file=`); **the checkpointer sends a bearer** (`token=`, then `MYCELIUM_GATEWAY_TOKEN`)
  and needs `kv:read`, `kv:write`, `llm:read` **and `llm:write`**. Additive.
- **Timeouts, leases and TTLs travel as whole seconds, rounded up** (never below 1; a tuple `take`'s `0` stays the
  poll) — the gateway reads an integer, so a fraction used to be replaced by the route's default, refused 422, or
  truncated to a zero-second park. A negative, non-finite or past-`u64` value is refused by name (`ValueError` /
  `Error`) before any request.
- **A caller-supplied path segment is percent-encoded as one segment**, and a segment that cannot travel as one —
  `.`, `..`, empty, a lone surrogate — is refused before any request; the checkpointer reads such a row's blob id as
  `corrupt` (`IncompleteCheckpoint`) and never fetches it.
- **TypeScript:** a lost consistent write throws `SupersededError` (`status` 409); **`scatterGather` with no `minOk`
  waits for one reply and 10 s**, the gateway's and the Python SDK's default, where it waited for every target and
  5 s; `scatterGather([])` with no `minOk` now rejects with a `TimeoutError` at once (the gateway's 504) where it
  resolved `[]`.
- **A mailbox stream is at-most-once across a drop** (the gateway tombstones each event as it enters the stream's
  queue); the docs said at-least-once. No SSE stream resumes after a drop — the gateway has no resume point.

**Will the compiler tell me?** No — the TypeScript `SupersededError` still extends `Error`, and the rest is values
and runtime refusals.

**Migration.** A TypeScript caller that relied on hearing from every target passes `{ minOk: targets.length }`, and
one that may pass an empty target list passes `{ minOk: 0 }` or skips the call. A caller that passed a fractional
timeout gets the next whole second. A caller whose ids legitimately contain `/` now reaches the route it named; one
that used `.` or `..` as an id must choose another. A checkpointer behind a token-protected gateway sets `token=`
(or the environment variable) and grants `llm:write`.

## 30. Quorum evidence is written by nodes that care about a kind (2.32.0)

**What changes.** `sys/quorum/{kind}/{sender}` — the evidence `quorum_persistent`, `last_signal_persistent` and a
`watch`'s fallback read — used to be written by **every** node that admitted a signal of that kind, for every
sender, at up to one write per `(kind, sender)` per second. A sender chooses both the kind and the sender id it
puts in a frame, so a flood of invented kinds or senders became KV keys appended to the WAL, gossiped to the fleet
and never collected (row B of the post-360 hardening plan; #602's reviews). Now a node writes evidence for a kind
only when:
- a local **worker** subscribes to it (`signal_rx`, `rpc_rx`, a serve stream — not an SSE tap), or
- it was **asked about** recently: `quorum`, `quorum_for_group` and `last_signal` pin the kind for one
  `signal_window_secs`; `quorum_persistent(kind, window)` pins it for `max(window, signal_window_secs)`;
  `last_signal_persistent` for one `signal_window_secs`. A `watch` renews its pin on every poll.

Per kind, a node writes evidence for at most 1024 senders at a time (`SIGNAL_LOG_MAX_SENDERS_PER_KIND`): a
further sender is skipped and counted (`gossip_quorum_evidence_skipped_total`) until a slot's last write is older
than `signal_window_secs`. That bounds a **rate, not a total** — about 1024 new evidence keys per kind per signal
window; the keys are not collected, and a reader's own window (`quorum_persistent(kind, window)`) may be longer
than the signal window, so older keys can still count there. Forged senders on a kind this node works on add keys
at that rate. Across kinds, at most 4096 distinct `(kind, sender)` writes a second. A kind with no worker whose pin
has lapsed forgets its senders at the next GC tick.

**Who notices.**
- **An observer outside a group.** A node reading `quorum_persistent("k", …)` for a kind its *members* emit used to
  see evidence written by every member that relayed `k`. Members with no worker on `k` and no query of it now write
  nothing; the evidence comes from nodes that subscribe to or ask about `k` — including the observer itself, from its
  first query on (its own reads pin the kind).
- **A poller slower than its window.** A reader polling `quorum_persistent` less often than its pin lasts sees a gap
  between pins; the pin lasts at least the window it asks about, so polling within that window keeps it.
- **More than 1024 senders on one kind within the signal window**, or more than 4096 distinct `(kind, sender)`
  evidence writes in one second: the excess is not recorded.

**Will the compiler tell me?** No — fewer keys under `sys/quorum/`.

**Migration.** A node that must contribute evidence for a kind should subscribe to it (a worker), or call
`quorum_persistent(kind, window)` / `last_signal_persistent(kind)` at least once per window. Keys written before the
upgrade stay; nothing collects `sys/quorum/`.

## 31. A safety-sensitive proposal needs an electorate group, whose members are fixed at genesis (2.32.0)

**What changes.** Post-360 plan row P2 (`docs/design/consensus-electorate.md` §8). With `consensus_require_electorate`
(env `GOSSIP_CONSENSUS_REQUIRE_ELECTORATE`; required by `profile = "secure-single-domain"` **rev 4**, guarantee
`cons.safety_profile`), a lock, a leader election, a consistent write, a capability-authz policy, a commitment award or
any proposal flagged `safety_sensitive` is refused `ElectorateNotGoverned` unless an **electorate group** decides it.
An electorate is a genesis decided by every member it names, and its membership is **fixed at genesis**: declaring a
changed roster is `MembershipFrozen`. In 2.32.0 changing an electorate's members was not built; it is now a migration
(§34). In 2.32.0 the fleet's exclusive default is set once, at genesis (a second is refused by name), and cannot move;
since §34 it moves by the holder's retirement.

**Will the compiler tell me?** Partly. `ConsensusResult` (`#[non_exhaustive]`), `CommitError` and
`ConsistencyError` gain `ElectorateNotGoverned`, `ElectorateStale` and `ElectorateMismatch` — a `_` arm must fail
closed. `ConsensusConfig` and `GossipConfig` gained fields (an exhaustive literal breaks). The rest is refusals by name.

**Migration.** Under the secure profile: set `consensus_require_electorate = true` (rev 4 refuses `start()`
otherwise), declare the electorate groups from their rosters (`POST /gateway/govern/electorate`), and mark one
`exclusive_default` for the cluster-scoped verbs — once, only once every node runs this release. **Size each
electorate for the failures it must survive for its whole life**: a dead member lowers its fault tolerance, and a lost
majority stops it — including, for the default group, the cluster-scoped exclusive verbs. A `lock/`, `consistent/`,
`capauthz/` or commitment-award slot proposed on any group but the fleet's default is refused, as is `leader/{g}` on
any group but `g`.

**The surface, in one place** (added at the 2.32.0 cut):
- **API:** `GossipAgent::declare_electorate(group, exclusive_default)` decides a genesis (eight tries, 250 ms doubling
  to 4 s) and returns the electorate unchanged on a group that has one; `ElectorateError::MembershipFrozen` for a
  changed roster, `ElectorateError::Refused` for a precondition no retry changes (a door refusal, a second default).
  `ConsensusHandle::exclusive_propose` / `exclusive_propose_receipt` decide a cluster-scoped exclusive slot in the
  fleet's `exclusive_default` group — `distributed_lock`, `LockService`, `consistent_set`, the lock, consistent and
  log-claim routes, `mycelium-commitment`'s linearizable award and `set_capability_authz_via_consensus` now go there.
  `consensus_electorate` only restates the default; a disagreeing setting is refused.
- **HTTP:** `POST /gateway/govern/electorate` (`govern:write`, audited when something is decided); `409
  membership_frozen`, `409 refused`; `403 electorate_not_governed`; an `ElectorateMismatch` / `ElectorateStale`
  answer on the consensus routes.
- **Counters:** `mycelium::electorate_records_refused` (a record written straight into the store, not adopted) and
  `mycelium::electorate_roster_mismatches` (a roster that differs from the member set by identity — the trace an
  embedded `join_group` or a `grp/` write leaves on an electorate group).
- **Wire v12, appended:** `PrepareIn`, `ProposeIn`, `StaleElectorate`; an acceptor answers only its own electorate.
- **Rolling upgrade:** an electorate whose members are not all on 2.32.0 times out rather than commits, and a pre-P2
  node still proposes the exclusive verbs to the whole cluster — mark an `exclusive_default` only once every node runs
  2.32.0.
- **Stated limits (2.32.0):** changing an electorate's members, or moving the default, is not built in this release
  (both are §34 now); a lost majority is unrecoverable; **two default declarations made at once, within gossip lag, stop the exclusive verbs
  fleet-wide with no escape in this release** (group-scoped work outside the exclusive families keeps running);
  genesis assumes its members agree on the roster; without `[tls]` the certificates are unauthenticated.
- **The profile, in two steps this release:** `secure-single-domain` was rev 2 in 2.31.0; **rev 3** adds
  `gw.exposed_closed` (§26) and **rev 4** adds `cons.safety_profile` (this section). A 2.32.0 node under the profile
  needs both.

## 32. The transport is bounded: silent, slow and stalled peers are closed; the residual is stated (2.32.0)

**What changes** (row B of the post-360 plan, as narrowed by the maintainer on 2026-10-11).
- **Accept path:** the TLS accept, then the first byte of the first frame, must each arrive within
  `handshake_timeout_ms` (10 s); an established connection silent for `inbound_idle_timeout_secs` (300 s; `0` =
  never) is closed. A frame being received must move a byte every `peer_read_stall_timeout_ms` (60 s) and keep
  **1 KiB/s** after it (`peer_min_rate_bytes_per_sec`). A header no longer reserves the frame size it claims.
- **Outbound writer:** connect + TLS bounded by `handshake_timeout_ms`; a frame being sent must move a byte every
  `peer_write_stall_timeout_ms` — **1 140 s (19 min) by default**, 1.5 × the measured worst chunk a `flush` receiver
  applies while not reading; eviction and shutdown interrupt a blocked write. A peer has at most one anti-entropy
  reply in flight.
- **Signals:** admission rolls against the least-full work-bearing subscriber (SSE routes are taps and never count),
  so one stalled subscriber no longer vetoes its kind; the signal log keeps at most 4096 kinds and 1024 senders per
  kind; `sys/quorum/` evidence as in §30. `RpcRequestRx::recv` ends at shutdown.

**The residual, plainly:** the accept path is bounded against silent and slow connections; **an attacker that keeps
talking can hold the connection slots it obtained from free permits**, up to `max_connections`. Mitigations: mTLS (a
non-member fails the handshake within `handshake_timeout_ms`) and the opt-in `max_connections_per_source` (default
off; exact IPs, so an IPv6 /64 is not covered). On the write side there is no rate floor: a peer that reads one byte
per stall window parks its own writer and its reply for as long as it keeps doing so.

**Will the compiler tell me?** Partly. `GossipConfig` gains the six fields above, `SystemStats` eight counters
(`inbound_connections_timed_out`, `inbound_frames_stalled`, `inbound_per_source_refused`, `outbound_stalls`,
`anti_entropy_replies_skipped`, `signal_handler_drops`, `signal_log_kinds_evicted`, `signal_log_kinds_refused`) and
`CoreCtx` the public `transport_bounds` — an exhaustive struct literal breaks; `..Default::default()` is unaffected.
`mycelium_core::writer::{run_peer_writer, get_or_spawn_writer, request_state}` take a `WriterTiming` (no longer
`Copy`) where they took the idle `Duration`, and `ConnContext::writer_idle_timeout` is `writer_timing`; the `bytes`
requirement is `1.9`.

**Migration.**
- `validate()` refuses `inbound_idle_timeout_secs` at or below a non-zero `writer_idle_timeout_secs`; a fleet whose
  writers never idle-close (`writer_idle_timeout_secs = 0`) sets `inbound_idle_timeout_secs = 0`.
- A joiner bootstrapping from many peers over a thin shared link needs senders × 1 KiB/s: set
  `peer_min_rate_bytes_per_sec = 0` there.
- A fleet with no `flush` nodes can lower `peer_write_stall_timeout_ms` well below 19 minutes.
- On a plaintext mesh, or where one address may hold many connections, set `max_connections_per_source`; alert on
  `inbound_connections_timed_out`, `inbound_frames_stalled` and `outbound_stalls`.
- Opacity hints and local emit shedding read `SignalHandlers::fill_ratio` as the least-full work-bearing subscriber.

## 33. Leadership is leased, and a lock, a lease and a leadership end in one decision record (2.32.0)

**What changes** (row A of the post-360 plan, with C1 and C2; design record `docs/design/lock-lifecycle.md`).
- **`elect_leader` and `elect_leader_receipt` lease 30 s by default** (`DEFAULT_LEADER_LEASE`). Calling again
  renews and keeps the lineage; **`release_leadership(group)`** (new, async, durable) steps down, a renewal in flight
  included; `elect_leader_with(group, LeaderTerm::Permanent)` is the opt-in for the old behaviour. Over HTTP,
  `POST /gateway/overlay/elect` leases by default and takes `ttl_secs` or `"permanent": true`; `DELETE
  /gateway/overlay/elect/{group}` steps down (`200`, `404 not_leader`, `500 release_unrecorded`). Before 2.32.0 a
  leadership was permanent and a dead leader was reported for ever.
- **What Paxos decides is a decision envelope** — the value with its window, lineage, original proposer and fencing
  token — written under `consensus/life/{slot}/{ballot}` and read by the highest ballot; a release writes a marker.
  `consensus/decided/` is a refusal floor only. A lock's token is now the decision's token (still monotonic across
  holders when the prior decision's record reached the new proposer).
- **`LockGuard` has a deadline:** `expires_at_ms()`, `deadline()` and `is_expired()`; a guard is never issued past
  its deadline, and the gateway answers **409 `expired_before_grant`** where it would have been. A lock's lease is
  its TTL rounded up.
- **A legacy value adopted in flight is wrapped in a lease**, never made permanent — the adopter's lease, or **30 s**
  when the adopter asked for permanence: a 2.31 permanent leadership released the legacy way is not resurrected by the
  next upgraded proposal. The cost: a slot decided once by a 2.31 node and adopted while its decision is still in
  flight can take a different value after that 30 s wrap ends (`lock-lifecycle.md` §7) — **decide a commit-once
  permanent slot after the upgrade completes**. A slot committed permanently before the upgrade has no decision
  record and is read, and released, the legacy way.
- **Acceptor state is collected** once its decision or lease is over (a collector task beside each listener,
  bounded per pass): the slot shrinks to a node-owned, fsynced floor; lease markers go after their expiry plus the
  drift bound, permanent markers never.
- **Wire v12, five appended consensus variants** (`PrepareTerm`, `PrepareAckTerm`, `ProposeTerm`, `PromiseTerm`,
  `CommitTerm`) and an acceptor-record tag `0x03`. An upgraded node still writes the legacy keys
  (`consensus/committed/`, `lease`, `decided`) and the legacy `Commit`, which older nodes read the old way.

**Will the compiler tell me?** Only in part. `LeaderTerm` is new and `#[non_exhaustive]`; `LockGuard`'s fields are
private, `ConsensusListenerHandle` and `TaskCtx` gained private fields — nothing an embedder constructs. The lease
itself is runtime behaviour: code that elected once and assumed it for ever compiles unchanged and loses the
leadership after 30 s.

**Migration.**
- **A caller that holds leadership** renews by calling `elect_leader` again well inside the lease (every ~10 s), or
  asks for `LeaderTerm::Permanent` / `"permanent": true` on purpose; step down with `release_leadership` / `DELETE
  /gateway/overlay/elect/{group}` rather than by stopping. The SDKs expose no release verb yet (row G); their
  `elect_leader` now returns a 30 s leadership — call it again to renew.
- **A lock holder** checks `is_expired()` / `deadline()` before acting and fences the resource on the token; a
  client that sees 409 `expired_before_grant` retries.
- **Upgrade every node.** An upgraded proposer times out rather than commits until a quorum of its acceptors is
  upgraded (they ignore `ProposeTerm`), as with §21. During the window an older reader still reads the legacy keys,
  with their old failure modes (a late COMMIT can re-stamp a released lock there), and an adoption of a value first
  proposed by an older node takes the adopter's window.
- **Tests that withhold frames** build with `mycelium`'s `test-frame-filter` feature (`mycelium-core/test-frame-filter`);
  nothing shipped enables it.

**Not built:** an SDK `release_leadership` verb; collection on a node that proposes without a listener; releasing
a permanent decision whose original proposer is gone for good (design §5).

## 34. An electorate's members change by a migration that terminates (2.33.0)

**What changes.** Post-360 plan row P2's follow-up (`docs/design/consensus-electorate.md` §8.3). 2.32.0 said *declare a
new group and move the work yourself — nothing decided in the old group is carried* and *the default cannot move*.
Now who decides changes by a **migration** in three governance acts, each a consensus decision: declare the
**successor** first, naming its predecessors (`declare_successor_electorate`, `{"group": "G2", "predecessors":
["G1"]}`) — it decides nothing until each has retired to it; **retire** the group into it
(`retire_electorate`, `{"group": "G1", "retire_to": "G2"}`) — a strict majority of G1 decides, every member closes G1
at its promise, and the fleet's default passes with it when held; **complete** (`complete_migration`, `{"group":
"G2", "complete": true}` on a member of G2) — the carry set is enumerated from a strict majority of G1's acceptor
memory, every slot is carried with one ballot of G2 (the decision envelope whole: a lock keeps its holder's window, a
released lock stays released), and `electorate/G2/carried/G1` is decided, after which G2 decides anything without G1
and G1's members may be removed. Before the completion G2 decides nothing outside the carried slots, at the door and
at every acceptor. Two or more predecessors is a merge. A predecessor that cannot retire into G2 any more (its
retirement to another successor is visible) is **dropped** (`drop_predecessor`, `{"group": "G2", "drop_predecessor":
"P"}`; a G2-majority decision); `"force": true` asserts, outside the protocol's guarantee, that P's majority is gone for
good — audited, refused without it while P may still retire, and a false assertion ends as a detected conflict on the
carry, never a prevented one. A group retires only once every predecessor is complete or dropped — checked by every
acceptor at the prepare, before it closes. A carry that finds another value already decided above the carried one
reports the slot as a `conflict` in the completion and counts it on `commit_conflicts`; the completion still decides. `GET /gateway/govern` shows `predecessors`,
`retired_to` and each predecessor's `migration` phase.

**Will the compiler tell me?** Partly. `ElectorateDecl` gained `predecessors` and `Retirement` is new (an exhaustive
literal of `ElectorateDecl` breaks; `..Default::default()` is unaffected); `ElectorateError` (`#[non_exhaustive]`)
gained `Retired`, and `MigrationState` / `MigrationPhase` are new. `AcceptorSlot` gained `groups` (crate-private).
The rest is refusals by name.

**Migration.** Nothing to do for a fleet that never migrates: a genesis without predecessors is byte-for-byte
2.32.0's, and the acceptor record of a slot never claimed on an electorate group is unchanged. To migrate: every
member of the retired group and of the successor runs this release — a 2.32.0 member ignores the four appended
variants (`CarryManifestRequest`, `CarryManifestPage`, `CarryPrepare`, `CarryPropose`), so a predecessor needs a strict
majority of upgraded members to be enumerated and a successor with an un-upgraded member times out its carry ballots;
a 2.32.0 node decodes a successor's genesis without its predecessors and computes another digest, so it never answers
the successor and the successor never answers it. Migrate while the group **has its majority**: a group that lost
it cannot be retired or enumerated, and its repair is not built. Configure `[persistence]` on every member (§8.3's
restore-or-retire rule): the carry set is complete because the group tag is in the durable acceptor record.

**The surface, in one place:**
- **API:** `GossipAgent::declare_successor_electorate(group, &[predecessors])`, `retire_electorate(group, successor)
  -> Retirement`, `complete_migration(group) -> Vec<MigrationState>` (idempotent; `NotDecided` names the slot a carry
  stopped at, retried with the bounded backoff), `drop_predecessor(group, predecessor, force) -> PredecessorDrop`,
  `migration_state(group)`, `electorate_retirement`, `electorate_completion`, `electorate_drop`;
  `ElectorateError::Retired { successor }`.
- **HTTP:** `POST /gateway/govern/electorate` with `predecessors`, `retire_to`, `complete` or `drop_predecessor` (`govern:write`; each
  decision audited, an undecided retirement attempt too); `409 retired`, `409 refused` (a successor that does not name
  the retiree, a predecessor retired elsewhere, a retirement with an incomplete carry, a retirement that drops or
  claims the default wrongly), `409 not_decided` (a record not visible here yet; a carry that could not finish, naming
  the slot). `GET /gateway/govern` lists each electorate's `predecessors`, `retired_to`, `migration`.
- **Counters:** `mycelium::electorate_waiting_refusals` (an acceptor refusing while a migration is not visible to
  it), `electorate_retirements_undecided`, `migration_slots_carried`, `migration_completions`,
  `migration_manifest_pages`; metrics `mycelium_electorate_waiting_refusals_total`,
  `mycelium_electorate_retirements_undecided_total`, `mycelium_electorate_slots_carried_total`,
  `mycelium_electorate_migration_completions_total`, `mycelium_electorate_manifests_total`.
- **Wire v12, appended:** `CarryManifestRequest`, `CarryManifestPage`, `CarryPrepare`, `CarryPropose`; the
  retirement, the completion and the drop are ordinary `PrepareIn`/`ProposeIn` on `electorate/{g}/retire`,
  `electorate/{g}/carried/{p}` and `electorate/{g}/drop/{p}`, certified under `consensus/electorate-cert/{g}/…`. A
  2.32.0 member of a retired group votes for its retirement **without closing**: with one such member a value can be
  chosen after the retirement and safety rests on the carry set (enumerated from the upgraded members) and the
  conflict tripwire; with two, no majority of manifests can be gathered — stuck, not unsafe. Migrate once every member
  is upgraded.
- **On disk:** a slot claimed on an electorate group writes its acceptor record with tag `0x04` — the 2.32.0 record
  plus the group names — a few bytes per slot per node, never removed.
- **Stated limits:** a group that lost its majority cannot migrate (DR not built); the carry is one ballot per slot,
  sequential; a value a restarted predecessor member holds only by digest and no decision record resolves stops the
  carry at that slot, named; the claim is for slots decided only in the electorate (an ordinary slot also proposed
  under another scope is not enumerated); two default declarations within gossip lag are escaped by a merge.

## 35. Wire and crypto: a TLS node can refuse unsigned KV frames, KV signatures are domain-tagged, a certificate's key is read structurally, and §23 closes (2.33.0) — window closed in 2.34.0 (§40)

> **Closed.** The two allowances below held for 2.33.0 only. From the release after it (§40) a TLS node refuses an
> unsigned KV `Data` frame and a bare KV `SignedData` signature whatever `kv_require_signed_frames` says; the setting
> is a retired no-op (accepted, warned at `start()` when set, `#[deprecated]`); `kv_unsigned_frames_accepted` and
> `kv_untagged_signatures` stay on `GET /stats` at zero and their metrics are no longer emitted. **Upgrade a 2.32
> fleet to 2.33 before going further**: a 2.32 node's KV writes reach a node past 2.33 only by anti-entropy. The
> anti-entropy residual below is restated in §40, not closed.

Post-360 plan row F. Wire **v12** unchanged — no frame gains or loses a byte; what changes is which frames a node
accepts and what a signature is over.

**What changes.**
- **KV `SignedData` is domain-tagged.** A node signs `mycelium.kv/update/1 ‖ u32 len ‖ canonical` rather than the
  canonical update bytes bare (`framing::kv_signing_message`), beside the identity proof's and the consensus
  payload's tags (§23). **One release:** an upgraded receiver verifies the tagged form first and still accepts the
  bare 2.32 form, counted (`GET /stats` `kv_untagged_signatures`, `mycelium_kv_untagged_signatures_total`). Frames,
  not peers.
- **A signed frame's signer must be its sender.** A `SignedData` frame whose `signer` is not the update's `sender` is
  dropped and counted (`kv_signer_mismatch`, `mycelium_kv_signer_mismatch_total`, a warning naming both and the key).
  Before, the signature was checked against `signer`'s key and the update applied as `sender`'s, so a member could
  write as anyone under its own valid signature. No window: no version of Mycelium sends such a frame.
- **Every write a TLS node originates is signed.** Twenty-four write sites — membership, mailboxes, state machines,
  opacity, the gateway's log/KV/offset routes, MCP tombstones, the soft-state advertiser, and the connection
  handler's quorum evidence (`sys/quorum/…`) — built a bare `Data` frame and never signed, even under `[tls]`. They
  now go through `framing::local_kv_wire_msg`, and `scripts/check-signed-dispatch.sh` refuses a new one.
- **A TLS node can refuse an unsigned `Data` frame.** Before, the frame was applied whatever the node's posture, so a
  member could write under another member's `sender` hash by not signing. **One release:**
  `kv_require_signed_frames` (`GOSSIP_KV_REQUIRE_SIGNED_FRAMES`) defaults to `false`; an unsigned frame is applied
  and counted (`kv_unsigned_frames_accepted`; `mycelium_kv_unsigned_frames_total{outcome="accepted"}`). Set it and
  the frame is dropped and counted (`kv_unsigned_frames_refused`, `outcome="refused"`). The guarantee report
  resolves it as `mesh.signed_writes` (`enforced` / `not_configured`); `secure-single-domain` does not require it
  this release. Plan row F2 — the next MINOR — refuses unconditionally. Without `[tls]` the setting is inert and
  `start()` warns so. **Exempt:** one unsigned frame only — a sealed identity record
  (`sys/identity-signed/{n}`, not a tombstone) that authenticates itself: its proof verifies under a key in its own
  history and, when the receiver already holds keys for `n`, under one of those (counted, `kv_identity_exempt_frames`,
  and noted at most once a minute per connection). A node publishes it first, unsigned, before its TLS identity is
  installed — first contact rests on it — and then publishes the legacy `sys/identity/{n}` and proof **signed**. Every
  other identity frame (a bare record, a proof alone, garbage, a tombstone) is refused under the flag like any
  unsigned frame. The first cut (#611's first fix round) exempted any identity frame whose `sender` named its key — and
  `sender` is the writer's to choose; the second review reproduced impersonation and silencing through it. A record must also **contain every key the receiver already holds or has stored for `n`** — a node's
  history only grows — so a genuine pre-rotation record replayed with a fresh timestamp is refused, whatever the flag
  says, and counted (`kv_identity_stale_refused`; #611's third review, N4). What remains: **first sighting is trust on
  first use** — with nothing held or stored for `n`, the first self-proving record is taken (the CA anchor of a direct
  connection is what closes it); and with `require_identity_proofs` off a member that has already written a key into
  `n`'s stored legacy record (under its own signature) makes `n`'s later unsigned sealed records stale here — they then
  arrive signed or by anti-entropy. The same refusal meets a legitimate node that rotated and then restarted
  without persistence (its start-time history is only its current key) or was re-keyed from scratch: its sealed record
  is counted stale where peers hold older keys for it, and the warning names that observation, not an attack. Peers
  that already hold its current key lose nothing; its signed writes still verify. **It is bypassable through
  anti-entropy** (below).
- **A peer certificate's key is read from its `SubjectPublicKeyInfo`, structurally** (`tls::ed25519_key_from_cert_der`),
  not by scanning the DER for the Ed25519 SPKI prefix. The scan returned the first match anywhere — a serial number,
  a name, an extension — so a node holding the CA key could mint a certificate that anchors as another member and
  passes a removal of its own key. Local; no window.
- **An identity tombstone removes no keys.** Before, one tombstone of `sys/identity/{n}` — unsigned, or signed by any
  member as itself — made every receiver's identity watcher drop `n`'s keys, after which `n`'s signed writes were
  dropped as from an unknown signer. Now a node's keys leave only through membership removal (the ledger) or
  accumulate through a verified rotation. A node is also found by its sealed record alone, not only by the legacy one.
- **§23 closes.** The bare identity proof and the bare consensus signature are refused; the two counters are gone.

**Mixed fleet, direction by direction** (the 2.30.0 shape, §21):
- **A 2.32 node's KV writes at an upgraded node: accepted, counted** — its `SignedData` as the bare form, its
  agent's unsigned `Data` frames as unsigned (refused instead if the upgraded node sets `kv_require_signed_frames`).
- **An upgraded node's KV writes reach a 2.32 peer only by anti-entropy, until that peer is upgraded.** Upgraded
  nodes sign tagged at once — the 2.32.0 shape, in which #585's proofs were tagged from the first upgraded node —
  and a 2.32 verifier checks the bare bytes only, so it drops an upgraded peer's `SignedData`, **does not forward
  it**, and **logs a `warn` for every frame it drops** (`SignedData … failed Ed25519 verification`). Every write an
  upgraded node originates — the twenty-four kinds above included — reaches a 2.32 node by the next anti-entropy
  exchange (`health_check_interval_secs`, 10 s by default), hop by hop, rather than by gossip. Expect latency, not
  loss, and a noisy 2.32 log: **upgrade the fleet promptly**, not over days. An upgraded node's own legacy identity
  record is among these writes now (signed), so a 2.32 node that is not directly connected to it learns its key by
  anti-entropy; a directly connected one has it from the TLS handshake. Put plainly: **a 2.32 peer finds an upgraded
  node only by anti-entropy unless it dialed that node itself, and until then the upgraded node's consensus messages
  to it go unverified** (dropped as from an unknown signer).
- **An upgraded node requiring signed frames drops a 2.32 peer's agent writes until that peer is upgraded** — set
  `kv_require_signed_frames` once every peer is past 2.32.
- **A 2.31 node and an upgraded node do not verify each other's identity proofs or consensus messages** (§23 is
  closed): upgrade through 2.32. Upgrading straight from 2.31 leaves a 2.31 node **worse off than one with no proof at
  all**: its bare identity proof is refused, so its key never enters an upgraded peer's `peer_keys`, every
  `SignedData` it sends is then dropped as from an unknown signer, and its consensus messages are dropped — where a
  node publishing no proof is still accepted on first use while `require_identity_proofs` is off. Upgrade to 2.32
  first.

**Will the compiler tell me?** Only for an exhaustive `GossipConfig` literal (a new field). The rest is wire
behaviour.

**Migration.** Upgrade from 2.32, not from 2.31. Watch `kv_untagged_signatures` and `kv_unsigned_frames_accepted` on
upgraded nodes: a value still rising means a peer still signs the old way or not at all. When both stop rising
everywhere, set `kv_require_signed_frames = true`. Alerts on `mycelium_identity_untagged_proofs_total` or
`mycelium_consensus_untagged_signatures_total` should be removed.

**Not covered.** Anti-entropy: a `StateResponse` entry carries no author and no signature and is applied by LWW, so a
member can still introduce a value for any key through a state reply — the residual the threat model's Boundary A
states; the `sys/` tripwire does not count an entry for a key the victim holds nothing under. **With
`require_identity_proofs` off** (the default until row S, §41), the identity of another member is still writable by a member under
its **own** signature: a signed write of `sys/identity/{v}` from M is a valid frame (signer = sender = M), and an
unproven legacy history is merged on first use — the anchor tripwire counts it (`identity_anchor_conflicts`), it
does not prevent it. `require_identity_proofs` is what closes that; a replay of a genuine sealed record re-asserts
only keys its node published (keys accumulate). Role claims, audit
records and revocation events are still signed over untagged canonical bytes (`what-is-proven.md`).

## 36. Companion doors are bounded and checked: a blob quota, a one-segment run id, an award that names its requirement (2.33.0)

**What changes.** Post-360 plan row H (#609). `mycelium-reason` 0.9.0: `FsBlobStore::open` is **bounded at 1 GiB**
(`DEFAULT_BLOB_QUOTA_BYTES`; `open_with_quota(dir, bytes)` for another, `u64::MAX` for none, `0` refused) and
`PUT /gateway/reason/blob` answers **507 `quota_exceeded`** when a put would pass it — a blob already held still
answers 200, and the 413 `too_large` per-blob ceiling is unchanged. A caller-chosen **`run_id` is one bounded segment**
(non-empty, ≤ 128 bytes, ASCII letters, digits and `- _ . : @ +`, not `.` or `..`): `GET /gateway/reason/trace/{run_id}`
and `POST /gateway/reason/route` answer **400 `bad_run_id`**, the façade `400 invalid_request_error` / `bad_run_id`
(`param: "run_id"`); `TraceRecorder::new` returns `Result<_, RunIdError>`; `replay` reads only the key shape a recorder
writes; run ids are validated, runs are not owned. `mycelium-commitment` (on the 2.x train): the declarer **closes**
a requirement (`close(requirement, key, now_ms)`, at or after its deadline, appended to `cn/{requirement}/closes`) and
an award counts only the offers the close names — **no award before a close** (`NotClosed`); a close too large for one
KV write is `CloseTooLarge`; the blob quota charges each file at least one 4 KiB block; offers, reports and assessments are read only for their own
requirement; `award_of` reports only a record naming its requirement and operation; `award_of_verified(requirement,
declarer, resolve)` takes the declarer the caller trusts; `plan_award_verified` and
`commit_award_linearizable_verified` are the checked path — which a member can still steer by deletion: a close names offers by log position and hash, and the award re-reads them from the stream — so a member who deletes or rewrites another participant's named offer removes it from the candidates, and the award does not show it (the close and `close_sha256` are untouched). **Follow-up, not built:** carry each named offer's signed bytes inside the close and award from that copy.

**Will the compiler tell me?** For `TraceRecorder::new` yes (a `Result` where a value was), and for
`award_of_verified` (a `declarer` parameter), and for an exhaustive `Award` literal (`close_sha256`). `CommitmentRefusal`
gained variants (`#[non_exhaustive]`; a `_` arm must fail closed). The rest is runtime: an award without a close is refused `NotClosed`; a 2.32.0 client sending a run id
with `/` gets 400 where it got a trace of another run; a client that stored past 1 GiB gets 507 where it got 200.

**Migration.** Open the store with the quota your node needs (`BLOB_QUOTA_BYTES` on `reason_node`; a store holding
more than its quota at open keeps every file and refuses only *new* puts). Run ids: fold `/` and whitespace at the
client (`reheal_node` folds a model name's `/`). Awards: the declarer calls `close(requirement, key, now_ms)` once
the deadline has passed on its clock, then awards as before; a declarer with keys signs the close and plans with
`plan_award_verified(requirement, rule, now_ms, declarer, resolve)`, and keeps the `Close` that `close` returns — an
overwritten close is recovered by re-asserting it (`close` again on the same handle, `reassert_close(&kept)` after a
restart), which never admits an offer the first close did not.
The Python SDK and the LangGraph checkpointer are unchanged — a 507 or 400 surfaces as `httpx.HTTPStatusError` with
the route's body.

## 37. Nineteen public items (eighteen names) nobody references are deprecated, not removed (2.33.0)

**What changes** (post-360 plan row J, PR #608). A sweep of every `pub fn` / `const` / `struct` / `enum` / `type`
/ `trait` in the library crates against every file in the repository — `src/`, every `mycelium-*` crate, `tests/`,
`examples/`, both SDKs' sources and docs, and `docs/` — found twenty items (nineteen names — `with_max_tokens` is two methods) whose only occurrence in the tree is
their own definition (the grep for each is in the PR). The private companion repository was searched the same way:
it calls one of them, `AeEvidence::audit_outcome` (`compliance`), so that one is **not** deprecated — the note below
would be false for it, and its consumer builds with `-D warnings`. The other nineteen items (eighteen names) are used in neither. Each carries `#[deprecated(since = "2.33.0", note =
"…")]` with the same note: *no caller, test, SDK or document in the repository references it … kept on the 2.x line
— open an issue if you use it and it will be undeprecated.* Nothing is removed; the 2.x line removes nothing.

`mycelium_core::MeshHandle::group_quorum_prehashed` · `mycelium_core::receipt::…::with_replica_sync` ·
`mycelium_core::kv_ns::{MANDATE, CONSUMER_LOG, LOCK}` · `mycelium_effects::Counting::with_counts` ·
`mycelium_sim::bundle::…::path_for` · `mycelium_wasm_host::MeshArtifactSource::cached_len` ·
`Provisioner::disable_resource_policy` · `Provisioner::decision_trace` · `mycelium_wiki::…::with_semantic_lint` ·
`mycelium_wiki::lint::…::with_max_tokens` and `reconcile::…::with_max_tokens` · `RequestPrincipal::is_client` · `AgentStateMachine::set_task_id` ·
`mycelium::federation::{verify_descriptor_rotating, verify_policy}` (`tls`) ·
`FederationClient::with_credential_lifetime` · `mycelium::knowledge::store::…::issuers_about`.

A twentieth candidate, `Preflight::is_inert` (`GatewayPreflight::is_inert`, now in `src/agent/http/authz.rs`), was left as it was until that file's split (row P5) and
row E, which touch the file; row E deprecated it with the same note (§38).

**Will the compiler tell me?** Yes — every use site of a deprecated item warns, and a crate built with
`-D warnings` fails on it; that is the whole mechanism, and it is why the items are deprecated rather than removed.

**Migration.** None is needed for an item you do not call. For one you do: the three `kv_ns` constants are the
namespaces' *vocabulary*, not the namespaces — `lock/`, `clog/` and `mandate/` are live and owned, their rows in
`src/lib.rs` § KV namespace ownership unchanged, and the owners write the literals (a `grep -rn '"lock/'` finds
them); write the literal, as they do. For a builder knob (`with_replica_sync`, `with_counts`, `with_semantic_lint`,
`with_max_tokens`, `with_credential_lifetime`) or an accessor (`cached_len`, `decision_trace`, `is_client`,
`issuers_about`), keep calling it — the warning is the request to say so on an issue, after which
the attribute comes off in the next MINOR. `verify_descriptor_rotating` / `verify_policy` have `verify_descriptor`
and `TrustBundle::key_for` beside them; `set_task_id` has the `"current"` default it documents; `path_for` is
`root.join(name)`; `disable_resource_policy` is `Provisioner::with_resource_policy` with a permissive policy, or
the default.

**Not built:** an automated sweep in CI. The grep above is a one-off (`scripts/` holds no copy); rustc's `dead_code`
cannot see an exported item, so the next sweep is a session's work, not a gate.

## 38. The gateway remainder: timer periods bounded, a dropped stream loses less, prompt names, a fresh envelope (2.33.0)

**What changes** (post-360 plan row E). Six things a gateway client or a provider can see:

- **`interval_secs` and `lease_secs` are bounded** on `POST /gateway/capability/advertise` and
  `POST /gateway/units/declare`: absent means the default (30 s; no lease), present must be a whole number of
  seconds in `1..=3600` (`MAX_TIMER_PERIOD_SECS`), and anything else answers **400 `timer_out_of_range`** naming
  the field. Before, any `u64` was a period, `0` was silently `1`, and a value that was not a whole number (`0.5`,
  `"30"`) was silently 30 s. A unit file's `[[capability]] ttl_secs` is held to the same range by
  `NodeCapabilityConfig::validate()`, so a stem or `units/declare` refuses `ttl_secs = 0` (a 1 ms re-assert loop)
  or `> 3600` by name.
- **A gateway advert says how often it is refreshed.** `capability/advertise` now gossips a `CapEntry` carrying
  `refresh_interval_ms`, as an in-process advert always has, instead of a bare `Capability` every reader timed with
  the legacy 60 s default. An advert refreshed every 600 s no longer reads as stale between beats; one refreshed
  every second evaporates 3 s after its refresher stops, not 3 minutes. Every reader already decodes both forms.
- **The mailbox stream deletes an event when it hands it on.** `GET /gateway/mailbox/{kind}` tombstoned each event
  as it entered its 256-slot channel; it now does so as the stream hands the event to the HTTP connection. A dropped
  stream loses only what the connection (and the kernel's socket buffers) had already accepted — not received: that
  is all HTTP lets the gateway see — and the next stream delivers the rest. Two streams of one kind on one node share
  one in-flight set, so neither hands out an event the other holds; what a dropped stream held un-acknowledged goes
  to the other. The in-process `ServiceHandle::open_mailbox` is unchanged (it hands a plain receiver, and still
  deletes on entering its channel).
- **The log-group subscribe orders by `(hlc, key)` and records its position after the send.** Of two entries with
  one HLC, `GET /gateway/overlay/log/group/subscribe` and `KvHandle::subscribe_log_group` delivered one and skipped
  the other for ever; both now deliver both, in the core's order. The gateway records the group's position as the
  stream hands an entry on, not before queueing it — an entry queued (up to 64) or in flight at a drop is the next
  holder's to send. The position is kept at a new key, `clog/{stream}/{group}/cursor` (`{hlc:016x}/{node}`), beside
  the old `clog/{stream}/{group}/offset`, which is still written in its old format but **one below** the entry's HLC:
  the two writes may reach a peer in either order, and a node that has only the offset — an older node, or one whose
  cursor write has not arrived — then re-delivers that entry and its same-HLC siblings rather than skipping one. `GET /gateway/overlay/log/scan` and `…/log/subscribe` order same-HLC entries by key too.
- **A prompt name holds no `/` and is not empty.** `prompts/{ns}/{name}` made `(a/b, c)` and `(a, b/c)` one key. The
  three `/gateway/prompts/{ns}/{name}` routes and `POST /gateway/llm/call` answer **400 `invalid_prompt_name`**
  (a `%2F` in a path segment arrives decoded, so it is refused too), `/gateway/llm/stream` sends an
  `invalid_prompt_name` error event, and in process `register_prompt_skill`, `update_prompt` and
  `call_prompt_skill` return `PromptSkillError::InvalidName`, `get_prompt` returns `None`, `delete_prompt` deletes
  nothing, and `list_prompts` skips a key no valid pair builds.
- **A caller envelope older than 300 s plus the drift bound is refused.** `gateway_caller::verify` — every provider's
  receive path — reads the envelope's signed issue time: older than `CALLER_CONTEXT_MAX_AGE_MS` (300 s, the longest
  any gateway door waits) plus `max_clock_drift_ms`, or further ahead than `max_clock_drift_ms`, is
  **`CallerError::Stale`** (code `stale`). With `max_clock_drift_ms = 0` — *no drift bound*, as everywhere else —
  the age bound is the 300 s alone, and an envelope may be at most 300 s ahead. Before, the time was signed and never read.
- **A `[[serve]]` whose `ns` or `name` is empty or holds a `/` is refused at load** by `validate()` (a served skill is a
  prompt skill; it loaded, then failed `InvalidName` on every reconcile tick).
- `GatewayPreflight::is_inert` is `#[deprecated(since = "2.33.0")]` (§37's note; nothing in the repository or the
  private companion calls it).

**Will the compiler tell me?** Partly. `PromptSkillError` gained `InvalidName` and is not `#[non_exhaustive]`, so an
exhaustive `match` on it needs the arm; `CallerError` gained `Stale` (it is `#[non_exhaustive]`; your `_` arm already
denies). A call to `is_inert` warns. The rest is refusals by name.

**Migration.** A client sending `interval_secs` or `lease_secs` as a fraction, `0` or past an hour: send whole
seconds in range (`mycelium-py` and `mycelium-ts` now round `interval_secs` up, as they did leases, and refuse a
period of 0 or past 3600 s locally). The bound is these two routes' and a unit file's: `overlay/lock/acquire` and
`overlay/elect`'s `ttl_secs` and `rpc/call`'s `timeout_secs` still clamp. A prompt skill
whose `ns` or `name` holds a `/` never resolved (a `cap/` key with a `/` in its name was already refused as
malformed); rename it. The 300 s window is the gateway's: no gateway door waits longer. An **in-process** caller
(`rpc_call`, `rpc_call_with_mandate`) names its own timeout, and the check runs when the provider reads the request
from `rpc_rx`, not at send — so a node-own request (a secure-profile gateway wraps its own RPCs in a self envelope)
that waits behind a provider backlog longer than 300 s plus the drift bound is refused `stale` though its caller
still waits. Keep such a provider's queue shorter than that, or time the caller out first.
Nothing to do for the log group in a mixed fleet: an older node writes only the offset, and an upgraded reader takes
the offset whenever it is ahead of the cursor. **What a drop still loses**, stated: a mailbox event or log-group
entry the connection had accepted when it dropped — the gateway has no resume point (guide 10).

## 39. Revocation reaches every verifier, and only a newer certificate of a node can revoke its keys (2.33.0)

**What changes** (post-360 plan row Q; decision record `docs/design/revocation-authority.md` rev 3):

- **Every verifier of a node's key honours revocation**: KV `SignedData` (refused, `kv_revoked_key_refused`), identity
  records and the unsigned identity exemption, consensus, role claims and the audit chain, caller envelopes, knowledge
  records and `mycelium-agentfacts`. Consensus no longer falls back to the raw `sys/identity/{signer}` value: a signer
  with no trusted key is refused.
- **Certificates now name their node and their issuance.** `generate_node_cert` (start in the development posture,
  `rotate_identity`, `mycelium tls issue`) adds a URI SAN `mycelium://<node>` and writes the issuance time (ms) as the
  serial; `notBefore`/`notAfter` are unchanged. Each node publishes its certificate at
  `sys/identity-cert/{node}/{key-hex}`.
- **A node with a certificate record trusts exactly its anchored keys it has not revoked.** No other key verifies as
  it — not a key from a bare or poisoned `sys/identity/`, a first-sighted record, a legacy handshake anchor, or a
  retired key that never had a URI-SAN certificate. **What still reads as unverified** once the node is re-anchored:
  anything *live* signed by such a key — a KV write, a role claim (`roles_of`), a caller envelope, a consensus
  message, and a knowledge record's present standing (it stays attributable). **History still verifies**: the audit
  chain is recovered and verified under every key the node held minus the keys it revoked, so a chain sealed under a
  pre-upgrade key keeps verifying and its genesis is never re-sealed. Anything signed by a **revoked** key reads as
  unverified everywhere, history included.
- **Who may revoke:** a revocation of key P counts only when signed by an anchored key of the node issued after P's
  certificate (or P has no standing). A thief holding an old key cannot revoke a newer one; a CA re-issue outranks
  every older key.
- **Revocations are written at `sys/revocation/{node}/{P-hex}/{S-hex}`** as the v1 bytes followed by a trailer (the
  revoker, the certificates, a second signature). A 2.32 node reads the v1 prefix and applies its old rule. Records at
  the old path are still read, under the new rule.
- **Only `{seq:016x}` keys whose record names that seq are read as audit records** (anything else under
  `sys/audit/{node}/` is counted, `audit_malformed_keys`, and ignored); **a seal skips a slot an unverified record
  occupies** and never wraps (an exhausted sequence refuses the seal); a peer's write into `sys/audit/{node}/` or
  `sys/audit-checkpoint/{node}/` trips the `sys/` tripwire; **`audit_segments`** (and `segments` on
  `GET /gateway/audit`) reads a stream segment by segment; `audit_unverified_records` counts records;
  `audit_prune_to_checkpoint` prunes only records that verify. **Seqs may now jump** over a skipped slot: the public
  contiguous verifiers (`verify_chain`, `verify_chain_keys`, `verify_stream_from_genesis`) report that as
  `SequenceGap` — they are unchanged, nothing is removed on 2.x — and an external verifier of an `AuditSink` export
  should use the new `verify_linked`, which follows the hash links. A planted run of any length no longer stops sealing: the seal finds the first free slot outside the audit lock and reports the run. Kept, unverified records stay until an operator removes them (`docs/operations/audit.md`). A
  pruned stream whose boundary record was removed anchors at the newest checkpoint below its first record.
- **An audit stream is never sealed over.** A node whose own persisted audit records do not verify at start (a planted
  record, or — after upgrading a node that rotated on a version before row Q, whose rotation record is signed by the
  prior key — its pre-upgrade records) keeps them untouched, resumes numbering after the last of them, and reports
  them: an error log naming the seq range, `GET /stats` `audit_unverified_records` / `audit_unverified_from_seq`, the
  guarantee report's `audit_unverified`. `audit_verify` keeps saying the stream holds records that do not verify.
  **Nothing is destroyed;** the pre-upgrade prefix reads as unverified until the node's history is re-anchored.
  (Before, the next seal overwrote the first record that did not verify.)
- **A node refuses to start with a key its own records show revoked** — a key file restored from a backup, or
  `key_pem` naming a key a rotation retired: `start()` returns `GossipError::InvalidField { field: "tls", .. }` and
  logs it by name. Start it with its current key, or have the operator issue a new one.
- **A node cannot revoke the key it signs with**, nor a key that is not its own: `revoke_identity_key` returns
  `GossipError::InvalidField { field: "revoked_key", .. }`, and `POST /gateway/identity/revoke` answers **422**.
- **New on `GET /stats`:** `identity_cert_future`, `identity_records_over_cap`, `revocation_journal_refused`. **New
  guarantee:** `id.revocation_authority`. **New file:** `{persistence}/identity/revocations.journal`.

**Will the compiler tell me?** Only for an exhaustive struct literal of `CoreCtx` (it gained `key_standing`) or of
`RotationMaterial` (it gained `node_cert_der`). The rest is behaviour.

**Migration — required.** **Re-issue every node's certificate** so it carries the URI SAN: a development-posture
node (`auto_cert_dir` with the CA key) does it itself at its next start; a node on a pre-issued certificate needs
`mycelium tls issue` and a restart with the new certificate. **The window, until a node is re-anchored:** no revocation
of its keys counts at upgraded nodes, so keys it revoked before the upgrade **verify again there**, and its keys are
judged as before row Q (TOFU, proofs-off poisoning). At start a re-anchored node re-issues each of its own v1
revocations under its current key, so they count again. A script calling `POST /gateway/identity/revoke` with the
current key gets 422: rotate first. **What is not covered:** a holder of the fleet CA key (every node in the
development posture) can issue a certificate that outranks any node's key; the secure posture cannot rotate and
recovers by re-issue only; a retired key verifies until revoked; unsigned `Data` and anti-entropy; the mTLS handshake
did not refuse a revoked key (it does since §44); a node without persistence forgets, across a restart, a revocation hidden fleet-wide
while it was down, until the owner republishes it; a holder of the CA key can make a node refuse to start (loud,
recovered by a re-issue); junk certificates for many nodes can churn the bounded certificate cache (a fold then costs
on the order of a second).

## 40. The refusal is unconditional: a TLS node refuses unsigned KV frames and bare KV signatures, and `kv_require_signed_frames` is retired (2.34.0) — §35's window closes

Post-360 plan row F2, the MINOR after row F. Wire **v12** unchanged — no frame gains or loses a byte; what changes is
that §35's one-release allowances end.

**What changes.**
- **A TLS node refuses an unsigned KV `Data` frame, whatever `kv_require_signed_frames` says.** Dropped, not
  forwarded, counted (`GET /stats` `kv_unsigned_frames_refused`, `mycelium_kv_unsigned_frames_total{outcome="refused"}`).
  The two records that authenticate themselves are still taken, as in 2.33.0: a sealed identity record
  (`sys/identity-signed/{n}`) whose proof verifies and chains to what the receiver holds, and a CA-verified
  certificate record (`sys/identity-cert/{n}/{key}`, row Q) — both `connection::self_authenticating_identity`, counted
  (`kv_identity_exempt_frames`). A stale or revoked sealed record is refused as before.
- **A bare (pre-2.33) KV `SignedData` signature is refused.** A receiver verifies the `mycelium.kv/update/1`-tagged
  form only. A signature that would have verified in the bare form is told apart on the failure path and counted
  (`GET /stats` `kv_untagged_signatures_refused`, `mycelium_kv_untagged_refused_total`), and named at most once a
  minute per connection in a warning that says the peer is on 2.32 — so an operator can find it. That warning has its
  own per-connection gate, so a 2.32 peer's stream of bare signatures does not use up the minute's warning for a
  signer mismatch or a revoked key on the same connection. **An unsigned refusal is logged at `debug` only**, and
  counted: every write a 2.32 peer's agent originates is an unsigned `Data` frame, so a warning per refusal (or even
  per connection-minute, for every such connection) would flood the log for the whole upgrade; the counter is the
  signal, and a bare signature's warning already names the 2.32 peer.
- **A node's locality advertisement is signed.** `start()` wrote `cap/{self}/locality/self` before the TLS identity
  was installed, so the frame left unsigned and every TLS peer would refuse it; it now follows the install, and the
  only writes before it are the two self-authenticating records (#624's review). In a two-node run the start-time
  frame reached the peer by gossip neither before nor after the move — it is dispatched before any connection exists
  — so the entry arrives by anti-entropy either way; no end-to-end test pins the order.
- **`kv_require_signed_frames` is a no-op** (`GOSSIP_KV_REQUIRE_SIGNED_FRAMES` too). It is still accepted, so a 2.33
  configuration that set it loads and starts; `start()` warns once when it is `true`. An explicit `false` cannot be
  told from the default and is **not** an opt-out — nothing restores the window. The field is
  `#[deprecated(since = "2.34.0")]`; removal is on the 3.0.0 ledger, like everything on this page.
- **Row F's window counters stop rising.** `GET /stats` `kv_unsigned_frames_accepted` and `kv_untagged_signatures`
  are kept, at zero, so a 2.x dashboard does not break on a missing key; nothing raises them.
  `mycelium_kv_unsigned_frames_total{outcome="accepted"}` and `mycelium_kv_untagged_signatures_total` are no longer
  emitted. Read the refusals instead: `kv_unsigned_frames_refused` and the new `kv_untagged_signatures_refused`.
- **`mesh.signed_writes` is rev 2** and resolves `enforced` on `[tls]` alone (rev 1 resolved on the setting), and it
  now names the bare signature too. **`secure-single-domain` is rev 5** and requires it. It resolves on exactly what
  `mesh.tls` does, so rev 5 admits every node rev 4 admitted; it is required by name so the profile says the refusal is
  part of it.
- A node without `[tls]` signs nothing and refuses nothing — the plaintext posture is unchanged.

**Mixed fleet, direction by direction** (the 2.30.0 shape, §21):
- **2.33.x ↔ 2.34: works.** A 2.33 node signs every write it originates in the tagged form (row F), so nothing it
  sends is refused here; a 2.34 node sends nothing a 2.33 node would refuse.
- **A 2.32 node's KV writes at a 2.34 node: refused at gossip.** Its agent's unsigned `Data` frames and its bare
  `SignedData` frames are both dropped, counted (`kv_unsigned_frames_refused`, `kv_untagged_signatures_refused`) and
  not forwarded. They still arrive **by anti-entropy** — a `StateResponse` entry is not refused (below) — so the
  effect is latency, not loss, as §35 described for the opposite direction; but a 2.32 node's legacy identity record
  is among them, so a 2.34 node that has not dialled it learns its key only by anti-entropy or from its sealed record.
- **A 2.34 node's KV writes at a 2.32 node: as §35 says for 2.33** — dropped as a bad signature, by anti-entropy only.
- **So a fleet that mixes 2.32 and 2.34 replicates KV state by anti-entropy alone, in both directions.** That is the
  flip §35 announced. **Upgrade from 2.33.x, not from 2.32**: take every node to 2.33 first, check that
  `kv_untagged_signatures` and `kv_unsigned_frames_accepted` have stopped rising on every node, then upgrade.

**Will the compiler tell me?** For code that names `kv_require_signed_frames` — a struct literal or an assignment —
**yes**: a deprecation warning, an error under `-D warnings`. `TransportBounds` gained a field
(`kv_untagged_refused`); it derives `Default`, so only an exhaustive literal breaks. The rest is wire behaviour.

**Migration.** Upgrade from 2.33.x. Remove `kv_require_signed_frames` from configuration files and
`GOSSIP_KV_REQUIRE_SIGNED_FRAMES` from environments (it does nothing, and the start-up warning says so). Move alerts
from `kv_unsigned_frames_accepted` / `kv_untagged_signatures` (and their metrics) to `kv_unsigned_frames_refused` /
`kv_untagged_signatures_refused`: after the upgrade a rising refusal count means a peer still on 2.32, or a member
forging. A deployment under `profile = "secure-single-domain"` needs nothing new — rev 5's addition is met wherever rev
4's `mesh.tls` was.

**Not covered.** **Anti-entropy, restated rather than closed:** a `StateResponse` entry carries no author and no
signature and is applied by LWW, so a member can still introduce a value for any key — another member's included —
through a state reply, and the `sys/` tripwire does not count an entry for a key the victim holds nothing under
(`docs/threat-model.md` Boundary A). Closing it needs entries that carry their originator's signature, verified on
receipt as the `SignedData` arm verifies — a wire change with its own window, not built. **With
`require_identity_proofs` off** (an explicit opt-out since row S, §41), another member's legacy identity is still writable under the writer's own signature
(detected by the anchor tripwire, not prevented). **First sighting of a sealed record stays trust on first use.** **A refused frame still consumes its nonce**
(pre-existing, unchanged): a receiver records a `Data` frame's nonce in the early-dedup path and a `SignedData` frame's
before it checks the signature, so a member relaying an unsigned or badly signed copy of another's frame ahead of the
genuine one makes that receiver drop the genuine frame as a duplicate — one hop suppressed until the next anti-entropy
exchange, not a forged write.
Role claims, audit records and revocation events are still signed over untagged canonical bytes
(`what-is-proven.md`).

## 41. Identity proofs are required by default (2.34.0, post-360 plan row S)

**What changes.** `require_identity_proofs` defaults to **`true`**. A TLS node now accepts a peer's identity only
from its **sealed** record (`sys/identity-signed/{node}`, the history and its proof in one entry), whose proof
verifies and chains to the keys already held for that node (first sighting stays trust on first use). A bare
`sys/identity/{node}` key list, or the legacy `sys/identity/` + `sys/identity-proof/` pair without a sealed record,
is refused and counted (`identity_anchor_conflicts`) rather than merged. A configuration file that does not name
the field gets `true` (the field now carries its own serde default; it used to resolve to `bool`'s `false`), and
`GOSSIP_REQUIRE_IDENTITY_PROOFS` is a strict boolean — `true`/`false`/`1`/`0`/`yes`/`no`; anything else refuses
the configuration by name (`InvalidField { field: "require_identity_proofs" }`), because a typo used to read as
the opt-out. The guarantee `id.proofs_required` resolves `enforced` on a TLS node that says nothing.

**Why.** It closes the identity-poisoning residual rows F and Q stated: with proofs off, a member could garble
another node's sealed record and proof and write a bare key list naming its own key — a valid frame under its own
signature — and every receiver merged that key into the victim's set. The key then reached the verify-only history
set (forged audit history, a steered checkpoint anchor) and, for a node on a legacy certificate (one with no URI SAN,
so no standing), verified live writes as that node. The 2.14.0 attempt to make this the default was reverted after a
Docker leader-election failure that was wrongly blamed on it (the flag is inert without TLS, and that suite runs
none); the ordering window the revert named is closed by the sealed record (one entry, written since 2.14.0).

**A mixed fleet — row S cuts off nobody 2.33.0 did not already cut off, except a node from before 2.3.0.**
Since 2.33.0 (§35, row F) a proof is accepted only in its tagged form, in either posture
(`helpers::identity_proof_message`; 2.32.0 is the first release that writes it):

- a **2.32.0 or later** peer writes a tagged proof in its sealed record and is learned exactly as before;
- a **2.3.0–2.31.x** peer writes an untagged proof, and has not been learned from gossip since 2.33.0 **with or without
  this flag** — only the certificate key a *direct* connection anchors at the handshake; this release changes nothing
  for it, and `false` does not re-admit it;
- a peer from **before 2.3.0** writes no proof at all. 2.33.0's default accepted it on first use; this default refuses
  it, so an upgraded node holds no gossip-learned key for it and drops its relayed writes as from an unknown signer.
  It is the **one** node `require_identity_proofs = false` re-admits;
- a node without `[tls]` publishes and reads no identity: the setting is inert there, nothing warns or refuses, and
  the guarantee report names `[tls]` as what is missing.

An un-upgraded 2.33 peer itself still runs with proofs off unless configured, so the residual stays open *at it*.

**The environment variable is strict.** `GOSSIP_REQUIRE_IDENTITY_PROOFS` accepts exactly `1`, `true`, `TRUE`, `yes`
(on) and `0`, `false`, `FALSE`, `no` (off). Everything else is refused at configuration time by name — including
`True`/`False`, `Yes`/`No`, `on`/`off` and an **empty** value (for example an unset `${VAR}` in a compose file), all
of which the old parse read silently as off. This matches `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED`, which also refuses
an empty value; unset the variable to take the default.

**Will the compiler tell me?** No — it is behaviour. `GossipConfig::default()` changed one field's value.

**Migration.** Nothing, for a fleet upgrading from 2.33.x: every peer it can learn already proves. To keep a node from
before 2.3.0 for a window, set `require_identity_proofs = false` (or `GOSSIP_REQUIRE_IDENTITY_PROOFS=0`) on the
upgraded nodes, knowing it reopens the residual above; remove it once that node is upgraded. A TLS-less development
fleet needs nothing. **Not closed:** first sighting of a node never seen
is trust on first use with or without proofs (anchors close it); anti-entropy entries carry no author.

## 42. Shutdown closes the soft-state gate before it sweeps (2.34.0)

**What changes.** `GossipAgent::shutdown` tombstones the node's own soft state (`cap/`, `req/`, `svc/`, `tools/`,
`gcap/`, `sys/load/{self}/…`) before it flushes and signals its tasks. Those tasks ran until the signal, so a
re-assert tick between the sweep and the signal wrote a swept key live again under a newer HLC, and the flush
delivered that instead: a peer kept routing to the stopped node until the entry's TTL. #627's review measured 20/20
shutdowns at a 5 ms refresh, and 0/10 at 50 ms and above. Shutdown now closes a gate every soft-state re-assert
passes through (`CoreCtx::soft_state_gate`, a `kv_persist::SoftStateGate`). After that no task writes a re-assert,
and one already under way finishes before the sweep.

**Will the compiler tell me?** Only for an exhaustive struct literal of `CoreCtx`, which gained `soft_state_gate`.
`..` or a constructor is unaffected. Code that builds its own `CoreCtx` initialises the field with
`Arc::default()`.

**Migration.** None for a node. A companion or embedder that writes its own soft state in a periodic loop, re-asserting a key it
expects shutdown to retract, should put that write through `ctx.soft_state_gate.write(|| …)`, as
`run_kv_persist_task` does. Build the payload first and put only the apply and the send inside: `shutdown` waits
for whatever is inside, so it must not block or await. A panic inside is safe, because the in-flight count is
restored on unwind.

## 43. A capability name is one key segment, and `locality`/`self` is reserved (2.34.0)

**What changes** (#613's review, finding 6). A capability's namespace and name are two segments of
`cap/{node}/{ns}/{name}`, and of `req/{node}/{ns}/{name}` and `gcap/{group}/{ns}/{name}/{node}`. Three kinds of name
are now refused, where before they were accepted:
- **An empty `ns` or `name`, or one holding a `/`.** It built a key no reader parses: `parse_cap_key` refuses it, so
  the advert was invisible to every resolver and logged as malformed on every scan.
- **`ns = "locality", name = "self"`.** That key is the node's own locality entry, `cap/{node}/locality/self`. An
  advert overwrote it with a `Capability`.
- **A group name holding a `/`.** It is one segment of `cap-group/{group}` and of `gcap/…`.

Where each is refused:
- `POST /gateway/capability/advertise` answers **400 `invalid_capability_name`**.
- The unit-file loader (`NodeCapabilityConfig::validate`) refuses the file. So `POST /gateway/units/declare` answers
  400, and a node configuration fails to load. This covers `[[capability]]`, `[[requirement]]`, a group's
  `[[group.provides]]` and the group's name.
- In process, `advertise_capability`, `declare_requirement` and `define_capability_group` log a warning and return a
  handle that writes nothing. Their signatures are unchanged.
- A `[[serve]]` named `locality`/`self` fails to load. `register_prompt_skill` returns `PromptSkillError::InvalidName`
  for that pair, as it already did for a `/`.
- The emergent-group projector skips, with a warning, any `cap-group/` definition whose group name or `provides`
  name fails the check. Such a definition can still come from a 2.33 peer, or from state persisted before the
  upgrade, until the fleet is upgraded.

**Not checked at load:** a catalogue manifest's `provides`. One holding a `/` still installs, and its advert is
refused in process with a warning.

The check is `mycelium::capability_name_problem` (and `capability_group_name_problem`), which is public, so a
caller can ask before it advertises.

**Will the compiler tell me?** No. It is a change in behaviour.

**Migration.** A name holding a `/` never reached a reader, so nothing that worked stops working. Rename it to one
segment: for a model id such as `org/model`, use a separator other than `/`. Pick another name than
`locality`/`self` for the capability.

## 44. A revoked key's certificate is refused at the handshake, and the mesh does not resume TLS sessions (2.35.0, post-360 plan row Q's follow-up)

**What changes.** Both sides of a mesh TLS handshake now refuse a certificate whose Ed25519 key its owner revoked by a
revocation this node counted — judged while the key was anchored for the owner (a certificate record naming the node)
and kept for good after (across a restart, through the journal under `[persistence]`, 64 per node) (`NodeStanding::counted`, in `CoreCtx::key_standing`). The owner is the node the certificate's
`mycelium://{node}` URI names, or, for a certificate issued before row Q with no URI, the node that counted a
revocation of its key. Before,
the handshake judged the fleet CA chain and the removal ledger only, so the holder of a revoked key and its
certificate stayed a connected peer. And the mesh's rustls configs no longer resume sessions: a resumed TLS 1.3
session re-runs no certificate verifier, so a removed member (closure plan C5) or a revoked key could reconnect on a
session cached before the change.

**Will the compiler tell me?** Only if you call `mycelium_core::tls::load_or_generate`, `generate_rotation` or
`generate_rotation_after` directly: each takes `standing: Arc<KeyStanding>` after `removed`. A `GossipAgent` passes
its own. `NodeStanding` gained a field, `counted`, so an exhaustive struct literal of it breaks; nothing else changes
shape.

**Migration.** A direct caller passes the agent's `key_standing` (or `Default::default()` where no fold runs, which
judges no revocation). Every reconnect between mesh nodes is now a full handshake: one more Ed25519 signature and
verification each way, per connection, not per frame.

**Not changed:** a connection already open when a revocation is counted stays open, and its signed frames are refused
as before; a key that never had a certificate record naming its node is not refused at the handshake (its signatures
are); a provisional revocation (of a key whose certificate record has not reached this node) refuses no handshake.

## 45. A caller envelope is served once, at the provider it was signed for (2.35.0, post-360 plan row E)

**What changes.** A gateway's caller envelope gains three fields: `n`, an id unique per gateway (its HLC at framing);
`o`, the node it is addressed to; and `sn`, an Ed25519 signature over the v1 fields, `n` and `o` under
`mycelium:gateway-caller:v2`. The v1 signature `sig` is still produced, so a provider on 2.34 or earlier verifies a new
gateway's envelope as before. A provider on this release:
- refuses an envelope addressed to another node (`misaddressed`);
- admits each `(gateway, issue time, id)` once inside the freshness window (300 s plus `max_clock_drift_ms`), refusing a
  second receipt (`replayed`);
- refuses an id-less signed envelope from a gateway whose `sys/caller-context-id/` marker it holds — signed by a key it
  trusts for that gateway and issued within the freshness window plus two refresh periods (12 minutes at the default
  drift bound); every `tls` node on this release re-asserts its own every minute — as a replay with the id stripped
  (`id_stripped`);
- refuses an `n` without its `o` or `sn` as `malformed`, and a changed `n` or `o` fails the signature.

The three replay refusals are **dropped without an answer** and counted (`GET /stats` `caller_envelopes_replayed`). The
MCP bridge now verifies the caller context at its receive boundary and refuses a failed one with `-32022`, as the native
tool loop does; before, it verified only under provider enforcement.

**The window.** An id-less envelope from a gateway without a fresh marker — 2.34 or earlier — verifies in the v1 form,
is served and, if signed, is counted (`caller_envelopes_without_id`; an unsigned mesh counts nothing). Once every gateway node is upgraded and its marker has
gossiped, stripping is refused fleet-wide; the next release refuses every envelope without an id.

**Rolling a gateway back to 2.34** stops its marker being re-asserted; until the last one lapses (up to 12 minutes at
the default drift bound) upgraded providers drop its id-less envelopes unanswered, so its callers time out for that
long. Nothing needs deleting: the marker is never tombstoned, it lapses.

**Will the compiler tell me?** No. `GatewayCaller` gained `envelope_id` and `CallerError` gained `Replayed`,
`Misaddressed` and `IdStripped` (with `CallerError::unanswered`); both are `#[non_exhaustive]`, so nothing outside the
crate breaks. New: `GossipAgent::receive_gateway_caller`.

**Migration.**
- Upgrade gateway nodes, then confirm `caller_envelopes_without_id` stops rising on every provider.
- A loop that reads raw signals itself (`mesh().signal_rx(kind)` + `RpcRequest::from`) and called `gateway_caller`
  should call `receive_gateway_caller` **once per signal** instead, and drop the request unanswered when the error's
  `unanswered()` is true. `gateway_caller` stays stateless and checks no window.
- **Two subscribers verifying one kind on one node** — two `rpc_rx(kind)`, two serve streams, two MCP tools of one name —
  each receive every signal; now the first to read a request admits it and the others drop it as a replay. Before, all
  of them served it. Give each its own kind.
- A caller that sends one framed envelope twice on purpose — none in this repository does — must frame each call afresh.
- An envelope is about 150 bytes larger, so a mandate within that distance of the 8 KiB bound now answers
  `caller_context_too_large`.

**Not changed or not covered:** an unsigned mesh keeps no window (its envelopes can be forged outright); a provider forgets
its window on restart; a member that tombstones a gateway's id marker at a provider reopens the id-less path there until
the gateway's next re-assertion, at most a minute (the `sys/` tripwire counts it); after an eviction floor (past about 109 calls a second, sustained, from one gateway to one
provider), a gateway whose clock moves back across a restart has its calls dropped until its clock passes the floor; a
provider whose own clock steps back may serve an envelope it had already pruned, once; with `max_clock_drift_ms = 0`, a
gateway 60–300 s ahead of a provider has its marker ignored there, so a stripped envelope is served (fail-open) where
`verify` still accepts its envelopes.

## 46. A current A2A client reaches `/a2a`: the card at `agent-card.json`, the 1.0 and 0.3 methods, a skill in `metadata.skillId` (2.35.0, post-360 plan row N)

**What changes.** The agent card is served at `/.well-known/agent-card.json`, where A2A 0.3 and 1.0 clients read it, and
lists `/a2a` once per protocol version (`supportedInterfaces`: JSON-RPC `1.0`, then `0.3`). `/a2a` answers A2A 1.0's
`SendMessage`, `SendStreamingMessage`, `GetTask` and `CancelTask` and 0.3's `message/send` and `message/stream` in each
generation's shapes. A 0.3 / 1.0 send names its skill in `metadata.skillId` (the message's or the request's; the two
must agree), or reaches the skill the embedder declared with `GossipAgent::with_a2a_default_skill`, or is refused
`-32602`; its first part is read as text, or its `data` re-serialised as compact JSON — keys sorted, an integer beyond 64
bits or a decimal passed through an `f64`, and a mandate's possession proof digests that form (anything else is `-32005`); a mandate and an operation
id go in the request's `metadata._meta`, where `tasks/send` takes them in `params._meta`. The task id is minted by the
node, and a message naming a `taskId` is refused `-32004`: a task here is complete when its send returns. An unknown
skill is `-32602` on the new methods (0.3 and 1.0 give `-32001` to *task* not found) and stays `-32001` on `tasks/send`.

**The window.** `/.well-known/agent.json`, `tasks/send`, `tasks/sendSubscribe` and the `skillId` parameter answer as
before for this release. `tasks/get` and `tasks/cancel` are also 0.3's names and stay; a task they read answers in the
shapes of the method that created it, so a pre-0.2 client sees pre-0.2 shapes for its own tasks. A `tasks/send` naming the id of a task a 0.3 or 1.0 method created is refused `-32004`
rather than re-sent over it.

**Will the compiler tell me?** No. New: `GossipAgent::with_a2a_default_skill`. The `-32004` message for another
identity's task now names `GetTask` and `CancelTask` as well — a client matching that text, rather than the code,
needs the new wording.

**Migration.**
- An A2A client: read the card at `agent-card.json` and use `SendMessage` (or the SDK's client built from the card);
  put the skill in `metadata.skillId` unless the node declares a default, and a mandate in `metadata._meta`.
- An embedder whose callers are standard A2A clients (Strands Agents, `a2a-sdk`): declare the default skill, since they
  send no skill.
- `mycelium-py`'s and `mycelium-ts`' `A2aClient` still use the old path and methods; they move before those are
  removed.

**Not changed or not covered:** push notifications, `ListTasks`, `SubscribeToTask`, the extended card, and the HTTP+JSON
and gRPC bindings are not served; a task's `history` is not kept; `A2A-Version` is not checked (the card says which
versions `/a2a` speaks).

## 47. An evaluator can decide on what an actor has already done (2.35.0, post-360 plan row K)

**What changes.** `ActionEvaluator` gains two methods with defaults: `history_request` (the window of the actor's history
the evaluator needs; `None` by default) and `evaluate_with_history` (what the seam now calls; by default it calls
`evaluate`), so an evaluator that decides on the request alone is unchanged. A gateway with an evidence journal keeps
each actor's recent decisions from it — its own, node-local (`HistoryScope::EnforcementPoint`) — and gives them to an
evaluator that asks; a decision on them carries the history it read on its evidence record (`history`). The reference
evaluator's `Rule::at_most(count, window_ms)` expresses *at most three posts in ten minutes*; the fourth is a `Deny`. A
history that cannot be read — no journal, an unreadable one — is `History::Unavailable`, and a limited rule decides
`Indeterminate` on it, never as though the actor had done nothing. `preflight` is unchanged; `preflight_with_history`
is new.

**Whose history.** This enforcement point's, by decision (plan §5): an actor that spreads its calls over N gateways can
be admitted up to N times a per-gateway limit. The scope is named on every history decision and evidence record.

**Will the compiler tell me?** For two struct literals: `Rule` and `ContractCase` each gained a field (`limit`,
`history`) — build a `Rule` with `Rule::new` and its builders, and give a `ContractCase` `history: None`.
`AeEvidence` is `#[non_exhaustive]` and gained `history`, absent when no history was read, so a record without one
serialises exactly as before. **Not for a wrapper**: an evaluator that wraps another and forwards only `evaluate`
compiles, and hides the inner evaluator's history request, so every limited rule behind it decides `Indeterminate` —
closed, but not what was meant. Forward `history_request` and `evaluate_with_history`.

**Migration.** None for an evaluator without history rules. To limit by history: an evaluator implements both methods
(see `ReferenceEvaluator` and the contract suite's `TableEvaluator`), and the gateway needs an evidence journal
(`with_evidence_journal`) — without one, every history it is asked for is unavailable.

**An adapter held to the contract suite** (`ae_contract::run`) meets five new cases (`history_*`). One that cannot
express `PolicyClause::AllowAtMost` must decline them and list them in `declared_limits`, or `Report::conformant` fails.
The private companion's Cedar adapter passes all sixteen cases on its v2.35.0 re-pin (private #32, `5e807a2`), none
declined. `AeEvidence`'s schema stays `mycelium.ae/evidence/1`: the
new `history` field is additive and absent when no history was read.

## 48. Credentials attached at egress: three structs gained fields and `CredentialBinding` is new, a `ServeDecl`'s `Debug` hides its key, Z2's refusal names the section (2.35.0, post-360 plan row L)

**What changes.** Row L adds credential bindings (`docs/operations/crown-jewel.md` § Credentials attached at egress).
Additive for a running node — no binding configured, nothing changes — but three public structs gained fields:
`GossipConfig.egress_credentials`, `OpenAiBackend.credentials` and `ServeDecl.credential`; `CredentialBinding` is new
in this release, so no existing literal of it can break. Two outputs change: `ServeDecl`'s `Debug` (hand-written now)
prints `api_key: Some("<redacted>")` and the new `credential` field, where the derived one printed the literal key; and
the stem's refusal for an unset `api_key_env` variable (zero-gaps Z2) names the `[[serve]]` section and the field, no
longer the variable — a value pasted into `api_key_env` would have been echoed into a start-time log line.

**Will the compiler tell me?** **Yes** for an exhaustive struct literal of any of the three — it will not compile.
No for the two outputs.

**Migration.**
- A struct literal: add `..Default::default()` (`GossipConfig`), or the new field (`credentials: None`,
  `credential: None`); `OpenAiBackend::new` is unaffected.
- A test or a log parser matching a `ServeDecl`'s `Debug` or the `api_key_env` refusal's text: match the section name
  (`[[serve]] llm/<name>`) and `api_key_env`; the variable is whatever the unit file says.
- A binding to `localhost` (any spelling, a trailing dot included) or to any IP literal must set `port` — new, so nothing written before it breaks.

## 49. A unit file with an unknown key is refused, not read without it (2.35.0, post-360 plan row M)

**What changes** (#636's review, finding 3 and its follow-up). The unit-file loader dropped any key it did not know.
A misspelt confinement table — `[activation.confined]` inside an `[[activation]]`, or `[activations.confine]` at the
top level — therefore loaded as **no profile**, and the activation ran unconfined without a word; a misspelt
`[[capabilty]]` declared nothing. `NodeCapabilityConfig` (the top level), `[[activation]]` and `[activation.confine]`
now refuse an unknown key by name. The other sections keep their tolerance.

Where it is refused: `NodeCapabilityConfig::from_toml_str` / `load_from_file`, so `POST /gateway/units/declare`
(400), `mycelium wire-check` and `mycelium-stem --units`.

**Will the compiler tell me?** No. It is a change in behaviour.

**Migration.** Every unit file in this repository loads unchanged. A file of yours that the loader now refuses held a
key that was never read: correct its spelling or remove it.

## 50. `prov.probe` is rule revision 3: a confined re-probe re-resolves, and three new refusal reasons (2.36.0, post-360 plan row M's follow-up, #641)

**What changes.** A confined `[[activation]]`'s re-probe used to fail when a declared path was replaced, so the
install was withdrawn and reinstalled. It now re-resolves the profile, repeating every check, and runs the probe under
the fresh one. The activation's initial probe follows the same rule. `prov.probe` in the rule catalogue goes from
revision 2 to 3 and gains three refusal reasons:
- `confinement_failed`: re-resolution refused, for example because the declared path is now a symlink or is missing;
- `confinement_unavailable`: the platform can no longer apply the profile;
- `confinement_changed`: a declared path changed around each of two probe runs, so the verdict is not trusted.

Before this change, every re-probe refusal was recorded as `probe_failed`.

**Will the compiler tell me?** No. It is a change in recorded reasons and in behaviour.

**Migration.**
- A trace consumer or alert keyed on `prov.probe`'s reasons should add the three new ones.
- `probe_failed` now means the probe itself failed, not its confinement.
- A probe that replaces one of its own declared paths on every run now fails as `confinement_changed`. Move that step
  into the activation `command`, which may replace them.

## 51. An activation egress proxy: `ConfineDecl` gained two fields and `Profile` one, `Refusal` a variant (2.36.0, post-360 plan rows L and M)

**What changes.** An `[activation.confine]` table may name `[activation.confine.egress]` — hosts an activation reaches
by name through an egress proxy its stem runs for it, and the credential bindings that proxy attaches
(`docs/reference/unit-file.md` § `[activation.confine.egress]`). Additive for a unit file: one without the table runs
as before. Three public shapes grew: `mycelium::ConfineDecl` gained `egress: Option<EgressDecl>` and `env: Vec<String>`;
`mycelium_wasm_host::activation_sandbox::Profile` gained `env` (it has a crate-private field, so only this crate
builds one); and `activation_sandbox::Refusal` gained `EgressUnavailable`, recorded as `prov.activation`'s
`egress_proxy_unavailable` (the rule's revision 3). The refusal for a hostname in `connect` now also points at
`egress`.

**Behaviour changes** (#644's review). **Every confined command and probe starts with a cleared environment** —
`PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `TMPDIR`, and the names in the new
`[activation.confine] env` (also a `ConfineDecl` field) — where a 2.35.0 confined command inherited the stem's
whole environment; the guarantee `stem.activation_confined` is revision 2 and says so. A stem refuses to start
when a binding's value could reach a confined command: an `env` entry naming a binding's `value_env`, an `env`
entry whose value is a binding's value, or a binding's `value_file` the command could read. Two `[[activation]]`s
for one `ns/name` are refused at load. `stem.activation_egress` reads `not_configured` for a `localhost:<port>`
`connect` entry.

**Will the compiler tell me?** **Yes** for an exhaustive `ConfineDecl` literal and an exhaustive `match` on
`Refusal`. No for the refusal's text, or for the behaviour changes.

**Migration.**
- A `ConfineDecl` literal: add `..Default::default()` or `egress: None, env: Vec::new()`.
- A `match` on `Refusal`: add an arm for `EgressUnavailable` (its `reason()` is `egress_proxy_unavailable`) or a `_`.
- A test matching `connect`'s hostname refusal: match `hostname`; the message now names `[activation.confine.egress]`
  as the way to name a host.
- A confined command that read a variable from the stem's environment: name it in `[activation.confine] env` (not a
  binding's `value_env`; to use a credential, grant it in `[activation.confine.egress] credentials`).
- A unit with two `[[activation]]`s for one capability: merge them into one.
- A binding's `value_file` refused as readable: move it outside the placement root and every confined `read`/`write`
  path.

## 52. The evaluator sees where a routed call would go and what it carries (2.36.0, post-360 plan row R)

**What changes.** A routing door can tell the gateway's preflight the destination it is deciding on and the request's
data class (`GossipAgent::gateway_preflight_routed`, `RouteFacts`). `ActionEnvelope` gained `destination` and
`data_class` and `AeEvidence` gained `route` — both `#[non_exhaustive]`, both `None` from every existing door, so a
record without a route serialises exactly as before and every existing policy decides as it did. The reference
evaluator's `Rule` gained `data_class` and `locality` (builders `for_class`, `at_locality`). `mycelium-reason` 0.10.0
uses all of it: each candidate's preflight sees its declared locality and the request's class, and **a refused candidate
is passed over for the next** — before, the façade answered `403` at the first refused provider.

**Will the compiler tell me?** **Yes** for an exhaustive `Rule { .. }` literal (two new fields) and, in
`mycelium-reason`, for an exhaustive `match` on `RouteError` (`Unclassifiable`) or a `Routed { .. }` literal (`data_class`,
`refused`). No for the façade's behaviour.

**Migration.**
- `Rule`: build it with `Rule::new` and its builders.
- An evaluator adapter run against `ae_contract::run` meets five new cases (`route_*`) and a new clause,
  `PolicyClause::ForbidClassAt`. One that cannot express it must decline the five and list them in `declared_limits`,
  or `Report::conformant` fails. The private companion's Cedar adapter expresses it and passes the five on its v2.36.0
  re-pin (private #33, `0d654fd`), none declined.
- A client of the façade: a `403` now means every candidate was refused; `data.refused_destinations` names each with
  its locality and reason. A `200` may name providers passed over (`refused`). A request carrying
  `x-mycelium-data-class` to a node whose router classifies nothing is now `400` (it was ignored), with or without an
  evaluator.
- A gateway client writing any `llm-meta` ad (`capability/advertise`, `units/declare`) is refused
  `403 reserved_namespace` — with or without `locality`: a client ad on that key replaced the serving node's own.
  Serve a model with `mycelium_reason::serve_model` on the node.
- `GET /gateway/rpc/serve/{kind}` refuses `llm.invoke`, `mcp.invoke` and `skill.invoke` (and the reply kinds
  `rpc.result`, `bulk.result`) with `403 protected_kind`. Those kinds fan out to every receiver on a node, so a client
  serve stream for one received every such request the node was sent and could answer it first. No SDK or example
  served them this way; an **operator-listed** protected kind (`protected_rpc_kinds`) is still servable, checked by
  provider enforcement.
- `GET /gateway/rpc/serve/{kind}` also refuses any kind this node already serves in process (`403
  served_in_process`, naming it — a hosted component's `cap.invoke` kind, an embedder's `rpc_rx`), and a client stream
  holding a kind is **closed** — a terminal `evicted` event, counted as `signal_client_evictions` — when an in-process
  receiver registers for it; a transient listener (`signal_once`, a request's reply) does neither. Serve a kind either
  in process or over client streams, not both. The SDKs raise `ProtectedKindError` for either refusal and
  `ServeEvictedError` on eviction (`mycelium-py` 0.2.12, `mycelium-ts` 0.2.6). `mycelium-core`'s `SignalHandlers`
  gains `register_client`, `register_transient` and `client_evictions`; `SystemStats` gains `signal_client_evictions`
  (an exhaustive struct literal breaks).
- A classifying router (`reason_router_classified`) refuses every request `403 authority_not_established` while no
  action evaluator is attached: attach it (and the journal) before `start()`. `GatewayPreflight::is_inert` is
  undeprecated — deprecated in 2.33.0 as unreferenced (§38), it now has its caller.
- A catalogue entry whose `provides` is an `llm-meta/…` ad is never installed (`prov.eligible`, reason
  `reserved_namespace`, catalogue revision 2).
- **The default class is a floor.** On a classifying router (`reason_router_classified`), a caller with no floor bound
  is held at the default class: a declaration may raise it, not lower it. A deployment that relied on clients
  declaring `public` binds those principals lower (`floor_for(principal, "public")`) or lowers the default
  (`unclassified_as`).
- A policy written with `for_class` or `at_locality` refuses `llm.invoke` through `/gateway/llm/call` and
  `/gateway/llm/stream` (they establish neither) — by design; route classified calls through the façade.

**Not claimed.** The class is declared, never detected; the locality is the provider's declaration, never observed; a
provider re-checking with its own evaluator sees neither (a class rule there decides not established).

## 53. A history-limited rule may count across the fleet: two new scopes, and five structs gained a field (2.36.0, post-360 plan row K2)

**What changes.** `HistoryScope` gains `FleetConsensus` (exact: a counter of seats agreed by consensus, each permit
claiming one before it is admitted; `Indeterminate` without a quorum) and `FleetTally` (approximate: the sum of every
enforcement point's gossiped tally; available without a quorum, detection not prevention, not established when its
coverage is not). A rule chooses with `Rule::at_most(n, w).scoped(scope, counter_id)` — the counter id is opaque, the
policy's own, and what other members see; without `scoped` it counts at the enforcement point, as before. The
reference evaluator does not establish an exact fleet limit over `*`. `ActionEvaluator` gains `fleet_counters`
(default: none), which names the counter a decision on an envelope would rely on; the enforcement point gives each
counter's state to the evaluator in `HistoryView::fleet` and, on a permit, claims a seat in every consensus counter
before admitting it — after releasing the per-actor history gate. `ae.preflight` is catalogue revision 4.

**Behaviour, for every node built with the `gateway` and `tls` features:** it writes a heartbeat under
`sys/ae-tally/{node}/hb` from `start()` (every third of `control_max_staleness_ms`, at most every ten seconds), whether
or not any policy uses the tally, and at a graceful shutdown leaves a last heartbeat marked departed. It tombstones a
non-peer's tally keys once that node's heartbeat is past the horizon, each at the timestamp of the record it holds, and
before its own connections come up re-asserts its own heartbeat and withdraws its own aged entries locally. Without
`[tls]`, a tally rule decides `Indeterminate` while a non-peer enforcing node is inside the horizon (its membership
cannot be verified); with `require_identity_proofs = false`, a fabricated id's entries can count. Tally entries are not
signed (not built): forgery under a dead member's namespace is not detected. Under provider enforcement, a protected request the evaluator puts under a
fleet-consensus counter is checked beside the serve loop, so `rpc_rx` and the MCP tool loop yield it when its claim
completes rather than strictly in arrival order; every other request is checked inline, as before, and handlers still
run one at a time.

**Will the compiler tell me?** For five struct literals: `Rule` gained `counter`, `HistoryLimit` gained `scope`,
`HistoryView` gained `fleet`, `HistoryInput` gained `fleet` and `seats`, and `mycelium-core`'s `KvStore` gained
`scope_roster` (build a store with `KvState::new` or `KvState::with_scoped_prefixes`, never a literal) — build a rule with `Rule::new` and its
builders, and give a view or an input literal `fleet: Vec::new()` (and `seats: Vec::new()`). `HistoryScope` was
already `#[non_exhaustive]`, so a match outside this crate already has a `_` arm — make it fail closed. `AeEvidence`'s
schema stays `mycelium.ae/evidence/1`: `history.fleet` and `history.seats` are absent when empty, so a record without
a fleet count serialises exactly as before; on a fleet decision `history.scope` names the fleet scope. **Not for a
wrapper**: an evaluator that wraps another and does not forward `fleet_counters` compiles, and hides the inner
evaluator's counters, so every fleet-limited rule behind it decides `Indeterminate`.

**Migration.** None for a policy without fleet-scoped limits. To count across the fleet, both scopes need an evidence
journal (`with_evidence_journal`), as the per-point count does — the fleet count travels in the history view. The exact
scope also needs a consensus listener on the voting nodes and, under `consensus_require_electorate`, a declared
`exclusive_default` electorate. The tally scope needs every member built with `gateway` **and** `tls`, and is not
established on a node that has heard from fewer than `control_min_peers_heard` peers.

**A seat is released a window after its permit is admitted; the lease is the crash fallback.** The holder releases
the seat one window after admission, timed on its monotonic clock, so a saturating actor gets close to `n` per window
at any window length. The lease is the window plus `SEAT_LEASE_MARGIN_MS`, 19 225 ms. That is the longest a claim is
allowed to take: four ballots each waiting out both 2 s phases, the convergence poll, and a 2 s allowance for local
work that is not a timeout. Only when the holder crashes or shuts down first does a used seat stay held for the window
plus that margin. Before this release was cut the margin was 2 s, which refused every claim that needed a second
ballot, and nothing released a seat early. The bound holds as stated: at most `n` per window, never more.

**Head-of-line limit.** A serve loop holds at most 64 checks that are settling a seat claim. With 64 waiting — under a
lost quorum, each for up to 2 s per phase × 4 ballots per seat — the loop stops taking requests, so every request
behind them waits too, uncovered calls included: the channel's own bound then pushes back on senders. A fleet that
puts a high-rate kind under an exact limit should expect that while a quorum is lost.

**Upgrade order.** Tally rules fail closed — `Indeterminate` — until every member runs this release built with both
features: an older member, or one built without them, publishes no heartbeat and is unknown coverage. Deploy the
release fleet-wide before a policy names `HistoryScope::FleetTally`.

**An adapter held to the contract suite** (`ae_contract::run`) meets six new cases (`fleet_*`) and a new clause,
`PolicyClause::AllowAtMostAcross` (with a `counter` id). One that cannot express it must decline the cases and list
them in `declared_limits`, or `Report::conformant` fails. The private companion's Cedar adapter expresses it and passes
the six on its v2.36.0 re-pin (private #33, `0d654fd`), none declined.
The suite binds a fixture's fleet state to whatever counter the evaluator names, so an adapter's own counter keys are
held to the same cases.

## 54. `mycelium-core`'s outbound path is counted: its channel types changed shape (2.36.0, the shutdown-sweep fix)

**What changes.** A graceful shutdown now waits, bounded at 250 ms, until every frame the node handed to the
outbound path is flushed to a socket or dropped. To count those frames, the senders are wrapped:
`CoreCtx::gossip_txs` is a `mycelium_core::outbound::GossipTxs` (it was `Arc<[mpsc::Sender<…>]>`), and
`writer::WriterEntry::tx` is a `WriterTx` (it was `mpsc::Sender<Bytes>`). Neither exposes its raw sender. A send goes
through `try_send_counted` or `send_counted`, so no send can skip the count. `writer::get_or_spawn_writer` and
`writer::request_state` take the node's `&Unsent` as a last argument and return a `WriterTx`. `run_peer_writer`
takes a `CountedRx<Bytes>`. `framing::dispatch_gossip_send`, `framing::dispatch_gossip_try_send` and
`framing::gossip_shard_fill` take `&GossipTxs`.

**Will the compiler tell me?** Yes, for every use: each one is a type error. Code that only uses `GossipAgent` and
its handles is unaffected; this concerns only an embedder building a `CoreCtx` or driving the writers directly.

**Migration.** Build the queues with `GossipTxs::new(senders, Unsent::default())`, and give `get_or_spawn_writer`
and `request_state` that node's `gossip_txs.unsent()`. A consumer of a gossip shard queue wraps its receiver in
`CountedRx::new(rx, unsent)` and keeps the `Held` that `recv` returns until it has handed the frame on. A frame read
from the raw receiver without that wrapper is never released, and every later shutdown waits its whole bound.

## 55. A fleet limit is bounded: at most 1 024 seats, a window of at most 24 hours (2.37.0, post-360 plan row K2's bounds)

**What changes.** A fleet-scoped limit (`HistoryScope::FleetConsensus` or `FleetTally`) whose count exceeds
`MAX_FLEET_SEATS` (1 024), or whose window is zero or exceeds `MAX_FLEET_WINDOW_MS` (24 hours, the history horizon), is
**not established**, wherever it comes from. The reference evaluator decides `Indeterminate` naming the bound, as it
already did for an exact limit over a wildcard actor. The enforcement point reads none of such a counter's seats or
tallies and claims no seat: `establish` gives `FleetState::NotEstablished`, whichever evaluator named the counter. And
`preflight_with_history` turns a permit relying on one into `PreflightRefusal::NotEstablished` — a sixth check of the
seam's. Under 2.36.0 a limit of `u32::MAX` read every seat, a slot digest and a KV read each, on every request the rule
covered, synchronously under the actor's history gate on an async worker: a worker pinned for minutes per request, a
denial of service by misconfiguration (the review of the private Cedar adapter). Nothing is clamped: a limit past the
bounds was never a limit the enforcement point could keep.

New public items: `MAX_FLEET_SEATS`, `MAX_FLEET_WINDOW_MS`, `FleetBoundsError` (`#[non_exhaustive]`),
`check_fleet_bounds`, `FleetCounter::try_new` and `FleetCounter::check_bounds`. `FleetCounter::new`, `Rule::at_most` and
`Rule::scoped` are unchanged and still accept any value; the refusal is where the counter is used.

**Will the compiler tell me?** No. A policy whose fleet limit is outside the bounds compiles and builds, and every
request its rule covers then decides `Indeterminate` (`authority_not_established` at the gateway) rather than being
counted. A per-point limit (`at_most` without `scoped`) is unaffected. **Yes** for an exhaustive `ContractCase` or `ae_contract::Report` literal: each gained a field.

**Migration.** Check every fleet-scoped limit: at most 1 024 in a window of at most 24 hours. A policy wanting more
wants a per-point limit, or a shorter window. An adapter can refuse such a policy when it loads it with
`check_fleet_bounds(count, window_ms)` or `FleetCounter::try_new`, rather than refusing every request it covers. An
adapter held to the contract suite meets three new cases — `fleet_limit_past_the_seat_cap`,
`fleet_window_past_the_horizon` (both not established) and `fleet_limit_at_the_bounds` (admitted). An adapter that
builds the first two is settled by the seam's own check, whatever it decides; one that **refuses the policy at load**
(`build` returns `Err`) passes them too, because those two cases accept a refusal at load
(`ContractCase::accepts_refusal_at_load`, recorded in `Report::refused_at_load`) — do not list them in
`declared_limits` — provided it passed `fleet_limit_at_the_bounds` by building (`ae_contract::REFUSAL_AT_LOAD_WITNESS`),
which shows it expresses the clause and refuses only on the bounds. An adapter that cannot express
`AllowAtMostAcross` at all declines all nine `fleet_*` cases, these two included, and declares them. Everywhere else a refusal at load is still a decline. `ContractCase` and `Report` each gained that
field, so an exhaustive literal of either — an adopter's own case — needs `accepts_refusal_at_load: false` (or
`refused_at_load: Vec::new()`). A stored tally entry's window is read clamped to the horizon, so an entry an earlier
release wrote with a longer window ages out at 24 hours. `ae.preflight` is catalogue revision 5.

## 56. A member's tally entries without its heartbeat are unknown coverage, not zero (2.37.0, post-360 plan row K2)

**What changes.** Under 2.36.0 a reader skipped a non-peer that it held tally entries for but no readable heartbeat:
the node was neither counted nor called unknown, so its permits counted as zero. That happens when a node's heartbeat
was collected before its entries arrived, or has not arrived yet — a reader restarted without persistence and catching
up by anti-entropy can read a crashed member's permits as nothing, and admit past the limit. Now such a node's entry
for the counter is dated by its own times: while any time is inside the counter's window plus the staleness and
clock-drift bounds, or the entry cannot be read, a **verified member**'s coverage is unknown and a `FleetTally` rule
decides `Indeterminate` (`authority_not_established` at the gateway), naming the node. A node nobody issued an identity
for is still ignored; without `[tls]`, where no member can be verified, any such node is unknown — as a non-peer
inside the horizon already was. The residue collector removes such entries on the same bound — the same when the
writer's window is the counter's, as `publish_permit` writes it — so the window is bounded: at most the counter's
window plus both bounds after the entry's last permit.

**Forged times** (#656's second review). A time past this node's clock plus `max_clock_drift_ms` dates nothing: an
entry holding one is read as one this node cannot read — unknown coverage for a peer or a counted non-peer, where it
used to count as a permit for ever. Its owner rewrites its own entries without such times on every withdrawal tick,
under the tally lock, and withdraws one with nothing honest left; so a forged time written into a live member's entry
holds that counter `Indeterminate` for one tick (a third of `control_max_staleness_ms`) plus its propagation. The
collector dates a non-peer's entry by its honest times only, so one holding nothing else is collected at once. A
heartbeat dated in the future is no heartbeat for a non-peer. **Not closed:** forged times that look honest — inside
the window — inflate a count; tally entries are unsigned. **Unreadable entries** go with their node's heartbeat (or,
with none, once nothing of the node is live), never at once: a count that cannot be read is not zero, and an older
collector must not erase a newer node's entries during a format change. **The heartbeat goes last:** a collector
takes a non-peer's entries each by its own times, and its heartbeat only once none of them is live and its `as_of` is
past `MAX_FLEET_WINDOW_MS` (24 hours) plus both bounds, so a departed node's heartbeat stays that long. **The cost,
bounded:** one key per departed node, and about one extra KV read per tally decision for each node id that departed in
the last 24 hours plus the bounds (the decision reads its heartbeat and skips it as past the counter's horizon).

**Will the compiler tell me?** No — no API changed. A tally rule can decide `Indeterminate` where it admitted before:
for at most that window, while a node's entries and heartbeat are out of step at the reader; and for about one
heartbeat tick, while a live member's entry holds a forged time, until its owner scrubs it.

**Migration.** None. A fleet that sees `Indeterminate` naming a node "not a peer: its entry is inside the window and it
has no heartbeat" is reading a member whose heartbeat has not reached it; it clears when the heartbeat arrives or the
entry ages past the bound.

## 57. `validate()` no longer creates the persistence base path (2.37.0, adopter-surface X1)

**What changed.** `GossipConfig::validate()`'s early check of `persistence.base_path` used to probe by
`create_dir_all`, so a validator wrote to disk: loading a configuration (`load_from_file`, the binary's `-c`) created
the data directory before the node id was known. It now reads only — the nearest existing ancestor of `base_path` must
be a writable directory, or a warning names the problem — and creates nothing. `start()` creates the node's own
directory under it and refuses by name if it cannot (R7, 2.24.0), exactly as before.

**Why.** `mycelium doctor` runs `validate()` and must touch no disk (`docs/features/doctor.md`); and a validator with a
side effect is a validator that lies about what it checked.

**Migration.** An embedder that relied on `validate()` or `load_from_file` having created `persistence.base_path` —
say, to write its own files beside the node's before `start()` — creates it itself, or writes after `start()`. A
configuration that validated before validates now; the warning's wording changed from *is not writable* to the problem
found (*no ancestor of the path exists*, *the nearest existing path is not a directory*, *the nearest existing
directory is read-only*).

## 58. The causal fields: a malformed `_meta.correlation` or `_meta.parent` is refused at every door; a tool's `params` may carry `_meta` (2.38.0, adopter-surface X4)

**What changed.** Every door the AE preflight runs — `/mcp`, `/a2a`, the LLM doors, the federation call, the provider
check — now reads two keys under the request's `params._meta`: `correlation` (one key segment, at most 128 bytes) and
`parent` (a 64-character lowercase hex content hash), and refuses a request whose value is present and malformed:
`PreflightRefusal::Malformed`, reason `request_malformed`, JSON-RPC `-32602`. `POST /gateway/kv` reads the same two
keys at the body's top level and answers `400`. Before, any value under `_meta` other than `operation_id` and
`mandate` was ignored — **with or without an evaluator attached**: the check runs before the evaluator question, so an
inert gateway refuses the malformed request too, and records nothing of it. `/mcp` now forwards those two keys to the
provider inside the `tools/call` request it sends (`params._meta`); only the provider's enforcement check reads them
there — a tool handler, in-process or bridged, still receives its `arguments` and never sees `_meta`. A caller envelope
carrying an unknown `correlation` or `parent` field is admitted as before and counted once per request, after its
signature held (`GET /stats` `causal_fields_misplaced`, a map by door). `AeEvidence` also gained `node`, the enforcing
node as it names itself, absent on older records. **The provider's
`parent` is the gateway's decision** (the second PR): `/mcp` forwards the content hash of its own decision record as
the `parent` of the `tools/call` it sends, whatever `parent` the caller gave — the caller's stays on the gateway's
record — so a provider's record under enforcement cites the gateway's decision; a provider that reads `parent` as the
caller's own value reads the gateway's instead. Where the gateway's journal established no record — an inert gateway,
no journal attached, a lenient journal that lost it — the caller's parent is forwarded unchanged, so the provider's
`parent` has two possible meanings and the gateway's record, where one exists, is what tells them apart. The SDKs' A2A `send`, prompt-skill `call`, federation `call` and `set` verbs gained `correlation`/`parent`
options and `KvReceipt` two fields (`mycelium-py` 0.2.13, `mycelium-ts` 0.2.7); `mycelium-reason` 0.11.0 puts a
traced run's `run_id` on the route's records as `correlation`. `PreflightRefusal` gained the variant (the enum is `#[non_exhaustive]`; a `_` arm must
already fail closed); `ActionEnvelope`, `AeEvidence`, `DecisionRecord` and `WriteReceipt` gained two optional fields
(all four are `#[non_exhaustive]`, built through their builders); the evidence record's serialised form is unchanged
when neither is set.

**Why.** A record that cites the record it depends on, by hash, is what lets a reader compute the closure of a
decision across nodes without a coordinator; a field placed outside the signed payload could be re-pointed under a
signature that still verifies (2.12.0's lesson), so it is refused by placement; and a malformed value corrected or
dropped would leave a record that reads as a root.

**Migration.** A caller that put other data under `_meta.correlation` or `_meta.parent` renames it. An evaluator
matching `PreflightRefusal` by name adds the arm or keeps its `_`. A reader of `/stats` that took
`causal_fields_misplaced` as a number (it was never released as one) reads the map. Nothing else changes for a caller
that sends neither key.

## 59. `PolicyViolation::ApprovalTimedOut` was never produced; the grant mode's refusals are `GrantNotPresented` and `GrantRefused`; `MandateRefusal` is `#[non_exhaustive]` (2.38.0, adopter-surface X3)

**What changed.** `AgentPolicy` gained `require_grant_for` and `grant_window`, and `AgentStateMachine` gained
`transition_invoking(tool, arguments)`: a tool listed there is invoked only under a **grant** — a scoped mandate a
supervisor issues for one call through `POST /gateway/grants/{agent}/{request}` (`grant:issue`; `GET
/gateway/grants/pending` under `grant:read`) — and silence refuses with `PolicyViolation::GrantNotPresented`, a
supervisor's refusal with `GrantRefused`. A plain `transition` to `Invoking` on a grant-required tool is refused the
same way. `PolicyViolation::ApprovalTimedOut` is `#[deprecated]`: `await_approval` has always returned `Ok` on
silence, so the variant was never produced and read as if a timeout refused. `MandateRefusal` gained
`BoundToOtherArguments` and `BoundToOtherPolicy` and is now `#[non_exhaustive]`; `MandateBinding` gained `digest` and
`bound_policy_revision`; `AeEvidence` gained `mandate_digest`; `Rule::requiring_grant()` and a trailing `*` in
`requiring_mandate` name a scope family. The KV namespace `grant/` is route-owned: the raw KV routes refuse it 403
`protected_key`. New scopes `grant:read`, `grant:issue`. `mycelium-guardrails` 1.1.0: `Policy::require_grant_for`,
and `require_approval_for`'s strength label now says *veto, not grant*.

**Why.** The veto mode's silence-approves is the opposite of what an approval gate is taken to mean; an enum variant
that reads as a timeout refusal and is never produced misleads a `match`. A grant that is a mandate inherits every
door the bypass matrix enumerated rather than needing the matrix re-run for a new signal.

**Migration.** A `match` on `PolicyViolation` adds arms for `GrantNotPresented` and `GrantRefused` (the enum is not
`#[non_exhaustive]`; the deprecated arm compiles with a warning). An exhaustive `match` on `MandateRefusal` outside
this crate adds a `_` arm that fails closed. Nothing changes for an agent whose policy lists no grant-required tool.

## 60. `Execution` gained `Unresolved`; `RefusalSnapshot` gained `external`; `mycelium-effects` gained features `sim` and the `external` module (2.38.0, adopter-surface X5)

**What changed.** `mycelium::Execution` (`#[non_exhaustive]` since 2.11.0) gained `Unresolved` — an effect whose
fate was asked for within its declared probe budget and not established: escalated. `mycelium_effects::RefusalSnapshot`
gained the field `external: ExternalRefusalSnapshot`, the side-effect contract's refusals by reason.
`mycelium-effects` gained the module `external` (`Reconciler`, `ExternalEffect`, `EffectClass`, `ProbeBudget`,
`ExternalDestination`, `ExternalRefusal`, `CompensationPermit`), the module `http` (`HttpDestination`), the
re-export `EgressPolicy`, a `sha2` dependency and the Cargo feature `sim` (forwards `mycelium/sim`; off in every
shipped build). `mycelium::sim_seam::input` is new in both builds.

**Who is affected.** A `match` on `Execution` already needs a `_` arm (2.11.0's note), and that arm **must fail
safe**: `Unresolved` is *we looked and could not tell*, never *nothing ran*. An exhaustive struct literal of
`RefusalSnapshot` breaks; `RefusalSnapshot::default()` and `.snapshot()` are unaffected. `refusals()` now includes the
contract's refusals.

**Migration.** Add the field, or build the snapshot from the counter. A consumer that summarises `Execution` treats
`Unresolved` as it treats `Unknown`, with the record's `reason` naming the budget.

## 61. A unit's `runtime` key is refused by readers before this release (2.38.0, adopter-surface X8)

The unit file gained an optional `runtime` key (`python` · `typescript` · `strands` · `langgraph`), read by
`wire-check` to say what that runtime carries ([the adapter contract](../reference/adapter-contract.md)) and
accepted, not read, by `POST /gateway/units/declare` and the stem. Every reader refuses an unknown key by name
(§49, 2.35.0), so a unit carrying `runtime` is refused by a gateway, a stem or a `wire-check` older than this
release: the gateway answers `400 invalid unit file`, the others refuse the directory. **Migration:** declare
`runtime` only once every gateway and stem that reads the directory runs this release; the Python scaffold ships
it because the scaffold pins the release it came from. Nothing else changed shape; a unit without the key is read
as before.

## 62. The side-effect contract moved into the substrate; its ledger is a journal; `Class` gained `Recovery`; `ExternalRefusal` gained `LeaveOfObservable` (2.38.0, adopter-surface X9)

**The move.** `Reconciler`, `ExternalEffect`, `EffectClass`, `ProbeBudget`, `ExternalDestination`, `HttpDestination`,
`CompensationPermit`, the refusal counters, and the vocabulary they rest on (`Effect`, `EffectRefusal`, `Composition`,
`CompositionLeg`, `check_composition`) are `mycelium::effects` now. `mycelium-effects` **re-exports every one of
them at its old path** (`mycelium_effects::external::*`, `mycelium_effects::http::*`, `mycelium_effects::{Effect, …}`),
so a companion user changes nothing; a user who wants the contract without the companion takes it from the
substrate. The companion's `envelope` feature still selects the evidence half (it is a `gateway` + `tls` build of the
substrate); its `metrics` feature now forwards to the substrate's. **Migration:** none for a companion user; a direct
user of `mycelium::effects` needs `gateway` + `tls` for `CompensationPermit` and `with_evidence`, as the companion
always did.

**The ledger.** The reconciler's ledger was a SQLite file (never released: it was on `main` only, between 2.37.0 and 2.38.0); it is the
**node-local journal** now — append-only, fsynced, folded at open, one owner at a time. A ledger file from an
unreleased X5 build is not read; there is no released format to migrate. **Behaviour change:** a second reconciler
opened on a ledger another still owns is refused by name (`ExternalRefusal::Ledger("… is owned by another …")`) —
hand a ledger over by dropping the first; `rusqlite` is no longer a dependency of the contract.

**`Class` gained `Recovery`** (`mycelium::faults::Class`, not `#[non_exhaustive]`): an exhaustive `match` over the
fault classes needs an arm; `Class::ALL` is six. `mycelium test --faults` with no class list now runs `recovery`
too — it reads `not_configured` without `[persistence]` and `not_in_build` without `gateway` + `tls`, and fails the
run only when asked for by name, like the others.

**`ExternalRefusal` gained `LeaveOfObservable { class }`** (`#[non_exhaustive]`, 2.10.0's note: a `_` arm fails
closed) and **`ExternalRefusalSnapshot` gained `leave_of_observable`** (an exhaustive struct literal breaks;
`..Default::default()` is unaffected); `Reconciler` gained `apply_caused`, `leave` and **claims under the ledger's
lock** for the retry, the probe, the compensation and the leave — of two moves racing on one record, the second is
refused before anything is sent (`SecondRetry`, `ProbeBudgetExhausted`, *already in flight*, `Unresolved`), where
before both could reach the destination (#677's review, finding 3). **Three more behaviour changes of the move**
(#677's review): `Reconciler::open` needs a tokio runtime (the ledger's writer is spawned there; the SQLite
constructor needed none); a ledger frame the fold cannot decode **refuses the open by name** rather than forgetting
the record (a forgotten record is an effect sent again); a `Failed` record re-prepared **keeps its probes, retries,
first unknown, evidence hash and compensation link** — *never reset*, as the field's doc says and the SQLite ledger
did. And two of X5's own, fixed on the way: a compensation whose send **fails** (a failed answer, a conflict, a
composition that did not hold) has its link taken off, so another compensation may be issued — before, the record was
refused *already in flight* for ever, while a bare `apply` of the failed compensation's id completed it without a
permit; and a **composed compensation is refused** (`compensate` takes no resource authority to check it against)
rather than sent unchecked — stated as not built.

## 63. A grant admits one call at each door; `MandateRefusal` gained `GrantUsed`; a grant is issued for a member's agent and revoked at its issuer; the authority's sweep judges a grant by its own standing (2.38.0, adopter-surface X3, second PR)

**Behaviour changes.** Every enforcement point (`gateway`, `provider`) now admits a grant **once**: a second presentation
of the same grant at the same door is denied `GrantUsed { door }` (`MandateRefusal`, `#[non_exhaustive]` — a `_` arm fails
closed) and the marker `grant/{agent}/{request}/used/{door}` is written beside the request; before, the doors accepted one
grant for identical calls until its window ended. A grant admitted at a door is spent there whether or not the work
completes. `POST /gateway/grants/{agent}/{request}` issues for an agent on **any fleet member** whose identity key the
gateway holds (it answered `409 not_this_node` for every other node); the agent's node decides whether that issuer may
with `EntitlementTable::entitle_grants_from_fleet` — a node that entitles only itself (`entitle_grants`) refuses a grant
from another node as *not established*, as before — and a principal no member's is `409 not_a_member`. New route:
`POST /gateway/grants/{agent}/{request}/revoke` (`grant:issue`; the evaluator decides `grant.revoke`), answered `409
not_the_issuer` anywhere but the issuing node; new counter `mycelium_grants_revoked_total`; new KV rows under the
route-owned `grant/` (`…/used/{door}`, `…/revoked`). **Fixed:** the authority's sweep judged work running under a grant
by the resource gate, whose scope rule a grant's own scope fails, so such work was cancelled at the first sweep tick
whether or not the grant was revoked (unobserved while no granted handler outlived a tick); it is judged by the grant's
window and its issuer's checkpoint now, and stops on revocation within the drain bound. **Also:** a grant's checkpoint is
exempt from the revocation view's start rule (`IssuedBeforeStart` is a freshness rule, and a grant reads no freshness) —
before this, every grant issued before a node's restart was refused after it; the agent's wait no longer refuses an
*unknown* standing but waits for the issuer's checkpoint to the expiry (a revoked standing is final); the SDKs gain
`grant_revoke` / `grantRevoke`. **Migration:** a client that re-presented one grant for a repeated call now asks for a
grant per call; a fleet whose supervisor sits at another gateway than the agent calls `entitle_grants_from_fleet()` on
the agent nodes' entitlement tables — **and accepts that every member's evaluator may then grant there**; a fleet that
wants one issuing node keeps `entitle_grants(that node)`.

## 64. `AgentPolicy` gained `grant_arguments_class` and `grant_renderable_classes`; a streamed A2A task can report `input-required`; `GET /gateway/grants/stream` (2.38.0, adopter-surface X3, third PR)

`AgentPolicy` gained two fields (an exhaustive struct literal breaks; `..Default::default()` is unaffected): the
arguments' data class and the classes a grant request may render. **Behaviour change for a policy that sets a class:**
arguments of a class not listed are withheld from the gossiped request record — shown as withheld with the class and
the size — while the grant binds their digest; with no class set, nothing changes. A streamed A2A send
(`tasks/sendSubscribe`, `message/stream`, `SendStreamingMessage`) whose serving node's agent is waiting for a grant now
emits a status update `input-required` (A2A 1.0: `TASK_STATE_INPUT_REQUIRED`) with the request's id in the message,
then `working` once it is answered — a client that treated every non-terminal status as `working` sees a new one.
The streamed A2A dispatch's bound is 120 s now (it was 30 s; the unary path's, and the longest a task can wait
for a grant through this door). New route `GET /gateway/grants/stream` under `grant:read`, with `grant_request`,
`grant_answered` and `grant_expired` events; the SDKs gain `grants_stream` / `grantsStream`.

## 65. A `[[rule]]` gained `requires_grant`; a `[[rule]]` or `[[mandate]]` with an unknown key is refused; `Class` gained `Grant` (2.38.0, adopter-surface X3, fourth PR)

The unit file's `[[rule]]` gained `requires_grant = true` — the rule applies only under a grant, `Rule::requiring_grant`'s
shorthand (one of this and `requires_mandate`, never both: refused at load by every reader) — and `mycelium test --faults` gained the `grant` class, which
drives the declaration's first such rule on its own fleet: default-deny, the declared issuer's grant, the restart over
the WAL. **Two readers change behaviour.** A `[[rule]]` or a `[[mandate]]` carrying a key it does not have is now
refused by name, as the unit file's sections already were (§49): a misspelt `requires_grant` or `requires_mandate`
loaded, until this release, as a rule that required nothing and admitted without a word. **Migration:** a rule or a
mandate with a stray key is refused by `wire-check`, `test`, the stem and `POST /gateway/units/declare` (`400 invalid
unit file`) — fix the key. A reader older than this release drops `requires_grant` silently and reads the rule as
plain, so declare it only once every reader of the directory runs this release; the scaffolds ship it because they
pin the release they came from. The other section tables (`[[capability]]`, `[[group]]`, `[[lane]]`, `[hosts]`,
`[[presence]]`, `[[serve]]`) still accept an unknown key silently — stated, not changed here. `Class::ALL` is seven
long and an exhaustive `match` on `Class` needs a `Grant` arm. `wire-check` gained one warning, `unissuable grant`: a
rule that requires a grant with no rule admitting anyone to `grant.issue` on its resource (`*` for the operation or
the resource counts; a `@<node>` suffix on either side is not matched — the reading `test --faults grant` shares).

## 66. A third guarantee profile, `secure-multi-domain`; ten `fed.*` guarantees in every report; `GuaranteeReport::unresolved` lists only what applies (2.39.0, adopter-surface Y7)

`profile = "secure-multi-domain"` is new: `start()` refuses a node unless the twenty guarantees `secure-single-domain`
rev 5 requires hold and the seven federation facts too — `fed.domain_enforced` (`domain_profile = "enforced"`), and
on a node with an edge or clients `fed.pinned`, `fed.body_bound`, `fed.partner_slots`, `fed.caller_named`,
`fed.catalogue_signed`, `fed.partner_egress` ([federation § Starting under `secure-multi-domain`](../operations/federation.md#starting-under-secure-multi-domain)).
`secure-single-domain` is **unchanged** (rev 5), and no node changes behaviour unless it selects the new profile.

**What a reader of the report sees change.** Every node's report gains ten entries in the `federation` subsystem —
`fed.domain_enforced` reads `not_configured` on a node whose domain profile is open, the other nine `not_applicable`
on a node with no federation edge or client, so a consumer that counts `not_configured` entries counts one more.
`GuaranteeReport::unresolved()` now leaves out an external prerequisite whose role predicate makes it moot (the
three federation ones on a node that faces no partner); before, it listed every external prerequisite. The log's
"external prerequisites are not verifiable here" count follows it. `PROFILE_NAMES` gained the name, so a reader
older than this release refuses `profile = "secure-multi-domain"` at `validate()` as an unknown profile.
`with_federation_clients`, `with_federation_edge` and `with_cohort_budget` after `start()` are counted in
`late_attachments` under their own names. Under `secure-multi-domain` — and only there — a federation edge or
clients attached after `start()` are **ignored** (a warning, not an error): that profile's check at start never saw
them; attach them before `start()`. Under `dev` and `secure-single-domain` a late attachment applies as before.
**Migration:** none is required. To adopt the profile, set what the runbook's table names on every node of every
federating domain, then select it; read each node's `GET /gateway/guarantees` after attaching its edge and clients,
because `mycelium doctor` builds a node from a file and cannot see them.

## 67. The `ops_console` example is a static page; its server and `/api` proxy are gone; `GossipConfig` gained `gateway_cors_origins` (2.39.0, adopter-surface Y3)

`cargo run --example ops_console` no longer exists: the Ops Console is `examples/ops_console/index.html`, a page you
serve with any static file host and open in a browser. Its `:8099` server and its `/api?host=…&path=…` proxy, which
fetched each node's routes for the browser, are removed — a process that fetches the fleet for a page is the
aggregating process decision D16 forbids, however stateless (D28). A bookmark of `http://127.0.0.1:8099/?target=…`
keeps working once the page is served on that port.

**What a node must now say.** A browser reads a node's answers from a page on another origin only when the node lists
that origin: `gateway_cors_origins = ["http://127.0.0.1:8099"]` (or `GOSSIP_GATEWAY_CORS_ORIGINS`). The setting is
**off by default** and changes nothing for a node that does not set it — no response carries
`Access-Control-Allow-Origin`. Set, it answers only `GET`/`HEAD` on the read-only routes
([observability § Cross-origin reads](../operations/observability.md#cross-origin-reads-gateway_cors_origins)), and the
bearer still decides every read. `validate()` refuses `*`, `null`, an entry with a path, query, fragment, credentials,
uppercase, a default port or any form a browser would not send, and a non-empty list on a node with no `http_port`,
naming `gateway_cors_origins`; `start()` refuses a non-loopback origin on a gateway with no credential model.

**What breaks.** `GossipConfig` gained a field, so an exhaustive struct literal breaks (`..Default::default()` is
unaffected); a reader older than this release refuses a configuration file that sets `gateway_cors_origins` as an
unknown key only if it denies unknown keys — `GossipConfig` does not, so an older node ignores it and answers no
cross-origin read. **Migration:** serve `examples/ops_console/` (for example
`python3 -m http.server 8099 --directory examples/ops_console`) and add its origin to each node you point it at.

## 68. A unit file's `[[schedule]]` is refused by readers before this release; `NodeCapabilityConfig` gained `schedules`; `sched/` is an owned namespace and the `schedule` capability namespace reserved (2.39.0, adopter-surface Y2)

The unit file gained `[[schedule]]` — declared recurring work, run by the embedding application with
`GossipAgent::run_schedule` ([unit file § schedule](../reference/unit-file.md#schedule)). Every reader refuses an
unknown section by name (§49, 2.35.0), so a unit carrying one is refused by a `wire-check`, a gateway or a stem older
than this release. In this release the gateway's `POST /gateway/units/declare` refuses it too (`422`,
`schedule section`) and a stem refuses to start with one, naming it: only an application supplies the work. The raw
KV routes refuse a key under `sched/` (`403 protected_key`): a forged `sched/{id}/last/{node}` would skip or repeat
slots. The capability namespace `schedule` is reserved for a schedule's candidacy and holding: `advertise_capability`
writes nothing there (a warning), the gateway's `capability/advertise` and `units/declare` answer `403
reserved_namespace` / `400`, and the loader refuses a `[[capability]]` or `[[group.provides]]` in it.
`NodeCapabilityConfig` gained the field `schedules`, so an exhaustive struct literal breaks (`..Default::default()`
is unaffected). **Migration:** declare `[[schedule]]` only in units read by this release's tools; an application
writing `sched/` keys through the KV routes, or advertising a capability in the `schedule` namespace, moves them
elsewhere.

## 69. `mycelium tls issue` refuses to replace a node key it issued before; `--force` replaces it; `tls ca` and `tls pin` are new (2.39.0, adopter-surface Y8)

`mycelium tls issue --ca-dir <ca> --node <ip:port> --out <dir>` used to write over `<dir>/<node>.key.pem` silently.
A key already issued is an identity in use — a node runs on it, a federation partner pins its gateway's key — so
issuing over it now exits 2, naming the file and what replacing it means: the node must restart on the new key, and
every partner that pins its gateway must be given the new pin. **Migration:** a script that re-issues on purpose (the
secure posture's recovery, [cert rotation § 2](../operations/cert-rotation.md)) adds `--force`. Also new:
`mycelium tls ca --out <dir>` mints a fleet CA on the issuer's host, refusing a directory that holds one (two
concurrent mints publish one CA, the other refused; it holds `ca.lock`, so it is refused while a node or another mint
holds it; it needs a filesystem with hard links; a `ca-key.pem` left without `ca-cert.pem` is named by `tls ca`,
`tls issue` and a node's start — an interrupted creation when its lock or temporaries are beside it, otherwise a lost
certificate to copy back from a node, never a key to delete), and `mycelium tls pin <cert.pem>` prints a gateway certificate's
pin, refusing a CA certificate and a file that carries a private key. `mycelium::doctor::Doctor` gained `attached`
(`run_attached` is new), so an exhaustive struct literal breaks; nothing outside the crate builds one.

## 70. A federation edge refuses a credential presented twice; `CallRefusal` gained `Replayed`, `AlreadyAnswered` and `ReplayUndecidable` (2.39.0, #695's review)

A gateway's `/a2a` now serves each federated credential **once**: the same signed bytes presented again are refused
`-32003` (`Replayed`), and while a partner's window is full a credential expiring no later than the oldest one it had
to forget is refused `-32004` (`ReplayUndecidable`). Before, the edge kept no record and served a captured credential
as often as it was sent inside its lifetime ([federation § A credential is one call](../operations/federation.md#a-credential-is-one-call-replays)).
`FederationClient` now mints each credential with a strictly later `issued_at_ms` than its last, and puts a random
JSON-RPC `id` in each call's body (it was `1`). **Any answer spends a credential:** one `/a2a` refused before its
dispatch, presented again, is refused `-32003` `AlreadyAnswered` (counted apart from replays,
`federation_credentials_already_answered`), never served — a retry needs a fresh credential.
`FederationEdge::authorize_and_claim` is new; `FederationEdge::claim` returns a `ReplayClaim` to `spend` at the
dispatch (dropped unspent, the credential stays spent, marked refused); `FederationEdge::authorize` is unchanged and
replay-blind, so a door an embedder builds on it alone must claim too.

**Who notices.** A client that re-sends a credential already served — a retry that reuses the header rather than
minting a new one — is refused the second time — `Replayed` if it was served, `AlreadyAnswered` if it was refused; this release's
`FederationClient` mints per attempt and is unaffected.
A partner running a client older than this release that makes the identical call (same principal, export and body)
twice inside one millisecond mints one credential twice, and the second is refused as a replay. An exhaustive `match`
on `CallRefusal` already needed a `_` arm (it is `#[non_exhaustive]`), which must fail closed. `GET /stats` gained
`federation_replays_refused` and `federation_replays_undecidable`. **Migration:** mint a credential per request;
upgrade partners' clients.

## 71. A directory the TLS module creates for keys and certificates is `0700`; every certificate it writes is `0644` (2.39.0, #695's confirmation round)

On unix, `auto_cert_dir` when a node creates it at start, `mycelium tls ca --out` and `mycelium tls issue --out` when
the directory does not exist yet, are now created `0700` whatever the umask (they were left to the umask, `0755` under
the usual `022` and `0777` under `000`), and the CA certificate and an issued node certificate are written `0644`,
narrowed when a wider file is rewritten; their missing parents are created `0700` too. Under a permissive umask another
local user could otherwise replace the trust anchor. A directory or `ca-cert.pem` that already exists is never
narrowed silently: a node warns at start, and `mycelium tls ca` / `issue` after their work, when either is writable by
group or others, naming the command — **remediation for a deployment created under a permissive umask:**
`chmod 700 <cert dir>` and `chmod 644 <cert dir>/ca-cert.pem`. Also: a node whose certificate directory holds
`ca-key.pem` without `ca-cert.pem` now refuses to start, naming the state, where it minted a new CA over that key.
**Who notices.** A deployment whose node directory
is created by the node and then read by a *different* user — already unable to read the `0600` keys since 2.38.2 —
now cannot list the directory either. **Migration:** create the directory yourself with the mode you need before the
first start, or read it as the node's user.

## 72. A `[[rule]]` may carry an `exposure` table, refused by readers before this release; `RuleDecl` gained `exposure`; `sys/ae-exposure/` is a self-owned namespace; a `protected_rpc_kinds` entry named as an exempt operation refuses the start (2.39.0, adopter-surface Y5)

A `[[rule]]` with an `exposure` table is an **exposure rule** — it holds work that extends an unresolved closure while
that closure is past a threshold ([feature page](../features/exposure-policy.md)). Every reader refuses an unknown key
in a `[[rule]]` by name (§65, 2.38.0), so a unit carrying one is refused by a `wire-check`, a gateway, a stem or
`mycelium test` older than this release. An exposure rule is not an allowance: `RuleDecl::to_rule` refuses it, the
evaluator loaders skip it and `wire-check` admits no edge by it; one with a `requires_*` field, no threshold, a zero
one or the `fleet_consensus` scope is refused at load. `RuleDecl` gained the field `exposure`, so an exhaustive struct
literal breaks. Every node built with `gateway` and `tls` now writes `sys/ae-exposure/{node}` on its tally
heartbeat's tick — one key per node, owned, its foreign writes counted by the `sys/` tripwire — and collects an
out-of-view node's unreadable, forged or expired one. **A `fleet_tally` rule fails closed until every node publishes
a summary**, so it holds or refuses as not established until the whole fleet runs this release — and a node publishes
only when it attaches an exposure policy with a rule or an exposure source (a node with neither is inert, and a
fleet-tally rule reads it as unknown coverage); an
`enforcement_point` rule needs only the node that decides. Under the `legacy` profile — the default — the policy is
neither read nor counted. A `protected_rpc_kinds` entry named `effect.probe`, `effect.compensate`, `effect.leave`,
`grant.issue` or `grant.revoke` refuses the start, by name: a provider checks a protected kind under its own name, and
those are the operations the policy never holds. **Migration:** declare `exposure` only in units read by this
release's tools; build `RuleDecl` literals with `exposure: None`; use `enforcement_point` until every node is
upgraded; rename a protected kind that collides.

## 73. A take, claim or emit door is decided when an exposure rule selects it; `TupleError`, `BlackboardError` and `ShardError` gained `Refused` (2.39.0, adopter-surface Y11)

A tuple take, a blackboard claim and the four emit doors — `/gateway/tuple/take`, `/gateway/tuple/take_by_key`,
`/gateway/bb/claim`, `/gateway/signal/emit`, `/gateway/mailbox/deliver`, `/gateway/overlay/emit_reliable`,
`/gateway/shard/emit`, and the new Rust verbs `take_in`, `take_by_key_in`, `claim_in`, `emit_in`, `deliver_event_in`,
`emit_reliable_in`, `emit_sharded_in` — run the action evaluator and the exposure gate when an exposure rule selects
their operation (`tuple.take`, `tuple.take_by_key`, `bb.claim`, `signal.emit`, `mailbox.deliver`,
`overlay.emit_reliable`, `shard.emit`), and only then ([feature page](../features/exposure-policy.md)). **An exposure
rule whose `operation` is `*` now selects these doors too**: on a node with an evaluator, a route that answered 200
answers 403 when the evaluator does not permit the operation or the exposure gate holds the work, and 400 for a
malformed `_meta`; under `observe` a selected door admits what the evaluator refuses, recorded. A raw
`/gateway/rpc/call`, `/gateway/scatter` or `/gateway/overlay/emit_reliable` of a companion's take or claim kind
(`tuple.{ns}.take`, `tuple.{ns}.take_by_key`, `blackboard.{ns}.claim`) runs that door's decision too — only at a
gateway node that hosts the companion; through one without it the call reaches the provider undecided. The existing
verbs are unchanged and never decided — `emit`, `emit_ordered`, `emit_async`, `request`, `advertise`,
`advertise_persistent`, `mycelium_core::ops`'s `emit_signal*`, `deliver_event`, `emit_reliable`, `emit_sharded`, `take`,
`take_by_key`, `claim`, a member's `rpc_call`, `rpc_call_with_mandate` and `rpc_call_as` — nor is a hosted WASM
component's `mesh.emit`. `TupleError`,
`BlackboardError` and `ShardError` gained a `Refused` variant, returned only by the new verbs; all three are
`#[non_exhaustive]`, so a `match` already has a `_` arm. **Migration:** an exposure rule written for Y5's call doors
names its operation (`tools/call`, `skill.invoke`, …) rather than `*`, or the evaluator permits the door operations it
should admit.

## 74. A client runs a `[[schedule]]` through the gateway (`GET /gateway/schedules/run`, scope `schedule:run`); `units/declare`'s schedule refusal names it; `sched.run` gained the reason `unacknowledged`; the Eve loader loads `schedules/` (2.39.0, adopter-surface Y12)

An SDK agent can now run declared recurring work: `GET /gateway/schedules/run?toml=<one [[schedule]]>` makes the node
a candidate in the schedule's holder band while the stream is open and hands the client each run, answered with
`POST /gateway/schedules/ack` ([feature page](../features/recurring-work.md)). A client's schedule runs under `{id}~{principal}` — its
principal's, so it reaches no application's schedule and no other principal's, and its runs' `operation_id` is
`sched/{id}~{principal}/{slot}`. A static-token principal needs `gateway_identity_issuer` set — the same on every
gateway — or the stream answers `422 issuer_not_fleet_wide`. Both routes need the new scope `schedule:run`; a scoped token without it is refused `403` naming it, and `mesh:serve` does not open them. A unit
still cannot carry a schedule: `POST /gateway/units/declare` answers `422 schedule section` as before, and its
`detail` now names the run stream instead of saying no route runs one. (`sched.run`, the rule behind declared
recurring work, is itself in no release yet: its reasons `unacknowledged` — a run handed to a client that never
answered, its slot not recorded — and `stood_down` — a stalled client's node withdrawing its candidacy — arrive with
it, so no released consumer matches them.) In `mycelium-ts`, `loadEveAgent` now loads an Eve
`schedules/` directory whose files' crons are a period and a phase, where it refused the directory by name before,
and refuses by name each schedule it cannot run (another cron, a nested schedule, a key it does not read).
**Migration:** give a token that runs schedules `schedule:run`, and set `gateway_identity_issuer` on every gateway it
uses; an Eve agent whose `schedules/` was refused now loads, and its schedules run only when
`runEveSchedules` is called.

## 75. A successful empty JWKS withdraws the IdP's keys, and keys the IdP has not confirmed for 24 h are refused (2.39.0, external review 2026-10-31 F4)

The OIDC verifier read a JWKS fetch that came back with **no keys** as a **failed** fetch and kept the keys it held,
so an issuer that withdrew every key — a compromised one among them — saw the node go on accepting tokens signed under
them; and a fetch that kept failing left the node verifying against keys of any age for as long as it ran. Now a
fetch that **succeeds** (a 2xx response carrying a JWKS) is authoritative: the cache becomes exactly what it returned,
an empty set included, so a token signed under a withdrawn `kid` is refused at the next refresh. A fetch that
**fails** (unreachable, timed out, non-2xx, a host the egress list denies, or a body that is not a JWKS) keeps the
previous keys as before, for at most **24 h** after the last successful fetch (`JWKS_MAX_STALE`, a constant);
past that every token is refused until a fetch succeeds. **What changes for a deployment:** a key the IdP has pulled
from its JWKS stops working within one refresh (the TTL, or the 30 s cooldown when an unknown `kid` forces one)
instead of never; an IdP outage longer than a day makes the gateway refuse OIDC bearers rather than keep trusting
stale keys. **Migration:** none for a healthy IdP. If your IdP publishes an empty JWKS while rotating (some do,
briefly), tokens are refused during that window; if an outage of more than a day must not lock operators out, keep a
static-token principal for them (`rbac.md`).

## 76. A companion's RPC kind at a gateway door — in a raw route's body, or the path of a signal, mailbox or serve stream — needs the companion's family scope (2.39.0, external review 2026-10-31 F1, plan row R1)

The gateway's raw routes — `POST /gateway/rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`, `shard/emit` and
`overlay/emit_reliable` — take an RPC kind from the request body. A companion serves its operations as kinds of the
form `blackboard.{ns}.{op}`, `tuple.{ns}.{op}` and `wiki.{group}.{op}`, and its own routes gate each behind a family
scope (`board:write`, `tuple:write`, `wiki:write`; the read verbs behind `:read`). The raw routes carried the same
kinds to the same handlers under the route's own scope alone, so a `mesh:write` holder with no `board:write` could
post to a board through `rpc/call` where `/gateway/bb/post` refused it. Now a companion's kind on a raw route is
refused `403 {"error": "insufficient scope", "required_scope": "board:write", "kind": "blackboard.board.post"}`
unless the token also holds the family scope the companion's route would require — the read verbs (`read`,
`depth` and `snapshot` for a board; `depth` and `wal_replay` for a tuple space; `access` for a wiki) need `:read`,
and every other verb under the prefix, an unknown one included, needs `:write` ([`rbac.md`](../operations/rbac.md)).
`snapshot` and `wal_replay` are the companions' replica-sync reads — a snapshot answers every fact on the board,
payloads included, and a WAL page the space's items — and were under `:write` until #714's second review round, so
a `board:write` token with no `board:read` read the whole board through `rpc/call` where `bb/read` refused it. The route's own scope is
still required; an open gateway, which gates no scope on the companion's routes either, is unchanged; a build
without `compliance` gates no scope anywhere. **Migration:** a scoped token that reached a companion through the
raw routes under `mesh:write` (or `consensus:write` on `overlay/emit_reliable`) alone now needs the companion's
scope too — add `board:write`, `tuple:write` or `wiki:write` (or the `:read` form) to it. A token used only on the
companion's own routes is unaffected. `mycelium-py` 0.2.14's `on_signal` (0.2.14 ships with v2.39.0; 0.2.13 shipped with v2.38.0) raises a refused stream as the HTTP error
(`httpx.HTTPStatusError`, or `ProtectedKindError` for a protected kind) where every earlier version surfaced any
`403` there as httpx-sse's content-type `SSEError`; `mycelium-ts` needs nothing.

The three doors that take the kind from the **path** are gated the same way, with the verb fixed by what the door
does (#714's review): `GET /gateway/signal/sse/{kind}` and `GET /signals/{kind}` register a tap on the handler table
a companion's `rpc_rx` registers on and receive every frame of the kind, payload included, so observing a
companion's kind needs the family's `:read` whatever the kind's own verb — a `mesh:read` token read each board
post's contents where `/gateway/bb/read` refused it; `GET /gateway/mailbox/{kind}` hands on what `mailbox/deliver`
put under the kind, and a delivery of a board kind is gated `board:write` there, so subscribing to it needs the
family's `:read` (the review's second round: the one path door the first round's list missed); and
`GET /gateway/rpc/serve/{kind}` answers the kind's requests
in the provider's place, so serving a companion's kind needs the family's `:write` as well as `mesh:serve` — a
`mesh:serve` token served `blackboard.other.post` on a node hosting no board. A declared skill naming a companion
kind reaches the serve door and is gated the same. The path is read percent-decoded, as the handler reads it. **Not
built:** a client with `cap:write` can still advertise any capability, a companion's `{ns}.primary` role included —
that is what `cap:write` means — so a client holding `cap:write`, `mesh:serve` and the family's `:write` can stand
in for a companion's primary; a client without the family scope cannot be sent its requests.

The gate reads the body before the handler's `Json` extractor, so a request naming a companion's kind is refused
`403` even where the handler would have answered `415` for its content type or `400` for a missing field; a body
the gate cannot read as JSON passes through to the handler's own refusal, and one over the 2 MiB limit answers
`413` as before. (This section is §76 because the plan's sibling PR #712, R4, took §75 first; R2+R3's, #713, is §77. The number
was taken at the merge, not resolved by overwriting.)

## 77. A grant record the disk will not take is a refusal by name: the door's use marker, the agent's `consumed`, a revocation (2.39.0, external review 2026-10-31, R3)

Four grant records now reach the disk **before** the step they admit, or that step is refused by name — the maintainer's
decision D2 on finding F2: a record that cannot be made durable is never a proceed.

- **The door's use marker.** A door that admits a grant writes `grant/{holder}/{term}/used/{door}` beside the request.
  Before this, that write was a fire-and-forget WAL append: a full queue or a poisoned writer dropped the record,
  counted it, and the call ran — so a node restarted after a crash had forgotten the use, and the same grant could be
  admitted at that door again within its window. Now the marker is on disk, fsynced, before the work runs, and a marker
  the disk will not take refuses the call: a denial on the record, *grant use not recorded durably at {door}: {reason}*,
  and the tool runs nothing. Nothing ran, so the use is **not spent**: the in-memory claim is released, and the same
  grant presented once the disk is repaired runs once — the answer a restart gives too, since no marker was written.
- **The agent's `consumed` marker** is on disk before the commit, or the invocation is refused
  `GrantNotPresented` naming it and the grant is left un-consumed; a retry after repair consumes once without asking
  again. A lost `consumed` did not fail safe: the un-consumed request was re-honoured and the tool admitted again, and
  a provider that attaches no enforcement has no door marker to remember a use by. Because the marker lands before the
  commit, a commit refused after it — the agent's state moved during the wait, or its budget ran out — leaves the
  request consumed and the grant spent with nothing run; the agent asks again, which is the safe side.
- **A revocation.** `POST /gateway/grants/{agent}/{request}/revoke` writes the grant's second checkpoint and its `revoked` record on the
  same path; a record the disk will not take answers **`503 not_durable`** (the node's state, not the request's — a
  retry is the answer) and the execution record says *failed*, where before the route answered `200` with
  `local_durability: failed` and a restart that kept only the WAL re-armed the grant for the rest of its window. The
  in-memory revocation stands in this process only — repairing the writer records nothing by itself, so **any** restart
  before the revoke is retried re-arms the grant; the supervisor owes a retry once `/health` no longer reports
  `wal_refusing_appends`. The issue-time checkpoint, `…/issued` and `…/refused` are on the same path: an answer the
  disk will not take is `503 not_durable`, no grant stands, and the request is still pending (the agent re-waits on it,
  `GET /gateway/grants/pending` lists it).
- **The two-door residual.** A call through `/mcp` is admitted at two doors, the gateway's and the provider's. If the
  gateway's `used/gateway` lands and the provider's `used/provider` write fails, the gateway's use is spent (a retry
  there answers `GrantUsed`, though nothing ran) while a direct call at the provider runs: a use is spent at the door
  that admitted it, and a refusal at a later door does not give it back. One execution at most, either way.
- **The window, by one fsync.** The door marker's `append_sync` now sits between the grant's assessment and the work,
  so the check-then-act window every door states (*narrowed and stated, not eliminated*) is longer by one `fdatasync`;
  a revocation landing inside it stops the work once it is registered, as before — and, at the provider, one landing
  before the work is registered refuses the call (§84).

The request itself stays a buffered append (losing it to a crash means the agent asks again). A lost `…/issued`
leaves the request standing un-answered — the agent re-waits on it, `GET /gateway/grants/pending` lists it, and the
supervisor's re-issue is not `already_answered` (that refusal needs the `issued` or `refused` record present), so the
grant is issued again against the same request. Under `sync_mode = "async"` or `"os"` each
of these four writes is a per-call `fdatasync` the node would not otherwise make. A node without `[persistence]` is
unchanged — its writes are in memory and it has never claimed a disk ([feature page](../features/grants.md)).
**Operator note:** a node whose WAL writer is poisoned (`/health`: `wal_refusing_appends`) now refuses every
grant-admitted call, every grant-required invocation and every revoke until a snapshot repairs it, where it used to
run them.

## 78. The gateway closes a connection that does not speak within `handshake_timeout_ms`, and serves at most `gateway_max_connections` at once; `GossipConfig` gained `gateway_max_connections` (2.40.0, external review 2026-10-31, R5)

The gateway's listener (`http_port`) bounded nothing before this release: a socket that connected and sent nothing held
a task and a file descriptor for as long as the client kept it open, on the plaintext listener and under
`gateway_tls` alike, and nothing capped how many it held — the gossip listener's `max_connections` and
`handshake_timeout_ms` never applied to it (finding F5). Now:

- **A silent connection is closed.** Under `gateway_tls` the TLS handshake, and then on both listeners the request's
  preface (on HTTP/1 its first byte; on HTTP/2 the 24-byte connection preface and the header of the frame after it),
  must each arrive within `handshake_timeout_ms` — the gossip listener's bound, now read by the gateway too (default
  `10_000`). A connection that misses either is closed with no answer and counted
  (`SystemStats::gateway_connections_timed_out`, `gateway_connections_timed_out_total`). After the preface, hyper's
  header-read bound (30 s) applies to every HTTP/1 request head — before, it was inert — and an HTTP/2 connection is
  sent a keep-alive PING after `handshake_timeout_ms` of quiet and closed if it does not answer within
  `handshake_timeout_ms`, each at least 1 s whatever the field says — so a dead HTTP/2 peer holds its permit at most
  max(2 × `handshake_timeout_ms`, 2 s) past its last activity. **Who notices:** a client that opens a connection and waits more than
  `handshake_timeout_ms` before its first request, or an HTTP/1 keep-alive connection idle for 30 s between requests, is
  closed by the server; a client library reconnects on its next request. **A pooling client whose idle timeout is
  longer than 30 s** (reqwest's default is 90 s; urllib3 and httpx keep connections until the server closes them) can
  send a request on a connection at the moment the server closes it: an idempotent request is retried by most
  clients, a **non-idempotent `POST` may surface as a connection error** the caller must decide whether to retry. Set the
  client's pool idle timeout below 30 s to avoid the race. A deployment that raises `handshake_timeout_ms` for slow
  gossip links raises the gateway's bound with it.
- **A cap.** `gateway_max_connections` (default `1024`, validated `1..=65535`, env `GOSSIP_GATEWAY_MAX_CONNECTIONS`)
  bounds the connections the gateway serves at once. At the bound it stops accepting: a further client is not refused
  but waits in the listen backlog (a fixed 1024, not `tcp_accept_backlog`, which is the gossip listener's) until a
  connection closes. A gateway behind a proxy that holds more than 1024 idle upstream connections should raise it, or
  cap the proxy's pool. **Long-lived streams count:** each SSE stream (`/gateway/signals/…`, `/gateway/rpc/serve/…`,
  the grant stream) holds a connection while it streams, so enough of them fill the cap, and then `/health` and
  `/ready` wait with every other request — an orchestrator's probe times out and may restart the node. Size the cap
  above the streams you expect, and watch `SystemStats::gateway_connection_cap_waits`
  (`gateway_connection_cap_waits_total`) and `gateway_connections_open`. A slot reserved for the probes is *not
  built*.
- **Shutdown releases them.** A connection still in its handshake or preface is closed when the node shuts down; one
  serving a request finishes it. **Under `gateway_tls` shutdown now waits for those**, up to the node's shutdown
  drain bound (5 s by default), as the plaintext listener always has; before, the TLS listener returned at once and
  left its connections running past the node's shutdown.
- **An accept error backs off.** Out of descriptors (`EMFILE`) or any other error that is not one client's, the
  gateway waits a second before accepting again, as it did before this release on the plaintext listener; a client's
  aborted connection is skipped at once.

**Struct literal:** `GossipConfig` gained `gateway_max_connections`, and `SystemStats` gained
`gateway_connections_timed_out`, `gateway_connection_cap_waits` and `gateway_connections_open` — an exhaustive
literal of either breaks; `..Default::default()` does not.

**Not bounded, stated:** a connection that keeps talking holds its permit, as on the gossip listener — an HTTP/2
client that answers PINGs and sends no request is one; a long-running stream holds its permit while it streams. There
is no per-source cap on the gateway (`max_connections_per_source` is the gossip listener's). A reverse proxy's own
limits remain the deployment's first bound against a flood.

## 79. A journal or a companion WAL whose directory cannot be synced refuses to open (2.40.0, external review 2026-10-31, R6)

**What changed.** Opening the node-local journal (and so the evidence journal, the rights ledger, the revocation and
epoch journals, the knowledge journals and the effects ledger), the tuple-space store's WAL or the blackboard's WAL now
syncs the holder of every directory on its path — on every open, not only the directories it creates — and the
directory holding the file, before the first record is acknowledged. An ancestor that existed before the open and that
the process may not read (`PermissionDenied`), or whose filesystem does not do directory fsync (`EINVAL`, `ENOTSUP`), is
passed over — logged once and counted: `mycelium::dir_syncs_passed_over()`, `SystemStats::dir_syncs_passed_over`, and
with `metrics` the counter `gossip_dir_syncs_passed_over_total`; a directory the open
created, the directory holding the file, and every other failure refuse the open, naming the directory. A sync
that fails is returned from the open; it used to be skipped because it was never attempted. `start()` syncs every
component of the path to `kv/` under `persistence.base_path` on every start, under the same rule. `SystemStats` gained
the field `dir_syncs_passed_over` (an exhaustive struct literal breaks).

**Who is affected.** A deployment whose journal or WAL directory — the directory holding the file, or one the open
creates — is on a filesystem that refuses `fsync` on a directory (some FUSE and network filesystems answer `EINVAL`).
That filesystem already refused the start-time snapshot, which has synced the KV directory since 2.4.4, so a node with
`[persistence]` there could not start; what is new is that an embedder opening a journal or a companion WAL there
without `[persistence]` is refused too. An *ancestor* on such a filesystem — a squashfs or iso9660 root under a
writable data mount, as embedded images have — does not refuse: it is passed over and counted. The pass-over can also
apply to a directory on the data filesystem itself, if that filesystem answers `EINVAL` or `ENOTSUP` only sometimes (a
FUSE daemon), but only to a directory that existed before the open — in practice one created before this release; a
directory an open creates is never passed over. A non-zero count on a node whose ancestors are all on one writable
filesystem is that case: read the `warn` line, which names the directory. `start()`'s refusal
now says a directory on the path could not be created or synced, naming it.

**What to do.** Put the journal and the companions' WALs on local storage the node owns, as the journal's own
assumptions already state. The new functions `mycelium::create_dir_all_synced` and `mycelium::sync_parent_dir` are what
these opens use, for an embedder's own log.

**What this does not establish.** The power-loss property — that the file is still named after the machine loses power
— is not observable without a filesystem fault adapter. The tests pin the order of the syncs and that each runs on a
real directory.

## 80. A bulk call works under `gateway_tls`; an operator certificate needs `bulk_ca_pem_path` that verifies it; `max_bulk_payload_bytes` bounds a payload (2.40.0, external review 2026-10-31, R7)

**What changed.** A `bulk_call` between nodes whose gateways serve TLS used to time out: the responder fetched the
staged payload over `http://` from a listener that speaks only TLS (F6). Now a caller whose gateway serves TLS marks its
ticket `https`, and the responder fetches over TLS, verifying the caller's gateway certificate by the caller's IP
address against the union of the fleet CA (with the mesh's removal and revocation checks) and
`gateway_tls.bulk_ca_pem_path`. A fetch whose certificate does not verify fetches nothing; it is never retried in
plaintext. A caller with a plaintext gateway sends the same ticket bytes it sent before. A new
`GossipConfig::max_bulk_payload_bytes` (default 64 MiB, env `GOSSIP_MAX_BULK_PAYLOAD_BYTES`) bounds the payload:
`bulk_call` refuses a larger one with the new `BulkError::PayloadTooLarge`, and a responder refuses a declared
`Content-Length` over it and abandons a body as soon as it passes it, where it used to collect the whole response. A
responder also refuses a status other than 2xx (a redirect, a `204`), whose body it used to hand the handler as the
payload. Every refusal is counted: `SystemStats::bulk_fetches_refused` (a new field) and
`mycelium_bulk_fetches_refused_total{reason}`. The node-cert gateway now presents the current identity at every
handshake, so after `rotate_identity` it serves the new certificate at once (it used to keep the start-time one until a
restart, which a bulk fetch refuses once the old key is revoked).

**Who is affected.**
- A node that serves a gateway (`http_port` set) on an **operator certificate** (`gateway_tls.cert_pem_path` set):
  `start()` now refuses with `InvalidField { field: "gateway_tls.bulk_ca_pem_path" }` unless `bulk_ca_pem_path`
  names a CA **and the node's own certificate verifies against it for the node's own IP address** — even on a node that
  makes no bulk call, because it cannot know whether a peer will fetch from it. Each operator certificate must carry
  its node's IP SAN. An operator certificate issued by the **fleet** CA is refused too unless it is a mesh certificate
  (an Ed25519 identity key): a responder judges it by the mesh's check, which would refuse every fetch from it. A node
  without `http_port` is unaffected (its gateway table is ignored).
- A fleet mixing node-cert and operator-cert gateways: every node that fetches from an operator-cert gateway sets
  `bulk_ca_pem_path` to that CA (on a node-cert node, beside the default fields). A node without `gateway_tls` has no
  place to name it and trusts only the fleet CA, so it cannot fetch from an operator-cert gateway — it refuses, logs and
  counts each such ticket, and the caller times out. Setting `gateway_tls` on it to name the CA also makes its own
  tickets `https`; a trust setting apart from the node's own gateway is not built.
- A bulk fetch is one TCP connection and one full TLS handshake (no pooling, no resumption), and both bulk fetch
  clients ignore `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` — a deployment that routed bulk through a proxy by the
  environment now goes direct.
- A rolling upgrade under `gateway_tls`: a responder older than this release drops an `https` ticket (its kind reads as
  invalid UTF-8), so a bulk call from an upgraded caller to an older responder times out — as every such call did
  before. Upgrade the responders, or the whole fleet; a plaintext fleet is unaffected.
- A bulk payload over 64 MiB: raise `max_bulk_payload_bytes` on **both** the caller and the responder. A responder
  holds up to this much per in-flight fetch, and keeps it while the handler runs; while `max_concurrent_bulk_handlers`
  (64) is non-zero that bounds the total, and at `0` (unlimited) nothing does.
- A `BulkError::Timeout` can now be permanent: a responder that refuses the fetch sends nothing back. Do not retry it
  blindly; read the responder's `bulk_fetches_refused` and its log (`docs/guide/error-handling.md`).
- Code that matches `BulkError` exhaustively: it is `#[non_exhaustive]`, so a `_` arm already covers
  `PayloadTooLarge`. Code that builds a `GatewayTlsConfig` with an exhaustive struct literal: add
  `bulk_ca_pem_path` or `..Default::default()`. `GossipConfig` gained `max_bulk_payload_bytes` and `SystemStats`
  gained `bulk_fetches_refused` (an exhaustive literal or destructure breaks; the `Default`-and-assign pattern is
  unaffected).

**Not built.** An integrity check on the payload beyond TLS (no per-payload signature); the fetch target is still the
address the caller's frames came from; a typed refusal reported back to the caller (a new reply on the wire). A
plaintext gateway still carries bulk payloads in the clear, and a TLS-terminating proxy in front of a plaintext gateway
is bypassed for bulk — the ticket says `http` and names the gateway's own port ([gateway-tls.md](../operations/gateway-tls.md)).
An application serving `/bulk/{id}` from its own server (`ServiceHandle::set_bulk_serving_port`) advertises the scheme
`gateway_tls` implies unless it calls the new `ServiceHandle::set_bulk_serving_https`.

## 81. A replica-sync answer is `Failed` while an inbound record is between its apply and its append; `WalHandle` gained `begin_inbound` and `inbound_in_flight` (2.40.0, external review 2026-10-31, R8)

A peer asked whether it holds a record (`sys.replica-sync.v1`, behind `set_with_replica_sync`, `POST /gateway/kv` with
`min_acks`, and both SDKs' replica-sync writes) used to answer `Persisted` from its store and a WAL sync. A record the
receive path had applied but not yet handed to the WAL was in the store and not in the queue the sync covers, so the
answer named a durability the peer did not have (finding F3). Now each inbound record is counted from before its apply
until it is on the WAL writer's channel, and the answer is `Failed` while the count is non-zero. The count is visible
as `/health`'s `persistence.inbound_in_flight` and the gauge `gossip_wal_inbound_in_flight`.

**Who is affected:** a caller that counts `persisted_by` under load. The count is one number for the node, not per
record, so a peer that is receiving a steady stream answers `Failed` for any record more often, and lands in
`missing` until a later round — `collect` re-asks until its deadline, so a short deadline against a busy peer returns
fewer acknowledgements than before. Nothing that was `Persisted` correctly becomes refused for good: the answer
returns to `Persisted` once the in-flight records are appended. A window abandoned without its append counts a dropped append,
which — as since the Phase-C audit — makes the node answer `Failed` for every record until restart (`/health`'s
`persistence.dropped_appends` shows it). That happens only when the connection task is aborted while its append
awaits — at shutdown, under `sync_mode = "flush"`; the read bounds wrap only the frame read, not its processing, and in
`async`/`os` the append does not wait. Under `flush` the count is released when the record is queued, not when its
`fdatasync` answers, so a slow disk alone does not hold it.

**API:** additive only. `mycelium_core::persistence::WalHandle` gained `begin_inbound()` (returning the `#[must_use]`
guard `InboundApply`), `append_inbound()` and `inbound_in_flight()`; `/health`'s `persistence` object gained
`inbound_in_flight`. Wire **v12** unchanged; invariant 1 (*apply, then persist*) unchanged.

## 82. Every crate requires Tokio 1.53.3 or later; `rustls-pemfile` is no longer a dependency (2.40.0, external review 2026-10-31, R9)

**Tokio.** Every crate in this repository — `mycelium`, `mycelium-core`, each companion and the examples — now declares
`tokio = "1.53.3"` where it declared `"1.35"`, and both templates where they declared `"1"`. Tokio 1.52.x carries RUSTSEC-2026-0386
(`AsyncFd::new` and its siblings violate I/O safety; unsound, not a vulnerability, and nothing in this tree calls
`AsyncFd`), and 1.52 has no patched release, so the floor is the first patched 1.53. Our own lockfiles were already
moved; the requirement makes sure an adopter's cannot resolve below it.

- **Who is affected:** an application whose `Cargo.lock` holds Tokio below 1.53.3, or which pins Tokio with `=1.52.x`
  or `<1.53`. Cargo refuses to resolve until it moves.
- **What to do:** `cargo update -p tokio` (to 1.53.3 or later), or relax the pin. Tokio 1.53 needs Rust 1.71; this
  workspace's `rust-version` stays 1.89, so no toolchain change follows.

**`rustls-pemfile`.** The `tls` feature no longer brings `rustls-pemfile` (RUSTSEC-2025-0134, unmaintained); the node
reads its gateway certificate and key, and its CA and node certificates, through `rustls-pki-types`' PEM parser, which
`rustls` already depends on. The accepted inputs are the same (pinned by `tls::pem_parse_tests`): certificates in order
with other sections skipped, PKCS#8, PKCS#1 and SEC1 keys by label, CRLF line endings, an encrypted key read as no key,
a malformed section an error.

## 83. `[authority]` attaches this node's authority from its declaration; `GossipConfig` gained `authority` (2.40.0, identity-and-lifecycle I0)

A node configured with an `[authority]` table takes its action evaluator, execution authority, provider enforcement
and evidence journal from the unit its `unit` names (`docs/features/declared-authority.md`). Without the table nothing
changes.

- **Who is affected:** a node that sets the table — its doors, which enforced nothing, now refuse what its unit's
  rules do not permit. The start is refused by name without `compliance`, without `[persistence]` (a grant's use
  markers and the epochs live there), with `skew_ms = 0`, with a journal path that cannot be opened, and with an
  evaluator, an execution authority or an evidence journal attached in code beside the table. **An older binary ignores the table
  silently** (configuration tables are tolerant), so upgrade every node before relying on it. A Rust caller that
  builds `GossipConfig` with an exhaustive struct literal: the new field breaks it; `..Default::default()` is
  unaffected.
- **The `governed-call` scaffold:** its `node.toml` now sets `gateway_identity_issuer = "governed-call"` and its
  unit names the treasurer `token:governed-call/treasurer` with a `grant.revoke` rule. A project scaffolded earlier
  keeps the bare `treasurer`, which no gateway principal matches: rename the actor to match your gateway's issuer.
- **What to do:** declare, in this node's unit, every rule its doors should admit — including the issuing rule
  (`grant.issue`, and `grant.revoke` if its issuer revokes) in every unit whose gateway may issue — with each actor as
  the door presents it (`token:<issuer>/<name>` for a named token, `node:<id>` for a node). Do not attach an evaluator
  in code as well: `start()` refuses one source of authority beside another.

## 84. A provider refuses a call whose mandate was revoked after its preflight and before its registration: *authority not established*, `mandate_lapsed_before_run` (2.40.0)

With provider enforcement on, a protected call presented under a mandate (a grant, or any scoped mandate the node's
execution authority verifies) is decided by the provider's preflight, then registered as running work so the
authority's sweep can stop it if the mandate lapses. The registration asks the authority again. Before this release, a
revocation (or an expiry, or a superseding epoch) that landed between the two made that second answer *not
established*, and the call **ran unregistered**: the node already knew the mandate was revoked, and no sweep could stop
the work. Now the call is refused.

- **What a caller sees:** an *authority not established* refusal, the family a revocation refused at the preflight is
  in, so both SDKs classify it the same way whichever side of the preflight the revocation landed (`authorityNotEstablished`
  / `authority_not_established`). On an MCP tool call, a JSON-RPC error with code **`-32031`** and
  `data: {"reason": "authority_not_established", "detail": "mandate_lapsed_before_run", "found": …}`; on a member's
  direct call of another kind or the SDK serve stream, a reply body `{"error": …, "reason": "authority_not_established",
  "data": {…the same…}}`. `detail` names this window; `found` names what the re-assessment found
  (`not established: … revoked`, `refused: …`). The handler does not run.
- **On the record:** the provider's evidence journal holds the preflight's permit (`execution: attempted`) and, for the
  same attempt, an execution record saying nothing ran (`execution: none`). The same record now follows a permit the
  cohort budget then refuses (`at_capacity`). The rule catalogue's outcome `mandate_lapsed_before_run`
  (`provider.enforcement`) is this wire `detail`, under the reason `authority_not_established`.
- **Not built:** two other refusals can follow a permit on the deferred-check path (a check settling a seat claim) and
  still leave the permit's `attempted` alone in the journal — `withdrawn` (the serve loop ended while the check was in
  flight, its task aborted) and the *authority not established* answer to a check whose task panicked. Neither has the
  permit in hand where the refusal is made.
- **Who is affected:** a caller whose mandate is revoked or expires within the moment between a provider's preflight
  and the handler. It used to get the tool's answer; it now gets this refusal. A grant presented this way is spent at
  the provider's door (its use marker was written by the preflight), as for any refusal after the claim. **Under a seat
  claim** (a fleet-consensus counter the evaluator names, post-360 row K2) the preflight's decision and the
  registration are a consensus round apart — the claim settles between them — so the window this refusal closes can be
  that long, and a revocation landing anywhere in it is refused here.
- **Not affected:** a call the policy admitted without an established mandate (none presented, or one the preflight
  found not established and the policy permitted anyway) — it still runs, unregistered, as before. The provider has no
  shadow rung, so there is no observe-only provider whose answer changes.
- **What to do:** treat it as *authority not established*: obtain a current mandate (ask for a new grant) and call
  again. Do not retry with the same mandate.
- **Counted:** `mycelium_provider_mandate_lapsed_total` (feature `metrics`).

## 85. A stem runs only the artifact kinds `[hosts].kinds` declares; `Provisioner` gained `restrict_kinds` (2.40.0, review of #736, defect A)

Before, every stem registered the WASM-component runtime whatever its unit said: `kinds` decided only whether the
blob runtime was added. A stem declaring `kinds = ["blob"]` therefore installed and ran a WASM component whenever a
`[[presence]]` floor or unmet demand named one and its catalogue line passed provenance. `mycelium wire-check` and the
unit-file reference already read such a stem as unable to host components; the stem now agrees with them.

- **Who is affected:** a stem whose `[hosts].kinds` omits `"wasm-component"` (including an empty or absent `kinds`)
  and which nevertheless hosted components. After the upgrade it refuses them. The refusal is reached only where the
  stem would have acted — below a `[[presence]]` floor, or with demand unmet — and is seen there in two ways: a
  `prov.eligible` record refused with reason `kind_not_declared`, when a decision trace is attached (`--trace-dir`);
  and `mycelium_artifact_ineligible_skips_total{reason="kind_not_declared"}` rising, in a build with `metrics`. A stem
  with an empty `kinds` hosts nothing and warns at start. A mesh-sourced stem no longer stages, or re-serves to peers,
  the bytes of a kind it does not declare. Bytes it staged before the upgrade stay under `<placement_root>/stage`,
  which nothing prunes, and are still served to peers: clear that directory once after upgrading a blob-only stem.
- **What to do:** add `"wasm-component"` to `[hosts].kinds` on every stem that is meant to host components; then
  `mycelium wire-check` also counts it as a host for them. Code that builds a `Provisioner` directly is unaffected
  unless it calls the new `Provisioner::restrict_kinds`.

The same release fixes a presence floor that any member could stall with a cheaper bad line (`prov.presence_floor`
rev 3). What it leaves open: a trusted publisher's line naming an artifact this host already hosts for something else
holds the floor at `already_hosted`, as does any member's such line on a host with `accept_unsigned = true`; and a
trusted line whose install always fails is chosen again every round (feeding an install's failure back into the choice
is not built).

## 86. A `mycelium-client://` certificate is refused at the mesh; `sys/client-cert/` and `POST /gateway/identity/client-cert` are new (2.40.0, identity-and-lifecycle I1)

A certificate naming `mycelium-client://{issuer}/{name}` is a **client certificate**. `mycelium tls issue --client
<name> --issuer <issuer>` issues one for a service's key. Both mesh verifiers now refuse one, from a dialling peer and
from a peer that serves it. Before, the fleet CA issued no such certificate, and a CA holder could mint one that a node
admitted as a mesh member. A mesh certificate whose names cannot be read is now refused too, where before it reached
the removal and revocation checks. Node certificates are unaffected, including a pre-row-Q certificate that names no
node.

- **Upgrade every node before issuing any client certificate.** A node running 2.39.0 or earlier reads a
  `mycelium-client://` certificate as a pre-row-Q certificate that names no node, and admits it at the mesh. Until
  the last node is upgraded, a service holding a client key can join the transport through that node.
- **Who is affected:** a token that holds `identity:write` for `POST /gateway/identity/revoke` gains the new door
  `POST /gateway/identity/client-cert` at the upgrade. The scope is an existing one. Reissue narrower tokens first if
  a revoking operator should not also publish client certificates.
- **Serials:** a client certificate's serial must carry its issuance in milliseconds, as `mycelium tls issue
  --client` writes it. One from other PKI tooling (a random 20-byte serial, as `openssl` writes) is refused
  `422 no_readable_issuance` at the door and ignored as a record. Certificates are ordered by the issuing host's
  clock, so a host whose clock runs behind can issue a certificate that orders below the one it replaces; the door
  then refuses it `409 superseded`.
- **The new namespace:** `sys/client-cert/{principal-hex}/{key-hex}` holds a client certificate's DER. An
  un-upgraded node stores and gossips the record and does nothing with it. A node judges a record by the certificate
  it holds, never by its write time. The raw KV routes refuse it `403 protected_key` and name the door.
- **Code:** `GossipAgent` gained `client_key_standing` and `publish_client_cert`, and the crate re-exports
  `issue_client_cert`, `client_identity`, `ClientIdentity`, `ClientKeyStanding` and `CLIENT_CERT_PREFIX` under `tls`.
  All are additions, so nothing breaks.
- **Under `[persistence]`:** a node writes `identity/client-certs.journal` beside `identity/revocations.journal`. A
  journal that cannot be opened refuses the start by name, as the revocation journal does.

Wire **v12** unchanged. What I1 leaves for later (`cs`/`cn`, the SDK clients, client-held grants) is listed on the
[feature page](../features/client-certificates.md).

## 87. A client's own signature on a call: `cs`/`cn` in `params._meta`; an unsigned call from a certificate holder is counted (2.40.0, identity-and-lifecycle I1, second half)

A service holding a client certificate can sign a `tools/call` or an A2A send with its key and send
`params._meta.cs` and `params._meta.cn`. The gateway carries both in the caller envelope, and the provider checks
them at its receive boundary.

- **Who is affected:** nothing changes for a call without `cs`/`cn`. Such a call from a principal whose client
  certificate is on record is counted and still served. It is counted at the `/mcp` `tools/call` door and at both
  `/a2a` doors (`gateway_actions_unsigned` on `/stats`, `mycelium_gateway_actions_unsigned_total{kind}` under
  `metrics`), and again at the provider that runs an `mcp.invoke` or `skill.invoke` (`provider_actions_unsigned`,
  `mycelium_provider_actions_unsigned_total`). The KV routes, the raw RPC routes and `ServiceHandle::gateway_rpc_call`
  count nothing. A later release will refuse an unsigned call; sign calls before then.
- **`_meta.cs` and `_meta.cn` are reserved.** An MCP or A2A client that already sends either key for its own purpose
  is now refused with `-32602` `request_malformed`, because both must parse as a client signature and travel
  together. The LLM doors bind no signature: `/gateway/llm/call` answers `400 client_signature_unbound` and
  `/gateway/llm/stream` an error event of that name, rather than dropping the signature.
- **The arguments' digest is RFC 8785 (JCS)**, in all three languages: ECMAScript's number and string forms, members
  sorted by UTF-16 code units. A signer that hashes another encoding is refused `client_signature_invalid` on any
  float written in exponent form. The mandate and grant `arguments_digest` is unchanged.
- **Large numbers:** a signed call whose arguments hold any number whose magnitude is 2^53 or more, float or not (e.g.
  `6.022e23`), is refused by every signer and by the provider (`client_signature_unsafe_integer`): send it as a string.
  The canonical form cannot bind such a number exactly, and the rule covers floats because JavaScript cannot tell
  `1e16` from `10000000000000000`.
- **Refusal codes:** `client_key_unknown` (no certificate for the key here yet; retry once its record arrives),
  `client_key_superseded` (final), `client_signature_invalid`, `client_signature_unbound`, `client_signature_malformed`,
  and `client_instances_exhausted` (more than 1,024 processes signing under one key inside the window; answered, not
  dropped). A replayed `cn` is dropped without an answer, and is counted (`client_signatures_replayed` on `/stats`).
- **A signed call needs `gateway_identity_issuer` set** on the gateway it goes through. Without it the gateway refuses
  the call with `-32602`, reason `gateway_identity_issuer_unset`.
- **Mixed versions:** an older provider keeps `cs`/`cn` among the envelope's unknown fields and checks nothing, so
  upgrade providers before relying on the check. An older gateway drops `_meta.cs`/`cn` and sends the call unsigned.
- **Code:** `CallerError` gained `ClientSignature` and `ClientReplayed`. It is `#[non_exhaustive]`, and a `_` arm must
  fail closed. `GatewayCaller` gained `client_signed`. `mycelium_core::tls` gained `RESERVED_CLIENT_NAMES`.
- **The publishing door checks its issuer:** `POST /gateway/identity/client-cert` now answers `409
  gateway_identity_issuer_unset` on a gateway without `gateway_identity_issuer`, and `422 issuer_mismatch` for a
  certificate issued for another issuer. Set the issuer on the gateway you publish through. The sealed audit record
  of a publication now names the publishing bearer (`by`) beside the certificate's principal.
- **Reserved name:** `mycelium tls issue --client legacy` is refused, and a certificate naming `legacy` is no client
  identity: `token:{issuer}/legacy` is the legacy `gateway_auth_token`'s principal.
- **Python:** signing needs `pip install 'mycelium-py[sign]'`, which adds `cryptography`.

Wire **v12** unchanged: `cs` and `cn` are payload.

## 88. Grants held by a client principal; `ExecutionAuthority::new`, `with_cohort_budget` and `with_membership_authorities` take a shared issuer set (2.40.0, identity-and-lifecycle I1, second half)

A service with a client certificate on record can now hold a grant. It asks with `POST /gateway/grants/request`
(`mcp:invoke`), the supervisor issues it at the existing door, and the service presents it in `_meta.mandate` with a
possession proof signed by its client key.

- **The `grant/` key names a client in hex.** A grant held by a node is keyed `grant/node:{id}/{request}` as before,
  and an existing record is read unchanged. One held by a client is keyed `grant/{hex(principal)}/{request}`, because
  the principal holds a `/`. A script that reads `grant/` keys and splits on `/` should decode a segment that does not
  start with `node:` as hex.
- **The decision and revocation doors take the principal too.** `POST /gateway/grants/{agent}/{request}` and its
  `/revoke` accept a node principal, a client principal (the pending row's `agent`, percent-encoded as the SDKs send
  it) or a client's hex segment. Nothing changes for a node-held grant.
- **A token holding `mcp:invoke` gains the request door.** Only a principal with a client certificate on record is
  served (`409 not_a_client_holder` otherwise). The door writes a pending request; nothing runs until a supervisor
  issues it. A request for the same tool and arguments while one stands answers that one (`"reused": true`); past 16
  standing requests per principal the door answers `429 too_many_pending` (a soft bound: concurrent requests can pass
  it). A request id written here names its gateway
  (`{hlc}-{node}`), so a script should not assume an id is 16 hex digits. Each request counts in
  `mycelium_grants_requested_total` and is sealed into the audit chain where the build keeps one.
- **An issued grant signs the resource it was evaluated against** as a fourth operation, `bound:resource:{resource}`
  (`Mandate::grant_resource`, `Mandate::grant_operations_on`), node-held grants included. A reader that lists a grant's
  operations sees one more entry, which no call can name. A revocation evaluates that resource — for a client,
  `tool:{tool}@{provider}`, the provider resolved when the request was written — so revoking needs no live provider. A
  grant issued before this, held by a node, keeps evaluating against the agent's node. The revoke door now also
  refuses (`409 unreadable_grant`) an `…/issued` record that no key this node has held signed (a grant issued before a
  `rotate_identity` is still revoked).
- **Code:** `ExecutionAuthority::new`, `GossipAgent::with_cohort_budget` and `GossipAgent::with_membership_authorities`
  take `impl Into<SharedExternalIssuers>`. A caller that passes a `TrustedExternalIssuers` keeps compiling.
  `TrustedExternalIssuers` gained `set_client_key(issuer, issued, key)` (it replaces a held key only with a newer
  issuance), `client_key` and `verify_client`. A clone of a `SharedExternalIssuers` is the same set. An attached
  execution authority's set is fed each client principal's current key. A client key verifies a grant holder's
  possession proof and nothing else: `verify_signed_by` reads configured keys only, so no mandate, checkpoint, cohort
  declaration, head, record or removal verifies under one.
- **The digest a grant binds** is still the mandate `arguments_digest`, which differs across languages for floats in
  exponent form. That defect is open as `identity-and-lifecycle.md` §9 O1.

Wire **v12** unchanged.

## 89. The SDKs sign as a service and present its own grants (2.40.0, identity-and-lifecycle I1, the SDK half)

Everything here is additive: no existing call changes what it sends unless it is given a signer.

- **New:** `McpClient` in both SDKs, a `tools/call` client for `/mcp` (`call_tool` / `callTool`, `list_tools` /
  `listTools`), with the grant verbs `request_grant` / `requestGrant`, `grant_status` / `grantStatus` and
  `wait_for_grant` / `waitForGrant`. Errors: `McpError` (a subclass of `A2aError`), `ActionRefusedError` for the
  evaluator's three refusals, `GrantNotIssuedError` for a request that ended without a grant.
- **A `signer` option** on `A2aClient` (Python `signer=`, TypeScript `{ signer }`) and `McpClient`: every call is then
  signed (`params._meta.cs`/`cn`). Its principal must be the one the bearer authenticates as, or the provider refuses
  the call.
- **The possession proof:** `ClientSigner.prove_possession` / `provePossession` and the functions under it
  (`mandate_canonical_bytes`, `mandate_digest`, `possession_message`; `mandateCanonicalBytes`, `mandateDigest`,
  `possessionMessage`). The SDK READMEs and `mandate_request_bytes`' docs no longer say the SDK does not sign.
- **TypeScript's two digests.** `argumentsDigest` is the RFC 8785 (JCS) digest a client signature binds; a possession
  proof binds the gateway's mandate digest, the new `mandateArgumentsDigest` (members by UTF-8 bytes, `undefined`
  members dropped as `JSON.stringify` drops them). Code that built a possession proof with `argumentsDigest` and
  `mandateRequestBytes` is refused for arguments with a key outside the Basic Multilingual Plane beside one in
  U+E000–U+FFFF; use `mandateArgumentsDigest` or `provePossession`. Python's `arguments_digest` was already the
  gateway's form.
- **TypeScript's `argumentsDigest` drops what the body drops.** An `undefined`, function or symbol member is left out
  (`null` inside an array) and `toJSON` is honoured, as `JSON.stringify` sends them. Before, `{gone: undefined}` was
  written into the signed digest but not the body, so the call was refused `client_signature_invalid`. A digest of
  arguments holding no such member is unchanged.
- **`wait_for_grant` / `waitForGrant`** bound each read by the time left, and end within their timeout.
- **Internal:** Python's `_task_params` and TypeScript's `@internal taskParams` take an optional signer last.
- **The digest a grant binds** is the gateway's mandate `arguments_digest`, which differs across languages for floats
  in exponent form (§88, `identity-and-lifecycle.md` §9 O1): send such a number as a string.

Wire **v12** unchanged; no Rust API change.


## 90. `mycelium-effects` depends on `rusqlite` 0.41 (2.40.0, RUSTSEC-2026-0459)

`rusqlite` 0.32.1 → **0.41.0**, which brings `libsqlite3-sys` 0.30.1 → **0.39.1** and the bundled SQLite 3.46.0 →
**3.54.1**, for RUSTSEC-2026-0459 (CVE-2026-119375). `rusqlite` is part of `mycelium-effects`' public API — a
`Handler` takes a `&rusqlite::Transaction<'_>` and `SqliteDestination::open` and `committed_count` return a
`rusqlite::Result` — so:

- **A crate that writes a `Handler`, or names a `rusqlite` type it gets from this crate, needs `rusqlite = "0.41"`
  itself.** A handler written against 0.32's `Transaction` does not type-check against 0.41's. The calls a handler
  makes (`execute`, `execute_batch`, `query_row`, `params!`) are unchanged across the two in this crate's own use.
- **Only one `libsqlite3-sys` may be in a build** (it declares `links = "sqlite3"`). A tree that also pulls an older
  `libsqlite3-sys` — through another `rusqlite`, `sqlx`'s SQLite driver or `diesel` — fails to resolve until that
  dependency moves to `libsqlite3-sys` 0.39 too.
- **`rusqlite` 0.41 declares Rust 1.89**, the workspace's `rust-version` already.
- **A database file is unchanged**: SQLite's file format is stable, and a destination written by 3.46.0 opens under
  3.54.1.

Wire **v12** unchanged; no other API change.

## 91. The gateway checks a client's signature before it spends a grant (2.40.0, identity-and-lifecycle I1, PR 4)

A call carrying `cs`/`cn` is now checked at the gateway's door as well as at the provider. At `/mcp`, `tasks/send` and
`tasks/sendSubscribe` the gateway verifies the signature over the call's binding and the key's standing **before** its
preflight.

- **A refused signature is answered by the gateway.** `/mcp` and `tasks/send` answer JSON-RPC `-32602` with
  `data.reason` set to `client_signature_invalid`, `client_key_unknown`, `client_key_superseded`,
  `client_signature_unsafe_integer` or `client_signature_malformed`. A stream answers a failed task naming the reason.
  Before, the provider refused, after the gateway had dispatched. A client that branched on the provider's answer
  reads the same reason in `data.reason`.
- **A grant presented on such a call is no longer spent.** The preflight that claims a grant's use does not run.
- **`cn` is still the provider's.** The gateway does not keep a replay window: a replayed `cn` passes the door and is
  dropped at the provider, as before. The door does check the issue time on the provider's window and answers `stale`.
- **At `/mcp`, a grant the provider refused before running is given back.** When the provider's tool serve loop
  answers `client_key_*`, `client_signature_*`, `stale` or `unknown_signer` (`-32022`), the gateway tombstones the grant's
  `…/used/{door}` marker and releases its claim, so the same grant admits a retry. Before, the retry was refused as
  already used. A bridged MCP server's reply in that shape is now rewritten into a tool error (`-32000`). The A2A doors
  and an embedder's `gateway_record_execution` give nothing back.
- **The client signature binds the whole resource.** The signed message carried the resource up to its first `@`; it
  now carries the bare resource whole, in Rust, Python and TypeScript (the cs vector is regenerated, with a case for a
  name holding `@`). A signer that passed a resource with the provider appended (`tool:x@node`) must pass the bare one,
  as `door_binding_mcp`, `mcp_binding` and `mcpBinding` return it. I1 was first released in 2.40.0, so no deployed signer was affected.
- **The provider's refusal carries its reason.** A tool's caller-context refusal (`-32022`) now has `data.reason`. At
  `/a2a` a provider's refusal is a JSON-RPC error (`-32003`, `data.reason`) on `tasks/send` and a failed task on a
  stream. Before, both answered a `completed` task with the refusal as its artifact. The evidence journal now records
  `failed` for it, where it recorded `completed`.
- **A gateway built with `tls` but started without `[tls]`** refuses a signed call as `client_signature_unverifiable`,
  where it answered `client_key_unknown`.
- **A tool or skill whose name holds `@`** now binds at the provider. The claim is read up to its last `@`; it was
  refused as `client_signature_unbound`.
- **A2A reads only the node's refusal bodies:** `rpc_rx`'s caller-context refusal and the provider-enforcement refusal.
  A skill's output that merely has `error` and `reason` stays its output.

Wire **v12** unchanged; no API change.

## 92. The published stem is built with `compliance`; `gateway_a2a` serves A2A from configuration; `GossipConfig` gained `gateway_a2a` (2.40.0)

Two changes to the published binaries, both additive.

- **The stem.** `mycelium-wasm-host` gains a `compliance` feature that turns on mycelium's (and so its `gateway` and
  `tls`), and the published `mycelium-stem` is built with `stem,gateway,llm,object_store,compliance`. A stem
  configuration with `gateway_named_tokens`, `gateway_scoped_tokens`, `[oidc]` or `[authority]` now starts, where a
  2.39.0 stem refused each by name; `[authority]` is attached by `start()` as on the `mycelium` binary. A stem whose only
  credential is `gateway_auth_token` behaves as before (that token holds every scope); the scope table is new, so a
  scoped or named token now gets only its scopes on the stem's routes (`artifact:publish` for
  `POST /gateway/artifacts/publish`). A stem built from source without `compliance` behaves as before.
  - **`tls` comes with it.** mycelium's `compliance` implies `tls`, so the published stem now takes `[tls]` and
    `[gateway_tls]` — it can join an mTLS fleet, where a 2.39.0 stem refused both tables at start.
  - **An open stem gateway narrows what it grants.** With no credential model, the gateway admits an anonymous request
    as before, but the authority it records and carries for it (`ResolvedPrincipal`, the caller context a provider
    receives) is the route's scope under `compliance`, where it was everything (`*`) without it
    (`http/authz.rs` `open_gateway_scopes`). A provider or evaluator that reads the caller's scopes now sees only the
    route's; configure a credential where something downstream needs more.
  - **`GOSSIP_GATEWAY_A2A=1` in a shared environment stops the stem.** The published stem has no `a2a`, so a
    `gateway_a2a` it reads from the environment (or its file) refuses its start by name. Set the variable on the
    `mycelium` node's environment only, not in one an image or a compose file shares with the stem.
- **The node.** `gateway_a2a = true` (or `GOSSIP_GATEWAY_A2A=1`) makes `start()` mount the AgentCard and `/a2a`, as
  `with_a2a()` does. Off by default, so no node serves anything new unless it sets it. Refused by `validate()` without
  an `http_port`, and by `start()` in a build without `a2a` (`InvalidField { field: "gateway_a2a" }`); the
  environment value is strict (`1/true/TRUE/yes`, `0/false/FALSE/no`). `/a2a` admits an anonymous caller — a token
  does not gate it — so set `[authority]` with rules that deny anonymous principals, or the node warns at start and
  `a2a.admission` reads `not_configured` (`secure-single-domain` then refuses it). **An older binary ignores the key
  silently**, as `GossipConfig`'s other keys are read: check `curl http://<gateway>/.well-known/agent-card.json` after
  rolling it out.
- **`with_a2a()` mounts once.** A second call, or a call beside `gateway_a2a`, now mounts nothing more; before, a
  second call panicked on overlapping routes.
- **Compiler:** `GossipConfig` gained a public field, so an exhaustive struct literal breaks; `..Default::default()`
  is unaffected.

Wire **v12** unchanged.

## 93. A mandate's arguments digest is RFC 8785, with a one-release window (2.40.0, identity-and-lifecycle I3, §9 O1)

§92 is #749's. The digest a grant binds (`bound:args:`) and a possession proof covers is now RFC 8785 (JCS) in Rust,
Python and TypeScript. It was each language's own JSON encoding, which disagreed on floats in exponent form, so an
honest Python or TypeScript holder could be refused.

- **What changed:**
  - `arguments_digest` (Rust, Python) and `mandateArgumentsDigest` (TypeScript) compute the RFC 8785 digest. It is the
    same digest a client signature binds.
  - The preflight's evidence records it (`arguments_digest`).
  - A grant requested after the upgrade binds it.
  - Rust now writes a number's digits as ECMAScript does, a tie going to the even digit: `1000000000000000.25` is
    `…000.2`, where Rust wrote `…000.3` and Python and TypeScript `…000.2`. This also changes the canonical form a
    client signature (`cs`) covers, for those numbers only: a Rust signer's `cs` over such a number verified at a
    Python or TypeScript peer only after this change, and an un-upgraded Rust verifier refuses an upgraded signer's.
- **The window, one release:** the older form (`serde_json`'s encoding, now `legacy_arguments_digest`) is still
  honoured, so a grant issued, a proof made or a request asked before the upgrade keeps working.
  - A grant may be bound to either form and its proof made over either, in any pairing. Both digests are computed
    from the call's own arguments, so either binds exactly them.
  - A standing request recorded with the older form is reused by the request door and by the agent's wait, so asking
    again does not write a second request.
  - A pre-I3 grant now also admits the integer/float twin of its arguments. RFC 8785 writes `5` and `5.0` the same
    (`5`), and so does `serde_json` for an integer. So the RFC 8785 digest of `{"n":5.0}` equals the older digest of
    `{"n":5}`, and a grant bound to the latter admits the former. Under RFC 8785 the twin is the same call anyway, so
    this matters only to a tool that tells `5` from `5.0`.
  - Each match is counted at the point that assessed it. `GET /stats` has three counters:
    - `legacy_digest_matches`, for this gateway's doors;
    - `provider_legacy_digest_matches`, for this node as a provider;
    - `agent_legacy_digest_matches`, for this node's agent verifying a grant its own wait read.

    With `metrics` there is also `mycelium_legacy_digest_matches_total{point="gateway"|"provider"|"agent"}`. A call
    assessed at more than one point counts once at each. The agent's point is there because a node-held grant goes to
    its provider directly, and a provider without `with_provider_enforcement` never assesses it. Without that point,
    such a grant could run while both other counters stayed at zero.
  - The counters are in memory and start from zero when a node restarts. The evidence record's `checked` names every
    match at a gateway door or a provider (`action_evaluator::LEGACY_DIGEST_CHECKED`), and it is the durable record.
    Read the journal to find a match from before a restart. The agent's wait writes no evidence record, so its matches
    are on its counter only.
  - Watch the counters fall to zero. The release after refuses the older form (the identity plan's §9 O5).
  - A grant is short-lived (at most an hour), so re-issue any older grant that still stands.
- **Upgrade order: verifiers before binders.**
  - Verifiers first: every gateway and every provider, meaning any node that assesses a presented mandate.
  - Binders after: the agents and SDK clients that ask for grants and make possession proofs.
  - Why this order: an un-upgraded verifier computes only the older digest. Where the two forms differ (non-ASCII
    keys outside the Basic Multilingual Plane, some floats), it refuses an upgraded binder's grant or proof as
    `BoundToOtherArguments` or as a possession mismatch. Where the forms agree, which is most arguments, nothing
    changes in either order.
  - An upgraded verifier accepts both forms, so with the verifiers upgraded first, no honest call is refused.
- **Large numbers are refused where a mandate binds them, deliberately** (the maintainer's decision, 2026-11-09). This
  departs from plain RFC 8785, which serialises any finite double (`1e21` as `1e+21`): the digest refuses such a number
  rather than bind a value that a reader may hold as a different integer. Any number of magnitude 2^53 or more, integer
  or not (`1e21` included), is refused:
  - by the request door, `400 unsafe_integer`;
  - by the agent's grant wait, `GrantRefused`;
  - at the gateway and the provider, `MandateRefusal::UnsafeInteger`, a new variant (the enum is `#[non_exhaustive]`).

  The SDKs' digest functions raise. Send such a number as a string. Each door names the refusal its own way:
  `unsafe_integer` is the request door's code (`POST /gateway/grants/request`) and appears nowhere else.
- **Evidence for a call without a mandate:** such a call is not refused for a large number. Its evidence record's
  `arguments_digest` is now the RFC 8785 digest, with two consequences:
  - For a number of magnitude 2^53 or more, it identifies the arguments only up to the nearest double.
  - Where the two forms differ, it is not the digest a pre-upgrade record holds for the same arguments, so an
    exporter joining records across the upgrade by digest does not match them.
  
  The older form is not recorded beside it.
- **Code:**
  - `ExecutionAuthority::assess_arguments`, `legacy_digest_matches`, `legacy_digest_matches_at_provider`,
    `legacy_digest_matches_at_agent`, `legacy_arguments_digest`, `DigestForm` and `MandateBinding::legacy_digest` are
    new. `MandateBinding` is `#[non_exhaustive]`.
  - `assess` takes one digest and is unchanged.
  - `MandateRefusal` gained `UnsafeInteger`.
  - The possession vector's `mandate_digest_cases` are now `legacy_digest_cases`, beside new `digest_cases`,
    `unsafe_cases` and a `float_grant`. Both vectors gained a tie case, and `tests/fixtures/cs/es_numbers.json` holds
    606 doubles as ECMAScript writes them.
  - `ryu` (then in the tree through `serde_json`) is now a direct dependency. *Corrected 2026-12-07:* serde_json
    1.0.157 writes its numbers with `zmij`, not `ryu` (§201); `ryu` stays in the tree through `serde_urlencoded`.

Wire **v12** unchanged.

## 94. `gateway_a2a_default_skill` names the skill a message without one reaches; `GossipConfig` gained `gateway_a2a_default_skill` (2.40.0)

`gateway_a2a_default_skill = "ns/name"` (or `GOSSIP_GATEWAY_A2A_DEFAULT_SKILL=ns/name`) is what
`with_a2a_default_skill(ns, name)` is in code: an `/a2a` message that names no `metadata.skillId` — what an unmodified
`a2a-sdk` client sends — reaches that skill, where a node served by `gateway_a2a` refused it `-32602`. A message that
names a skill still reaches that skill, and the AgentCard's description states the default. Unset by default, so no
node changes behaviour unless it sets it. The default is a name, not a grant: the call runs the same doors as a named
skill (the evaluator, mandates, evidence).

- **Refused by name at start** (`InvalidField { field: "gateway_a2a_default_skill" }`, from `preflight`, so `mycelium
  doctor` reports it too): where `/a2a` is not served — neither `gateway_a2a = true` nor `with_a2a()` — since it would
  be accepted and reach nothing; a value whose `ns` or `name` is not one key segment (empty, holding a `/`, or the
  reserved `locality/self` — `capability_name_problem`) or has leading or trailing whitespace (a file value is not
  trimmed: `"depot/dispatch "` would start and then match no skill) — the rule `with_a2a_default_skill` applies; a different default
  already set in code by `with_a2a_default_skill` (the same one is accepted — one default per node, and the code's
  would otherwise silently win); and any value in a build without `a2a`. The published `mycelium-stem` is built without
  `a2a` by decision, so it refuses the key: keep `GOSSIP_GATEWAY_A2A_DEFAULT_SKILL`, like `GOSSIP_GATEWAY_A2A`, out of
  an environment the stem shares.
- **The environment value** is trimmed, and a blank one is refused rather than read as unset.
- **`with_a2a_default_skill` refuses one more name:** a `namespace` or `name` with leading or trailing whitespace is
  now ignored with a warning, as its other bad names are (before, it was set and then matched no skill). A second call
  is still ignored with a warning.
- **An older binary ignores the key silently**: after rolling it out, check that
  `curl http://<gateway>/.well-known/agent-card.json` describes the default (`… goes to ns/name`).
- **Compiler:** `GossipConfig` gained a public field, so an exhaustive struct literal breaks; `..Default::default()`
  is unaffected.

## 95. Grant decisions may be signed and relayed under `grant:relay`; an unsigned decision is counted (2.40.0, identity-and-lifecycle I3, PR 2)

§94 is #751's. A supervisor holding a client certificate can sign its answer to a grant request, and the node records
the signer as the decision's actor. A client carrying a signed decision needs only the new `grant:relay` scope.

- **What changed:**
  - `POST /gateway/grants/{agent}/{request}` and `.../revoke` admit `grant:issue` on the bearer **or** `grant:relay`.
    A token holding neither is refused `403 insufficient scope`, whose body now also names `or_scope`.
  - A body may carry `signed`. When it does, the decider is the actor: the evaluator decides with it, and the evidence
    record's `subject` names it, and its new `signed_decision` field keeps the signed body, the terms and
    `relayed_by`. The grant's `purpose` names the decider and the relay. A refusal's or revocation's record gains
    `signed` (the body) and `relayed_by`.
  - One decision per request at a time on a node: a concurrent copy is answered `409 decision_in_flight`, then
    `already_answered` or `already_revoked`. Before this, concurrent copies of one decision were each answered.
    An issue that would write a checkpoint below one already written is refused `409 already_revoked` before it
    offers or writes any checkpoint, and its `Decided` record is followed by a `None` execution: nothing ran. Every
    other return after a permitted decision records an execution too.
  - A signed decision is fresh for `CALLER_CONTEXT_MAX_AGE_MS` (300 s) plus `max_clock_drift_ms` into the past, and
    `max_clock_drift_ms` into the future: 600 s and 300 s at the default drift.
  - New refusals: `403 not_the_decider`, `403 decision_retargeted`, `409 not_addressed_here`, `403 stale`,
    `403 decider_lacks_scope`, `403 decision_unsigned`, `400 decision_signature_malformed`, `403 decision_unverifiable`,
    `409 gateway_identity_issuer_unset` and `409 decision_in_flight`.
  - `AeEvidence` gained `signed_decision` (`#[non_exhaustive]`, so only a struct literal elsewhere would break).
- **Unsigned decisions, counted now and refused later:** an unsigned body under `grant:issue` is still decided as the
  bearer's own. It is counted once answered (issued, refused or revoked) on `GET /stats` as
  `grant_decisions_unsigned`, and as `mycelium_gateway_decisions_unsigned_total{decision}`.
  - Watch the counter, and give each supervisor a client certificate (`mycelium tls issue --client`) and a signing
    SDK (`signer=` / `{ signer }`) before the refusal release.
  - The refusal is tracked as the identity plan's §9 O6.
- **Who may decide:** a signed decision's decider must hold `grant:issue` at the node it is addressed to, as a named
  token (`gateway_named_tokens`) of that gateway's issuer. A decider known only through OIDC or a positional token
  cannot sign a decision here.
- **Rolling upgrades:** an un-upgraded gateway refuses `grant:relay` at the route (`insufficient scope`), so a relay
  admits nothing there. A signed body sent with a `grant:issue` bearer to an un-upgraded gateway has its `signed` field
  ignored, and is decided as the bearer's. Upgrade the gateways before supervisors start relaying.
- **Code:**
  - `SignedDecision`, `grant_decision_message`, `sign_grant_decision`, `GRANT_DECISION_TAG` and
    `ClientSigner::sign_grant_decision` are new.
  - Python: `grant_decision_message` and `ClientSigner.sign_grant_decision`, plus `signer=` / `node=` on
    `grant_decide` and `grant_revoke`.
  - TypeScript: `grantDecisionMessage`, `ClientSigner.signGrantDecision` and the `SignedDecision` type, plus
    `{ signer, node }` on `grantDecide` and `grantRevoke`.
  - `tests/fixtures/decision/vector.json` pins the message.

Wire **v12** unchanged.

## 96. A provider can verify an OIDC user's exchanged token; one that does refuses an `oidc:` action without it (2.40.0, identity-and-lifecycle I5, PR 1)

A provider verifies an OIDC user's token itself when its `[oidc]` table sets `exchange_audience`. The token is
exchanged by the gateway at the IdP (RFC 8693) and bound to the gateway's node key (DPoP). This section is the
provider's half; the gateway's exchange, in the same release, is §97.

- **What changed:**
  - `[oidc]` gained `exchange_audience`, `exchange_client_id` and `exchange_max_lifetime_secs`. **`OidcConfig` now
    implements `Default`**, so a literal that names every field breaks once; write
    `OidcConfig { issuer, audience, group_scopes, ..Default::default() }` and later fields will not break it (*since
    §109, 2.41.0: `OidcConfig::default()` plus assignment — the literal is refused*). The
    defaults are a TOML table's: `group_claim = "groups"`, no group scopes, discovery for the JWKS, no exchange.
  - **The trigger is `exchange_audience`.** An `[oidc]` table without it is unchanged, and so is a node without one.
  - With it, `validate()` refuses a missing `exchange_client_id` (`oidc_exchange_client_unset`), a lifetime outside
    `1..=3600`, a node without `[tls]` (`oidc_exchange_needs_tls`: the token is bound to the node key that signs the
    envelope) and an `exchange_audience` equal to `audience` (`oidc_exchange_audience_is_gateway_audience`: a user's
    own gateway-audience token, forwarded unexchanged, would pass the audience check).
  - A node that is both gateway and provider has **one** OIDC verifier: the gateway validates bearers with the keys
    the provider fetched at start, and fetches nothing of its own.
  - A gateway bearer's `exp` is now read against the node's clock seam, with the same 60 s leeway, rather than inside
    `jsonwebtoken`. An exchanged token's `iat`, `nbf` and `exp` are read at the instant its replay window prunes at,
    under the leeway of `max_clock_drift_ms`.
  - The caller envelope gained two optional fields, `ot` (the exchanged token) and `so` (the gateway's signature over
    it). A provider that predates them keeps them in its unknown fields and reads nothing.
  - A verifying provider refuses an envelope's `ot` by name at each check, and refuses an `oidc:` principal's action
    without one (`ot_required`). The feature page lists every refusal.
  - **A build without `compliance` refuses any call carrying an `ot`** (`not_in_build`) rather than run it
    unverified. Before this release no envelope carried one.
- **A verifying provider needs exchanging gateways** (§97). A provider that sets `exchange_audience` refuses every
  `oidc:` action that arrives without an `ot`, so set it only once every gateway that calls it for OIDC users runs
  2.40.0 or later and has its exchange settings. (No gateway before 2.40.0 sends an `ot`.)
- **The actions** are the protected kinds (`mcp.invoke`, `skill.invoke`, `llm.invoke`, `protected_rpc_kinds`), the
  companions' write kinds, and a hosted capability's invoke (`cap.invoke/{namespace}/{name}`, which runs code). The
  artifact kinds and `reason.blob.fetch` are not.
- **An older binary ignores `exchange_audience` silently**, because `OidcConfig` accepts unknown keys. A provider
  configured to verify before it is upgraded enforces nothing.
- **The replay window is in memory** and is empty after a restart. It is one window per provider, keyed by the
  token's `(iss, jti)` whichever gateway carries it. It holds at most 262 144 token ids, 65 536 of them per gateway
  and 16 384 per principal, and refuses past any bound (`ot_provider_window_full`, `ot_window_full`,
  `ot_principal_window_full`). That is a ceiling of about 109 OIDC calls a second per gateway, 436 per provider and
  27 per principal (counted across every gateway it calls through), at the default lifetime and drift. A gateway that
  leaves frees its share as its entries expire. **Four gateways at their share fill the provider's window**, and every
  other gateway's OIDC users are then refused `ot_provider_window_full` until entries expire; the gateways' rate limits
  are the bound against that.
- **Code:**
  - `CallerError` gained `ExchangedToken(&'static str)` (it is `#[non_exhaustive]`).
  - `GatewayCaller` gained a `pub(crate)` field.

Wire **v12** unchanged.

## 97. A gateway exchanges an OIDC user's token for every action it dispatches (2.40.0, identity-and-lifecycle I5, PR 2)

A node whose `[oidc]` table sets `exchange_token_endpoint` exchanges the user's own bearer at the IdP (RFC 8693) under
its client credential, with a DPoP proof under its node key, and carries the exchanged token to the provider (§96). It
does so only for an **action** — the kinds a verifying provider requires an `ot` for — at `/mcp` and `/a2a`, and makes
no exchange for any other call, nor for a principal that is not `oidc:`.

- **What changed:**
  - `[oidc]` gained `exchange_token_endpoint` and `exchange_client_secret_env` (default
    `MYCELIUM_OIDC_EXCHANGE_SECRET`). `OidcConfig { …, ..Default::default() }` is unaffected (since §109, 2.41.0,
    build it with `OidcConfig::default()` plus assignment).
  - **A node exchanges iff `exchange_token_endpoint` is set, and verifies iff `exchange_audience` is set** (the
    maintainer's decision, 2026-11-11). Whether it runs an HTTP port decides neither. A verifying node without the
    endpoint — a provider with only `/health` or `/metrics`, or a gateway that also provides — starts as under §96, with
    no secret; such a gateway's OIDC users' actions toward a verifying provider are refused there `ot_required`.
  - **With the endpoint set, the start is refused by name** when the audience is unset (`oidc_exchange_audience_unset`),
    the client unset (`oidc_exchange_client_unset`), the endpoint is neither https nor a loopback host
    (`oidc_exchange_endpoint_insecure`), the secret's variable is unset or empty (`oidc_exchange_secret_unset`), or the
    egress allow-list does not permit the endpoint. Under `gateway_caller_profile = legacy` the settings are inert and
    not demanded; the start warns.
  - **An exchange that yields no token refuses the call**, and nothing runs: `oidc_exchange_unreachable` (no answer, or
    a redirect, which is never followed), `oidc_exchange_refused`, `oidc_exchange_too_large` (past 64 KiB),
    `oidc_exchange_malformed`, `oidc_exchange_no_subject_token`, `oidc_exchange_no_identity` (JSON-RPC `-32024`; HTTP
    502 at the raw route). A grant's use the door claimed is given back, as it now is for the gateway's other refusals
    before sending (`caller_context_too_large`, `provider_without_caller_context`). An IdP outage therefore stops OIDC
    users' actions through that gateway; their reads continue.
  - Each action is one exchange: one IdP round trip per call, within a 10 s deadline.
  - §96's start-time warning is gone.
  - `mycelium doctor` reports `id.oidc_exchange` (this node exchanges) and `id.oidc_exchanged_token` (it verifies).
  - Discovery documents and JWKS bodies past 1 MiB are a failed fetch.
- **Traps:**
  - **"Action" is read per node.** A kind a provider lists in `protected_rpc_kinds` and its gateway does not is not
    exchanged for, and is refused `ot_required`. List a protected kind on every node that dispatches or serves it.
  - **A provider built without `compliance` refuses any `ot`** (`not_in_build`, §96). During a rolling upgrade, an
    exchanging gateway's actions to such a provider are refused, where before they ran; upgrade the providers, or set
    the endpoint only once they run a `compliance` build.
- **Code:** `GatewayDispatchError` gained `Exchange(&'static str)` (it is `#[non_exhaustive]`).
- **Clients do not change.** The SDKs send the same bearer.

Wire **v12** unchanged.

## 98. The reference evaluator decides the value rules it used to leave `Indeterminate`; a prohibition naming a value no longer refuses a differing one (2.40.0, identity-and-lifecycle I0, #733)

`ReferenceEvaluator` now names every `requires_values` key of its rules in `security_relevant_arguments`. An enforcement
point lifts exactly those arguments into the action envelope. Before, the trait's default selected none, so at every
live door — `/mcp`, `/a2a`, the provider's enforcement and `[authority]` (§83) — a rule that tests a value read
*argument value not available* and decided `Indeterminate`. That failed closed, and the rule never permitted.

- **What changed:**
  - **An allowance with `requires_values` now permits** when the caller's top-level `arguments` carry the values it
    names. Before, it never did at a live door.
  - **A prohibition naming a value decides on it.** If the value is present and equal, the call is denied: a
    definite `Deny` where a live door recorded `Indeterminate` before (refused either way, but the evidence record's
    verdict changes). If it is absent, the value is not established and the call decides `Indeterminate`, failing closed (as
    before). If it is **present and different** — `"Capital"` against a prohibited `"capital"`, `over_ceiling = false`
    against `over_ceiling = true` — the prohibition **does not apply** and the allowances decide. Before, every request
    the prohibition's actor, operation and resource selected was `Indeterminate`, whatever its value.
- **Who is affected:** a deployment whose reference-evaluator rules (built in code, or from a unit's `[[rule]]`s under
  `[authority]`) carry `requires_values`, and that relied — knowingly or not — on such a rule never permitting, or on a
  value-naming prohibition refusing every request it selected. An evaluator other than `ReferenceEvaluator` (the
  Cedar adapter, your own) is unaffected unless it relied on the default selection. A caller that builds an
  `ActionEnvelope` itself and calls `evaluate` directly saw the values already and is unaffected.
- **What to check before upgrading:**
  - List every rule with `requires_values`. For each **allowance**, confirm you want it to permit when its values
    match — it now will.
  - For each **prohibition** on a value, decide what a *different* value should do. If any value other than an
    allowed one must be refused, express that as an allowance on the allowed values (a request no allowance matches
    is not established — `Indeterminate`, refused at the door), not as a prohibition on one value.
  - **A rule is only as strong as the argument it names.** The values are the caller's own top-level `arguments`.
    A rule on a value the effect itself uses (a ledger's amount) holds; a prohibition on a flag the caller asserts
    (`over_ceiling`) holds nothing unless the caller cannot set it.
  - In the evidence journal, decisions recorded `Indeterminate` for *argument value not available* on these rules
    before the upgrade are the ones that now decide; compare a sample after upgrading.
- **Code:** no signature changed; `ReferenceEvaluator` implements `ActionEvaluator::security_relevant_arguments`
  (`src/agent/action_evaluator.rs`). Tests: `a_prohibition_whose_value_is_present_and_equal_denies`,
  `a_prohibition_whose_value_is_absent_is_indeterminate`,
  `a_prohibition_whose_value_is_present_and_different_does_not_apply`, and
  `the_gateway_door_decides_by_this_units_rules_and_records_each_decision`.

Wire **v12** unchanged.

## 99. The raw KV routes read application keys only; the listing leaves ten namespaces' names out (2.41.0, the kv:read decision of 2026-11-12)

§19 closed the raw KV **write** routes to every namespace the substrate or a companion owns. The **read** routes
stayed open: a token holding only `kv:read` read a grant record without `grant:read`, the audit chain without
`audit:read`, a mailbox entry, a client certificate's record and every other owned key, and `GET
/gateway/overlay/consistent/get` did the same under `consensus:read` through its raw-key fallback. Every release
from 2.27.0 is affected. The read routes now follow the same table as the write routes (`OWNED_KV_PREFIXES`,
`src/agent/http/authz.rs`).

- **What changed:**
  - **`GET /gateway/kv?key=K`** answers **403** `protected_key` for a key in an owned namespace, whatever the token's
    scopes (`"*"` included) and whether or not the key exists. The `message` names the route that reads the namespace
    where it has one. An application key — `ckpt/`, `ckptw/`, `strands/`, `manifest/`, `schemas/`, `ui/`,
    `agent/{node}/provision/…`, and every key outside the table — is read as before.
  - **`GET /gateway/overlay/consistent/get?key=K`** answers the same 403 for an owned key.
  - **`GET /gateway/kv/keys`** leaves out the key **names** of ten namespaces: `grant/`, `mailbox/`, `audit/`,
    `sys/audit/`, `sys/audit-checkpoint/`, `sys/client-cert/`, `mandate/`, `rights/`, `sched/` and `call/` (§100).   An unprefixed listing, or a prefix that spans one of
    them (`sys/`), omits them; a `prefix` inside one of them (`grant/`, `sys/audit/n1`) is **403** `protected_key`.
    Every other owned namespace's names are still listed — `grp/`, `sys/identity`, `sys/caller-context/`, `cap/`,
    `skills/`, `consensus/` and the rest — so the Ops Console's panels and a readiness probe on a prefix keep
    working (§101 adds the names of a component's log streams, under `log/` and `clog/`, to what is left out).
    Names only: the values of those keys are refused as above. The ten are the namespaces whose key
    names are themselves the record: a grant's agent and request, a mailbox's recipient, the audit chain's length
    and its checkpoints' positions, a certificate's principal, a mandate's or a right's holder, a gateway
    client's principal in `sched/{id}~{principal}/…`, and a call's gateway and term in `call/{gateway}/{term}/…`. **A limit:** `/stats` is public and its `store_entries` is
    the count of every live key, hidden ones included, so a watcher can still see that *some* record was added — and,
    since §188, its `store_tombstones` that some record was deleted.
  - **Three reads moved to routes of their own.** A schedule's last run: `GET /gateway/schedules/last?id=ID`
    (`schedule:run`), which answers the caller's own schedule's entries. The topology overrides in force: the
    `topology_overrides` array on `GET /gateway/govern` (`govern:read`). The `skillrunner` dashboard's invocation
    panel reads `GET /gateway/audit` (`audit:read`) in a `compliance` build, and without `compliance` the
    binary's own `GET /gateway/skillrunner/invocations`, which reads its unsigned `audit/` trail in process.
  - **What the two new reads are worth.** `sched/{id}/last/{node}` and `sys/topology-override/{group}` are unsigned
    records any admitted member can write or tombstone
    ([owner-signed records](../wiki/dev/owner-signed-records.md)), and both routes report them as the schedule loop
    and the consensus gate read them: what the node will act on, not proof that a slot ran or that an operator set
    an override through the audited route. `schedules/last` returns every parsable entry — it does not apply the
    loop's rules, which count only entries under the declaration's period and phase and leave out any more than
    64 slots ahead of the node's clock (`MAX_AHEAD_SLOTS`).
- **Will the compiler tell me?** No — it is an HTTP status. The SDKs raise it typed, as they do for writes:
  `ProtectedKeyError` from `get`, `consistent_get` / `consistentGet`, `scan_prefix` / `scanPrefix`, and from `keys`
  for a prefix inside a hidden namespace (`mycelium-py` 0.2.16, where it is still the `httpx.HTTPStatusError` these
  verbs raised; `mycelium-ts` 0.2.10, where these verbs threw a plain `Error` naming the status). `scan_prefix` over
  a listed owned namespace (`cap/`) raises on the first value.
- **Who is affected:** a client, script or dashboard that reads an owned namespace through `/gateway/kv` — a value,
  or the names of one of the ten. A client that reads its own keys is not.
- **Migration.** Read through the route that owns the namespace:

  | Namespace | Read it through | Scope |
  |---|---|---|
  | `grant/` | `GET /gateway/grants/pending`, `GET /gateway/grants/request/{request}`, `GET /gateway/grants/stream` | `grant:read` |
  | `sys/audit/` | `GET /gateway/audit` | `audit:read` |
  | `sys/govern/`, `sys/topology-override/` | `GET /gateway/govern` | `govern:read` |
  | `grp/` | `GET /gateway/mesh/group?group=G` | `mesh:read` |
  | `cap/` | `GET /gateway/capability/resolve`, `GET /gateway/fleet` | `cap:read`, `fleet:read` |
  | `prompts/` | `GET /gateway/prompts`, `GET /gateway/prompts/{ns}/{name}` | `llm:read` |
  | `log/` | `GET /gateway/overlay/log/scan` — an application stream; a component's stream (`cn/`, `wiki/`, `reason/`) by §101 | `consensus:read` |
  | `mailbox/` | `GET /gateway/mailbox/{kind}` (the recipient's stream) | `mesh:read` |
  | `consensus/` | `GET /consensus/{slot}` — an application's slot, a lock's or a leader's; a component's slot is refused there too (§102) | `consensus:read` |
  | `sched/` | `GET /gateway/schedules/last?id=ID` — a gateway client's own schedule only; an application's `run_schedule` records (`sched/{id}/…`, no `~`) have no HTTP read | `schedule:run` |

  A namespace with no gateway read route — `sys/client-cert/`, `mandate/`, `rights/`, `call/` (§100), `knowledge/`, `tuple/` and
  the other companions' — is read in process, through the handle of the component that owns it. `audit/` is the
  `skillrunner` binary's unsigned fallback trail in a build without `compliance`; that binary serves its count and
  ten newest records at `GET /gateway/skillrunner/invocations`, and nothing else serves it over HTTP.
- **Check after upgrading.** With a `kv:read` token, both of these answered 200 and now answer 403 `protected_key`:

  ```bash
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer KV_READ_TOKEN' \
       'http://NODE:PORT/gateway/kv?key=sys/audit/x'              # 200 before, 403 after
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer KV_READ_TOKEN' \
       'http://NODE:PORT/gateway/kv/keys?prefix=grant/'           # 200 before, 403 after
  ```

  Until every gateway is upgraded, treat `kv:read` as a scope that reads every replicated record, and review who
  holds it.
- **Not changed:** the log read routes (`/gateway/overlay/log/scan`, `/log/subscribe`, `/log/group/subscribe`) still
  read a stream under `cn/`, `wiki/` or `reason/` with `consensus:read`, though §19 refuses writes to them — a
  follow-up, **closed by §101**. Layer I is untouched: a peer still replicates every key (detection, not
  prevention); these are the gateway's doors.

## 100. The execution authority verifies a `call:` mandate; a `call:` mandate in the first slot is never established; the `call/` key family is owned (2.41.0, identity-and-lifecycle I4, PR 1a)

A **`call:` mandate** is a gateway's cancellation handle for one call it dispatches: scope `call:{term}`, issued by the
gateway to itself, carrying its first revocation checkpoint beside it. This release builds the **authority's half**:
`ExecutionAuthority::assess_call` verifies one and holds its scope until its window ends, and work registered under
it (`begin`) is cancelled by the sweep when its term is revoked. **Nothing produces or reads one at a live door yet**:
no gateway mints one, no provider reads one from a call, and no door cancels one. Those arrive in the following
releases of this row, so a node changes behaviour only in the ways listed here. A `call:` mandate is verified against
its gateway's member key, which a node holds only in a build with **`compliance`**; without it every `call:` mandate
reads `Unknown` (it fails closed).

- **Behaviour change — the first slot.** A mandate whose scope begins `call:` presented where a caller's mandate goes
  (`params._meta.mandate`, the envelope's `m`, `ExecutionAuthority::assess` / `assess_arguments`) reads `Unknown`,
  *"a call: mandate is not a caller's"*, whoever presents it and whatever the entitlement table says. And **no
  entitlement table entitles a `call:` scope**: `EntitlementTable::is_entitled` answers `false` for one, named or
  not, so every `GrantVerifier::check` caller — a capability's backing mandate (`mandate::protected`), an agent
  verifying a grant it waited for — reads `NotEntitled`. **Who is affected:** a deployment that named a scope
  beginning `call:` for its own mandates and entitled an authority for it. Such a mandate was verified as any other;
  it is now established nowhere. **Check:** `grep` your entitlements and unit files (`[[mandate]]`,
  `requires_mandate`) for a scope beginning `call:` and rename it.
- **Behaviour change — the `call/` key family is owned.** The raw KV routes — the writes (`POST` and `DELETE
  /gateway/kv`, the quorum write, the overlay's consistent set) and, with §99, the reads — answer a key under `call/`
  `403 protected_key`, and its names are hidden from the listing. The family holds a
  `call:` mandate's revocation checkpoints, which only the gateway that issued the mandate writes; a write there
  could hide a call's cancellation from the provider running it. **Who is affected:** an application that keeps its
  own keys under `call/` through the gateway's KV routes. **Check, before upgrading**, on the release you run
  now (2.40.1 or earlier): `GET /gateway/kv/keys?prefix=call/`, and move such keys to another prefix. From this
  release the routes neither write nor read a key under `call/`, and the listing leaves its names out and answers
  that prefix `403 protected_key` (§99), so the check cannot be made after the upgrade.
- **Behaviour change — `offer_checkpoint`.** A revocation checkpoint whose scope begins `call:` is kept only while the
  authority holds that scope's window (it admitted a call there, through `assess_call`). Otherwise it answers
  `CheckpointOffer::NotHeld` and keeps nothing. A checkpoint for any other scope is unaffected.
- **Behaviour change — the start rule.** A `call:` checkpoint is exempt from `IssuedBeforeStart`, as a grant's is:
  its standing reads no freshness and its mandate's window bounds its life. The exemption is `RevocationView::offer`'s,
  so it holds in every reader of a view — `mycelium-wiki`'s execution gate too. A **standing** scope must therefore
  not begin `call:` (or `grant:`): its checkpoints would skip the rule that keeps a replayed old checkpoint from
  refreshing a restarted reader.
- **Compiler:** `MandateRefusal` gained `Revoked { term }` and `CheckpointOffer` gained `NotHeld`. Both are
  `#[non_exhaustive]`, so a `match` outside the crate already has a `_` arm; **that arm must fail closed**. Additive:
  `PresentedCallMandate` (`#[non_exhaustive]`, built with `new`), `ExecutionAuthority::assess_call`,
  `named_stop_records`, `view_sizes` and four counters (below), `NamedStop` (`#[non_exhaustive]`),
  `RECLAIM_PER_HOLD`, `MAX_CALL_WINDOWS`, `MAX_CALL_WINDOWS_PER_GATEWAY`,
  `mandate::grant::{CALL_SCOPE_PREFIX, CALL_TERM_MAX_BYTES, GRANT_TTL_CAP_SECS, check_call_mandate}`,
  `Mandate::is_call`, `RevocationView::sizes`. `StopRecord` and `PresentedMandate` are unchanged.
- **`GRANT_TTL_CAP_SECS` (3600)** names the cap `POST /gateway/grants/{agent}/{request}` has always applied to
  `ttl_secs`; the door's behaviour is unchanged. `assess_call` refuses a `call:` mandate whose window is longer
  (`OutOfWindow`).
- **What a node holds for `call:` mandates is bounded.** A `call:` term is one key segment of at most 64 bytes
  (`CALL_TERM_MAX_BYTES`) with no `/`. A node holds windows for at most `MAX_CALL_WINDOWS` (262 144) calls, and
  `MAX_CALL_WINDOWS_PER_GATEWAY` (65 536) from one gateway; a `call:` mandate that would be one more is not
  established and is counted in `call_windows_refused`. Four gateways at their share fill the node's table, and a
  cancellable call from any other gateway is then refused there until windows expire. At the 3 600 s cap a share is
  held by about 18 calls a second. A gateway is its node's canonical name (`node:{NodeId}`): a `call:` mandate under
  another spelling of the same address is not established. The caps are constants in this release.
- **A call's checkpoint in the KV is verified at read, and four new counters say what was found** (`GET /stats`;
  `mycelium_call_…_total`; accessors of the same names on `ExecutionAuthority`). Any fleet member can write a key
  under `call/` by gossip, so a copy read from the KV is used only when its body names the gateway and scope its key
  names and its signature is that gateway's — whatever its sequence.
  - `call_checkpoints_refused`: a copy that failed that, or did not parse. It is treated as absent.
  - `call_checkpoints_stale`: a copy the gateway did sign, older than the newest this node holds — the first
    checkpoint written back over the revoking one.
  - `call_checkpoints_missing`: no value where this node had read a verified copy — a tombstone.
  - `call_windows_refused`: see the caps above.

  A forged copy can neither cancel a call nor un-cancel one, and a revocation a node has seen stays seen. **Watch
  the first three:** any of them rising is a member writing under another gateway's `call/` keys (or, for `refused`
  alone, a gateway whose key this node does not hold). **Not prevented, and not always detected.** A replay is counted `stale` only at a node that already holds the revocation. A provider the replay reaches before the revocation counts nothing and keeps running the call: one admitting later, one restarted, or one already running the call. A tombstone is counted `missing` wherever a verified copy had been read.
  The cancel is then denied at that provider until the mandate's window ends, at most 3 600 s (300 s at the
  default). The
  cancel-forward that does not go through the KV, and the gateway re-asserting its key, arrive with the row's later
  PRs (`docs/operations/what-is-proven.md`).
- **A background task:** a node with an execution authority attached subscribes to keys ending `/checkpoint` under
  `call/`. For each such write it looks up whether it holds that call's window, and reads the key only if it does —
  no read until a provider admits calls under `call:` mandates.
- **Code:** `src/agent/gateway_authority.rs` (`assess_call`, `feed_call_checkpoints`), `src/mandate/grant.rs`
  (`check_call_mandate`). Tests: `gateway_authority::call_tests` and `src/agent/call_mandate_tests.rs`.

## 101. The log read routes refuse a component-owned stream (2.41.0, critique plan row CR1's follow-up)

§19 closed the log **write** routes — append and compact — to the streams a component owns: `cn/…` (the commitment
net's offers, closes, reports and assessments), `wiki/…` (a wiki's durable proposals) and `reason/…`
(`mycelium-reason`'s traces). The **read** routes stayed open: a token holding only `consensus:read` scanned or
subscribed to any of them, so it read a commitment's offers, a wiki's proposals, and a reasoning trace without
`llm:read`. `GET /gateway/overlay/log/group/subscribe` also proposed a consensus claim and recorded a position
under `clog/{stream}/…` for the stream it was given, under the same read scope. Every release from 2.27.0 is
affected (before it `consensus:write` reached them too). §99 closed the same asymmetry on the raw KV routes; the
read routes now follow the table the write routes use (`OWNED_LOG_STREAMS`, `src/agent/http/authz.rs`), and so do
the key names the raw listing shows. (§100 is identity-and-lifecycle I4's, PR #775.)

- **What changed:**
  - **`GET /gateway/overlay/log/scan?stream=S`**, **`GET /gateway/overlay/log/subscribe?stream=S`** and
    **`GET /gateway/overlay/log/group/subscribe?stream=S&group=G`** answer **403** `protected_stream` for a stream
    under `cn/`, `wiki/` or `reason/` (and for the bare names `cn`, `wiki`, `reason`), whatever the token's scopes
    (`"*"` included) and whether or not the stream holds anything. The body is JSON —
    `{"ok": false, "error": "protected_stream", "message": "…"}` — on the two subscribe routes as well: the event
    stream is never opened, so no event is sent, no watcher is registered, and the group route proposes no claim.
  - **The `message` says how the stream is read.** A trace: `GET /gateway/reason/trace/{run_id}` (`llm:read`),
    where `mycelium-reason`'s routes are merged. A commitment's records and a wiki's proposals have no HTTP read
    route: they are read in process, by the application that embeds the component.
  - **An application stream reads as before**, on all three routes. A stream is compared as the bytes it is
    stored under, after the query string is percent-decoded: `stream=cn%2Fr%2Foffers` is `cn/r/offers` and is
    refused; `CN/r/offers`, `/cn/r/offers` and an empty name are other streams, which hold none of a component's
    entries and read as (empty) application streams.
  - **A raw KV read of a key under `log/cn/`, `log/wiki/`, `log/reason/`** (403 `protected_key` since §99) no
    longer names the scan route in its `message`; it names the stream's own read, as above.
  - **`GET /gateway/kv/keys` leaves out the key names of a component's streams**: every name under `log/cn/`,
    `log/wiki/` and `log/reason/` — which requirement or run, when an entry was written and by which node — and
    under `clog/cn/`, `clog/wiki/` and `clog/reason/`, a consumer group's claim and position for such a stream.
    An unprefixed listing, or a prefix that spans them (`log/`, `log/c`), omits them; a `prefix` inside one
    (`log/cn/`, `clog/reason/x`) is **403** `protected_key`, as §99 answers inside its hidden namespaces. An
    application stream's names (`log/events/…`, `clog/events/…`) are listed as before. These six are not rows of
    §99's table: they are derived from `OWNED_LOG_STREAMS`, so a stream the log routes refuse is a stream whose
    names the listing hides.
- **Will the compiler tell me?** No — it is an HTTP status. The SDKs raise it typed, as they do for append and
  compact: `ProtectedStreamError` from `scan_log` / `scanLog`, `subscribe_log` / `subscribeLog` and
  `subscribe_log_group` / `subscribeLogGroup` (`mycelium-py` 0.2.16, where it is still an `httpx.HTTPStatusError`;
  `mycelium-ts` 0.2.10). The two subscriptions raise it before yielding anything. In `mycelium-py` any other
  refusal of a log subscription at open (a missing scope, say) is now the `httpx.HTTPStatusError` it is, where it
  was the SSE reader's content-type error.
- **Who is affected:** a client, script or dashboard that reads a `cn/`, `wiki/` or `reason/` stream through the
  log routes, or lists those streams' key names through `/gateway/kv/keys`. Nothing in this repository does: the companions read their streams in process, and `mycelium-py`'s
  `ReasonClient.trace` reads `GET /gateway/reason/trace/{run_id}`. A client that reads its own streams is not
  affected.
- **Migration.**

  | Stream | Read it through | Scope |
  |---|---|---|
  | `reason/{run_id}/…` | `GET /gateway/reason/trace/{run_id}` (`ReasonClient.trace` in `mycelium-py`) — the replayed run and its narrative | `llm:read` |
  | `cn/{requirement}/{offers,closes,reports,assessments}` | in process: `mycelium-commitment` (`offers`, `award_of`, `reports`, `assessments`) | — |
  | `wiki/{group}/proposals` | in process, by the application that embeds the wiki (`mycelium::mandate`) | — |

- **Check after upgrading.** With a `consensus:read` token, each of these answered 200 and now answers 403
  `protected_stream` (the stream need not exist):

  ```bash
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
       'http://NODE:PORT/gateway/overlay/log/scan?stream=cn/x/offers'             # 200 before, 403 after
  curl -s -m 2 -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
       'http://NODE:PORT/gateway/overlay/log/subscribe?stream=reason/x/n'         # 200 before, 403 after
  curl -s -m 2 -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
       'http://NODE:PORT/gateway/overlay/log/group/subscribe?stream=wiki/x/proposals&group=g'   # 200 before, 403 after
  ```

  (`-m 2` ends the two subscriptions on an affected node, where they stay open; do not run the third against an
  affected production node you do not mean to write to — there it contends for a claim under `clog/wiki/x/…`.)
  Until every gateway is upgraded, treat `consensus:read` as a scope that reads every log stream, and review who
  holds it.
- **Not changed:**
  - **`GET /consensus/{slot}` still returns a component-owned slot's value under `consensus:read`**: a
    commitment's award (`cn/{requirement}/award`, which was never in a log) and a consumer group's claim
    (`clog/{stream}/{group}/claim`, the holder's node id). That route is not changed here; **§102 closes it**.
  - The names under `cn/`, `wiki/` and the other namespaces §99 left listed are still listed
    (`cn/{requirement}/award` among them); this section hides only the log and consumer-group keys of a
    component's streams.
  - Layer I is untouched: a peer still replicates every key (detection, not prevention), and an in-process
    caller reads any stream through `KvHandle`. These are the gateway's doors.

## 102. The consensus routes refuse component-owned slots, to read and to propose (2.41.0, the slot decision of 2026-11-12)

Two gateway routes take a consensus **slot name** from the caller, and neither asked whose slot it was.
`GET /consensus/{slot}` answered any slot's committed value to a token holding only `consensus:read`: a
commitment's award (`cn/{requirement}/award` — the requirement, the awardee, the declarer), a consumer group's
claim, an electorate's record with its members (a read `GET /gateway/govern` puts behind `govern:read`), a
capability's authorisation policy and a fleet counter's seats. `POST /gateway/consensus/cross_group_propose`
proposed on any slot for a token holding `consensus:write`: on a fleet with no electorate declared it **decided**
an award's slot, a `capauthz/{ns}/{name}` policy slot, a seat, a consumer group's claim, a `lock/{name}` and a
`consistent/{key}` — each seen committed on the unguarded route, value and all (an `electorate/{group}/…` slot and
`leader/{group}` were already refused there by the electorate door, 409 `electorate_mismatch`). Every release that
has the two routes is affected. §99 and §101 closed the same asymmetry on the raw KV routes and the log routes;
the slot routes now classify by one table of their own (`SLOT_FAMILIES`, `src/agent/http/authz.rs`).

- **What changed:**
  - **`GET /consensus/{slot}`** answers **403** `{"ok": false, "error": "protected_slot", "message": "…"}` for a
    slot under `cn/`, `clog/`, `electorate/`, `ae-seat/` or `capauthz/` (and for each bare name — `cn`,
    `capauthz`, …), whatever the token's scopes (`"*"` included), before the store is read: the body is the same
    whether or not anything was ever decided on the slot. The `message` says how the decision is read — an
    electorate through `GET /gateway/govern` (`govern:read`); the others in process, by the component that owns
    them, and no route.
  - **`GET /consensus/consistent/{key}`** is read exactly when `GET /gateway/overlay/consistent/get?key={key}`
    reads `{key}`: for a key in an owned namespace (§99's table) it is 403 `protected_slot` with that key's own
    message. The gateway's `consistent/set` never wrote such a slot; an in-process `consistent_set` can.
  - **A lock's slot (`lock/{name}`) and a leader's (`leader/{group}`) are read as before** — the operator's read
    of a holder, which no other route gives without proposing — and so is every application slot. A slot is
    compared as bytes after the path is percent-decoded: `/consensus/cn%2Fr%2Faward` is `cn/r/award` and is
    refused; `CN/r/award`, `cnx/r/award` and a doubly-encoded `cn%252Fr%252Faward` are other slots, which hold
    none of a component's decisions.
  - **`POST /gateway/consensus/cross_group_propose`** answers the same **403** `protected_slot` for a `slot` in
    any of those five families **and in `lock/`, `leader/` and `consistent/`**, before anything is proposed: no
    ballot, no acceptor record and no decision is written for the slot. The `message` names the route or the
    component that proposes in the family — `POST /gateway/overlay/lock/acquire`, `POST /gateway/overlay/elect`,
    `POST /gateway/overlay/consistent/set`, `POST /gateway/govern/electorate` (`govern:write`), or the component in
    process. An application slot is proposed as before.
  - **A raw KV read of a `consensus/…` key** (403 `protected_key` since §99) says in its `message` which slots the
    slot route reads, and no longer sends every reader there.
- **Will the compiler tell me?** No — it is an HTTP status. The SDKs raise the proposal's refusal typed:
  `ProtectedSlotError` from `cross_group_propose` / `crossGroupPropose` (`mycelium-py` 0.2.16, where it is still a
  `PermissionError` and an `httpx.HTTPStatusError`; `mycelium-ts` 0.2.10). Neither SDK has a verb for
  `GET /consensus/{slot}`.
- **Who is affected:** a client, script or dashboard that reads a component's slot through `GET /consensus/…`, or
  that proposes through the cross-group route on a slot named under one of the eight families — for instance one
  that took a lock by proposing on `lock/{name}` instead of calling the lock route. Nothing in this repository
  does either: the runbooks read `lock/{name}`, which is unchanged; the SDKs and the examples propose on their own
  names (`donation/…`, `pipeline/config`). A client whose own slot names happen to start with one of the eight
  prefixes must rename them.
- **Migration.**

  | Slot family | Read it through | Propose in it through |
  |---|---|---|
  | `cn/{requirement}/award` | in process: `mycelium-commitment` (`award_of`, `award_of_verified`) | in process: `commit_award_linearizable` |
  | `clog/{stream}/{group}/claim` | — (held by the node serving the group subscription) | `GET /gateway/overlay/log/group/subscribe` (`consensus:read`) |
  | `electorate/{group}/…` | `GET /gateway/govern` (`govern:read`) | `POST /gateway/govern/electorate` (`govern:write`) |
  | `ae-seat/…` | — (the action evaluator's) | — (claimed when a call is admitted) |
  | `capauthz/{ns}/{name}` | in process, by the resolvers that enforce it | in process: `set_capability_authz_via_consensus` |
  | `lock/{name}` | `GET /consensus/lock/{name}` (`consensus:read`), unchanged | `POST /gateway/overlay/lock/acquire` (`consensus:write`) |
  | `leader/{group}` | `GET /consensus/leader/{group}` (`consensus:read`), unchanged | `POST /gateway/overlay/elect` (`consensus:write`) |
  | `consistent/{key}` | `GET /gateway/overlay/consistent/get?key={key}`, or `GET /consensus/consistent/{key}` for an application key | `POST /gateway/overlay/consistent/set` (`consensus:write`) |

- **Check after upgrading.** The read, with a `consensus:read` token, answered 200 and now answers 403
  `protected_slot` (the slot need not exist); a lock's slot still answers 200:

  ```bash
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
       'http://NODE:PORT/consensus/cn/x/award'                     # 200 before, 403 after
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer CONSENSUS_READ_TOKEN' \
       'http://NODE:PORT/consensus/lock/x'                         # 200 before and after
  ```

  The proposal, with a `consensus:write` token. **Run it against an upgraded node only**: on an affected node it
  is a real proposal, and where the node can reach a quorum of group `G` it decides the slot — use a requirement
  name nothing will ever announce, or do not run it there at all.

  ```bash
  curl -s -w '\n%{http_code}\n' -X POST -H 'Authorization: Bearer CONSENSUS_WRITE_TOKEN' \
       -H 'content-type: application/json' \
       -d '{"slot":"cn/upgrade-check-never-announced/award","value_b64":"","groups":[{"group":"G","quorum":0.5,"veto":false}]}' \
       'http://NODE:PORT/gateway/consensus/cross_group_propose'    # 403 protected_slot after
  ```

  Until every gateway is upgraded, treat `consensus:read` as a scope that reads a commitment's award and an
  electorate's members, and `consensus:write` as one that can decide an award's slot, a capability's
  authorisation policy slot and a lock without the lock route — and review who holds them. If a `consensus:write`
  token may have been misused, an award is checked by its signature (`award_of_verified` with the declarer you
  pin), and a `capauthz/` slot's value is applied to `sys/capauthz/…` only by the node that called
  `set_capability_authz_via_consensus`, never by a learner.
- **Not changed:**
  - **The slot names are still listed.** `GET /gateway/kv/keys?prefix=consensus/` answers the key names under
    `consensus/{committed,ballot,lease,decided}/{slot}` and `consensus/life/{escaped slot}/…` to a `kv:read` token,
    so the listing still shows that a requirement has an award, an electorate's group and epoch, a
    `capauthz/{ns}/{name}` and a seat's two digests — the values are refused on every KV and slot route (and on
    the signal routes since §103, below), the names are not.
    Stated as a limit; a later row hides them (`docs/plans/external-critique-2026-11-12.md`, CR24).
  - **The signal routes — closed in §103.** When this section was written, `GET /signals/{kind}` and `GET
    /gateway/signal/sse/{kind}` (`mesh:read`) did not refuse the consensus kinds, so a tap received the proposals
    and commits its node was in scope for, slot and value included; and `POST /gateway/signal/emit`
    (`mesh:write`) sent a raw `consensus.commit` frame, which a learner without `[tls]` recorded as a decision for
    any slot. §103 refuses the consensus kinds on every door that takes a kind. **Until every gateway carries
    §103,** treat `mesh:read` on a node as reading the consensus traffic it sees, and `mesh:write` on a node
    without `[tls]` as able to plant a decision on any slot.
  - `lock/{name}` and `leader/{group}` stay readable under `consensus:read`: the holder's or the leader's node id.
  - The routes that build the slot themselves are untouched: lock acquire, elect, consistent set, the group
    subscription's claim, `POST /gateway/govern/electorate`.
  - Layer III is untouched: a member of the fleet proposes on any slot through the library, bounded by the
    electorate door and, for an award, by its signature. These are the gateway's doors.

## 103. The gateway's signal routes refuse the substrate's own kinds; the send routes refuse the RPC reply kinds; a hosted capability is called through `/mcp` only (2.41.0, the signal-routes decision of 2026-11-13)

The gateway has ten doors that take a signal kind from the caller: the two signal streams (`GET /signals/{kind}`,
`GET /gateway/signal/sse/{kind}`), the serve stream (`GET /gateway/rpc/serve/{kind}`), the mailbox stream
(`GET /gateway/mailbox/{kind}`) and the six raw send routes (`rpc/call`, `scatter`, `signal/emit`,
`mailbox/deliver`, `shard/emit`, `overlay/emit_reliable`). They refused protected work (`mcp.invoke`,
`skill.invoke`, `llm.invoke`, `protected_rpc_kinds`) and, on the streams, the RPC reply kinds. They did not refuse
the kinds the substrate itself speaks, and those register on the same handler table a stream taps. Five things
followed, each reproduced by a test that failed before this change
(`src/agent/http/substrate_kind_tests.rs`):

1. **A `mesh:read` token read consensus traffic.** A tap on `consensus.propose` or `consensus.commit` received
   every proposal and commit its node was in scope for — the slot's name and the proposed value in `payload_b64` —
   whichever component owned the slot: a commitment's award (`cn/{requirement}/award`), an electorate's record, a
   lock's holder, an application's slot. `consensus.vote` and `consensus.nack` carry the acceptors' answers, an
   accepted value among them. A `mesh:serve` stream on a consensus kind received the same frames on a node whose
   consensus listener was not started, and on `consensus.vote` / `consensus.nack` between two proposals. §99, §101
   and §102 closed the KV, log and slot routes to a component's data; this was the same data by another door.
2. **A `mesh:write` token wrote a consensus decision on a mesh without `[tls]`.** `POST /gateway/signal/emit`
   (and `shard/emit`) send the caller's bytes as they are, with the gateway's node as the sender. A `CommitTerm`
   frame a client made up — a slot nobody proposed, a value nobody voted for — was written as that slot's decision
   by the gateway's node and by its peer; `GET /consensus/{slot}`, `consistent_get` and a lock's reader then read
   it. Without `[tls]` a consensus frame carries no signature (`sign_payload`, `decode_verify`), and a learner
   writes a commit's record without a quorum certificate. **With `[tls]`** a frame needs a member's signature, which
   a client cannot make; it could re-send one a tap had handed it, since the signature covers the message and not
   its sender, scope or time (see *Not changed*).
3. **A client of a provider's gateway answered that provider's RPC calls.** A reply is claimed by its correlation
   nonce and its sender (`sig.sender == target`). A tap on an observable RPC kind shows the nonce (the first eight
   bytes of `payload_b64`), and an emit's sender is the gateway's node — so a token with `mesh:read` and
   `mesh:write` on the provider's own gateway emitted `rpc.result` to the caller, and the caller's `rpc_call`
   returned the client's bytes. `[tls]` does not change this: the reply is the node's own emission. (This closes
   the forgery for a gateway client **against `rpc_call`, `scatter` and `bulk_call`**, whose replies are
   `rpc.result` and `bulk.result`. It does not close it against `MeshHandle::request`, whose reply kind the
   application chooses, nor for a *member*, which writes its own `sender` — both under *Not changed*, and
   `docs/wiki/dev/owner-signed-records.md`.)
4. **A `mesh:read` token read a bulk request's payload.** `bulk_call` stages its payload on the caller's gateway
   and sends an `invoke.bulk` ticket — `nonce ‖ port ‖ kind`. `GET /bulk/{nonce}` is public by design: the nonce
   is its credential. A tap on `invoke.bulk` on the responder's gateway showed the ticket and the caller's
   address, and the client fetched the whole payload from the caller while the call was in flight. An emitted
   `invoke.bulk` made a `bulk_serve` node fetch from the gateway's node and run its handler on what it got.
5. **A `mesh:write` token invoked a hosted capability around `/mcp`.** A WASM component's capability is served
   on `cap.invoke/{namespace}/{name}`; one in the `tool` namespace is reached over HTTP as a tool through `/mcp`,
   which asks `mcp:invoke` and runs the action evaluator's preflight. `POST /gateway/rpc/call` with that kind as its `method` reached the
   component's serve loop under `mesh:write` alone and returned its answer — as `mcp.invoke` did before §19's
   closure plan C1. A tap on the kind read every invocation's arguments and caller envelope.

Also: `POST /gateway/rpc/call` with `method: "sys.explain"` returned a peer's event ring under `mesh:write`,
where `GET /gateway/explain` asks `fleet:read`.

**Affected:** every release that has the routes. The read of consensus frames and of a bulk payload needs
`mesh:read` (or the legacy token, or no token model); the consensus write needs `mesh:write` and a mesh without
`[tls]`; the forged reply needs both scopes on the provider's gateway; the capability call needs `mesh:write`.

- **What changed.** All of it is `403 {"ok": false, "error": "protected_kind", "kind": …, "message": …}`, for
  every token (`"*"` included) and in every build:

  | Kind | Observe (`/signals/{kind}`, `/gateway/signal/sse/{kind}`) | Serve (`/gateway/rpc/serve/{kind}`) | Mailbox stream (`/gateway/mailbox/{kind}`) | Send (the six raw routes) |
  |---|---|---|---|---|
  | `consensus.propose`, `consensus.vote`, `consensus.commit`, `consensus.nack`, and **any kind starting `consensus.`** | refused (was 200) | refused, a listener registered or not (was 200, or `served_in_process`) | refused (was 200) | refused (was sent) |
  | `sys.explain`, `sys.replica-sync.v1`, and **any kind starting `sys.`** | refused (was 200) | refused (was 200, or `served_in_process`) | refused (was 200) | refused (was sent) |
  | `invoke.bulk` (the bulk transport's ticket) | refused (was 200) | refused (was 200, or `served_in_process`) | refused (was 200) | refused (was sent) |
  | `rpc.result`, `bulk.result` | refused since 2.32.0 | refused since 2.36.0 | refused (was 200) | **refused (was sent)** |
  | `cap.invoke/{namespace}/{name}` (a hosted capability's invocations) | **refused (was 200)** | unchanged (`served_in_process` where the component runs) | refused (was 200) | **refused (was sent): the door is `/mcp`** |
  | `mcp.invoke`, `skill.invoke`, `llm.invoke`, `protected_rpc_kinds` | refused, as before | as before | refused (was 200; `mailbox/deliver` has refused them since 2.15.0) | refused, as before |

  The list is `mycelium::SUBSTRATE_KINDS` (the six kinds above and `invoke.bulk`, which is refused by name), the
  prefixes `SUBSTRATE_KIND_PREFIXES`, the predicate `is_substrate_kind`; `HOSTED_CAPABILITY_KIND_PREFIX` is
  `cap.invoke/`. A test reads every kind constant from the source and fails until a new one is classified
  *refused* or *open by decision*; a new kind under `consensus.` or `sys.` is refused meanwhile, and **a kind
  outside every list is open**. A kind is compared as bytes, after the path is percent-decoded:
  `Consensus.propose`, `consensus`, `sys` and `system.x` are other kinds and pass.
- **A hosted WASM component's `mesh.emit`** refuses a substrate kind and an RPC reply kind even when its host
  listed it in `emit_kinds` (`confine_kind`, `ConfinementError::ProtectedKind`; rule `host.emit_admission`,
  revision 2).
- **Will the compiler tell me?** No — an HTTP status. Both SDKs raise `ProtectedKindError` for it from every verb
  that names a kind. Two verbs gained the mapping (`mycelium-py` 0.2.16, `mycelium-ts` 0.2.10, both unreleased):
  `mailbox` in both (it raised the SSE reader's error), and `onSignal` in TypeScript (it threw a generic
  `SSE request failed: 403`, for a protected kind too).
- **Who is affected:**
  - a client, script or dashboard that watches `consensus.*` on a signal stream. Nothing in this repository does
    (the ops console has no signal tab). There is **no replacement tap**: read a decided slot through
    `GET /consensus/{slot}` or `consistent_get` (application slots, §102), and a node's consensus health through
    `/stats` (`commit_conflicts`, the ballot and timeout counters) and `GET /gateway/explain` (`fleet:read`);
  - **an application whose own signal kind starts `sys.` or `consensus.`** — rename it. Those prefixes are the
    substrate's from this release;
  - a client that emitted `rpc.result` itself to answer a served request: answer through
    `POST /gateway/rpc/respond` (`rpc_respond` / `rpcRespond`), which is bound to the request it answers;
  - a client that tapped `cap.invoke/…` to watch a hosted capability's calls: read the host's invocation log
    (`InvocationLog`), or the decision records where an enforcement point is configured;
  - **a client that called a hosted capability through `rpc/call`, `scatter` or another raw route**: call it as
    a tool, `POST /mcp` `tools/call` (`mcp:invoke`). **Only a capability in the `tool` namespace is bridged as a
    tool** (`mycelium-wasm-host`'s runtime, `cap.invoke/tool/{name}`): a hosted capability in any other namespace
    (`route/optimize`, say) has **no gateway route** after this change — it is called by a member
    (`ServiceHandle::rpc_call`), in process. Nothing in this repository called one by a raw route. A member's own
    `rpc_call` to the kind is unchanged;
  - a client that tapped or emitted `invoke.bulk`: there is no gateway bulk verb and neither SDK has one; a bulk
    call is a member's (`ServiceHandle::bulk_call` / `bulk_serve`), unchanged;
  - **a client that reads a mailbox a *member* fills under a protected kind, a hosted capability's kind, or a
    kind starting `sys.` / `consensus.`**: the stream is refused; rename the mailbox kind. The gateway's
    `mailbox/deliver` never filled such a mailbox, but `ServiceHandle::deliver_event` checks no kind, so a Rust
    node could — and what it delivered stays under `mailbox/` until it expires;
  - a host that listed a `consensus.*` or `sys.*` kind in a component's `emit_kinds`: the emit is dropped, logged
    and counted (`mycelium_wasm_host_emits_refused_total{reason="protected_kind"}`).
- **Check after upgrading.** Each answered as its comment says — 200, or 504 for the last — and now answers 403
  `protected_kind`:

  ```bash
  curl -s -m 2 -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer MESH_READ_TOKEN' \
       'http://NODE:PORT/signals/consensus.propose'                              # 200 before, 403 after
  curl -s -m 2 -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer MESH_READ_TOKEN' \
       'http://NODE:PORT/gateway/signal/sse/consensus.commit'                    # 200 before, 403 after
  curl -s -m 2 -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer MESH_READ_TOKEN' \
       'http://NODE:PORT/signals/invoke.bulk'                                    # 200 before, 403 after
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer MESH_WRITE_TOKEN' \
       -H 'content-type: application/json' -d '{"kind":"rpc.result","scope":"node:127.0.0.1:1"}' \
       'http://NODE:PORT/gateway/signal/emit'                                    # 200 before, 403 after
  curl -s -o /dev/null -w '%{http_code}\n' -H 'Authorization: Bearer MESH_WRITE_TOKEN' \
       -H 'content-type: application/json' \
       -d '{"target":"127.0.0.1:1","method":"cap.invoke/x/y","timeout_secs":1}' \
       'http://NODE:PORT/gateway/rpc/call'                                       # 504 before, 403 after
  ```

  (`-m 2` ends the three streams on an affected node, where they stay open. The emit sends an empty reply to an
  address nothing listens on, and the call names a capability and a target that do not exist; do not replace the
  emit's kind with `consensus.commit` against an affected node.)
  **Until every gateway is upgraded:** treat `mesh:read` as a scope that reads every consensus proposal and
  commit in the node's scope and every bulk request's payload sent to that node; `mesh:write` as a scope that
  invokes any hosted capability and — on a mesh without `[tls]` — can write a consensus decision; review who
  holds them, and prefer `[tls]`. If a `mesh:write` token may have been misused on a mesh
  without `[tls]`, a decision record nobody proposed is the trace: `commit_conflicts` on `/stats` counts a newer
  decision of another identity arriving over a live one, and a slot's records are under `consensus/life/`.
- **Not changed, each stated as it stands** (critique plan rows CR26–CR29; each kind below is a row marked *open
  by decision* in the classification table of `src/agent/http/substrate_kind_tests.rs`):
  - **Supervisor signals are unsigned.** `agent.approve` and `agent.veto` are ordinary signals: any `mesh:write`
    holder can emit `agent.veto` naming a tool and veto a pending approval, and any `mesh:read` holder sees the
    approvals asked. It fails closed — a veto refuses; nothing can be approved this way, since silence approves —
    and it is how a supervisor on an SDK takes part. Not changed; CR26 signs or scopes them.
  - **Other kinds the library speaks stay observable under `mesh:read` and sendable under `mesh:write`**:
    `boundary.opaque` / `boundary.transparent`, `agent.state`, `artifact.fetch` / `artifact.size` /
    `artifact.fetch_range` and `reason.blob.fetch` (a tap shows the ids asked for, never a reply; a call under
    `mesh:write` fetches the artifact or blob for an id the caller knows), and a component's own
    `comp/{namespace}/…` kinds.
  - **The serve stream on a hosted capability's kind** is refused only where a component serves it on that node.
  - **A member can still answer another member's call.** The reply claim is a nonce and a sender, and a member
    writes its own sender; item 3 above is closed for a gateway client only, and only for the reply kinds the
    library owns (`rpc.result`, `bulk.result`).
  - **A reply to `MeshHandle::request` can still be forged by a gateway client.** `request(kind, scope, payload,
    result_kind, timeout)` waits on a result kind the application names — `signal_kind`'s doc suggests
    `invoke.result` — and claims the first signal of that kind whose first eight bytes are its nonce: it checks
    **no sender** (`mycelium-core/src/mesh_handle.rs`). A client holding `mesh:read` and `mesh:write` taps the
    request kind, reads the nonce, and emits the result kind; the application's `request` returns the client's
    bytes — from any gateway in scope, not only the provider's. No library code calls `request`. Use `rpc_call`
    where the reply decides anything, or list both of your kinds in `protected_rpc_kinds`, which closes the tap
    and the emit to them (critique plan row CR27).
  - **A hosted capability outside the `tool` namespace has no gateway route** — *not built* (critique plan row
    CR29; `what-is-proven.md`). The maintainer confirmed on 2026-11-13 that the refusal stays for every namespace:
    a namespace carve-out would leave a `mesh:write` route to run installed code — a shadow install included —
    with no decision at a door.
  - **A tap on an ordinary RPC kind shows the whole request frame**, the caller envelope and a carried mandate
    with its possession proof included, as §19 said of a protected kind before the streams refused it. An RPC
    kind whose calls carry authority belongs in `protected_rpc_kinds`.
  - **A signed consensus frame is not bound to its sender or to a time.** With the tap and the emit refused there
    is no gateway route to a replay; a member can still re-send another member's signed frame.
  - A member is not a client: a node in the mesh sends and receives these kinds, as the protocol needs. These
    are the gateway's doors (and a hosted component's `mesh.emit`), not Layer II's.

## 104. A cancellable rule requires the call's `call:` mandate at the provider; `cm` in the caller envelope (2.41.0, identity-and-lifecycle I4, PR 1b)

A rule can be declared **cancellable** — `cancellable = true` in a unit file's `[[rule]]`, `Rule::cancellable()` in
code. The call it permits may run only where a cancel can stop it: an enforcing provider registers the call's work
under its gateway's `call:` mandate (§100), read from a new field of the caller envelope, `cm`, and **refuses the
call if that mandate is not established**. This release builds the provider's half. **No gateway mints a `call:`
mandate yet** (the row's next PR), so nothing changes for a node that declares no cancellable rule — and a node
that declares one refuses every call that rule permits.

- **Do not declare a cancellable rule yet.** Until the gateways of a fleet mint (`gateway_mint_call_mandates`, not
  in this release), an enforcing provider answers a call a cancellable rule permits `authority_not_established`
  (JSON-RPC -32031), `data.detail` `call_mandate_not_established`, with the stable name of why in `data.cause`
  (`no_call_mandate`) and the sentence in `data.found` (*"the envelope carries no call: mandate"*). Nothing runs, and the evidence journal records `execution: none` beside
  the permit. This is the rule doing its work: stripping the mandate cannot make a cancellable call run
  uncancellable.
- **The same refusal, whatever the rule,** for a call whose `call:` term is already revoked when the provider
  registers it: the gateway cancelled it before it ran (`data.cause` `revoked`). **The limit:** under a rule that is
  not cancellable this is best effort — a relay that strips `cm` makes the same call run.
- **`data.cause` is the machine-readable reason; `data.found` is prose and may change.** One detail name, ten
  causes: `revoked` (final: the gateway cancelled the call before it ran) · `no_envelope` (the call came in no
  caller envelope) · `no_call_mandate` (the envelope has no `cm`: no mint, or stripped) · `unsigned_envelope` (the
  envelope is not signed by its gateway — a node with no TLS identity — so its id binds nothing) · `no_authority`
  (the provider has no execution authority) · `malformed` · `no_envelope_id` · `other_envelope` (the term is not
  this envelope's) · `refused` (verified, and refused for its window or operation) · `not_verified` (issuer, key or
  checkpoint not verified here, or the window cap). Match on `revoked` to tell a cancellation from the rest.
- **Counted:** `mycelium_provider_call_mandate_refusals_total{cause}` (feature `metrics`), one label value per
  cause above, so a cancellation is not counted with a misconfiguration.
- **The refusal gives a grant back at the provider, and leaves it spent at the gateway that claimed it.** The
  provider refuses before any handler runs, so it releases its own use of a grant the same call presented: a caller
  that reaches the provider directly may present the grant again, once — at that provider node (§106). **A gateway does not give its claim back
  on this answer** — at `/mcp` or at the A2A doors — so a retry of the same grant through the same gateway door is
  refused there as already used, though the provider would admit it. Why: a provider at 2.40 or before that bridges
  an MCP server forwards the server's replies in this shape unrewritten, so a gateway that honoured the answer
  would let a server that ran its effect have the grant run again. From this release a bridging provider rewrites
  a server's reply in this shape into an ordinary tool error (-32000), so a later release can honour the answer at
  the gateway once every bridging provider is at a version that does. Until then, a `requires_grant` +
  `cancellable` rule behind a gateway costs a grant per refused call: one more reason not to declare a cancellable
  rule before the gateways mint.
- **A cancelled call cannot be made to run by presenting it again**, by three mechanisms in sequence: while the
  provider stays up, the envelope's id is admitted once and a replay is **dropped unanswered** (the re-presenter
  sees a timeout, not a refusal); after a provider restart inside the envelope's 300 s, the envelope is admitted
  again and its term reads revoked from the KV record; after that the envelope is stale. A gateway's retry is a new
  envelope and a new term, which is not revoked: a cancel is per dispatch.
- **Where it is enforced.** At a provider with `with_provider_enforcement` (or `[authority]`) in a build with
  `compliance`. A provider without enforcement never reads `cm` and runs the call unregistered; an older provider
  keeps `cm` among the envelope's unknown fields and reads nothing. Neither refuses. A gateway's own preflight
  carries the rule's `cancellable` and does not act on it: the mandate is assessed once, at the provider.
- **Not covered.** A member's own unframed call has no envelope, so it carries no `call:` mandate: under a
  cancellable rule it is refused (`no_envelope`), and under any other rule it runs and cannot be cancelled. A call
  served through the bridged MCP loop is registered but not stopped when cancelled. A call served to an SDK agent
  (`rpc/serve`) is **not stopped either**: its admission is only parked, and only under a cohort budget, and
  nothing waits on its lapse. Both arrive with the row's cancel doors. The doors that **do** stop a cancelled call:
  the native MCP tool loop, an `rpc_rx` serve loop that races `authority_lapsed()`, and the built-in `llm.invoke`
  provider (§105).
- **The built-in `llm.invoke` provider is checked like every other door** (§105; it was not when this section was
  first written, and a cancellable `llm.invoke` rule neither refused nor registered the prompt there). A
  cancellable rule on `llm.invoke` now refuses at an enforcing provider as above, in that door's own shape, and a
  cancel stops a prompt skill's backend call — as far as dropping it can (§105).
- **A `call:` mandate fits one envelope.** Its term must be `c{n}` of the envelope that carries it (the envelope's
  id, inside the gateway's signature). One lifted into another envelope, even of the same gateway for an identical
  call, is not established. `cm` is outside the envelope's signature, as `m` is; wire **v12** is unchanged.
- **A unit file with `cancellable` is refused by an older reader** (a `[[rule]]` with an unknown key is refused by
  name, §58–§65; a reader at 2.37 or before reads it as a plain allowance). Declare it only once every node that
  loads the file is upgraded.
- **New refusal at `validate()`:** `requires_mandate` naming a `call:` scope (`"call:*"`, `"call:c1"`). No caller
  can present a `call:` mandate, so such a rule permitted nothing; it now says so by name and points to
  `cancellable`. A broader pattern that would cover one (`"call*"`, `"*"`) is not refused and is never met by a
  `call:` mandate either: the second slot is not what `requires_mandate` reads.
- **Order matters, as for every rule:** the first matching allowance decides, so a broader allowance listed before
  a cancellable rule makes it inert, without a word. List the cancellable rule first. An exposure rule with `cancellable` is refused too.
- **Compiler:** `Rule` and `RuleDecl` gained a public field, `cancellable` — an exhaustive struct literal breaks;
  `Rule::new(…)` and `..Default`-style construction are unaffected. `Decision` (`#[non_exhaustive]`) gained
  `cancellable` and `Decision::requiring_call_mandate`; `GatewayCaller` (`#[non_exhaustive]`) gained
  `call_mandate`. **An evaluator other than `ReferenceEvaluator`** returns `cancellable: false` from every
  constructor: under it no rule is cancellable and the requirement is not applied, until the adapter maps its
  policy's notion onto `requiring_call_mandate`.
- **No new configuration field.** `GossipConfig` is unchanged by this release of the row.
- **Code:** `src/agent/provider_enforcement.rs` (`admit_after`, `assess_call_slot`), `src/agent/gateway_caller.rs`
  (`cm`), `src/agent/action_evaluator.rs`, `src/capability_config.rs`. Tests: `src/agent/call_admission_tests.rs`.

## 105. An enforcing provider applies its rules to `llm.invoke` at the built-in LLM door (2.41.0, #781's review F1)

The node's built-in `llm.invoke` provider — what answers a prompt skill registered with `register_prompt_skill`, a
stem's `[[serve]]` model, `mycelium-reason`'s `llm/{model}` — verified the caller context and went to the backend.
It never ran the provider check every other door runs (`rpc_rx`, the two MCP loops, `rpc/serve`). So with
`with_provider_enforcement` or `[authority]` on, no rule the provider held was applied to `llm.invoke` at that door:
no evaluator decision, no mandate assessment, no work registration, no cohort admission and no provider evidence
record. It now runs the check, after the caller context and before the request is parsed, a backend looked up or a
template read.

**Who is affected:** a node that has **both** provider enforcement (or a cohort budget) **and** a prompt skill. A
node without enforcement and without a cohort budget is unchanged: the same replies, byte for byte, and no record.

- **Your provider's policy now decides `llm.invoke`.** The call is decided as operation `llm.invoke` on resource
  `prompt:{ns}/{name}@{provider}` with arguments `{"input": …, "context": …}` — what `/gateway/llm/call`,
  `/gateway/llm/stream` and `mycelium-reason`'s router decide on at their own doors, so one rule and one mandate
  mean the same at both. The principal is the gateway's client (through a gateway) or `node:{sender}` (a member's
  own call: `call_prompt_skill`, `InferenceRouter::call`). **A policy with no rule that permits `llm.invoke` now
  refuses every prompt-skill call at that provider** (`authority_not_established`: no allowance matches; a
  prohibition answers `action_denied`), where it ran before. Add the rule before
  upgrading: `Rule::new("*", "llm.invoke", "prompt:{ns}/{name}@{provider}")`, or in a unit file a `[[rule]]` with
  `operation = "llm.invoke"` and `resource = "prompt:{ns}/{name}"`.
- **Behaviour change under `[authority]`: a bare `prompt:{ns}/{name}` rule is qualified to the node** (#785's
  review), as a bare `tool:` or `skill:` already was. A resource matches exactly or as `*`, and both LLM doors
  present `prompt:{ns}/{name}@{node}`, so until now such a rule matched nothing — at the gateway's
  `/gateway/llm/call` and `/gateway/llm/stream` as well as at the provider — and the working spellings were the
  node's address or `*`, the wider rule. **A unit that already carries a bare `prompt:` rule starts permitting
  that prompt skill at this node, at both doors.** Read your units for one before upgrading
  (`grep -rn 'resource *= *"prompt:' <units>`); no unit, template or example in this repository has one. A rule
  that names a node (`…@{node}`) or `*` is unchanged, and a prompt skill on another node is still not admitted.
- **With enforcement on and no evaluator the door refuses** (`no_evaluator`), as `rpc_rx` does.
- **With a cohort budget and enforcement off** no policy is consulted, as at every door, but a prompt-skill call
  now takes its caller's place in the budget for as long as the backend runs, and is refused `at_capacity` when
  the pool is full. Before, `llm.invoke` was outside the budget.
- **The resource is read from the payload, not from the envelope's claim** — as a tool's is for `mcp.invoke`. A
  caller cannot have a call decided on one prompt skill and run another, and a member's own call, which names no
  resource, is decided on the skill it would run (it is not refused `resource_unnamed`). A payload that names no
  prompt skill (`{ns}/{name}`, neither part empty or holding a `/`) is refused `malformed_call`. **This is the
  derivation for the kind**, so an application that serves `llm.invoke` through its own `rpc_rx` loop under
  provider enforcement is decided the same way: before, it was decided on the envelope's claim with arguments
  `{"payload_b64": …}`, which no mandate presented at the gateway's LLM doors could match.
- **A rule that requires a mandate is met by the mandate the gateway carried** (`_meta.mandate` on
  `/gateway/llm/call` and `/gateway/llm/stream`), assessed again by the provider's own execution authority; a
  revoked one is refused there too, and work under an established one is stopped if it lapses while the backend
  runs.
- **A class or locality rule does not permit at the provider.** `for_class` and `at_locality` are established by
  `mycelium-reason`'s façade at the gateway; neither travels, so an enforcing provider whose only allowance for
  `llm.invoke` carries one refuses the call. Give the provider an allowance without them (class rules belong at the
  gateway — `20-authorising-actions.md`).
- **A cancellable rule on `llm.invoke`** behaves as §104 says for every door: refused
  `call_mandate_not_established` until the gateways mint, and refused under any rule once the call's term is
  revoked. Do not declare one yet.
- **The refusal keeps the door's own shape**, `{"error", "detail"}`, with two fields beside them:

  ```json
  {"error": "authority_not_established",
   "detail": "authority not established: the rule that permits this call is cancellable, and … (call_mandate_not_established)",
   "code": -32031,
   "data": {"reason": "authority_not_established", "detail": "call_mandate_not_established", "cause": "no_call_mandate", "found": "…"}}
  ```

  `error` is the stable reason every other door names (`no_evaluator`, `action_denied`,
  `authority_not_established`, `malformed_call`, `at_capacity`, …), `detail` the sentence, `code` the JSON-RPC code
  the MCP doors answer the same refusal with, and `data` what they carry. **A refusal is told from a backend
  failure by `data.reason` being present**; `llm_error`, `template_not_found` and the door's other errors carry no
  `data`.
- **At the gateway: `403`, not `502`.** `/gateway/llm/call` answered every provider error `502`. A reply that
  carries `data.reason` is now forwarded whole with **`403`** — **`429`** for `at_capacity`, and **`409`** for
  `cancelled`, a call the provider admitted and then stopped, which is not a refusal of authority and may have
  begun; a backend or template failure is still `502`. **The exception:** the provider's refusal of the caller
  context at this door (`caller_context_refused`) is made before the check, carries no `data`, and is still
  answered `502`. `/gateway/llm/stream` sent `{"type": "done", "output": ""}` for **any** error reply —
  a refusal or a failed backend read as an empty answer; it now sends
  `{"type": "error", "error": …, "detail": …, "data": …}`. A client that treated an empty `done` as success sees
  the error it was missing.
- **No grant is given back by a gateway on this answer.** The LLM doors release no grant claim on any reply, and
  none was added. The provider releases its own use when it refuses before running (§104).
- **A cancelled or lapsed call is stopped, as far as dropping it can.** The backend call is raced against the
  call's authority: when the caller's mandate lapses or the gateway cancels the call, the backend's future is
  dropped and the caller is answered `{"error": "cancelled", …, "data": {"reason": "cancelled"}}`. For the built-in
  `OpenAiBackend` that abandons the HTTP request and closes its connection, and no output is returned. **Not
  stopped:** work the model endpoint has already begun — it may finish generating, and bill for it — and anything
  a custom `LlmBackend` runs on a task of its own. A backend that must stop for certain has to make its own work
  end when its future is dropped.
- **SDKs:** no change to their error mapping. `PromptSkillClient.call` raises on a non-2xx in both SDKs
  (`httpx.HTTPStatusError`; `Error("Mycelium gateway error 403: …")`), so a refusal that was a `502` is now a
  `403` carrying the reason. Rust's `call_prompt_skill` returns `PromptSkillError::LlmError("{error}: {detail}")`,
  as for every error reply — the text names the reason; there is no separate variant.
- **Not built: three other receivers make no decision** (#785's review), in the order they matter. None is a door
  this release changed; each has a dated row on [what is proven](../operations/what-is-proven.md).
  1. A hosted WASM capability's kind, `cap.invoke/{ns}/{name}`, is served through `rpc_rx`, where the check ran
     and was inert because the kind was not protected: on a stem with `[authority]` a member's direct `rpc_call` of
     `cap.invoke/tool/x` ran the component with no decision, mandate or record, while `/mcp` decided the same
     component. A gateway client cannot reach the kind (§103). **Closed by §108** (the maintainer's decision of
     2026-11-14: protected at an enforcing provider).
  2. `bulk_serve` runs its handler with no caller context and no check, even for a kind in `protected_rpc_kinds`.
     Members only; a bypass only where an application serves a protected kind over bulk.
  3. A raw receiver (`mesh().signal_rx(kind)` + `RpcRequest::from`) has no public way to run the provider check.
- **Not built: this door's waiting checks are not bounded.** A check that must wait on a seat claim (a
  fleet-consensus limit) is held by the other four doors in a set of at most 64 (`MAX_DEFERRED_CHECKS`), which then
  stops draining the kind's channel. This door runs each call on a task of its own and waits there, so a burst of
  `llm.invoke` calls under such a limit holds one task and one claim each, with no bound of the door's own.
  Bringing it under the same set means moving the check into the dispatch loop; not done here.
- **`mycelium-reason`:** a provider's refusal is a failed attempt, so the router fails over to the next provider
  and, if every one refuses, answers `exhausted` (`502` on `/gateway/reason/route`) with each provider's reason in
  the detail. Unchanged by this release; not yet a `403`.
- **Not built:** the door has no row in the C7 bypass matrix (the matrix is built under `compliance` + `a2a`, a
  prompt skill needs `llm`, and no CI line builds both); its own suite asks the matrix's question under
  `tls` + `llm`.
- ***Check:*** on an enforcing node with a prompt skill and no rule for it,
  `curl -s -o /dev/null -w '%{http_code}\n' -X POST localhost:8300/gateway/llm/call -H 'content-type: application/json' -d '{"ns":"<ns>","name":"<name>","input":"x"}'`
  (add `-H 'authorization: Bearer <token>'` where the gateway has tokens; `8300` is the node's `http_port`)
  prints `403` — from the gateway's own preflight if it shares the policy (`"error": "policy"`), from the provider
  otherwise (`"error": "authority_not_established"`). A member's `call_prompt_skill` to the same skill returns an
  error naming `authority_not_established`. After adding the rule both answer.
- **Code:** `src/agent/llm.rs` (`handle_llm_invoke`), `src/agent/provider_enforcement.rs` (`derive`),
  `src/agent/http/llm_bridge.rs` (`provider_refusal_status`). Tests: `src/agent/llm_door_tests.rs`,
  `the_built_in_llm_provider_fails_closed_with_no_evaluator_like_every_other_door` (`src/lib_tests.rs`).

## 106. A grant's use is kept in the door's own journal; the use marker is signed; a tombstone at its key reads *used*; a release is honoured only by the door that made it (2.41.0, critique plan row CR2, first PR)

A grant admits one call at each enforcement point. Until this release the only durable record of that use was the
marker `grant/{holder}/{term}/used/{door}` in the gossip KV — an unsigned timestamp, read for presence — so any
admitted member could tombstone it and **re-arm the grant**: at every other node at once, and at the door that
admitted the call after a restart or once its in-memory claim (60 s at most) was swept. **Every release that has
single-use grants is affected** (2.38.0 on).

Now:

- **The door keeps its own record.** A node whose door admits a call under a grant appends the use to a journal of
  its own — `{persistence.base_path}/{node}/grants/uses.journal`, never gossiped, fsynced **before the call is
  admitted** — and reads that journal before the KV. A use it holds reads *used* whatever the KV says, and a
  restart reads it back. A node without `[persistence]` keeps the record in memory, as it keeps everything.
- **At the marker key, anything other than *never written* reads *used*:** a marker that verifies, a value that
  does not, a tombstone, a release made at another door. The marker is now a JSON record signed by the door's node
  — `{v, kind: "use", grant, door, node, use, at_ms, signer, sig}` — its body naming the grant, the door and the
  use.
- **A door reads its own marker write's receipt, and admits only when the marker is the key's value.** If the
  write lost to a newer value at the key (a tombstone or an overwrite at a later stamp, landing after the door's
  read), the call is **refused** — a denial whose reason ends `(grant_use_superseded)`. If the node's store
  applied nothing (its live-entry cap, `max_store_entries`, is reached — which a member's flood can cause), the
  call is refused with a reason ending `(grant_use_not_stored)`: admitted, it would have run with no marker at
  this node's key. In both cases **the grant stays used at that door** though nothing ran — the record was synced
  to the WAL and gossiped before the apply was decided, so a restart or a peer may hold it.
- **A release is a signed record, and only the door that made it honours it.** A gateway that refuses a call
  before dispatch, or is answered a caller-context refusal by the provider (§91, §97), and a provider that refuses
  `call_mandate_not_established` before any handler (§104), give their use back: a signed `kind: "release"` record naming the use replaces the door's own marker (a
  tombstone before this release), and **only then** is the release appended to the door's journal. A give-back
  that does not complete — the key no longer holds this door's marker, or the release's write was not the key's
  value — leaves the journal showing the use, so the door reads used even once nothing is left at the key. **At that node's door the grant then admits one more call. At every other door of the same class the
  release reads *used*.**

**The behaviour change to plan for.** Before this release a released grant was admitted by *any* gateway (the
marker was tombstoned, and absence admitted). Now:

- after a refusal before dispatch at a gateway, **the retry must go to the same gateway node**; at any other
  gateway the grant is refused *already used at gateway*;
- after a provider's `call_mandate_not_established` give-back, **the retry must reach the same provider node**;
  at another provider of the same tool it is refused *already used at provider*. A direct caller chooses its
  provider. For a call a gateway routes, the caller does not choose the provider: `tools/call` goes to the
  first provider in scan order, so after provider P1 gives its use back a retry routed to P2 — after a membership
  change, say — is refused *already used at provider*, and the client cannot steer it. It needs a new grant.

A client behind a load balancer over several gateways pins its retry to the gateway that refused it (the request
id of a client-held grant ends in the gateway that wrote it), or asks for a new grant. Why it is so: a door that
did not record a use cannot tell a genuine release of the newest use from an earlier release written back over a
later use, from a member's own marker-and-release pair written over another door's use, or from a release that
overlapped another door's admission — each would re-arm a spent grant there. The signed release in the KV is
therefore never the reason a grant reads unused: the releasing door's journal is. The KV copy tells the other
doors, an auditor and a later collector who released which use.

**Mixed versions (one release).** No combination re-arms a grant at an upgraded door. An un-upgraded door is
unprotected until it is upgraded: a member's tombstone still re-arms the grant there. Case by case:

- an upgraded door reads an **old-form marker** (a timestamp) as *used*, and counts it (`legacy`);
- an un-upgraded door reads a new-form marker or release by presence: *used*;
- **an un-upgraded gateway releases by tombstone, which an upgraded door reads as *used*** — so during the mixed
  release a pre-dispatch refusal at an un-upgraded gateway **spends the grant at every upgraded door**, and at
  that gateway itself once it is upgraded (its journal holds nothing from before). The safe side, stated;
- a release made by an upgraded door reads *used* at an un-upgraded one.

**Upgrade the doors that verify before the ones you rely on to release** — as for I3's digest (§93), verifiers
before writers: upgrade every gateway and provider of a class together where you can, and expect a refused retry
to need a new grant while they differ. The release after this one stops recognising the old form as anything but
an unverifiable value, which reads *used* too.

**Counted** — `GET /stats` `grant_use`, one number per reading, in memory (zero again after a restart); with
`metrics`, `mycelium_grant_use_reads_total{reading}`:

| `reading` | what the door found | read as |
|---|---|---|
| `tombstone` | a tombstone at the marker key | used |
| `unverifiable` | a value that is neither form, or a marker whose signature, grant or door does not verify | used |
| `legacy` | a marker in the form before this release | used |
| `release_elsewhere` | a verified release made by another node's door | used |
| `release_forged` | a release that does not verify — another key, another grant or door | used |
| `release_replayed` | this node's own release that is not the release of the use its journal shows released | used |
| `superseded` | this door's own marker or release write lost to a newer value, or its release was not written because the key no longer held its own marker for that use | the call refused / the grant spent |
| `not_stored` | this door's own marker write was refused by the node's store (`max_store_entries` reached) | the call refused, the grant spent at this door |

`tombstone`, `unverifiable`, `release_forged` or `release_replayed` above zero on a fleet at one version means a
member wrote a marker key it does not own. `release_elsewhere` does not: an honest retry at another gateway than
the one that released produces it. `legacy` is expected while older doors run. `not_stored` means the store is
full.

**A release's signature decides nothing.** Under the rule above no reader takes a release for *unused* except
the door that made it, and that door decides from its journal. The signature is verified so that a forged release
is counted apart (`release_forged`); with the verification removed only the counters move. A release is written
only over the releasing door's own marker for that use: if the key holds anything else by then, nothing is
written over it, the use is not given back, and the journal still shows it.

**Not built, stated:**

- **Two doors admitting one grant at the same time** (critique plan D12). Two gateways that each read *never
  written* before either marker arrives both admit. A third gateway then sees whichever value won LWW — and if one
  of the two released its use, possibly that release, which it reads *used*. Stated, not prevented; the
  `FleetConsensus` scope is the offer for a grant that must not.
- **The tombstone horizon at a door that never recorded the use.** A second gateway has only the KV. A tombstone
  planted over a marker is collected after `default_ttl × propagation_window_secs × 10` seconds (3 000 s at the
  defaults), after which the key reads *never written* there; a grant valid longer than that (the cap is 3 600 s)
  can be presented once more at a gateway that did not make the first use. The door that made the use is not
  affected.
- **A member can spend a grant** by writing anything at its marker key before the first use: a refusal, which is
  availability and outside the owner-signed rule.
- **What a door's journal does not survive, stated.** A node restarted **under a new address** is a new door
  with an empty journal (the journal sits under the node's id): it reads uses the old address made from the KV
  only. An entry that does not decode is skipped, logged and counted (`GET /stats`
  `grant_use_journal_undecoded`), which forgets that use; a deleted
  journal file reads as empty. The journal is read whole at every start and never compacted. A build with
  `gateway` and `tls` and **without `compliance`** runs this path with no member-key view beyond the keys the
  node itself trusts (`trusted_keys`): a marker it cannot verify reads used and is counted `unverifiable`, and its
  own records verify under its own key — **untested**: the tests here are in a `compliance`-gated module.
- **The journal is not compacted**, and the signed markers and releases under `grant/` are not collected: both
  arrive with I4's collector. A use is about 200 bytes; a door forgets a use in memory 3 720 s after it (the
  grant's window cap plus two minutes).
- `consumed`, `revoked`, the request record, `issued` and `checkpoint` are unchanged (CR2's later PRs).

**Compiler and formats.** No public type, configuration field or wire frame changes (wire **v12**). The marker's
KV **value** changes; no existing on-disk file changes; one new file per persisting node. A node restored from a
backup taken before a use reads that use from the KV marker only.

**Check:** `curl -s http://NODE:PORT/stats | jq .grant_use` shows the eight
readings; after a call under a grant, `ls BASE_PATH/NODE/grants/uses.journal` exists on the node whose door
admitted it; and presenting the same grant again at a second gateway is refused *already used at gateway* whether
or not another member has first deleted the marker's key.

**Code:** `src/agent/grant_use.rs` (`reads_used`, `record_use`, `release_use`, `GrantUseLedger`),
`src/agent/http/authz.rs` (the claim in `Settling::finish`, `release_unspent_grant_claim`),
`src/agent/state_machine.rs` (`write_owned_kv_reporting`). Tests: `src/agent/grant_use_tests.rs`.

## 107. A carry asks where each acceptance was made, behind `consensus_record_acceptance_group`; off by default (2.41.0, critique plan CR30, #787)

*Numbered 107: §105 and §106 were taken by #785 and #786.*

A migration (§34) moves who decides from a retired electorate to its successor by carrying each slot the retired
one may have decided. **When the two electorates share a member, the successor could decide a value the
predecessor had outvoted.** The shared member has one acceptor record per slot; it answered the carry's prepare
with the acceptance it made in the predecessor; and if that acceptance had lost there, the carry's promise quorum
was that member and the carrier, and neither yet held the record of the predecessor's decision, the carry adopted
it. Found by the consensus model (CR10) on 2026-11-14 and reproduced on real nodes. Affected: every release with
the migration, 2.33.0 on.

- **What every node from 2.41.0 on does, whatever its configuration.** It keeps, beside each acceptance in memory, the
  electorate group it was made in (or that it was made in none). It reads a new acceptor record tag, `0x05`,
  beside the older ones. And it answers a carrier that asks where its acceptance was made — two consensus
  messages appended after every earlier one, `CarryPrepareTagged` and `PrepareAckTagged`. It reports what it
  holds, unfiltered, with the group as far as it knows it.
- **What 2.41.0 changes by default: nothing you can observe.** A node with the switch off writes the records
  2.40.1 wrote and runs its own carry with the messages 2.40.1 sent. The gap stands, and is detected as before:
  the carry is counted (`mycelium_electorate_carry_conflicts_total`, `commit_conflicts`) and the completion names
  the slot under `conflicts`.
- **The switch: `consensus_record_acceptance_group = true`** (env `GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP`; a new
  public field of `GossipConfig` — an exhaustive struct literal breaks, `..Default::default()` does not). On a node
  it does two things:
  1. its acceptor **writes** the group into its durable record (`0x05`), so the group survives a restart;
  2. its own carry ballots **ask** for the group and decide by it.
- **The rule a carry that asks applies** — over its whole promise quorum, its own memory included:
  - every reported acceptance was made in a group of the successor's **lineage** — the successor, its
    predecessors, theirs, and so on, as far as the carrier holds each one's verified electorate → the carry hears
    those made **in the successor** and no other. That is the sound rule: ballot numbers of two groups do not
    compare;
  - any reported acceptance is of unknown group, was made outside every group, or names a group outside the
    lineage → the carry hears **all** of them, as 2.40.1 did. (A non-exclusive slot can be proposed on an
    unrelated electorate group, and such an acceptance can have replaced one made in the successor on a shared
    member — as a cluster-scoped one can. An ancestor's cannot: a member answers a carry only once the direct
    predecessor's retirement is visible to it, which closes the predecessor there. For an older ancestor that
    relies on its retirement record having reached the member by gossip, which the carry does not check.)

  So a carry that asks is never worse off than one that does not, and is right once nothing in its quorum is
  unknown. (An earlier draft filtered at the acceptor, which hid a shared member's recorded copy of the chosen
  value while another member's unrecorded, outvoted acceptance was still heard — worse than 2.40.0 in a trace
  2.40.0 gets right; #787's review, F1.)
- **Where to turn it on:** on **the node that runs `complete_migration`** (that is what asks) **and on every
  member of both electorates** (that is what keeps the group across a restart). A member with the switch off
  still answers with the group it has in memory; after a restart it answers "unknown".
- **Turn it on only when every node runs 2.41.0 or later, and do not downgrade below 2.41.0 afterwards.**
  - A carry that asks needs a strict majority of the successor at 2.41.0 or later: an older member ignores the
    question, and the carry times out rather than decides.
  - A node at 2.40.1 or earlier reads a `0x05` record as no record: restarted over one it has forgotten that promise and
    acceptance. With the switch on **every** acceptance is written `0x05` — cluster-scoped slots and an
    electorate's own genesis and retirement slots included — so a downgrade forgets all of them. 2.40.1's guard
    (`cons.acceptor_memory`) does not help: it cannot decode a peer's `0x05` copy of the node's own record either,
    so it is blind to exactly these slots.
  - Turning the switch off again stops the writing. A record already `0x05` stays so until its slot is next
    written; that write is the older shape **and drops the group for good**, while memory keeps it until the next
    start — so the acceptance turns from "named" to "unknown" at a later restart, with no configuration change.
- **It becomes the default one MINOR after 2.41.0.** The default is off now so that a fleet mid-upgrade, or one
  that rolls back to 2.40.1 or earlier, loses nothing.
- **What an acceptance of unknown group costs.** An acceptance made before its node ran 2.41.0, or one whose node
  restarted with the switch off, has no group. A carry whose promise quorum reports one hears everything: for that
  ballot the migration is exactly as exposed as before, never more. The switch protects carries whose quorum
  holds only acceptances made, and kept, under 2.41.0.
- **Not done, on purpose: guessing the group at start.** A slot is tagged with a group at any claim, a promise
  included, so "this slot is tagged with one group, therefore its acceptance was made there" is false for an
  acceptance made elsewhere before a successor's prepare tagged the slot. A wrong guess would make a predecessor
  acceptance count as the successor's.
- **Three more things the default leaves, each pinned by a test.** A carrier with the switch off carries as before
  whatever the members record. Where the carrier already holds the predecessor's decision record, the carry does
  not decide the outvoted value: its own acceptor refuses its proposal, and a majority of the successor is left
  holding the outvoted value. The same on a re-carry, where a shared member's predecessor acceptance sits above
  what the successor's first carry decided. With the switch on at the carrier and every report named, none of the
  three happens. *Corrected 2026-12-15:* this said the completion run then returns *not decided* however often it
  is run. That holds only when the carrier reads its own refusal before the shared member's vote; then no commit is
  attempted. When the vote is read first, the commit is refused at the live record and the run completes, with the
  slot counted as a conflict. Since §228 that is true in both cases, including where the record is the value the
  carry set out to carry. No second value is decided in either order. CI met the vote-first order under load in
  `with_the_group_unrecorded_a_recarry_decides_nothing_new_and_leaves_the_predecessors_acceptance_accepted` (then
  named `…_cannot_complete_…`); each order is forced by its own test.
- **An ordinary proposal after the completion is not filtered.** What protects it is a promiser's live decision
  record (the proposal ends `Superseded`) and that every successor ballot is above every predecessor ballot the
  manifests reported — the carry starts above them. A shared member holding a predecessor acceptance above that
  (two of this section's tests build one, with a test seam) is then stopped by the record alone.
- **Until every shared member and the completing node have the switch on:** migrate between electorates that
  share no member, or wait for the fleet to converge on the predecessor's decisions (every member reads each
  decided slot) before retiring it.
- **A manifest is unchanged.** A retired member still reports its current acceptance for a slot when an earlier
  carry made it in the successor: it has one record, and leaving the entry out could lose a value the predecessor
  chose. The carry proposes it and the successor's own phase 1 decides.
- **An acceptor record is not signed** ([owner-signed records](../wiki/dev/owner-signed-records.md)): a member can
  overwrite another's. A copy of a node's own record naming another group for the acceptance it holds is counted
  (`mycelium_acceptor_guard_total{event="group_rewritten"}`) and written back from memory — except on a slot the
  guard has withheld, whose record is the repaired one and is left alone. The write-back is an ordinary
  last-writer-wins write: a rewritten copy stamped ahead of the node's clock, within the drift bound, wins until
  the clock passes it (critique plan CR13 counts such a stamp today and refuses it later). A rewritten copy that
  wins, or one that lands while the node is down, is read at its next start as it stands, and — naming an ancestor
  of the successor — can hide a successor-made acceptance from a carry.
- **A fix to the acceptor guard** (`cons.acceptor_memory`, since 2.32.0; #787's confirm round, H1). When a peer's
  copy of a node's own record shows a promise the node forgot, the guard withholds the slot and writes a merged
  record. A second such copy — lower than the first, still above memory — was merged with memory alone and written
  over the first repair (`{5,5}` repaired, then `{3,3}`), so the promise at 5 was lost at the next start. Now the
  record already on the key is merged in as well, and a repair never lowers it. Nothing to do; no configuration.
- **The warning's text changed**, not its counters: it no longer says two values "were chosen" for the slot when
  the carry itself chose the second.
- **Wire v12 is unchanged.** Two variants are appended to the consensus message; the existing ones are untouched.
- **Code:** `src/consensus.rs` (`MadeIn`, `carry_hears`, `ConsensusEngine::made_in` / `asks_tagged` /
  `acceptor_record`, `prepare_slot_tagged`, `encode_acceptor`, `ConsensusMsg::CarryPrepareTagged` /
  `PrepareAckTagged`, `ConsensusEngine::lineage`), `src/agent/migration.rs`, `src/agent/acceptor_guard.rs` (`group_rewritten`),
  `mycelium-core/src/config.rs`. Tests: `src/lib_tests.rs` — the ten from
  `a_carry_decides_what_the_predecessor_decided_whatever_an_overlapping_member_holds` to
  `with_the_group_unrecorded_a_recarry_decides_nothing_new_and_leaves_the_predecessors_acceptance_accepted` (renamed
  2026-12-15, with four forced-order tests beside the two),
  `a_carry_that_asks_starts_each_ballot_from_the_envelope_it_carries`, and the reviewer's seven (`rev787…`); `src/consensus.rs` (`an_acceptor_record_carries_the_group_its_acceptance_was_made_in`,
  `a_restarted_acceptor_keeps_the_group_and_reports_it`,
  `a_carry_hears_the_successors_acceptances_only_when_every_report_names_its_group`,
  `rev787_an_unrecorded_acceptance_encodes_as_2_40_did_byte_for_byte`); `src/agent/acceptor_guard.rs`
  (`rev787_a_forged_made_in_is_counted_and_put_back`). Design: `docs/design/consensus-electorate.md` §8.3 (iii),
  §8.5, §8.6.

## 108. An enforcing provider decides a hosted capability's kind, `cap.invoke/{ns}/{name}` (2.41.0, the decision of 2026-11-14)

*Numbered 108 because an open pull request (#787) holds §107 at the time of writing; the sections are in order
once it merges.*

A hosted WASM component is served on the RPC kind `cap.invoke/{ns}/{name}` (`mycelium-wasm-host`,
`cap_invoke_kind`). The kind reached `rpc_rx`, where the provider check ran and returned at once, because the kind
was not protected work: on a node with `with_provider_enforcement` or `[authority]` — a stem, typically — any
member's direct `rpc_call` of it ran the component with no evaluator decision, no mandate assessment, no cohort
admission and no provider record, while `/mcp` decided the same component as a tool (#785's review; §105 listed it
*not built*). The family is now protected work **at the provider**.

**Who is affected:** a node that has **both** provider enforcement (or a cohort budget) **and** a hosted
component that members call directly — `rpc_call(provider, "cap.invoke/{ns}/{name}", …)`. A node without
enforcement and without a cohort budget is unchanged at this door: the same replies, byte for byte, and no
record. A call through `/mcp` is unchanged everywhere. **One change reaches every node, enforcing or not:** a
member's own `mcp.invoke` that carries no `arguments` member is handed to its tool as `{}`, where it was `null`
(*Decided is handed*, below). No template, example or stem default in this repository turns enforcement
on over a hosted capability that members call directly (the co-op examples that call `cap.invoke/route/optimize`
run without it).

- **Your provider's policy now decides the call**, on the capability the **kind** names:

  | Namespace | Operation | Resource | Arguments |
  |---|---|---|---|
  | `tool` | `tools/call` | `tool:{name}@{provider}` | the payload as JSON |
  | any other | `cap.invoke` | `cap:{ns}/{name}@{provider}` | the payload as JSON |

  The principal is `node:{sender}` for a member's own call. **A policy with no rule that permits the call now
  refuses it** (`authority_not_established`: no allowance matches; a prohibition answers `action_denied`), where
  the component ran before. Add the rule before upgrading: in code
  `Rule::new("node:{caller}", "cap.invoke", "cap:{ns}/{name}@{provider}")` with `map_action("cap.invoke", "*")`
  on the evaluator; in a unit file a `[[rule]]` with `actor = "node:<the caller's address>"` (or `actor = "*"`),
  `operation = "cap.invoke"` and `resource = "cap:{ns}/{name}"`. **The actor is the calling node, not a unit's
  principal**: a member's call is `node:{sender}` and `[authority]` matches actors exactly, so a rule whose actor
  is the requirer's unit principal — the one `wire-check` reads — does not admit it.
  The refusal is `rpc_rx`'s, `{"error", "reason", "data"}`, in place of the component's answer.
- **The `tool` namespace is decided as the tool it is.** A `tool/{name}` component is also the MCP tool `{name}`,
  and a direct call of its kind is decided under the operation, resource and arguments the MCP tool loop decides
  for that tool. A rule that admits a principal to `tools/call` on `tool:{name}` admits it at both doors, and no
  other rule is needed; a rule that admits only gateway clients (`token:…`, `oidc:…`) refuses a member's direct
  call **sent as the member** — unframed, or under its own self envelope — which it did not before. A mandate
  whose possession proof is over the tool call's operation, resource and arguments digest is established on a
  direct call of the same tool with the same arguments, and not with others (tested end to end).
  **"As the member" is the bound**: a member that holds a node key can frame an envelope naming a key-less
  client principal, at this door as at every provider door ([`key-less-principal-is-bound-to-its-gateway`](../operations/what-is-proven.md#key-less-principal-is-bound-to-its-gateway)), and a bare frame's `sender` is
  whatever the frame says. A rule for a key-less client is therefore not proof against a dishonest member here
  either; a client that signs its calls (I1) is.
- **Decided is handed, at both doors.** At the MCP door the node parses the call once, decides on the parsed
  `arguments` and hands the tool that same value — so a repeated object key is read one way (the last), by both.
  **An `mcp.invoke` that reaches the provider with no `arguments` member is now handed to its tool as `{}`, the
  value it is decided on; the handler used to be handed `null`.** That is a member's own `mcp.invoke` (a direct
  `rpc_call`), for every tool the node serves through the tool loop or the external-server bridge (which is now
  sent `"arguments": {}`), with enforcement on or off. A call that carries `"arguments": null` is decided on
  `null` and handed `null`, as before — and that is what the gateway's `/mcp` sends for a client's call with no
  `arguments`, so a call through `/mcp` is unchanged. **A client signature is checked against the same value**
  (`client_sig::binding_of`): for an `mcp.invoke` that reaches the provider with no `arguments` member, the
  signature must be over `{}`, where it was checked over `null`. No shipped client is affected: both SDKs'
  `McpClient.call_tool` / `callTool` send `"arguments": {}` when given none and sign that, the Rust
  `ClientSigner::sign_tools_call` takes its arguments explicitly, and through `/mcp` the gateway checks the
  signature and forwards an explicit value, which the provider reads as sent. Only a member that relays a client's
  signed call with the member removed sees it: a signature over `null` is now refused `client_signature_invalid`.
  At the direct door the component is handed
  the payload's bytes, so **a JSON payload that repeats an object key, at any depth, is refused `malformed_call`
  at an enforcing provider**: the provider would decide on the last value while a guest's parser might keep the
  first. Only a payload that parses as JSON as a whole is asked: one that is not — a repeated key followed by
  `1e400`, or a lone surrogate — is carried as `{"payload_b64"}` like any other bytes.
  With enforcement off nothing is decided on the payload and it is not refused.
- **Behaviour change under `[authority]`: a bare `cap:{ns}/{name}` rule is qualified to the node**, as a bare
  `tool:`, `skill:` and `prompt:` are. No rule could match the form before (nothing presented it), so no unit
  changes meaning; `provider (cap.invoke)` joins the doors `[authority]` maps and reports.
- **The resource is read from the kind, never from the envelope's claim.** A caller cannot have a call decided on
  one capability and run another, and a member's own call — which carries no claim — is not refused
  `resource_unnamed`. A kind under `cap.invoke/` that names no capability (an empty namespace or name), or whose
  namespace or name holds `@`, is refused `malformed_call`. **This is the derivation for the family**, so an
  application that serves a `cap.invoke/…` kind through its own `rpc_rx` loop under provider enforcement is
  decided the same way; before, such a kind was not decided at all unless the operator listed it in
  `protected_rpc_kinds`, and then on the envelope's claim. **If you listed a `cap.invoke/…` kind in
  `protected_rpc_kinds`**, its rule named the kind as the operation and the claimed resource; rewrite it to the
  table above, or the call is refused (the listing itself can stay: it still stops a component's `mesh.emit` of
  the kind and the gateway's routes).
- **A payload that is not JSON** is carried as `{"payload_b64": "<base64>"}`, as an operator's protected kind's
  is. **What an arguments digest does not tell apart at this door:** a JSON payload of exactly that shape and the
  bytes it encodes, which derive the same arguments; and, by design, JSON texts that RFC 8785 writes alike —
  `{"n":1}`, `{"n":1.0}` and `{"n":1e0}` have one digest, as do two decimals that round to one double
  (`0.1` and `0.1000000000000000055`), two orders of the same keys or two spacings — while
  the component is handed the bytes as sent. A repeated key is refused (above). An empty payload is not JSON.
- **With enforcement on and no evaluator the call is refused** (`no_evaluator`), as every protected kind is. An
  evaluator built in code must map the operation (`map_action("cap.invoke", "*")`), or the call is refused
  unmapped.
- **With a cohort budget and enforcement off** no policy is consulted, but a direct call now takes its caller's
  place in the budget for as long as its serve loop holds the request, and is refused `at_capacity` when the pool
  is full. Before, the family was outside the budget. A call through `/mcp` holds one place, the client's, as
  before: the bridge's own hand-over takes none.
- **A cancellable rule** behaves as §104 says for every protected kind: a member's own call carries no `call:`
  mandate and is refused `call_mandate_not_established` (`no_envelope` unframed, `no_call_mandate` framed). Do not
  declare one for a hosted capability yet.
- **What a cancel or a lapse stops at a hosted component, exactly.** A guest call that has begun runs to its end
  or to the host's deadline: nothing interrupts it, through either door. A tool call through `/mcp` that is still
  **queued** behind another guest call when its handler has gone — its 30 s wait elapsed, its authority lapsed, or
  it was cancelled — is not begun: the serve loop skips it. A **direct** call that is queued is still run when its
  turn comes: its request holds its admission until it is answered, and the serve loop does not race the
  authority's lapse.
- **The wasm host's MCP bridge no longer calls its own node.** The tool handler of a `tool/{name}` component made
  an `rpc_call` of `cap.invoke/tool/{name}` to the node it runs on; once the family is decided that second leg
  would have been decided again, as `node:{self}`. It now hands the admitted arguments to the component's serve
  loop over a channel inside the process. What changes for an operator: the bridged call is no longer a signal —
  a receiver or tap a member registered on `cap.invoke/tool/{name}` does not see calls that arrive through `/mcp`
  (it sees direct calls, as before), and the arguments of a tool call are no longer emitted on the mesh for the
  node's own id. Its answers are unchanged, and so is its timeout (`bridge: rpc call timed out — no reply from
  target` after 30 s). **One error is new**, `bridge: the component is no longer served`, answered at once when
  the install's serve loop has gone, where the old bridge waited out its 30 s. **There is no
  exemption for "a call from this node"**: a frame that names the provider as its sender is decided as
  `node:{provider}`.
- **Unchanged:** the gateway's routes still refuse the family (`403 protected_kind`, §103) — a client reaches a
  hosted component through `/mcp` only; `is_protected_kind` still answers for the exact-kind list alone, so a
  component's `mesh.emit` of a `cap.invoke/…` kind its host listed with `with_emit_kinds` is still sent (and is
  decided, at the provider that receives it, as `node:{the emitting node}`); the `ot` requirement (I5) already
  counted the family.
- **Compiler:** two public items are new, `HOSTED_CAPABILITY_OPERATION` (`"cap.invoke"`) and
  `hosted_capability_of(kind) -> Option<(&str, &str)>`. `is_protected_kind` is unchanged. No configuration field,
  no wire change (wire **v12**), and no ordering between nodes on upgrade: the change is local to each provider.
- **Not built:** `bulk_serve` and a raw `signal_rx` receiver run no check for this family either (§105's items 2
  and 3); an HTTP client still has no route to a hosted capability outside the `tool` namespace (CR29); the
  payload carries no causal fields, so the exposure policy reads a direct call as a root.
- **`wire-check`'s authority overlay reads the `cap.invoke` shape** (closed 2026-11-18, §122 below;
  [ledger](../operations/what-is-proven.md#wire-check-reads-a-hosted-edge-as-its-provider-decides)). Until then it
  read every edge as a skill (`skill.invoke` on `skill:{ns}/{name}`) or a tool (`tools/call` on `tool:{name}`), and
  was wrong in both directions for a hosted capability outside the `tool` namespace: it reported `unauthorisable
  edge` for a governed requirer whose only rule was the `cap.invoke` one above, and it reported an edge clean on a
  `skill.invoke` (or `tools/call`) rule that an enforcing provider hosting the capability never consults — the
  repository's own co-op fixture was the instance. It also read a rule's actor as a unit principal, where the
  provider sees `node:{sender}`. For an edge whose provider is a hosted component it now reads the rules of the
  units that could host it, for the calling node, as the provider built from the declaration does; §122 is what an
  operator sees. For an edge to a deployed provider the older reading stands, an open row on the ledger.
- ***Check:*** on an enforcing stem that hosts `route/optimize` and has no rule for it, a member's
  `rpc_call(stem, "cap.invoke/route/optimize", payload)` returns
  `{"error": "…", "reason": "authority_not_established", …}`, and the stem's evidence journal (the file
  `[authority].journal` names; `read_evidence_journal`) holds a `provider` decision on `cap:route/optimize@<stem>`
  whose subject is `node:<the member's address>`. After adding a `[[rule]]` with
  `actor = "node:<the member's address>"` (or `"*"`), `operation = "cap.invoke"`,
  `resource = "cap:route/optimize"` to the stem's unit, the call answers. A rule whose actor is a unit's principal
  does not.
- **Code:** `src/agent/provider_enforcement.rs` (`protected_here`, `derive`), `src/agent/mod.rs`
  (`hosted_capability_of`, `HOSTED_CAPABILITY_OPERATION`), `src/agent/declared_authority.rs` (`plan`, `doors`),
  `src/agent/mcp.rs` (`decided_arguments`), `mycelium-wasm-host/src/runtime.rs` (`serve_loop`). Tests:
  `src/agent/hosted_capability_door_tests.rs`, `a_bridged_call_nobody_waits_for_is_not_begun`
  (`mycelium-wasm-host/src/provisioner.rs`),
  `mycelium-wasm-host/tests/hosted_capability_enforcement.rs`,
  `a_bare_cap_resource_is_qualified_to_this_node` (`src/agent/declared_authority_tests.rs`).

## 109. `GossipConfig`, `TlsConfig`, `GatewayTlsConfig` and `OidcConfig` are `#[non_exhaustive]`: build one with `default()` and assignment (2.41.0, critique plan row CR12)

**A source break, once, for a struct literal of any of the four** — the replacement for entry 7's "it breaks at
3.0.0", brought forward to the MINOR that carries wave 1b (the maintainer's decision D3, 2026-11-12; the three
siblings on the maintainer's yes, 2026-11-14). Every MINOR has added fields to these structs, and each addition broke
an exhaustive literal (entries 32, 35 and 48 and §§78–97 name them). From this release a field added in a MINOR
breaks nothing, so the *Will the compiler tell me?* note "`GossipConfig` gained a field (an exhaustive literal
breaks)" is not written again for these four.

**Who is affected:** Rust code **outside `mycelium-core`** — the `mycelium` crate's callers, every companion crate
and application — that builds one of the four with a struct expression. Both forms are refused (`E0639`): an
exhaustive literal, and a literal with `..Default::default()` (or any `..base`), which the earlier entries
recommended. Inside `mycelium-core` nothing changes. Reading a field, assigning a field, `Clone`, `PartialEq`,
`Debug` and the TOML / `serde` path (`GossipConfig::load_from_file`, `[tls]`, `[gateway_tls]`, `[oidc]`) are
unchanged, as is every default. A pattern that destructures one of the four outside `mycelium-core` needs a `..`.

**What to do:** start from `default()` and assign the fields you set. There is no builder (D3: a builder for 84
fields is a second API to keep true).

```rust
// before — refused from 2.41.0
let cfg = GossipConfig { bind_port: 7946, bootstrap_peers: peers, ..Default::default() };
cfg.tls = Some(TlsConfig { auto_cert_dir: dir.clone(), ..TlsConfig::default() });

// after
let mut cfg = GossipConfig::default();
cfg.bind_port = 7946;
cfg.bootstrap_peers = peers;
let mut tls = TlsConfig::default();
tls.auto_cert_dir = dir.clone();
cfg.tls = Some(tls);

// the same for the other two
let mut gw = GatewayTlsConfig::default();
gw.cert_pem_path = Some("/etc/mycelium/gateway-cert.pem".into());
gw.key_pem_path = Some("/etc/mycelium/gateway-key.pem".into());
gw.bulk_ca_pem_path = Some("/etc/mycelium/gateway-ca.pem".into());
let mut oidc = OidcConfig::default(); // `compliance`
oidc.issuer = "https://login.example.com/".into();
oidc.audience = "mycelium-cluster".into();
```

Where the value is an expression, a block keeps it one: `cfg.tls = Some({ let mut t = TlsConfig::default();
t.auto_cert_dir = dir; t });`. Every literal in this repository outside `mycelium-core` — 265 of them in 112 files,
across the `mycelium` crate's modules and tests, the examples, the co-op examples, `mycelium-tls-free-tests` (the
gateway-free test crate had none) and nine companion crates — was rewritten this way in the same pull request, with the defaults and values unchanged.

**Will the compiler tell me?** **Yes** — every literal is an error (`E0639`, *cannot create non-exhaustive struct
using struct expression*), and a destructuring pattern without `..` is `E0638`. Nothing changes at runtime.

- ***Check:*** `cargo build` of your crate (all targets: `cargo test --no-run`) compiles. A remaining literal fails
  with `E0639` naming the struct; `grep -rnE '\b(GossipConfig|TlsConfig|GatewayTlsConfig|OidcConfig)\s*\{'` over your
  sources lists the candidates (a `fn … -> GossipConfig {` line is a return type, not a literal).
- **Code:** `mycelium-core/src/config.rs` (the four structs; each one's *Construction* doc-test pair, one that compiles
  and its `compile_fail` twin). Tests: those doc-tests, run by CI's `cargo test -p mycelium-core` lines (the
  `OidcConfig` pair under `--features compliance`). A doc-test is compiled as a crate of its own, so each pair is the
  outside caller's view.

## 110. A gateway can mint each call's `call:` mandate, behind `gateway_mint_call_mandates`; a door that cannot stop a running call refuses a cancellable one, an `rpc_rx` receiver unless it declares it stops; `GossipConfig` gained four fields (2.41.0, identity-and-lifecycle I4, PR 2)

*Numbered 110: §109 is critique plan row CR12's, built in parallel.*

§104 built the provider's half of a cancellable rule and said not to declare one until the gateways mint. This
release builds the gateway's half. **Nothing changes until you turn it on**: `gateway_mint_call_mandates` and
`collect_expired_records` default to `false`. The refusals at the doors below apply only under a cancellable rule,
which is new in this wave (§104).

- **New, off by default: `gateway_mint_call_mandates`** (env `GOSSIP_GATEWAY_MINT_CALL_MANDATES`). On, every
  protected call the gateway dispatches — through `/mcp`, `/a2a`, `/gateway/llm/*`, a companion's route — carries,
  in its caller envelope's `cm`, a `call:` mandate the gateway issues to itself for that one call (scope
  `call:c{n}`, `n` the envelope's id), with its possession proof and first checkpoint. Before the envelope is sent
  the gateway writes two records **durably** (on the WAL and fsynced, under `[persistence]`):
  `call/{gateway}/c{n}/checkpoint` and `call/{gateway}/c{n}/window` (the window's end, signed under
  `mycelium:call-window:v1\n`). An enforcing provider at this release admits the call under it and registers its
  work, so the gateway can cancel it. **This is what a cancellable rule needs**: with the gateways of a fleet
  minting, a `cancellable = true` rule stops refusing every call (§104) and admits the calls its gateways mint for.
- **What it costs.** Per protected call: three signatures at the gateway (the mandate, its checkpoint, the
  possession proof) and **two fsynced writes before the call is sent** — measured on loopback, an Apple M2 Max, SyncMode
  `Flush`, n = 20, two runs: **15.7 / 25.2 ms p50, 31.5 / 34.2 ms p95** added to the call's dispatch
  (`the_mints_records_are_on_disk_before_the_call_is_sent_or_nothing_is_sent`, printed); about 1 KiB more envelope
  against the 8 KiB cap; and two `call/` records in the KV, gossiped, until they are collected.
- **New refusal at the gateway: `call_mandate_not_durable`** (JSON-RPC **-32025**; HTTP **503** at a route that
  answers a dispatch refusal over HTTP). The two records are not on disk — the WAL refuses appends — so the call is
  **not sent**: a call the gateway could not cancel after a restart does not run. The grant a gateway claimed for it is
  given back, as for every refusal before dispatch. An envelope that fits the 8 KiB cap only without its `call:`
  mandate is refused `caller_context_too_large`, as before, and nothing of the mint is written.
- **Five new `GossipConfig` fields** (with `collect_expired_records`, above): `gateway_mint_call_mandates` (default `false`; refused by `validate()` under
  `gateway_caller_profile = legacy`, which carries no envelope); `call_mandate_ttl_secs` (default **300**, the
  window of each minted mandate — the most an uncancellable call runs; `validate()` refuses `0` and anything above
  `GRANT_TTL_CAP_SECS` = 3 600); `max_drain_secs` (default **300**: how long past its window a `call:` mandate's
  records are kept); `grant_retention_secs` (default **604 800**, 7 days: how long a grant's records are kept from
  its issue; `validate()` refuses anything below 3 600). Envs `GOSSIP_CALL_MANDATE_TTL_SECS`,
  `GOSSIP_MAX_DRAIN_SECS`, `GOSSIP_GRANT_RETENTION_SECS`. An exhaustive `GossipConfig` literal breaks (see §109).
- **The cancel.** This release builds the gateway's revoke — the call's next checkpoint, its term revoked,
  written durably — which a provider learns from the KV and acts on within its sweep (*F* / 20). **No door calls it
  yet**: A2A `tasks/cancel`, MCP `notifications/cancelled` and the cancel-forward RPC are the row's next PR. Until
  then a minted call is cancelled only at its window's end. Measured end to end on loopback, two nodes, *F* = 2 s:
  the client answered `cancelled` 82 ms after the revoke was written (the test asserts under 2 s).
- **How many calls a gateway holds.** It keeps each minted call in memory until its window's end + 2·skew, at
  most `MAX_ISSUED_CALLS` (262 144); at that bound it mints nothing more — the call goes without `cm`, counted
  `call_mints_refused` — so at the default 300 s window, swept each minute, a gateway mints for about 700 calls a second, sustained.
  A provider holds at most 65 536 windows from one gateway (§100), about 218 a second at the default window.
- **A cancel is acknowledged only once this gateway wrote it to disk.** The revoke answers that its checkpoint is on
  record from its own record of its durable writes, never from the KV, which the re-assertion below writes without
  an fsync (#794's review, K1); after a gateway restart it writes the checkpoint again.
- **The gateway re-asserts its checkpoint.** A minting gateway watches its own `call/{self}/…/checkpoint` keys; when
  one holds anything but what it wrote — another member's value, a tombstone, its own first checkpoint written back
  over the cancel — it writes its newest again, past that value's stamp, and counts it (`GET /stats`
  `call_checkpoints_reasserted`). What it holds is in memory: after a gateway restart nothing is re-asserted until
  the gateway mints again (§100's ledger row stands for that case).
- **A collector for the `call/` and `grant/` families — off by default, behind the new
  `collect_expired_records`** (env `GOSSIP_COLLECT_EXPIRED_RECORDS`; #794's review, K3: it first ran on every node
  with an execution authority). Nothing is deleted until an operator turns it on; on, the node runs it each minute.
  **Owner-only (the maintainer's decision of 2026-11-15: each agent's retention is a promise about its own records).**
  A node deletes, with a tombstone, only records its own agent wrote, each checked against this node's key first:
  - **as a gateway**, its own `call/{self}/…` pair, past its window's end + 2·skew + `max_drain_secs` (the window from
    its verified `window` record, or, with none, its verified checkpoint's issue + 3 600 s); and its own grant issue
    records — `issued` and `checkpoint`, signed under its key — past the later of the grant's window + 2·skew and its
    issue + `grant_retention_secs`;
  - **as a door**, the use markers and releases it signed (§106), past their `at_ms` + `grant_retention_secs` +
    2·skew — the same retention as the issuer's: the use is a statement about the same grant, and a retention of at
    least the longest window keeps it while the grant can be presented.

  **No node deletes another agent's record**: a member's or another gateway's `call/` pair, another issuer's grant,
  another door's marker. A record that does not verify under the key its path or body names is left alone, and,
  at a path naming this node, counted (`call_records_unverifiable`). **Unsigned records are never collected**: the
  request, `consumed`, `revoked` and `refused` carry no signature to check, so they stay — and so the holder's
  `GET /gateway/grants/request/{r}` keeps answering after its grant's signed records go: **`200`, `"state":
  "expired"`** for a request past its `expires_at_ms` with no `issued`, `refused` or `revoked` beside it (`revoked`
  while the unsigned revocation stands) — never `unknown_request`. What is kept to answer it: the request record
  itself. Signing the request and the issuer's other records, so their owners can collect them, is not built.
  **A minting gateway collects its own `call/` records whatever this switch says** (#794's round-2 review, C3):
  `gateway_mint_call_mandates` implies it — the gateway's promise about the records it writes, two per call, which
  would otherwise stay for ever. The `grant/` half needs `collect_expired_records`. **A door keeps its marker until
  the grant's own window ends** (+ 2·skew), whatever the retention (C2): `GrantVerifier` caps no `grant:` window,
  and the window is in the door's own **signed marker body** (`until_ms`, additive; §106's markers are unreleased,
  so no released marker lacks it): the door's collector judges its own marker from that body alone, with no need of
  its ledger or journal (#794's round-3 review, D3). A marker without the field — only from a build before it — is
  kept and counted (`GET /stats` `grant_markers_without_window`). The window is inside the signature: a marker whose window is stripped,
  moved or added does not read as the door's own. A release carries its use's window, taken from the held marker's
  own signed body. The door's journal entry carries the window too
  (`until_ms`, additive; its format pinned in `tests/fixtures/grant-use-journal/`). Counted: `call_records_collected`, `grant_records_collected`. A build
  without `compliance` verifies its own records under its own key, which is all it collects.
  **Never collected, stated:** unsigned `grant/` records (the request, `consumed`, `revoked`, `refused`); legacy
  markers (the timestamp form before §106); records whose owner does not run the collector; and a departed
  gateway's `call/` pairs, which no other node may delete. Signing the unsigned four (the request, `consumed`,
  `revoked`, `refused`) so their owners can collect them is plan row **I4a** (`docs/plans/identity-and-lifecycle.md`,
  agreed 2026-11-15, not yet buildable); their *Does not hold* rows are in the
  [owner-signed inventory](../wiki/dev/owner-signed-records.md#grants-mandates-and-cancellation). ***Check:*** with it off (the default), `GET /stats`
  `grant_records_collected` and `call_records_collected` stay at 0.
- **Not collected, stated:** every unsigned `grant/` record (above); every record another agent wrote; and the
  door's own grant-use journal (`grants/uses.journal`, §106), which is still read whole at
  every start and never compacted — I4's collector leaves it as it is, and its compaction is not built.
- **New refusal at a provider: `door_cannot_stop`** (JSON-RPC **-32031**, `data.reason` `authority_not_established`,
  `data.detail` `door_cannot_stop`, the door's stable name in `data.door`). The maintainer's decision of
  2026-11-15: until the row's next PR builds their stop, a door that cannot stop a running call **refuses a call
  under a cancellable rule**, so a cancel never claims to stop work it cannot. The doors:
  - `bridged_mcp` — an **external MCP server's** tool, bridged with `connect_mcp_server`;
  - `sdk_serve` — a kind served to an **SDK agent** over `GET /gateway/rpc/serve/{kind}`;
  - `hosted_capability` — a **hosted component's** kind (`cap.invoke/{ns}/{name}`) through `rpc_rx`;
  - `unstoppable_mcp_tool` — a tool registered with the new **`McpHandle::register_mcp_tool_unstoppable`**, which
    the wasm host now uses for its bridge (a begun guest call is never interrupted).

  **A cancellable rule over an external MCP tool, an SDK-served kind or a hosted component stops working until the
  next PR** — every call it permits is refused there, with nothing forwarded, streamed or run, `execution: none` in
  the journal and a claimed grant given back at the provider. Under any rule that is not cancellable these doors
  serve as before. Counted: `mycelium_provider_door_cannot_stop_total{door}` (feature `metrics`).
  - `rpc_rx` — an **`rpc_rx` receiver that has not declared it stops** (the maintainer's decision of 2026-11-15:
    an agent promises only its own behaviour). A cancel stops an `rpc_rx` call only if the receiver's loop races
    `RpcRequest::authority_lapsed()`, and only the receiver can say it does: **new, additive,
    `RpcRequestRx::stops_when_authority_lapses()`** — `service().rpc_rx(kind).stops_when_authority_lapses()` —
    declares it. A declared receiver is served a cancellable call; an undeclared one is refused it. A hosted
    component's kind keeps its own name (`hosted_capability`): the wasm host's loop makes no such promise.
- **Who is affected by the `rpc_rx` refusal: nobody shipped.** Cancellable rules are new in this wave (§104), and
  under any other rule an undeclared receiver is served as before. In-tree, no shipped receiver races
  `authority_lapsed()`, so none declares: the examples' and `skillrunner`'s `skill.invoke` loops, the companions'
  receivers (`mycelium-blackboard`, `mycelium-tuple-space`, `mycelium-guardrails`, `mycelium-reason`'s blob server,
  `mycelium-wiki`), the wasm host's serve and artifact loops, and the node's own `replica_sync`. A cancellable rule
  over any of their kinds refuses every call until they are made to stop and declare (later work). The two
  in-tree test loops that race it declare.
- **The promise is assessed, not enforced.** A declared receiver that answers a call more than
  **`LAPSE_ANSWER_GRACE_MS` = 1 000 ms** after the call's authority lapsed (from the sweep's request to stop — the
  moment `authority_lapsed()` resolves — to the reply) is counted: `GET /stats` `rpc_rx_answered_after_lapse`, by
  kind, and `mycelium_rpc_rx_answered_after_lapse_total{kind}` (feature `metrics`). **What it measures:** a reply
  sent late after the stop was asked. **What it does not prove:** that the work went on (a receiver may stop and
  answer late), or anything about a receiver that never answers, whether it stopped or not. A reply racing the
  cancel inside the grace is not a broken promise and is not counted. Nothing is refused because of the count.
  **A declared receiver's stop is recorded as confirmed even when the counter shows it answered late**: the
  confirmation is the receiver's own promise, the counter the node's assessment of it.
- **`mycelium-reason`: a cancelled call is final.** The router read any error reply as a failed attempt and tried
  the next provider — a new envelope and a new `call:` term the cancel does not cover, so a cancelled call would
  run again. It now stops at a reply with `data.reason` `cancelled` (stopped while it ran) or `data.detail`
  `call_mandate_not_established` with `data.cause` `revoked` (cancelled before it ran), with the new
  `RouteError::Cancelled { provider, detail, failures }` — an exhaustive `match` on `RouteError` breaks, so
  **`mycelium-reason` needs 0.12.0 at release** (`RouteError` is not `#[non_exhaustive]`) — answered `409`
  (`error: cancelled`) by `/gateway/reason/route` and the OpenAI-compatible façade. `data.reason` `cancelled` is also
  what the provider answers when the **caller's own mandate** lapses while the call runs; the router stops on that
  too, as it should: a retry would run under the same lapsed mandate.
- **Neither SDK maps the new answers yet.** `mycelium-py` and `mycelium-ts` see `call_mandate_not_durable` (-32025),
  `door_cannot_stop` and a router's `409 cancelled` as generic errors; mapping them is later work.
- **A tool registered with the default `register_mcp_tool` is presumed stoppable**: the loop drops the handler's
  future on a lapse, and that stops what the future does — not work the handler spawned for itself (a task, a
  thread, a remote request already sent). A tool whose handler hands work off registers with
  `register_mcp_tool_unstoppable`. The same holds of an `rpc_rx` receiver's declaration: it is the receiver's word.
- **A stop is recorded as confirmed only where the agent doing the work promised to stop** (#794's review). At a
  door that cannot stop a call, or an undeclared `rpc_rx` receiver, the cancelled work's drop is recorded as a
  release: `confirmed_ms` none and `acknowledged_ms` only if the work acknowledged. Before, every drop of cancelled
  work recorded a confirmed stop, including work that had run to its end.
- **The give-back on `call_mandate_not_established` is still not honoured at the gateway** (§104). It needs every
  provider that bridges an MCP server at a version that rewrites a server's reply in that shape — this release and
  later — and no release has yet stated that floor. Unchanged here.
- **Mixed versions.** A gateway that mints in front of a provider at 2.40 or before: the provider keeps `cm` among
  the envelope's unknown fields and runs the call unregistered — not cancellable, and not refused. A provider at
  this release behind a gateway that does not mint: a cancellable rule refuses as §104 says. Turn the mint on once
  every provider a gateway reaches is at this release.
- **Compiler:** `GatewayDispatchError` (`#[non_exhaustive]`) gained `CallNotDurable`; `McpHandle` gained
  `register_mcp_tool_unstoppable`; `RpcRequestRx` gained `stops_when_authority_lapses`; the constant
  `LAPSE_ANSWER_GRACE_MS` is new; `GossipConfig` gained the four fields above; `mycelium-reason`'s `RouteError`
  gained `Cancelled`. Wire **v12** unchanged; the `call/` records are new values under a prefix §100 already owns.
- **Check:** with `gateway_mint_call_mandates = true`, `curl -s http://GATEWAY:PORT/stats | jq '{call_mints, call_mints_refused, call_checkpoints_reasserted, call_records_collected}'`
  shows the mints after a protected call, and `call/node:GATEWAY/` holds its two records; a cancellable rule over a
  bridged tool answers `door_cannot_stop`.
- **Code:** `src/agent/call_issuer.rs` (`mint`, `record`, `revoke_call`, `reassert`, `collect`),
  `src/agent/gateway_caller.rs` (`frame_minting`, `gateway_rpc_call_with_mandate`), `src/agent/provider_enforcement.rs`
  (`Door`, `derive_call`), `mycelium-core/src/config.rs`, `mycelium-reason/src/route.rs` (`is_cancelled`). Tests:
  `src/agent/call_mint_tests.rs`, `the_doors_that_cannot_stop_a_call_refuse_one_under_a_cancellable_rule_by_name`
  (`src/agent/call_admission_tests.rs`, with `an_undeclared_rpc_rx_receiver_is_refused_a_cancellable_call_and_served_a_plain_one` and
  `a_declared_rpc_rx_receiver_is_served_and_stopped_and_one_that_ignores_the_lapse_is_counted`), `a_cancelled_call_is_not_retried_on_the_next_provider`
  (`mycelium-reason/tests/reason.rs`).

## 111. `ca_cert_pem` must hold exactly one certificate; `tls ca` names the fleet and the generation; a certificate's issuer is its CA's subject (2.41.0, identity-and-lifecycle I2, PR 1)

*Numbered 111 because open pull requests hold §109 (#793, CR12) and §110 (I4's PR 2) at the time of writing; the
sections are in order once they merge.*

**A fleet root file holding more than one certificate is refused at start.** `[tls] ca_cert_pem` names the fleet's
root, and so does `{auto_cert_dir}/ca-cert.pem` on a node started from a pre-issued `cert_pem` (where `mycelium tls
issue` tells the operator to copy it). Until this release the node read the **first** certificate of the file and ignored the rest without a word
(`pem_cert_to_der`), so a file of two roots trusted one. A CA succession widens a node to two roots, and that must
never be written this way, so the file is now refused, naming `tls.ca_cert_pem`, the path and the count
(`ca_cert_to_der`, `mycelium-core/src/tls.rs`).

- **Who is affected:** a node whose `ca_cert_pem` file — or, on the `cert_pem` posture with `ca_cert_pem` unset, whose
  `{auto_cert_dir}/ca-cert.pem` — holds a second certificate. No deployment can rely on it: it was ignored.
- **What to do before upgrading:** keep only the first certificate in the file — the one the node trusted — for
  example `openssl x509 -in ca-cert.pem -out ca-cert.one.pem` (it reads the first certificate) and point
  `ca_cert_pem` at the result ([cert rotation § Succeeding the fleet CA](../operations/cert-rotation.md)).
- **Unaffected:** `cert_pem`, which may hold a chain (its first certificate is the node's); the `ca-cert.pem` of a
  node that holds its CA key on-node (no `cert_pem`, no `ca_cert_pem`), which is that node's own CA. The skillrunner
  passes `ca_cert_pem` through unchanged and is refused the same way.
- Test: `a_multi_certificate_ca_cert_pem_is_refused_by_name_and_a_cert_pem_chain_is_not`
  (`mycelium-core/src/tls.rs`).

**`mycelium tls ca` gives a CA the subject `CN=Mycelium fleet <16 hex> CA generation 0`.** Every CA before this
release carried rcgen's default subject (`CN=rcgen self signed cert`), so two fleets' CAs shared a name, and a
certificate from the wrong fleet was refused as `BadSignature` (the chain is found by **name**, then the signature
fails). A minted CA's subject now names a fleet id drawn at the mint and the CA's generation, and the same
certificate is refused as `UnknownIssuer`. A node's own on-node CA keeps the default subject.

**A certificate's issuer name is its CA certificate's subject.** `tls issue`, `tls issue --client` and a node with
its CA key on-node rebuilt the signing CA from fixed parameters, which wrote rcgen's default issuer name whatever
the CA's certificate said. They now read the subject from the CA certificate and write it, byte for byte, and
refuse — naming the reason — a CA whose subject is not one commonName `UTF8String` (`signing_ca`,
`issue_checked`). For every CA already deployed the issuer name is the one written before, so **nothing changes for
an existing fleet**.

- **Mixed versions:** a CA minted by this release must be used for issuance only by this release. An older
  `tls issue`, or an older node with that CA's key in its directory, writes the default issuer name, and the
  certificate chains to no root (`UnknownIssuer` everywhere). A CA minted by an older release is issued under
  correctly by either. Verification is unchanged in either direction: an older node trusts a CA minted by this
  release as a root, and verifies the certificates this release issues under it.
- Tests: `two_minted_cas_have_distinct_subjects_and_a_cross_ca_refusal_reads_unknown_issuer`,
  `a_default_subject_ca_keeps_its_name_and_an_unreproducible_subject_is_refused` (`mycelium-core/src/tls.rs`).

**API (mycelium-core, `tls`):** `NodeTls` gains `roots_generation`, `roots_der`, `verify_member_cert_tagged` and
`reroot_material` and `rotation_after`; **`activate` now returns `Result<(), GossipError>`** (it returned `()`): it
refuses same-CA rotation material built over roots the node no longer trusts — the free `generate_rotation_after`'s,
built over the configuration's root, once the roots have changed — and an existing call site needs a `?` or an
`unwrap` (`#[must_use]` warns); `rotate_identity` rotates over the current roots through `rotation_after`;
`fleet_server_verifier` now returns one verifier for the node's life that delegates to the check
over the current roots (it returned the check itself, which never changed); `fleet_ca_subject` is new, and
`issue_node_cert_for_key` is new and `#[doc(hidden)]` (the re-issue primitive I2's later PR builds `tls succeed` on).
Nothing is removed or renamed.

## 112. Consent certificates: a `consent:` principal beside `token:`, one door for both, a client certificate naming the consent scheme is no client's (2.41.0, identity-and-lifecycle I7, PR 1)

**A developer's consent certificate is new** — `mycelium tls issue --client <name> --consent --public-key <spki.pem>
--grade <grade>`, a P-256 key's certificate naming `mycelium-consent://{issuer}/{name}`, with the grade in a
non-critical extension ([consent certificates](../features/consent-certificates.md)). **Not issued by a shipped
binary yet** (*superseded by §196: the OID is now `1.3.6.1.4.1.67762.7.1`, under the registered PEN 67762, and every
build issues and reads it*)**:** the extension's OID is provisional until the registered IANA Private Enterprise Number arc arrives, and
until then the issuer refuses outside a test build (`CONSENT_GRADE_OID_IS_PROVISIONAL`). A release is blocked on that
arc, and the release workflow refuses a tag while `CONSENT_GRADE_OID_IS_PROVISIONAL` is `true`
(`scripts/check-release-blockers.sh --release`, `RELEASING.md` § 2). **A shipped node also reads none:** a consent
certificate under the provisional OID is no consent identity in a build without the test-only feature
`provisional-consent-grade` — the fold ignores and counts it, and the door refuses it `422
consent_grade_oid_provisional` (#800's review, finding 1). What changes for an existing fleet:

- **Upgrade every node before publishing a consent certificate.** An older node's fold reads Ed25519 client
  certificates only: it never sees a consent certificate, and its `POST /gateway/identity/client-cert` refuses one
  (`422 not_a_client_certificate`). An older node also decodes this release's client-certificate journal unchanged —
  a consent principal's entries use the existing entry form, under a principal it is never asked about.
- **A certificate naming both `mycelium-client://` and `mycelium-consent://` is no client's** (`client_identity` returns
  `None`), as one naming a node's `mycelium://` already was. No certificate this tree issued names both.
- **The mesh refuses the consent scheme** (`refuse_if_client`), beside the client scheme. A P-256 consent certificate is
  refused before that, for its key.
- **`POST /gateway/identity/client-cert` answers `grade` and `grade_source`** (`"operator"`: the grade is what the
  issuing operator was told at enrolment and vouches for; both `null` for a client certificate); for a consent
  certificate its `key` is the point's 130 hex digits, not 64. Its audit record carries the same three. It refuses a
  consent certificate under the provisional OID outside a test build (`consent_grade_oid_provisional`).
- **`tls issue --node … --consent`** (or `--consent` without `--client`) is refused before anything is written; it
  used to be ignored and a node certificate and key issued (#800's review, finding 3).
- **A consent key's point must lie on P-256**, at issue and at read (`not_p256: the point is not on the curve`), so a
  corrupt public key file can never become a consent principal's newest certificate (#800's review, finding 4).
  `mycelium-core`'s `tls` feature now builds RustCrypto's `p256` 0.14 (arithmetic only) for the check — 15 new
  lockfile entries, its elliptic-curve stack; 0.13 was refused by `cargo audit` (RUSTSEC-2026-0387, crypto-bigint 0.5).
- **Downgrade:** an older binary reading this release's client-certificate journal decodes it, and its unfiltered
  `feed_client_keys` feeds a consent principal's mark — the SHA-256 of the point — to its external issuers as an
  "Ed25519 key" for `consent:…`. That is harmless: no one holds a private key for it, and no grant names a `consent:`
  holder.
- Tests: `the_consent_scheme_is_bound_to_a_p256_key_and_a_certificate_without_a_grade_counts_as_neither`,
  `a_consent_certificate_is_refused_at_the_mesh_for_its_key_and_for_its_scheme` (`mycelium-core/src/tls.rs`),
  `the_door_publishes_a_consent_certificate_for_its_own_issuer_only` (`src/agent/client_cert_tests.rs`).

**API (additive):** `mycelium-core::tls` gains `CONSENT_URI_SCHEME`, `consent_uri`, `CONSENT_GRADE_OID`,
`CONSENT_GRADE_OID_IS_PROVISIONAL`, `consent_grade_oid_der`, `ConsentGrade` (`#[non_exhaustive]`), `ConsentIdentity`,
`consent_identity`, `P256_SPKI_HEADER`, `p256_point_from_spki_pem`, `p256_spki_pem`, `p256_point_from_cert_der` and
`issue_consent_cert` — a sibling of `issue_client_cert` (which is unchanged), taking a public key and a grade and
writing no key — plus `consent_grade_oid_open`, `consent_grade_oid_open_when`, `consent_identity_closed_by_provisional_oid`
and `p256_point_on_curve`. `mycelium` re-exports them, and gains `consent_cert_key` and
`GossipAgent::consent_key_standing`. **`ClientCertPublished` gains `key_hex` and `grade`** — a struct literal of it
breaks (none is built outside the crate) — **and its `key` changes meaning for a consent certificate: it is the SHA-256
of the P-256 point, not a key** (`key_hex` holds the point). An embedder that reads `key` as an Ed25519 key for every
publish must check `grade` (`Some` for consent) first. `ClientCertRefusal` gains `ProvisionalConsentGrade`. New Cargo
features, test-only and off by default: `mycelium/provisional-consent-grade` and `mycelium-core/provisional-consent-grade`. `client_key_standing` answers `Unknown` for a `consent:` principal. **Unchanged, by decision of this PR:**
`CertIdentity` and `ClientIdentity` (their `key` stays the Ed25519 `[u8; 32]`; a consent key is read by its own
`ConsentIdentity`, so no mesh or `cs` reader is widened), `client_cert_key`, `ClientKeyStanding`,
`GossipAgent::client_key_standing`'s signature, `ClientSigned.key`, `ClientSigner::new`,
`TrustedExternalIssuers::set_client_key`, and lock-order row 76.

## 113. SWIM probes a suspect, never relays through one, re-probes a dead bootstrap peer each suspicion window, and never re-admits a removed member (2.41.0, #798, #801)

*Numbered 113: §112 is #800's (consent certificates) and §114 #799's (the cancel-forward).*

Nothing compiles differently and no field changes shape: `SwimState` gains `set_removed` and `removed_refused`,
both additive. These are behaviour changes in the SWIM failure detector (`swim_failure_detector`, on by default),
in `mycelium-core/src/swim.rs`.

- **A suspected member is probed.** The prober now picks its target among `Alive` and `Suspect` members (it picked
  `Alive` only), and each probe carries the prober's `Suspect`/`Dead` fact about its target, so a suspect that is up
  hears the rumour and refutes it. Before, one probe that landed while a seed (`bootstrap_peers = []`) restarted
  made it `Suspect`; the suspicion spread, no one probed it again, and it was `Dead` everywhere for good (#798).
- **Relays are `Alive` members only.** The `swim_indirect_probes` relays of an indirect probe are never a suspect.
- **A dead bootstrap peer is re-probed.** Once each `swim_suspicion_timeout_ms` (counted in
  `swim_probe_interval_ms` periods), a node sends one UDP `Ping` to one bootstrap peer it holds `Dead` or has not
  heard of, in turn, from a spawned task (up to `swim_probe_timeout_ms` each). This goes on for as long as the peer is
  listed, so a decommissioned seed left in `bootstrap_peers` receives one datagram per window from each node that
  lists it. Remove it from `bootstrap_peers` to stop that.
- **A removed member (closure plan C5) is shut out of SWIM.** Its `Ping`, `Ack` and `PingReq` are dropped
  unanswered, it is never a probe target, relay or rejoin target, and a `BecameAlive` for it never re-enters
  `peers` or the fan-out watch. Before this, SWIM could bring a removed member that was up back into `peers`.
  Refusals are counted in `SwimState::removed_refused` (not in `/stats`).
- **A removed member is not re-introduced by TCP peer exchange.** A ping's piggybacked `known_peers` naming a removed
  member are skipped; before, a peer that had not yet applied the removal brought it back into the peer table (every
  tick with SWIM off, as the enforced domain profile runs). Every insert into the peer table re-checks removal after
  it inserts, so a removal landing between the check and the insert still wins.
- **Who must upgrade:** the fix is on the prober's side. A restarted seed is found again once its **peers** run this
  release, whatever version the seed runs. A fleet whose members run 2.40.1 or earlier keeps the bug.
- **Still not covered:** a node with no bootstrap peers that is in **no one's** `bootstrap_peers`, and that was
  declared `Dead` while it was down, stays partitioned. Rejoin follows bootstrap edges only. List such a node as a
  bootstrap peer of at least one other node.
- Tests: `swim::tests::a_restarted_seed_that_is_suspected_is_probed_and_refutes`,
  `a_restarted_seed_that_is_declared_dead_is_rejoined`,
  `a_dead_bootstrap_peer_that_is_gone_costs_one_ping_a_window_and_stays_dead`, `relays_are_alive_members_only`,
  `a_removed_member_is_never_probed_or_taken_back_into_peers`,
  `the_rumour_reaches_the_suspect_through_a_roster_larger_than_the_sample`.

## 114. A gateway's cancel reaches the provider directly: the cancel-forward, `GossipAgent::cancel_call` and its receipt; A2A `tasks/cancel` revokes the call; MCP `notifications/cancelled` cancels the caller's own call (2.41.0, identity-and-lifecycle I4, PR 3a)

*Numbered 114: §111 is I2's first PR, §112 I7's first (#800), and §113 #801's, built in parallel.*

§110 built the gateway's revoke and said no door called it. This change gives it its doors. **Nothing changes on a
gateway that does not mint** (`gateway_mint_call_mandates`, off by default) except the two wire facts marked
*every gateway* below.

- **New: the cancel-forward**, RPC kind **`sys.call-cancel.v1`**. A cancel now sends the call's revoking checkpoint
  **to the provider the call went to**, as well as writing it to the KV, so a member that rewrites the
  `call/…/checkpoint` key can no longer deny it at a running provider (§100's ledger row is narrowed to a gateway
  that restarted). **Every node serves it** from `start()`. A provider accepts it only from the term's issuing
  gateway — in an envelope its sender signed as itself, the checkpoint that sender's — and otherwise answers
  `cancel_not_from_issuer` and moves nothing (`GET /stats` `call_cancel_forwards_refused`, by reason). It is a
  substrate kind (`SUBSTRATE_KINDS`): **every gateway** refuses it on its raw routes, sent, served or observed,
  `403 protected_kind`. An **enforcing** provider holds a revocation it is sent even for a call it has not
  admitted, until the checkpoint's issue + 3 600 s, so a call admitted there later under the term is refused
  `revoked`. **These holds have a budget of their own** (#799's review, M3): at most `MAX_CALL_HOLDS` = 16 384 at a
  provider and `MAX_CALL_HOLDS_PER_GATEWAY` = 1 024 from one sender — about one cancel-before-arrival every 3.5 s per
  gateway per provider, sustained — and they never count against the windows of admitted calls (`MAX_CALL_WINDOWS`,
  262 144; 65 536 per gateway), so no set of senders can take the room admitted calls need; past the budget a forward's
  revocation is not held (`NotHeld`, counted `GET /stats` `call_holds_refused`) and a later call reads the KV record.
  A provider that **does not enforce** registers no work and checks no admission: it holds nothing and answers
  `NotRegistered`.
- **New, additive: `GossipAgent::cancel_call(term) -> Result<CancelReceipt, CancelRefusal>`**, with
  `CancelReceipt { term, class }` and `CancelClass` (`#[non_exhaustive]`): `Stopped` (the work was at a door whose
  agent promised to stop, the provider asked it to stop, and it **has ended** — the rung is "promised to stop and
  ended", not "ended by the stop": work that finished on its own just after the request reads the same, so the
  requester may still get the call's result; #799's review, L4), `StopRequested` (asked, not ended within
  `CANCEL_CONFIRM_WAIT_MS` = 1 000 ms), `Unbounded` (the agent doing the work made no promise to stop: its end is not
  the provider's to confirm), `NotRunning` (a call under the term was admitted and registered there, and has ended with no stop recorded; a call the KV's copy of the revocation stopped a moment before the forward arrived is answered from its stop record, `Stopped` or `Unbounded`), `NotRegistered` (the provider never registered a call under the term, so it cannot say whether one runs: the call has not arrived, or it runs there unregistered — the provider does not enforce, or a rule that is not cancellable admitted it with its `call:` slot not established — #799's review, M1), `NotHeld` (the
  provider's windows are full), `Refused(reason)`, **`DeliveryUnknown`** (no answer within
  `CANCEL_FORWARD_TIMEOUT_MS` = 5 000 ms — never a negative: the KV still carries the revocation) and
  `NotForwarded` (this gateway restarted since the mint and does not know where the call went). A receipt exists
  only once the gateway has recorded the revocation on disk; `CancelRefusal::NotDurable` forwards nothing (*changed by §124: it has been forwarded*). Counted by
  class: `GET /stats` `call_cancel_receipts`, `mycelium_gateway_call_cancel_receipts_total{class}`.
- **Changed: A2A `tasks/cancel` (and `CancelTask`) revokes the task's call before it removes the task.** On a
  minting gateway, cancelling a pending task revokes its call's term and **answers `canceled` only once the
  revocation is on disk**; the forward then runs on its own task (*changed by §124: sent before the write*). A revoke the disk refuses is answered **`-32603`**
  and the task is kept. A cancel that lands before the gateway has minted (the preflight still running) is caught by
  the dispatch, which revokes the term and sends nothing. **And a cancelled task stays cancelled**: its send's late
  answer no longer writes the task back (it did, before, as a completed task). **A pre-0.2 `tasks/send` re-sent
  while its task is pending starts no second call** (#799's review, M2): it is answered the pending task, as an
  idempotent re-send, and `tasks/sendSubscribe` is refused `-32004` for it. Before, it ran the skill a second time,
  which the cancel could not reach. The answer's shape is unchanged; it
  says what the gateway did, never that the provider stopped — that is the receipt's.
- **Changed, every gateway: `/mcp` answers `notifications/cancelled` with `202 Accepted` and no body.** It answered
  a JSON-RPC `-32601 method not found`, which a notification must never receive. On a minting gateway it cancels the
  caller's own `tools/call` of that `requestId` (and `Mcp-Session-Id`, if the client sent one): its term revoked on
  disk and forwarded. Another principal's notification for the same id finds nothing, cancels nothing, and is
  counted (`GET /stats` `mcp_cancels.unmatched`). **The gateway issues no `Mcp-Session-Id`**, so a client that sends
  none is keyed by its principal and request id alone: clients sharing one token, each numbering from `id: 1`, can
  cancel each other's calls, and two concurrent calls with the same id collide (the second runs uncancellable). Give
  each client its own token (#799's review, L5; the build's default, Q4). The door holds at most `MAX_MCP_CANCEL_ENTRIES` = 65 536 calls; at
  that bound, after evicting entries older than `call_mandate_ttl_secs`, a new call is not registered
  (`mcp_cancels.table_full`), nor is a second call with an id already in flight (`mcp_cancels.collisions`): such a
  call runs and stops only at its window.
- **New dispatch refusal: `cancelled_before_sent`** (JSON-RPC **-32026**; HTTP **409**): the door that dispatched
  the call cancelled it before it was sent. Nothing ran; a grant the gateway claimed for it is given back.
- **Unchanged, stated: the bridged MCP loop and the SDK serve stream still refuse a call under a cancellable rule**
  (`door_cannot_stop`, §110). Neither can build a stop the agent doing the work has promised — an external MCP
  server and an SDK process are other agents — so lifting that refusal is the maintainer's decision, put with this
  change (plan row I4, PR 3b).
- **Upgrade.** Upgrade providers before relying on the receipt: a provider without the cancel-forward never
  answers it, so the receipt is `DeliveryUnknown` after 5 s, and the call stops by the KV as before (bound 1).
  ***Check:*** on a minting gateway, cancel a running call with `GossipAgent::cancel_call`; the receipt is `Stopped`
  and `GET /stats` `call_cancel_receipts.stopped` is 1.

## 115. A gateway sends only to a provider whose caller-context marker it holds; with none, a choosing door answers its "no provider", not -32021 (2.41.0, #802)

*Numbered 115 because an open pull request holds §113 (#801) at the time of writing; §114 is #799's.*

**What changed.** A provider promises that it enforces the gateway caller context by publishing
`sys/caller-context/{node}`; a secure gateway sends a client's call only to a provider whose promise it holds. The
marker and the provider's `tools/` or `cap/` entry are separate keys, and gossip does not deliver separate keys in the
order they were written (#794 ordered the writes at the provider only), so a gateway could hold a tool before its
provider's marker and refuse the call `-32021 provider_without_caller_context`. Now every door that **chooses** a
provider passes over one whose marker it does not hold:

| Door | Answer when no provider is left (unchanged — the door's own "no provider") |
|---|---|
| `/mcp` `tools/call` | `-32601` `tool not found: {name}` |
| `POST /gateway/grants/request` (names the provider `/mcp` will choose) | `404 no_provider` |
| `/a2a` `tasks/send`, `tasks/sendSubscribe` | the unresolved skill: `-32602` (`-32001` legacy), `skill not found` |
| `/gateway/llm/call`, `/gateway/llm/stream` | `404 no_provider` / the in-stream `{"type":"error","error":"no_provider"}` |
| `mycelium-reason`'s routes for a client (`call_as`, `/gateway/reason/route`, `/gateway/reason/v1/chat/completions`) | `RouteError::NoProvider`: `404 no_provider`, or the chat route's `404 model_not_found`; passed over, not an attempt |

With another provider whose marker it holds, the call goes there instead. **The listings agree with the calls:** `/mcp`
`tools/list` lists a tool, and the A2A agent card a skill, only when a provider the gateway may send to offers it — so a
client that waits for a tool to be listed before calling it (a common readiness probe) is ready to call it.

**`data.reason` `provider_not_promised` (additive).** Where the answer has a data field, it now says why when a
provider was passed over: `/mcp`'s `-32601` gains `error.data = {"reason": "provider_not_promised", "passed_over": n}`,
`/a2a`'s unresolved skill the same `error.data` (and the stream's failed event `detail` `provider_not_promised`), the LLM
doors' and the grant door's `404 no_provider` a `data` object of that shape. So a client can tell "the advertisement
is held, its provider's promise not yet" — transient — from a tool nobody advertises, whose answer is unchanged (no
`data`). The reason router's `RouteError::NoProvider` carries no data and is unchanged. **The gateway promises only its
answer: neither SDK retries any of these today, and MCP hosts read `-32601` as permanent** — a client that should ride
out the gap retries on `provider_not_promised` itself, or waits for the provider's marker first.

**What an adopter sees.** A transient `-32021` (HTTP `412`) right after a provider starts becomes the door's
no-provider answer, with `data.reason` `provider_not_promised`. **Beyond that, these answers change:**

- A provider that will **never** publish the marker — a node from before the marker (2.5.0) — is now invisible at a
  choosing door: absent from `tools/list` and the agent card, and `/mcp` answers `tool not found`, `/a2a` `skill not
  found`, the LLM doors and the reason router `no_provider`, where they answered `-32021` / `412` naming the provider.
- A marker a member **tombstones** hides its provider the same way, but no longer for good: every node re-asserts its
  own marker every `CALLER_CONTEXT_MARKER_REFRESH_MS` (60 s; the id marker's ticker), so the provider writes it back
  within a period (#804's review, M1) — except a tombstone a member stamps beyond `max_clock_drift_ms` ahead, which wins
  last-writer-wins against the provider's rewrites until the wall clock catches up with its stamp (the HLC's documented
  trade-off): detected, not prevented — counted as `kv_future_stamps` on `/stats` at the door it arrived through, and by
  the self-owned `sys/` tripwire at the provider.
- **A client that lists once** (`tools/list`, the agent card) during the gap after a provider starts can miss the
  tool or skill for as long as it does not list again; before, it was listed and answered -32021 until the marker
  came. Wait for the marker (`?prefix=sys/caller-context/`), or list again.
- **`/gateway/caps/resolve` is not a choosing door:** it lists every provider it holds, marker or not, so a client that
  resolves there and then names the target at `/gateway/rpc/call` can still meet a transient `-32021` / `412` — by
  design for a named target, its message now saying to retry once the marker arrives.

*Check:* every choosing door counts the providers it passed over, by door, on `/stats` as
`providers_passed_over_unpromised` (`tools/call`, `grants/request`, `skill.invoke`, `llm.invoke`, and `companion` for
a door that calls `GossipAgent::gateway_note_passed_over`, as the reason router does) and in
`mycelium_gateway_providers_passed_over_total{door}`; a debug log at each door names the count. To name the provider, compare
`GET /gateway/kv/keys?prefix=tools/` (or `cap/`) with `?prefix=sys/caller-context/`. Every node of a supported
release publishes its marker before it advertises work (#794), so in a current fleet this arises only while a
marker is in flight or after a tombstone.

**What -32021 means now.** No marker value says "does not enforce": a node publishes `"1"` (`MARKER_VERIFIES`) or
`"2"` (`MARKER_PROMISES_ENVELOPES`), and both promise enforcement. So `-32021` / `412 provider_without_caller_context`
is answered only where the gateway did not choose: **a target the client named** — `/gateway/rpc/call`,
`/gateway/scatter` (listed under `refused`), `/gateway/overlay/emit_reliable`, and `ServiceHandle::rpc_call_as` — whose
marker this gateway does not hold (not yet, or never), and at a choosing door only if the marker is withdrawn between
the choice and the send. Its message now says so: *"provider {n} is not known to enforce the gateway caller context
(this gateway holds no sys/caller-context marker for it): retry once its marker arrives, upgrade it if it predates the
marker, or set gateway_caller_profile = legacy …"* (it said *"does not enforce"*). The code, the reason and the
status are unchanged. Under `gateway_caller_profile = legacy` nothing changes: no marker is asked for.

**API (additive):** `GossipAgent::gateway_sends_to(&NodeId) -> bool` (`gateway`) — the predicate the node's doors use,
for a companion door that chooses among providers before `ServiceHandle::rpc_call_as` — and
`GossipAgent::gateway_note_passed_over()`, which counts one such provider under `companion`. `mycelium-reason` 0.12.0
uses both, so it needs a `mycelium` newer than 2.40.1. `/stats` gains `providers_passed_over_unpromised`.

Tests: `src/agent/http/marker_race_tests.rs` (each door, the tool entry delivered before the marker, its `data.reason`
and count; served once it arrives; a tombstoned marker restored by its provider within a period),
`the_grant_door_passes_over_a_provider_whose_marker_is_not_held` (`src/agent/client_grant_tests.rs`), `a_client_route_passes_over_a_provider_whose_marker_is_not_held` (`mycelium-reason/tests/gateway.rs`),
`secure_profile_refuses_a_provider_without_the_marker_and_legacy_does_not` (the named target still `412`).

## 116. The bridged MCP loop and the SDK serve stream stop waiting for a cancelled call; an SDK subscriber can declare it stops on a `cancel` event and is then served a cancellable call (2.41.0, identity-and-lifecycle I4, PR 3b)

*Numbered 116: §115 is #804's, §117 #805's and §118 #810's, all merged.*

§114 left the two doors where another agent does the work refusing a cancellable call and waiting out a cancelled
one. The maintainer's decision (C) of 2026-11-16: each agent promises only its own behaviour. **Nothing changes for a
call whose authority does not lapse**, and nothing changes on a provider without enforcement or a cohort budget.

- **Changed: the node's own stop at both doors.** When a call's authority lapses while it runs — its caller's mandate,
  or the gateway cancelled it — the node stops waiting for it, answers the requester **`cancelled`** (`data.reason`
  `cancelled`, `data.door` `bridged_mcp` or `sdk_serve`), tells the other agent, and discards that agent's late reply.
  At the bridged loop the forward's request is dropped and the server is sent **`notifications/cancelled`** for the
  id the bridge forwarded under (on a task of its own, 5 s timeout, the answer unread). **Changed, the bridged
  loop's ids** (#806's review, M1): the bridge now forwards each call under an id of its own
  (`mycelium-bridge-{node}-{token}-{n}`: this node, a random token drawn when the bridge task starts, a count — so
  two nodes bridging one server, or a restarted bridge, never share one) and answers the requester under the
  requester's id; it forwarded the requester's id, which
  two requesters numbering from 1 share — and once the node stops waiting, the server can hold both, so a notice
  naming that id could cancel the other requester's work. At the SDK stream the requester's answer is the
  node's, and a later `rpc/respond` for the call is answered **`{"ok": true, "cancelled": true}`** and sent nowhere.
  Before, both waited for the other agent and answered whatever it said. Counted: `GET /stats` `door_stops`, by door;
  `mycelium_provider_door_stops_total{door}`. **The node promises nothing about the work in the other agent**: unless
  that agent confirms (below) the stop is recorded unconfirmed and a cancel's receipt says `Unbounded`.
- **Unchanged: the bridged MCP loop refuses a call under a cancellable rule** (`door_cannot_stop`, `bridged_mcp`). A
  bridged server cannot promise through the node, and a configuration flag would be the operator promising for it.
- **New, additive: `GET /gateway/rpc/serve/{kind}?stops_on_cancel=true`** — the subscriber's declaration that it
  stops a call on its `cancel` event. A declaring subscriber is **served a call under a cancellable rule**; an
  undeclared one is refused it, as before (`door_cannot_stop`, `sdk_serve`). **`?cancel_events=true`** says only that
  the subscriber reads `cancel` events. A stream opened with neither — any SDK before this change — is **sent no
  `cancel` event**, since an older client reads every event as a request; its calls still get the node's own stop.
- **New: the `cancel` event**, `event: cancel`, data `{"cancel": true, "nonce_hex", "sender", "reason":
  "cancelled", "message"}`, naming the request the node stopped waiting for. A kind literally named `cancel` is told
  apart by the `cancel: true` field, as `evicted` is by its `error`.
- **New, additive: each serve stream is named** (the maintainer's decision of 2026-11-17): the `Mycelium-Serve-Stream`
  response header, and `"stream"` in every request and `cancel` event the stream carries — **128 random bits, 32 hex
  digits** (from the operating system), so a process holding the same token cannot name a sibling's stream. **An
  answer ends only its own stream's registration**: one naming a stream its principal did not open ends none, and one
  naming no stream — an SDK before this change — ends the streams its own principal opened (it cannot say which) and
  no other principal's. `rpc/respond` takes it back
  (`"stream"`, additive): an answer or a confirmation speaks **only for its own stream's work**, never a sibling
  replica's. Both SDKs send it.
- **New, additive: `POST /gateway/rpc/respond` with `{"nonce_hex", "sender", "stopped": true, "stream"}`** — the subscriber's
  confirmation that it stopped a call the node cancelled and streamed to it. It is **the only thing the node records a
  confirmed stop on** (a cancel's receipt `Stopped`): any other end of a cancelled call — a result, nothing before
  300 s, an undeclared subscriber — is a release the node cannot confirm. Answered `{"ok": true, "stopped": true}`;
  refused `409` by name, nothing recorded or sent: **`not_cancelled`** (the node did not cancel the call),
  **`stream_required`** (no `stream`), **`not_your_stream`** (a stream that was not handed the call, another
  principal's, or a call never streamed to the caller's principal), **`not_declared`** (a stream that did not declare
  `stops_on_cancel`: it made no promise to stop, so nothing of its is confirmed). It ends only the named stream's registration; a sibling stream's stands until it speaks for itself. **Assessment, not enforcement:** a
  declaring subscriber's answer or confirmation more than `LAPSE_ANSWER_GRACE_MS` (1 s) after the stop was asked is
  counted, `GET /stats` `rpc_serve_answered_after_lapse` by kind, `mycelium_rpc_serve_answered_after_lapse_total{kind}`;
  nothing is refused for it.
- **Today an enveloped call reaches one stream at a node.** The envelope replay window (`gateway_caller::verify_received`,
  node-wide) drops a second stream's copy of the same envelope, and every call that carries a registration (any
  cancellable call) is enveloped; `an_enveloped_call_reaches_one_stream_and_only_its_word_confirms` pins it. The
  per-stream keying does not rely on it.
- **Changed: a streamed call's admission is held whether or not a cohort budget is attached**, by a watcher task per
  stream a call that holds a cohort place or a running-work registration was handed to, until that stream answers or
  confirms, or 300 s after it was streamed. **A call holds one cohort place, however many streams it reaches** (the maintainer's decision of
  2026-11-17, #806's M4: a caller's budget is the caller's, and how many streams a server opens must not multiply
  what a caller is charged): a call without an envelope (a member's direct call) reaches every stream of the kind,
  the place is kept with the call, a later stream's is given back as it is handed the call, and the one place is
  released when the call's last stream registration ends — so after a cancel, a slow sibling stream keeps the
  caller's one place until it ends or expires. As before this change, one place per call; each stream still answers
  only for its own stop. **The excess, stated:** a stream that stops reading keeps one checked call, and that call's
  cohort place, waiting until it reads or closes — at most one place per stream, never one per call. Before, it was held only under a cohort budget (in `ProviderBudget::parked`, lock-order
  row 46, now retired) and was otherwise dropped when streamed, so nothing could see its lapse. A gateway holds at most
  65 536 such calls (`SERVED_RPC_CAP`); past it a call that needs one is refused before it is streamed, `-32004`
  `at_capacity`, `data.detail` `served_calls_full`.
- **Changed, the receipt: a registration whose agent promised to stop is read from its stop record once it ends.**
  `Stopped` now needs the stop record's confirmation; a declared subscriber that answered with a result inside the
  receipt's wait reads `Unbounded`.
- **A declaring stream is handed at most 256 requests it has not ended** (`?read_ahead=N`, 1–256, default 256;
  `read_ahead` / `readAhead` in the SDKs; #806's review M2 and its confirm round, C1). **The bound is the node's
  own**: it counts what it handed the stream and the stream has not ended, and past the window hands it nothing more and takes nothing more off the
  stream's channel, so a busy worker's backlog fills that channel and `SignalHandlers::fill_ratio`, which admission
  reads, sees it. **The SDKs read a declaring stream without pause**, so a `cancel` event is never stuck behind
  requests. A declaring worker that takes requests and never answers them stalls at its window until they expire:
  answer or confirm every request. An undeclared stream is unchanged. **What the window means for a declaring
  stream:**
  - it works on **at most its window of calls at once** (256 at most); an undeclared stream has no such ceiling;
  - a request dropped **without any respond** holds a window slot for 300 s — as does one whose confirmation the SDK
    refused (`CancelNotReceivedError`) and that was not then answered;
  - **the one rule for what ends a request on a stream:** every `rpc/respond` the node answers in the 2xx class
    (`ok`, `duplicate`, `cancelled`, `stopped`), naming a stream its own principal opened, ends that request on that
    stream; any other answer (`409`, `403`, `400`) ends nothing, and so does a respond naming another principal's
    stream. Failing that, a request ends 300 s after it was handed out;
  - a raw client that declares but does not send `stream` back on `rpc/respond` **never opens its window**;
  - the channel a stream's releases arrive on is **not bounded**: a subscriber that replays a respond the node already
    took adds one entry per replay to its own stream's channel, at its own request rate, and to no other stream's;
  - `read_ahead` must be a whole number from 1 to 256: a declaring stream's 0, a larger value or a non-number is
    refused **`400 invalid_read_ahead`** (JSON), never clamped; on a stream that does not declare it is ignored.
- **A call cancelled while it still waits in the stream's queue** is answered `cancelled`, never streamed, and recorded
  as the node's own confirmed stop, whatever the stream declared: it was never handed out (#806's review, L7) — also
  when the stream closes with it still queued (before, `withdrawn`). **When it is answered:** on the serve loop's next
  turn — within a second while the stream's window is full; while the window has room and the stream is not asking
  for an event, only when the stream next asks or closes.
- **SDKs** (`mycelium-py` and `mycelium-ts` bump at release): `rpc_serve(kind, stops_on_cancel=True)` /
  `rpcServe(kind, { stopsOnCancel: true })` declare; every stream sends `cancel_events=true`; each request carries
  `cancelled` (an `asyncio.Event`) / `signal` (an `AbortSignal`), set by its `cancel` event; `rpc_confirm_stopped(req)` /
  `rpcConfirmStopped(req)` confirm, `False`/`false` for `409` — and **refuse on the client side**
  (`CancelNotReceivedError`, nothing sent) unless the request's own stream received a `cancel` event for it: the SDK
  never claims a stop it was not asked for (the maintainer's decision of 2026-11-17). `RpcRequest.stream` names the
  request's stream and is sent on `rpc_respond` / `rpcRespond`. A **declaring** stream is read beside the caller, so a
  cancel reaches a request still being worked on, and requests the caller has not taken wait in its memory.
- **Upgrade.** Upgrade the provider before an SDK declares: an older node ignores the parameters, so a declared
  subscriber is still refused a cancellable call there. An older node would read `"stopped": true` as an empty answer
  and deliver it — **closed by the SDKs**: they confirm only after a `cancel` event, which an older node never sends,
  so it is never sent one. ***Check:*** on an enforcing provider behind a minting gateway,
  open `rpc/serve` with `stops_on_cancel=true` for a kind under a cancellable rule, cancel a call it holds with
  `GossipAgent::cancel_call`, and answer the `cancel` event with `"stopped": true` inside a second: the receipt is
  `Stopped`.

## 117. Standing under changed roots: kept anchors, no legacy class on a node trusting only successor roots, client marks with their certificate, sessions re-judged, and a CA's generation (2.41.0, identity-and-lifecycle I2, PR 2a)

*Numbered 117 because an open pull request holds §116 (#806) at the time of writing; the sections are in order once it
merges.*

Most changes below act only at a **change of a node's roots** or on a node whose roots are a successor's. Nothing in
this release changes a node's roots on its own: the successor-signed record that drives a succession is I2's next PR,
and until it lands nothing outside the tests does. **In a fleet that has never succeeded** — every root generation 0,
no change of roots — three things change all the same:
- kept anchors are journaled under `[persistence]`, and a node restarted under `[persistence]` whose journaled kept
  certificate no longer verifies (for example, it has expired) trusts nothing for that peer until the peer's current
  record is judged, where before it fell back to the legacy rule (the first item; accepted by the maintainer,
  2026-11-16);
- **a certificate's expiry is judged while the node runs**, not only at a start: a kept anchor whose certificate has
  expired is dropped by the next fold, and a client key whose certificate has expired reads `Unknown`, though their
  verdicts were cached. Before, a long-running node kept trusting an expired anchor until a restart, and the fleet's
  trust diverged by restart history (#805's review F3). It matters for an operator PKI with short-lived certificates;
  `tls issue` issues certificates valid to 2099 (tests `an_expired_kept_anchor_is_dropped_while_the_node_runs`,
  `an_expired_client_certificate_loses_standing_while_the_node_runs`);
- each new inbound mesh session's certificate is judged once more on its first frame (one chain check per connection).

**An anchor keeps its certificates, journaled.** A key a certificate record anchors for a node is kept with the
certificate itself (at most two, one per issuer), and under `[persistence]` each kept certificate is appended to the
identity journal (`identity/revocations.journal`, `Anchor` entries). An anchor leaves only when its kept certificates
fail the roots this node trusts now — at a change of roots and at start, never because the record left the store — so
a node restarted under `[persistence]` keeps an anchor whose record was hidden while it was down. Before, anchors were
kept for the process's life only. A node whose anchors were all dropped **trusts nothing** for that node (it keeps an
empty entry), where before it fell back to the legacy rule (`peer_keys`). Counters: `anchors_dropped`,
`anchor_journal_refused` (the anchors' own budget: 32 per node, 65 536 in all; past it an anchor lives in memory only;
the budget is accepted; **since §120 it counts the anchors a node keeps now, and the journal is compacted**) and `anchor_append_failed`,
all on `GET /stats` (`identity_anchors_dropped`, `identity_anchor_journal_refused`, `identity_anchor_append_failed`). A
kept certificate is marked journaled only once its append is durable; one that failed, or could not be handed to the
journal, is tried again by a later fold — after a backoff once an append has failed (1 s, doubling, at most 64 s), and a
certificate refused by the budget is warned and counted once, not on every fold. The bookkeeping is one entry per kept
certificate, bounded by the anchors' caps (#805's confirm round N3). `change_roots` waits for every certificate it keeps to
be settled — journaled, or known not to be — whichever fold started its append (N1).
- **The bound, stated (#805's review F1):** that a node with no anchor left trusts nothing holds **in-process and under
  `[persistence]`**. A node without `[persistence]` cannot remember across a restart that it dropped a peer's anchor: on
  a restart it rebuilds standing from the store, and with legacy open (every root generation 0) a peer whose anchor it
  had dropped and whose record is gone is legacy again. With legacy closed it trusts nothing for that peer either way.
  A succession's own commands and phases will refuse to run on a node without `[persistence]` (I2's PR 2b).
- **Downgrade:** an older binary skips `Anchor` entries with its "an entry did not decode" warning; nothing else in the
  journal is affected.
- Tests: `a_kept_anchor_survives_its_record_hidden_and_an_old_ca_one_is_dropped_at_narrowing`,
  `a_fold_whose_merge_meets_a_change_of_roots_merges_nothing`, `removing_every_anchor_of_a_node_fails_closed_with_legacy_open`
  (`src/agent/succession_tests.rs`).

**A node that trusts only successor roots has no legacy class** (R1, the maintainer's decision of 2026-11-12). When
every root a node trusts is generation 1 or later, a node with no certificate standing has no trusted key: its keys in
`peer_keys`, however they got there, verify nothing live (`CoreCtx::trusted_keys`, `KeyStanding::is_distrusted`,
`CoreCtx::retain_trusted`). **The stated exception** is `CoreCtx::history_keys`, the verify-only set audit-chain
recovery and verification read (`audit.rs`): it keeps its rule, as the plan decided, so a record sealed in the past
under such a key still verifies as history; nothing live is admitted under it. The rule is derived from the roots alone, so it holds on a node recovered by the operator's
procedure and on one first started on a successor's files. It does not reach a fleet that has never succeeded (every
root generation 0: §39's window is unchanged).

**A CA's generation, and a provisional OID** (*superseded by §196: the OID is now `1.3.6.1.4.1.67762.2.1`, and every
build reads it*). A CA certificate may carry a non-critical `caGeneration` extension (a
DER `INTEGER`). Its OID is **provisional** — `1.3.6.1.4.1.32473.2.1`, under the documentation PEN, until the registered
IANA PEN arc replaces it — so a shipped build mints no CA carrying it and **refuses, by name, a root carrying it** at
start, at a change of roots and when issuing; a malformed one is refused everywhere, never read as generation 0. `tls
ca` mints generation 0 and writes no extension, so no CA minted by any release carries it, and nothing changes for an
existing fleet. A release is blocked while the OID is provisional (`scripts/check-release-blockers.sh --release`).
- Tests: `a_closed_provisional_gate_reads_no_ca_generation_and_mints_none`, `a_ca_generation_is_read_and_a_malformed_one_is_never_zero`,
  `legacy_closes_only_when_every_root_is_generation_one_or_later` (`mycelium-core/src/tls.rs`); the shipped binary's
  refusal, `scripts/check-shipped-ca-generation-refusal.sh` (CI).

**A client principal's mark keeps the certificate that raised it** (#768's M4). The client-certificate journal
(`identity/client-certs.journal`) gains a `RaisedWithCert` entry, appended in place of `Raised`, so a mark restored at
start is judged again against the node's roots. The key at a mark is current only while its certificate verifies: after
a change of roots, a client whose key was not re-issued under the successor reads `Unknown`, is no longer a grant
holder "with a certificate on record", and its key is withdrawn from the execution authority's external-issuer set.
A mark restored from an older `Raised` entry (no certificate) holds as before until the first change of roots, then
reads `Unknown` until a verifying record re-establishes it.
- **Downgrade:** an older binary skips `RaisedWithCert` with its warning, and so loses the marks written after the
  upgrade (a client then holds the standing its newest visible record gives).
- Test: `client_marks_are_re_judged_at_a_change_of_roots` (`src/agent/succession_tests.rs`).

**A mesh session is re-judged when the roots change.** Each live session — inbound and outbound — judges its peer's
certificate again against the new roots before its next frame, and closes when they refuse it. Each close is counted by
side and by why (`GET /stats` `sessions_closed_by_roots`: `inbound_old_root`, `inbound_predates_change`,
`outbound_old_root`, `outbound_predates_change` — "predates the change" when the peer's key already has standing under
the new roots, so the peer holds a successor certificate and the session merely carried its old one; read only from a standing the fold has re-judged under the current roots — before that, a close counts as an old-root peer's). The handshake
anchors (`peer_anchor_keys`) are cleared at a change of roots, and an anchor from a handshake judged under the old roots
is discarded. Each new inbound session's certificate is judged once more on its first frame (one chain check per
connection). **Expiry is not a change of roots, stated (#805's confirm round N5):** an established session with a peer
whose certificate expires stays open until the next change of roots, while that peer's signed writes are refused once its
expired anchor is dropped.
- **The reconnect burst, stated (#805's review F10):** at a narrow, every session that was established before the
  peer's cutover carries an old-root certificate, so each closes at its next frame and reconnects with a new handshake —
  across a fleet, at about the same time. The reconnect is the writer's own on its next frame (with its existing
  jittered backoff on a failure); no further jitter is added.
- Test: `an_established_session_to_an_old_root_peer_is_dropped_at_narrowing` (`src/agent/succession_tests.rs`),
  `an_anchor_from_a_handshake_judged_under_old_roots_is_not_recorded` (`mycelium-core/src/tls.rs`).

**A rotation and a change of roots have one owner.** `rotate_identity` holds the identity's owner from building its
material to activating it, across its propagation wait, and a change of roots waits for it: `activate` no longer
refuses a rotation whose new key was already saved and published (#796's review, must-address 8).
- Test: `a_rotation_and_a_change_of_roots_have_one_owner`.

**API.** mycelium-core (`tls`): `CA_GENERATION_OID`, `CA_GENERATION_OID_IS_PROVISIONAL`, `ca_generation`,
`CaGenerationError`, `ca_generation_oid_open`, `ca_generation_oid_der`, `ca_generation_extension_der`,
`roots_close_legacy`, `cert_issuer_der`, `cert_not_after_ms`, `mint_ca_at` and `issue_client_cert_for_key` (both
`#[doc(hidden)]`), and `with_not_after_for_test` (test builds and `test-support` only) are new;
**`NodeTls::record_anchor` takes a third argument**, the roots generation the handshake was judged under (an embedder
calling it passes `roots_generation()` read before it loaded the client config); `GossipStream::peer_cert_der` is new;
`KeyStanding` gains `legacy_closed`, `set_legacy_closed` and `anchors_key`; `NodeTls` gains `note_session_closed` and
`sessions_closed_by_roots`. mycelium: `SharedExternalIssuers::withdraw_client_key` and
`TrustedExternalIssuers::withdraw_client_key`; the Cargo feature `provisional-ca-generation` (test lines only).
Nothing is removed or renamed.

*Check:* `grep -rn "record_anchor(" --include='*.rs' .` — every call passes a generation.

## 118. A signed grant decision carries a grade; a consent principal decides by its own table; `signed_with` on the record, the envelope and a rule (2.41.0, identity-and-lifecycle I7, PR 2)

*Numbered 118 because §117 is #805's (merged) and an open pull request holds §116 (#806) at the time of writing.*

§112 built the consent certificate and its principal. This change lets a consent principal **decide**: the node a
signed grant decision is addressed to verifies a P-256 signature, checks the grade the body names against the
certificate's, and records which key signed and with what grade
([consent certificates](../features/consent-certificates.md)). **Not in a shipped binary yet**, as §112: while the
grade extension's OID is provisional a build without the test-only feature `provisional-consent-grade` verifies no
consent signature, refuses a consent decider's decision by name (`422 consent_grade_oid_provisional`) before it reads
a key, and refuses to start with a `gateway_consent_principals` table. **For a fleet with no consent certificate,
nothing changes** but the additive fields below.

- **Upgrade verifiers before a signer names a grade.** `signed.grade` is new. A decision body without it is
  byte-for-byte what it was, and its message and every signature over it are unchanged, so a pre-upgrade SDK's
  decisions verify as before. A node before this change refuses a body that carries `grade` (`SignedDecision` refuses
  unknown fields). The SDKs' `sign_grant_decision` / `signGrantDecision` name no grade unless asked.
  **The older node's behaviour here and below was read from the v2.40.0 tag, not run**: at that tag `SignedDecision`
  and `RuleDecl` refuse unknown fields and `GossipConfig` does not, so a v2.40.0 node refuses a body carrying `grade`,
  refuses a unit file carrying `signed_with`, and ignores a `gateway_consent_principals` table while admitting no
  consent decider. No two-version fleet was run.
- **A service's decision is recorded `service`.** A `token:{issuer}/{name}` decider signing with its client
  certificate's Ed25519 key names no grade, or `service`. Naming any other grade is refused
  `403 decision_grade_mismatch`.
- **A consent principal's decision names its certificate's grade.** `consent:{issuer}/{name}` signs with the P-256 key
  its consent certificate names: `signed.k` is the base64 of the 65-byte uncompressed point and `signed.sig` the
  base64 of an ASN.1 DER ECDSA signature over SHA-256. Refused by name: no grade (`403 decision_grade_missing`), an
  empty one (`400 decision_grade_empty`), a grade other than the certificate's (`403 decision_grade_mismatch`),
  `recording` outside a `sim` build (`403 recording_grade_outside_sim`), an Ed25519 key under a consent principal or a
  P-256 key under a service principal (`403 not_the_decider`).
- **The grade is the certificate's at the principal's mark.** One key can hold two consent certificates with different
  grades (a re-issue over the same public key), at the same record path. The grade read is that of the certificate
  the principal's mark names — at a node that has read the newer one. (A node that has not is covered by the
  entry's `signed_with`, above.) If another certificate for the key sits at the path — an older one written back by any
  member — the grade is unread, the decision is refused `not_the_decider` (*"…its grade cannot be read"*), and the node
  counts it on `GET /stats` as `consent_grades_unread`. Republish the newest certificate to recover.
- **`gateway_consent_principals`** (new `GossipConfig` field):

  ```toml
  [[gateway_consent_principals]]
  name = "richard"
  scopes = ["grant:issue"]
  signed_with = "tty"
  ```

  A consent decider holds `grant:issue` only through this table, **in every build** — a gateway without `compliance`,
  where every service decider holds it, admits no consent decider it was not given. `validate()` refuses any scope
  but `grant:issue` (`*` included), a repeated name, and a name no consent certificate can carry (one segment of
  1–128 ASCII letters, digits, `-`, `_`, `.`; not `legacy`). `start()` refuses a non-empty table in a build without
  `gateway` and `tls`, and in a build that reads no consent certificate. There is no environment form.
- **`signed_with` on the entry is required, and binds the grade outside the KV** (the maintainer's decision of
  2026-11-17). It names the one consent grade this gateway accepts for the principal — the unit file's word, here a
  single grade, since a certificate carries one. `validate()` refuses an entry without it, or naming anything but a
  consent grade (`service` included). A consent decision is admitted only when **three statements agree**: the grade
  the signed body names, the grade of the certificate this node read, and the entry's. Body and certificate
  disagreeing is `403 decision_grade_mismatch`; the two agreeing and the entry not, `403
  decision_grade_not_accepted`, counted on `GET /stats` as `consent_grades_not_accepted`.
  - **Why.** The certificate is a KV record. Any member can write an older, genuine certificate for the key back at
    its path, and a node that never read the newer one — a gateway that joins later, or one rebuilt with an empty
    persistence directory — has the older one as the newest it knows. The entry is the operator's own configuration,
    which no member can write, so **a node never relies on which certificate reached it first**.
  - **Re-certifying a key at another grade is two deliberate acts, in this order:**
    1. **update `signed_with` at each gateway that admits the principal** (a restart: the configuration is read at
       start);
    2. **then** re-certify at the CA (`tls issue --grade`) and publish the new certificate.

    Between the two, every gateway refuses the principal's decisions (`decision_grade_not_accepted`: the certificate
    still carries the old grade). That outage is the fail-closed side, and the counter shows it.
    **Done the other way round — re-certified first, an entry still naming the old grade — there is a window at that
    gateway**: a node there that has read the new certificate refuses (the entry disagrees), but a node that never
    read it and finds only the older certificate at the path — written back by a member, on a gateway that joined
    late or lost its persistence directory — still admits a decision at the **old** grade, because body, certificate
    and entry all name it. The window closes when that gateway's entry is updated. So the entry goes first.
  - **What this does not close.** It binds the *grade*, not the *key*. A node that never read a newer certificate
    for a **different** key of the same principal, at the grade the entry accepts, takes the older key as current:
    the supersession residual of `sys/client-cert/` ([owner-signed records](../wiki/dev/owner-signed-records.md),
    status *Partly*), which is not only a restart without `[persistence]` — a node that **joins late, with
    `[persistence]`**, and never read the newer record is in the same position.
    - *What its holder gets:* the holder of a superseded consent key can approve, refuse and revoke grants as that
      principal, within policy.
    - *What it needs:* the old private key; the newer record absent from that node's view; and a gateway that joined
      after, or lost its persistence directory.
    - *When it ends:* when the newer certificate is read there.
    - *What an operator can do meanwhile:* **remove or rename the principal's `gateway_consent_principals` entry** at
      that gateway. With no entry the principal decides nothing there, whichever key signs.
- **A consent principal never holds a grant.** A decision for a request under a `consent:` holder is refused
  `409 consent_holder`: a consent key proves no possession, so the grant could never be presented.
- **A policy keyed on `token:` principals does not match a `consent:` decider.** A deployment that admits a developer's
  decisions by a rule for `token:{issuer}/{name}` adds a rule for `consent:{issuer}/{name}`: the two are different
  actors. This holds for the reference evaluator and for any adapter (a Cedar policy naming the `token:` principal
  as `principal ==` needs the `consent:` one beside it).
- **`signed_with`** is on the evidence record's `signed_decision`, on the `ActionEnvelope` a decision is evaluated
  with, and copied onto the refusal and revocation records: `{ "key": "ed25519" | "p256", "grade": …, "grade_source":
  "certificate_scheme" | "operator", "certificate_issued_ms": …, "certificate_sha256": … }`.
  - **The verified statement is the evidence journal's.** The journal is node-local and append-only, and its record is
    what the node that verified the decision wrote. `certificate_issued_ms` (and, for a consent key,
    `certificate_sha256`) name the certificate the grade was read from, so an auditor can tell which one after a
    re-issue over the same key.
  - **The copy on a `grant/…/refused` or `grant/…/revoked` record is unsigned.** Those KV records are not signed
    (inventory rows in [owner-signed records](../wiki/dev/owner-signed-records.md); to close under I4a), any admitted
    member can rewrite them, and `GET /gateway/grants/request/{request}` serves what is there. Nothing decides on that
    copy. Do not read a grade from it: read the journal, or re-verify the record's `signed` body
    (`SignedDecision::verify_signature`) and read `signed.grade`.
  - **An issue has no copy outside the journal.** The issued record is the signed grant; it carries no `signed_with`.
 **`grade_source: "operator"` means what it says**: a consent grade is what the
  operator who issued the certificate was told about where the key lives. The fleet CA signed that statement; no
  node observed it, and none can. `tty` may have been signed by any process running as the user, and
  `os_presence(macos, unbound)` shows at most that a person was present, not what they were shown.
- **A rule can accept a set of grades.** In a unit file:

  ```toml
  [[rule]]
  actor = "consent:fleet/richard"
  operation = "grant.issue"
  resource = "tool:weather.forecast"
  signed_with = ["os_presence(macos, unbound)"]
  ```

  In code, `Rule::accepting_grades`, which returns `Err` for a grade that does not exist. The rule applies only to a
  grant decision signed with one of them. It is a set, not a
  minimum — the grades are not ordered — and an unsigned decision is none of them. A unit file naming a grade that
  does not exist is refused by name; **a reader before this change refuses a unit file carrying the key**, so declare
  it once every node is upgraded. `mycelium test --faults grant` drives an unsigned decision, so it does not issue
  under a rule that names `signed_with`.

**API.** Breaking, in the open: `SignedDecision` gains `grade: Option<String>`, `Rule` gains `signed_with:
Vec<String>` and `RuleDecl` gains `signed_with`, so a struct literal of any of them breaks — **and all three are now
`#[non_exhaustive]`**, as §109 made the configuration structs, so the next field is additive. Outside the crate,
build a `SignedDecision` with `sign_grant_decision`, `sign_grant_decision_graded` or the new
`SignedDecision::from_parts`; a `Rule` with `Rule::new` and its builder methods (its fields stay assignable); a
`RuleDecl` from a unit file or the new `RuleDecl::new`. A literal of any, with `..` or without, no longer compiles
(each type's doc holds the `compile_fail` twin). Additive: `KNOWN_GRADES`, `SignedWith::from_certificate`,
`SignedWith::same_grade_as`, `/stats`' `consent_grades_unread`, `consent_grades_not_accepted` and `consent_certificates_provisional`, `grant_decision_message_graded` (`grant_decision_message` is unchanged and
is the no-grade form), `sign_grant_decision_graded`, `SignedDecision::message`, `SignedWith` (`#[non_exhaustive]`),
`GRADE_SERVICE`, `recording_grade_accepted_when`, `ActionEnvelope::signed_with` and its builder method,
`Rule::accepting_grades`, `GatewayConsentPrincipal` (`#[non_exhaustive]`; `GatewayConsentPrincipal::new(name, signed_with)`), `CONSENT_PRINCIPAL_SCOPE`,
`GossipConfig::gateway_consent_principals`, `mycelium_core::tls::verify_consent_p256`. `mycelium-py`'s
`grant_decision_message` and `sign_grant_decision` take an optional `grade`; `mycelium-ts`'s `grantDecisionMessage`
and `signGrantDecision` likewise, and `SignedDecision` gains an optional `grade`. **Unchanged by decision:**
`verify_bytes`, `client_key_standing`, `ClientSigned.key`, `ClientSigner::new` in all three languages,
`TrustedExternalIssuers::set_client_key`, lock-order row 76: a consent key signs no call and proves no possession.

*Check:* the evidence journal of the node the decision was addressed to: the `Decided` record's
`signed_decision.signed_with` (the grade, its source and the certificate it was read from), and, where a rule read
the grade, `signed_with grade=… key=… source=…` in its `checked`. Not the copy on a KV record, which is unsigned.
`GET /stats`: `consent_grades_unread` and `consent_grades_not_accepted`.

Tests: `src/agent/consent_decision_tests.rs`; `the_graded_decision_vector_is_the_same_in_every_language` (Rust, pytest,
jest, over `tests/fixtures/decision/vector.json`); `a_consent_principal_holds_grant_issue_or_nothing`
(`mycelium-core/src/config.rs`); `a_rule_accepts_a_set_of_grades_and_never_an_unsigned_decision`
(`src/agent/action_evaluator.rs`); `a_rule_naming_the_grades_it_accepts` (`src/capability_config.rs`).

## 119. A rule with no limit decides while the evidence journal is being read, and under one that cannot be read; an unreadable journal is logged and counted (2.41.0, #811)

*Numbered 119 because open pull requests hold §116 (#806) and §118 (#810) at the time of writing; the sections are in
order once they merge.*

This applies to a node that has an evidence journal and an evaluator with at least one rule limited over history
(`at_most`). On such a node every decision asks for the actor's history, which is read from the journal in the
background from when the evaluator is attached (guide 20, *What the history is*).

**Before.** While the journal was being read, and for as long as the node ran if the journal could not be read, a call
under a rule with **no** limit was permitted only while its actor had no decision recorded at that enforcement point.
From the actor's second decision on, each such call was refused `-32031` `authority_not_established` with the reason
*the actor's history kept changing while this decision was made on it*. Nothing was changing: the version a permit is
admitted at was a constant 0 whenever no history could be given, and every recorded decision moves an actor's version
off 0.

**Now.** Those calls are permitted, and each permit is counted into the actor's history, so a limited rule that
matches the same operation and resource counts it once the history is read. **Rules with a limit are unchanged: with
no history they are not established**, during the read and under an unreadable journal alike. A limit cannot be passed
by corrupting the journal; corrupting it turns the limited rules into refusals.

**What an operator of an unreadable journal sees, which is new.** Before, such a node refused nearly everything, with
a misleading reason. Now it serves every call under an unlimited rule and refuses every limited one, so the refusals
are no longer what gives it away. Two signals replace them:
- one `WARN` when the read fails, naming the journal's path and the cause (`the evidence journal could not be read
  into the actor histories …`);
- `/stats` gains `evidence_history_unreadable`: `1` from the failed read until the node is restarted over a readable
  journal; `0` while the journal is being read, once it is read, and on a node with no journal or no limited rule
  (which never reads it). In memory, per node.

**An evaluator of your own.** `ActionEvaluator`'s contract is that a decision needing history returns `Indeterminate`
when the history is `Unavailable`; the reference evaluator does. An evaluator that permits on an unavailable history
against that contract was, by the same accident, held to one permit per actor while no history could be given. It is
not held now: the door admits what the evaluator permits.

- Test: `a_rule_that_needs_no_history_permits_each_call_when_none_can_be_read`, `an_unreadable_journal_is_counted_on_stats`
  (`src/agent/http/ae_seam_tests.rs`); `permits_decided_before_the_history_is_read_are_each_admitted`,
  `permits_admitted_during_the_read_are_counted_once_it_is_read` (`src/agent/evidence_journal.rs`).

*Check:* `curl -s http://NODE:HTTP_PORT/stats | jq .evidence_history_unreadable` — `0` on every node. A `1` means that
node establishes no limited rule: find the `WARN` naming the journal, repair or replace the file, and restart.

## 120. `mycelium tls commit` and `ca-commit.pem`: a CA commits to its successor and a node pins the commitment; the kept-anchor budget counts what a node keeps now (2.41.0, identity-and-lifecycle I2, PR 2b-1)

The first part of the succession protocol (`docs/plans/identity-and-lifecycle.md` row I2, §8 row "I2 (PR 2b-1 of 7)"):
the commitment and the node's pin of it, and the compaction of the kept-anchor journal. **Nothing here changes what a
node trusts**: the record the successor signs and the phases that act on it are the row's next PR. **No shipped build
makes or reads a commitment yet**: a successor is a generation-1 CA, and the `caGeneration` extension's OID is
provisional (§117), so `tls commit` and a node given a `ca-commit.pem` both refuse by name until the registered arc
replaces it. A node that is given no commitment behaves exactly as before.

**`mycelium tls commit --ca-dir <dir> --successor <dir>` (new).** On the issuer's host, the fleet CA in `<ca-dir>`
commits to its successor: a successor CA is minted into `<successor>` (the same fleet id, the old CA's generation plus
one) and `<ca-dir>/ca-commit.pem` is written — the successor's certificate, and the **old** CA's signature over its own
certificate's digest and the successor's. It names the successor and nothing else. **A CA commits once**: a second run
is refused naming the existing `ca-commit.pem`, and mints nothing. The successor's files, the commitment and their
directories are synced to disk before the command returns (the commitment's bytes before its name); an empty or
damaged `ca-commit.pem` — what a crash could leave — is refused by the next run as an interrupted one, with what to do,
never read as a commitment already made. The sync order is read from the code; no test witnesses it. `--format json` prints a `mycelium.tls/1` document
(`command: "commit"`, the two paths, the successor's SPKI SHA-256; no key material).
- Test: `tls_commit_commits_once_and_a_second_run_changes_nothing`,
  `a_commitment_is_the_old_cas_signature_over_its_successor_and_every_other_is_refused_by_name`,
  `a_closed_provisional_gate_refuses_tls_commit_and_a_commitment_and_writes_nothing` (`mycelium-core/src/tls.rs`),
  `tls_commit_is_refused_by_the_binary_as_it_ships_and_writes_nothing` (`src/main.rs`; since §196
  `tls_commit_in_the_binary_as_it_ships_commits_under_the_registered_arc`), and CI's
  `scripts/check-shipped-ca-generation-refusal.sh` against the release's binary.

**A node pins the commitment its operator places, and only that.** An operator copies `ca-commit.pem` into the node's
certificate directory (`[tls] auto_cert_dir`). At start the node assesses it against the root it trusts — the named CA
signed it, the successor is a distinct CA of the next generation — and **pins it**: the commitment is written to
`{auto_cert_dir}/succession/pin-{predecessor}.pem` (a temporary, fsynced, renamed, the directory fsynced) before the
node goes on. **A pin is per committing CA** (the maintainer's decision of 2026-11-18): `{predecessor}` is the 64 hex
digits of the SHA-256 of the committing CA's certificate, a node holds at most one pin per CA, and once it trusts the
successor it pins **one** commitment from the successor the same way, keeping the first. The operator's file is never written. New refusals at start, each by name:
- **a commitment the node cannot assess** — malformed, carrying a private key, signed by another key, naming a CA that
  is not the node's root, a successor of the wrong generation — refuses the start. It is never read as "no commitment";
- **a node holding a commitment (the file, or a pin) with no `[persistence]`** refuses the start, naming
  `[persistence]`: a succession needs a node that remembers across a restart what it no longer trusts;
- **a pin that can no longer be placed** — its committing CA is not a root the node trusts, nor is its successor, and
  no other pin continues from it — or one damaged or under another CA's name, refuses the start, naming that one file
  and the way out: remove **that file**. The node's other pins are untouched, and the directory will hold the
  node's phase from the release that adds the phases, so it is not the thing to remove.

**A second commitment from the same CA is refused and counted, wherever it is seen.** A node that pinned one
commitment keeps it, and the operator's file beside a pin is assessed before it is called anything:
- a second commitment **the pinned CA's key signed**, naming another successor, is refused and counted
  (`ca_commitment_conflict`); the start goes on with the pin and the log names both digests;
- a file the node cannot read as a commitment — empty, damaged, carrying a private key — or one a CA it trusts did
  not sign **refuses the start** by name, with a pin exactly as without one. It is never called a conflict;
- a commitment from a CA the node holds **no pin for**: pinned, if that CA is a root the node trusts (the successor's
  own commitment to its successor, on a node that now trusts the successor — a different promiser, and no conflict);
- **the one difference a pin makes:** a well-formed commitment from a CA the node does not trust (yet) — the
  successor's commitment placed before the node has cut over — pins nothing either way. On a node with **no pin** it
  refuses the start (unknown predecessor). On a node **holding a pin** the start goes on: the file is warned by name,
  reported on `GET /stats` as `ca_commitment_file_untrusted_ca` (the operator's file's own signal, apart from the
  KV's `ca_commitment_unverified`), and read again at the next start — so pushing the successor's commitment to a
  whole fleet does not stop the nodes that have not cut over from restarting. The difference is one constant
  (`EARLY_COMMITMENT_BESIDE_A_PIN_STARTS`), and it stays as built (the maintainer's decision of 2026-11-20).

**Removing a pin, and what it takes with it.** A pin stands when its committing CA is a root the node trusts, or its
successor is, or its successor committed in another pin that stands. So removing a pin leaves the pins of **later**
CAs untouched, and makes every **earlier** pin unplaceable if they stood only through it: the next start is refused
naming every such file at once. **A spent pin's signature is not checked at a start** — the pin does not carry its
committing CA's certificate — so it is the node's own record of a succession it went through, and nothing reads a
successor from it for trust. **"Per CA" is per CA certificate:** a CA re-issued under the same key with another
certificate is another committing CA, and a pin for the old certificate then refuses the start.

There is no in-band way to replace a pin. To change one deliberately an operator removes that CA's pin file,
`succession/pin-{predecessor}.pem` (`docs/operations/cert-rotation.md` says what that costs).
- Test: `a_node_pins_the_operators_commitment_persists_it_and_refuses_another`,
  `the_successors_own_commitment_is_pinned_beside_a_spent_pin_and_a_second_from_it_is_refused`,
  `a_commitment_from_a_ca_the_node_does_not_trust_yet_is_refused_by_name_and_pins_nothing`,
  `a_spent_pin_is_kept_and_an_unassessable_one_refuses_the_start_until_that_pin_is_removed`,
  `a_pin_under_another_cas_name_and_a_damaged_pin_refuse_the_start_naming_the_file`,
  `removing_a_middle_pin_refuses_the_start_naming_every_pin_that_no_longer_stands`,
  `beside_a_pin_an_unverifiable_operator_file_is_not_a_conflict` (`mycelium-core/src/tls.rs`);
  `a_node_pins_one_commitment_per_committing_ca_and_keeps_both_across_restarts`,
  `a_node_holding_a_commitment_without_persistence_refuses_to_start_by_name`,
  `a_node_pins_from_the_operators_file_publishes_it_and_keeps_the_pin_across_restarts` (`src/agent/ca_commit_tests.rs`).

**A new KV namespace, `sys/ca-commit/{node}/{predecessor}`, for detection only.** A node publishes each commitment it
pinned, while it trusts that commitment's CA, under its own key and republishes it when it is overwritten or removed.
Every node compares a copy it sees with the pin it holds **for that copy's CA** (a verifiable copy from a CA it holds
no pin for is not a conflict):
a copy no root it trusts signed is read as absent and counted (`ca_commitment_unverified`), and a copy the CA's key
**did** sign that differs from the pin is refused and counted (`ca_commitment_conflict`) — two commitments from one CA
are a mistake or a stolen CA key, and this is where it shows. **A copy in the KV is never pinned**: a node with no
operator's file holds no commitment, whatever the KV carries. `GET /stats` gains `ca_commitment_pinned`,
`ca_commitment_pins` (the count: one per committing CA), `ca_commitment_conflict`, `ca_commitment_unverified`,
`ca_commitment_file_untrusted_ca` and
`ca_commitment_scan_skipped`.
- **The scan is bounded, because any member can write any key under the prefix.** A value over 4 KiB is skipped
  unread (a commitment is under 2 KiB); a scan reads at most 1,024 copies, in key order **from where the last scan
  stopped**, wrapping, so with `n` readable copies every one is read within `ceil(n / 1,024)` scans — keys that sort
  ahead of a genuine copy delay its reading and do not hide it (the bound is for a key set that stands still: under
  churn the delay grows with the flood); `ca_commitment_scan_skipped` is a gauge of what the
  last scan left for the next. Each distinct copy is counted once and never again; past 1,024 distinct unverified
  copies (64 distinct conflicts, in a set of their own) in a process's life a further distinct one is not counted. The prefix is under `sys/`, so the raw KV routes refuse a
write to it as they do any owned key. An older node ignores the namespace.
- Test: `a_kv_copy_of_a_commitment_is_compared_with_the_pin_and_never_becomes_one`,
  `a_kv_copy_is_compared_with_the_pin_for_its_own_ca_and_never_pins`,
  `a_flooded_prefix_is_counted_once_and_never_again`, `a_scan_reads_a_bounded_number_of_copies_and_reports_the_rest`,
  `a_conflict_behind_a_flood_of_keys_is_counted_within_a_bounded_number_of_scans`,
  `a_value_too_large_to_be_a_commitment_is_skipped_unread`.

**The kept-anchor budget counts the anchors a node keeps now** (the maintainer's decision of 2026-11-17; it replaces
§117's "32 per node" over the node's life). When the budget is met and the identity journal still holds `Anchor`
records of certificates the node has since dropped, the journal is **compacted**: the records the node still needs are
written to `revocations.journal.compact`, that file is fsynced and renamed over the journal, and the directory is
fsynced. Counted revocations and saturation marks are carried over unchanged, as is any record this binary cannot
decode or would not restore. **The last record of a peer the node keeps nothing of is kept too**: that record is the
node's memory that it once anchored the peer, which is what makes such a peer trusted for nothing after a restart
instead of reading as legacy (§117); it leaves once a certificate of the peer is kept and journaled again. A crash before the rename leaves the journal as it was (the next start removes the temporary); a crash after
it leaves the compacted journal, whole. The on-disk format is unchanged: the same frames, fewer of them.
- **Behaviour change:** a long-lived node whose peers rotate often no longer reaches a point where every further anchor
  is "kept in this process only". `identity_anchor_journal_refused` now counts only a node that keeps more than the
  budget **at once** (32 certificates per peer, 65 536 in all), which is refused by name as before.
- `GET /stats` gains `identity_anchor_journal_compacted` (records removed) and `identity_anchor_compaction_failed` (a
  failed compaction leaves the journal as it was and is tried again after a minute).
- **Downgrade, stated:** an older binary reads a compacted journal as it reads any other.
- Test: `the_anchor_budget_counts_the_anchors_kept_now`, `a_certificate_past_the_anchor_budget_is_counted_once`,
  `a_crash_before_the_compactions_rename_leaves_the_journal_as_it_was`,
  `a_crash_after_the_compactions_rename_leaves_the_compacted_journal_whole`,
  `a_compaction_that_changes_nothing_leaves_the_journaled_set_as_it_was` (`src/agent/revocation.rs`);
  `a_rewrite_keeps_the_chosen_records_and_later_appends_land_in_the_new_file`,
  `a_compaction_syncs_the_new_file_renames_it_and_syncs_the_directory`,
  `an_open_removes_the_temporary_of_a_compaction_that_stopped_before_its_rename`
  (`src/agent/journal_repair_tests.rs`); `an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget`,
  `a_change_of_roots_compacts_the_anchor_journal_before_it_answers` (`src/agent/succession_tests.rs`).

**API.** mycelium-core (`tls`): `CaCommitment`, `CaCommitError`, `CommitmentPins`, `PinnedCommitment`,
`OfferedCommitment`, `commit_successor`, `pin_ca_commitment`, `held_ca_commitment`, `ca_commit_pin_file`, `sha256`,
`CA_COMMIT_FILE`, `CA_COMMIT_PIN_PREFIX`, `CA_COMMIT_PIN_SUFFIX`, `EARLY_COMMITMENT_BESIDE_A_PIN_STARTS`, `CA_COMMIT_PEM_LABEL` and `SUCCESSION_DIR` are
new. mycelium: `commit_successor`, `CaCommitment`, `CaCommitError`, `CA_COMMIT_FILE`, `ca_commit_key` and
`CA_COMMIT_PREFIX` are re-exported. Nothing is removed or renamed, and no configuration field is added.

*Check:* `ls <auto_cert_dir>/ca-commit.pem <auto_cert_dir>/succession 2>/dev/null` on each node — a node that holds
either needs `[persistence]`; `grep -rn "identity_anchor_journal_refused" <your dashboards>` — it no longer rises with a
node's age.

## 121. `mycelium dev consent`: a developer's software consent key, its prompt and its signer; `dev` signs only at `tty` (2.41.0, identity-and-lifecycle I7, PR 3a)

*Numbered 121 because open pull requests hold §116 (#806) and §120 (identity-and-lifecycle I2, PR 2b) at the time of
writing.*

§112 built the consent certificate and §118 the decision. This change builds the developer's side for a **software**
key ([consent certificates](../features/consent-certificates.md)). **Not in a shipped binary yet**, as §112 and §118:
while the grade extension's OID is provisional, a build without the test-only feature `provisional-consent-grade`
refuses every `mycelium dev consent` verb by name (`consent_grade_oid_provisional`, exit 2) before it resolves a
directory, and writes nothing. **Nothing existing changes**: the subcommand, the two modules and the output schema
are new.

- **A second release blocker, which is not an OID.** A consent decision's signature names the request's id, its
  holder and the decision's terms. It does not name the tool, the resource or the digest the approver was shown, and
  the node issues the grant from its own copy of an unsigned request record. So an approval can be applied to another
  call by rewriting that record, and admitted again within the freshness window by tombstoning the answer (the
  [feature page](../features/consent-certificates.md) says exactly what can and cannot be changed). This predates
  this change (#754, #810); it matters now because a person is shown the record. The maintainer decided on
  2026-11-18 that the approver signs what it saw, as its own change, and that no release carries consent decisions
  before it: `scripts/check-release-blockers.sh --release` fails while
  `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `true`.
- **New subcommand: `mycelium dev consent key | enrol | approve`.** `mycelium dev` was not a subcommand before;
  identity-and-lifecycle N4 (`mycelium dev --isolate`) will share the word. Exit codes: 0 done, 1 some request not
  signed and admitted, 2 usage or a refusal by name.
- **Where the key is kept.** `~/Library/Application Support/mycelium/consent/` on macOS;
  `$XDG_DATA_HOME/mycelium/consent/`, default `~/.local/share/mycelium/consent/`, on Linux. Files:
  `consent+{issuer}+{name}+{digest}.key.p8` (PKCS#8, `0600`; the digest is 16 hex digits of the principal's SHA-256,
  so principals differing only in case are separate files on a case-insensitive filesystem), `.pub.pem` and
  `.cert.pem` beside it, the directory `0700`. A key made by an earlier, unreleased build of this change under a
  name without the digest (`consent-{issuer}-{name}` or `consent+{issuer}+{name}`) is not found
  (`no_consent_key`): run `dev consent key` again and have the new key certified. No release used those names.
  `HOME` unset or relative is refused (`consent_dir_unresolved`).
- **Never in a worktree, by the real path.** Every symbolic link in the directory's path is resolved first, and the
  real path must have no `.git` at or above it (`consent_dir_in_worktree`). That covers a repository's worktree, a
  linked worktree, a home directory with a `.git` in it, and a link above the directory that leads into one.
  **It does not cover** a home tracked by a repository whose `.git` is elsewhere (`git --git-dir=…
  --work-tree=$HOME`): nothing in the home says so, and `dev` does not detect it. Keep the consent directory out of
  such a repository yourself (`Library/` or `.local/share/mycelium/` in its ignore file).
- **What `dev` checks before it reads the key, and refuses, never narrows.** The file: opened without following a
  link; a regular file; owned by you (`consent_key_not_owned`); closed to group and others (`consent_key_too_open`);
  with one name, not hard-linked elsewhere (`consent_key_hard_linked`). Its directory: a directory, not a link,
  yours, closed to group and others (`consent_dir_too_open`). Each directory above it up to your home: not writable
  by group or others, and yours or root's (`consent_dir_ancestor_too_open`). Fix with `chmod 600` / `chmod 700` /
  `chmod go-w`.
- **On macOS an ACL is not read.** A file whose mode is `0600` and which carries an access-control entry for another
  user loads. `ls -le` shows a `+` after the mode when an ACL is present; `chmod -N <file>` removes it. `dev consent
  key` says so when it creates a key on a Mac. Accepted by the maintainer for the software key (2026-11-20).
- **`dev` signs with a software key only under a certificate graded `tty`.** If the operator ran `tls issue --grade
  os_presence(macos, unbound)` or `--grade recording` over a key `dev consent key` made, `dev consent enrol` refuses
  the certificate and `dev consent approve` refuses to sign (`grade_not_this_keys`). Re-issue with `--grade tty`, and
  name `signed_with = "tty"` on the principal's `gateway_consent_principals` entry (§118). This is `dev`'s own
  refusal about its own key. No node can make that check, and the grade on a certificate stays the issuing
  operator's statement. A certificate that is not valid now is refused too (`certificate_expired`,
  `certificate_not_yet_valid`), and so is one whose validity cannot be read.
- **A replaced key needs a new certificate.** `dev consent key --force` makes a new key; the old certificate no
  longer names it, and `approve` refuses (`enrolled_key_mismatch`) until the new public key is certified and
  enrolled. Publishing the new certificate supersedes the old consent key at every node that reads it (§112).
- **A request `dev` will not show.** `dev` shows a request only when its record's arguments hash to the digest the
  record names. A request whose arguments are withheld by a data class, are over the 16 KiB rendering cap, or hold a
  number of magnitude 2^53 or more, is answered `arguments_unverified` and cannot be approved with `dev`; a service
  decider can still decide the first two.
- **What the prompt shows.** Printable ASCII as itself; everything else, in the arguments as in the identifiers, as
  a `\u{…}` escape, and a space after a space likewise. Arguments in another script are shown as escapes. The lines
  an approval is about are the last on the screen of a terminal at least 80 columns wide; the width is not read.
  Arguments cannot be padded with blanks into rows that copy those lines; filled with a visible character they
  still can line up such rows, plainly filled and above the real block, which is always last.
- **Type the answer after the prompt appears.** `approve` discards whatever was typed at the terminal before it
  shows a prompt, entered or not, and says how many entered characters it discarded. A second `approve` typed while
  the first request was being answered does not approve the next one.
- **One `dev` per terminal, and pipe the ids.** Two `dev` processes sharing a terminal are not serialised. `approve
  -` is refused when standard input is the terminal (`requests_from_a_terminal`).
- **The bearer `approve` needs** holds `grant:read` and `grant:relay` and nothing else. It decides nothing: the
  decision is the consent key's, and the consent principal needs its own `gateway_consent_principals` entry (§118).
  `--token`, or `MYCELIUM_GATEWAY_TOKEN` as `mycelium declare` reads it. `dev` trusts the gateway it is pointed at,
  and the path to it, for what the record says.
- **Output.** One JSON object per request on standard output, schema `mycelium.dev.consent/1`: `request`, `answer`
  (`signed`, `dismissed`, `busy`, `unknown_request`, `ambiguous_request`, `record_unreadable`,
  `arguments_unverified`, `record_changed`, `enrolment_refused`, `request_id_too_long`, `no_terminal`, `not_signed`,
  `gateway`), and for `signed` the `decision`, `gateway_status` and `gateway_answer`. `signed` means `dev` signed and
  sent; whether the node admitted it is `gateway_status`. More than 8 ids on one command line: the rest are `busy`.
- **New public items.** `mycelium::dev_consent` (`Store`, `Enrolment`, `PromptRecord`, `Prompt`, `Approver`,
  `TtyApprover`, `queue`, `answer_one`, `serve`, `Answer`, `Refusal`, `Gateway`, `shown_text`, `shown_id`,
  `sh_quoted`), under
  `tls` and `gateway`; `mycelium_core::consent_key` (`SoftwareConsentKey`, `ConsentKeyRefusal`, `create_dir`,
  `store_public`, `load_public`, `real_path`, `guarded_ancestors`), under `tls`;
  `mycelium_core::tls::CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` and `cert_validity_ms`. `Refusal`, `Answer` and `ConsentKeyRefusal`
  are `#[non_exhaustive]`.
- **Dependencies.** Under `tls`, on unix, `rustix` becomes a dependency of `mycelium` (the terminal flush) and of
  `mycelium-core` (this process's uid). A build without `tls` does not compile it. It was already in a node's tree
  through `reqwest`; no crate is added to the lockfile.
- **Not built:** the approver signing what it saw (above); the macOS Secure Enclave key and its Swift shim (I7, PR
  3b), so `os_presence(macos, unbound)` is signed by nothing in this tree; Windows (`consent_key_platform_not_built`:
  no user-only ACL is set, and no CI job compiles that refusal); a `recording` signer for a `sim` build; a transport
  for another process to hand a running `dev` a request id, other than its standard input.

*Check:* on the developer's device, `ls -le` the consent directory: the `.key.p8` is `-rw-------` with no `+`, and
the directory `drwx------`. After an approval, the addressed node's evidence journal holds a `Decided` record whose
subject is `consent:{issuer}/{name}` and whose `signed_decision.signed_with.grade` is `tty`.

## 122. `wire-check` reads an edge to a hosted component as the provider built from the declaration decides a member's call of it: the rule must be the host's own, for a node, in a form that provider admits (2.41.0, the maintainer's choice of 2026-11-18)

*Numbered 122 because open pull requests hold §120 and §121 at the time of writing; the sections are in order once
they merge.*

This applies to a declaration checked **with an artifact library** — `mycelium wire-check --library`, and
`mycelium doctor --units` and `mycelium test --faults` given `--library`, which run the same check — in which a
capability is provided only by a `wasm-component` artifact, and the requirer or a unit that could host the component
declares a `[[rule]]` or a `[[mandate]]` (the requirer need not: a hosted edge is decided by its host's rules). `mycelium declare` reads no library, so it knows no hosted component and is
unchanged. Nothing changes at run time: this is the design-time check catching up with what an enforcing provider has
decided since §108.

**Before.** The authority overlay read every edge as a skill (`skill.invoke` on `skill:{ns}/{name}`) or a tool
(`tools/call` on `tool:{name}`), for the requirer's unit principal, from every unit's rules. For an edge to a hosted
component it was wrong both ways: a declaration whose rule was the `cap.invoke` one the provider reads was
`unauthorisable edge`, exit 1; and a declaration authorised by a `skill.invoke` or `tools/call` rule was clean, exit
0, although the provider that hosts the component never consults that rule and refuses the call.

**Now.** For such an edge the overlay reads what **the provider built from the declaration** decides for **a member's
direct call**. That provider is a node with `[authority]`: it loads **its own unit's** rules, decides the call as
`cap.invoke` on `cap:{ns}/{name}@{node}` (`tools/call` on `tool:{name}@{node}` for a `tool/{name}` component) for the
actor `node:{sender}`, and takes the **first** of its rules that matches. So the check reads the rules of each unit
that could host the component, in order, each field as that provider reads it:

| The rule, declared by a unit that could host the component | Before | Now |
|---|---|---|
| actor `"*"` or `"node:<ip>:<port>"`, on the hosted shape (resource bare, `@<ip>:<port>`, or `"*"`), in every host | `unauthorisable edge`, exit 1 | clean |
| the same, in one host and not another | `unauthorisable edge`, exit 1 | warning **`host-dependent edge`** |
| `skill.invoke` on `skill:{ns}/{name}`, or `tools/call` on `tool:{name}` outside the `tool` namespace | clean, exit 0 | **`unauthorisable edge`, exit 1** |
| actor the requirer's unit principal — or any-node, requiring a mandate that unit principal holds | `unauthorisable edge` (clean, exit 0, in the `tool` namespace) | **`node-decided edge`, exit 1** — an error of its own kind |
| any-node, `requires_mandate`, with a declared mandate a `node:` principal holds | `unauthorisable edge`, exit 1 | **`mandate-dependent edge`, exit 1** — an error of its own kind |
| `cancellable = true`; `requires_scopes`; `signed_with`; `requires_facts`; `actor = "node:*"` or another string that is no node; a resource ending `@` or naming no node; a rule after one that matches the call and does not permit it | as the row it otherwise falls in | **`unauthorisable edge`, exit 1**, naming the form |
| the right rule, declared only by a unit that does not host the component, where a host (or the requirer) declares some rule or mandate of its own | as the row it otherwise falls in | **`unauthorisable edge`, exit 1**, naming that unit and the hosts |
| the requirer declares nothing, a host declares some rule or mandate, and none of the hosts' rules admits the call | `ungoverned edge`, exit 0 | **`unauthorisable edge`, exit 1** — the edge is the host's to decide, and it declares authority |
| neither the requirer nor any host declares a rule or a mandate, and another unit does | `ungoverned edge`, exit 0 | `ungoverned edge`, exit 0, **reworded**: it names the hosts, says a host built from `[authority]` would refuse the call, and names a rule for it that another unit declares and the hosts do not read |

So **a check that was green can now fail, and one that failed can pass or warn.** `mycelium test --faults` refuses
a declaration the check fails (*nothing ran*), so a pipeline over such a declaration stops until the rule is
corrected.

**Why each form does not admit.** `cancellable`: a hosted component is reached through a door that cannot stop a
begun call, so the provider refuses a call a cancellable rule permits (§110). `requires_scopes`: a member's own call
carries no scopes, so the rule does not apply. `signed_with`: the rule applies only to a signed grant decision
(§118). `requires_facts`: the reference evaluator, the one `[authority]` builds, establishes no fact. `node:*`: an
actor is matched exactly, and nothing after `node:` is a wildcard. Order: the evaluator decides by the first allowance
that matches. `requires_grant` and `requires_values` are not read — a grant and a call's arguments are run-time facts
— and a rule with either is taken to permit. **That has an order consequence the check does not see:** such a rule
placed *before* a plain rule is the first match at the provider whenever no grant is presented, or the call lacks the
named value, and it then decides *indeterminate* — the plain rule after it is never reached and the call is refused,
while the check has passed the edge on the first rule. Put the plain rule first, or do not write both. **The same holds for a rule that
names a value and refuses** (`requires_values` with `cancellable`, `requires_facts` or `requires_mandate`): the check
does not read values, so it takes such a rule **not** to shadow the rules after it. That is right when the call
carries the named value with another value — the provider skips the rule — and wrong when the call's value matches,
or the call lacks the value: then the rule is the first match, the provider refuses, and the check has passed the edge
on the plain rule behind it. Which of the two happens is the call's arguments, a run-time fact; an open row on
[what-is-proven](../operations/what-is-proven.md#wire-check-does-not-read-a-rules-values).

**The three new kinds.** Two are errors, exit 1, and one a warning, exit 0 — the maintainer's decision of
2026-11-20: the check models the provider `[authority]` builds, and does not exit 0 on a call that provider refuses.
(On this branch the first and third were warnings from 2026-11-18 until that decision; no release carried them so.)

- **`node-decided edge`** (error) — a rule or a mandate names the calling **unit**, and the provider reads the
  calling **node**. No node is a unit's principal, so **a provider built from `[authority]` refuses this call**. Name
  the calling node, `node:<ip>:<port>`, or `"*"`.
- **`host-dependent edge`** (warning) — which host installs the component is decided at run time, and the call runs
  at one and is refused at another. Declare the rule in each unit that could host it.
- **`mandate-dependent edge`** (error) — `[authority]` entitles no authority to a mandate scope (it entitles grants
  only), so the provider built from the declaration refuses. A node whose execution authority is attached in code,
  entitled for that scope, can establish the mandate a calling node presents; that is not the provider the check
  models, so for such a deployment run the check with `--no-authority`, or drop `requires_mandate` from the rule the
  declared provider reads.

Each severity is one constant (`wire_check::NODE_DECIDED`, `HOST_DEPENDENT`, `MANDATE_DEPENDENT`).

**What to do.** For each `unauthorisable edge` naming a hosted capability, write the rule the provider reads, **in
the unit that hosts it**, before any rule that would match the call and not permit it:

```toml
[[rule]]
actor     = "node:10.0.0.7:7946"   # the calling node; one rule per caller
operation = "cap.invoke"           # "tools/call" for a tool/<name> component
resource  = "cap:route/optimize"   # "tool:<name>" for a tool/<name> component
```

`actor = "*"` is the other form the provider admits, and it is **the widest rule there is**: every admitted member
may call the component, and so may any gateway client a companion's own route forwards (`rpc_call_as` frames the call
for the client, and `"*"` names it too). Prefer `node:<ip>:<port>` wherever the callers are known. A rule for the
calling **unit** — "the worker, wherever it runs" — cannot be written today: a provider that decides on a unit
principal the node can prove it speaks for is not built (identity-and-lifecycle §9, O9).

**The JSON document** (`--format json`, schema `mycelium.design/declaration/1`, unchanged): an edge to a hosted
component outside the `tool` namespace carries a third entry in `operations`, `{"operation": "cap.invoke",
"resource": "cap:{ns}/{name}"}`, after the two every edge carries; `findings[].kind` gains `node-decided edge`,
`host-dependent edge` and `mandate-dependent edge`. All are additive: no field or kind is renamed or removed, and the
pinned schema's `minItems: 2` holds. A consumer that indexed `operations` by position, or assumed exactly two, reads
the first two as before. **The pin moved with it** (`docs/reference/declaration.schema.json`): the `operation` of a
call shape was an enumeration of `skill.invoke` and `tools/call`, and now lists `cap.invoke` too. A reader that
validates the document against a copy of the older pin refuses an edge to a hosted component; take this release's
file, or validate only the fields you read ([cli-json](../reference/cli-json.md): within a version a string's set of
values and an array's length may grow, and the file is the repository's gate, not a reader's validator).

**Compiler:** new public items — `wire_check::hosted_call_shape(ns, name) -> Option<(String, String)>`; the
constants `wire_check::NODE_DECIDED`, `HOST_DEPENDENT` and `MANDATE_DEPENDENT`, each a finding kind with its severity;
and `hosted_capability_call(namespace, name) -> (&'static str, String)`, the one derivation the provider's door and
the check both call. `wire_check::call_shapes` and its return type are unchanged.

**Unchanged, and not claimed.** The answer is *could admit*, never *is admitted*: a declaration carries no
placement, so a rule for `node:<id>` passes whoever the caller turns out to be. An edge to a **deployed** provider (a
unit's `[[capability]]`, a group) is still read as a skill or a tool for the requirer's unit principal from any unit's
rules — not as its provider decides it — and a unit that declares as `[[capability]]` what it serves from a component
is read that way too; a `blob`-provided capability likewise. Each is an open row on
[what-is-proven](../operations/what-is-proven.md#wire-check-reads-a-deployed-edge-for-the-unit). Without `--library`
nothing is known to be hosted. An evaluator or execution authority attached in code, not from `[authority]`, may load
other rules and entitle a mandate authority. **Whether a host enforces at all is not in a unit file**: `[authority]`
is a table of the node's configuration, so every error above is true of a host that sets it, and a host that does not
runs the call — which is why an edge whose hosts declare nothing stays a warning. **Two host units no provider can be
built from** pass the check: one that carries an exposure rule, and one with no `principal` — `[authority]` refuses
to start as either, by name, and the check does not say so (a stated bound, not a finding).

- Test: in `src/wire_check.rs`, `a_cap_invoke_rule_for_any_node_admits_an_edge_to_a_hosted_component`,
  `a_skill_rule_does_not_admit_an_edge_to_a_hosted_component`, `a_hosted_tool_is_read_for_the_calling_node`,
  `a_unit_principal_rule_on_a_hosted_edge_warns_that_the_provider_decides_the_node`,
  `a_hosted_edges_rule_admits_only_from_a_host_unit`,
  `a_rule_form_no_provider_admits_a_members_call_under_is_unauthorisable`,
  `a_blob_beside_a_component_does_not_admit_by_a_skill_rule`, `the_hosted_shape_is_what_the_provider_derives`;
  `the_coops_hosted_edge_is_wired_by_a_rule_its_provider_reads` (`tests/wire_check_fixtures.rs`); and, each reading
  beside the decision of a provider built from `[authority]` over the same declaration, in
  `src/agent/declared_authority_tests.rs`:
  `the_coop_fixtures_hosted_edge_is_decided_at_the_provider_as_wire_check_reads_it`,
  `a_hosted_edges_rule_admits_only_from_a_unit_that_hosts_it`,
  `a_rule_form_no_provider_admits_a_members_call_under_is_not_passed`,
  `a_hosted_tool_is_decided_for_the_calling_node_as_wire_check_reads_it`,
  `the_coop_fixtures_deployed_edge_runs_under_the_rule_its_depot_declares`.

*Check:* `mycelium wire-check <units-dir> --library <artifacts-dir>` exits 0, and
`mycelium wire-check <units-dir> --library <artifacts-dir> --format json | jq '[.findings[] | select(.kind |
endswith(" edge")) | select(.kind != "ungoverned edge")]'` is `[]`. For each entry it prints instead, the message
names the unit whose rules the provider reads and why its rule does not admit: correct the rule there, as above.

## 123. A grant decision names what its decider saw; a decision naming nothing is refused by default, `gateway_accept_unnamed_decisions` for one release (2.41.0, identity-and-lifecycle I7-S, PR 1)

**What changed.** An issue or refusal of a grant request now names the request record's `tool`, `resource`,
`arguments_digest` and `expires_at_ms` — a signed decision inside its signature, after the grade (`signed.shown`; the
message `grant_decision_message_shown`: after the grade, `"shown/1"`, the tool, the resource and the digest, each a
`u32` little-endian length and its bytes, then the expiry as a `u64` little-endian; a block requires a grade), a
bearer's unsigned decision beside its body (`shown`). The node the decision is addressed to compares each field with
its own record — the digest byte for byte, as the record writes it — and checks that record against itself. A
decision with no block has exactly the bytes it had, so every earlier signature and every case of
`tests/fixtures/decision/vector.json` stands; the vector gains a `shown` section, verified in Rust, Python and
TypeScript. Wire v12 is unchanged: everything is in the decision's body.

**New refusals at the decision routes:**
- `409 decision_names_another_request` — the block differs from this node's record; the detail names the field
  (`tool`, `resource`, `arguments_digest`, `request_expires_at_ms`). Counted: `/stats` `grant_decisions_naming_another`,
  `mycelium_gateway_decisions_mismatched_total{field}`.
- `409 unreadable_request` — now also when the record disagrees with itself, for every decision: its `request` or
  `agent` is not the path's, its `node` is absent, or its `resource` is not `tool:{tool}@{node}`.
- `403 decision_shown_missing` — a consent decider's issue or refusal with no block.
- `400 decision_shown_ungraded` — a block with no grade. `400 decision_shown_on_revoke` — a revocation naming a
  block (a revocation names the grant at its path). `400 bad_request` — a signed body with `shown` beside `signed`.
- `403 decision_names_nothing` — **a service's or a bearer's issue or refusal naming nothing, by default.** This is a
  refusal at once, not a counter first (the maintainer's decision D2 of 2026-11-20): a counter would leave a known
  hole open by default for another release.
- `410 expired` — also from the block's own expiry.

**What you do.** Upgrade the gateways — the nodes decisions are addressed to — **before** any decider names the block.
A node before I7-S refuses a **signed** body carrying `signed.shown` (an unknown field of `SignedDecision`), but
**admits a bearer's top-level `shown` and ignores it** — no comparison and no signal — since the decision body there
is not strict; so for bearer deciders the order is not enforced, and a new SDK against an old gateway is as exposed
as before. Then move the deciders to the record form:
- Python `mycelium-py` 0.2.16: `agent.grant_decide(record, "issue", ttl_secs=…, signer=…)`, `record` a row of
  `grants_pending()` or a `grant_request` event; `ClientSigner.sign_grant_decision(…, shown=shown_from_record(record))`.
  `grant_decide(agent, request, decision)` is kept, deprecated (`DeprecationWarning`), and names nothing — in each shape
  it was called in: positional, `decision=` by keyword, or `agent=`, `request=` and `decision=` all by keyword;
  `record=` by keyword is the new form.
- TypeScript `mycelium-ts` 0.2.10: `agent.grantDecide(record, "issue", { signer })`; `signGrantDecision(…, { shown:
  shownFromRecord(record) })`. `grantDecide(agent, request, decision)` is kept, `@deprecated`, and names nothing.
- Rust: `ClientSigner::sign_grant_decision_naming(node, &record, decision, ttl, reason)`,
  `sign_grant_decision_naming(key, …, &Shown)`, `SignedDecision::from_parts(…).naming(Shown::new(…))` for an external
  signer, `Shown::from_record`. `SignedDecision` gains `shown: Option<Shown>`; `from_parts` keeps its signature.
- `mycelium dev consent` names the block from the start (its decisions only ever ran behind the provisional gate).

Revocations are unchanged.

**The one-release opt-out.** Until every decider names the block, set `gateway_accept_unnamed_decisions = true` on the
gateways: an unnamed decision is then admitted, counted (`/stats` `grant_decisions_unnamed`,
`mycelium_gateway_decisions_unnamed_total{decision}`) and warned about. **The field is removed in the release after
the one that adds it**; unset it once the counter stays flat. A consent decider's decision names its block whatever
the field says.

**What this did not close.** The replay half of #813's review, F1: the node remembered an answer only in the KV, so
a member who tombstoned `…/issued` could have the same signed body admitted again for the same request, while it was
fresh — up to 900 s of node time at the default `max_clock_drift_ms`. I7-S's second PR closes it (§186).

- Test: in `src/agent/grant_shown_tests.rs`,
  `a_record_another_member_rewrote_after_the_decider_read_it_is_refused_naming_the_field`,
  `a_record_that_disagrees_with_itself_is_refused_signed_or_not`,
  `a_decision_naming_nothing_is_refused_by_default_and_admitted_counted_under_the_opt_out`,
  `an_answered_decision_re_sent_after_the_window_is_told_it_was_answered`; in
  `src/agent/dev_consent_tests.rs`, `dev_names_what_it_showed_and_a_rewrite_after_its_second_read_is_refused`,
  `dev_approves_a_request_recorded_under_the_legacy_digest`; the vector,
  `the_shown_decision_vector_is_the_same_in_every_language` (Rust, jest, pytest).

*Check:* `curl -s $GATEWAY/stats | jq '.grant_decisions_unnamed, .grant_decisions_naming_another'` — the first stays
`0` once the deciders name the block (then leave `gateway_accept_unnamed_decisions` unset); the second rising is a
member rewriting grant requests after they were read.

## 124. A gateway's cancel is forwarded to the provider at once; only the caller's acknowledgement waits for the disk, and a cancel the disk refuses has still been forwarded (2.41.0, identity-and-lifecycle §9 O10, the maintainer's decision of 2026-11-20)

This applies to a gateway with `gateway_mint_call_mandates` on and `[persistence]`, and to every cancel of a call it
minted: `GossipAgent::cancel_call`, A2A `tasks/cancel` and MCP `notifications/cancelled` at `/mcp` (§114). A gateway
without `[persistence]` writes its records in memory, as before, and nothing below changes for it but the order.

**Before.** A cancel signed the revoking checkpoint, applied it to the gateway's own authority, wrote it durably
(`kv_set_requiring_sync`: synced, then applied to the KV, then gossiped) — and **only then** forwarded it to the
provider. The WAL's writer syncs one record at a time in arrival order, so the provider's stop waited behind every
synced append queued ahead of the revocation: 5.5 s behind the collector's 1 000 deletes under `sync_mode = "flush"`,
1.25 s behind 300 concurrent mints under the default `async` (#816's review). A revocation the disk refused
(`CancelRefusal::NotDurable`) *"stands in this process only, and is not forwarded"*: the call ran on, to its window.

**Now.** The forward is sent at once, beside the durable write; the caller's acknowledgement still waits for the
write. The revocation is the gateway's own signed act, true when signed — it already applied it to its own authority
before the write — so the provider is told what the gateway has decided before the gateway can prove it kept the
record. What the caller receives:

| The durable write | The forward | `cancel_call` | `/a2a` `tasks/cancel` | `/mcp` `notifications/cancelled` |
|---|---|---|---|---|
| on disk | answered | `Ok(CancelReceipt)`, the provider's class | `canceled` | `202` |
| on disk | no answer in 5 s, or no target known | `Ok`, `DeliveryUnknown` / `NotForwarded` (the KV carries it) | `canceled` | `202` |
| **refused** | **sent all the same** — answered or not | **`Err(NotDurableForwarded { class, error })`**: the provider's answer beside the refusal (`NotForwarded` where nothing was sent) | `-32603`, the task kept so it can be cancelled again — it reads as working in `tasks/get` until `A2A_TASK_TTL` (300 s) removes it | `202` (a notification has no answer; logged) |
| the gateway crashes before it returns | sent, perhaps answered | **no answer at all** | no answer | no answer |

**A cancel that is not durable is bounded, and announced.** A required-sync write applies nothing until its sync
returns, so a forwarded revocation whose write was refused, or whose gateway crashed before the sync, is **in no KV**:
the provider holds it only in memory (D-4: the hold and the window are not persisted) and the gateway's own authority
holds it until it restarts. After a **provider** restart a call presented again inside its window is admitted — no
record says otherwise. Such a cancel lasts as long as the provider process that holds it, and at most to the call's
window. Where the disk refused, the caller is told (`NotDurable`, `-32603`); where the gateway crashed, the caller is
told nothing, which a caller must read as *not acknowledged*, never as a refusal.

**At `/a2a`, a send that answers while its cancel is being recorded is decided by the provider's answer to the
forward.** The forward can stop the skill, and the skill's answer reach the gateway, before the cancel's durable write
returns — and a skill can also complete on its own in that window. The answer is held aside until the cancel's write
returns, and the provider's answer to the forward decides, three ways (#821's confirm round):
- **`Stopped`** — it was the stop's answer: the task is `canceled` (kept, with `-32603`, if the disk refused);
- **`NotRunning`** — the provider saw the work end with no stop of its own: the call completed, the answer is recorded
  as the task's result, readable by `tasks/get`, and the cancel answers **`-32002` *"task already completed"***;
- **anything else** — `StopRequested`, `Unbounded`, `NotRegistered`, `NotForwarded`, `DeliveryUnknown`, or no answer
  within the forward's 5 s and a second — **the outcome is unknown**: the answer is recorded as the task's result (its
  sender was given it), and the cancel answers **`-32603`** *"the call answered while the cancel was recorded and the
  provider did not confirm a stop"* — neither *canceled* nor *completed*, since a lost answer is never a negative. An answer that arrives after the cancel removed the task reaches its sender
only, as before. The send itself is answered as before.

**`cancel_call`'s forward runs on a task of its own.** A caller that drops the future stops neither the forward nor
its receipt's count. Dropping it drops the durable write's wait: a record the WAL's writer already holds is still
written and synced but not applied to the KV or gossiped, until a restart replays the WAL or the cancel is asked
again.

**What did not change.** A `CancelReceipt` is still returned only once the revocation is on disk. A revocation
reaches disk no sooner than before: the WAL is untouched, and a cancel still waits its turn there behind the syncs
ahead of it (that is §9 O11, WAL group commit). A mint's two records are still on disk before its call is sent. A
cancel before the mint still sends nothing and revokes on disk.

*Check:* `cancel_call` now refuses a cancel the disk will not take with **`CancelRefusal::NotDurableForwarded { class,
error }`** (a new variant; `CancelRefusal` is `#[non_exhaustive]`), whose `class` says whether the provider stopped the
call; the doors' `NotDurable(String)` is unchanged. A caller that read `NotDurable` (or `-32603` from `tasks/cancel`) as
*the call keeps running* reads either now as *the call may have been stopped, and the stop is not on disk*: call the cancel again — the
revoke is idempotent, writes the same checkpoint once the disk takes it, and forwards it again. A caller that got no
answer retries the same way.

## 125. Not used (held for #824, which landed as §170)

No entry. The number was held for the KV WAL's group commit while it was built in parallel; it landed as §170 (see §126's note).

## 126. A control lane: a second connection per peer for the closed set of control kinds, behind `control_lane` (on by default); `max_connections_per_source` must allow two per node behind one address (2.41.0, B1, PR 1)

*Numbered 126: §125 was held for #824 (WAL group commit), built in parallel; it landed as §170.*

**The mechanism only: no frame kind rides the lane at this release.** B1's second PR moves the cancel-forward
(`sys.call-cancel.v1`) and its reply onto it; until then a node opens no lane, and every frame travels exactly as
before. This entry is written now because the configuration, the counters and the API shapes land now
(`docs/design/control-lane.md`).

**What it is.** A peer's **control lane** is a second outbound connection to it (TCP, and mTLS under `[tls]`), beside the
data connection, with its own writer task, its own channel (64 frames) and — at the receiver — its own connection
reader. It carries a **copy** of each frame of the closed set `mycelium_core::control_lane::CONTROL_KINDS` (one kind,
`sys.call-cancel.v1`, and its `rpc.result` reply); the same encoded frame also goes by the shared path, and the
receiver's seen-set drops whichever copy is second. So a control frame no longer waits behind gossip in the sender's
writer or in the receiver's reader, and a lane that is down, full or refused loses only the speed-up. Forwarding is
unchanged: a relay never puts a frame it received on a lane.

**Connection counts, once a kind uses the lane (B1's second PR).** While control traffic flows to a peer, this node
holds **two** connections to it; the lane is opened on the first control frame and idle-evicted after
`writer_idle_timeout_secs` (30 s) like a data writer. At the receiver the lane counts against `max_connections`
(1 024, one semaphore) and `max_connections_per_source`, and it appears in conntrack and firewall counts. In the worst
case — a mass revocation from many gateways at once — the lanes double a provider's inbound connections for up to 30 s,
and a lane can take a permit a new peer's data connection needed. Size `max_connections` for it.

**`max_connections_per_source` (off by default) must allow 2 per node behind one source address**, or those nodes set
`control_lane = false`. The cap is read on the receiver and the switch on the sender, so no one node's configuration can
check the pair (`validate()` says so and checks nothing). Under a cap that is too low the lane is refused in its
handshake: it is not tried again for 300 s, and the node's control frames go by the shared path only, counted in
`control_lane_connect_failed` (under TLS; over plaintext an accept-and-close refusal is not seen as a failed connect,
and the loss shows in `control_lane_dropped`). A lane whose TCP connect fails — the peer down or restarting — or whose
handshake times out waits only the node's reconnect backoff. **The bound a lane puts on a data reconnect:** a lane opens only while the peer's
data writer is connected (or the node has no data writer to that peer, or only an exited one), and it closes when
the data writer is not connected (`control_lane_yielded`): at once if a control frame finds it so, otherwise within
its yield tick — a quarter of `reconnect_backoff_secs`, between 50 ms and 1 s. A refused data writer retries no
sooner than half its backoff, so under a cap of 1 **each data writer is refused at most once** past a lane opened
while there was no data writer, and waits one reconnect backoff (jittered — 2.5–7.5 s at the default), dropping its
frames as any writer in its backoff does. *Once per data writer*, not once ever: a writer that idles out and is
reaped lets a lane open again, and its successor can be refused once in turn. At `reconnect_backoff_secs = 0` the
retry is immediate and the bound is the 50 ms tick, not "once". A cap of 2 per node avoids all of it.

**No lane to a removed member.** A control frame toward a member removed under closure plan C5 goes by the shared
path only (`Removed`): the lane would be a connection of this node's own to it.

**Mixed fleets.** Wire v12 is unchanged: no variant, field or version. An older receiver serves a lane like any
connection; it keeps waiting, under `flush`, on the quorum-evidence append in the reader, which this release moves off
the reader for the control kinds. An older sender has no lane.

**Other behaviour that changes at this release, without the lane:**
- At the receiver, a `sys.call-cancel.v1` request's quorum-evidence append (`sys/quorum/…`) is handed to the WAL from a
  task of its own, after the apply, instead of being awaited in the connection reader. Other kinds are unchanged.
- At a provider, a `sys.call-cancel.v1` request refused as a replay of its caller envelope is counted in the new
  `control_late_duplicates`, **not** in `GET /stats` `caller_envelopes_replayed`, which keeps counting every other
  kind. That is where the lane's slow twin lands once the cancel rides the lane; a genuine replay of a cancel-forward
  lands there too, which is harmless — a repeat is answered from what the provider holds.

**New:**
- `GossipConfig::control_lane: bool`, default `true` (env `GOSSIP_CONTROL_LANE`, `true`/`false`/`1`/`0`).
- `SystemStats` fields: `control_lanes_open`, `control_lane_sent`, `control_lane_full`, `control_lane_connect_failed`,
  `control_lane_yielded`, `control_lane_dropped`, `control_lane_refused`, `control_late_duplicates`,
  `control_lane_last_connect_ms`. `cached_connections`, `connected_peers()` and `peer_drop_counts()` keep counting data
  writers only.
- Metrics (feature `metrics`): `gossip_control_lane_{sent,full,connect_failed,yielded,dropped}_total`,
  `gossip_control_late_duplicates_total`, the histogram `gossip_control_lane_connect_ms` and the gauge
  `gossip_control_lanes_connected`. `gossip_peers_connected` never counts a lane.
- `mycelium_core::control_lane` (the closed set, the constants, `ControlLane`, `LaneVerdict`, `ControlSend`) and
  `mycelium_core::ops::emit_signal_control`, the one function that offers a frame to a lane.

**Will the compiler tell me?** **Yes**, for code that builds these by struct expression or calls them positionally:
- a `SystemStats` literal (it is not `#[non_exhaustive]`) — add the nine fields;
- a `mycelium_core::CoreCtx` literal — add `control_lane: Arc::new(ControlLane::new(enabled, peer_writers))`;
- a `mycelium_core::writer::WriterEntry` literal — add `connected: Arc::default()`;
- a direct call of `mycelium_core::writer::run_peer_writer` — it takes `connected: Arc<AtomicBool>` and
  `lane: Option<Arc<ControlLane>>` last (pass `Arc::default(), None` for a data writer); `get_or_spawn_writer` is
  unchanged.

`GossipConfig` is `#[non_exhaustive]` (§109), so its new field breaks nothing. Code that only uses `GossipAgent` is
unaffected.

- ***Check:*** `GET /stats` has `control_lanes_open` (and `control_lane_connect_failed` = 0); with a per-source cap, the
  cap is at least 2 for every source address that runs nodes with `control_lane = true`.
- **Code:** `mycelium-core/src/control_lane.rs`, `mycelium-core/src/writer.rs` (`run_peer_writer`'s lane role,
  `claim_or_spawn`), `mycelium-core/src/ops.rs` (`emit_signal_control`), `mycelium-core/src/connection.rs` (the
  evidence append). Tests: `src/control_lane_tests.rs`.

## 127. Not used (held for B1, PR 2, which landed as §169)

No entry. The number was held for the cancel-forward on the control lane while it was built in parallel; it landed as §169.

## 128. A live log subscription delivers every entry once; a late entry arrives out of stamp order (2.41.0, engineering review ER8)

**What changed.** `KvHandle::subscribe_log` and `GET /gateway/overlay/log/subscribe` advanced a floor to the last
delivered entry's stamp plus one, so an entry that reached the node after the scan that passed its stamp — a peer's
append at the **same** stamp (two nodes in one millisecond), or one stamped **below** it, from a lagging writer or a
healed partition — was never delivered to a running subscription (R8-01). Each subscription now keeps the key
suffixes it has handed on (`mycelium_core::log_cursor::LiveCursor`) and delivers **every live entry at or after
`since` once**. The backlog and each later batch are in `(hlc, key)` order; a late entry is delivered when it
arrives, so **a subscriber can see a stamp lower than the one before it**. The SSE payload is unchanged; no wire, key
or signature change.

Both loops also end when the receiver is dropped or the HTTP client disconnects, and at node shutdown — before,
a quiet stream kept its task and its prefix-watch receiver until the next write under the prefix (R8-09). A crafted
`log/{stream}/ffffffffffffffff/…` entry is delivered like any other and no longer stalls the gateway stream (the
floor used to saturate at `u64::MAX`).

**What to do.**

- A consumer that dropped an entry whose stamp was not above the last one seen now drops real entries: dedupe on
  what you have handled (the stamp *and* the value, or an id in the value), not on a rising stamp.
- **Resume from the highest `entry.hlc` handled, inclusive, and expect that stamp's entries again** — `since` is a floor, not a resume
  token. `entry.hlc + 1`, which the SDK docstrings advised until this release, skips a sibling at that stamp. An
  entry stamped below `since` is not delivered by a new subscription; a lossless resume reads the gap with
  `scan_log` first.
- Memory: a subscription holds one key suffix per live entry of the stream at or after `since`; `compact_log`
  shrinks it, and nothing caps it. Open a long-lived subscription on a stream that is compacted, or with a recent
  `since`.

The group consumer (`subscribe_log_group`, `/log/group/subscribe`) is unchanged and still does not deliver an entry
that replicates after its position has passed it ([what is proven](../operations/what-is-proven.md#log-group-skips-a-late-row)).

- ***Check:*** a subscription opened at `since = H` receives an entry written afterwards at `log/{stream}/{H:016x}/{other node}`.
- **Code:** `mycelium-core/src/log_cursor.rs` (`LiveCursor`), `mycelium-core/src/kv_handle.rs` (`subscribe_log`),
  `src/agent/http/overlay.rs` (`gw_overlay_log_subscribe`). Tests: `src/agent/kv_handle_tests.rs`,
  `src/agent/http/remainder_tests.rs`, `src/lib_tests.rs` (`a_log_subscription_ends_at_shutdown`).

## 129. A mailbox key names its sender: `mailbox/{target}/{kind}/{hlc:016x}/{sender}`; a consumed event's delete is handed to the WAL (2.41.0, engineering review 2026-11-26, ER1)

**What changes.** `deliver_event` (and `deliver_event_in`, and `POST /gateway/mailbox/deliver`) writes an event under
`mailbox/{target}/{kind}/{hlc:016x}/{sender}`, the log route's shape; before, the key was `…/{hlc:016x}` and two nodes
whose clocks handed out one stamp in one millisecond wrote one key, so last-writer-wins kept one of the two events while
both calls returned `true` (R7-01). The reader accepts both shapes, with no removal date for the old one: sixteen
lowercase hex digits, then nothing or one `/{sender}` segment that parses as a node id (a socket address). Events are delivered in `(hlc, key)` order; at one stamp an old-shape
entry comes before a salted one. An entry under a mailbox's prefix whose remainder is **neither** shape — a kind
containing `/`, such as kind `a/b`'s entries under mailbox `a` — is left alone for its own mailbox: not delivered,
not deleted, traced at `debug`. No key the library writes for another kind matches mailbox `a`'s two shapes; only
a raw KV write can. Refusing a `/` in a kind at `deliver` is a cleanliness follow-up, not a fix for an open case.
`MeshEvent` is unchanged: `hlc_ts` is the key's first segment, `sender` still comes from the value.

**The delete (R7-03).** A consumed event's tombstone is now handed to the WAL after it is applied, as the insert is, so
a node that exits without `shutdown()` no longer brings a consumed event back on restart from the WAL's insert. The
rung is *queued to the WAL writer*, not synced: `append_try` drops on a full queue, so the mailbox stays
at-least-once — a consumed event can return after a crash before the delete reaches disk.

**Mixed fleets.** Wire v12, the WAL and the snapshot format are unchanged. An old writer's event is read by a new
receiver through the old-shape branch. **A new writer's event read by an older receiver is delivered, in order and with
the right sender, but with `hlc_ts == 0`** (the old parse reads the whole remainder as hex); the same after a
downgrade. **Upgrade receivers before or with senders.**

**Will the compiler tell me?** No: no public signature changes. Code that reads `mailbox/` keys itself and parses the
remainder as one hex number must take the first segment.

- ***Check:*** after upgrading, `kv().scan_prefix("mailbox/{node}/{kind}/")` keys end in `/{sender}`; an application
  that orders on `MeshEvent::hlc_ts` sees no zero stamps once every receiver is upgraded.
- **Code:** `src/agent/mailbox.rs` (`mailbox_prefix`, `mailbox_key`, `deliver_event_at`, `parse_suffix`,
  `drain_prefix`, `tombstone`). Tests: `src/agent/mailbox.rs` (the ER1 block),
  `src/agent/http/remainder_tests.rs` (`two_gateways_delivering_at_one_stamp_both_arrive`).

## 130. A governed group's member projects its `provides` and tracks its `requires`; a drained member stops; an ineligible member does not project (2.41.0, engineering-review ER9, R10-01)

This applies to every group under a live membership intent (`sys/govern/membership/{group}`) and to every electorate
group: what the emergent-group watcher writes for this node under `gcap/{group}/…/{self}` and
`sys/load/{self}/group-req/{group}/{i}`.

**Before.** The watcher took a governed group out of both its join and its leave (#56), and the projection went with
them. A node joined by the governor, by `POST /gateway/govern/group`, by `join_group` or by a peer's write never
projected the group's `provides` nor tracked its `requires` opacity — wiring answered `Unwired` and demand counted no
group provider. A node drained from a group it had joined emergently kept projecting, and re-asserted the projection
every 60 s, so dispatch chose a group with no members and reported `Emitted`; its requirement opacity was never
cleared. An electorate group's members never projected. After an intent evaporated, a drained node kept projecting
and was not written back into `grp/`.

**Now.** For a governed group the watcher projects exactly while `grp/{group}/{self}` is live in the store and the
definition's filter matches one of this node's own live capabilities; it drops the projection (tombstoning the
`gcap/` keys and clearing the opacity keys) when either stops. It still never writes a governed group's `grp/` entry:
the membership stays the governor's, the route's or the application's. A governed member that does not match the
filter does not project (it stays a member). When an intent evaporates, a node that matches the filter and is not in
`grp/` is written back into it once; an emergent group the application left by hand is not rejoined.

**An emergent group's projection does not outlive the membership either.** Before, a node that left an emergent group
it was projecting — by `leave_group`, by `DELETE /gateway/govern/group`, or because a peer tombstoned its `grp/`
entry — kept projecting it (and re-asserted the projection every 60 s), so dispatch reported `Emitted` to a group it
was not in. Now the watcher drops the projection when it sees the membership gone and does not rejoin the group until
the node is a member again (a `join_group`, a route, a peer's write) or the filter or the definition goes, or the node
restarts (the set is not persisted, so a restart rejoins a group left by hand, as before). This
includes a group governed fleet-wide by an intent `target`ed at another node, which this node reads as emergent.

At shutdown the watcher writes a departure only for the groups that are emergent for this node at that moment — it
reads "governed" again then, not from its last pass (before, it also left a group it had joined emergently and that
became governed later).

**What the new opacity reaches.** A governed or electorate member now tracks the definition's `requires`, so one
whose requirement is unwired writes `sys/load/{self}/group-req/{group}/{i}` and is opaque (`is_self_opaque` reads
every `sys/load/{self}/…` key). Under the default `ConsensusConfig` nothing changes for its votes. Under the opt-in
`abstain_when_opaque` it abstains on every ballot — in an electorate group too — up to `max_abstain_ballots`; under the
opt-in `count_opaque_as_absent` it is counted out of a non-electorate group's quorum. Both are kept: the opacity is
the node's own true statement about itself, and abstaining on it is the operator's choice.

"Governed" now has one definition (`membership_governor::governed_groups` / `is_governed`): a fresh intent names its
group **by its body** (the governor's reading), and an electorate group is governed for good. The watcher reads it
for this node (an intent `target`ed at another node does not govern it here, as before); the gateway's
`/gateway/mesh/group` and `units/declare` refusals (403 `governed_group`) and `/gateway/govern/group`'s `governed`
response field read it fleet-wide (as before). The one change at the gateway: an intent whose key names one group and whose body names another governs the
body's group, not the key's. `publish_membership_intent` and `POST /gateway/govern/membership` always write both the
same.

**Mixed fleets.** An older node keeps the old behaviour until it is upgraded: governed-joined, it does not project; drained, it keeps
projecting. Upgrade every member of a governed group; until then a reader may still route to a drained older node.

**Will the compiler tell me?** No — no API or key shape changed.

- ***Check:*** after a drain, `GET /gateway/kv/keys?prefix=gcap/{group}/` lists no key ending in the drained node; after
  a governed join, it lists one per `provides`.
- **Code:** `src/agent/emergent_groups.rs` (`reconcile_emergent_groups`), `src/agent/membership_governor.rs`
  (`governed_groups`, `is_governed`), `src/agent/lifecycle.rs` (`start_capability_group_watcher`). Tests:
  `a_governed_groups_projection_follows_a_drain_and_a_join` and its siblings in `src/lib_tests.rs`.

## 131. A fresh tuple space or blackboard does not start its ids at 0 (2.41.0, engineering review ER3, R4-01)

This applies to `mycelium-tuple-space` and `mycelium-blackboard` wherever a store has **no id history**: a transient
space or board (`persist: false`, the default), and a WAL-backed one opened over a missing or empty WAL. A WAL that
names ids is unchanged.

**Before.** Such a store issued ids from 0. A `TupleConsumer` commits each item under
`tuple/{namespace}/{stage}/{id}`, so after a restart of a transient primary (or with its WAL deleted) a new item reused
an id the destination had already committed: the same payload came back `Replayed` and was acknowledged with no
write; a changed payload came back `Conflict` and stayed in flight for good. A surviving mirror refused the reused ids
silently (as acked, or as still live, keeping the old payload under the new item's id), and a stale
`tuple/inflight/{ns}/{id}` key was cleared by the new item's ack.

**Now.** A fresh id space starts at the wall clock's milliseconds shifted left by 10 (read through
`mycelium::sim_seam::wall_now_ms`), strictly increasing in-process by at least 1 024 per store created. Ids are
therefore large (about 1.8e15 today) and do not start at 0; they stay below 2^53, so the gateway's JSON numbers stay
exact in TypeScript. A WAL with history fences at `max_id + 1` as before, so a redelivery after a restart or a
failover still carries its id and is still `Replayed`.

**The assumption.** Two fresh starts of one namespace whose wall clocks read within *N*/1024 ms of each other, *N*
being the ids the earlier one issued, can overlap: a clock stepped back onto an earlier start, or a device with no
real-time clock booting at a repeatable time. In one process the bump is 1 024 per store, not per id, so a store that
issues more than 1 024 ids and is recreated within a few milliseconds can overlap too, and *N* stores created in one
process put the last base about *N* ms ahead of the clock. A WAL-backed space does not depend on the clock.

**Will the compiler tell me?** No — no type changes; wire, RPC and WAL unchanged, and mixed versions are fine (ids
are opaque and `put_with_id` fences with `max`). Code or tests that assumed a fresh space's first id is 0, or that ids
are small, must read the first id instead.

- ***Check:*** nothing asserts a literal id of 0; an id stored in a 32-bit or floating field outside JSON is wide
  enough for 2^53.
- **Code:** `fresh_id_base` in `mycelium-tuple-space/src/store.rs` and `mycelium-blackboard/src/store.rs`. Tests:
  `mycelium-effects/tests/tuple_restart.rs`; `fresh_id_spaces_do_not_overlap`, `a_wal_with_history_keeps_its_fence`,
  `ids_stay_below_two_to_the_53`, `a_fresh_store_starts_at_or_above_the_wall_clock`, `a_new_process_starts_above_the_old_stores_ids` in both stores; the mirror tests in both crates' `lib.rs`.

## 132. A dropped or shut-down `Provisioner` stops what it installed; `Installed::retire` (defaulted); an `Installed` must stop serving when dropped (2.41.0, ER5 PR 1, R14-01)

*Numbered by the release: rows of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** `Stem::stop()` and a dropped `Stem` ended the ticker with `drop(prov)`, and `Provisioner` had no `Drop`.
Each live install's advertisement was withdrawn, but its `Installed` was dropped without `uninstall`: a WASM
component's serve task was a `JoinHandle` aborted only in `uninstall`, so dropped, it detached and kept its receiver on
`cap.invoke/{ns}/{name}`. A stem started again on the same node registered a second receiver, and one call ran on the
retired build and the current one. An install still in flight when the provisioner was dropped was advertised and
served on completion, then orphaned. The `Stem` doc's *"installed capabilities are withdrawn with the provisioner"*
was true of the advertisement only.

**Now.**
- `Provisioner::shutdown(&mut self)` and `impl Drop for Provisioner`: every advertisement is withdrawn and every
  install is **retired** (`Installed::retire`: it stops serving and keeps placed bytes). A round after `shutdown`
  starts nothing. The stem's ticker ends in `prov.shutdown()`.
- An install in flight at the shutdown is not waited for. Its `{ns}/loading` tier is withdrawn at the shutdown (a
  withdraw of an in-flight install ends it the same way) and the rest of the pull advertises no further step; when it
  finishes it is not advertised and not served, it is retired (its placed bytes are kept), and its `prov.install`
  record says `superseded`. **Not built:** the install itself is not stopped (install tasks are not aborted, D5a),
  so a late blob install still runs its activation command — an `ollama create`, say — after the shutdown.
- A WASM install's serve loop stops by a retire channel checked ahead of each request, never by an abort: a call
  already running is answered. What was still queued is answered three ways: a request awaiting a deferred provider
  check (`gateway` with `tls`) is refused `authority_not_established` as the receiver drops; a bridged MCP tool call
  gets an immediate error, *the component is no longer served*; a mesh request already queued at the receiver is not
  answered, and its caller times out (`DeliveryUnknown`, never a negative). `uninstall` (a withdraw, a shed, a probe
  failure) no longer aborts the serve task mid-call.
- `Installed` gains `fn retire(self: Box<Self>)`, defaulted to dropping the install. `uninstall` stays *stop and remove
  placed bytes*. The trait's doc now says a dropped `Installed` must stop serving.

**What did not change.** Placed bytes are removed on a withdraw, a shed or a probe failure, as before, and kept on a
stop. No KV key, wire, unit-file or trace-reason change.

***Check:*** an embedder that dropped a `Provisioner` and relied on its WASM installs serving on is the one case this
breaks: keep the `Provisioner` alive for as long as its installs should serve. An `Installed` implemented outside this
crate whose drop leaves something serving should stop it in `Drop` (or in `retire` and `uninstall`); one that holds
placed state it wants removed on a stop should override `retire` to do so.
- **Code:** `mycelium-wasm-host/src/provisioner.rs` (`Hosted`, `shutdown`, `Drop`, the completion path),
  `mycelium-wasm-host/src/runtime.rs` (`Installed::retire`, `serve_loop`, `WasmInstalled`), `mycelium-wasm-host/src/stem.rs`
  (the ticker). Tests: `a_restarted_stem_dispatches_only_to_the_current_build`,
  `a_dropped_stem_stops_serving_its_installs`, `a_stopped_stem_keeps_its_placed_blob_and_a_withdraw_removes_it`
  (`stem.rs`); `a_dropped_provisioner_stops_its_serve_loops`,
  `an_install_that_finishes_after_shutdown_is_not_advertised_or_served`,
  `a_call_in_flight_when_its_install_retires_is_answered`,
  `a_blob_pulling_at_shutdown_stops_its_loading_tier_and_keeps_its_file` (`provisioner.rs`).

## 133. A schedule's own `last` entry is replaced when no reader would count it: "never lowered" holds within one declaration (2.41.0, the engineering review of 2026-11-26, ER2)

This applies to every `[[schedule]]` run by `GossipAgent::run_schedule` or through `GET /gateway/schedules/run`.

**Before.** After a run's work succeeded, the node wrote `sched/{id}/last/{node}` as the larger of the slot it ran
and its entry's slot, **whatever period and phase the entry was written under**, then stamped the result with the
current period and phase. The reader (`fleet_last`) counts only entries under the schedule's own period and phase and
leaves out any more than `MAX_AHEAD_SLOTS` (64) ahead of its slot. So after a period was lengthened, a phase moved,
or another member wrote a far-ahead value to the node's own key, the writer kept a slot the reader refused: the slot
due ran again every check interval (lengthening, a far-ahead value), or the next slot was skipped (a phase change).

**Now.** The reader and the writer share one rule (`schedule::counted`): the writer keeps its entry's slot only when
the reader would count it — same period and phase, at most 64 slots ahead of the tick's slot — and otherwise records
the slot it ran. **An entry is never lowered within one declaration; an entry no reader counts is replaced.** An entry
already poisoned — by the old writer, or by another member writing a far-ahead value to this node's key — is
replaced by the node's next successful run; the run's trace effect says what it replaced and why. A node replaces
only its own entry; another node's poisoned entry stays left out by every reader, as before. **A phase change is
fixed for slot numbers only:** a run's key is `sched/{id}/{slot}`, which names no period or phase, so after a phase
change a slot number the old phase already used is the same key, and a deduplicating destination reads that run as a
repeat of the old phase's.

**Not fixed: a clock since corrected.** A node that ran with its clock ahead and comes back with it corrected gets its
entry back **with its original stamp** — from its store (replay, then the HLC observes the highest stamp) or from a
peer. Within `max_clock_drift_ms` (five minutes by default) its clock is carried up to that stamp, so its own
advertisements read as from the future and the schedule is **silent on that node** until the clock catches up; the
entry is then counted as any entry of its declaration. Past the drift bound the entry holds its key under LWW
against the node's writes, and the slot runs every check interval until the wall clock passes the stamp — the
general limit [`what-is-proven.md#far-future-stamp-holds-its-key`](../operations/what-is-proven.md#far-future-stamp-holds-its-key),
which needs a Layer I change. The run's trace then says *superseded by a newer stamp; the entry stays uncounted*:
the writer reads its write's local-application rung (new: `mycelium_core::ops::kv_set_reporting`) and claims no
replacement it did not make.

**What did not change.** No wire, key or value format; one new public function, `mycelium_core::ops::kv_set_reporting`
(`kv_set`, also answering `Option<LocalApplication>`). A same-declaration entry within the bound —
a clock ahead by up to 64 slots — is still kept, and still makes a slower holder say `last_ahead`. In a mixed fleet a
node on an older release still writes the old way, and its entry is left out by new readers as before.

**The trace.** `sched.run` and `sched.missed` are at revision 2. A failed late or gap run's effect now reads *the
runs after it go on; the slot is run again only if no later run of this tick completes* (it said *not retried*,
which was not so when every later run of the tick failed too). A consumer that matched the old sentence, or pinned
revision 1 of either rule, updates.

- ***Check:*** after a schedule is stopped and restarted with another period or phase, `GET /gateway/schedules/last`
  (a client's schedule) or the node's `sched/{id}/last/{node}` shows the new declaration's `period_ms`/`phase_ms`
  and the slot last run under it, and each slot's key appears once in the work's log.
- **Code:** `src/schedule.rs` (`parse_last`, `counted`, `recorded`, `fleet_last`, `Runner::tick`). Tests:
  `src/schedule_tests.rs` (`recorded_*`, `lengthening_a_period_runs_each_slot_once`,
  `a_poisoned_entry_is_replaced_by_the_next_run`, `stopping_and_restarting_with_a_longer_period_runs_each_slot_once`,
  `a_phase_change_does_not_skip_a_slot`, `a_replacement_that_loses_to_a_newer_stamp_is_traced_superseded_not_replaced`,
  `a_clock_corrected_within_the_drift_bound_leaves_the_node_silent_until_it_catches_up`,
  `a_failed_late_run_is_run_again_when_nothing_after_it_completes_and_the_trace_says_so`),
  `src/agent/http/schedule_run_tests.rs` (`a_clients_schedule_over_a_poisoned_entry_is_handed_one_run_per_slot`).

## 134. Tuple space: items and workers under one correlation key queue in arrival order; `taken` counts each delivery once; keyed workers count in `waiters` (2.41.0, engineering-review ER7 — R11-03, R11-10, R11-11)

**What changes** (`mycelium-tuple-space`; no API, RPC, WAL, gateway or SDK change):

- **A second item under a key no longer displaces the first.** `put_keyed`, `complete_keyed`, a mirror's apply, a
  requeue of an expired keyed item and WAL replay each push onto a FIFO queue per key; `take_by_key` claims the oldest.
  Before, the newer item overwrote the older one in memory — the older one could not be taken, its depth was never
  given back (so the stage refused puts early, at a watermark it did not hold), and it came back only after a WAL
  reopen. A WAL holding two live same-key records now recovers both, in id order. A requeued keyed item goes to the
  back of its key's queue on the primary that re-queued it; a requeue writes no WAL record, so after a restart or a
  failover (replay, a mirror's backfill) a key's items are in id order. One limit, keyed or not: an item whose hand-off
  failed (its worker had just timed out) is re-queued at the front, so concurrent undone hand-offs may come back
  reversed relative to each other.
- **A second worker parked on a key no longer evicts the first**, whose take used to return `Timeout` at once; same-key
  workers are served in arrival order. A timed-out keyed take removes only its own (closed) registration.
- **`taken` (`TupleSpace::admission`) and `take_total` (`sys/tuple/…/take_total`, `metrics_snapshot`) fall to the true
  figure.** A hand-off to a parked worker was counted twice (by the producer and by the woken taker); it is now counted
  once, where the item enters in flight. `taken` counts deliveries, redeliveries after an expired lease included, so it
  can exceed `admitted`. `hot_total ≤ take_total` still holds.
- **`waiters` (`depth()`, `local_depth()`, `sys/tuple/…/waiters`) now includes workers parked on `take_by_key`.**
- A plain `take` (and a keyed one) that times out now closes its receiver before its last drain, so an item a
  producer was handing it in that instant stays queued instead of sitting in flight, ownerless, until its lease expires.

**Mixed fleets.** A mirror of an older version keeps the overwrite until it is upgraded; upgrade secondaries with the
primary. An application that relied on a same-key put replacing the queued item must now take (or ack) the older one.

- ***Check:*** after a burst of same-key puts, `take_by_key` drains them all and `depth` returns to 0; `taken` equals
  the number of items workers received.
- **Code:** `mycelium-tuple-space/src/store.rs` (`StageInner`, `dispatch_keyed`, `take_by_key`,
  `prune_keyed_waiters`). Tests: `mycelium-tuple-space/tests/keyed_join.rs`, `store.rs` (`a_requeued_keyed_item_*`,
  `a_mirror_keeps_two_same_key_records`, `two_waiters_on_one_key_are_both_served`, …).

## 135. One capability name runs one build per provisioner; a second catalogue line for the name waits (2.41.0, ER4, R12-01)

*Numbered by the release: rows of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** A provisioner's lasting reservation was keyed by artifact only; the guard against two builds of one name
(`started_caps`) was a local of one round. While a first build installed — demand still unmet, since an install
advertises only once it resolves — the next round (a stem ticks every 500 ms) found a second catalogue line for the
same `{ns}/{name}`, with another digest, not hosted, and started it. Both registered a receiver on
`cap.invoke/{ns}/{name}`, and every call ran on both builds. The presence pass, guarded only by *a candidate's
artifact is hosted*, did the same against a demand-started build and the reverse; the shadow lane deduplicated by
artifact only, so two proposals for one name both served `{name}.shadow`. The fix recorded in the audit of
2026-07-15 held for one round only.

**Now.**
- The name each entry serves is held in the provisioner's map, under its one lock (lock-order row 21):
  `HostedState::Installing` carries it, `LiveHosted.provides` already did. The reservation checks `closed`, the
  artifact and the name, and inserts, in one hold, so a held name refuses the start for the demand, shadow and
  presence passes alike. A shadow holds `{name}.shadow`, so it never blocks the incumbent, nor the incumbent it.
- The round says why: the demand pass defers a line whose name is held, recorded `capability_already_held` on
  `prov.demand_response` (revision 2; it replaces `already_started_this_round`) with the holder's artifact as an
  input, and spends no self-election draw on it. The presence pass treats a held name as answering its floor:
  `already_hosted` when the holder is one of the floor's candidates, as before, `capability_already_held` when it is
  not (`prov.presence_floor` revision 4).
- The name is released where the entry leaves the map: a withdraw, a shed, a probe failure, a failed install (the
  token-ours removal), a shutdown. The waiting line installs the round after.
- **D4b (R17-01, named now):** a line whose artifact this node already hosts as *another* capability is refused
  `artifact_hosted_as`, with the capability it is hosted as, in place of `already_hosted`; the presence pass drops
  such a candidate and tries another digest for the name. One placed file is not served under two names (aliasing
  needs a reference count, a later decision).

**What did not change.** No KV key, wire, unit-file or public API change. `NameHeld` is per provisioner: two
provisioners on one node (two stems) can still each run a build of one name. No upgrade path is built: a live build
stays live while its line is in the catalogue or not, and a replacement line waits until something withdraws the old
build (retire-then-replace is a separate PR, D4a).

***Check:*** an operator who staged a new build of a capability beside the old line and saw both run now sees one,
and the new line deferred `capability_already_held` until the old build goes. A trace consumer that matched
`already_started_this_round` reads `capability_already_held`.
- **Code:** `mycelium-wasm-host/src/provisioner.rs` (`HostedState::Installing { serves }`, `name_holder`,
  `StartOutcome::NameHeld`, the demand and presence passes), `mycelium-wasm-host/src/rules.rs`. Tests:
  `a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs`,
  `a_presence_started_install_blocks_a_demand_sibling_next_round`, `a_demand_started_install_blocks_a_presence_sibling`,
  `two_proposals_for_one_name_load_one_shadow`, `a_failed_install_releases_the_name_and_the_sibling_then_starts`,
  `a_withdrawn_build_releases_the_name`, `the_trace_names_the_holder_when_a_name_is_held`,
  `two_names_from_two_artifacts_both_install`, `a_start_after_shutdown_reserves_nothing`,
  `a_floor_tries_another_digest_when_its_cheapest_is_hosted_as_another_capability`,
  `the_demand_pass_names_an_artifact_hosted_as_another_capability` (`provisioner.rs`).

## 136. A blackboard remembers the ids it acked, and a mirror acts on them (2.41.0, engineering review ER6, R11-01, R11-04)

This applies to `mycelium-blackboard`: every board, and the public `BoardStore` methods a mirror uses.

**Before.** A board forgot an acked id once the fact was gone. A mirror's sync added the snapshot's live facts and
removed nothing, so a persistent mirror that returned from its own WAL kept a fact the primary acked in its absence and
served it again after a promotion; its id fence followed live ids only, so a promoted mirror could reissue an id the
old primary had acked. `BoardStore::discard(id)` of an absent id did nothing; `post_with_id` of a held id appended
another `Post`; `post_with_id` of any id applied it.

**Now.** A board remembers up to 100 000 acked ids (recorded by `ack` and `discard`), rebuilt from the WAL at open and
kept through a compaction for the newest 16 384, written as lone `Ack` records before the `Post`s. The `snapshot` RPC's
answer ends with a trailer — `[u8 1][u64 next_id][u32 n] n × ([u64 start][u32 len])` — and a mirror discards the facts
it names acked, then fences its ids at `next_id` (`BoardStore::fence_past`, persisted as a lone `Claim`). A fact the
snapshot lacks and does not name is kept. `discard` of an absent id remembers it (logging the `Ack` the first time);
`post_with_id` of a held id is a no-op, and of a remembered acked id is refused — nothing applied, `Ok` returned, and
counted in `refused_acked`. A mirror probes the primary's digest every three `cap_refresh` (a `snapshot` request with
body `[1]`) and re-syncs after four consecutive mismatches, backing off up to 32 while re-syncs repair nothing. A trailer that names more ids than a board remembers, or
a next id above 2^53, makes the mirror refuse that snapshot.

**Mixed versions.** An older mirror decodes a new snapshot and ignores the trailer; a new mirror facing an older
primary sees no trailer and only adds, as before; an older primary ignores the probe's body and answers a full
snapshot, which the mirror applies. WAL v1 is unchanged — a lone `Ack` or `Claim` was already valid and an older build
folds it as nothing but the high-water mark — so a downgrade opens the file; it then forgets the tombstones at its next
compaction. **Downgrade, compact, upgrade:** the older build's compaction rewrites a non-live high-water id as a lone
`Ack`, so a fence persisted as `Claim { hw }` comes back after the upgrade as a tombstone for `hw` — an id no fact
holds unless a replicated `Post` for it arrives later, which the mirror then refuses (counted). **The limit:** an ack older than the memory is forgotten
([`what-is-proven.md#board-failover-retires-acked`](../operations/what-is-proven.md#board-failover-retires-acked)).

**Will the compiler tell me?** No — the signatures are unchanged and the new methods are additive.

- ***Check:*** after a mirror returns, `Blackboard::mirror_retired()` counts what it discarded and
  `mirror_unvouched()` what it kept unvouched; `mirror_refused_acked()` stays 0 in a fleet whose primaries do not
  share ids.
- **Code:** `mycelium-blackboard/src/store.rs` (`post_with_id`, `discard`, `fence_past`, `mirror_snapshot`),
  `wal.rs` (`Tombstones`, `fold_wal`, compaction), `rpc.rs` (`snapshot_to_bytes`, `dec_snapshot_resp`), `lib.rs`
  (`apply_snapshot`, `probe_primary`). Tests: `mycelium-blackboard/tests/board_failover.rs`, and the ER6 tests in each
  of those files.

## 137. A handle withdraws only its own registration of a name; the last one tombstones it (2.41.0, ER10)

*Numbered by the release: rows of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** Every node-local registration of a name wrote one KV key — `cap/{node}/{ns}/{name}`,
`req/{node}/{ns}/{name}`, `svc/{kind}/{node}`, `cap-group/{group}`, `tools/{name}/{node}` — and each handle's task
tombstoned that key when it ended, whoever else on the node still held it. So the first of two `require_model`
handles to drop made the model's demand read zero until the other's next refresh (R6-06); dropping a prompt skill's
old handle after registering a replacement withdrew the replacement's advertisement, and removed its backend when the
two shared one backend object (R10-03); retiring an MCP tool after installing a replacement under its name left the
name undiscoverable for good, since `tools/` is written once (R22) — the path ER5-F1 reaches at a stem restart —
while both tools' loops answered every call. Two requirements of one name also shared one opacity key, and dropping
the first stopped the other's opacity being tracked. A unit file could require one capability under two filters
(two schema editions); the node published one record for the name, so the fleet saw one edition and a gap in the
other went unreported (R21).

**Now.**
- Each node keeps the live registrations of each such key, newest last
  (`mycelium_core::kv_persist::Registrations`, `HeldKey`; lock-order row 83). The key carries the **newest**
  registration's value; an older one stands by and writes nothing. When a handle drops: under a newer registration,
  nothing is written; when it held the key and an older one remains, that one's value is written at once; only the
  last tombstones. Registrations are ordered as their handles were made (`run_kv_persist_task` registers when it is
  called, not when its task first runs), and a registration whose task never ran withdraws on drop.
- Every `run_kv_persist_task` caller takes part: `advertise_capability`, `declare_requirement`,
  `define_capability_group`, `advertise_persistent`, the gateway's client advertisement. So do MCP tools, native and
  bridged: only the newest registration's loop serves the name.
- A prompt skill's backend follows its registrations the same way, whether or not they share a backend object; the
  `Arc::ptr_eq` removal is gone. The template is cluster configuration and is unchanged by any drop.
- The opacity watcher drops only the cancelled registrations of a requirement's opacity key and keeps tracking a live
  one of the same name.
- A unit with two `[[requirement]]`s of one `ns/name` and different filters is refused where it would be declared on a
  node — `Stem::start` (a `StemError`) and `POST /gateway/units/declare` (422, `requirement declared twice`) —
  naming both (`requirement [i] ns/name is declared at [j] with a different filter …`;
  `NodeCapabilityConfig::requirement_filters_conflict`). The loader still loads it: `wire-check` reads such a file
  as shapes and checks each filter. The same filter twice is one requirement.

**What changed for an adopter of the API.** No KV key, value or wire change. `CoreCtx` gains a field
(`soft_state_holders`). `Registrations`, `HeldKey` and `Withdrawal` are new public items of
`mycelium_core::kv_persist`. **`run_kv_persist_task` is now a plain `fn` that registers when it is called** and
returns the future: code that builds the future and spawns it later has, from the call on, a registration that
holds the key (an older writer of the key stops refreshing it) — build it where you spawn it.

**What did not change.** Node-local and above Layer I: `apply_and_notify` accepts what it accepted, and another
member's write to the key is neither refused nor looked at (detection, not prevention). **Across nodes nothing
changes**: `cap-group/{group}` is not node-scoped, so two nodes defining one group still withdraw each other's
definition. Two different filters for one name declared in code still publish one record — the newest's — and the
requirement's opacity now follows that same filter (review round 1). Two `[[capability]]`s or two `[[group]]`s of one
name with different values are not refused: the key now steadily carries the newest one's value, where before the
two refreshers alternated. A gateway client with `cap:write` that advertises a name the node already advertises in
process (or a librarian and a stem's cache on one node) now replaces the node's own value until the client's handle
drops — newest wins; authority is still checked where the work runs. A call that arrives at the instant a replacement is registered or dropped may be served by the
outgoing registration, or by neither. `tools/` keys are still written once and not refreshed.

***Check:*** a node that runs two workflows needing one model keeps its demand visible until the last releases it;
a replacement prompt skill or MCP tool stays discoverable and callable after its predecessor's handle drops; a stem
given a unit with two editions of one requirement refuses to start, with the name in the message.
- **Code:** `mycelium-core/src/kv_persist.rs` (`Registrations`, `HeldKey`, `run_kv_persist_task`),
  `mycelium-core/src/context.rs` (`soft_state_holders`), `src/agent/mcp_handle.rs`, `src/agent/mcp.rs`,
  `src/agent/llm_handle.rs`, `src/agent/capability_ops.rs` (the opacity watcher), `src/capability_config.rs`
  (`requirement_filters_conflict`), `mycelium-wasm-host/src/stem.rs`, `src/agent/http/caps.rs`. Tests:
  `src/agent/registration_tests.rs`; `two_editions_of_one_requirement_are_named_for_the_declaring_doors`
  (`capability_config.rs`); `two_editions_of_one_requirement_are_refused_by_a_stem` (`stem.rs`);
  `a_second_install_of_a_tool_survives_the_first_ones_retirement` (`mycelium-wasm-host/src/runtime.rs`);
  `the_newest_holds_and_only_the_last_withdraws_the_key`, `keys_are_independent` (`kv_persist.rs`).

## 138. The TypeScript SDK: every request has a deadline; an aborted stream ends; Eve's void result and interrupted declaration (2.41.0, engineering review ER27)

This applies to `mycelium-ts`.

**An aborted stream ends; it does not throw.** `sseStream` reads the caller's signal before the request and before
each event, and so does every stream that takes one: `scheduleRuns` and `runSchedule` (`signal`, as before), and —
new in review round 1 — `grantsStream({ signal })`, `onSignal(kind, { signal })`, `mailbox(kind, { signal })`,
`subscribeLog(stream, { sinceHlc, signal })` and `subscribeLogGroup(stream, group, { signal })`. `rpcServe` ends its
own stream when the iteration ends; it takes no caller signal. A refused stream whose body is being read when the
caller aborts ends too (before, the abort no longer reached that read, and a stalled body hung it). A signal aborted before the stream starts makes no request — before, the request went ahead,
so a schedule worker whose signal was already aborted was made a candidate on the node. An abort while events from
one chunk are buffered hands out none of them. An abort while the reader waits on the connection ends the generator
normally; before, it threw `AbortError`. Code that caught `AbortError` to learn it had aborted reads the end of the
iteration instead; code that ignored it is unaffected.

**Every request has a deadline.** `MyceliumAgent.shardFor` sends the agent's `timeout`, as every other verb does.
`Blackboard`, `TupleSpace` and `Wiki` requests carry `AbortSignal.timeout(timeoutMs)`, a new constructor option
(`ClientOptions`, default `DEFAULT_TIMEOUT_MS`, 30 s); `take` and `takeByKey` keep their own `timeoutSecs` plus 5 s,
and `Wiki.ingest` waits its `timeoutSecs` plus 15 s, as the Python SDK does. `PromptSkillClient` requests carry its
own `timeoutMs` (the constructor's third argument, default 30 s), except `call`, whose deadline is its own
`timeoutMs` (sent to the gateway) plus 5 s; through it,
`declareEveAgent` no longer hangs on a stalled gateway. Before, these requests had no deadline.

**Eve.** A tool whose `execute` returns nothing answers `{"type":"text","text":""}`; before, the block had no `text`,
which is not a valid MCP `TextContent`. A BigInt in a tool's result is written as its decimal string (a bare one as
`"42"` text), in the text and in `structuredContent`; before, `JSON.stringify` threw and the call was answered as a
failure. `structuredContent` is now the JSON the text carries (so a `Date` is its ISO string there, as on the wire). A
result whose `toJSON` answers `undefined` is a void result (empty text, no `structuredContent`). A `declareEveAgent` whose skill write fails after the unit is declared throws
`EveDeclareError` with `unit` (the handle), `skills` (those written), `failedSkill` and `cause`. The unit is not
dropped and no prompt is removed; drop the unit with `err.unit.drop()` if it should not stay.

**What did not change.** No route, wire or key format; `AuthOptions` is unchanged, and `ClientOptions` extends it.

## 139. The Python adapters: LangGraph pending writes in `writes_sort_key` order and a `before` cursor on the full key; a Strands read claims nothing (2.41.0, engineering review ER28)

**LangGraph.** A tuple's `pending_writes` are sorted by `writes_sort_key(task_path, task_id, idx)`, LangGraph's own
order (`langgraph.checkpoint.base`), which its `InMemorySaver` returns and a super-step applies; before, by
`(task_id, idx)`. Where two tasks' ids and paths order differently the order changes, to the one the run applied.
`list(config, before=…)`: a `before` that names its thread and namespace, where that (thread, namespace) is one the
listing covers, is compared as the key `ckpt/{thread}/{ns}/{id}` the scan sorts by, so the next page starts after it
in that order; before, only the ids were compared, and listing a thread across namespaces (or every thread) left out
every row of a later group newer than the cursor. Any other `before` (no namespace, another thread or namespace) is
compared by id, as before and as LangGraph's `InMemorySaver`. Listing within one namespace is unchanged.

**Strands.** Reads (`read_agent`, `read_multi_agent`, `read_message`, `list_messages`) no longer establish a
session's generation; they look it up. An id that was only read can be created; a read needs no `consensus:write`.
A versioned write's retry reuses its token, and a recognised retry (of a version or of a message) writes only the
pending copy its claim names — not the shared row, and not the copy's removal — so a retry can never bury what
another writer wrote after serving that copy; readers serve the version from it, and the writer's next write moves
the row on, and removes the pending copies the retries below it left (a retried message's copy stays: it is the
message, readable through the raw KV until `delete_session`). Code that read the row key directly after a retry
sees it unchanged until then. A read whose view holds claims of the session but
not its generation raises `IncompleteSession` instead of returning the rows it has. No key, row or API changes.

## 140. Schema migrations report a rule the payload does not fit; an integer string coerces to an integer; migration records are not schemas; an identical wiki rewrite publishes nothing (2.41.0, engineering review ER30)

**Migrations (`mycelium::schema_evolution`).** A `Rename` whose destination already holds a value, or whose
destination's parent is not an object, is a `RuleConflict`: `migrate_value` and `GossipAgent::migrate_payload`
return `MigrationError::RuleConflict { from, to, conflict }` (`conflict` a boxed `RuleConflict`: the rule, its index, the reason; and `migrate_payload` counts it on
`schema_mismatch`), and the value is left as it was. Before, the first case overwrote the destination and the second
removed the source and lost it, and both returned `Ok`. A `Default` whose path cannot be set is reported the same
way — a parent that is a scalar or an array, or a payload whose root is not an object (`[1, 2]`, `"x"`); before,
each was `Ok` and changed nothing, so the field the newer schema requires stayed absent. The infallible `apply_rules` now skips such a rule and changes nothing for it;
`try_apply_rules` (new) applies a rule list all or none and reports the first conflict. `MigrationError` gained a
variant, and is now `#[non_exhaustive]`: a `match` on it needs a `_` arm (review round 1 — added while this release
breaks exhaustive matches anyway, so later variants do not break them again).

**Coerce to `number`.** A string of an integer becomes that integer exactly (any `i64` or `u64`, with an optional `+` or `-`): `"42"` and `"+42"` → `42`,
where it was `42.0`, and `"9007199254740993"` is no longer rounded to `9007199254740992.0`. An integer string beyond
both is left unchanged, so it fails downstream; a decimal string still goes through `f64`.

**The schema registry.** `list_schemas` leaves out `schemas/migrations/…`, the migration registry's records.
`publish_schema` and `force_publish_schema` refuse an id under `migrations/` (`InvalidSchemaId`), and `get_schema`
returns `None` for one. A schema published under such an id before this release is no longer served by id.

**The wiki (`mycelium-wiki`).** `FsStore::write_page` does not republish an object whose head already holds the same
bytes, so an identical rewrite moves no version (as `GitStore` already did). `write_page` is unguarded against a
concurrent writer, as before: where another process publishes different bytes between the comparison and the return,
its write is the head and this one's identical content is not republished over it. The documentation of reads is
corrected, with no behaviour change: on `FsStore` a page read returns each section at its newest committed version,
and is not a snapshot across sections; on `GitStore` a read is one commit, and a curator's multi-section edit is a
commit per section.

## 141. The artifact publish route answers with its receipt (2.41.0, ER12)

*Numbered by the release: rows of the engineering review land in parallel.*

**Before.** `POST /gateway/artifacts/publish` wrote the line with `kv.set` and answered `503 not written` when it
returned `false`. That `false` also means *applied here, the gossip hand-off refused* (a full queue), so a line the
KV held, and that anti-entropy would carry, was reported unwritten (R15-01).

**Now.** The route writes through the receipt path `POST /gateway/kv` uses (`KvHandle::set_with_receipt`). A `200`
carries, beside the fields it had, `operation_id`, `application` (`applied` or `already_current`), `local_durability`
(`on_disk` · `buffered` · `not_configured` · `failed`, with `local_durability_error`) and `queued_for_gossip`. A `503
not written` names why: refused before anything was applied (an oversized line) or the store at its entry cap. A line
a newer value already holds is `409 superseded` (review round 1): the receipts ADR reads `Superseded` as not lost and
not failed, and a 503 would invite a retry whose fresh stamp overwrites the newer value. It claims no rung above local
application.

> **Post-release correction (2026-12-05).** The store at its entry cap is not a `503 not written` in 2.41.0: ER43,
> in the same release, answers it **`507 store_full`** ([§175](#175-a-write-the-nodes-own-store-refuses-is-answered-store_full-and-is-neither-appended-nor-gossiped-2410-engineering-review-er43);
> `mycelium-wasm-host/src/gateway.rs`, `artifact_router`'s publish handler). A `503 not written` is left for a write
> refused before anything was applied for another reason (an oversized line).

**Check:** `gateway::tests::an_applied_line_is_answered_with_its_receipt_not_as_unwritten`.

## 142. A hosted tool's registration is its arguments' schema, and its result is classed by its outcome (2.41.0, ER23)

*Numbered by the release: rows of the engineering review land in parallel.*

**Before.** A `tool/{name}` WASM component was registered with a `{description, inputSchema}` envelope as its schema,
against `src/lib.rs`'s namespace table (`tools/{name}/{node}`: JSON Schema bytes); the gateway's `tools/list` wrapped
it again, so an MCP client saw the arguments one level too deep (R22). A completed call whose output began
`component-error:` or `host-error:` was answered as an MCP error (R12-04).

**Now.** The host registers the component's `inputSchema` itself, with the tool's description as its top-level
`description` unless the schema states its own (kept, review round 1) (`runtime::tool_schema`). The gateway's `tools/list` lists what an older host's envelope wraps, so a
mixed fleet lists both right. A bridged call is an error only when its call did not complete (a component error, a
trap, a host failure); a completed output is the result whatever it begins with. The mesh's `cap.invoke` answer is
unchanged: its prefixes are that wire's convention.

**Check:** `test_mcp_tools_list_unwraps_an_older_hosts_envelope`; the pin in
`provisioner::tests` (`schema["properties"]`, changed in the open from `schema["inputSchema"]["properties"]`).

## 143. An LLM reply with no content is an error, not an empty answer (2.41.0, ER24)

*Numbered by the release: rows of the engineering review land in parallel.*

**Before.** `OpenAiBackend::complete` read `choices[0].message.content` and answered `Ok("")` when there was no choice,
or when `content` was null — which is how a provider's refusal reads. The gateway's `/gateway/llm/stream` turned a
reply with no `output` into a `done` event with an empty output; `/gateway/llm/call` answered `200` with `output: null`.
The bridge reported answers the provider had not given (R20).

**Now.** No choice is `LlmError::Api("no choices in LLM response")`, as `skillrunner`'s `NoChoices` (whose null-`content`
final choice is `NoContent` since review round 1); a first choice with
no `content` is `LlmError::Api` naming its `finish_reason`. The provider's own empty string is still its answer. A
provider reply without a string `output` is `502 {"error": "no_output"}` at `/gateway/llm/call` and the error event
`no_output` at `/gateway/llm/stream`, as `call_prompt_skill` already refused it. Relaying a refusal as such, in a field
beside the content, is D7's second PR, decided with the SDKs.

**Check:** `a_completion_with_no_content_is_an_error_not_an_empty_answer`,
`neither_llm_door_invents_an_output_the_provider_did_not_give` (both `src/agent/llm.rs`).

## 144. The demand pass installs the line a requirement asks for (2.41.0, ER20)

*Numbered by the release: rows of the engineering review land in parallel.*

**Before.** The provisioner's demand pass read demand through a filter of the line's name alone, so every requirement
of the name counted as wanting every line of it: the first catalogue line was installed whatever edition or attribute
was asked for, and its advertisement then counted as the provider, so the matching line was never installed (R12-02).

**Now.** The pass reads each fresh requirement's own filter (`CapabilitiesHandle::requirement_filters(ns, name)`) and
considers a line only for the requirements it satisfies; it is unmet when one of them has no provider that satisfies
it. A line no requirement of its name asks for is traced `no_matching_demand` (`prov.demand_response` rev 3). One build
per name (ER4) still holds, so two editions of one name are not live on one node at once; one artifact is still not
served under two names (aliasing, not built).

**Check:** `provisioner::tests::the_demand_pass_installs_the_edition_that_was_asked_for`.

## 145. An absent manifest is skipped, not a withdrawal; a stage sweeps an earlier run's parts (2.41.0, ER18)

*Numbered by the release: rows of the engineering review land in parallel.*

**Before.** A librarian loaded a missing manifest file, or a store with no `<prefix>/manifest`, as an empty manifest and
tombstoned every catalogue row its publisher key had signed — so deleting the manifest withdrew the catalogue, and so
did a wrong path or an unmounted volume (R13-02). A stem's store mirror read the library's own manifest while
reconciliation read `--manifest-source` (R13-01). A cancelled stage left its `.part` file for good (R13-03).

**Now.**
- An **absent** manifest, while the catalogue holds the publisher's rows, skips the pass: warned and counted
  (`mycelium_artifact_librarian_manifest_absent_total`), nothing tombstoned. To withdraw everything, publish an **empty**
  manifest — an existing empty one still withdraws.
- The mirror reads the manifest reconciliation reads. A key on two manifest lines is read as its last line.
- A part is named `.part-{hex}-{nonce}-{seq}`, the nonce drawn once per process (`sim_seam`); opening a stage removes
  every part without this process's nonce — a restart that reuses the pid included (review round 1) — counted as
  `mycelium_artifact_stage_parts_swept_total`. One stage directory belongs to one process; the default for a librarian
  over a store is now per node, `$TMPDIR/mycelium-librarian-stage-<node>`, and so is a mesh- or store-sourced stem's,
  `<placement_root>/stage-<node>` (review round 2; it was `<placement_root>/stage`, which two stems on one placement root
  shared). A stem upgraded over an existing `<placement_root>/stage` pulls what it needs again into its own; the old
  directory can be removed.

**Check:** `an_absent_manifest_skips_the_pass_and_an_empty_one_withdraws`,
`opening_a_stage_sweeps_an_earlier_processs_half_written_files`,
`review_a_part_left_by_an_earlier_run_with_the_same_pid_is_swept`.

## 146. A ranking is a total order, and `ne` fails across types (2.41.0, engineering review ER14)

*Numbered by the release: the medium rows of the engineering review land in parallel.*

**Before.** A ranked resolve (`CapFilter::with_ranking`, a unit's `[requirement.ranking]`, wiring) compared two
values with `partial_cmp_cap` and read *incomparable* as *equal*. Incomparable covered a `Float(NaN)` and any two
values of different types — `latency = 7` beside `latency = 7.5` among them. Equality that is not transitive is not
an order: a NaN could stay first, and measured providers could come back out of order around it (R10-11). A group's
best value was kept by the same rule, so a NaN contributor held its group's place. Separately, `ne` matched any value
of another type, against the type's own doc that a type-cross constraint always fails (R7-07).

**After.** The ranking is a total order: numbers by value (an `Integer` and a `Float` compared exactly), then
versions, text and booleans — each type in the requested direction, the type order fixed — then a NaN, then a
missing attribute. Ties keep scan order. A group's best value is chosen by the same order. `ne` across types does not
match, like every other constraint. Constraints still treat `Integer` and `Float` as different types: `gte = 8192`
does not match `8192.0`. `wire-check` already reported a type-cross `ne` as an error, so a unit that passes it is
unaffected.

**Was the old sort a panic?** §7 of the review asked whether `sort_by` could panic on the old comparator. Not seen:
400 mixed providers sorted in both directions came back without a panic, and out of order
(`a_large_mixed_ranking_comes_back_sorted`, seen failing first on the order, not on a panic).

- ***Check:*** resolve a ranked filter over providers advertising `7`, `7.5` and `NaN` for the ranked attribute;
  ascending answers `7`, `7.5`, then the NaN.
- **Code:** `src/agent/wiring.rs` (`cmp_optional_capvalues`, `rank_cmp`, `better_value`), `src/capability.rs`
  (`CapConstraint::matches`). Tests: `src/agent/wiring.rs` (`an_integer_and_a_float_rank_by_value`,
  `a_nan_sorts_after_every_comparable_value_in_either_order`,
  `mixed_types_rank_by_a_fixed_type_order_and_missing_is_last`,
  `the_ranking_comparator_is_a_total_order_on_a_wide_mix`, `a_large_mixed_ranking_comes_back_sorted`,
  `a_group_s_best_value_is_not_held_by_a_nan`), `src/capability.rs`
  (`a_ne_across_types_fails_like_every_type_cross_constraint`).

## 147. `mycelium declare` keeps track of what it declared (2.41.0, engineering review ER13)

*Numbered by the release: the medium rows of the engineering review land in parallel.*

**Before.** A skill template whose DELETE failed was forgotten, and the next tick read the tree as unchanged while
the gateway kept serving it. A tick whose second PUT failed forgot the first skill it had written (R10-02). A 5xx on
`POST /gateway/units/declare` was a `rejected`, remembered with the tree, so a valid unit stayed undeclared until a
file changed (R10-05). An edit retracted the unit's old handle before declaring the new text, so a gateway that failed
the new declaration and the put-back left a healthy unit undeclared. `retract` (Ctrl-C) dropped units only, and every
skill template outlived it. A template written `{{ input }}`, or with only context variables, was warned it would
answer verbatim (R10-12).

**After.** The watch keeps every template it wrote until the gateway confirms its deletion. A failed PUT or DELETE,
and a gateway that does not answer or answers 5xx, 408 or 429, make the tick an `error` naming what failed. Nothing is
marked seen, and the next tick tries again with no file changed. A PUT the gateway refused is not recorded; one it did
not answer may have landed, and is. An edit declares the new text first and retracts the previous handle after: since
ER10 ([§137](#137-a-handle-withdraws-only-its-own-registration-of-a-name-the-last-one-tombstones-it-2410-er10))
the newer registration survives either order, so there is no gap, and a failed declaration leaves the old one
standing. A `rejected` now says *its previous declaration stands, and the rest is declared*: a refused unit no
longer stops the tick before the other units, the removed units and the skills (it returned early and marked the tree
seen). `retract` deletes the templates too. The
`retracted` event gains `skills_deleted` and `skills_failed`, additive within `mycelium.declare/1`, and exit 1 when a
template's deletion was not confirmed. The placeholder warning reads a template as `render_template` does.

**Review round 1.** A gone unit's handle, and an edited unit's previous one, whose DELETE the gateway did not confirm
is kept and tried again at every tick, an unchanged one included, until confirmed or answered 404, and at Ctrl-C; it
was a warning, and forgotten. It does not keep the tree unseen, and a retry declares only a unit not yet declared, so a
DELETE that keeps failing re-declares nothing (round 2). A heartbeat forgets a handle only on a 404: a 503 used to forget a live handle, so the next tick declared a
second registration and Ctrl-C left the first advertising. `Tick::Rejected` carries the tick's `not_enforced` and
`warnings`, and the `rejected` event gains both (additive). A PUT answered 502 or 504 is recorded as possibly landed.

**The limit, stated.** The record is the process's memory. A restarted watch does not know what its predecessor
declared. Its units lapse with their lease under `--watch`, and live until the node restarts when declared once. A
template whose file was removed while no watch ran stays at the gateway. The watch never deletes a template it did
not write, since another writer may own the name.

- ***Check:*** under `--watch`, remove a skill file while the gateway is down. The tick prints an `error` naming the
  skill. Once the gateway is back, the next tick deletes the template with no file touched.
- **Code:** `src/declare.rs` (`Watch::tick`, `Watch::retract`, `GatewayError::is_transient`, `placeholder_warning`).
  Tests: `a_5xx_on_a_unit_declare_is_retried_at_the_next_tick`,
  `an_edit_the_gateway_fails_leaves_the_previous_declaration_standing`, `a_skill_delete_the_gateway_fails_is_retried`,
  `a_skill_written_in_a_failed_tick_is_still_tracked`, `a_rejected_unit_does_not_hold_back_the_rest_of_the_tree`,
  `retract_deletes_the_skill_templates_too`,
  `the_placeholder_warning_reads_the_template_as_the_renderer_does`.

## 148. A standing watch learns of an expiry (2.41.0, engineering review ER15)

*Numbered by the release: the medium rows of the engineering review land in parallel.*

**Before.** An advertisement expires at the reader (`CapEntry::is_fresh`, rule `kv.expiry`): nothing is written when
its writer goes quiet. The four watch loops woke only on a key change under their prefixes. A provider that stopped
refreshing stayed in `watch_capabilities`' view, `watch_wiring`'s `Wired`, `watch_requirement`'s `Satisfied` and
`watch_demand`'s providers. `resolve` had dropped it. The watches caught up only when another provider of the name
wrote (R10-07).

**After.** Each loop also wakes at the next instant an entry it reads changes freshness. That is a fresh entry's first
millisecond past its window, or an entry stamped ahead of the window's first millisecond inside it. It then re-reads
as it does on a change. A quiet provider is `Removed` once, and the statuses follow. A refresh moves the boundary, so
nothing is reported for a provider that keeps refreshing. The wake goes through `mycelium_core::sim_seam::sleep_ms`
(streams `capabilities/`, `requirement/`, `wiring/` and `demand/watch-expiry`). It is recomputed after every re-read,
is at least 10 ms and at most a day, and costs one scan of the prefix the loop already reads. A timer wake publishes
only a change; a key change publishes as before. Where a loop also drops an entry older than the filter's `max_age`
(`watch_requirement`, a requirement's opacity), it wakes at that boundary too (review round 1). A requirement's opacity (`declare_requirement`'s watcher, stream
`requirement/opacity-expiry`) and an emergent group's `requires` opacity (`group/requires-expiry`) wake the same way:
a need whose last provider goes quiet is opaque once the window passes, where it stayed unwritten until another
write.

- ***Check:*** advertise with a 1 s interval from one node, watch from another, and stop the first ungracefully.
  About 3 s later the watch reports the provider removed, with nothing else written.
- **Code:** `src/agent/capability_handle.rs` (the four `watch_*`), `src/agent/capability_ops.rs`
  (`freshness_change_ms`, `next_freshness_change_ms`, `expiry_sleep_ms`, `run_consolidated_opacity_watcher`),
  `src/agent/emergent_groups.rs`. Tests: `src/agent/watch_expiry_tests.rs`.

## 149. The governors: a fleet intent replaces, a thrash is per group, an inverted band governs nothing (2.41.0, engineering review ER31)

*Numbered by the release: the medium rows of the engineering review land in parallel.*

**Before.** `TuningGovernor::apply_fleet` wrote the params an intent named and left the rest as the previous intent
set them. A narrower intent, the writer's floor alone after one that also bounded the inbound rate, left the inbound
bound applied for as long as the newer intent was fresh. The master switch behaved the same way (R9-03). The timing
governor did the same with a `0` or out-of-bound field. `docs/operations/tuning.md` says "a lock/ratchet is just the
currently-winning intent, lifted by a newer one", and the code did not keep that. `diagnose_fleet` escalated every
conflicting governed group to `governed_group_thrash` when the fleet's flap count was above zero, so one group's
flapping made a steady group read as a thrash (R9-06). A membership intent with `min > max` was published by both
publishers and acted on by every reader (R9-10).

**After.** A tuning intent replaces the previous one. A param it does not name is unconstrained, and a switch it
leaves `None` is on, which is the state an evaporated intent leaves. A timing intent's `0` or out-of-bound field is
the node's own value (`0`, use config). Local pins win, as before. The diagnosis reads each group's own flapping
pairs: `GroupStatus.flaps` is new on `GET /gateway/fleet`, and the fleet-wide gauges are unchanged. An inverted band
is refused at `publish_membership_intent` (`false`, a warning, nothing written) and at
`POST /gateway/govern/membership` (400). Every reader reads one as absent: the governor's pass, the governed-group
check, the conflict detector, the fleet snapshot and `declared_electorate_min`. The governor counts each pass that
finds one (`membership_intents_inverted` on `/stats`), as detection rather than prevention, because the key is any
member's to write.

- ***Check:*** publish `GovernIntent::bound(WriterDepth, Some(10), Some(100), Up)` plus an inbound floor, then
  `GovernIntent::bound(WriterDepth, Some(20), None, Off)`. `tuning_governor()` shows the inbound param unconstrained.
- **Code:** `src/agent/tuning_governor.rs` (`apply_fleet`), `src/agent/timing_governor.rs` (`apply`),
  `src/agent/emergent.rs` (`diagnose_fleet`, `FlapTracker::flapping_by_group`, `GroupStatus.flaps`),
  `src/agent/membership_governor.rs` (`MembershipIntent::band_is_valid`, `converge`, `publish_membership_intent`),
  `src/agent/helpers.rs`, `src/agent/http/govern.rs`. Tests: `a_narrower_fleet_intent_lifts_the_fields_it_no_longer_names`,
  `a_narrower_timing_intent_returns_the_unnamed_field_to_the_baseline`, `only_the_flapping_group_is_escalated_to_a_thrash`,
  `an_inverted_membership_band_is_refused_and_read_as_absent`, `test_gateway_govern_publish_and_snapshot`.

## 150. An identical tombstone is not a new change: `AlreadyCurrent`, and no watcher wakes (2.41.0, engineering review ER17, R8-06)

**What changes.** Last-writer-wins at equal stamps let an incoming tombstone win over the entry held, a tombstone at
the same stamp included. That is the same record, so nothing changed, yet the store reported `Applied`, notified the
key's subscribers and every prefix watcher over it, and (for a self-owned `sys/` key relayed by another node) counted
the tripwire again. Anti-entropy re-sends a divergent bucket's tombstones every round, so held tombstones woke watchers
each round. Now the identical tombstone is `LocalApplication::AlreadyCurrent` and changes nothing; an equal-stamp
tombstone over **live data** still wins (a delete is never resurrected), and an equal-stamp data write over a tombstone
still loses.

**Mixed fleets.** Wire, WAL and snapshot formats are unchanged; the stores of old and new nodes converge to the same
state. An old node still wakes its own watchers on the re-send.

**Will the compiler tell me?** No.

- ***Check:*** subscribe to a prefix over a deleted key on a two-node fleet whose stores differ elsewhere: the receiver's
  `has_changed()` stays `false` across anti-entropy rounds.
- **Code:** `mycelium-core/src/store.rs` (`lww_wins`). Test: `store::tests::an_identical_tombstone_is_already_current_and_wakes_no_watcher`;
  the floor row in `docs/design/contracts-receipts.md` §8.

## 151. The agent's own records reach the WAL; a policy's timeouts on data-carrying states are published under the state's KV form (2.41.0, engineering review ER11)

**What changes.** Seven writers applied and gossiped without handing the record to the WAL: the state machine's three
(`agent/{node}/state`, `agent/{node}/task/{id}/turn|calls`, `agent/{node}/policy`), the gateway's three overlay doors
(`POST /gateway/overlay/log/append`, `…/log/compact`, `…/consistent/set`), and a registration's withdrawal
(`HeldKey::withdraw` and its `Drop`: a successor's value or the tombstone). Each now appends after the apply, at the
buffered rung (`append_try`), as `KvHandle::set` does. After an abrupt exit those keys replay as they were last written.

**The policy's keys (R8-04).** `AgentPolicy::state_timeouts` serialises each key as `ExecutionState::to_kv_str` gives
it. For a unit state (`Idle`, `Planning`, `Reflecting`, `Done`) that is the name serde derived, so every policy that was
published before is published byte for byte the same. A timeout on `Invoking { tool }`, `Suspended { task_id }`,
`Failed { reason }` or `Custom(..)` used to make the whole policy fail to encode, and it was silently not written; it is
now written as `"Invoking:search"` and so on, and `AgentPolicy`'s `Deserialize` reads both.

**Will the compiler tell me?** No: no signature changes.

**A limit to know about.** A key first written by `HeldKey::register_written` (handed to the WAL) and later cleared
through a path that does not reach the WAL can replay live after an abrupt exit. Today the only such keys are soft
state (`tools/`), whose withdrawals this change hands to the WAL; after the `register_written` soft-state-gate fix
(branch `e2-core-followups`) merges, a registration made after the sweep is not written at all, and F1's reconcile covers
the opacity marks.

- ***Check:*** `kv().get("agent/{node}/policy")` after `set_policy` with a timeout on `Invoking { tool: "x" }` holds
  `"state_timeouts":{"Invoking:x":…}`.
- **Code:** `src/agent/state_machine.rs` (`write_own`, `write_policy_kv`, `state_timeout_keys`),
  `src/agent/http/overlay.rs` (`write_and_persist`), `mycelium-core/src/kv_persist.rs` (`apply_withdrawal`). Tests:
  `state_machine::tests::the_state_machines_records_survive_an_abrupt_exit`,
  `state_machine::tests::a_policy_with_a_timeout_on_a_data_state_is_published_and_reads_back`,
  `mcp::tests::a_tools_withdrawals_reach_the_wal`, `http::log_read_tests::the_log_doors_writes_survive_an_abrupt_exit`.

## 152. A blackboard predicate's constraints on one key all hold (2.41.0, engineering review ER29, R11-02)

**What changes.** `Predicate::eq` and `Predicate::present` on one key are conjunctive, like constraints on different
keys: `eq` with `present` keeps the equality, in either order; the same `eq` twice is one; two different `eq`s match
nothing. `Predicate::len` counts constraints after that normalisation. Before, the later call replaced the earlier.

**Mixed fleets.** The RPC carries one entry per constraint (the count was one per key, and it still is for every
predicate that names each key once). An older primary decodes a repeated key with the old rule: `eq` + `present`
cannot reach it (the encoder sends the equality alone), but two different equalities on one key are read as the last.
Upgrade primaries before or with clients.

**Will the compiler tell me?** No.

- ***Check:*** `Predicate::new().eq("k", "a").eq("k", "b").matches(..)` is `false` for every fact.
- **Code:** `mycelium-blackboard/src/lib.rs` (`Predicate`), `mycelium-blackboard/src/rpc.rs` (`put_predicate`). Test:
  `store::tests::constraints_on_one_key_must_all_hold`.

## 153. An identical consensus re-proposal is `ConsensusResult::AlreadyDecided` (2.41.0, engineering review ER29, R11-06)

**What changes.** A proposal that finds a live decision of **its own value**, with no lease to renew and not as a
carry ballot, returns `AlreadyDecided { slot, ballot }` instead of `Superseded { slot, ballot }`. `Superseded` keeps
its documented meaning: another value is decided. `AlreadyDecided` is not a success of this call — no ballot ran, so
there is no `persisted`, no commit receipt and no win to report now.

**What does not change.** Every verb built on the raw result maps it as it maps `Superseded`: `consistent_set`,
`try_lock`, `distributed_lock` and `elect_leader` (`ConsistencyError::Superseded`, or the observed leader),
`cluster_propose_receipt` / `group_propose_receipt` (`CommitError::Superseded`), the electorate declaration (adopted),
the gateway's consistent and lock routes (`409 superseded`). So a `try_lock` on a held lock is still refused, whoever
asks.

**Will the compiler tell me?** No: `ConsensusResult` is `#[non_exhaustive]`; a `_` arm takes the new variant.

- ***Check:*** `cluster_propose("s", v)` twice with no lease: `Committed`, then `AlreadyDecided`.
- **Code:** `src/consensus.rs` (`AlreadyDecided`, `live_decision_refusal`). Tests:
  `lib_tests::an_identical_reproposal_is_already_decided_not_superseded`, the moved pin in
  `agent::consensus_handle::tests` (the permanent slot's same-value re-proposal).

## 154. The evidence readers: a chain joins on the attempt, an index is a position, a comparison keeps its fields, a dropped input is indeterminate (2.41.0, engineering review ER32)

**What changes.**
- `mycelium explain --correlation` reconstructs a record into the chain only when its `operation_id` **and**
  `attempt_id` are a captured record's (a record naming no attempt joins only a captured one naming none). The others
  are counted: a text line, and `counts.other_attempt` in the JSON (a new key; existing keys unchanged).
- `Record::index` — the `index` field of each record in the JSON — is the record's position in its file from 0: a
  trace's line (blank lines counted), a journal's frame. It was the count of records accepted before it.
- `decision::compare` compares the canonical tuple's fields, not the joined string `canonical` prints.
- `decision::attributable` is `false` for a record with `completeness.inputs_dropped > 0`; the new
  `decision::indeterminate` is `true` for such a record whose shown inputs are all seam-covered. `Divergence` gains
  `indeterminate`, `Comparison` gains `indeterminate` (a count), and `Comparison::reproduces` is `false` while any
  divergence is indeterminate. `explain --format json` gains `indeterminate` per step and in `counts`; `unattributable`
  keeps its meaning.

**Will the compiler tell me?** For a `Divergence` or `Comparison` built as a literal, **yes**. Otherwise no.

- ***Check:*** `mycelium explain --correlation <id> --format json <files>` has `counts.other_attempt`.
- **Code:** `src/closure.rs` (`chain_rows`, `add_trace`, `add_journal`), `mycelium-core/src/decision.rs` (`compare`,
  `attributable`, `indeterminate`, `explain_json`). Tests: `closure::tests::a_record_of_another_attempt_of_the_operation_is_not_reconstructed`,
  `closure::tests::a_records_index_is_its_position_in_the_file`, `decision::tests::the_comparison_keeps_the_tuples_field_boundaries`,
  `decision::tests::a_divergence_on_a_record_with_dropped_inputs_is_indeterminate`.

## 155. The simulator: a bundle replaces a used directory; a trace refuses what it cannot write (2.41.0, engineering review ER33)

**What changes** (`mycelium-sim` only; no shipped build uses it).
- **R10-08.** `Bundle::write` into a used directory removes what the format owns first — `witness.json`, the known
  attachments, `initial/`, `inputs/` — then writes; other files are left. Not atomic.
- **R10-09.** `Trace::try_to_text` refuses a choice whose node, stream, request or result holds `\n`, `\r` or `\t`
  (`TraceError::Unwritable { seq, field }`), and `Bundle::write` writes through it. `to_text` is unchanged.

**Not changed: R10-06.** A named random stream still yields one value per seed under the core adapter (the draw
counter lives in the `Seams` built for each call). Making draws differ also needs the streams split per caller — the
health monitor and the membership governor share `jitter`; `consensus.ballot_jitter`, `consensus/collect*` and
`nonce` have several callers each — and that changes the paused-clock timer interleaving: `mycelium test --faults
replay` over the co-op fixture diverged on every run. It waits for the replay harness's owner (the ER33 wiki entry).

**Will the compiler tell me?** For an exhaustive `match` on `TraceError`, yes.

- **Code:** `mycelium-sim/src/bundle.rs` (`write`), `mycelium-sim/src/trace.rs` (`try_to_text`,
  `TraceError::Unwritable`). Tests: `bundle::tests::a_bundle_written_over_a_used_directory_replaces_it`,
  `bundle::tests::a_trace_that_cannot_be_written_as_lines_is_refused_at_write`.

## 156. An install is bounded by a deadline, an hour by default; the HTTP source bounds each read (2.41.0, engineering-review follow-up ER4-F1)

*Numbered by the release: the follow-ups of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** Nothing bounded an install: neither the runtime nor the provisioner set a deadline, so an install that
never resolved — a custom `ArtifactSource` or `ArtifactRuntime` that blocks, or an activation hook that hangs — held
its `{ns}/{name}` on the node until restart since ER4 (§135), and every sibling line deferred
`capability_already_held` all that time. Every in-tree source reads locally (a library directory, the stage); a stem
pulls remote artifacts before it installs, in its staging step. The HTTP object-store source's client, which that
step can use, had no timeout either.

**Now.**
- Every install a `Provisioner` starts runs against a deadline: `DEFAULT_INSTALL_DEADLINE`, **3 600 s**, unless set
  with `Provisioner::set_install_deadline` or a stem's new `[hosts].install_deadline_secs` (`0` is refused at load).
  An install still running at it **fails**: `prov.install` records `deadline` (rule revision 2),
  `mycelium_artifact_installs_failed_total{stage="deadline"}` ticks, and its reservation leaves the map, which frees
  the name. The deadline sleeps on the replay seam's timer (stream `wasm_host.install_deadline`).
- The blob runtime's pull checks, between pieces, whether its install was abandoned, and stops and removes its
  temporary file if so; its rename into place now runs on the pull's thread, after the pull. An entry activation that
  finishes after its install was abandoned has its result refused: its health flag is cleared and the install fails;
  what its command did is not undone (a unit declares no unload).
- `HttpLibrarySource` connects within `DEFAULT_HTTP_CONNECT_TIMEOUT` (10 s) and waits at most
  `DEFAULT_HTTP_READ_TIMEOUT` (30 s) for any one read — the response's head, or the next piece of its body; a body
  that keeps arriving is never cut off. `with_read_timeout` changes the read bound.

**What did not change.** No wire, key, value or unit-file field other than the new one. A failed install is retried by
a later round, as every failed install is. Work an install handed to a blocking thread — a component's compile, a
source read that blocks inside one call — is not stopped at the deadline; it runs to its end and its result is
discarded. An abandoned pull that had already finished leaves its placed file on disk (verified; the next install
reuses it). **Not bounded:** a stem's staging pull (`try_stage`, in its tick loop) runs before any install; one that
hangs stalls that stem's provision round until it returns — the mesh fetcher's timeout and the object-store client's
bound it, and the HTTP source's per-read timeout does from now on; a bound of its own is a follow-up.

***Check:*** an install that legitimately runs longer than an hour (a very large model over a slow link) now fails and
is retried from the start: raise `[hosts].install_deadline_secs` above your longest install. A store that pauses
more than 30 s mid-body needs `with_read_timeout`. A `HostsDecl` built as a struct literal needs
`..Default::default()` (or the new field).
- **Code:** `mycelium-wasm-host/src/provisioner.rs` (`DEFAULT_INSTALL_DEADLINE`, `set_install_deadline`, the install
  task's deadline, `release_reservation`), `mycelium-wasm-host/src/runtime.rs` (`pull_to_temp`, `BlobRuntime::install`),
  `mycelium-wasm-host/src/http_source.rs` (`client_for`, `with_read_timeout`), `mycelium-wasm-host/src/stem.rs`,
  `src/capability_config.rs` (`HostsDecl::install_deadline_secs`). Tests:
  `an_install_past_its_deadline_fails_and_frees_its_name`, `a_blob_pull_past_its_deadline_leaves_no_temporary_file`
  (`provisioner.rs`), `a_server_that_never_answers_fails_the_request_at_the_read_timeout` (`http_source.rs`).

## 157. A capability name ending `.shadow` is refused; an install task that panics releases its reservation (2.41.0, engineering-review follow-up ER4-F2)

*Numbered by the release: the follow-ups of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** A catalogue line providing `x.shadow` was installed like any other, under the name the shadow lane serves a
proposal of `x` under (`shadow_name`); since ER4 (§135) the two held one name and blocked each other. An install task
that panicked outside `spawn_blocking` left its entry `Installing`, holding its resources, its install right and —
since ER4 — its name until restart.

**Now.**
- `InstallableCatalog::from_kv` refuses a line whose capability name ends `.shadow`, counted
  (`mycelium_artifact_catalog_lines_refused_total{reason="shadow_name"}`) and logged at debug; `provision_round`
  refuses one in a catalogue built in code, and a `[[presence]]` floor on such a name, as `reserved_name`
  (`prov.demand_response` rev 4, `prov.presence_floor` rev 5). New: `catalog::SHADOW_SUFFIX`,
  `catalog::names_the_shadow_lane`.
- An install task releases its reservation however it ends: one whose task panics (as tokio reports it) records
  `prov.install` `panicked` and ticks `mycelium_artifact_installs_failed_total{stage="panicked"}` — recorded by a
  watcher that awaits the task and sees its panic, so a runtime shut down with an install in flight records nothing; its name is free for a
  later round. The provisioner reads its lock through a poison.

**What did not change.** No wire, key, value or unit-file format. A proposal's shadow name is still `{name}.shadow`.
The publish routes still accept a `.shadow` line; it is refused where it would be installed.

***Check:*** a capability you publish whose name ends `.shadow` is no longer installed anywhere: rename it. A trace
consumer pinned to the earlier revisions of the two rules updates.
- **Code:** `mycelium-wasm-host/src/catalog.rs` (`from_kv`, `names_the_shadow_lane`),
  `mycelium-wasm-host/src/provisioner.rs` (`provision_round`, `InstallTaskGuard`, `Provisioner::hosted`). Tests:
  `a_catalogue_line_named_for_the_shadow_lane_is_refused_by_name`,
  `an_install_task_that_panics_releases_its_reservation_and_name` (`provisioner.rs`).

## 158. A stale blob install removes only the file it owns (2.41.0, engineering-review follow-up ER5-F2)

*Numbered by the release: the follow-ups of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** A blob install withdrawn while it pulled, whose artifact was then reserved again, finished late, found its
reservation superseded and was uninstalled — which removed `{place}/{hex}`, the file the newer reservation had placed
or was reusing. The newer install went live with no file until its next probe withdrew it.

**Now.** `BlobRuntime` keeps, per placed path, the token of the install that owns it — the newest that started for
it or placed it — and `uninstall` removes the file only for its owner, the check and the removal in one hold of a
new leaf lock (lock-order row 84). The newer install's `uninstall` (a withdraw, a shed, a probe failure) removes it as
before.

**What did not change.** No public API, key, wire or unit-file format. `retire` still keeps the file. Ownership is per
`BlobRuntime` instance: two provisioners on one placement directory (two stems) do not see each other's claims — a
stale install across them is retired (it keeps the file) rather than uninstalled, so it removes nothing.

***Check:*** nothing to change.
- **Code:** `mycelium-wasm-host/src/runtime.rs` (`BlobRuntime::placements`, `claim_placement`,
  `BlobInstalled::uninstall`). Test: `a_stale_blob_install_does_not_remove_the_file_a_newer_reservation_placed`
  (`provisioner.rs`).

## 159. An install serves only once its reservation is confirmed: `Installed::activate` (defaulted) (2.41.0, engineering-review follow-up ER5-F1)

*Numbered by the release: the follow-ups of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** The WASM runtime registered an install's receiver, spawned its serve loop and, for a `tool/{name}`
component, registered its MCP tool inside `install`, before the provisioner's completion hold had decided whether the
install was still wanted. A late install — its provisioner shut down (a stem stopped with an install in flight and
replaced, D5a), or its reservation withdrawn — served for the moment before the hold retired it, and its MCP tool
registration re-wrote `tools/{name}/{node}` beside the replacement build's.

**Now.**
- `Installed` gains `fn activate(&mut self)`, defaulted to doing nothing. The provisioner's completion hold calls it —
  then advertises — only when the reservation is still the install's own and the provisioner open; a stale install is
  retired or uninstalled without being activated, so it never serves.
- The WASM runtime's install does its pull, verify, compile, instantiation and `describe` call in `install` as before,
  and starts serving — the receiver on `cap.invoke/{ns}/{name}`, the serve loop, the MCP tool — in `activate`. Its
  probe is false until then. The blob runtime keeps the default: a placed blob is served by its advertisement, which
  the same hold makes.
- `ArtifactRuntime::install`'s doc now says the inbound path is live once `activate` returns, and that nothing the
  install returns may serve before it.

**What did not change.** No key, wire, unit-file or trace-reason change. `activate` runs under the provisioner's lock,
as the advertisement already did: it registers and spawns, and never blocks or awaits.

***Check:*** code that calls `WasmComponentRuntime::install` (or another runtime's) directly and expected the result
to serve calls `installed.activate()` first. An `Installed` implemented outside this crate that starts serving in
`install` should move that into `activate`; one that does not still works, but serves before its reservation is
confirmed, as before.
- **Code:** `mycelium-wasm-host/src/runtime.rs` (`Installed::activate`, `WasmInstalled`, `PendingServe`),
  `mycelium-wasm-host/src/provisioner.rs` (the completion hold). Test:
  `a_stale_install_never_serves_before_its_hold_retires_it` (`provisioner.rs`).

## 160. Two `[[serve]]` sections of one name with different settings are refused at a stem's start (2.41.0, engineering review, bucket C)

*Numbered by the release: the follow-ups of `docs/plans/engineering-review-urgent-fixes.md` land in parallel.*

**Before.** A unit could declare two `[[serve]]` sections of one `ns/name` with different settings. The node holds one
prompt skill per name, with the newest registration's template and backend, so while both sections' installs were
live the newer section's `max_tokens`, `temperature`, `endpoint`, `model` and key answered calls the older one
declared.

**Now.** `Stem::start` refuses such a unit before it declares anything, with the sentence of the new
`NodeCapabilityConfig::serve_settings_conflict()` — it names both sections and the fields compared, never a key. The
settings compared are `endpoint`, `model`, `api_key`, `api_key_env`, `credential`, `max_tokens` and `temperature`;
`while_live` is not one, so two sections with the same settings waiting for different installs are accepted, as
before.

**What did not change.** The loader and `wire-check` still accept such a file. No wire, key or value format.

***Check:*** a stem that now refuses to start with *"[[serve]] [i] … is declared at [j] with different settings"*:
give the two sections the same settings, or different names.
- **Code:** `src/capability_config.rs` (`serve_settings_conflict`), `mycelium-wasm-host/src/stem.rs` (`Stem::start`).
  Tests: `two_serve_sections_of_one_name_with_different_settings_are_named` (`capability_config.rs`),
  `two_serve_sections_of_one_name_with_different_settings_are_refused_by_a_stem` (`stem.rs`).

## 161. The per-key watch map holds `Arc`-wrapped senders; a per-key subscription survives an eviction and starts from the store's value (2.41.0, engineering review ER8-F1)

**What changed.** `mycelium_core::store::KvSubscriptions` is now
`Arc<papaya::HashMap<Arc<str>, Arc<watch::Sender<Option<Bytes>>>>>` (the sender is `Arc`-wrapped), so a subscriber
can confirm with `Arc::ptr_eq`, after subscribing, that the sender it took is still the registered one — the confirm
ER8 added for prefix watchers. Before, a subscription could attach to a sender that `apply_and_notify` or the GC tick
had just evicted and then hear nothing more; and a new sender's first value could be one a concurrent write had
already replaced. `KvHandle::subscribe` and `ops::kv_subscribe` are one function, `store::subscribe_key_watch`.

**What to do.** Nothing, unless your code inserts into `KvState::subscriptions` itself (tests that build a
`KvState` by hand): wrap the sender in `Arc::new`. Subscribers see no change but the fix.

- ***Check:*** `a_key_subscriber_racing_an_eviction_is_still_notified` and
  `a_write_before_a_new_key_sender_is_registered_is_its_value` (`mycelium-core/src/store.rs`).
- **Code:** `mycelium-core/src/store.rs` (`subscribe_key_watch`, `KvSubscriptions`).

## 162. A group's projection keys are registrations; a live empty `grp/` value is a member everywhere (2.41.0, engineering review ER9-F2)

**What changed.** A group's `gcap/{group}/{ns}/{name}/{self}` and `sys/load/{self}/group-req/{group}/{idx}` keys are
registrations of this node's ([`HeldKey`], ER10), made when the projection is. A rebuilt projection (a changed
definition) holds them at once, so the old task's exit writes nothing over them; before, a rebuild could leave the
projection tombstoned for up to a minute and the opacity cleared for good. When a projection ends, each of its keys
is withdrawn: the last registration tombstones it, so a requirement that was never opaque now leaves a tombstone at
its key. The watcher wakes when this node's first own capability ages out, while it projects a group. The governor
(`group_members`) and `membership_snapshot` count a `grp/` entry with an empty value as a member, as the signal
boundary, the watcher, `group_members_ctx` and consensus always did.

**What to do.** Nothing, unless you write a live `grp/` entry with an empty value to mean "left" — write a tombstone
(`leave_group`).

- ***Check:*** `a_definition_rebuild_keeps_the_new_tasks_projection_and_opacity`,
  `an_own_capability_that_ages_out_ends_its_projection` (`src/lib_tests.rs`),
  `an_empty_valued_membership_counts_as_a_member` (`src/agent/membership_governor.rs`).
- **Code:** `src/agent/emergent_groups.rs`, `mycelium-core/src/kv_persist.rs` (`HeldKey::reassert`, `HeldKey::clear`),
  `src/agent/membership_governor.rs` (`group_members`), `src/agent/emergent.rs` (`membership_snapshot`).

## 163. The emergent-group watcher leaves only the membership it projected (2.41.0, engineering review ER9-F3)

**What changed.** When this node stops matching an emergent group's filter, or the watcher exits, the watcher writes
`grp/{group}/{self}`'s departure only if the entry is still the one its projection began on — the join it wrote, or
the membership it found live. A membership already gone gets no second tombstone, and a membership written again
since (a `join_group` by hand, a route, a peer) is not undone: it is someone else's promise.

**What to do.** If you join an emergent group by hand after the watcher has begun projecting it, leave it by hand: the
watcher leaves only the membership its projection began on (one it wrote, or one live when it began). A hand join made
before the projection began is that membership, and the watcher leaves it on a mismatch as before.

- ***Check:*** `no_departure_is_written_over_a_membership_already_gone`, `a_join_by_hand_in_the_same_window_is_not_undone`
  (`src/lib_tests.rs`).
- **Code:** `src/agent/emergent_groups.rs` (`leave_if_ours`, `GroupProjection::member_ts`).

## 164. A fresh id base carries a discriminator; an id past 2^53 is refused (2.41.0, engineering review ER3-F1)

**What changed.** A tuple space or blackboard with no id history starts at the wall clock's ms × 1024 **plus a
discriminator below 1 024**, drawn through `mycelium::sim_seam::rng_u64_below` (streams `tuple/fresh-id`,
`board/fresh-id`), so two fresh starts in one millisecond start at different ids (1 in 1 024 the same). Ids stay
monotonic in a process and a WAL with history still fences at its highest id + 1. A replicated or replayed record
naming an id whose next id would reach 2^53 — `u64::MAX` overflowed or saturated the fence, and the counter wrapped
to 0; `2^53 - 1` moved it to the limit, past which every mirror refused the store's own ids — is refused, counted
(`mirror_refused_ids`, new on `TupleSpace` and `Blackboard`) and logged, and moves no fence, in a WAL replay too. A
store whose counter has no next id below 2^53 issues nothing new: `TupleError::IdSpaceExhausted` and
`BlackboardError::IdSpaceExhausted` are new variants (both enums are `#[non_exhaustive]`). Only the primary names
it: over RPC it travels as the generic error status, so a remote client sees `Rpc("primary returned error status")` (the board: `Rpc("board primary returned error")`)
(an HTTP 502 at the gateway); a named status is a follow-up, a wire change for a decision. One forged replicate at
`2^53 - 2` exhausts a namespace for good once that mirror is promoted — availability only, no id is reissued — and
recovery is not documented. `mycelium_core::sim_seam::kernel_epoch` is new: 0 without a
kernel, a per-install number under one; the companions keep their last fresh base per epoch.

**What to do.** Nothing, unless a test pins a fresh store's first id to the clock's base: assert it is at or above it,
and below the next millisecond's.

- ***Check:*** in both companions `a_record_naming_the_last_u64_is_refused_not_wrapped`,
  `two_fresh_starts_in_one_millisecond_start_apart`; `each_kernel_install_has_its_own_epoch`
  (`mycelium-core/src/sim_seam.rs`, `--features sim`).
- **Code:** `mycelium-tuple-space/src/store.rs`, `mycelium-blackboard/src/store.rs` (`fresh_id_base`, `id_after`,
  `ID_LIMIT`), `mycelium-core/src/sim_seam.rs` (`kernel_epoch`).

## 165. A Git store's publish keeps its removals, and the other writer's edits (2.41.0, engineering review ER39)

`GitStore::publish` retries a non-fast-forward push by building a tree from the remote's head and laying this store's
part over it. Laying files can only add or replace, so a page this store had removed (`remove_page`, the erasure verb,
or a retirement) was still in the remote's copy, and the merged tip served it again whenever another group had
published in between; `publish` returned `Ok`. Now the store carries **what it changed since the common ancestor**
with the remote — its additions, edits and removals — within its scope (`subdir`, as `GitStoreConfig::for_group`
sets it, or the whole tree when `subdir` is empty), and every other path keeps the remote's version. A removal is in
that diff, so an erased or retired page stays gone at the tip. Before, a whole-tree store laid all its files over the
remote's and so also reverted another writer's later edit of a page it had not touched; it no longer does. Paths
outside a scoped store's subtree are untouched, as before.

With **no common ancestor** (unrelated roots: several stores bootstrapping one empty remote) there is no diff to take:
a scoped store clears its subtree in the remote's tree and lays its current files in, and a whole-tree store lays all
its files over the remote's and removes nothing, as before.

A second writer to the same subtree — a curator that has lost its appointment, publishing one more round beside its
successor — no longer removes the other's new pages (review round 1 of ER39 found that the first cut, which cleared
the subtree, did, and for good: their proposals had been tombstoned after apply). Where both changed one page, the
later publisher's version is at the tip, as before. The appointment fence on the push (`GitStoreConfig.mandate`,
`authority`) is what keeps a second writer off the remote.

- ***Check:*** two clones of one bare remote, `for_group(…, "north")` and `for_group(…, "south")`. North removes a
  page; south publishes; north publishes. A fresh clone does not serve the page, and south's page is there.
- **Code:** `mycelium-wiki/src/git_store.rs` (`publish`, `splice_changes`). Tests (`mycelium-wiki/tests/git_store.rs`):
  `a_page_retired_by_one_group_stays_retired_after_a_concurrent_publish`,
  `a_page_created_by_one_group_survives_a_concurrent_publish`, `a_page_revised_by_one_group_survives_a_concurrent_publish`,
  `an_erasure_holds_at_the_tip_when_several_groups_publish_first`,
  `a_whole_tree_store_carries_its_removals_through_a_concurrent_publish`,
  `a_whole_tree_store_keeps_the_other_writers_edit_of_a_page_it_did_not_change`,
  `a_stale_same_scope_writer_does_not_remove_its_successors_pages`.

## 166. A wiki section id and a proposal key are fresh; a creation is never merged (2.41.0, engineering review ER40)

`Wiki::new_section_id` hashed the group, the page, the node and a counter that only `propose` advanced and that
started at 0 for each `Wiki` handle. Drafts minted before any was submitted shared one id; two concurrent
`POST /gateway/wiki/propose` (or `wiki.propose` MCP) requests with no `section` could; and a node restarted with its
identity re-minted the ids its predecessor had published. The curator groups proposals by section id, so such
drafts were merged into one section: the bodies kept, the heading and attributes of the last. The proposal key
`wiki/{group}/proposal/{node}-{n}` restarted at `-0` the same way, so a restarted node's first proposal overwrote
one still queued (no curator reachable, or one without authority), or was tombstoned by a drain of the old one.

Now an id is minted from the node's HLC, ticked (through the node's clock), a per-handle sequence and the node's
hash, so no two calls on one node return the same id, and a restart does not while the wall clock has not stepped
back past the previous process's last stamp. Proposal keys are `wiki/{group}/proposal/{node:x}-{hlc:x}-{seq}`; a
key in the older form is still drained. `mint_section_id` itself is unchanged.

`Wiki::propose_create(page, id, …)` proposes a creation under an id minted earlier (the drafts path).
`Wiki::propose_new(page, heading, body, attributes) -> (SectionId, key)` mints and proposes in one step, and marks
the proposal `"create": true` — an additive field of the queued record, omitted when false; an older curator
ignores it, and a record without it is an edit or a creation as before. Both routes use it when `section` is
omitted. A curator that finds a creation's id already on the page, in a section that does not hold the proposal (its body as whole paragraphs, its heading and its attributes — review round 1: the body alone let boilerplate such as "TBD" pass as applied), or
claimed by an earlier creation in the same drain, stores it under an id derived from the proposal key (so a re-drain
lands on the same one) and counts it on `Wiki::section_id_remints`. The id the proposer was given then names the
other section.

- ***Check:*** call `new_section_id("p")` three times on one handle: three ids.
- **Code:** `mycelium-wiki/src/agent.rs` (`fresh_stamp`, `new_section_id`, `propose_new`, `enqueue`,
  `claim_new_section`), `mycelium-wiki/src/model.rs` (`mint_fresh_section_id`, `remint_section_id`), `http.rs`,
  `mcp.rs`. Tests: `ids_minted_before_any_proposal_are_distinct`,
  `three_drafts_minted_before_submission_land_as_three_sections`,
  `a_new_handle_on_the_same_node_reuses_no_id_and_no_proposal_key`,
  `a_create_proposal_for_an_id_in_use_is_reminted_not_merged`, `a_colliding_create_with_a_contained_body_is_still_reminted`,
  `an_older_proposers_record_is_still_applied`,
  `mint_section_id_is_unchanged`.

## 167. `FsStore` refuses a page path that names its own layout (2.41.0, engineering review ER41)

`FsStore` keeps a page's section objects in `{page}/sec/` and accepted `sec` as an ordinary page-path component, so
the two namespaces met. A page under a `sec` directory (`regulators/sec/calendar`) was written and read by name but
missing from `list_pages` and `query`; erasing page `regulators` deleted the whole `regulators/sec/` tree, and with it
every page nested there; and rewriting page `x` collected page `x/sec`'s manifest as an orphan section named
`manifest`, so `x/sec` vanished. A component shaped like a stored object (`a/manifest.v9.json`) made page `a` read
as a page whose manifest is a directory, and `a` became unreadable.

Now `write_page`, `write_pages`, `write_section` and `update_manifest` refuse a `sec` component, a component of the
form `{name}.v{N}.json`, and a section id `manifest` — each in any ASCII case, since on a case-insensitive
filesystem (APFS, NTFS by default) `x/SEC` is the directory `x/sec` — with `WikiError::BadPath` (its message now reads "page path
refused"). `POST /gateway/wiki/propose` answers such a path (or section id) 400 and `wiki.propose` an error, before
anything is queued — through `WikiStore::check_write_path`, a new trait method with an accepting default, which
`FsStore` and `GitStore` implement with their syntactic checks; a proposal that reaches the curator anyway (from a
node of an older release, or by a check that reads the store) is dropped rather than retried at every drain, and
counted on `Wiki::path_refusals`. Reads and `remove_page` still take such a path: a page an older store
wrote under `sec/` is read by name, listed, queried and erasable. Erasing a page deletes its manifest and its section
objects and leaves every directory — every nested page — standing; rewriting it no longer collects a nested page's
manifest. The on-disk layout is unchanged.

A section id must also be one path component on `FsStore` — not empty, `.` or `..`, and no `/` or `\` — at
`write_section`, `write_page` and in `update_manifest`'s order: the id is joined into a file name, and `../manifest`
made the write link a file outside the page (another version of the page's own manifest, or a file in another
group's pages) before the head check rolled it back and answered `Conflict`. An id with `/` never stored (its
directory did not exist), so no stored page is affected. `update_manifest` checks only the ids new to the page's
manifest: one an older store accepted is the page's own, and refusing it had left the curator's section write
orphaned and the page beyond any edit. A section under such an id is still read, but cannot be rewritten.

**Pages that differ only in case** (found by the ER41 review; not new in this release). On a case-insensitive
filesystem — macOS's default, and Windows' — `FsStore` pages `Notes` and `notes` are one directory, and writing the
second replaced the first. A write whose page path has a component differing only in ASCII case from an entry already
beside it (`notes` beside `Notes`, `Regulators/x` beside `regulators/`) is now refused with `WikiError::BadPath`, on
every filesystem so that a corpus behaves the same on each, and counted on `FsStore::case_refusals`. The limit: only
ASCII case is compared — Unicode case folding and normalisation (APFS treats composed and decomposed forms as one name)
are not checked. Two such pages written before this release on a case-sensitive filesystem (Linux) stay readable and
writable by name: a component is accepted where an entry of exactly that name exists, and only a case variant of a
different entry is refused (review round 3 — refusing it had frozen both pages).
`GitStore` keeps them apart: its truth is the tree, which is case-sensitive (only its best-effort worktree copy can fold).

`GitStore` has no `sec` directory (one file per page), but its page files and directories met the same way: page `x`
is the file `x.md`, and writing page `x.md/y` committed a directory in place of that file — page `x` was gone from
HEAD — and then answered `Err`. A `GitStore` write now refuses a directory component ending in `.md` (a final one
may: its file is `name.md.md`), with `WikiError::BadPath`; reads and `remove_page` still take such a path. The reverse —
a write of page `x` where HEAD holds a directory `x.md/` of pages an older store wrote — is refused by name as well
(one `ls-tree` per write), so git cannot resolve the conflict by dropping the directory's pages.

- ***Check:*** `FsStore::write_page("regulators/sec/calendar", …)` is `Err(BadPath)`.
- **Code:** `mycelium-wiki/src/fs.rs` (`page_dir_for_write`, `check_section_id`, `highest`, `section_ids`,
  `walk_pages`, `remove_page`), `mycelium-wiki/src/agent.rs` (`drain_once`). Tests (`mycelium-wiki/src/fs/tests.rs`):
  `a_sec_component_in_a_page_path_is_refused_at_write`, `a_page_component_shaped_like_a_stored_object_is_refused`,
  `a_page_written_under_sec_before_the_refusal_is_listed_queried_and_read`,
  `erasing_a_page_leaves_the_pages_under_its_sec_directory`,
  `rewriting_a_page_keeps_the_page_named_after_its_sec_directory`, `a_section_id_named_manifest_is_refused`,
  `the_reserved_names_are_refused_in_any_case`, `a_page_path_that_differs_only_in_case_from_one_in_use_is_refused`
  (and the control `a_git_store_keeps_pages_that_differ_only_in_case_apart`),
  `pages_that_differ_only_in_case_and_both_exist_stay_writable` (skipped where the filesystem folds case; Linux CI
  runs it); and
  `a_proposal_for_a_refused_page_path_is_dropped` (`agent.rs`), `propose_handler_enqueues_and_registration_publishes_schemas`
  (`mcp.rs`), `gateway_propose_apply_read_query_lifecycle` (`tests/gateway.rs`);
  `a_page_whose_directory_would_replace_another_page_is_refused` (`mycelium-wiki/tests/git_store.rs`,
  `GitStore::rel_path_for_write`), `a_page_whose_file_would_replace_a_directory_of_pages_is_refused`
  (`GitStore::refuse_files_over_trees`); `a_section_id_that_is_not_one_path_component_is_refused`,
  `a_manifest_naming_a_path_outside_the_page_reads_nothing_from_there`,
  `a_manifest_holding_an_id_an_older_store_accepted_can_still_be_updated` (`fs/tests.rs`).

## 168. The append-merge dedupes by whole paragraph, and keeps indentation (2.41.0, engineering review ER42)

`DirectReconciler` (the curator without a model, and `LlmReconciler`'s fallback when the backend fails) skipped a
proposal when its trimmed text occurred anywhere in the section's body. A statement quoted inside an earlier notice
(`The previous notice read "East desk open." …`, then `East desk open.` as a current notice), or a short statement
inside a longer sentence, was dropped — the heading and attributes still applied, and the drain counted it applied.
Now a proposal is skipped only when the body holds its paragraphs (runs of non-blank lines) as a run of whole
paragraphs; a re-drained or repeated proposal still adds nothing. The comparison ignores trailing whitespace on each
line and `\r\n` line ends (a retry that differs only there adds nothing), except a Markdown hard break — two or
more trailing spaces count as one break, so `a  ` differs from `a`; indentation counts. The stored text was trimmed, so a first
line's indentation (a four-space Markdown code block) and a last line's trailing spaces were lost; now only blank
lines before and after it are removed, and a blank proposal is still no edit. `LlmReconciler` stores the model's
output the same way (it was trimmed). A proposal queued before the upgrade whose text begins with spaces, if
re-drained into a body the old merge wrote, is appended once more (the stored copy had lost the spaces).

- ***Check:*** merge `East desk open.` into a section whose body quotes it: the body ends with it as its own
  paragraph; merging it again changes nothing.
- **Code:** `mycelium-wiki/src/reconcile.rs` (`DirectReconciler::merge`, `holds_edit`, `paragraphs`,
  `strip_blank_lines`, `LlmReconciler::reconcile`). Tests: `a_proposal_quoted_inside_an_earlier_paragraph_is_appended`,
  `a_short_statement_inside_a_longer_one_in_the_same_batch_is_kept`,
  `a_multi_paragraph_proposal_dedupes_as_a_run_of_whole_paragraphs`, `a_proposals_leading_indentation_is_kept`,
  `the_llm_reconcilers_fallback_keeps_a_quoted_proposal`,
  `a_retry_differing_only_in_trailing_whitespace_or_line_ends_adds_nothing`, `a_trailing_hard_break_counts_in_the_comparison`.

## 169. The cancel-forward and its reply ride the control lane: a gateway's cancel opens a second connection to the provider (2.41.0, B1, PR 2)

**What changes.** §126 built the control lane and put no frame on it. From this release the cancel-forward
(`sys.call-cancel.v1`, identity-and-lifecycle I4) rides it: `call_cancel`'s forward is sent by the shared path as
before **and** as the same encoded frame on the gateway's lane to the provider (`rpc_call_ctx_control`, since §180 `rpc_call_framed_control`). The provider's
answer rides its lane back (`rpc_respond_control`) — **only** for a request that passed the receive boundary signed as
its own sender (its envelope's `via` is the frame's `sender`); a refusal at the receive boundary goes by the shared path
only. So a cancel no longer waits behind the gateway's own gossip in its writer, nor behind the provider's reader of
that gossip — which under a flood of the gateway's own mints is what kept I4's bound 1 (the stop within *F* = 2 s) from
holding (§9 O13).

**What you see.**
- **A second connection.** The first cancel to a provider opens the gateway's lane to it (TCP, and mTLS under
  `[tls]`); the provider's first answer opens its lane back. Each is idle-evicted after `writer_idle_timeout_secs`.
  §126's notes on `max_connections`, `max_connections_per_source` (2 per node behind one address) and conntrack now
  apply to every fleet that cancels calls.
- **`control_lane_sent`** rises with each cancel; **`control_late_duplicates`** at a provider counts a forward's slow
  twin that arrived after the seen-set forgot its nonce.
- **A cancel can overtake its call** (M6): sent while the call's request still waits behind gossip, the cancel reaches
  the provider first. The provider holds the revocation, answers `NotRegistered` (where it would have answered
  `Stopped`), and refuses the call `revoked` when it arrives — it never runs. If the provider's revocation windows are
  at their cap (`NotHeld`), the late call is judged by the revocation the KV carries instead.
- **The reader's evidence append** (§126's M4) now covers `rpc.result` too.

**Mixed fleets.** A provider at an older release, or with `control_lane = false`, serves the gateway's lane like any
connection and answers by the shared path; the receipt is the same. A gateway at an older release sends no lane copy.

**Will the compiler tell me?** No — behaviour only. `GossipConfig::control_lane = false` turns it off **on both ends** —
the gateways (no lane copy of a forward) and the providers (no lane back for an answer). It is a switch on the sender,
and each end sends: set on the gateways alone, a provider with the lane on still opens its lane back to each gateway
it answers, which a gateway's per-source cap of 1 refuses (`control_lane_connect_failed` rises at the provider).

- ***Check:*** after a cancel, `GET /stats` at the gateway has `control_lane_sent` ≥ 1 and `control_lanes_open` ≥ 1;
  `control_lane_connect_failed` rising under TLS means a provider's per-source cap refuses the lane.
- **Code:** `src/agent/call_cancel.rs` (`attempt`, `admit`, `serve`), `src/agent/rpc.rs` (`rpc_call_framed_control`, formerly `rpc_call_ctx_control`;
  `rpc_respond_control`). Tests: `src/agent/call_cancel_lane_tests.rs`.

## 170. The KV WAL's writer commits what is queued under one sync; a failed `sync` poisons it (2.41.0, identity-and-lifecycle §9 O11, PR 1)

**What changed.** The KV write-ahead log's writer (`mycelium-core/src/persistence.rs`) used to take one record at a
time and, when the record asked for it (`append_sync`, or every append under `sync_mode = "flush"`), sync it before it
took the next — so a required-sync write waited for one sync per synced record queued ahead of it. It now **group
commits**: an append starts a batch, the writer takes what is already queued behind it (at most 4 096 appends or about
4 MiB of keys and values, and never waiting for more), writes every frame in one write, syncs once if any member needs
it, and only then answers each member. **No acknowledgement changes meaning:** each is still sent after the sync that
covers its record; the on-disk bytes are the same frames, so every existing `wal.bin` replays and no setting is added.
What is different for a caller:
- **A failure is a batch's.** A failed write or sync fails every append in its batch — the complete frames before a
  tear included — counts each in `dropped_appends`, and poisons the writer, as one failed append did before. A
  required-sync write told `DurabilityNotEstablished` may therefore have a whole frame on disk that a restart replays,
  now also when a *later* record in its batch tore (`kv_set_requiring_sync`'s doc).
- **An `Async`/`Os` append awaiting its write** (`set_with_receipt`, `append_acked`) whose batch also holds a
  required-sync record is answered after that batch's sync: later, never weaker.
- **A `sync()` that ends a batch** is answered by that batch's one sync.
- **A failed `sync()` now poisons the writer.** It used to return `Err` and carry on. After an `fsync` error a later
  `fsync` can succeed without the data reaching the disk, so a later replica-sync answer could claim `Persisted`
  wrongly. Now every later `sync()` and append is refused until a snapshot repairs the file (the writer tries one at
  once, then on every snapshot it is asked for or its timer brings), and `/health` shows
  `persistence.wal_refusing_appends`. The sync now goes through the replay seam, as the append's sync did.
- **`gossip_wal_append_failures_total` still counts appends**: a failed batch adds every member, each an append with
  no WAL record, so the total is what the one-at-a-time writer's failed append and refusals behind it summed to; a
  failed `sync()` with no append in its batch counts one. New counters: `gossip_wal_syncs_total`,
  `gossip_wal_batches_total`, `gossip_wal_batch_appends_total`.
- **The byte cap is exact this way:** it counts each record's key and value only (not the frame's length prefix, the
  codec's fields or a cipher's expansion), and the record that reaches 4 MiB is included — so a batch is under 4 MiB of
  keys and values plus one whole record, and a record over the cap is a batch of one.

The inbound reader under `flush` still awaits a sync for each record it receives; that is O11's PR 2 (*changed by §207: it queues the record and does not wait*).

**What you do.** Nothing to change. A dashboard that alerted on `gossip_wal_append_failures_total` still fires on its
first increase, and one that summed it with `gossip_wal_appends_refused_total` as "appends with no WAL record" still
reads the same total (the members of a failed batch are in the first, where the appends refused behind a failed one
were in the second). Operators who saw a transient `fsync` error once and the node carry on will now see the node refuse
appends until a snapshot succeeds: that is the point — check the disk.

*Check:* `curl -s $NODE/metrics | grep -E 'gossip_wal_(syncs|batches|batch_appends)_total'` — under load,
`batch_appends_total / batches_total` above 1 is group commit at work. Under `sync_mode = "flush"`, `syncs_total` well
below the appends is the saving; under the default `async`/`os` appends that do not require a sync never synced, so
compare `syncs_total` with the required-sync writes (a mint's two records, a revoke, a grant's records) instead.

## 171. `doctor` names the layer that set a field, not the layer whose value differs (2.41.0, engineering review ER46)

`mycelium doctor`'s effective configuration named each field's source by comparing values: a field whose value
differed between the environment layer and the file layer was `env`, between the file and the defaults `file`, else
`default`. So a field the file writes at its default value read `default`, and a `GOSSIP_*` override equal to the file's
value (or to the default) read `file` (or `default`) — the line `diagnostics.md` promised ("a value that came from an
environment override is seen as such") was false exactly when it mattered, an override that changes nothing yet. Now the
source is read from presence: the file's own keys (`doctor::file_keys`, flattened as the JSON form is) and the fields of
every `GOSSIP_*` variable that is set (`GossipConfig::ENV_OVERRIDES`, the table of every variable `apply_env_overrides`
reads, held equal to it by a test). A set variable is `env` whatever its value; a key the file writes is `file`; a value
that differs is still attributed as before, so no layer is hidden. `doctor::effective_fields`, which takes only the three
layers, is unchanged and says it cannot see presence; `effective_fields_present` takes a `Presence`.

- ***Check:*** `GOSSIP_BIND_ADDRESS=127.0.0.1 mycelium doctor --format json | jq '.effective[] | select(.key=="bind_address").source'`
  prints `"env"`.
- **Code:** `src/doctor.rs` (`Presence`, `file_keys`, `effective_fields_present`), `mycelium-core/src/config.rs`
  (`GossipConfig::ENV_OVERRIDES`). Tests: `a_field_the_file_sets_to_its_default_value_is_the_files`,
  `the_source_is_the_layer_that_set_the_field_not_a_value_comparison`, `env_overrides_table_names_every_variable_read`,
  and `doctor_names_the_layer_that_set_a_field_even_at_the_same_value` in `tests/cli_json.rs`.

## 172. An option that takes a value and has none is a usage error (2.41.0, engineering review ER47)

The hand-rolled parsers in `src/main.rs`, `mycelium-artifact`, `mycelium-stem` and `skillrunner` took an option's value
with `next()`, and several dropped a missing one silently: `mycelium wire-check <dir> --library` checked without the
library, `--schemas` without the schemas, `--revision` without the revision and `--format` refused with the wrong
words; `mycelium explain <file> --target` explained every target and `--catalogue` ran without the catalogue;
`mycelium-artifact verify <lib> --descriptions` verified without the descriptions; `rules --format` printed Markdown.
Others refused on the generic usage line. Now one rule holds in every parser: an option that takes a value and has none —
it is the last argument, or the next argument is itself an option (begins with `--`, or is `-` and one ASCII letter,
such as `-c` or `-h`; a negative number and a lone `-` are values) — is refused, exit 2, with `<option> needs a value`
on stderr and nothing on stdout; `skillrunner --skill` included (it exited 1 on its usage line). The node's own options (`-c`, `-p`, `--host`, `-r`) are
refused by `main`'s error, exit 1, as before but by name. A bearer token (`--token` in `declare` and `dev consent`) may
begin with `--`, so only a missing one is refused. With it (R26): `--help` on `mycelium tls`, on each `tls` subcommand
and on `mycelium dev` prints the usage and exits 0; it exited 2. **Found building it:** `mycelium-artifact verify` of a
library with no manifest — a mistyped directory, or a store URL (`file://`, `s3://`, `gs://`) whose prefix holds none —
printed `verified 0 manifest line(s): ok`, exit 0 (the directory form also created the directory); `list` printed
nothing, exit 0. Both are now refused, exit 2 (`<library>: no manifest here — not a library`), and create nothing.

- ***Check:*** `mycelium wire-check units/ --library; echo $?` prints `wire-check: --library needs a value` and `2`.
- **Code:** `src/main.rs` (`option_value`, `secret_value`, every subcommand's parser), `mycelium-wasm-host/src/bin/mycelium-artifact.rs`
  (`option_value`), `mycelium-wasm-host/src/bin/mycelium-stem.rs`, `src/bin/skillrunner/main.rs` (`skill_arg`). Tests:
  `tests/cli_options.rs`, `mycelium-wasm-host/tests/cli_option_values.rs`, `skill_without_its_value_is_refused_by_name`;
  `skillrunner_refuses_skill_without_its_value_with_exit_2`, `a_negative_number_is_a_value_not_a_missing_one`;
  the verify and list siblings: `mycelium-wasm-host/src/tools.rs` (`verify`, `list`),
  `mycelium-wasm-host/src/object_store_source.rs` (`verify_store`, `list_store`),
  `list_of_a_path_with_no_manifest_is_refused`, `object_store_source_verify_and_list_refuse_a_store_with_no_manifest`,
  `verify_of_a_path_with_no_manifest_is_refused_and_creates_nothing`.

## 173. `wire-check`'s DOT node ids name their kind, and `mycelium rules` links only to rules it holds (2.41.0, engineering review ER47)

`wire-check --format dot` named a unit's node by its bare name, a group's `"group <name>"`, an artifact's
`"artifact <hex>"`, a lane's `"lane <name>"`, and every requirement that could not bind pointed at one `"∅"` node — so a
unit named `lane plans` was the lane `plans`, and two unbound requirements looked like one. It escaped only `"`, so a name
ending in a backslash closed its string early. Node ids are now `"unit:<name>"`, `"group:<name>"`, `"artifact:<hex>"`,
`"lane:<name>"` and one `"unbound:<requirer>/<ns>/<name>"` per unbound requirement (labelled `∅`); labels show the
names; `\`, `"` and line ends are escaped. `mycelium rules` prints the catalogue this binary registers, whose relations
can name a rule the stem host registers: the Markdown linked those to anchors the page does not have. A relation to a rule
the catalogue holds is linked as before; any other is named, `` `id` (registered by another crate) ``. The checked-in
whole-fleet catalogue holds every rule it names, so it is unchanged.

- ***Check:*** `mycelium wire-check units/ --format dot | grep -c '"unit:'` counts the units.
- **Code:** `src/wire_check.rs` (`Report::render_dot`), `mycelium-core/src/rule.rs` (`Catalogue::to_markdown`). Tests:
  `the_dot_export_keeps_every_node_apart_and_every_string_quoted`, `a_partial_catalogue_links_only_to_the_rules_it_holds`.

## 174. `skillrunner`: an omitted `max_concurrent` is no limit; 0 and a value past the limit are refused at load (2.41.0, engineering review ER48)

`skillrunner` built its concurrency limit as `Semaphore::new(max_concurrent.unwrap_or(usize::MAX))`. tokio refuses more
than `Semaphore::MAX_PERMITS` permits by panicking, so a manifest without `max_concurrent` — the guide's own minimal
example — panicked when the invocation loop started, after the skill had been advertised: callers resolved a skill that
answered nothing until its advertisement aged out (about three refresh intervals, 180 s at the default `ttl_secs`).
Now an omitted `max_concurrent` is **no limit**, held without a semaphore; `max_concurrent = 0` (a skill that refuses
every call) and a value above `MAX_PERMITS` are refused when the manifest loads, naming
`capability.policy.max_concurrent`, before the node starts; and the limit is built before the skill is advertised.

- ***Check:*** a manifest with `max_concurrent = 0` exits 1 with `capability.policy.max_concurrent must be at least 1`.
- **Code:** `src/bin/skillrunner/config.rs` (`SkillFile::validate`), `src/bin/skillrunner/runner.rs` (`Limit`),
  `src/bin/skillrunner/main.rs`. Tests: `validate_refuses_a_max_concurrent_of_zero_or_past_the_limit`,
  `an_omitted_max_concurrent_is_no_limit_and_does_not_panic`.

## 175. A write the node's own store refuses is answered `store_full`, and is neither appended nor gossiped (2.41.0, engineering review ER43)

**What changed.** A node with `max_store_entries` set refuses a new live key once its live-entry count is at the cap
(`LocalApplication::Refused`). The write paths did not act on that refusal: the receipt path
(`kv_set_with_receipt` — `KvHandle::set_with_receipt`, `retry_with_receipt`, `commit_prepared`) appended the record
to the WAL, gossiped it and answered `Ok` with `application: Refused` beside a local-sync rung (`on_disk` under
`flush`); the required-sync path (`set_requiring_sync`, `commit_prepared_requiring_sync`) fsynced the record before
the store refused it and answered `Ok` the same way; `set`, `set_async` and the gateway's KV routes appended and
gossiped and answered as written. So a receipt could say `on_disk` for a value the node does not hold, a peer held a
value its origin refused, and a restart replayed it. `POST /gateway/kv` never read `application` and answered
`{"ok": true}`, so both SDKs reported success.

Now a write this node's store refuses is **not handed to the WAL and not gossiped**, and is answered by name:
- **Rust:** the receipt and required-sync verbs return `Err(ReceiptError::StoreFull { key, cap })` (a new variant;
  `ReceiptError` is `#[non_exhaustive]`). The required-sync path **holds a live-entry slot** from before its WAL sync
  until its apply (`store::reserve_slot`), so a write the cap refuses is refused before the WAL is touched and the
  record it synced is the one applied: no other write can take the slot meanwhile, and that other write is the one
  refused (`StoreFull`, never appended). Every new-key apply takes its slot the same way, by one atomic counter
  (`KvStore::reserved_slots`, a new public field of `KvStore`, the struct inside `KvState`: a `KvStore { … }` literal
  no longer compiles until it adds the field). **The cap can be exceeded** by at most the number of required-sync
  overwrites in flight whose key is deleted between their reservation and their apply (each applies as a new key into
  its own slot), plus, on the per-apply path, one for each concurrent overwrite whose key is deleted between its
  overwrite check and its insert. And for the moment between an apply's `live_count` increment and its slot's release
  the entry counts twice, so a concurrent new key can be refused one early — erring only toward refusing. `set`, `set_async`,
  `ops::kv_set_reporting` and `kv_write_local` apply nothing, append nothing and send nothing; `set`/`set_async` answer `false`.
- **A record a peer sends** that this node's cap refuses is not appended to this node's WAL (it was: the inbound path
  appended whatever it received, and a restart applied it). The WAL holds what the store applied, so **a value answered
  `StoreFull`, and a peer's record refused here, is on no WAL of this node**, and this node's disk does not bring it
  back (a peer holding it can, by anti-entropy).
- **Replay applies no cap** (`store::apply_and_notify_uncapped`, review round 2). An apply and its WAL append are not
  atomic across tasks: a tombstone could free a slot, a new key take it and be acknowledged `on_disk`, and the
  tombstone's record land later on the WAL — replay under the cap, in WAL order, then refused the acknowledged key.
  Replay now restores what the store applied: **a write acknowledged `on_disk` is held after a crash unless a later
  write replaced it**, whatever the WAL's order (LWW per key commutes; the snapshot's WAL-tail merge never applied the
  cap). Two consequences: (i) a value one of the substrate's own writers (below) appended though the store refused it
  now loads at restart — its peers hold it anyway; (ii) a `max_store_entries` lowered between runs is loaded over
  rather than enforced by dropping entries at random — new keys are refused until the store falls below it.
- **An MCP tool's registration** (`HeldKey::register_written`) the cap refuses registers nothing: no append, no
  gossip, `store_full` logged, and `holds()` false (it reported a registration no key carried).
- **Gateway:** `POST /gateway/kv` and `POST /gateway/kv/quorum` (both `min_acks: 0` and above) answer
  **`507 store_full`** with `{"ok": false, "error": "store_full", "application": "refused", "operation_id", "detail"}`
  — no `local_durability`, since nothing reached the WAL. A success now carries `"application"` (`applied`,
  `already_current` or `superseded`) beside `local_durability`: additive. `govern/topology-override` and the prompt
  `PUT` answer the same `507` (with no `operation_id`: they make none; the quorum route's `min_acks: 0` path neither),
  and their 200s and both quorum answers carry `application` too. The WASM host's catalogue publish answers
  `507 store_full` where it answered `503 not written`.
- **The grant door and the call issuer** (`grants.rs` `write_record`/`write_record_durable`,
  `call_issuer::write_durable`) read the receipt's `Ok` as written, so at the cap a grant, a refusal, a revoke or a
  call's checkpoint was answered as recorded with nothing at its key. They now fail: the grant routes (request, issue, refuse, revoke) answer `507 store_full` where a WAL failure is
  `503 not_durable`, and the request stays pending; a mint is refused before its call is sent, answered **`store_full`**
  (MCP and A2A JSON-RPC `-32027`, a raw route `507`; it was `call_mandate_not_durable`, `-32025`, as though the disk
  had failed — `GatewayDispatchError::StoreFull` is new, the enum `#[non_exhaustive]`); a call revoke is refused as for a
  WAL failure (`RevokeRefusal::NotDurable`, its message naming `store_full`); and a checkpoint re-assertion the store
  refuses is neither answered as written nor counted on `reasserted`.
- **An agent's grant request** the store refuses fails at once, `GrantNotPresented` naming `store_full`, rather than
  waiting out its window for a request no supervisor could see.
- **A grant's use marker** (CR2) is unchanged in effect: a refused marker is still answered `grant_use_not_stored`
  and the use stands in the door's journal; the record is no longer on the WAL or with a peer.

Tombstones and overwrites of a key already live are never refused, as before. The fire-and-forget writers that keep
no receipt — the substrate's own records (mailbox, overlay, capability, opacity, consensus and emergent-group writes,
and the quorum evidence a signal's arrival writes, `sys/quorum/…`) — still append and gossip a value the store refused;
they answer nothing about it (engineering review ER43, *not built*).

**What you do.** On a node with `max_store_entries`, treat `507 store_full` (SDK: an HTTP error with that body;
Rust: `ReceiptError::StoreFull`) as *not written here*: free room or write through another node. Nothing to change
on a node without the cap — the default — where no write is refused.

*Check:* on a capped node at its cap, `curl -s -XPOST $NODE/gateway/kv -d '{"key":"app/x","value_b64":""}' -H
'content-type: application/json' -w '%{http_code}'` answers `507` with `"error":"store_full"`; below the cap a `200`
body carries `"application":"applied"`.

## 176. A scatter with a bad or no address is refused whole, `400 invalid_targets` (2.41.0, engineering review ER44)

**What changed.** `POST /gateway/scatter` parsed `targets` with a filter that dropped every entry that was not a node
address (`host:port` string). With only bad entries nothing was sent, yet the door of a companion kind (a raw take or
claim) recorded the act `unknown`, and the caller got `504 insufficient replies` — which no retry could fix. With one
good entry among bad ones the scatter ran against a list the caller did not send. Now any entry that is not a node
address, or an empty list, is answered **`400 invalid_targets`** with `invalid` naming each bad entry by position
and value, before the door decides or anything is sent. A `min_ok` above the number of targets — as many replies as
can never come — is **`400 min_ok_unreachable`**, as early. The Rust `scatter_gather` takes typed `NodeId`s and is
unchanged.

**What you do.** Send only node addresses, at least one, and a `min_ok` no larger than the list.

*Check:* `curl -s -XPOST $NODE/gateway/scatter -d '{"targets":["nope"],"method":"m"}' -H 'content-type:
application/json'` answers `400` with `"error":"invalid_targets"`.

## 177. A replayed ticker keeps tokio's deadlines (2.41.0, engineering review ER45)

**What changed.** Under feature `sim`, a ticker replayed on the scheduler seam's paused clock
(`sim_seam::interval_ms` after `pause_clock_for_replay`) anchored its schedule at its first poll and moved every
deadline one period on, whatever its missed-tick behaviour. `tokio::time::Interval`, which the recording ran,
anchors at the ticker's creation and, after a late tick, moves the deadline by the behaviour: `Burst` the grid,
`Delay` one period from the late tick, `Skip` the next grid point after it. 22 of the 23 production tickers use `Skip`
or `Delay`, so their ticks replayed at times the recording never had — the order of decisions held. The replay now
applies tokio's rule, its 5 ms tolerance included. Recordings are unchanged (the recorded request is the nominal
wait, as before); no checked-in corpus moved.

**What you do.** Nothing. Off in every shipped build.

## 178. A node's own RPC request waits for room toward its target, or is answered `not_sent` (2.41.0, #864)

**What changes.** A node's own RPC request — `rpc_call`, `rpc_call_with_mandate`, and every gateway door's dispatch
(`/mcp`, `/a2a`, `/gateway/rpc`, `/gateway/llm/call`, the overlay) — was an Individual signal handed to a gossip shard,
whose hand-off to the target's writer **dropped it when that writer's queue was full**, silently: the caller waited out
its whole timeout and was told `Timeout`, *unknown*, about a request that had never left the node. A gateway whose own
gossip floods its writer to a provider — thousands of mints committed in one group — lost client calls this way
(#864). Now the request goes to the target's data writer **directly, waiting for room**, for at most the call's own
timeout; only the caller's task waits. With no live writer to the target holding a connected socket (a target reached by
relays, a first contact, a writer in its reconnect backoff) it goes through a shard as before.

**What you see.**
- **`RpcError::NotSent`**, new: no queue toward the target took the request before the timeout. Nothing left the node,
  so nothing ran at the target — a negative, safe to retry. Given at the timeout, where `Timeout` was.
- **At the gateway's doors, `not_sent`**: JSON-RPC **`-32028`** at `/mcp` and `/a2a` (an A2A stream's failed event
  names it); HTTP **`503`** `{"error": "not_sent"}` at the raw routes — except the reliable-emit route,
  which answers `{"ack": "timeout"}` (unacknowledged, never a false negative), as `emit_reliable` reads it in process.
  At `/mcp` and `/a2a` a grant's use the door claimed is given back, as
  for the gateway's other refusals before sending; a minted call's `call:` term is revoked on disk, as for
  `cancelled_before_sent`; the evidence records execution `none`.
- **`Timeout` is unchanged**: a request handed on and unanswered may have run — unknown, never a negative.
- **A call behind a full writer is slower, not lost**: it waits behind the frames already queued — when the gateway has
  a connected writer to the provider. Without one (relays, a first contact, a writer in its backoff) the request goes
  through a shard, whose hand-off can still drop it; `bulk_call`'s ticket is still sent that way. The LLM doors give
  back a grant's use on this refusal too since §181.
- **`GET /stats` `rpc_requests`**: `direct`, `room_waits`, `via_shard`, `via_shard_unconnected`, `not_sent`.

**Will the compiler tell me?** No — `RpcError` is `#[non_exhaustive]`, so a `_` arm takes `NotSent`; `emit_reliable`
reads it as `Timeout` (unacknowledged). A client that branches on JSON-RPC codes sees `-32028`.

- ***Check:*** under a gateway's mint flood, `GET /stats` `rpc_requests.room_waits` rises and `not_sent` stays 0; a
  client call is answered, never left to time out for a request the gateway dropped.
- **Code:** `mycelium-core/src/ops.rs` (`emit_request`), `mycelium-core/src/outbound.rs` (`send_counted_until`),
  `src/agent/rpc.rs` (`call_framed`, `RequestSends`), `src/agent/gateway_caller.rs` (`GatewayDispatchError::NotSent`),
  `src/agent/http/authz.rs`. Tests: `src/request_room_tests.rs`, `src/agent/call_not_sent_tests.rs`. Design:
  [`gateway-own-flood.md`](../design/gateway-own-flood.md).

## 179. A dropped stem ends its re-probe, `[[serve]]` and peer-serve tasks; an aborted re-probe round starts no queued probe (2.41.0, engineering review ER5, PR 2)

**Before.** `Stem::stop()` aborted the stem's `[[activation]]` re-probe task, its `[[serve]]` task and the mesh path's
peer-serve task, but a dropped `Stem` aborted only the ticker: the three `JoinHandle`s were dropped, which detaches a
tokio task, so the re-probes kept running, the `[[serve]]` skills stayed registered, and the stem's stage kept answering
`artifact.fetch` until the agent shut down. And a re-probe round spawned each entry's task as a detached `JoinHandle`,
so aborting the round left the probes still waiting for one of its eight slots to start once a slot freed.

**Now.** The three tasks are held by a guard that aborts its task when dropped, so a drop and `stop()` end them alike
(the `[[serve]]` task's abort retracts its skills). A re-probe round owns its entries' tasks as a `JoinSet`: aborting
the round closes its slots and aborts every task, and a queued probe never starts. `serve_artifacts`'s return type is unchanged; its doc now
says *abort the handle to stop serving; dropping it detaches*.

**What did not change.** A probe already running when its round is aborted is not killed — it is on the blocking pool
and ends at its own timeout (30 s, twice when its confinement profile changes under it); until then it can write its
`prov.probe` record and keeps its activation's egress proxy listening. A peer-serve request in flight at the drop is
not answered (`DeliveryUnknown` at the caller), as at `stop()`. No API, KV key, wire,
unit-file or trace-reason change.

- ***Check:*** an embedder that dropped a `Stem` and kept using its `[[serve]]` skills or its stage as a peer source
  should keep the `Stem` alive instead.
- **Code:** `mycelium-wasm-host/src/task.rs` (`AbortOnDrop`, moved from `activation_egress.rs`), `stem.rs` (the three
  fields, `stop`), `activation.rs` (`reprobe_round`), `mesh_source.rs` (`serve_artifacts`' doc). Tests:
  `a_dropped_stem_stops_its_reprobe_serve_and_peer_serve_tasks` (`stem.rs`),
  `queued_reprobes_do_not_start_after_the_round_is_aborted` (`activation.rs`).

## 180. A cancel-forward is signed once and re-sent on a back-off; a provider answers an exact repeat from its own answer (2.41.0, identity-and-lifecycle §9 O14)

**What changes.** Under a storm of cancels at a slow provider, a gateway's re-sends (every 500 ms while the receipt
waited) were about 4× the requests and overflowed the provider's 256-deep `sys.call-cancel.v1` subscriber channel
(§9 O14, found by #838's CI). The maintainer's decision of 2026-11-30: each agent governs only its own behaviour.
- **The gateway paces its own re-sends.** The gap is 500 ms, then twice the last, to 30 s: attempts leave at 0, 0.5, 1.5,
  3.5, 7.5 … s. **Three attempts now leave inside *F* = 2 s, not four**, and four while the receipt waits (5 s), not
  ten. `MAX_CANCEL_FORWARD_ATTEMPTS` is **16, not 24** — the sixteenth still leaves about 301.5 s after the first, past
  the default 300 s window. It does not stop re-sending on a belief about the provider.
- **The gateway signs a forward's envelope once** and re-sends those bytes (only the correlation nonce is new), signing
  afresh at 270 s (`CANCEL_FORWARD_RESIGN_AFTER_MS`: one 30 s cap gap inside the provider's 300 s freshness bound).
- **The provider answers an exact repeat from its own answer.** Before its receive boundary, the cancel kind's receiver
  looks the frame's SHA-256 up among frames it has verified (signed) and still holds; a match is answered what it
  already answered — or joins the answer in progress — by the shared path, to the envelope's own `via` only, with no
  signature check and no new work. A frame from another sender, or a removed member, is dropped unanswered, and no
  correlation nonce is answered twice (at most 32 per frame). Only a frame the cancel's own check accepted is
  remembered; a lead whose answer never comes abandons its entry, and the next copy is processed afresh. A repeat is
  answered the first answer even if the provider's state has since moved on. The set holds at most 16 384 frames, each
  forgotten when the replay window would refuse it as stale; **at the cap** the provider behaves as an older provider
  does (below): a lost answer becomes `DeliveryUnknown`, which stays safe because the KV carries the revocation.

**What you see.**
- `GET /stats` `call_cancel_forwards` gains `resigned` (gateway) and `provider_exact_repeats`,
  `provider_exact_repeats_unanswered`, `provider_exact_repeats_not_held`, `provider_exact_repeats_promoted` (provider); the metric
  `mycelium_provider_call_cancel_exact_repeats_total{outcome}`.
- Fewer `retries` per forward, and a provider's `handler_drops` lower under a cancel storm. The lookup runs **after**
  the 256-deep channel — it drains it faster, it does not widen it.
- A re-send that met the provider's answer in progress is now counted `provider_exact_repeats` where it was counted
  `provider_joined`; `provider_joined` still counts a re-signed or separate forward of the same term.

**Mixed fleets.** A provider at an older release verifies every frame: a gateway's re-send of the same bytes reaches its
replay window and is dropped unanswered (counted `control_late_duplicates` there). Against such a provider a re-send
covers a lost send, not a lost answer: the receipt is then `DeliveryUnknown`, never a negative, and the KV carries the
revocation. Upgrade providers with or before their gateways. A gateway at an older release re-sends fresh envelopes,
which a new provider verifies as before.

**Will the compiler tell me?** No — behaviour only; the constants are crate-private.

- ***Check:*** after a cancel whose first answer was slow, a provider's `GET /stats` `call_cancel_forwards.provider_exact_repeats`
  rises, and `caller_envelopes_replayed` does not.
- **Code:** `src/agent/call_cancel.rs` (`retry_delay_ms`, `needs_resign`, `forward`, `serve`), `src/agent/exact_repeats.rs`,
  `src/agent/rpc.rs` (`RpcRequestRx::answers_exact_repeats`, `frame_own`, `rpc_call_framed_control`). Tests: the §9 O14
  section of `src/agent/call_cancel_tests.rs`; `the_resend_schedule_fits_bound_1_and_ends_past_the_default_window`.

## 181. A grant's use is given back at the LLM doors, the raw doors, the federation call and a companion's door when the gateway refused before sending (2.41.0)

**What changes.** A grant admits one call at each door, claimed in the door's preflight before the work runs. `/mcp`
and both A2A doors gave the use back when the gateway itself refused the call before sending — a failed exchange, an
envelope too large, a provider without the caller context, a minted term not durable, a full store, a cancel before
the send, `not_sent` — because nothing ran. The LLM doors (`/gateway/llm/call` and `/gateway/llm/stream`), the raw
doors that decide a registered door kind (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`)
and `/gateway/shard/emit`, the federated-call door (`/gateway/federation/call`) and a companion's door
(`gateway_preflight` then `gateway_record_execution`) claimed the use the same way and gave nothing back, so the retry under the same grant was
refused as used although nothing had run (pre-existing; §178 listed the LLM doors' release as not built). Now:

- **The LLM doors** release the use on the gateway's own refusal before sending — an `Err` from the dispatch, the same
  set `/mcp` honours, read by `release_grant_claim_after`. A reply is never read as a refusal here (the provider's
  answer, as at `/a2a`).
- **The federated call** releases it for a refusal `call_as` makes before any request can reach the partner: a bad
  principal, a plaintext endpoint under pins, a link not ready, an export not in a fresh catalogue, a full pool; and an
  egress refusal or a pin mismatch **only for an at-most-once call** — a repeatable call meets them after failing over
  from a gateway that went silent and may have run it (`refused_before_any_send`).
- **The raw doors** (a registered door kind's decision, `door::decide_raw`): `/gateway/rpc/call` and
  `/gateway/overlay/emit_reliable` release it on the gateway's own refusal before sending — the reliable emit too when
  it answers `not_sent` as `{"ack": "timeout"}` (unacknowledged, as before), since nothing was handed on; `/gateway/scatter` only when
  **every** target was refused before sending and none answered or timed out; `/gateway/shard/emit` when no provider
  was found to send to. The pre-send set is one exhaustive match, `GatewayDispatchError::refused_before_sending`.
  The reliable emit decides two doors when rules select both (its own, then the kind's): when the kind's door refuses,
  the overlay's claim is given back and its record says nothing ran (before, the use was burnt on every attempt). A
  held-claim reuse (`Settling::reuse_claim`) admits a second decision on the first's claim only when both decide the
  same operation and resource; possession binds both, and the overlay and the kind decide different ones, so it does
  not fire on the overlay path.
- **The federated call's evidence and answer** follow the same rule: a repeatable call's egress refusal or pin mismatch
  is recorded `unknown` and answered `sent: true`, `delivery: "unknown"` (it was `none` / `sent: false`), because it may
  follow a failover from a gateway that went silent; at an at-most-once call, and at a connect, unchanged.
- **The in-memory claim** is dropped only when the signed release took: a second give-back for one permit no longer
  clears a later presentation's claim. `gateway_record_execution` is documented as once per preflight.
- **A companion's door** releases it in `GossipAgent::gateway_record_execution` when the dispatch is the gateway's own
  refusal before sending.
- **Unchanged:** a timeout (`delivery unknown`), any reply, and the partner's refusal leave the use spent. The give-back
  is honoured at the door that claimed it only, as before: the retry must come back to the same gateway node. A
  scatter that reached any target leaves the use spent. A raw call of a kind no door registered runs no preflight and
  claims nothing. **Not built:** one grant covering both doors' operations — when rules require a grant at both the
  overlay's door and the kind's, the reliable emit still cannot run. **Not built:** a companion's take or claim door that refuses before the work (`TupleError::NoProvider`,
  backpressure) gives nothing back — the `DoorPass` give-back helpers are `pub(crate)`.

**Will the compiler tell me?** No — no public signature changes. A client that treated a refusal before sending at these
doors as having spent its grant can now retry under it, once, at the same gateway. A federation client reading `sent`
after a repeatable call's egress or pin refusal now reads `true` and `delivery: "unknown"` — both SDKs raise their
delivery-unknown type for it.

- ***Check:*** present a single-use grant at `/gateway/llm/call` while the prompt skill's only provider has no
  caller-context marker at this gateway: the answer names `provider_without_caller_context`; once the provider is
  reachable, the same grant runs once, and a third call is refused `policy`.
- **Code:** `src/agent/http/llm_bridge.rs` (`gw_llm_call`, `llm_stream_event`), `src/agent/http/federation_routes.rs`
  (`refused_before_any_send`, `gw_federation_call`), `src/agent/http/authz.rs` (`gateway_record_execution`,
  `release_grant_claim_after`), `src/agent/http/mesh.rs` (`gw_rpc_call`, `gw_scatter`, `gw_shard_emit`),
  `src/agent/http/overlay.rs` (`gw_overlay_emit_reliable`), `src/agent/door.rs` (`DoorPass::give_back_*`),
  `src/agent/gateway_caller.rs` (`GatewayDispatchError::refused_before_sending`). Tests:
  `llm_doors_give_a_grant_back_when_the_gateway_refused_before_sending` (`src/agent/llm_door_tests.rs`),
  `raw_doors_give_a_grant_back_when_the_gateway_refused_before_sending`,
  `a_timeout_leaves_the_grant_spent_at_the_raw_doors`,
  `the_overlays_two_doors_give_back_a_claim_the_kind_door_refused_after` (`src/lib_tests.rs`),
  `a_second_give_back_for_one_permit_does_not_clear_a_newer_claim`,
  `a_second_decision_of_one_call_reuses_the_first_ones_grant_claim` (`src/agent/client_grant_tests.rs`),
  `federation_a_grant_is_given_back_when_the_gateway_refused_before_sending` (`src/lib_tests.rs`),
  `a_companion_door_gives_a_grant_back_when_the_gateway_refused_before_sending` and
  `a_grant_is_given_back_when_the_gateway_refused_before_sending` (`src/agent/client_grant_tests.rs`).

## 182. Every consensus message a node loses is counted; `SystemStats` gains five fields and `gossip_signals_rejected_total` counts load-shed signals (2.41.0, #873)

**What changes.** Nothing a node decides: no shed, relay or queue decision reads the new counts. What is counted:
- **`SystemStats`** gains `signals_shed_inbound`, `signals_shed_local`, `signal_forwards_dropped`,
  `signal_emits_unqueued` and `consensus_signal_drops` (each consensus kind's losses by door, as
  `mycelium_core::signal::WatchedSignalDrops`, read with `at(door)`).
- **`GET /stats`** gains the same, plus `signal_handler_drops` (until now on `SystemStats` only) and
  `consensus_messages_refused` (`{unverified, abstained}`).
- **`gossip_signals_rejected_total` now rises on every load-shed** of a Cluster-, Group- or Groups-scope signal, at
  the receiver and in an emitter's own delivery. Its description always said "admission scope / load shedding", but
  until now only a suppressed kind reached it, so it read near 0. The Grafana panel `dashboards/mycelium-grafana.json`
  (`rate(gossip_signals_rejected_total[1m])`) and any rate alert on it will read higher under load, with no change in
  what the node does (as with §22's timeout reasons).

**Will the compiler tell me?** **Yes**, for a `SystemStats` built by struct expression (it is not
`#[non_exhaustive]`; as in §25, §28, §32 and §126) — add the five fields. The new Layer II types are
`#[non_exhaustive]`: `SignalDropDoor` (match it with a `_` arm; `SignalDropDoor::ALL` is a slice) and
`WatchedSignalDrops` (its per-door figures are private; read them with `at`), so a door added later is not a breaking
change. `SignalHandlers::{watch_drops, count_drop, drops_at, watched_drops}` are additive.

- ***Check:*** `GET /stats` has `consensus_signal_drops` with the four `consensus.*` kinds; re-baseline any alert on
  `gossip_signals_rejected_total` against a loaded node.
- **Code:** `mycelium-core/src/signal.rs` (`SignalDrops`), `mycelium-core/src/connection.rs` (`relay_signal`, the
  receiver's shed), `mycelium-core/src/ops.rs` (every emitter), `src/consensus.rs` (`ConsensusRefused`),
  `src/agent/http/node.rs`. Tests: `src/consensus_drop_tests.rs`.

## 183. Consensus messages are never shed under load (2.41.0, stacked on #873)

**What changes.** Under load a node admits a Cluster-, Group- or Groups-scope signal with probability
`1 − max(kind fill, shard fill)` — at its receiver, and in its own delivery of what it emits — and sheds the rest
before any subscriber sees them. The four consensus kinds (`consensus.propose`, `consensus.vote`, `consensus.commit`,
`consensus.nack`; `signal_kind::CONSENSUS_KINDS`) are now **exempt from that shed**, as the boundary transitions already
were from the emitter's. Exactly those four: a kind that merely starts `consensus.` is shed as before.

**Why.** An electorate is fixed: shedding its prepare, proposal or vote moves no work to another node, it costs the
proposer the ballot — nothing re-sends the message inside it, and the next ballot follows the phase timeout — which is
more load, not less. With #873's counters the carrier tests' flake was inferred to be a ballot-2 proposal shed by its
acceptor (N2 promised and accepted nothing; its `consensus.propose` `shed_inbound = 1`). On defaults an overloaded
acceptor now fills its listener queue (512 proposals, 256 commits) and drops there, counted `handler_full`.
`abstain_when_opaque` is not a general way out: it is opt-in (`ConsensusConfig::abstain_when_opaque`, off by
default), it reads only this node's own `sys/load` opacity marks — written while an opacity governor or a requirement
watcher runs — and it is silent to the proposer, which learns nothing until its phase times out (only the local
`/stats` `consensus_messages_refused.abstained` rises).

**What you see.**
- `GET /stats` `consensus_signal_drops.*.shed_inbound` and `shed_local` are structurally 0 from here on (consensus
  kinds are never shed); `signals_shed_inbound` and `signals_shed_local` still count every other kind.
- **A full channel still drops a consensus message**, counted by #873's doors (`handler_full`, `forward_full`,
  `outbound_unqueued`). The listener's queues are 512 (proposals) and 256 (commits).
- Under a flood of consensus-kind signals a node no longer sheds part of it; the listener's channel fills and the rest
  is dropped there, counted. An admitted member could already send consensus kinds Individual-scoped, which were never
  shed, so this opens nothing new.

**Will the compiler tell me?** No — nothing in the API changes. `mycelium_core::signal::never_shed` and
`signal_kind::CONSENSUS_KINDS` are new and additive.

- ***Check:*** under load, `GET /stats` `consensus_signal_drops` shows no `shed_inbound` or `shed_local` for any consensus
  kind.
- **Code:** `mycelium-core/src/signal.rs` (`never_shed`), `mycelium-core/src/connection.rs` (the receiver's admission),
  `mycelium-core/src/ops.rs` (`deliver_locally`). Tests: `src/consensus_drop_tests.rs`.

## 184. A peer writer counts every frame it accepted and did not write, by what is known of it (2.41.0, #867's enumeration)

**What changes.** A peer data writer (`run_peer_writer`, and the control lane, which runs it) used to release some
frames it had accepted without counting them anywhere. Each is now counted, by what is known of its fate — an ack
names its rung, and a timeout is unknown, never a negative:
- **Never left → `dropped_frames`** (and the writer entry's `dropped`, and `gossip_frames_dropped_total`): a frame
  held through a failed connect or a connect timeout; the queue, and a frame in hand before any write, when the
  writer is evicted (SWIM, de-pin, shuffle, reconcile, staleness, C5 removal), shut down, idles out in the instant a
  frame was accepted, or loses its spawn race. Those lost as it stops are also in the new **`frames_dropped_on_evict`**.
- **May have arrived → the new `frames_fate_unknown`** (`SystemStats`, `GET /stats`, `WriterEntry::fate_unknown`,
  `gossip_frames_fate_unknown_total`): a batch whose write failed (an I/O error, `peer_write_stall_timeout_ms`) or
  was interrupted by an eviction or shutdown. **Not** in `dropped_frames`.
- A control lane counts all of these once, in its own `control_lane_dropped`, as its contract always said; its
  shutdown and eviction exits were uncounted before.
- **Behaviour:** a writer that is stopping closes its queue before it counts it, so a frame offered in that instant
  is refused (`Closed`) rather than accepted and lost, and a claim (`get_or_spawn_writer`) no longer hands out an
  entry whose queue is closed — a sender's retry after `Closed` reaches a new writer. A claimer that loses its spawn
  race tells its task to stop instead of aborting it. Oversize frames now raise `gossip_frames_dropped_total` too.

**What you see.** `dropped_frames` rises where it did not: a first contact to a peer that is down (one frame per
refused connect, beside the backoff's), and a writer evicted with frames queued. `frames_fate_unknown` is new and
rises with `outbound_stalls` or a reset connection.

**Will the compiler tell me?** For the shapes, yes: `WriterTiming` gains `fate_unknown` and `dropped_on_evict`
(`from_config` sets both `None`; `counting_bounds(&TransportBounds)` sets them with `stalls`), `WriterEntry` gains
`fate_unknown`, `SystemStats` gains `frames_fate_unknown` and `frames_dropped_on_evict`, `TransportBounds` gains the
two counters, and `run_peer_writer` takes `peer_fate_unknown` after `peer_dropped` — an exhaustive struct literal or a
direct call breaks. For the counters' meaning, no: an alert on `dropped_frames` keeps compiling.

**Migration.** Read `frames_fate_unknown` beside `dropped_frames`: a frame of unknown fate may have been applied, so
do not retry on it as if it were dropped. Re-tune an alert on `dropped_frames` that was quiet only because a peer's
failed connects and evictions were uncounted.

- ***Check:*** `GET /stats` has `frames_fate_unknown` and `frames_dropped_on_evict`; stopping a peer under load raises
  `dropped_frames` (and `frames_dropped_on_evict` for the writer's queue), not silence.
- **Code:** `mycelium-core/src/writer.rs` (`run_peer_writer`, `claim_or_spawn`, `WriterEntry::takes_frames`),
  `mycelium-core/src/outbound.rs` (`CountedRx::close`), `mycelium-core/src/bounds.rs`. Tests: the `#867's
  enumeration` tests in `mycelium-core/src/writer.rs`, one per row.

## 185. The provisional OID features need `--cfg mycelium_unstable_provisional_oids`; a provisional OID no longer blocks a release by itself (2.41.0, #885)

**What changes.** The two test-only Cargo features `provisional-consent-grade` (identity-and-lifecycle I7) and
`provisional-ca-generation` (I2), on `mycelium` and on `mycelium-core`, let a build issue and read certificates under a
documentation-PEN placeholder OID. A build that enables either now fails to compile unless it also passes
`--cfg mycelium_unstable_provisional_oids`: mycelium-core holds a `compile_error!` that names the cfg and the reason.
Nothing else reads the cfg, and a build without either feature is unchanged.

The release rule moves with it (the maintainer's decision of 2026-12-04, narrowing decision (e) of 2026-11-15).
`scripts/check-release-blockers.sh --release` no longer fails because `CONSENT_GRADE_OID_IS_PROVISIONAL` or
`CA_GENERATION_OID_IS_PROVISIONAL` is `true`; it names each as a warning, and fails when a release build — the release
workflow's, `docker/Dockerfile.node`, a published crate's default features or its docs.rs build — enables either
feature, the cfg or `--all-features`, followed through the workspace's feature graph (with every `--build-arg` and
`[workspace.dependencies]`). In those files a line that names `cargo` or `cross`, or starts a command with a `$` expansion, is
itself a finding unless it is a plain `cargo build` the check reads in full (one `--features`; no `-F`, `--manifest-path`,
`cargo auditable`, `cross`, `cargo b`, `cargo +toolchain`, `$CARGO`, subshell, substitution, pipe, exec form, `${…:-…}`,
`eval` or `sh` beside it; cargo spliced with quotes or a backslash still counts), a YAML folded block scalar is refused,
as is a feature list from a repository variable. A build run through a program with another name (`make`, a script)
is not seen. That finding fails the script
without `--release` too, so CI is red on the pull request that adds one. `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN`
(I7-S) still blocks `--release` by itself: it is behind neither feature.

**Who is affected.** Only a build that turns on either feature — in this repository, the CI test and lint lines and
`make check`/`check-full`, all updated; downstream, a crate or test line that enabled them, which needs the cfg now. A
shipped binary, an example and a Docker image enable neither and are unchanged: each still refuses a consent
certificate or a `caGeneration` root by name.

**Will the compiler tell me?** Yes: the error names the feature and the cfg (`mycelium-core's feature
provisional-consent-grade needs --cfg mycelium_unstable_provisional_oids …`, or `provisional-ca-generation`). The
release rule is a script, not the compiler.

**Migration.** Where a build enables either feature, append the cfg to the flags it already has, never replacing them:
`RUSTFLAGS="$RUSTFLAGS --cfg mycelium_unstable_provisional_oids" RUSTDOCFLAGS="$RUSTDOCFLAGS --cfg
mycelium_unstable_provisional_oids" cargo test --features …,provisional-consent-grade,provisional-ca-generation`. Set
it for a whole CI job rather than one step if the job's other steps share its build: cargo keys artifacts by RUSTFLAGS,
so a per-step cfg builds the dependency graph twice. Do not enable either feature in anything you ship.

- ***Check:*** `cargo check -p mycelium-core --features provisional-consent-grade` fails naming the cfg, and passes with
  `RUSTFLAGS="--cfg mycelium_unstable_provisional_oids"`; `scripts/check-release-blockers.sh --release` on a tree
  whose release builds enable neither feature warns about the two OID constants and fails only on the I7-S constant.
- **Code:** `mycelium-core/src/lib.rs` (the two `compile_error!`s), `mycelium-core/Cargo.toml` (`[lints.rust]`
  check-cfg), `scripts/check-release-blockers.sh` (THE RELEASE BUILDS), `scripts/check-provisional-oid-cfg.sh`;
  `RELEASING.md` § 2 and § 8. Tests: `scripts/check-release-blockers.sh --self-test` (the planted release builds) and
  `scripts/check-provisional-oid-cfg.sh` (four builds), both in CI's Clippy job.

## 186. A grant decision is answered once at the node it is addressed to, from its own journal; a node without one fences its start (2.41.0, identity-and-lifecycle I7-S, PR 2)

**What changes.** The node a grant decision is addressed to (the gateway serving `POST /gateway/grants/{agent}/{request}`
and `…/revoke`) knew a request was answered only from `…/issued`, `…/refused` and `…/revoked` in the gossip KV, which
any member can tombstone. With one gone, the same signed body — any decider's, service or consent — was admitted again
while fresh (#813's review, F1, the replay half). Now it keeps **its own record of the answers it gave**:
- **With `[persistence]`**: a journal, `<base_path>/<node>/grants/decisions.journal` (stream `grant/decisions`,
  never gossiped), appended and fsynced before the answer's KV record, folded back at start. An issue or refusal of a
  request it answered is `409 already_answered` whatever the KV holds — refused, and counted when the KV no longer
  holds the answer. A revocation is never blocked by it: one whose `…/revoked` was removed is written again
  (`revocations_restated`), and a revocation is journaled best-effort — a journal that will not take it is counted
  (`revocation_journal_failures`) and the revocation's records are written all the same. An answer is held until the latest of its signature's
  admission span, the request's window and, for an issue or revocation, the grant's `valid_until`, capped at an hour (or the admission span, if longer).
  A journal that will not take an issue or refusal refuses it `503 not_durable`; an answer whose KV write then fails
  is withdrawn in this process, so the retry is admitted — and from the journal only when the write cannot have
  reached the disk.
- **Where it cannot vouch for an earlier process's answers** — no `[persistence]`, a journal created at this start (a
  gateway's **first** start under `[persistence]`, or a journal deleted with the WAL kept), or a journal entry that
  does not decode — it **fences its start**: every signed **issue** signed before the start plus `max_clock_drift_ms`
  (the drift bound ahead) is refused `409 decision_predates_start`. For up to `max_clock_drift_ms` after such a start
  (300 s at the default) the node admits no signed issue; the decider signs again after that. Refusals and
  revocations are not fenced, nor is a bearer's unsigned decision (no signature to replay).
- **An issue reads `…/checkpoint` only as this node's signature for that request's scope.** A copy of another grant's
  checkpoint, or a forgery, is read as absent and counted; before, a member's forged sequence ≥ 2 refused the issue
  `already_revoked` (#819's review).

**What you see.** A replay that was answered `200` is now `409 already_answered` / `already_revoked`, its detail saying
the node's own record holds the answer; `/stats` gains `grant_decision_memory` (`answered_off_record`, `before_start`,
`checkpoints_unverified`, `journal_undecoded`, `compactions_failed`, `revocations_restated`,
`revocation_journal_failures`, `remembers`, `held`) and the metric
`mycelium_grant_decision_memory_refusals_total{reason}`. A request whose answer was deleted is no longer answered
again at that node while the answer is held — a new request is.

**Will the compiler tell me?** No: wire v12 and the API are unchanged. The release check's constant
`mycelium_core::tls::CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is now `false`.

**Migration.** Nothing for an honest decider beyond re-signing a fenced issue. A gateway that answers signed decisions
should have `[persistence]`; without it, expect `decision_predates_start` for up to `max_clock_drift_ms` after each
start, and with it after the first start under this release (the journal does not exist yet). Do not delete
`grants/decisions.journal`. The replay corpus `tests/replay-corpus/y2-schedule-run/` was re-recorded (a start reads the
clock once more). Released
versions (v2.40.0, v2.40.1) admitted a service decider's replay; the CHANGELOG entry of this change says what an
operator does until upgrading.

- ***Check:*** `curl -s $GATEWAY/stats | jq .grant_decision_memory` — `remembers` is `true` on a gateway with
  `[persistence]`; `answered_off_record` rising is a member deleting answers (or a decider re-sending after its own
  cleanup); `before_start` rising after a restart of a gateway without `[persistence]` is the fence.
- **Code:** `src/agent/grant_spent.rs` (`SpentDecisions`), `src/agent/http/grants.rs` (`decide_grant`, `revoke_grant`,
  `checkpoint_seq_held`, `fence`), `src/agent/lifecycle.rs` (the fold at start). Tests:
  `a_decision_replayed_after_a_member_tombstones_its_answer_is_refused_and_counted`,
  `the_memory_survives_a_restart_and_the_start_fence_holds_where_it_cannot_remember`,
  `an_issue_reads_a_checkpoint_only_as_this_nodes_for_this_request`,
  `a_journal_deleted_with_the_wal_kept_remembers_nothing_and_the_fence_holds`,
  `an_answer_whose_durability_was_not_established_stays_on_the_journal_across_a_restart`,
  `a_revocation_the_journal_will_not_take_is_written_all_the_same`, `a_gateways_first_start_fences_signed_issues`
  (`src/agent/grant_spent_tests.rs`); `a_signature_at_the_edge_of_its_window_is_held_past_it_and_rechecked_under_the_claim`
  (`src/agent/http/grants.rs`);
  `the_memory_is_bounded_and_pruned_past_its_window`, `the_start_fence_stands_only_where_the_memory_cannot_remember`
  (`src/agent/grant_spent.rs`).

## 187. A hosted component that uses wide arithmetic is refused at compile (2.41.0, #896)

**What changes.** The WASM host moved from wasmtime 49.0.7 to 48.0.11, the 48 long-term-support line, for fourteen
advisories with no 49.x fix (CHANGELOG, 2.41.0 § Security). wasmtime 49 turned the wide-arithmetic proposal on by
default; 48 has it off. A component whose code uses it (`i64.add128`, `i64.sub128`, `i64.mul_wide_s`,
`i64.mul_wide_u`; in Rust, a guest built with `-C target-feature=+wide-arithmetic`) installed and ran on v2.40.1, and
now fails to compile.

**Why not turn it back on.** `Config::wasm_wide_arithmetic(true)` exists in 48, but there the proposal is at wasmtime's
Tier 2, and wasmtime treats only bugs in Tier 1 features as security vulnerabilities
(`docs/security-what-is-considered-a-security-vulnerability.md` at v48.0.11). The host runs components it did not
write, so it does not enable a feature that the line's security fixes do not cover. It returns when the host moves to
wasmtime 49 or later, where the proposal is Tier 1 and on by default (`docs/plans/rust-ecosystem-watch.md`, W4).

**What you see.** The install or `WasmHost::instantiate` fails with `WasmHostError::Instantiate`, whose message names
the proposal (`wide arithmetic support is not enabled`). Components that do not use it (no Rust target enables it by
default) are unaffected.

**Will the compiler tell me?** No: a behaviour change at install.

**Migration.** Rebuild the component without `+wide-arithmetic`.

- ***Check:*** `wasm-tools validate --features=-wide-arithmetic component.wasm` passes for a component the host will
  compile.
- **Code:** `mycelium-wasm-host/src/host.rs` (`WasmHost::build`). Test: `host::tests::the_engine_refuses_wide_arithmetic`.

*Lifted in 2.42.0 (2026-12-06):* the host moved to wasmtime 51, where the proposal is on by default and Tier 1 on
x86_64 (the aarch64 targets are Tier 2, as every proposal is there), the condition this entry named. A component that
uses it compiles again (§200); the test is now `host::tests::the_engine_accepts_wide_arithmetic`.

## 188. The entry figure counts live entries, and tombstones are counted beside it (2.42.0, engineering review 2026-11-26, §9, R27)

**What changes.** A node's *entry* figure was the store's slot count — live entries **and tombstones** — in four places,
and live entries only in a fifth (`SystemStats::store_entries`, since the 2026-07-15 audit). A node that had deleted
many keys read as holding them. Now every one counts **live entries**, and the tombstones held stand beside it:

- **`gossip_store_entries`** (gauge): live entries; new gauge **`gossip_store_tombstones`**. Both are set where an
  application changes the store and at the GC sweep.
- **`GET /stats`** `store_entries`: live entries; new key **`store_tombstones`**.
- **`SystemStats`**: `store_entries` unchanged (already live); new field **`store_tombstones`**.
- **The fleet snapshot** (`FleetSnapshot`, `/gateway/fleet`, the input of `diagnose_fleet`): `store_entries` live; new
  field **`store_tombstones`**.
- **The `sys/health/{node}` self-report** (`HealthReport`): `store_entries` live. The record's shape is unchanged: it
  carries no tombstone figure, since its one reader (`store_convergence`) compares live entries only, and a wire field
  nothing reads is not added.

**What you see.** The figure reads lower by the tombstones held — until the GC sweep collects them
(`propagation_window_secs`), possibly by a large margin on a node that deletes. During a rolling upgrade the
`store_convergence` spread (`min_entries`/`max_entries`) compares old nodes' slot counts with new nodes' live counts, and
can show a spread that is only the difference; it closes when the fleet runs one version.

**A limit it widens.** `/stats` is public, and `store_entries` already showed that *some* record was added under a
hidden namespace (§99's limit); `store_tombstones` shows that some record was deleted
([rbac](../operations/rbac.md)).

**Will the compiler tell me?** **Yes**, for a `SystemStats` or `FleetSnapshot` built by struct expression (neither is
`#[non_exhaustive]`; as in §182) — add `store_tombstones`. No, for the figure.

- ***Check:*** after `delete` of a key, `GET /stats` shows `store_entries` one lower and `store_tombstones` one higher.
- **Code:** `mycelium-core/src/store.rs` (`tombstone_count`, the gauges), `src/agent/http/node.rs` (`/stats`),
  `src/agent/introspect.rs`, `src/agent/emergent.rs` (`publish_health`, `compute_fleet_snapshot`), `src/agent/tasks.rs`
  (the GC sweep). Tests: `stats_and_the_entry_gauge_count_live_entries_with_tombstones_beside`
  (`src/agent/http/http_tests.rs`), `the_entry_figure_counts_live_entries_and_tombstones_stand_beside_it`
  (`src/agent/emergent.rs`).

## 189. The two latency metrics are Prometheus histograms (2.42.0, engineering review 2026-11-26, §9, R27)

**What changes.** `gossip_rpc_latency_ms` and `gossip_control_lane_connect_ms` are recorded with `histogram!`, and the
docs called them histograms, but the recorder had no buckets configured, so it exported them as **summaries**
(`{quantile="0.5"}` … series, `_sum`, `_count`). The bundled Grafana panel's
`histogram_quantile(…, gossip_rpc_latency_ms_bucket)` queried a series that never existed, and drew nothing. The
recorder the node installs now exports both as histograms, with buckets at 1, 2, 5, 10, 25, 50, 100, 250, 500 ms,
1, 2.5, 5, 10 and 30 s (`mycelium::metrics_buckets::LATENCY_BUCKETS_MS`). That is the recorder the library installs; an
application that installs its own `PrometheusBuilder` applies `LATENCY_BUCKETS_MS` to each of
`mycelium::metrics_buckets::HISTOGRAM_METRICS` itself (`set_buckets_for_metric`), or it still gets summaries.

**What you see.** `<name>_bucket{le=…}` series where `<name>{quantile=…}` series were; `_sum` and `_count` are as
before. A histogram aggregates across nodes (`sum by (le)`), which a summary's quantiles cannot.

**Will the compiler tell me?** No: a change in what `/metrics` exports.

- ***Check:*** `curl -s :<http_port>/metrics | grep gossip_rpc_latency_ms_bucket` after one RPC.
- **Code:** `src/agent/http/mod.rs` (`prometheus_builder`), `src/lib.rs` (`metrics_buckets`). Test: `the_latency_metrics_are_exported_as_histograms`
  (`src/agent/http/http_tests.rs`).

## 190. No staleness sample while no peer is heard (2.42.0, engineering review 2026-11-26, §9, R25)

**What changes.** `mycelium_emergent_max_staleness_ms` was exported as `0` when this node heard no peer inside the
window — an isolated node looked the freshest in the fleet, and no staleness alert could fire for it. With no peer
heard, staleness is unknown (`ViewConfidence::staleness_known()` is `false`), and `/metrics` now carries **no sample**
of the gauge, nor its `# HELP`/`# TYPE` lines; the detector tick no longer sets it then. When a peer is heard, the
scrape sets the gauge from the same view it decided on, so the first scrape after a node hears a peer again exports
the fresh age, not the value held from before it was isolated. `/gateway/fleet` already said
so (`staleness_known: false`). The diagnosis caveat (`/gateway/diagnose`, `diagnose_fleet`) said "heard 0 of 4 peers (stalest 0 ms)" for the
same node; it now says "(staleness unknown)". The JSON keeps `max_staleness_ms: 0` beside `staleness_known: false`
(the documented placeholder, a field's shape that does not change on 2.x).

**Will the compiler tell me?** No: a change in what `/metrics` exports.

**Migration.** An alert on high staleness keeps working; pair it with `mycelium_emergent_peers_heard == 0`, which is the
isolated node. A panel shows a gap where it showed `0`.

- ***Check:*** a node with no peers and `GOSSIP_EMERGENT_DETECTORS=1` exports `mycelium_emergent_peers_heard 0` and no
  `mycelium_emergent_max_staleness_ms`.
- **Code:** `src/agent/http/node.rs` (`metrics_handler`, `without_metric`), `src/agent/emergent.rs` (the detector
  tick, `diagnose_fleet`'s caveat). Tests: `an_isolated_node_exports_no_staleness_sample` (`src/lib_tests.rs`),
  `the_first_scrape_after_a_peer_is_heard_exports_the_fresh_staleness` (`src/lib_tests.rs`),
  `the_partial_view_caveat_says_staleness_is_unknown_when_no_peer_is_heard` (`src/agent/emergent.rs`).

## 191. Every local KV write and delete is counted (2.42.0, engineering review 2026-11-26, §9, R27)

**What changes.** `gossip_kv_writes_total` and `gossip_kv_deletes_total` counted the `mycelium_core::ops` verbs and
not the writers that apply to the store directly: the gateway's zero-ack `PUT`/`DELETE` and its other routes through
`kv_write` (governance overrides, prompts), the overlay's append and compaction, `kv_delete_held`, `kv_write_local`,
the soft-state registrations, refreshes, clears and withdrawals, the consensus writes, the mailbox, the opacity marks
(demand, load and the snapshot's), the group membership key, the state machine's owned writes and `sys/quorum/`
evidence. Each local write is now counted where it is applied (`mycelium_core::ops::count_local_write`). Not counted,
as before: inbound gossip and a WAL replay; nor a write the store refused at its live-entry cap, where the writer reads
the refusal — the fire-and-forget writers that do not (ER43's *not built*: the mailbox, the overlay, the opacity marks,
consensus, the group key) count a refused live write too.

**Will the compiler tell me?** No: a change in what `/metrics` exports.

**Migration.** Re-baseline any rate on the two counters: they read higher, by the node's own background writes (a
soft-state refresh is a write each tick).

- ***Check:*** a `PUT /gateway/kv` raises `gossip_kv_writes_total` by one.
- **Code:** `mycelium-core/src/ops.rs` (`count_local_write`) and each writer it names. Test:
  `every_direct_local_write_is_counted` (`src/agent/http/http_tests.rs`).

## 192. A bridged MCP server's errors are classes; a forward waits at most 30 s; an answer is read up to 10 MiB (2.42.0, #905)

**What changes.** The declared MCP bridge (`[[mcp_bridge]]`) and `connect_mcp_server` share one bridging path, and
three things about it change for a server bridged in code too:

- **An error names a class, never the URL** (#905's review, B: a URL's path and query may carry a secret).
  `connect_mcp_server`'s `McpError::Transport` / `SerdeJson` text names the server as `scheme://host:port` and the
  failure as `unreachable`, `timed_out`, `unreadable`, `not_json`, `no_tool_list`, `egress_denied` or
  `credential_refused`; an egress refusal — of the URL or of a redirect hop — still begins `egress denied by policy`. A forwarded call's failure answers the caller `-32000` (no answer) or
  `-32603` (an answer that could not be read) with `data.reason` the class and `data.door` `bridged_mcp`, where the
  message used to be the HTTP client's, with the whole URL.
- **A forward waits at most 30 s** — the `/mcp` door's own wait, so a caller through the gateway never waited longer.
  A direct in-mesh caller with a longer timeout is now answered `-32000` `timed_out` at 30 s. **A forward in flight is
  abandoned** — answered `-32000` `bridge_withdrawn`, and the bridge's tools withdrawn rather than held by the parked
  call (#905's review, C) — **exactly when**: the bridge's handle is dropped (for a declared bridge, when a probe
  fails); the node shuts down; or a declared bridge is re-bridged for a changed list that no longer carries the
  forward's tool. **A re-bridge whose list still carries the tool lets the forward finish**, within the 30 s, and
  the old task ends after it (#905's re-review, D). A call still settling a provider check when its task ends is
  answered as before (`withdrawn`).
- **An answer is read up to one gossip frame, 10 MiB** (`MAX_FRAME_BYTES`); a longer one is `unreadable`. An answer
  that size could not be relayed through the mesh anyway.

What does not change: `connect_mcp_server`'s signature, its egress gate (the URL and every redirect hop), its
handshake and list (unbounded in time, as before), and how its tools register — the newest registration of a name
serves it (§137). Only a declared bridge refuses a name another source on the node holds.

**Will the compiler tell me?** No: a behaviour change at run time.

**Migration.** Match on `data.reason`, not on the message; keep a bridged call under 30 s.

- ***Check:*** a forward to a server that is down answers `data.reason` `unreachable` and no URL
  (`agent::mcp_declared::tests::the_bridge_urls_path_and_query_reach_no_caller_log_or_stats`); a parked forward is
  answered when its bridge is withdrawn (`agent::mcp_declared::tests::a_hung_forward_does_not_keep_the_bridges_tools_advertised`).
- **Code:** `src/agent/mcp.rs` (`BridgeTransport`, `BridgeFailure`, `forward_bridged`, `BRIDGED_FORWARD_TIMEOUT`).

## 193. A dial that connects to itself is refused and counted (2.42.0, #895)

**What changes.** On Linux, a connect to a closed port on the same host can return a socket connected to itself: the
kernel's ephemeral source port equals the destination port, and TCP's simultaneous open joins the socket to itself. A
peer writer (and a control lane) used to keep such a socket as its connection to the peer, and the socket held the
peer's `ip:port`, so the peer could not start again on its own port (`AddrInUse`, its `SO_REUSEADDR` notwithstanding).
Now every dial that owns its socket compares the socket's two ends after the connect, before any byte is written; one
address at both ends is closed at once with a reset (zero linger), which frees the port with no `TIME_WAIT`:

- **A peer data writer or a control lane:** the dial fails as a connect failure — `Connect to {peer} refused:
  self-connect: …`, the same reconnect backoff, a frame held through it counted in `dropped_frames` as before; for a
  lane, a down peer, not a refusal. Counted on the node: **`GET /stats` `outbound_self_connects_refused`**, new field
  **`SystemStats::outbound_self_connects_refused`**, and with `metrics` **`gossip_outbound_self_connects_total`**.
- **The effects HTTP destination** (`effects::http::HttpDestination`): `EffectRefusal::Failed("connect: self-connect:
  …")`; nothing was written, so nothing acted.
- **The activation egress proxy's `CONNECT` upstream:** refused `502` with reason `self_connect`, counted in `refused`
  and `mycelium_activation_egress_total{event="self_connect"}`. The proxy's plain-HTTP forward goes through `reqwest`,
  which does not expose its socket: the same event answers `502 upstream_failed` there.

**What it does not do.** It does not keep a down peer's port free. A legitimate long-lived connection can still draw
that port as its ephemeral source port, and two writers dialling each other can cross-connect. Keeping peer ports out
of the ephemeral range does (#904). The `reqwest` clients do not expose their sockets: a self-connect there fails the
request (no client accepts its own request as the answer) and is not pooled, but it holds the port for the request plus
`TIME_WAIT` (about 60 s), because hyper closes it with a plain FIN.

New public items: the module `mycelium_core::self_connect` (re-exported as `mycelium::self_connect`): `check`, the
call every dial site makes — it compares the socket's two ends and resets a self-connected one (zero linger) — and
`refuse`, the comparison alone, and `SelfConnected`; `TransportBounds::outbound_self_connects_refused`; `WriterTiming::self_connects`.

**Will the compiler tell me?** **Yes**, for a `SystemStats` or `WriterTiming` built by struct expression (neither is
`#[non_exhaustive]`; as in §188) — add the field. No, for the dial: a behaviour change at run time, and only on a path
that was never a connection to the peer.

- ***Check:*** on Linux, a writer whose dial binds to the peer's own address (a certain self-connect) counts one
  refusal and the peer then binds its port
  (`writer::tests::a_dial_that_connects_to_itself_is_dropped_and_counted_and_the_peer_binds_its_port`).
- **Code:** `mycelium-core/src/self_connect.rs`; the dial in `mycelium-core/src/writer.rs` (`run_peer_writer`).

## 194. Not used (reserved for a sibling pull request that needed none)

No entry. The number was reserved while §193 and §196 were written in parallel; no change took it.

## 195. Not used (reserved for a sibling pull request that needed none)

No entry. Reserved with §194; no change took it.

## 196. The consent grade and `caGeneration` extensions are issued and read under the registered IANA PEN 67762; a certificate under the documentation-PEN arc 32473 is refused (2.42.0, identity-and-lifecycle I7 and I2)

**The OIDs.** IANA has registered the project's Private Enterprise Number, **67762**
(https://www.iana.org/assignments/enterprise-numbers/). The two extensions keep their sub-arcs and move to it (the
maintainer confirmed the layout on 2026-11-24):

| Extension | Before (provisional, documentation PEN, RFC 5612) | Now |
|---|---|---|
| consent grade (`CONSENT_GRADE_OID`, I7) | `1.3.6.1.4.1.32473.7.1` | `1.3.6.1.4.1.67762.7.1` |
| `caGeneration` (`CA_GENERATION_OID`, I2) | `1.3.6.1.4.1.32473.2.1` | `1.3.6.1.4.1.67762.2.1` |

The registry of the sub-arcs under 67762, who allocates the next and the rule that an arc is never reused:
[`docs/reference/oid-arcs.md`](../reference/oid-arcs.md).

**Every build issues and reads them.** `CONSENT_GRADE_OID_IS_PROVISIONAL` and `CA_GENERATION_OID_IS_PROVISIONAL` are
`false`, so a binary built without the test-only features — every shipped binary, example and Docker image — now
issues consent certificates (`tls issue --consent`), reads them at the fold and the door, verifies a consent
principal's signed decision, starts with a `gateway_consent_principals` table, runs every `mycelium dev consent`
verb, mints and reads a CA's generation, and runs `tls commit` and pins a `ca-commit.pem` (§112, §117, §118, §120 and
§121 described these as refused outside a test build; that is superseded). No release before this one carried either
extension in a shipped path. `scripts/check-release-blockers.sh --release` over the tree now reports **no blocker**:
both OID constants are `false` and I7-S's constant has been `false` since §186.

**A certificate under the retired arc is not honoured, in any build** — it fails closed, never read as a grade or a
generation:
- a consent certificate carrying a grade under `32473.7.1` — alone, twice, or **beside a registered grade** (never
  read as the registered one: an OID is not reinterpreted) — is no consent identity. The fold ignores it, and
  `POST /gateway/identity/client-cert` refuses it by name (`422 consent_grade_oid_provisional`); both count it
  (`consent_certificates_provisional` on `GET /stats`) **only once its chain verifies to the fleet CA**, so a
  self-signed one is refused `not_issued_by_the_fleet_ca` and not counted. A certificate with a malformed grade under
  either arc is no consent certificate at all (`not_a_client_certificate`), not counted. A consent principal whose only
  certificate is one is a principal with no current key;
- a CA certificate carrying `caGeneration` under `32473.2.1` reads `CaGenerationError::Retired` — never generation 0,
  which would leave legacy open on a node that trusts only a successor (R1) — and is refused by name at start, at a
  change of roots and by the issuer (`tls issue`, `tls commit`);
- a `ca-commit.pem` whose successor carries `caGeneration` under `32473.2.1` is refused by name
  (`SuccessorGeneration(Retired)`) and nothing is pinned, even when the old CA's key signed it.

Such certificates exist only where a test build (with `provisional-consent-grade` or `provisional-ca-generation`)
minted them before this change, or where someone holding the CA key wrote the extension by hand.

**The test switches and their opt-in stay** (the conservative choice; the maintainer's to revisit). `provisional-consent-grade`
and `provisional-ca-generation` remain test-only, off by default, and still need `--cfg mycelium_unstable_provisional_oids`
(§185): they no longer open any OID path, but they expose `with_provisional_consent_grade_closed` /
`with_provisional_ca_generation_closed` (close a gate on one thread, whatever the constant says, so the refusals a
provisional OID would arm stay tested) and the test signer `sign_consent_p256_in_test_build`, which signs a consent
decision with no person at a device. The release check still refuses a release build that enables either. Tests that
need neither (the succession and commitment tests, the consent module of the client-certificate tests, `dev`'s key
tests and its CLI tests) are no longer behind the features, so a `cargo test` with the shipped features runs them.

**Who is affected.** An operator who held certificates minted by a test build under the old arcs (re-issue them); an
operator who relied on a shipped binary refusing the consent paths or `tls commit` (a `gateway_consent_principals`
table now takes effect: leave it empty where no consent principal should decide). A fleet that never ran a test build
holds neither arc and has nothing to do.

**Will the compiler tell me?** Only for an exhaustive `match` on `CaGenerationError` or `CaCommitError`: both are
`#[non_exhaustive]` from this release (taking the one break now, after §109's precedent), and `CaGenerationError` gains
`Retired`; add a `_` arm. The rest is a behaviour change at run time.

**Migration.** Re-issue a consent certificate with `mycelium tls issue --client <name> --consent …`; mint a test
successor again with `tls commit` from a fresh CA (a CA commits once).

- ***Check:*** `GET /stats`' `consent_certificates_provisional` is 0 on every node — it counts only certificates the
  fleet CA issued under the retired arc, so a non-zero value names one of yours to re-issue; `openssl x509 -noout -text`
  on any consent certificate or successor CA you hold shows `1.3.6.1.4.1.67762.…`, not `32473`; every node reports
  v2.42.0 or later before a `ca-commit.pem` is copied anywhere; `scripts/check-release-blockers.sh --release` prints
  `no blocker`.
- **Mixed versions.** A node of an earlier release ignores a `67762` extension (an unknown non-critical extension: a
  consent certificate with no grade it reads is no consent certificate, and a successor reads as generation 0 there,
  which closes no legacy class); it refused `32473` outside a test build. After this change `32473` is refused by name
  everywhere. No build ever reads one arc's extension as the other's.
- **Upgrade order (required before any succession).** A v2.41.x node (v2.41.0 or v2.41.1) given a successor CA as a root reads its
  `caGeneration` under `67762.2.1` as `Ok(0)`, so its legacy class stays open: the failure I2's R1 exists to prevent.
  So: **every node runs v2.42.0 or later before a successor CA enters any node's roots, and before `ca-commit.pem` is
  copied to any node.** `tls commit` prints this when it writes the file. Consent certificates have no such order: an
  older node reads none (it refused the old arc and does not know the new one), so the worst a mixed fleet does is
  refuse a consent decision at an older gateway; upgrade the gateways before enrolling consent principals.
- **API.** mycelium-core (`tls`): `RETIRED_CONSENT_GRADE_OID`, `RETIRED_CA_GENERATION_OID`, `CaGenerationError::Retired`;
  `CaGenerationError` and `CaCommitError` are `#[non_exhaustive]`; `consent_identity_closed_by_provisional_oid` is
  also `true` for a certificate carrying a retired grade (alone, twice or beside a registered one) and `false` for one
  with a malformed grade under either arc.
- **Code:** `mycelium-core/src/tls.rs` (`CONSENT_GRADE_OID`, `CA_GENERATION_OID`, `ca_generation`,
  `consent_identity_closed_by_provisional_oid`). Tests: `the_grade_extensions_oid_and_each_grades_der_are_pinned`,
  `the_registered_ca_generation_oid_and_its_encoding_are_pinned`, `a_consent_certificate_under_the_retired_arc_is_not_read_as_a_grade`,
  `a_ca_under_the_retired_arc_is_not_read_as_a_generation`, `a_commitment_to_a_successor_under_the_retired_arc_is_refused_by_name`
  (`mycelium-core/src/tls.rs`), `a_retired_arc_consent_certificate_is_counted_only_when_the_fleet_ca_issued_it`
  (`src/agent/client_cert_tests.rs`), `tls_commit_in_the_binary_as_it_ships_commits_under_the_registered_arc` (`src/main.rs`),
  `tls_commit_as_json_matches_its_golden_and_carries_no_secret` (`tests/cli_json.rs`, the golden
  `tests/fixtures/cli/tls-commit.json`); `scripts/check-release-blockers.sh --self-test` (the tree reports no blocker); the shipped binary,
  `scripts/check-shipped-consent-refusal.sh` and `scripts/check-shipped-ca-generation-refusal.sh` (CI's Eve fleet job).

## 197. Phase-2 votes addressed to the proposer, behind `consensus_votes_to_proposer`; off by default (2.42.0, #874)

**What changes.** A consensus acceptor answers a proposal it accepts with two phase-2 votes, the bound `VoteForValue`
and the legacy `VoteWithLocality`. Until now both went at the scope the proposal arrived with: `Group(g)` for a group
proposal, `Groups(…)` for a cross-group one, `Cluster` for a cluster one. So every member admitted every other
member's votes, although only the proposer counts them; its phase-1 promises and its refusals already went
`Individual` to the proposer. A new switch, **`GossipConfig::consensus_votes_to_proposer`** (env
`GOSSIP_CONSENSUS_VOTES_TO_PROPOSER`), sends both vote forms `Individual(proposer)` instead. **Off by default in this
release; the default becomes `true` one MINOR later**, when this entry is amended. The switch stays until 3.0.0's
ledger. **Amended at 2.43.0:** the default stays `false` in 2.43.0, and the flip moved to **v2.44.0** — a consensus
default changes in its own reviewed pull request (design note #874's PR 4), not in a release cut.

**Amended at 2.44.0: the default is `true`, and the switch narrows where a vote goes** (#874 PR 4;
[§229](#229-consensus_votes_to_proposer-is-on-by-default-votes-go-to-the-proposer-only-for-a-cluster-or-groups-proposal-or-a-verified-electorate-2440-874)). With the switch on — now the default — a vote goes `Individual(proposer)` only for a `Cluster`
or `Groups` proposal, or a `Group` proposal of a verified electorate the voter holds (where electorate routes, §227,
carry it); **a plain group's vote stays at the group's scope**, which a node with the switch on in 2.42.0 or 2.43.0 sent
`Individual`. The items under *What you may notice with it on* below apply to those votes only. A configuration file
that does not name `consensus_votes_to_proposer` takes the new default. **To opt out**, set
`consensus_votes_to_proposer = false` in the node's configuration or `GOSSIP_CONSENSUS_VOTES_TO_PROPOSER=false` (any value
other than `1`, `true`, `yes`, `on` turns it off); the node then votes at the proposal's scope and opens no route, as
2.43.0 did on its default. The mixed-fleet promise is unchanged: a 2.44.0 node on the default and a node that opts out,
or runs 2.43.0 or earlier, commit each other's proposals in either direction. The switch stays until 3.0.0's ledger.

- **What the switch changes, on the node that has it on.** Only where its own votes go. Its proposals, its
  promises, its refusals and how it counts the votes it receives are as before.
- **What stays the same.** No signed byte (the scope is a frame field), no wire version, no `ConsensusMsg` variant.
  Forwarding is unchanged: a vote to a proposer the voter holds as a forwarding target (or pinned) is one send unless
  that writer is backing off; without such a route, or with its writer backing off (§226), it floods, and each relay forwards it without admitting it — the unconditional fallback every
  `Individual` signal has. A proposer counts a vote whatever its scope, so **a fleet may mix nodes with the switch on
  and off, in any order, and any release on either side**: a new acceptor's vote reaches an old proposer and is
  counted; an old acceptor's reaches every member, as before.
- **What a node with it on stops doing to others.** The other members no longer admit, decode or verify its votes.
  In a group of `g` that takes a ballot's admissions from `2g(g − 1)` to `2(g − 1)`, and other proposals in flight
  stop decoding votes that were not cast for them (`vote_rx` cross-talk).
- **What becomes possible.** A cross-group proposer in none of its groups hears the votes: a vote at `Groups(…)` is
  admitted only by a node whose own boundary holds one of the groups, so such a proposer used to time out with no
  votes. (A group proposal from a node outside the group's roster is refused `NotAMember` before anything is sent,
  since 2.32.0 — §24 — so it gains nothing here.)

**What you may notice with it on** (by default from 2.44.0):
- **`individual_flood_fallbacks`** (`/stats`, `SystemStats`) counts a vote whose voter
  has no direct route to its proposer. In a partial mesh it rises, and an alert tuned on it for RPC pairs
  (`tuning.md`) will fire more.
- **`gossip_signals_delivered_total{kind="consensus.vote"}`** falls on every node but the proposer.
- **`consensus_signal_drops`** for `consensus.vote` reads sharper once every voter has the switch on: a `handler_full`
  there is then always at the vote's proposer, not at a member whose other proposals' `vote_rx` filled. In a mixed
  fleet a voter with the switch off still votes at the group's scope, so its votes can still fill another member's
  `vote_rx`.
- **One copy of each vote, not several (a liveness trade).** At a group's scope the proposer receives a vote from
  every member that forwards it, up to `g − 1` copies; one lost copy costs nothing. Addressed to the proposer over a
  direct route, the vote is one hand-off to one writer (`try_send`): if that writer's queue is full the vote is lost
  (counted at the sender in `dropped_frames`, which is not by kind, and not in `consensus_signal_drops`), and the ballot
  has to retry after its phase timeout. A vote that floods still travels several paths. Promises and refusals already
  travel this way. **Weighed at 2.44.0** (the design note's §9.5): in the measurement every ballot committed in every
  cell, and a lost copy is counted; how many ballots retried after a lost copy was not measured. From 2.44.0 the trade
  applies by default, to a verified electorate's and a `Cluster` or `Groups` proposal's votes only.
- **Decision traces.** With a decision sink attached, a node's own delivery of each vote it addresses to another
  node fails its local admission (`Individual(proposer)` admits only the proposer) and records a `signal.admission`
  refusal, `scope_not_admitted` — about two records per voter per ballot that were not there before. Its promises
  and refusals already record the same.
- **An embedder's in-process subscriber to `consensus.vote`** sees votes only for its own node's proposals. No
  route of the gateway, no WASM component and no SDK can subscribe to the kind (it is refused as a substrate kind),
  and no part of Mycelium reads another proposer's votes: learners learn from `COMMIT` and the decision record.
- **Bandwidth.** In a full mesh (up to nine nodes on defaults) a vote costs one send instead of `(g − 1)²`. In a
  partial mesh it depends on how many nodes hold the proposer as a forwarding target: measured, an electorate that
  few nodes forward to paid 1.2–1.5× today's sends per ballot at 30 nodes and 2.9–3.2× at 64, and one that many
  forward to paid 0.25–0.5× (the design note's § Measured). Pinning routes among electorate members
  (`connect_peer`) gives the one-send vote in any mesh unless a pinned writer is backing off. Pinning costs no
  delivery: since §226 a vote to a pin whose writer is backing off floods through relays. Before §226 it was lost,
  for as long as the voter could not dial the proposer. Turn it on where the mesh is full or the routes are pinned
  until the note's PR 3 decides route pinning. **Amended at 2.44.0 (§227):** with the switch on, a voter now opens an
  electorate route to a proposer it heard, in groups of at most `k` members, so pinning is no longer needed there;
  `individual_flood_fallbacks` then falls for consensus traffic, and `electorate_route_floods` counts what a route
  could not carry.
- **Replay.** A `Group` vote whose forward has non-member targets draws from the `select` stream for its extras; a
  `Cluster` or an `Individual` forward draws nothing. A recording of group proposals made with the switch in one
  position and replayed with it in the other diverges at the first such vote forward, and the divergence is
  reported.

**Will the compiler tell me?** No. A new public field of `GossipConfig`, which is `#[non_exhaustive]` (§109), so no
literal breaks. With the switch off nothing changes.

**Migration.** None while it is off. To turn it on: set it on any subset of nodes, in any order. Before the default
flips, re-baseline the two counters above, and move any in-process reader of other proposers' votes to the
decision (`COMMIT`, `consensus/life/…`). **Upgrading to 2.44.0:** do the same before the upgrade, or set
`consensus_votes_to_proposer = false` on the nodes that should keep the old address; nodes may be upgraded in any
order.

- ***Check:*** `cargo test --lib consensus_votes_to_proposer_tests` — with the switch on, a third member admits no
  phase-2 vote and with it off it does; a pair with one node on and one off commits both ways, each vote at its
  voter's scope; a cross-group proposal commits from a member and from a node in neither group, and no node but the
  proposer admits a vote; in a line and in random partial meshes a vote reaches an unpeered proposer through relays
  that do not admit it; `a_default_node_votes_to_the_proposer_beside_one_that_opts_out` — a node on the default votes
  `Individual` and one that opts out votes at the group's scope, each proposing to the other (2.44.0). `mycelium-core`'s
  `the_votes_to_proposer_switch_comes_from_the_environment` (on by default; the variable turns it on or off) and
  `a_file_without_the_votes_to_proposer_key_keeps_the_default_and_a_file_can_opt_out` (2.44.0).
- **Code:** `src/consensus.rs` (`run_consensus_listener`, where the vote's scope is chosen);
  `mycelium-core/src/config.rs` (`consensus_votes_to_proposer`); the model's flag, `SlotModel::votes_to_proposer`
  (`mycelium-model/src/slot.rs`).

## 198. ed25519-dalek 3: the signing key in the public API is ed25519-dalek 3's; signatures and acceptance are unchanged (2.42.0)

**What changes.** Mycelium, `mycelium-core` and the companions move from `ed25519-dalek` 2.2.0 to 3.0.0 (and so from
`curve25519-dalek` 4.1.3 to 5.1.0, which fixes RUSTSEC-2026-0620; rust-ecosystem-watch W10). Every public function that
takes or returns an `ed25519_dalek` type now takes or returns the 3.x type:

- `mycelium`: **`agent::ClientSigner::new` and `with_instance`** (`src/agent/client_sig.rs:304`, `:310`), the one an
  adopter's client most often calls; `federation::edge::PresentedCall::sign` (`src/federation/edge.rs:115`),
  `CatalogReply::signed` (`:298`) and `FederationEdge::with_signing_key` (`:538`); `SignedAuditRecord::sign` and
  `SignedAuditCheckpoint::sign` (`src/agent/audit.rs:174`, `:498`); `SignedRoleClaim::sign` (`src/agent/rbac.rs:97`).
- `mycelium-core`: `tls::sign_bytes` (`mycelium-core/src/tls.rs:3397`), `CaCommitment::sign` (`:1390`),
  `NodeTls::signing_key` (`:167`), and `sim_seam::generate_signing_key` (new).
- `mycelium-commitment`: `Award::signed` (`mycelium-commitment/src/lib.rs:345`), `ContractNet::offer_signed`, `close`
  and `assess` (`:644`, `:701`, `:1149`).
- `mycelium-wasm-host`: `catalog::InstallableEntry::signed_by` / `accepted_by` (`mycelium-wasm-host/src/catalog.rs:175`,
  `:214`); `Provisioner::with_install_rights` (`provisioner.rs:472`); `tools::signing_key_from_hex`, `build_entry`,
  `accept` and `publish` (`tools.rs:51`, `:112`, `:149`, `:169`).

Mycelium does not re-export `ed25519_dalek`, so a caller names the type through its own dependency, and that
dependency must now be major 3. **A crate that pins `ed25519-dalek = "2"` and passes no dalek type across Mycelium's
API keeps compiling**, but its lockfile keeps `curve25519-dalek` 4.1.3 (RUSTSEC-2026-0620) beside Mycelium's 5.1.0 until
it moves to 3.

**What does not change.** Ed25519 is deterministic: the same seed and message give the same 64 bytes, and the golden
vectors pinned by 2.2.0 (`tests/fixtures/ed25519/vectors.json`) hold on 3.0.0. That covers the RFC 8032 vectors, the
verifying keys, the PKCS#8 encoding a node key is written in, and the records of twelve signing sites (a consensus
payload, a member removal, a federation `PresentedCall`, a knowledge record, a grant-use record, an audit record and
checkpoint, a role claim, a commitment `Award`, an agentfacts document, a catalog entry's provenance and acceptance).
The other sites — the KV update (`framing.rs`), `CaCommitment::sign`, the revocation records, the identity proof, the
OIDC exchange, the federation edge's `signed`, the grant records, the knowledge heads and the wasm host's rights head —
sign bytes they build themselves through the same `sign_bytes` / `Signer::sign` primitive, whose output is pinned;
their own records are not. A key file, a certificate, a signed
KV record, a consensus payload or a recording made before the upgrade reads after it, and the reverse also holds. What
verifies is unchanged too. For the 914 C2SP/CCTV edge-case vectors, `VerifyingKey::from_bytes`, `is_weak`,
`verify_strict` (the core's `verify_bytes`) and the lax `verify` (the companions' readers and the revocation list) give
the same answer on both versions. Wire v12 is unchanged.

**Will the compiler tell me?** Yes. A key from `ed25519-dalek` 2 passed to one of the functions above is a type
mismatch (*expected `ed25519_dalek::SigningKey`, found a different `ed25519_dalek::SigningKey`*, with a note that two
versions of the crate are in the graph).

**Migration.** Set `ed25519-dalek = "3"` in your `Cargo.toml`. `SigningKey::from_bytes`, `to_bytes`,
`verifying_key`, `Signer::sign`, `Verifier::verify`, `verify_strict` and the PKCS#8 traits keep their names.
`SigningKey::generate` now takes a `rand_core` 0.10 `CryptoRng`, needs dalek 3's own `rand_core` feature
(`ed25519-dalek = { version = "3", features = ["rand_core"] }`), and `rand_core` 0.10 has no `OsRng`. Fill 32 bytes from
the OS with `getrandom::fill` (getrandom 0.4) and call `SigningKey::from_bytes`, as Mycelium does
(`mycelium_core::sim_seam::generate_signing_key`, which returns an error rather than panicking when the OS source
fails), or pass `getrandom::rand_core::UnwrapErr(getrandom::SysRng)` with
getrandom's `sys_rng` feature. The `two-domains` template and the examples show the first form.

- ***Check:*** `ed25519_golden_tests::signatures_keys_and_pkcs8_are_byte_identical_to_the_pinned_vectors`,
  `ed25519_golden_tests::the_strict_and_lax_acceptance_table_is_unchanged` and `ed25519_golden_tests::rfc8032_vectors_sign_and_verify`
  (`mycelium-core`); `ed25519_golden_tests::every_signing_site_signs_the_pinned_bytes` (`mycelium`); the `ed25519_golden`
  tests of `mycelium-commitment`, `mycelium-agentfacts` and `mycelium-wasm-host`.
- **Code:** `Cargo.toml`, `mycelium-core/Cargo.toml` (`ed25519-dalek = "3"`), `mycelium-core/src/sim_seam.rs`
  (`os_random_fill`, `os_random_u64`, `generate_signing_key`).

## 199. A seed every node bootstraps to keeps three inbound forwarders through the de-pin (2.42.0, #917)

**What changes.** Under SWIM (the default), a node that knows more than `k + k/3` peers removes its bootstrap peers
from its active set — its forwarding set — and from the reconcile pool (the de-pin). Before this change every node
removed them, so a seed every node named had **no** inbound forwarding connection and received no signal of any
scope (#917). Now a node keeps a bootstrap peer through the de-pin iff, by its own membership view, it is one of
`BOOTSTRAP_KEEPERS` (3) members nearest that peer by a SHA-256 rendezvous rank. So a shared seed:

- holds an inbound forwarding connection from exactly three members when views agree, fewer when the cap binds (k − 1 < the node's kept bootstrap peers: several shared seeds and a small k, where each node keeps its best positions across all its seeds) (about `3/q` when each view holds
  a fraction *q* of the membership). It holds at least one **while one of the three nearest-ranked members still holds
  the seed in its own view**. When all three have lost it, the in-degree can be 0: with each view losing the seed
  independently, about 0.1% when one view in ten has lost it and 12.5% when half have. The seed reads that on
  `inbound_signal_silent_rounds`;
- receives an anti-entropy pull from each of them about once per resync window
  (`health_check_interval_secs × peer_eviction_intervals`);
- receives Cluster, Group and Individual frames, votes for its own proposals, and RPC and mailbox traffic, which it did
  not before.

A keeper forwards to the seed in one of its `k` slots and keeps at most `k − 1` bootstrap peers, so no node's
active set exceeds `k` and a hard `max_active_connections` stays hard. At `k = 1` (for example `gossip_fanout = 1`)
nothing is kept: the de-pin applies in full, as before this change.

**A new reading, `inbound_signal_silent_rounds`** (`SystemStats`, `/stats`, and with `metrics` the gauge
`gossip_inbound_signal_silent_rounds`): consecutive health ticks on which no signal frame arrived from any peer while
the node knew one; `0` the tick after one arrives. It is the node's reading about itself. A node in no peer's
forwarding set reads a rising streak whatever the fleet sends; so does a node of a fleet that sends no signal, so
alert on it only beside the fleet's traffic. `SystemStats` gains the field. A bootstrap peer that is not shared
is unaffected in practice: whoever does not name it as a bootstrap samples it like any other peer, as before. Without
SWIM nothing changes. `GossipAgent::depin_rounds` (crate-private) counts the ticks on which the de-pin ran; it is not
exported.

**Will the compiler tell me?** No: a behaviour change at run time, and one new `SystemStats` field and `/stats` key.
No configuration or wire change.

**Migration.** None for correctness. A dashboard or connection budget that showed a seed at near-zero inbound after
the de-pin will read three (or a few more at sparse membership).

- ***Check:*** `cargo test --lib seed_inbound_tests` — 14 nodes bootstrap to node 0; after the de-pin has run on every
  node, the seed receives a Cluster and an Individual signal and commits a ballot it proposes; the keepers are exactly
  three and each forwards to the seed. `agent::tasks::reconcile_tests::bootstrap_keepers_are_exact_under_agreeing_views_and_nonzero_while_a_nearest_member_holds_the_seed`.
- **Code:** `src/agent/tasks.rs` (`run_health_monitor`, `BOOTSTRAP_KEEPERS`, `keeps_bootstrap_route`).

## 200. The WASM host runs on wasmtime 51: wide arithmetic compiles again, threads are refused, the memory cap is the instance's total, and the host's floor is Rust 1.97 (2.42.0)

**What changes.** `mycelium-wasm-host` moves from wasmtime 48.0.11 (the 48 long-term-support line, v2.41.x) to 51.0.1,
the current line (rust-ecosystem-watch W4). With it the host's engine and store limits are tightened where a review of
the move found gaps. What an operator, a publisher or an embedder can see:

- **A component that uses wide arithmetic compiles again.** §187 refused it because 48 had the proposal off and at
  wasmtime's Tier 2, outside its security policy, and said it would return on a line where the proposal is Tier 1 and
  on by default. On 51 it is on by default and Tier 1 on x86_64; the aarch64 targets are Tier 2 for every proposal
  (`docs/stability-tiers.md` at v51.0.1). A component refused on v2.41.x for `i64.add128`, `i64.sub128`,
  `i64.mul_wide_s` or `i64.mul_wide_u` now installs and runs, as it did on v2.40.1.
- **A component that uses the threads proposal is refused at compile.** The proposal (shared memories and the atomic
  instructions) was on in every wasmtime the host has run, and it is Tier 2 on 51, outside wasmtime's security policy;
  by §187's rule the host does not enable what its line's security fixes do not cover. The install fails with
  `WasmHostError::Instantiate`, naming the proposal: `threads must be enabled for shared memories` for a shared memory,
  `threads support is not enabled` for an atomic instruction. No Rust target enables atomics
  for a component by default (`wasm32-wasip2` is single-threaded).
- **The memory cap is the instance's total.** `DEFAULT_MEMORY_LIMIT_BYTES` (256 MiB) and `HostState::with_memory_limit`
  bounded each linear memory on its own, so a component with several memories (multi-memory, or several core instances
  each with its own) could hold the cap once per memory: a review grew eight memories to 200 MiB each, 1.6 GiB under a
  256 MiB cap. The limiter now sums every memory of the instance. **Tables are bounded too**: at most 1 000 000
  elements across the instance's tables (`DEFAULT_TABLE_ELEMENTS_LIMIT`, about 8 MiB); before, `table.grow` had no bound
  but the deadline, and start-up runs without fuel. A grow past either bound answers -1 (`memory.grow`, `table.grow`);
  an initial allocation past it refuses instantiation. A GC heap allocation (the GC proposal's structs and arrays)
  counts toward the same memory total, and a refused one traps with `GC heap out of memory` instead of answering -1. A
  component whose memories together stay under the cap, which is every one the fixtures and examples build, sees no
  change.
- **`memory.grow` costs one unit of fuel per page on a metered host.** 48 charged nothing per page; 49 introduced the
  charge, and 51 keeps it. For a page count computed at run time the charge comes after a grow succeeds, so a grow the
  memory cap refuses answers -1 and is not charged its page count. **A constant count of 128 pages or fewer is charged
  before the grow** (Cranelift's `pre_translate_bulk_op`), so a refused `i32.const 100 memory.grow` still costs about
  100 units. A component that grows its memory near the end of a tight `agent_budget` can run out of fuel where it did
  not on v2.41.x, by at most its page count (a 64 KiB page costs one unit; the default 256 MiB cap is 4096 pages).
  Wasmtime also now charges `Config::operator_cost` inside constant expressions and a module's start function (49) and
  for host allocations made with `Val` (50), each a few units.
- **`mycelium-wasm-host` declares `rust-version = 1.97`** (was 1.95), what wasmtime 51.0.1 declares, and so does
  `examples/coop`, whose `wasm` feature links the host. The library crates stay at 1.89.

**What does not change.** The host's `Config` sets the component model, fuel on a metered host and epoch interruption,
and now turns threads off. The WASI context is the same deny-by-default `WasiCtxBuilder::new().build()`, linked through
`p2::add_to_linker_sync`; `wasmtime-wasi` is built with `p1` and `p2` only, as on 48 (51's default adds `p3`, which the
host does not link). The wasmtime feature list is unchanged (51.0.1's `default` equals 48.0.11's; `cache` stays off).
The call deadline and the egress and confinement rules are the host's own and do not move.

**Will the compiler tell me?** For the floor, yes: a toolchain below 1.97 refuses to build `mycelium-wasm-host` (cargo
names the `rust-version`). For the rest, no: they are behaviour at install and at run time.

**Migration.** Build with Rust 1.97 or later. Rebuild a component that uses atomics or a shared memory without them. A
component whose memories together need more than 256 MiB raises the cap with `HostState::with_memory_limit` (now the
total). A publisher who rebuilt a component without `+wide-arithmetic` for v2.41.x need not change it back. An operator
whose metered components run close to their `agent_budget` and grow memory late in a call can raise the budget by the
pages grown.

- ***Check:*** `grep -A1 '^name = "wasmtime"$' Cargo.lock` shows `51.0.1`; `wasm-tools validate --features=-threads
  component.wasm` passes for a component the host will compile; `cargo audit --deny warnings -f Cargo.lock` (with the
  ignores CI's `audit` job names) is clean.
- **Code:** `mycelium-wasm-host/Cargo.toml`, `mycelium-wasm-host/src/host.rs` (`WasmHost::build`, `InstanceLimits`).
  Tests: `host::tests::the_engine_accepts_wide_arithmetic`, `the_engine_refuses_the_threads_proposal`,
  `the_memory_cap_is_the_instances_total_across_memories`, `table_growth_is_bounded`, `memory_grow_costs_fuel_per_page`,
  `a_refused_grow_answers_minus_one_within_its_fuel`, `a_constant_grow_is_charged_before_the_cap_refuses_it`.

## 201. serde_json 1.0.157 writes a positive exponent with a `+`, and bytes signed over its encoding change with it (2.41.1)

**What changes.** The security bump to serde_json 1.0.157 (RUSTSEC-2026-0650, RUSTSEC-2026-0649; root lockfile from
1.0.143) changes how a large float is written. serde_json moved from `ryu` to `zmij` for numbers in a release after
1.0.143 (1.0.150 already uses it), and zmij puts a `+` in a positive exponent: a double of 1e16 or more is written
`1e+16`, `6.022e+23`,
`1.7976931348623157e+308` where 1.0.143 wrote `1e16`, `6.022e23`, `1.7976931348623157e308`. An `f32` is affected from
about 1e13. A negative exponent (`1e-7`) and a plain decimal (`0.00001`, `1000000000000000.0`) are written as before.

**Who is affected.** Anything that signs or hashes serde_json's own encoding and re-serialises to verify:

- `mycelium-agentfacts`: `SignedFacts` (the document's signature, `canonical` in `src/lib.rs`, checked by
  `SignedFacts::verify`) and `SignedField` (each CRDT field, `crdt.rs`, gossiped between nodes). A document or field
  holding such a float, signed by 2.41.0, fails verification on this release; **and the reverse**: a field signed on this
  release holding such a float does not verify on a 2.41.0 node. **During a rolling upgrade** a fleet mixing the two
  disagrees on such a field until every node is upgraded. A knowledge record
  (`knowledge::claim`, `src/knowledge.rs`) builds its body by re-serialising the signed document, so the same document
  holding such a float gives a different record body, and so a different record id, on 2.41.0 and on this release.
- `mycelium-reason`: a trace anchor (`TraceRecorder::anchor`, `src/trace.rs`) re-hashes the events' `detail`; an anchor
  recorded by 2.41.0 over a `detail` holding such a float does not match a rehash on this release.

**What does not change.** The RFC 8785 (JCS) forms, the client signature's `cs` and the mandate/grant arguments digest,
write numbers with `ryu` directly and are unchanged. The I3 legacy arguments digest is unchanged in practice: every
affected number is 2^53 or more, which the unsafe-integer rule refuses before that digest is taken. Wire **v12**
unchanged; no frame, KV record or consensus payload of the core is signed over a re-serialised float.

**Will the compiler tell me?** No. It is a change in the bytes produced at run time.

**Migration.** Re-sign an agentfacts document, or re-anchor a reason trace, whose content holds a float of 1e16 or
more, after upgrading. Upgrade every node of a fleet that gossips signed agentfacts fields before relying on such a
field. Carry a number that large as a string: it is past 2^53, where JavaScript cannot tell it from its integer form
anyway.

- ***Check:*** `grep -A1 '^name = "serde_json"$' Cargo.lock` shows `1.0.157`; `cargo test -p mycelium-agentfacts
  the_signed_encoding_of_a_large_float_is_pinned` passes (it pins `1e+16`).
- **Code:** `Cargo.lock`, the manifests' `serde_json = "1.0.157"`. Test:
  `mycelium-agentfacts` `tests::the_signed_encoding_of_a_large_float_is_pinned`.

## 202. With SWIM off, a node re-syncs from one forwarding member per resync window, in turn (2.42.0, #927)

**What changes.** Without SWIM, a node's health monitor now pulls state (a `StateRequest` carrying its Merkle digest)
from **one** live member of its forwarding set per resync window, `health_check_interval_secs ×
peer_eviction_intervals` (30 s at the defaults), taking the members in turn. Before, it pulled only at startup, on a
first ping, when a bootstrap peer appeared and when a peer joined its forwarding set, so a frame dropped between two
settled peers was never repaired: a signed write that beat its signer's `sys/identity` (dropped fail-closed as
"unknown signer"), a frame taken during a writer's reconnect backoff or dropped on a full queue, a `kv_write_local`.
The federation suite's gateway lost a provider's `sys/caller-context/{node}` marker this way and refused calls through
it. A peer newly added to the forwarding set is still pulled from at once, as before. Under SWIM nothing changes: a
node pulls from every forwarding member once per window, as it did.

**Cost.** The requester sends one `StateRequest` per window; a responder answers about N/k of them per window on
average — each node starts its walk at a random member, so nodes started together do not all reach the lowest address
in the same window (one
member per window, not all of them: without SWIM every node keeps its bootstrap peers in its forwarding set, so a pull
from every member would have made a shared seed answer about N per window). When the stores agree the responder's hash
fast-path answers with an empty `StateResponse`. **A node at its `max_store_entries` cap** refuses new keys, so a
bucket holding one stays divergent and is re-sent whole on every pull: such a node now takes a near-full re-send once
per window without SWIM too. Its "KV store live-entry cap reached" warning is now rate-limited to one per ten seconds
**per process** (shared by every node the process runs), naming the count it suppressed; it names the key and the cap,
not the node, since the store does not hold its node's id. No configuration or wire change.

**One source change.** `mycelium_core::writer::request_state` (the module is public) now returns whether the request was
queued: `bool`, was `()`. A call used as a statement (`request_state(…);`) is unaffected. A call whose value must be
`()` — the tail of a closure or block typed `()`, a `match` arm beside `()` arms — no longer compiles.

**Will the compiler tell me?** For `request_state`, **yes**: such a call fails with a type mismatch (expected `()`,
found `bool`); add a `;` or use the result. Everything else is a behaviour change at run time, which it does not name.

**Migration.** None for correctness. The repair bound is about one window plus a tick **after a pull that is answered,
from a forwarding member that holds the value**: a queued pull can still be dropped in the writer's backoff or on a
closed socket, or skipped by the responder's cooldown or a reply already in flight, and if only one of a node's `k`
members holds the value its turn comes once in `k` windows. A `kv_write_local` is repaired only at nodes that forward
to its writer, and from them onward. What a pull repairs arrives by anti-entropy, unsigned; a reader of a
security-bearing record verifies it under the owner-signed rule. A larger `peer_eviction_intervals` lengthens the
window and so delays repair. A harness that waits for a write a peer may have dropped (the federation suite's
`holds_marker`, 90 s over a 12 s window) should allow several windows.

- ***Check:*** `cargo test --lib --features test-frame-filter swim_off_` — a frame dropped between settled peers is
  repaired; three raw peers see one pull per window, in turn; with `tls` too, a signed write dropped for an unknown
  signer is repaired. `cargo test --lib the_resync_turn_cycles_through_every_member_and_wraps`.
- **Code:** `src/agent/tasks.rs` (`run_health_monitor`, the anti-entropy block, `next_in_turn`),
  `mycelium-core/src/writer.rs` (`request_state`), `mycelium-core/src/store.rs` (the cap warning).

## 203. A SWIM observer that measures itself late stretches its timeouts, and a suspect whose frames still arrive is not declared Dead (2.42.0, #868)

**What changes.** "X is dead" is the observer's assessment, and an observer whose scheduler is starved reads acks late.
Under CPU starvation a node declared a healthy peer `Dead` and `BecameDead` closed that peer's data writer and control
lane — the links carrying its own promises to it (#868). Two changes, both in the SWIM failure detector
(`swim_failure_detector`, on by default; identity-and-lifecycle §9 O15):

- **Local health** (Lifeguard's local health multiplier). The prober keeps a score from 0 to 3, settled once a protocol
  period: up one when the period saw this node, or its path to a peer, run slow — its tick, or a probe's timeout, fired
  more than half a probe timeout after it was due; an answer arrived for a probe that had already timed out (once per
  probe); it refuted a rumour about itself — and down one otherwise. A round whose own tick was late promotes only a
  suspicion older than `4 × swim_suspicion_timeout_ms`. `swim_probe_timeout_ms` and `swim_suspicion_timeout_ms` are multiplied by `1 + score`, at most
  4×. A node whose periods run on time has a score of 0 and detects exactly as before.
- **Liveness from traffic.** A suspect from which a frame this node **accepted** (a signal, a KV write, a ping or a
  state request — never a frame it refused, a duplicate, a removed member's, or an anti-entropy reply) was read after
  the suspicion began and within the stretched suspicion timeout is not promoted to `Dead`. It stays `Suspect` until it
  refutes the suspicion (a probe carries it, #798) or its frames stop.
- **Another member's `Dead` is its assessment.** A `Dead` gossiped about a member from which this node accepted a frame
  within its own stretched suspicion timeout is taken as this node's own suspicion: no eviction, no `Dead` re-gossiped on
  its account, promotion on its own evidence under the bound below. "X is dead" is the other member's assessment; this
  node's writer and lane to X are its own promises, and it holds first-hand evidence that X keeps X's. Without a recent
  frame the `Dead` is applied as before; a refutation at a higher incarnation wins as before; a removed member's `Dead`
  is never held (C5 is its own path).

**Views can disagree while frames flow.** A member whose UDP is blocked one way but whose TCP is up stays `Suspect` at a
node that keeps accepting its frames while others hold it `Dead`, for as long as its frames arrive. And an origin can be
forged: without TLS any frame can name any sender, and on TLS an admitted member can name another as the sender of an
unsigned `Signal`, holding off a `Dead` for that member at this node — no more than forging `Alive` at a higher
incarnation over the unauthenticated SWIM datagrams already allows.

**The bound.** A peer that is really gone is declared `Dead` within `4 × swim_suspicion_timeout_ms +
swim_probe_interval_ms + 8 × swim_probe_timeout_ms` of the later of its suspicion and the last frame read from it —
**18.9 s at the defaults**, against 5.1 s before, on a node at the cap of its local health. "The last frame read" is
the frame's stamp, which is rewritten at most once a millisecond, so a peer can be declared `Dead` up to 1 ms sooner
than its newest frame implies, never later.

**What it does not change.** Eviction: a member declared `Dead` here still loses its data writer and its control lane
together (B1's M3), and a removed member is still dropped at the connection (C5). The probe interval is not stretched. No setting is added: the cap is a constant
(`mycelium_core::swim_health::LOCAL_HEALTH_MAX_SCORE`).

New public items: the module `mycelium_core::swim_health` (`SwimHealth`, `LOCAL_HEALTH_MAX_SCORE`,
`LOCAL_HEALTH_MAX_MULTIPLIER`); `SwimState::with_health` (the local health given at construction) and
`SwimState::health`; `SwimMembership::promote_expired_suspects_unless` and `member_hashes`; **`CoreCtx::swim_health`**;
**`SystemStats::swim_local_health_multiplier`** (`GET /stats`; with `metrics` the gauge
**`gossip_swim_local_health_multiplier`**) and **`SystemStats::swim_suspicions_held_by_traffic`** (the counter
**`gossip_swim_suspicions_held_by_traffic_total`**, once per suspicion) and **`SystemStats::swim_gossiped_dead_held`**
(**`gossip_swim_gossiped_dead_held_total`**).

**Will the compiler tell me?** **Yes**, for a `SystemStats` or `CoreCtx` built by struct expression (neither is
`#[non_exhaustive]`; as in §193) — add the fields. No, for the detection time: a behaviour change at run time, and only
on a node that measures itself late or still hears from the suspect, including one another member reports dead.

- ***Check:*** a starved observer does not declare a live peer `Dead` at the unstretched timeout
  (`swim::tests::a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence`); a peer really gone is
  `Dead` within the bound (`swim::tests::a_peer_that_is_gone_is_declared_dead_within_the_stated_bound`); a peer whose
  acks are lost but whose frames arrive is held (`swim::tests::traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead`).
- **Code:** `mycelium-core/src/swim_health.rs`; `mycelium-core/src/swim.rs` (`run_swim_prober`, `prober_round`,
  `tick_suspicion_in`, `merge_gossip`);
  the stamp in `mycelium-core/src/connection.rs` (`handle_connection`).

## 204. A removed member's refused frames, and every refused mesh handshake, are counted, and a removal closes the member's live TLS session (2.42.0, C5, the follow-up to #936)

**What changes.** Two places refuse a removed member (closure plan C5) and counted nothing, while the UDP side counted
(`SwimState::removed_refused`), so a removed member that did not know it was removed kept sending or redialling with
nothing an operator could see:

- **The gossip read loop** (`handle_connection`) refuses a frame whose origin is a removed member in five arms — `Ping`,
  `StateRequest` (since #936), `Signal`, `Data` and `SignedData` (for `SignedData`, the signer too). Each refusal is now
  counted at its frame: **`GET /stats` `removed_member_frames_refused`** with **`removed_member_frames_refused_by_frame`**
  (`ping`, `state_request`, `signal`, `data`, `signed_data`), new field **`SystemStats::removed_member_frames_refused`**,
  and with `metrics` **`gossip_removed_member_frames_refused_total{frame}`**.
- **Both mesh TLS certificate verifiers** (`tls.rs`, for a peer dialling in and for a peer this node or its bulk fetch
  dials) run the fleet's own checks after the CA chain verified, and every refusal of theirs is now counted by reason:
  `removed` (a removed member's key), `no_identity_key` (no Ed25519 key, so no member's), `unreadable_names`,
  `client` and `consent` (a client or consent certificate), `revoked` (a key its node revoked, by a revocation this
  node counted) — **`GET /stats` `mesh_handshakes_refused`** with **`mesh_handshakes_refused_by_reason`**, new field
  **`SystemStats::mesh_handshakes_refused`**, and with `metrics` **`gossip_mesh_handshakes_refused_total{reason}`**. On
  a TLS mesh the handshake is the door a removed member meets first, so `removed` is where one that keeps redialling
  shows.
- **A behaviour change: a removal closes the live TLS session the member opened before it** (#939's review, round 1).
  The removal evicted this node's outbound writer to the member and cleared `peers`, but an inbound session the member
  had opened stayed open for as long as it kept sending — every frame refused at its arm, so nothing was admitted, but
  the socket and its read loop were held and the idle timeout never fired. Now the read loop re-judges the key **the
  handshake authenticated** on the session's first frame after the removed set grows (as it re-judges a session after a
  change of roots) and closes a removed member's session, that frame unprocessed: **`GET /stats`
  `sessions_closed_by_removal`**, new field **`SystemStats::sessions_closed_by_removal`**, and with `metrics`
  **`gossip_sessions_closed_by_removal_total`**. It is never judged by a frame's origin: a member forwarding a removed
  member's frame keeps its session. A silent session is closed by `inbound_idle_timeout_secs` (300 s by default) (0 = never: such a session stays until the peer closes it),
  not by the removal. A session without TLS has no authenticated peer and is left as it was.

  So a removed member's frames reach a node only on a session it opened before its removal, until the removal closes it
  (a short window: that session's next frame, counted); otherwise on a session without TLS; or forwarded by a member
  that has not yet applied the removal. Each is counted in the frame counter.

**What it does not change.** What is refused, and where: detection only, except the session close above. Frames and handshakes, not members; an
unsigned frame's origin is not authenticated — a member can name a removed member as a `Signal`'s sender and raise the
frame figure. A frame dropped before the check (the rate limit, the `Data` fast-path dedup, a decode error) is not
counted, nor is a handshake whose chain the fleet CA did not issue (rustls's own refusal; the bulk fetch may then accept
that certificate under `bulk_ca_pem_path`, so counting it there would count an accepted connection).

New public items: `mycelium_core::bounds::RemovedFrame` and `HandshakeRefusal` (both `#[non_exhaustive]`, with `ALL` and
`name`); `TransportBounds::count_removed_member_frame`, `removed_member_frames_refused_at` and
`removed_member_frames_refused`; `KeyStanding::count_handshake_refusal`, `handshakes_refused_at` and `handshakes_refused`
(held on `KeyStanding` because both verifiers already hold it); `RemovedSet::generation`;
`TransportBounds::sessions_closed_by_removal` (an accessor; the counter itself is private) and
`count_session_closed_by_removal`.

**Will the compiler tell me?** **Yes**, for a `SystemStats` built by struct expression (it is not
`#[non_exhaustive]`; as in §203) — add the three fields. Nothing else changes shape. No, for the session close: a
behaviour change at run time, on a TLS node, for a peer already removed.

- ***Check:*** each of the five frames from a removed origin is counted once at its own frame, a member's at none
  (`lib_tests::a_removed_members_refused_frames_are_counted_by_frame`); the Ping arm's re-check is counted
  (`lib_tests::test_a_removal_between_the_ping_arms_check_and_insert_still_wins`); each handshake reason, driven by a
  real in-memory handshake, is counted once under its own reason, both ways for `removed`
  (`tls::ca_race_tests::every_mesh_handshake_refusal_is_counted_by_reason`); a removal closes the removed member's live
  TLS session and counts it, while a member forwarding a frame that names it keeps its own
  (`lib_tests::a_removal_closes_the_removed_members_live_tls_session_and_no_other`); the counters are on `SystemStats`,
  `/stats` and `/metrics` from a running node
  (`lib_tests::the_removed_member_refusal_counter_is_on_stats_and_in_the_metrics_export`).
- **Code:** `mycelium-core/src/bounds.rs` (`RemovedFrame`, `HandshakeRefusal`,
  `TransportBounds::count_removed_member_frame`); the five arms in `mycelium-core/src/connection.rs`
  (`handle_connection`, the frame arms and the session's removal re-judge); `mycelium-core/src/tls.rs` (`mesh_checks`, `refuse_if_removed`, `refuse_if_client`,
  `refuse_if_revoked`); `mycelium-core/src/removal.rs` (`KeyStanding::count_handshake_refusal`, `RemovedSet::generation`);
  `src/agent/http/node.rs`, `src/agent/introspect.rs`.

## 205. Every TLS config is built on an explicit aws-lc-rs provider that offers X25519MLKEM768 first, and Mycelium installs it as the process default instead of ring (2.42.0, post-quantum PQ1)

**What changes.** Every rustls configuration Mycelium builds — the mesh's server and client configs and their
certificate verifiers, the gateway's (node-certificate and operator-certificate paths, and the gateway signing key),
the bulk fetch client and the federation edge's pinned client — is built with `builder_with_provider` on
`mycelium_core::tls::crypto_provider()`: rustls's **aws-lc-rs** provider with the hybrid group **`X25519MLKEM768`**
(X25519 + ML-KEM-768) moved to the front, then X25519, P-256 and P-384. Before, the mesh and gateway read the
**process-default** provider (`ring`, which Mycelium installed if nothing else had), and the bulk fetch and federation
clients named `ring` directly. Two PQ1 nodes, or a PQ1 gateway and a client that offers the group, now negotiate the
hybrid group; a peer that offers only classical groups (a node from before this release, most HTTP clients today)
negotiates X25519, as before. The wire (v12) and the certificates are unchanged, and so are **the signatures a node
verifies**: the provider carries exactly `ring`'s former verification set (`mycelium_core::tls::CLASSICAL_SIGNATURE_ALGORITHMS`),
not aws-lc-rs's own, which adds ML-DSA-44/65/87, ECDSA P-521 and ECDSA P-256/P-384 with SHA-512 — a P-521 chain is
refused as it was. **The keys a node signs with are unchanged too**: the provider's key loader refuses, at load, any key
`ring` did not load — ECDSA P-521, ML-DSA, RSA above 4096 bits (the verification set still accepts RSA signatures up to 8192
bits, as `ring` did: it verified RSA that large but loaded signing keys only up to 4096) — which aws-lc-rs's own loader
takes; a gateway given such
a key fails at configuration, as before.

**For an embedder.**
- **Your process default no longer reaches Mycelium's configs.** A provider you install first is still yours, and
  Mycelium never overwrites it, but the node's key-exchange floor no longer follows it — in either direction.
- **If you installed none**, Mycelium installs `crypto_provider()` (it installed `ring` before), the first time it
  builds a TLS config. Your own `ClientConfig::builder()` then uses aws-lc-rs and offers the hybrid group; so do the
  rustls-backed HTTPS clients reqwest builds after that point (on its rustls backend reqwest reads the process default
  when one is installed). **A rustls client built before that point is classical** (reqwest falls back to `ring`); call
  `mycelium_core::tls::install_process_default()` first in your `main` to cover it. **Mycelium's own reqwest clients
  are not covered**: the CLI's calls to its gateway and a node's LLM, A2A, MCP-bridge, egress and OIDC clients run on
  reqwest's default native-tls backend, whose key exchange is the platform library's (OpenSSL 3.5+ offers ML-KEM hybrids
  by default; older OpenSSL and macOS's Security.framework path do not). The `mycelium` binary calls
  `install_process_default` in `main`, which is harmless and does not change that; post-quantum plan row PQ1b.
- **Build dependencies.** `rustls` in `mycelium` and `mycelium-core` now enables `aws_lc_rs` and `prefer-post-quantum`
  and no longer `ring`: `ring` is no longer the provider Mycelium's configs use. aws-lc-rs was already compiled in every
  `tls` build (tokio-rustls's default features); `ring` is still compiled (rcgen, and Mycelium's own P-256 signing,
  AES-GCM and one SHA-256 call), and so is rustls's `ring` provider in a build with reqwest (its
  `rustls-tls-manual-roots`, for reqwest's own fallback). There is no feature to go back
  to `ring`: a feature any crate in your tree could enable would lower every node's floor without your knowing.
- **FIPS.** Enable rustls's `fips` feature in your build; aws-lc-rs then offers only approved groups, and
  `X25519MLKEM768` is one of them (its ML-KEM share comes first), so it stays first. X25519 is not: a pre-PQ1 peer,
  which sends an X25519 key share first, reaches P-256 through a HelloRetryRequest (one more round trip). A `fips` build
  does not make Mycelium FIPS-validated: its direct `ring` uses (the consent key's P-256 signing, the erasure helper's
  AES-GCM, one SHA-256 digest) are not FIPS-module code. A provider of your own (an HSM, another library) cannot be
  given to the node yet.

**What it claims, exactly.** Post-quantum *confidentiality in transit* for sessions that negotiate the hybrid group.
Identity, authority and signatures stay classical (Ed25519; P-256 for consent keys) until PQ3. Not "post-quantum
secure".

**Will the compiler tell me?** **No.** No public signature changes; it is a behaviour change at the handshake. New public
items: `mycelium_core::tls::{crypto_provider, install_process_default, is_hybrid, CLASSICAL_SIGNATURE_ALGORITHMS,
HYBRID_KEY_EXCHANGE}`; under `test-support`,
`mycelium_core::tls::{handshake_in_memory, Negotiated}`.

**Migration.** None for a fleet; mixed fleets connect on X25519 until both ends are upgraded. A packet-capture rule or a
middlebox that inspects the `ClientHello`: the first key share is now an `X25519MLKEM768` share (1216 bytes: the
1184-byte ML-KEM-768 key and X25519's 32), so the `ClientHello` grows by about 1.2 KB and may span two TCP segments.

- ***Check:*** `cargo test -p mycelium-core --features tls --lib tls::provider` (the mesh both ways, the gateway on both
  certificate paths, a classical-only peer on X25519); `cargo test -p mycelium-core --features tls --test
  tls_process_default` (a classical process default installed first does not lower the mesh, and is left as it was);
  `cargo test -p mycelium-core --features tls --lib tls::provider::tests::a_p521` (a P-521 / ECDSA-SHA512 chain refused,
  as on `ring`); `cargo test -p mycelium-core --features tls --lib signing_key` (a key `ring` did not load refused at
  load, those it did still loading); `cargo test -p mycelium-core --features tls --test tls_install_default`;
  `cargo test --lib --features tls,gateway hybrid_group` (the bulk fetch and the federation edge).
- **Code:** `mycelium-core/src/tls/provider.rs`; `build_rustls_configs`, `gateway_server_config_from_pem`,
  `live_gateway_server_config` and `ensure_crypto_provider` in `mycelium-core/src/tls.rs`; `main` in `src/main.rs`;
  `src/agent/bulk.rs`;
  `src/federation/pinning.rs`.

## 206. A control lane's yield is counted once (2.43.0, #944)

**What changes.** `SystemStats::control_lane_yielded` (`GET /stats` `control_lane_yielded`, and with `metrics`
`gossip_control_lane_yielded_total`) counts lanes closed because the peer's data writer is not connected. Two parties
close a lane for that reason and both counted: the lane's own task, at its yield tick or its check before a batch, and a
control frame's `ControlLane::may_open`, which evicts a live lane it finds beside an unconnected data writer (#832's
review, F2). They could meet one lane: the task counted and, while it ran its stop path, its entry stayed live in the
map, so a control frame counted it again (window a); or `may_open` counted and evicted it while the task was past its
`select!` and before its own check, which then counted too (window b). Either way one yield read 2. And a lane that
stopped for another reason — idle, a failed connect or write, a closed queue — kept its entry live through its stop
path too, so a control frame that met it there beside an unconnected data writer counted a yield it never made (the
likely real case: the peer drops, the lane's write fails, the data writer goes into its backoff, and a cancel arrives).

Now each lane carries one flag, `WriterEntry::yielded: Arc<AtomicBool>`, made with the lane's claim and shared with its
task as `connected` is. It means "this lane's ending is accounted for", and it is claimed once: by the lane's yield (its
tick or per-batch check, `swap(true, AcqRel)`, counted); by its task as it leaves its loop for any other reason
(`store(true, Release)` before the stop path, with no await since the loop chose to stop; not counted); or by
`may_open`, which removes the lane's entry and counts against the entry it removed, outside the map's `compute`
closure, so a retried closure never counts. So `control_lane_yielded` counts **lanes closed beside an unconnected data
writer, each once** — a lane `may_open` evicts as a just-claimed entry whose task never ran included, and a lane whose
own stop and `may_open`'s eviction meet in the instant between its loop's choice and its claim counted once, as
`may_open`'s. The figure reads at most the old one. What the lane and the data writer do — when a lane yields, what it
drops, when it is evicted — is unchanged. A data writer's flag is set as it stops and never read.

**Will the compiler tell me?** **Yes**, for code that builds these by struct expression or calls them positionally:
- a `mycelium_core::writer::WriterEntry` literal — add `yielded: Arc::default()`;
- a direct call of `mycelium_core::writer::run_peer_writer` — it takes `yielded: Arc<AtomicBool>` after `connected`
  (pass `Arc::default()` for a data writer); `get_or_spawn_writer` is unchanged.

No, for the counter: it reads lower, by the over-counts — the yields it counted twice, and the stops it counted as yields
(a lane that stopped idle, on a failed connect or write, or on a closed queue, met by a control frame on its stop
path).

- ***Check:*** `cargo test --lib --features test-frame-filter control_lane_tests::a_yield_` — the tick counts first and
  a control frame meets the stopping lane (`a_yield_the_tick_counted_is_not_counted_again_by_a_control_frame`), and a
  control frame counts first while the tick is past its `select!`
  (`a_yield_a_control_frame_counted_is_not_counted_again_by_the_tick`); each read `yielded` = 2 before the fix, 1 after.
  The per-batch site: `a_yield_a_control_frame_counted_is_not_counted_again_by_the_batch_check` (2 with that site's
  claim removed). A lane that stops for another reason: `cargo test -p mycelium-core --lib not_counted_as_a_yield`
  (`a_lane_that_stops_idle_is_not_counted_as_a_yield`, `a_lane_whose_write_failed_is_not_counted_as_a_yield`), each
  read 1 before the stop path claimed the flag, 0 after.
- **Code:** `mycelium-core/src/writer.rs` (`WriterEntry::yielded`, `run_peer_writer`'s two yield sites and its stop path,
  `claim_or_spawn`); `mycelium-core/src/control_lane.rs` (`ControlLane::may_open`). Tests: `src/control_lane_tests.rs`.

## 207. Under `sync_mode = "flush"` the connection reader queues each received record and does not wait for its sync; quorum evidence the store refuses is not persisted (2.43.0, identity-and-lifecycle §9 O11, PR 2)

**What changes.** Under `sync_mode = "flush"` a node's connection reader — the task that reads one peer connection's
frames — applied each received record (a `Data` or `SignedData` frame, an anti-entropy entry), handed it to the WAL
writer and then **waited for that record's sync** before it read the next frame; the quorum-evidence record it writes
for a signal (`sys/quorum/{kind}/{sender}`) did the same. Nobody read the answer (it was discarded), but the wait was
real: with §170's group commit a serial reader still paid one sync per record, so every frame behind a burst on one
connection — a provider's reply behind its gossip, among them — waited for the burst's syncs one by one, and a
worst-case anti-entropy chunk took a sync per entry. The reader now **queues** the record with a blocking send and goes
on to its next frame; it does not await the record's acknowledgement (`WalHandle::append_inbound` and the new
crate-internal `append_queued`, `mycelium-core/src/persistence.rs`; `connection.rs`). The evidence of a control kind or
of `rpc.result` is unchanged: since §126's M4 (and §169 for `rpc.result`) its append runs on a task of its own, off
the reader.

What holds as before:
- **Every applied inbound record is still synced under `flush`:** the writer syncs each batch that holds an append
  before it answers any member, and the reader's records are members like any other — they now share a sync with what
  is queued beside them instead of each taking one.
- **Apply, then hand to the WAL**, in that order; the apply-to-append window still closes at the enqueue, so a
  replica-sync answer (`sync()` on the same channel, behind the record) is unchanged.
- **Backpressure is kept, within a bounded lead:** every reader takes a share of one **inbound lead** before it
  queues a record — half the writer's channel (`2 × snapshot_wal_threshold`, at least 512: 20 000 records by
  default) — and the record gives it back only after its batch has synced (or failed, or been refused). So a slow
  disk still slows the receive path, the readers together are never more than the lead ahead of the disk, and the
  other half of the channel stays free for the node's own fire-and-forget writes (`kv_set`, the mailbox,
  consensus's ballots), which would otherwise be dropped and stop the node claiming the replica-sync rung. A reader
  that reaches the lead waits, counted: `WalHandle::inbound_lead_waits` and, with `metrics`,
  `gossip_wal_inbound_lead_waits_total`.
- **A failed write or sync** of those records is counted in `dropped_appends` and poisons the writer, as for any member
  of a failed batch (§170); a node that has lost one stops claiming the replica-sync rung, as before.
- **No acknowledgement and no receipt changes:** the reader's wait was never an answer to anyone.

What is different: a `flush` node may read, apply and forward its next frames **before** the records ahead of them on
that connection are on its disk — within the bounded lead, where it used to be one record per connection. A
crash in that interval loses those records from this node's disk, as a crash in the one-record interval did before;
they are other nodes' writes, which anti-entropy re-sends, and this node's quorum evidence, which the next signal of
that kind from that sender writes again. What `flush` promises a **write** — `kv_set_async`, `append_acked`'s
`OnDisk`, `kv_set_requiring_sync` — is unchanged ([deployment § Persistence modes](../operations/deployment.md#persistence-modes)).

**And, found while enumerating the reader's appends:** the quorum-evidence write applied its record with no regard for
the store's answer, so at the live-entry cap (`max_store_entries`) evidence the store refused was still appended to the
WAL — a restart replayed what the node never held (the sibling of ER43's review, S1(b), which the `Data` arms already
kept) — and gossiped as this node's write. Now evidence the store refuses is neither appended nor gossiped; the store's
rate-limited cap warning reports the refusal, as for every other.

**Will the compiler tell me?** For behaviour, no — a change under `sync_mode = "flush"` (and, for the evidence, only at
the cap). For one shape, yes: `mycelium_core::persistence::WalMsg::Append` gains a field, `lead: Option<InboundLead>`, so
code that builds or exhaustively matches it (only a test standing in for the writer does) adds `lead: None` or `..`.
New: `WalHandle::inbound_lead_waits()` and `inbound_lead_cap()`; for a dependent crate's tests, `WalHandle::from_parts`
is now public under `test-support` (hidden).

**What you do.** Nothing. A `flush` node receiving bursts takes them in far fewer syncs. `peer_write_stall_timeout_ms`
(1 140 s by default) is still derived from the per-record figure; it is to be re-measured in its own change, and a
fleet may keep it as it is.

- ***Check:*** under a received burst on a `flush` node, `curl -s $NODE/metrics | grep -E 'gossip_wal_(syncs|batch_appends)_total'`
  — `batch_appends_total` grows by many records for each `syncs_total`, where the reader alone used to add one sync per
  record; `gossip_wal_inbound_in_flight` returns to zero between frames unless the readers are at the lead, and
  `gossip_wal_inbound_lead_waits_total` counts each time a reader reached it. In the tree:
  `cargo test -p mycelium-core --lib -- connection::tests::under_flush connection::tests::the_inbound_lead` and `cargo test --lib --features test-frame-filter --
  under_flush_the_reader_takes quorum_evidence_the_store_refuses`.
- **Code:** `mycelium-core/src/persistence.rs` (`WalHandle::append_inbound`, `append_queued`, `from_parts`);
  `mycelium-core/src/connection.rs` (`apply_inbound_then_append`, the signal arm's quorum-evidence write).

## 208. A cancelled A2A task reads `canceled` at its send, its stream and `tasks/get`; a stream's `working` is what a poll reads; a non-blocking send is refused (2.43.0, engineering review ER26)

**What changes.** Before, one A2A task cancelled while its skill ran had three readings (the review's R9-01, the
remainder after I4's PR 3a and #821): `tasks/cancel` answered `canceled` and removed the task's record, so `tasks/get`
answered `-32001` *task not found*; and the task's send — whose call the cancel had stopped, so its answer was the
stop's own text — was answered `completed`, with that text as its artifact, on the unary path and as the stream's
terminal event. A stream also said `working` while `tasks/get` read `submitted` (R9-02). Now the task table is the
gateway's one record of the task, and every answer is read from it after the write that decides it:

- **The cancel records `canceled`, and the record stays** (until the task table's five-minute expiry, as any task):
  `tasks/get` reads `canceled`; a second `tasks/cancel` answers `canceled` again; a pre-0.2 `tasks/send` under a
  cancelled id starts a new task, with a reservation of its own.
- **The send is answered what the record says when it ends** (`TaskReservation::settle`, which replaces `complete`):
  `canceled` where the cancel won — the unary result is the cancelled task, no artifact; the stream's terminal event
  is the status `canceled`, `final` (before 0.3 a `task_status_update` with `status.state` `canceled`) — whether the
  dispatch answered, failed or was refused. Its answer, if any, is discarded: the cancel said the task is cancelled
  here.
- **A send whose answer arrives once its cancel has begun waits until no cancel of the task is deciding, then is
  answered exactly what the record says.** The wait is the cancels' own: each one's durable write, which has no
  timeout of its own, and the provider's answer to the forward within 5 s and a second. The provider's `not_running`
  makes the task `completed` with the call's result (the cancel answers *"task already completed"*, as before). **Where
  the cancel leaves the record pending, the send gets the cancel's unknown, never a terminal state:** a cancel not
  recorded (the disk refused it, or its request ended first) keeps the task for a second cancel, as before; and an
  answer to the forward that is not known **no longer records the call's answer as the task's result** (#821's
  confirm round did, which read an unknown outcome as a result): the task is kept as it stood, the cancel answers
  `-32603`, and so does the send (before 0.3 an event with `error` `cancel_not_recorded` and no `status`; in 0.3 and
  1.0 a JSON-RPC error event). A later cancel that is recorded makes the record — and a send still waiting — read
  `canceled`. Two cancels of one task answer the same: each cancel's answer is read from the record.
- **A pre-0.2 re-send writes only over the completed record it re-sends** (or where there is none): it no longer
  overwrites a newer task's record under the same id after the first was evicted.
- **The SDKs report a cancelled task** (`mycelium-py`, `mycelium-ts`): `A2aClient.send` raises (rejects with)
  `TaskCanceledError`, an `A2aError` with `code` `0` and the task's id, where it returned `""` — the same as a completed
  task with no text. The TypeScript stream ends at the pre-0.2 event with no `status` (it skipped it and read on).
- **A stream records a state before it says it:** `working`, and `input-required` while its agent waits for a grant,
  move the task's record first, so a `tasks/get` after the event reads the same state; a status that would follow the
  task's end is not sent. A unary send's task reads `submitted` until it ends, as before.
- **A non-blocking send is refused by name** (decision D13; the review's R9-08): a 0.3 or 1.0 send with
  `configuration.blocking: false` or `configuration.returnImmediately: true` is refused `-32004` before anything is
  reserved or dispatched. It was accepted and served blocking. Asking to block, or saying nothing, is unchanged.

Each party promises only about itself: the gateway's answers are statements about its own record — never that the
provider stopped (that stays the cancel receipt's, `GET /stats` `call_cancel_receipts`) — and a cancel whose outcome
the gateway does not know is answered as unknown (`-32603`) to both its caller and the task's sender, never as a
negative.

**Will the compiler tell me?** For `/a2a` and the Rust crate, no — a behaviour change at `/a2a`; inside the crate,
`TaskReservation::complete` is replaced by `settle`, which returns what the record says (`Settled`), and nothing public
changes. **For `mycelium-ts`, yes:** `TaskStatusUpdate.status` is now optional (`status?: TaskStatus`), because the
pre-0.2 stream's "cancel not recorded" event carries none, so under `strictNullChecks` a caller that reads
`event.status.state` is refused by `tsc` — read `event.status?.state`, and treat an event with no `status` as the end.
`mycelium-py` returns plain dicts, so nothing there is caught by a type checker; its `send` raising
`TaskCanceledError` is a behaviour change.

**A2A's own names** (checked for the review's round 1): 1.0's `a2a.proto` (package `lf.a2a.v1`) spells the state
`TASK_STATE_CANCELED = 5`, as `/a2a` answers; its `SendMessageConfiguration` has `return_immediately` (JSON
`returnImmediately`) and no `blocking`, which 0.3's `MessageSendConfiguration` has — refusing `blocking: false` on a
1.0 send refuses a field 1.0 does not define, which is harmless.

**A later cancel reads its own forward** (the review's round 2): each forward's answer is kept, so a cancel after one
whose forward's answer was lost forwards again and decides by the provider's answer to that forward — `canceled` where
the provider confirms its stop — rather than answering unknown until the task's TTL. Where the provider has already
answered `stopped` or `not_running`, a later cancel sends no forward again and reads that answer; a concurrent cancel's
unknown never masks it. (#956, §211: a repeated forward's `not_running` is not decisive, and a provider answers a stop it
no longer keeps `forgotten`.)

**What you do.** A Python or TypeScript caller of `A2aClient.send` catches `TaskCanceledError` where it read `""` for a
cancelled task. A client that read a cancelled task's send or stream for a result reads `canceled` there now, as
`tasks/cancel` said; one that read `tasks/get`'s `-32001` as "cancelled" reads `canceled`. A send's HTTP timeout
shorter than the gateway's durable write plus about six seconds can expire while the send waits for its cancel. Drop a
non-blocking option, or stream the task.

- ***Check:*** cancel a running task, then read it: `tasks/get` answers `"status":{"state":"canceled"}`, and its send
  answered the same. In the tree: `cargo test --lib --features compliance,a2a -- a2a::er26_tests
  call_cancel_tests::a_cancelled_unary_send call_cancel_tests::a_cancelled_stream call_cancel_tests::a_streams_working`.
- **Code:** `src/agent/a2a.rs` (`TaskReservation::settle`, `TaskMark`, `handle_tasks_cancel`, `tasks_send_subscribe`,
  `SendRequest::current`); `src/agent/call_cancel.rs` (`CallSink::begin_deciding`, `decided`, `forwarded_class`, `decisive`).

## 209. A gateway opens its control lane to a provider when it dispatches a cancellable call, not at the call's cancel (2.43.0, #952)

**What changes.** Since §169 a gateway's control lane to a provider — the second connection that carries the
cancel-forward and its reply — opened with the cancel's own frame: its writer dialled TCP and ran the mTLS handshake
only then, inside bound 1 (identity-and-lifecycle I4, exit 4: the provider's stop within *F* of the cancel). On a
gateway whose runtime is saturated by its own work each await of that handshake waits its turn behind the ready tasks:
on CI a 2 317 ms connect made a 2 467 ms stop, outside *F* = 2 s (#952). The gateway now opens the lane when it
**dispatches a cancellable call** — a call it mints a `call:` mandate for (`gateway_mint_call_mandates`), through
`/mcp`, `/a2a` or its dispatch (`ControlLane::warm`, `mycelium-core/src/control_lane.rs`; `writer.rs`). **A warm-up
never occupies the lane's queue and never races the call it precedes:**
- it opens a lane only where the gateway's **data writer to the provider is live and connected**, so under a
  per-source cap of 1 it cannot take the slot the call's own data connection needs;
- where a lane writer to the provider is live — connected or still connecting — it does nothing;
- otherwise it spawns the lane writer **flagged** to connect at once, and enqueues nothing: no slot of the lane's 64,
  nothing counted `sent`, `full` or `dropped`, whatever stops the lane.

The lane so opened writes one frame, an empty `StateResponse` — a v12 frame, the answer to an anti-entropy probe whose
digests match — because a receiver closes an inbound connection whose first frame has not begun within
`handshake_timeout_ms` (10 s). At the provider it changes nothing but `gossip_anti_entropy_rounds_total` (one round
counted per lane opened, and per keepalive below) — so while cancellable calls flow, a provider's warm-ups keep that
counter rising, which can mask an anti-entropy stall there (`docs/operations/metrics.md`). **A warm-up on a live lane
stamps it** (#955's review, round 2): the lane's idle arm, finding a warm-up within its last idle window, writes another
empty `StateResponse` and re-arms instead of closing, so **a warm-up holds the lane open while cancellable calls keep
coming** (the keepalive also resets the provider's `inbound_idle_timeout_secs`). Once warm-ups stop it closes between 30 and 60 s
after the last one; with no warm-up at all, 30 s after its last frame, as before.

What holds as before: the rules that decide whether a lane opens (`control_lane = false`, a removed member, a refused
connect's 300 s backoff, never beside an unconnected data writer), the lane's depth of 64, its yield, its counters.

What is different: a lane is open toward a provider from a cancellable call's dispatch, not only while a cancel is
forwarded. Each counts against the provider's `max_connections` and `max_connections_per_source`, as §169 states for a
lane; the requirement is unchanged — allow 2 per node behind one source address, or set `control_lane = false` — but
it is now met routinely rather than at a cancel. A per-source refusal is met at the dispatch and backs the lane off for
300 s, as at a cancel.

**Not changed, stated** — a cancel's frame still meets an unopened lane, and its connect is inside bound 1, when:
- no cancellable call has been dispatched to that provider for a while and the lane carried nothing, so it closed — a
  warm-up holds the lane open while cancellable calls keep coming, and once they stop it closes **between 30 and 60 s
  after the last warm-up** (`writer_idle_timeout_secs`, 30 s: the first idle deadline after the last warm-up writes a
  keepalive and re-arms, the next closes) — until the next dispatch opens it again;
- the gateway had no connected data writer to the provider at the call's dispatch;
- the cancel is asked before the warm-up's own connect completes — it waits for the rest of that connect;
- a lane's eviction or reap raced a warm-up spawning its new writer and removed the writer's start-up flag
  (`ControlLane::forget_warm_ups`): that writer loses its warm start. Until its first frame or its first idle window it
  is live but unconnected, so a warm-up then only stamps it, and a cancel pays the connect, as before; if warm-ups keep
  coming, the first idle window's keepalive connects it — so coverage resumes only after one idle window
  (`writer_idle_timeout_secs`, 30 s by default).

The provider's lane back to the gateway still opens with its first answer (the receipt's latency, not the stop).

**Will the compiler tell me?** No. New: `ControlLane::warm` (public).

**What you do.** Nothing, where §169's per-source requirement already holds. A provider that receives cancellable
calls from many gateways holds one more inbound connection from each while they send.

- ***Check:*** on a gateway with `gateway_mint_call_mandates` on, after a client's call through `/mcp`, `curl -s
  $GATEWAY/metrics | grep -E 'gossip_control_lanes_connected|gossip_control_lane_sent_total'` — the gauge reads 1
  (it read 0 until a cancel) and nothing is counted sent (`SystemStats::control_lanes_open` and `control_lane_sent`
  in process). In the tree: `cargo test --lib --features compliance,a2a -- a_cancel_does_not_wait_for_its_lanes_connect
  a_lanes_warm_up_counts_nothing a_lane_opened_ahead_of_its_cancel` and `cargo test --lib -- control_lane_tests::warm_ups
  control_lane_tests::a_lane_stopped_in_its_warm_up control_lane_tests::no_warm_up`.
- **Code:** `mycelium-core/src/control_lane.rs` (`warm`, `take_warm_up`, `lane_tx`); `mycelium-core/src/writer.rs`
  (the warm start); `mycelium-core/src/outbound.rs` (`CountedRx::held_none`); `src/agent/gateway_caller.rs` (the
  dispatch's `warm`).

## 210. `dropped_frames` counts every frame lost between a received or local write and a peer writer; a relay into a dead shard has its own door (2.43.0, #953)

**What changes.** #954's `group`-mode failures showed a member that received a relayed vote and did not relay it, with
every loss counter at 0. Enumerating the doors between a received frame and a peer writer's queue found five that only
logged; they are now counted. Detection only: no forwarding decision reads a counter, and forwarding stays
unconditional.
- **`dropped_frames` rises where it did not before:** the forward of a received `Data`, previous-version `Data` or
  `SignedData` write refused by its gossip shard, full or dead (`connection::forward_kv_frame`); a local write refused
  by a dead shard (`framing::dispatch_encoded_try_send`, whose full refusal was already counted); and, in the shard
  worker, a copy no peer writer can take (a lost spawn claim) on the first lookup or the respawn, and a respawned
  writer closed at once. Its doc already said "internal forwarding" was counted; the forwarding arms did not count.
- **A new door, `forward_closed`:** a received signal's relay refused by a dead shard. In `/stats`
  `consensus_signal_drops` (per watched kind, so also `SystemStats::consensus_signal_drops`) and as the `/stats` total
  `signal_forwards_closed`.
- **A new non-loss count, `/stats` `signal_relays_hops_spent`** (`SignalHandlers::relays_hops_spent`): received signals
  not relayed because they arrived at TTL ≤ 1. Not a loss for a Cluster or Group signal other routes cover; possibly
  the only copy of an Individual frame addressed to another node.

**A clean shutdown counts none of them.** `shutdown()` (and the agent's drop) marks the gossip queues stopping
(`GossipTxs::mark_stopping`) before its shards are signalled, and the shard worker reads the node's stop: a shard closed,
a writer missing or closed because the node is stopping is not a loss. Traced: before this gate, a node shut down while
a peer streamed writes at it raised `dropped_frames` by 86 623 in one run (its readers took buffered frames after its shards
stopped); with it, none of the stop's closes is counted, while `Full` refusals during the stream still are, as
backpressure (`a_clean_shutdown_under_traffic_counts_none_of_the_stops_closes`). A shard that died while the node
runs is still counted, as before it was read in `dead_shards`.

**What is different for you.** `dropped_frames` can read higher at the same load: a node whose gossip shards fill under
received traffic now shows those forwards, and a `delta(dropped_frames) > 0` alert can fire where it did not. Scale
baselines (`tests/integration/baseline/*.csv`, `seed_dropped_frames`) are not comparable across this change. To tell a
dead shard from backpressure: `dead_shards` above 0, the log line "Gossip shard N … dead", and `forward_closed`.

**Will the compiler tell me?** No. New public items: `SignalDropDoor::ForwardClosed` (the enum is `#[non_exhaustive]`),
`SignalHandlers::count_hops_spent` / `relays_hops_spent`, `GossipTxs::mark_stopping` / `is_stopping`. `SystemStats` is
unchanged.

**What you do.** Re-baseline dashboards and alerts on `dropped_frames`, and the scale baselines; read the new door and
totals where you read the others.

- ***Check:*** `curl -s $NODE/stats | jq '{dropped_frames, signal_forwards_closed, signal_relays_hops_spent,
  doors: .consensus_signal_drops["consensus.vote"]}'` — the vote's doors include `forward_closed`. In the tree:
  `cargo test --lib --features test-frame-filter -- a_received a_forward_refused_by_a_shard_the_stop
  a_clean_shutdown_under_traffic shard_drop_tests` and `cargo test -p mycelium-core --lib -- relay_refused
  kv_forward_refused local_write_refused`.
- **Code:** `mycelium-core/src/connection.rs` (`relay_signal`, `forward_kv_frame`, the signal arm's TTL branch);
  `mycelium-core/src/framing.rs` (`dispatch_encoded_try_send`); `mycelium-core/src/outbound.rs` (`GossipTxs`'s
  stopping flag); `mycelium-core/src/signal.rs`; `src/agent/tasks.rs` (`run_gossip_shard`); `src/agent/lifecycle.rs`
  (`shutdown`).

## 211. A cancel's `not_running` is read only from a first forward; a provider answers a stop it no longer keeps `forgotten` (2.43.0, #956)

**What changes.** A provider keeps the stop records of its newest 1 024 stops (`STOP_RECORDS_KEPT`,
`src/agent/gateway_authority.rs`). Asked by a cancel-forward about a call it saw, that runs no longer and whose stop
record it does not hold, it answered `not_running` — *"it finished on its own"* — even where the call had been stopped
by an earlier forward and its record had aged out since. At `/a2a` that read a stopped task as `completed`: a first
cancel whose forward's answer was lost keeps the task with the send's answer (the stop's own text) parked (§208); a
second cancel forwards again, meets the evicted record, is answered `not_running`, and recorded the stop's text as the
task's result, answering `-32002` *"task already completed"* (#956). An agent promises only what it knows about itself,
so two changes, one at each party:

- **The provider** answers a new class, **`forgotten`** (`CancelClass::Forgotten`), where it saw the call, nothing runs
  under its term, it holds no stop record of it, **and** a stop record pushed since the call was first registered has
  been evicted — so a stop of it may have been among them. Where none has, its `not_running` stands: it would still find
  the record. (It counts the records it has pushed and evicted; a call's window remembers the count at its first
  registration. A scope whose window is no longer held answers `forgotten` too.)
- **The gateway** reads a `not_running` as decisive **only from the first attempt of the term's first forward**. A
  `not_running` answered to a cancel repeated after the term was revoked (`PendingRevoke::repeat`), or to a re-send within
  one forward (§9 O13), is read `Forgotten`: the earlier forward may have stopped the work and lost its answer, and a
  provider that predates `forgotten` answers that case `not_running`. This covers every door: `/a2a`'s `tasks/cancel`,
  `/mcp`'s `notifications/cancelled`, and `GossipAgent::cancel_call`'s receipt; it is counted under `forgotten` in
  `call_cancel_receipts`.

`Forgotten` is **not known**: never a negative, never a completion, and not decisive, so at `/a2a` the task is kept as
it stood and the cancel (and its send, if it waits) answers `-32603`, as for a lost answer — and so does every later
cancel, whose forward is a repeat too — until `A2A_TASK_TTL` (300 s) removes it.

**The cost, stated:** a call that really did complete on its own reads `forgotten` in three cases, each erring toward
unknown: its answer came on a repeat or a re-send; the provider evicted any stop record after the call registered —
even on the first attempt of the first forward (a provider doing more than 1 024 stops in the call's life); or the
call's window has ended and the provider's answer, which runs `sweep` after holding the revocation, reclaims it before
the check (`call_stop_may_be_forgotten` answers `true` for a window no longer held), where it used to answer
`not_running`. The rule is the one §208 adopted: an unknown outcome is never read as a result.

**The parked answer itself is not read for a stop.** The node's own stop bodies (`served_call::cancelled_body`) reach
`/a2a` as provider refusals, never as a completion, so they are never parked; a skill's reply to its lapse is its own
bytes, which the gateway cannot tell from a result.

**Wire.** `forgotten` is a new value of the cancel-forward answer's `class`. Every release that sends a cancel-forward
(2.41.0 on) reads a class it does not know as `delivery_unknown` (`read_answer`: `from_label(..).unwrap_or(DeliveryUnknown)`),
so a gateway older than this reads `forgotten` as unknown — never as `not_running`. What such a gateway's `/a2a` door
then does with an unknown is its own: 2.41.x and 2.42.0 recorded the parked answer as the result for any class (the
defect §208 fixed), so upgrade gateways to fix #956 there; the provider's answer does not make it worse. Wire v12 is
unchanged.

**A residual case with a provider that predates `forgotten`:** the first attempt of a term's first forward is still
decisive. If the revocation carried by the KV stops the work first and the provider evicts that stop's record before the
forward arrives, a predating provider answers `not_running` to that first attempt and `/a2a` records the parked answer
as a completion. A current provider answers `forgotten` there. Upgrade providers to close it.

**Will the compiler tell me?** No: `CancelClass` is `#[non_exhaustive]`, so a `match` over it already has a wildcard
arm, which now also takes `Forgotten`.

**What you do.** Read `CancelClass::Forgotten` (label `forgotten`) as not known, like `DeliveryUnknown`: cancel again
if you need a decided answer, or read the call's own result where you hold one. An A2A client reads a repeated
`tasks/cancel`'s `-32603` as §208 says. A dashboard over `call_cancel_receipts` adds `forgotten`.

- ***Check:*** in the tree: `cargo test --lib --features compliance,a2a -- a_provider_that_evicted_a_stop
  a_repeated_cancel_call_after_the_stop_was_evicted a_not_running_answered_to_a_re_send a2a_a_repeated_cancel
  a_stop_evicted_since_a_calls_registration a_repeated_forwards_not_running_reads_forgotten`.
- **Code:** `src/agent/call_cancel.rs` (`CancelClass::Forgotten`, `answer`, `read_repeat`, `forward_once`, `forward`);
  `src/agent/gateway_authority.rs` (`call_stop_may_be_forgotten`, `stops_pushed`, `stops_evicted`,
  `CallWindow::stops_at_registration`); `src/agent/call_issuer.rs` (`PendingRevoke::repeat`); `src/agent/a2a.rs`
  (`handle_tasks_cancel`).

## 212. A received signal is relayed with at most this node's own `default_ttl` hops, as a received write is (2.43.0, #960)

**What changes.** A node's connection reader clamps a received `Data` or `SignedData` write's hop budget to the node's
own `default_ttl` before forwarding it (`update.ttl.min(max_ttl)`). It did not clamp a `Signal`: it relayed one at
`ttl - 1` of whatever TTL arrived, so a peer — a node configured with a larger `default_ttl`, or a frame built by hand —
could make a signal flood further than the node would let a write go. Now the `Signal` arm clamps the same way
(`mycelium-core/src/connection.rs`, `handle_connection`): a signal arriving with more hops than this node's
`default_ttl` is relayed at `default_ttl - 1`, and at `default_ttl = 1` is delivered (if admitted) and relayed to no
one — counted, as a signal that arrived with its budget spent is, in `signal_relays_hops_spent` (§210). Each clamp is counted: `/stats` `signal_ttl_clamped`, metric `gossip_signal_ttl_clamped_total` (detection, not
prevention: the clamp is what limits the relay) — never a frame addressed to this node, which ends here (#162) and
whose budget limits no reach.

**Why.** A node's `default_ttl` is its own promise about how far it relays. A peer's TTL is the peer's request, which
the node is free to limit; it does not bind the node. This is the reading the write path already had.

**What does not change.** The clamp limits reach; it filters nothing by scope. Every signal with hops left is still
relayed, whatever its scope and whether or not this node admits it, with the same forward hint; Individual-scope
forwarding stays unconditional (`docs/wiki/dev/architecture/runtime-invariants.md`). Admission, shedding and delivery
are unchanged. **In a fleet where every node has the same `default_ttl` nothing changes**: every originator emits at
its own `default_ttl` (`mycelium-core/src/ops.rs`), so a received signal never carries more hops than the receiver's
budget, and the clamp never binds (`signal_ttl_clamped` stays 0).

**The mixed fleet.** A sender with a larger `default_ttl` than a relay loses reach at the first smaller-TTL hop: from
there the signal travels at most the relay's `default_ttl - 1` further hops. An `Individual` frame to a node more hops
away than that, with no direct route, is no longer carried by the flood fallback past that horizon — it was before, on
the sender's budget — so an RPC or a consensus promise across such a fleet can now fail to arrive where it did. A KV
write was already bounded this way and is repaired by anti-entropy; a signal has no repair. The default is `5`, and
`GossipConfig::auto()` (or a `default_ttl` of 0 set in code) derives `max(5, ⌈log2(N+1)⌉)` per node from the node's
own bootstrap list (`N = bootstrap_peers.len() + 1`), so identical config gives a mixed fleet once any node lists 31 or
more bootstrap peers (it derives 6 or more; a node with a shorter list derives 5) — set `default_ttl` explicitly there
(`docs/operations/tuning.md`, invariant 4). A `GOSSIP_DEFAULT_TTL=0` in the
environment derives the same way only for an embedder that calls `apply_env_overrides` and then `GossipAgent::new`
without `validate()`; `load_from_file` and the `mycelium` binary validate, and `validate()` refuses a `default_ttl`
of 0 (`docs/reference/configuration.md`, caveat Z). No example or companion config in the tree makes such a mix: the one
`auto()` outside tests, `examples/federation_node.rs`'s PKI issuer, starts a node that mints the CA and never joins a
mesh.

**Will the compiler tell me?** No. New: `TransportBounds::count_signal_ttl_clamped` and `signal_ttl_clamped`
(`mycelium_core::bounds`, additive).

**What you do.** Give every node of a fleet the same `default_ttl`, or raise the smaller ones to the reach the fleet
needs. Read `signal_ttl_clamped` on each node: a non-zero, rising count names a node that receives signals from a
peer with a larger budget.

- ***Check:*** `curl -s $NODE/stats | jq .signal_ttl_clamped` — `0` in a fleet that shares one `default_ttl`. In the
  tree: `cargo test --lib -- a_received_signal_is_relayed_with_its_ttl_clamped a_signal_within_this_nodes_ttl
  a_signal_clamped_to_one_hop a_previous_version_write_is_forwarded a_signed_write_is_forwarded_with_its_ttl_clamped`
  (the last under `--features tls`), and `--features gateway -- the_signal_ttl_clamp_count_is_on_stats`.
- **Code:** `mycelium-core/src/connection.rs` (the `Signal` arm); `mycelium-core/src/bounds.rs`
  (`TransportBounds::signal_ttl_clamped`); `src/agent/http/node.rs` (`/stats`). Tests: `src/lib_tests.rs` (the #960
  block beside `test_inbound_ttl_clamped_to_max`).

## 213. Four small behaviour fixes in the core crate: a mailbox watcher stops while blocked, a failed span collection keeps its batch, a local delivery writes quorum evidence, a restart retracts a locality it no longer has (2.43.0, engineering review ER38)

**What changes.**

- **A mailbox watcher stops when its handle drops or the node shuts down, even while it waits for room in a full
  channel** (R7-04). Each drain was awaited to completion before the watcher looked at its cancel, so a watcher
  blocked handing an event to a full in-process receiver kept delivering — including entries written after the
  handle was dropped — for as long as the receiver was read. The drain now races the cancel and the shutdown
  (`src/agent/mailbox.rs`, `mailbox_task`): an event not yet handed over stays in the store for the next owner, and
  one handed over is deleted as before. The acked (gateway) stream shares the loop.
- **`SpanCollector::collect` reads the journal before it drains the tap** (R9-05). A journal read error returned
  `Err` after the tap's copies and the sink's drop counts had been taken, so those spans and counts were lost. Now
  the error is returned with nothing taken: the next successful `collect` returns them.
- **A signal this node delivers to itself writes `sys/quorum/{kind}/{self}`, as a received one does** (R10-10).
  Only the receive path wrote quorum evidence, so `quorum_persistent` and `last_signal_persistent` never counted a
  node's own emissions unless a peer wrote them back. Every local delivery (`emit`, `emit_ordered`, `emit_async`,
  `emit_request` and `emit_signal_control` to this node) now writes it through the helpers the receive path uses
  (`ops::apply_quorum_evidence`), under the same gates: the kind is worked on here or was asked about, the per-pair
  one-second rate limit and the per-kind sender cap — including a reply the RPC interceptor claims, which the receive
  path already counted. The store is written first; the WAL hand-off is the receive path's for a control kind or
  `rpc.result` (a spawned append), and otherwise queued with `append_try`, since an emitter cannot wait.
- **A node with no `locality_path` withdraws its own `cap/{self}/locality/self` wherever it appears** (R11-05). After
  an ungraceful stop, a restart with the locality removed from the configuration kept the old entry — start wrote the
  key only when one was configured, and the key has no refresh to age out — so peers and this node's own cache read
  the old locality. The entry comes back from the node's own store when it persists, and from its peers by
  anti-entropy after start when it does not (the default). The node now withdraws it at start and whenever one lands
  in its store afterwards, with a tombstone stamped after the record it replaces (the record's stamp may be ahead of
  the new run's clock). A peer's copy is applied, then superseded; nothing is refused. (A graceful shutdown already
  removed the key: the `cap/{self}/` sweep includes it.)

**What does not change.** No wire, key or format change. A mailbox delivers at most once to the in-process receiver,
as before; quorum evidence is still soft state, and a relay still writes none. `max_turns` (R12-05, decision D5) is
not changed: the doc comments now say what the code does — turn N is the final answer, `max_turns = 0` is the same
as 1 — and a test pins it.

**Will the compiler tell me?** No.

**What you do.** Nothing, unless you relied on a dropped `MailboxHandle`'s watcher draining into a receiver you kept
— hand the receiver over with the handle, or open a new mailbox. A `quorum_persistent` threshold that excluded the
reading node now counts it when it emits the kind itself.

- ***Check:*** `cargo test --lib --features tls,metrics,a2a,llm,test-frame-filter -- a_dropped_handle_stops
  shutdown_stops_a_watcher shutdown_stops_an_acked_stream a_failed_journal_read a_local_delivery_writes
  a_claimed_reply_delivered_here a_restart_without_a_locality a_stale_locality max_turns_n_makes`.
- **Code:** `src/agent/mailbox.rs`, `src/span_export.rs`, `mycelium-core/src/ops.rs` and `connection.rs` (the shared
  evidence helpers), `src/agent/lifecycle.rs`,
  `src/agent/state_machine.rs` (doc), `mycelium-guardrails/src/policy.rs` (doc and clause text).

## 214. Small fixes in the companions: a model query's range keeps both bounds; an Ollama error reply keeps the last-good ad; a repeated profile key replaces in either order; a held empty artifact crosses the mesh; activation placeholders expand once; uninstall removes the rendered copy (2.43.0, engineering review ER38, PR B)

**What changes.** Each was a defect against the item's own doc; nothing is a new promise.

- **`ModelQuery::constraints` (mycelium-reason, R9-04).** The constraints were folded into one `CapFilter`, which keeps
  one constraint per attribute, so a range on one attribute (`ctx_window ≥ 16384` and `≤ 1000000`) kept only its last
  bound and admitted an 8192-token provider. The router now resolves `llm-meta/{model}` by name and keeps a provider
  only when its ad satisfies **every** constraint; a constraint on an attribute the ad does not carry fails, as it did.
- **`OllamaProbe::probe` (mycelium-reason, R9-07).** A non-2xx reply to `/api/ps` is `OllamaError::Http`, and a reply
  with no `models` array is `OllamaError::Parse`; before, either read as "nothing loaded" — a warm model probed cold —
  and `spawn_meta_refresher` re-advertised it cold. Now the refresher logs the failure and the last-good ad stands, as
  its doc says. An empty `models` list is still a cold model.
- **`ModelProfile::set` / `with` (mycelium-reason, R9-11).** A key is held in one place: a correctly typed
  `ctx_window` / `family` clears an earlier value of that key in `extra`, and a value of another type clears the typed
  field. The later value is the one advertised, in either order ("a repeated key replaces the earlier value").
- **`ModelDependency::await_ready` (mycelium-reason, R6-07).** The last nap is what is left of the timeout, not a whole
  250 ms period, so the wait ends at its deadline.
- **`pull_artifact` and the mesh fetchers (mycelium-wasm-host, R13-06).** `artifact.fetch` answers empty both for "not
  held" and for a held zero-byte artifact; for the one id whose bytes are empty, an empty reply is now checked with
  `artifact.size` of the same peer, and a held empty artifact is returned. No reply changes: an older responder
  answers `artifact.size` already.
- **`SystemResourceProbe::available_disk_bytes` (mycelium-wasm-host, R12-07).** A relative path whose first component
  does not exist — the stem's default placement root is the relative `artifacts` — read `None` (unmeasured, so the
  headroom check was skipped until the first install created the directory). It is made absolute first, and measures
  its nearest existing ancestor as an absolute path does.
- **Activation placeholders (mycelium-wasm-host, R14-05).** `{path}`, `{dir}`, `{artifact}`, `{ns}`, `{name}` and
  `{rendered}` are expanded in one left-to-right pass: text a placeholder inserts is never expanded again (a placement
  directory named `{name}` stays as named).
- **Uninstall of a blob (mycelium-wasm-host, R14-06).** `BlobInstalled::uninstall` removes the activation's
  `{path}.rendered` copy with the placed file, under the same check that the install still owns the path. A stop
  (`retire`) keeps both, as before.

**Will the compiler tell me?** No. New: `mycelium_wasm_host::activation::rendered_path` (additive).

**What you do.** Nothing, unless you relied on a defect: a query that passed two constraints on one attribute now gets
both; code that read `OllamaModelState` from a failing daemon now sees `Err`.

- ***Check:*** `cargo test -p mycelium-reason --features llm,gateway,ollama -- the_wait_ends_at_its_deadline
  a_repeated_reserved_key a_range_on_one_attribute_keeps_both_bounds an_error_from_the_process_list`;
  `cargo test -p mycelium-wasm-host --lib -- a_relative_unborn_placement_path a_held_empty_artifact
  a_placeholder_inside_an_expanded_value uninstall_removes_the_rendered_copy`.
- **Code:** `mycelium-reason/src/{resume,route,ollama}.rs`; `mycelium-wasm-host/src/{resources,mesh_source,activation,runtime}.rs`.

## 215. A filter's `max_age` bounds every local entry point that takes it, not only `resolve` (2.43.0, engineering review ER35)

**What changes.** `CapFilter::max_age` (set with `with_max_age`) was applied by `resolve`, `resolve_for_caller`, the
requirement paths (`watch_requirement`, a requirement's opacity, `suggest_leader_with_requirements`) and everything
else that resolves through them — but not by the wiring and demand surfaces, nor by `watch_capabilities`' own
re-reads (its first snapshot is `resolve`'s, so it disagreed with itself). Now every local entry point that takes the
filter drops a `cap/` or `gcap/` advertisement older than it: `resolve_wiring`, `resolve_wiring_with_locality`,
`watch_wiring`, `signal_wired_via`, `signal_wired_via_locality`, `demand`, `watch_demand` (its providers) and
`watch_capabilities`. **A group projection (`gcap/`) is judged against `max(max_age, 2 × its own refresh
interval)`**: the library rewrites a projection every 60 s (`GCAP_REASSERT_INTERVAL`), a cadence the caller does not
set, so its age inside that cycle says nothing about the member's health — with a 20 s `max_age` a healthy group would
otherwise drop out for about 40 s of every minute; twice the interval tolerates gossip delay and one late tick. A `cap/`
advertisement is judged against `max_age` as given, since its interval is the advertiser's, matched by the 4–6×
guidance. The three standing watches also wake at the bound, as `watch_requirement` has since ER15
(§148), so a provider that goes quiet is reported gone once it is past the bound, with nothing written. One function,
`past_max_age` (`src/agent/capability_ops.rs`), is now the rule every one of them reads.

**Why.** Decision D12: the bound is the caller's own acceptance criterion — the promisee assessing the promises it
reads — so it holds wherever that caller reads, and it is not imposed on peers. Before, a caller that resolved,
then dispatched, could dispatch to a provider `resolve` had just refused (R10-04).

**What does not change.** `max_age` is still not gossiped (`#[serde(skip)]`): a stored requirement (`req/`), a
group's `requires` (read from `cap-group/{group}` as gossiped) and a filter decoded from a gateway request carry
none, so a group member judges its `requires` by the `kv.expiry` window alone — unchanged, and now stated on
`CapabilityGroupDef::requires`. Demand's *demanding* side is a requirement, not an advertisement, and keeps its own
freshness. A filter without `max_age` reads exactly as before, and every reader still drops an advertisement older
than three refresh intervals.

**Will the compiler tell me?** No.

**What you do.** Nothing, if you meant the bound. If you set `max_age` for `resolve` and passed the same filter to a
wiring, dispatch or demand call expecting the wider view, pass a filter without it there.

- ***Check:*** `cargo test --lib -- watch_expiry_tests` — `every_snapshot_entry_point_honours_the_filters_max_age`,
  `every_standing_watch_follows_its_filters_max_age`, and the contract pin
  `a_groups_requires_carries_no_max_age_to_its_members`.
- **Code:** `src/agent/capability_ops.rs` (`past_max_age`), `src/agent/wiring.rs` (`wiring_snapshot`),
  `src/agent/demand.rs` (`demand_snapshot`), `src/agent/capability_handle.rs` (`watch_capabilities`, `watch_wiring`,
  `watch_demand`), `src/agent/emergent_groups.rs` (the `requires` wake); the contract on `CapFilter::max_age`
  (`src/capability.rs`).

## 216. A capability-authorization policy signed by a configured authority is enforced at every resolver door, not only `resolve` (2.43.0, engineering review ER35 PR B)

**What changes.** A `sys/capauthz/{ns}/{name}` policy (set with `set_capability_authz` or
`set_capability_authz_via_consensus`) was enforced only in `resolve` / `resolve_for_caller`, though `capauthz`'s module
doc, `set_capability_authz`'s doc and the shared-responsibility matrix said every resolver routes around an
unauthorised advertiser. Now:

- **A policy reaches beyond `resolve` only when signed by a configured capauthz authority.** A node names its
  authorities with `with_capauthz_authorities(authorities, external)` — the shape of `with_membership_authorities`:
  issuers verified through configured keys only (`verify_signed_by`, `Authenticity::Current`), never a client's and
  never the writer's own. The signature binds the path (`ns`, `name`), the roles, the issuer and the time. An operator
  holding an authority's key writes with `set_capability_authz_signed`; `set_capability_authz` (and the consensus path)
  signs only where an authority is this node's own member issuer (`member:{this node}`), and otherwise writes the
  unsigned record, as before. **With no authorities configured — the default — every door behaves as before:** every
  policy applies at `resolve` / `resolve_for_caller` only. One difference, a fix: `watch_capabilities`' re-read now
  has `resolve`'s reach, so it agrees with its first snapshot instead of re-adding, as `Added`, an advertiser `resolve`
  left out.
- **An authority-signed policy is applied at every door** through one gate (`AuthzRead`, `src/agent/capability_ops.rs`):
  the shared resolver behind the gateway's lookups (`/gateway/cap/resolve`, `shard/*`, `llm/call`, `llm/stream`),
  `/a2a` `tasks/send` and its agent card, sharding (`shard_for`, `emit_sharded`), `watch_requirement` and a
  requirement's opacity, `suggest_leader_with_requirements`, the state machine; wiring (`resolve_wiring`,
  `watch_wiring`, `signal_wired_via` and the locality variants, a group's `requires`), where a group's contributor is
  judged as an advertiser; demand (`demand`, `watch_demand`, `GET /gateway/demand`, so the provisioner);
  `watch_capabilities`' re-reads; the membership governor's eligibility, this node's own included; and the
  coverage-gap detector (a requirement served only by refused advertisers is a gap).
- **Any other policy keeps exactly its old reach** — `resolve` / `resolve_for_caller` only: an unsigned record; one
  signed by an issuer this node has not configured as an authority (an ordinary member's own key included); a bad
  signature or a copied path; one dated past the clock-drift bound (`max_clock_drift_ms`, else 300 s) in the future,
  refused here. A caller-facing read that meets one counts it on the new `cap_authz_unsigned_policies` (`/stats`,
  `SystemStats`), once per policy per read. So a forged record — which any member can write — reaches no further
  than before, and no upgrade or mixed-fleet step weakens what is enforced today.
- **Accounting** (`cap_authz_violations`): counted only at caller-facing reads — `resolve`, `resolve_for_caller`,
  `resolve_wiring`, a wired dispatch, the gateway's lookups and `/gateway/demand`, `/a2a` `tasks/send`, sharding and
  `demand`, `suggest_leader_with_requirements` and the state machine's Planning gate (one read across each loop) —
  each refused advertiser once per read, and warned at most once per 10 s per process. In the wasm host,
  `MeshRangedFetcher::candidates` and the `[[serve]]` tick read through `resolve`, so they count as callers too. The
  watches (whose re-read keeps `resolve`'s reach, so it matches its first snapshot), opacity, the group `requires`
  loop, the governor, the coverage-gap detector and the card apply the rule silently.

**Why.** The documented promise (WS-D / M6, D4–D5): enforce at resolve, detect at write. And the owner-signed-records
rule: a security-bearing record is signed by its owner and verified at read — an unsigned record is anyone's
imposition, not the operator's promise, so its reach is not widened (round 2 of #971's review, B1).

**What does not change.** Without a policy, without configured authorities, or in a build without `compliance`,
nothing. The advertisement still propagates (never a Layer I write guard).

**Not built, stated** (neither is a regression from before this change: every door beyond `resolve` was ungated, and
`resolve` behaves as before). **R2-1, replay:** an older authority-signed policy can be written back over a newer one.
**R2-2, tombstone:** deleting the policy opens every door again (absent means open). The fix for both: keep the last
verified value per path with a monotonic `issued_at_ms`, so a tombstone or junk changes nothing, journalled under
persistence. Built here: a policy dated past the drift bound in the future is refused and counted. `/mcp`
tools are outside capauthz: an MCP tool is not a `cap/` advertisement. **A fleet that mixes builds with and without
`compliance` routes differently per node**: a node without it reads no policy.

**Will the compiler tell me?** Yes for a `SystemStats` struct literal (it gains `cap_authz_unsigned_policies`); no
otherwise.

**What you do.** To widen a policy's reach, configure capauthz authorities on every node
(`with_capauthz_authorities`) and **re-issue every policy signed by one** (`set_capability_authz_signed`, or
`set_capability_authz` on a node whose member issuer is an authority), once every node runs this release; until then
a policy applies at `resolve` only, and `cap_authz_unsigned_policies` rises wherever a caller-facing read meets it. Re-baseline
dashboards on `cap_authz_violations` (now counted at caller-facing doors only, once per refused advertiser per read)
and expect `capability_coverage_gaps` to rise where a requirement's only providers are refused: that gap was real.
**Planned** (one MINOR later, the count-then-refuse precedent of identity-and-lifecycle §9 O3, O5, O6): on a node
**with authorities configured**, an unverified record is refused at `resolve` too — read as no record and counted.
Because an absent policy means open, that step needs its own decision on what an unverified record fails to (stated
in `owner-signed-records.md`); it is not taken here. A node with none configured keeps today's behaviour.

- ***Check:*** `curl -s $NODE/stats | jq .cap_authz_unsigned_policies` — `0` once every policy is re-issued. In the
  tree: `cargo test --lib --features compliance,a2a -- capauthz_door_tests`.
- **Code:** `src/capability.rs` (`CapAuthzAuthorities`), `src/agent/capauthz.rs` (`policy_record`, `read_policy`,
  `PolicyRead`), `src/agent/capability_ops.rs`
  (`AuthzRead`, `Door`), `src/agent/wiring.rs`, `src/agent/demand.rs`, `src/agent/capability_handle.rs`
  (`capability_watch_view`), `src/agent/membership_governor.rs`, `src/agent/emergent.rs`, `src/agent/a2a.rs`
  (`card_skill_ids`), `src/agent/http/caps.rs`.

## 217. Diagnostics that misled an operator say what happened: `connected_peers`, a cross-group timeout's `quorum_required`, a required capability's name, install progress, the wasm host's counters, an activation's recorded reason, Seatbelt's availability (2.43.0, engineering review ER36)

**What changes.** Each item is a figure or a message; nothing the node does with its data changes, except the last.

- **`GossipAgent::connected_peers()`** lists a peer only while its data writer holds a connected socket
  (`WriterEntry::connected`, set after the handshake — the flag the control lane has read since B1). It listed every
  entry of the writer table, so a peer that never accepted a connection — `connect_peer` to a dead address, a writer
  dialling or in its reconnect backoff — read as connected (R11-09). `SystemStats::cached_connections` and the gauge
  `gossip_peers_connected` keep counting **live writers**, dialling ones included; their documentation said "sockets",
  which they are not, and now says so (`docs/operations/metrics.md`; `/stats` never carried `cached_connections`).
  The federation release gate keeps its record of attempts: its *traces* leg (`assert_never_merged`) and its rogue-node
  check assert on `connected_peers` **and** on the crate-internal `writer_peers` — every writer table entry, connected
  or not, which is what `connected_peers` listed before.
- **`ConsensusResult::Timeout::quorum_required` from `cross_group_propose`** is the sum of each group's quorum
  (`cross_group_quorum(members, fraction)` per group), the figure its `votes_last_ballot` — the sum of each group's
  accepts — is compared with. It was the number of groups on the final timeout and on an acceptor-withheld one, and `0`
  on the cross path's `ballot_exhausted` and `unrecorded` timeouts (R11-08). Single-group `propose` is unchanged.
- **`PolicyViolation::RequiredCapabilityMissing`** and the `mycelium-guardrails` `strength_report`'s
  `require_capabilities` detail name each filter whole — `llm/chat where "context" >= 8000, schema_id = "chat/v2"` —
  not only `llm/chat` (R12-09), through the new `impl Display for CapFilter` (attribute constraints in key order, each
  name and text value quoted, then `schema_id`, then `max_age`; the ranking is not shown — it decides no match). The
  report now separates filters with `; ` (it was `, `). `mycelium wire-check`'s `unwired requirement` and
  `single provider` findings name the filter the same way, so two requirements on one capability that differ by a
  constraint read apart (a filter with no constraint reads `ns/name`, as before).
- **Install progress.** A component install's completion tick and a placed blob's reuse report the bytes in hand —
  the verified component's length, the placed file's length (`0`, unknown, if it cannot be read) — not the catalogue's
  `size_bytes`, a ranking hint that may be `0` or wrong (R12-08 and its R21 second site). So the provisioner's loading
  tier (`{ns}/loading`, `pct = 100`) is now advertised, until the install resolves, for a component install or a blob
  reuse whose catalogue line carries no size hint; it was skipped there (a `0` total means unknown).
- **`WasmHost::instantiations()` and `compiles()`** count only what succeeded: a refused instantiation (the memory cap,
  the linker, a start-up that trapped or ran out its deadline) or a failed compile is no longer counted (R20).
- **An activation's recorded reason** comes from the runner's typed outcome: `command_timed_out` only when the runner
  killed the command at its deadline — a command that printed "did not finish within" and exited is `command_failed`
  (R14-07) — and `reference_not_placed_yet` only for a reference with no placed file — a render whose I/O failed under a
  path containing "not placed" is `render_failed`.
- **The departure warning** (`mycelium_artifact_presence_unranked_departures_total`'s log line) names a third cause: a
  current stem that withdrew in rank before its `prov-shed` mark reached this node, within the documented bound (R19).
- **Seatbelt's availability (behaviour).** `activation_sandbox::assess`, and so the `stem.activation_confined` and
  `stem.activation_egress` guarantees and every confined activation, asks whether Seatbelt can apply a profile —
  `sandbox-exec` launching `/usr/bin/true` under an allow-all profile — not only whether `/usr/bin/sandbox-exec` exists.
  A stem that is itself inside a Seatbelt sandbox, where `sandbox-exec` fails `sandbox_apply: Operation not permitted`
  (status 71), read `enforced` and recorded each confined activation as `command_failed`; it now reads `not_configured`
  and refuses each `confinement_unavailable`, before anything runs (R15-02, R16). Either way nothing ran unconfined.
  **One answer per process, kept only when definitive:** a launch that ran and exited with a status code (zero or not),
  or a missing launcher, is kept for the process's life; a launch that ran out its 30 s, never started (`EAGAIN`,
  `EMFILE`), was killed by a signal, or whose probe panicked is *no answer* — Seatbelt reads unavailable for now and is probed again no sooner than 60 s later (measured through
  `sim_seam::mono_now_ns`). The probe never runs on an async caller's thread: `mycelium-stem` settles it with
  `activation_sandbox::settle_seatbelt()` (`spawn_blocking`; a second caller waits for the probe in flight) before it
  registers its guarantees, and an unsettled
  `assess` starts it on its own thread and reads unavailable for now. **The guarantees and the behaviour read the same
  answer:** both guarantees now resolve when they are read, not once at construction, from the answer `prepare_with`
  reads. Code that embeds a stem calls `settle_seatbelt().await` before `Stem::start`. **`Stem::activation_confinement()`**
  is assessed when it is read, from the same answer, and returns a `Vec` (it returned `&[…]`, the reading taken at
  start, which kept a refusal read before the answer settled for the stem's life) — **a source break**: a slice pattern
  over it adds `.as_slice()`.

**Why.** Each figure was compared with another, or read as a cause, by an operator or a test: a connection list that
names peers bytes never reached, a "required" that counts groups beside a sum of votes, a refusal that does not say
which constraint held, a reason read from a command's own stderr.

**What does not change.** What resolves, what commits, which activations run and what they may reach. The federation
gate's *traces* leg reads both records: `connected_peers` (held connections) and `writer_peers` (every attempt).

**Will the compiler tell me?** Only for `Stem::activation_confinement()`, which returns `Vec` where it returned a slice.
New, additive: `impl Display for CapFilter`, `activation_sandbox::settle_seatbelt`. Changed in meaning: `connected_peers()`,
`Timeout::quorum_required` on the cross path, the `RequiredCapabilityMissing` text, the `strength_report` detail,
`instantiations()` / `compiles()`, the two recorded reasons, Seatbelt's `assess`.

**What you do.** A readiness check written as "the peer is in `connected_peers()`" now waits for a handshake — usually
what it meant. Code that parsed `RequiredCapabilityMissing`'s text as `ns/name` reads the prefix before ` where `.
Alerting on `quorum_required` for a cross-group timeout compares it with `votes_last_ballot` as for a single group. A
stem started inside another sandbox on macOS shows its confinement as `not_configured`: run it outside that sandbox.

- ***Check:*** `cargo test --lib -- a_writer_that_never_connected_is_not_listed_as_connected
  a_cross_group_timeout_reports_the_sum_of_the_groups_quorums a_missing_required_capability_is_named_with_its_constraints
  a_filter_displays_every_constraint_it_matches_on an_attribute_name_is_quoted two_unwired_requirements_on_one_capability
  two_meshes_never_learn_each_other`; `cargo test -p mycelium-guardrails --
  report_names_each_required_capability_with_its_constraints`; `cargo test -p mycelium-wasm-host --
  an_installs_completion_reports_the_bytes_it_has_not_the_catalogue_hint
  a_refused_instantiation_and_a_failed_compile_are_not_counted an_exit_that_prints_the_timeout_phrase
  a_render_io_failure_under_a_path_saying_not_placed the_seatbelt_probe_tells_an_answer_from_no_answer
  a_spawn_failure_is_not_kept_as_the_answer a_timed_out_probe_is_not_rerun_inside_its_backoff
  the_guarantee_and_prepare_read_one_seatbelt_answer a_second_settle_waits_for_the_probe_in_flight
  settle_reads_a_probe_that_finished_after_its_first_read a_panicking_probe_leaves_no_probe_in_flight
  a_signal_killed_launch_is_not_an_exit
  the_unranked_departure_warning_names_a_late_mark`.
- **Code:** `src/agent/topology.rs` (`connected_peers`, `writer_peers`); `src/consensus.rs` (`cross_propose_inner`);
  `src/capability.rs` (`Display for CapFilter`); `src/wire_check.rs`; `src/agent/state_machine.rs`; `mycelium-guardrails/src/policy.rs`;
  `mycelium-wasm-host/src/{runtime.rs, host.rs, activation.rs, activation_sandbox.rs, activation_egress.rs,
  provisioner.rs, bin/mycelium-stem.rs}`.

## 218. Refusals at the door: a SWIM gossip budget below two, unknown keys in `[[serve]]` and a capability table, `while_live` qualifiers; wire-check's type-cross warns where an artifact could satisfy it (2.43.0, engineering review ER34, ER37)

**What changes.**

- **`swim_gossip_updates` below `2` is refused** by `GossipConfig::validate()` while `swim_failure_detector` is on (the
  default), naming the field — from the config file, from `GOSSIP_SWIM_GOSSIP_UPDATES`, and from a config built in code,
  which `start()`'s preflight (and `mycelium doctor`) validates (R8-07). A SWIM sample is half the most recent changes
  and half random members (`SwimMembership::gossip_sample`): with one slot the random half is empty and the roster's
  long tail is never re-gossiped; with none, only the sender's own state travels. Inert, and still accepted, with the
  detector off.
- **A unit file refuses unknown keys in `[[serve]]`** and in every capability table written as a `CapDecl` — a
  `[[serve]]`'s `while_live`, a `[[group.provides]]`, and an artifact description's `[provides]` — as #636 did for
  `[[activation]]` (R14-08). A misspelt `max_token` or `atrs` loaded as absent, without a word. `POST
  /gateway/units/declare` reads through the same loader, so it refuses them too.
- **An artifact description refuses unknown keys**, at its top level and in `[requires]` (#975's review). A misspelt
  `propsed = true` loaded as not proposed, and `disk_byte` as a zero footprint; `mycelium-artifact` signs the description
  as read, so such an entry skipped D20's shadow lane and every `install_budget_bytes` check. Every description in the
  repository loads unchanged.
- **A `while_live` with a `schema_id` or `attrs` is refused** (`serve.while_live`): the stem waits on the install by `ns`
  and `name` alone (`mycelium-wasm-host`'s `serve::is_live_here`), so a qualifier there narrowed nothing.
- **`mycelium wire-check`'s `type-cross constraint` is a warning** when an artifact a unit could host matches the
  requirement's filter — the edge binds by provisioning, and the warning names the artifact. It stays an error when no
  such artifact exists (decision D11, R7-06). A proposed artifact counts only when one of its hosts names a
  `trusted_reviewers` key — elsewhere a proposal never loads for real (D20). A run that failed only on such a type-cross
  now exits `0`.
- **`presence unhostable`** names the hosting units it counted that do not declare the band (a deployed provider is
  not named: it counts as a provider either way). The count is unchanged: plan D17's reading, kept by D11, counts every
  unit whose `[hosts]` could take a matching artifact, and at runtime only a stem that declares a band fills it (R7-05).
  **New warning, `presence met by undeclared hosts`:** a floor met only by counting such hosts — hosts that made no
  promise to fill the band — is reported, naming them; it blocks nothing.

**Why.** Each was accepted and then did less than it said: a gossip budget that never samples at random, a key or a
qualifier the stem never reads, an error where the fleet would bind.

**What does not change.** The SWIM sample and its defaults (`12`); what a `[[serve]]` serves and when; how wire-check
counts a presence floor.

**Will the compiler tell me?** No. A config or unit file that carried one of these values fails to load, naming it.

**What you do.** Set `swim_gossip_updates` to `2` or more (or leave the default). Remove the unknown key, or correct its
spelling, and remove a `schema_id` or `attrs` from `while_live` — name the install by a distinct `name` instead. A script
that keyed on wire-check's exit code for a type-cross reads the finding's severity. Correct a misspelt key in an
artifact description before publishing it. Declare the band on each host meant to fill it, or read the new warning as
the count at run time.

- ***Check:*** `cargo test -p mycelium-core --lib -- swim_gossip_updates_below_two_is_refused_at_every_door`;
  `cargo test --lib -- start_refuses_fewer_than_two_swim_gossip_updates keys_and_qualifiers_the_stem_ignores_are_refused
  a_type_cross_a_hostable_artifact_satisfies_is_a_warning the_presence_floor_counts_hosts_that_do_not_declare_the_band
  an_artifact_description_refuses_an_unknown_key`.
- **Code:** `mycelium-core/src/config.rs` (`validate`); `src/capability_config.rs` (`ServeDecl`, `CapDecl`, `validate`);
  `src/wire_check.rs` (`Resolver::resolve`, the presence pass).

## 219. Every unit-file section refuses an unknown key; in wire-check a proposal no host can accept binds nothing (2.43.0, engineering review ER37 follow-up)

**What changes.**

- **A unit file refuses an unknown key in every section that still read one as absent** — `[hosts]`, `[[presence]]`,
  `[[capability]]`, `[[requirement]]`, a `[[group]]` and its `filter`, `requires` and `topology_policy`,
  `[schedule.holders]`, every `ranking` table, and `[[lane]]` — naming the key, as #636 and §218 did for the other
  sections. Where absent is the open reading this was fail-open: a misspelt `install_budget_bytes` left the install
  budget unbounded, `fuel_per_call` left agent-signed components unmetered, `max_providers` left a presence band without
  a ceiling, `spread_min_distinct` or `enforcement` left a group's quorum soft. `POST /gateway/units/declare` and
  `GET /gateway/schedules/run` read through the same types, so they refuse them too.
- **Only the unit file.** `CapabilityProbeEntry` is also a mesh manifest's `[[group.capability]]` (the
  `manifest/current` KV record another node version may have written), and `GroupTopologyPolicy` is also the node
  configuration's `topology_policies`, whose unknown-key policy is the whole configuration's and is not changed here. Those
  readers keep accepting a key they do not know; the unit file reads both through strict mirrors. *Not built:* a misspelt
  key in a node configuration's `[topology_policies.<group>]` still loads as the default (`GossipConfig` does not refuse
  unknown keys).
- **`mycelium wire-check`: a proposed artifact counts only on a host that names a `trusted_reviewers` key** — elsewhere
  a proposal never loads for real (D20) — now in the resolver and the presence floor, as #975 made it for the
  type-cross. An edge only such a proposal could fill is the error **`unacceptable proposal`** (beside `unwired
  requirement`, as for an edge nothing can fill), where it was the warning `would bind after acceptance` and exit `0`;
  that warning now names only the reviewing hosts; and a presence floor no longer counts a proposal's non-reviewing
  hosts, and names the proposal it left out.
- **An artifact that cannot bind is silent beside one that binds** (#976's review): `unacceptable proposal`, and the
  older `unhostable entry`, are reported only when nothing binds the edge — beside an artifact that does, as beside a
  deployed provider, they say nothing. A run that failed only on an `unhostable entry` beside a bindable artifact now
  exits `0`.

**Why.** A key the loader drops is a promise the unit file seems to make and the node never keeps; a proposal no host
can accept is a binding that never happens.

**What does not change.** Every correctly spelt key, its meaning and default; a mesh manifest's and a node
configuration's reading; wire-check over an edge some artifact or provider binds, and over artifacts that are not
proposed.

**Will the compiler tell me?** No. A unit file with such a key fails to load (wire-check exits 2), naming it.

**What you do.** Correct or remove the key. For a proposed artifact, list the reviewer keys in `[hosts]
trusted_reviewers` on each host meant to accept it — without one a proposal never loads for real there anyway.

- ***Check:*** `cargo test --lib -- refuses_an_unknown_key a_mesh_manifest_capability_keeps_reading_an_unknown_key
  a_proposal_no_host_can_accept an_artifact_that_cannot_bind_is_silent_beside_one_that_binds`.
- **Code:** `src/capability_config.rs` (`HostsDecl`, `FilterDecl`, `RankingDecl`, `GroupDecl`, `LaneDecl`,
  `PresenceDecl` / `PresenceToml`, `strict_capabilities`, `strict_topology_policy`); `src/wire_check.rs`
  (`Resolver::binding_hosts`).

## 220. A withdrawal of this node's own locality is counted, and its log line rate-limited (2.43.0, housekeeping after ER38)

**What changes.** With no `locality_path` configured, a node withdraws a live `cap/{self}/locality/self` — its
previous run's, restored at start or sent back by a peer (ER38, R11-05, §213). Each withdrawal whose tombstone the store
applies is now counted: `SystemStats::locality_withdrawals`, `/stats` `locality_withdrawals`, and on Prometheus
`mycelium_locality_withdrawals_total`. A check that finds nothing live, or a tombstone a higher-stamped copy beat, counts nothing. The `info` line it logged on every
withdrawal is logged at most once per 10 s per process, with the running total. The series counts withdrawals made after the metrics recorder is installed, summed over every node in the process. A withdrawal at start comes before the recorder and appears only on `/stats`.

**Why.** A peer that keeps writing this node's locality key made this node withdraw it, and log it, each time, with
nothing to alert on; now the count is the signal, and the log cannot be flooded (the capauthz warning's rate, #971).

**What does not change.** What is withdrawn, when, and the tombstone's stamp.

**Will the compiler tell me?** Yes for a `SystemStats` struct literal (it gains `locality_withdrawals`); otherwise no.

**What you do.** Add the field to a literal. Alert on a sustained rise of `locality_withdrawals`; a few after a restart
that dropped the locality are expected.

- ***Check:*** `cargo test --lib --features metrics -- a_withdrawn_locality_is_counted_and_a_check_that_finds_none_is_not
  a_locality_withdrawal_that_loses_lww_is_not_counted the_locality_withdrawal_count_is_on_stats_and_in_the_metrics_export`;
  `curl -s $NODE/stats | jq .locality_withdrawals`.
- **Code:** `src/agent/lifecycle.rs` (`withdraw_own_locality`, `withdraw_locality_at`); `src/agent/mod.rs` (`SystemStats`, `TaskCtx`).

## 221. An unknown key in the node configuration is warned about, by its dotted path (2.43.0)

**What changes.** A key in the node's configuration file (`GossipConfig`, loaded by `GossipConfig::load_from_file` — the
`mycelium` binary's `-c`/`--config`, `mycelium test --faults --config`, `mycelium-stem --config`, an embedder that calls
it — and read by `mycelium doctor`) that the configuration does not read is now logged once, at `warn`, with its full
dotted path: `swim_probe_intervall_ms`, `persistence.snapshot_intervall_secs`, `topology_policies.eu.spread_min_distnct`,
`egress_credentials[0].value_enw`. Until now it was dropped silently and the field kept its default. `mycelium doctor`
names the keys too: a line `unknown keys (N, ignored — misspelt, or a newer release's): …` in the text form, and
`unknown_keys` in the JSON form (`mycelium.doctor/1`, a field added under the same id). The list is
`GossipConfig::unknown_keys(text, &parsed)` (pure) and `GossipConfig::parse_file_text(text)`, which returns it beside the
configuration and logs it. This closes §219's *not built* item: a misspelt key under `[topology_policies.<group>]` is
named.

**And the environment.** A set environment variable that starts `GOSSIP_` and that no reader consumes —
`GOSSIP_BIND_PROT`, `GOSSIP_SWIM_PROBE_INTERVALL_MS`, or a variable only a newer release reads — is logged once per
`GossipConfig::apply_env_overrides` call, at `warn`, by name, and ignored; until now it was ignored silently. Every door
that applies the environment calls it: `load_from_file`, the binary with no `-c`, `mycelium test --faults`,
`mycelium-stem`, `mycelium doctor`, and an embedder that calls it. `mycelium doctor` names them on a line
`unknown environment variables (N, ignored — misspelt, or a newer release's): …` and as `unknown_env_vars` in the JSON form
(a field added under the same id). The known set is the variables `apply_env_overrides` reads
(`GossipConfig::ENV_OVERRIDES`) and those read elsewhere (`GossipConfig::ENV_READ_ELSEWHERE`: the binary's
`GOSSIP_RECORD_BUNDLE_DIR` and `GOSSIP_RECORD_SEED`); the list is `GossipConfig::unknown_env_vars()` (or
`unknown_env_vars_in(names)`, pure). A source scan of the workspace holds every `"GOSSIP_…"` name a non-test source reads
to that set, so a reader added without listing it fails a test rather than being warned about. The two-domains
template's placeholder variable for a gateway with no token table, `GOSSIP_UNUSED`, is renamed `FLEET_NO_NAMED_TOKENS` so
it is not warned about. On Kubernetes, service links inject `<SERVICE>_PORT`, `<SERVICE>_SERVICE_HOST` and similar
variables into every pod, so a Service named `gossip…` (injecting `GOSSIP_PORT`, `GOSSIP_SERVICE_HOST`, …) makes each node
warn about them: name the Service otherwise, or set `enableServiceLinks: false` on the pod.

**Why warn, not refuse.** Rollback: a node rolled back to an older release must still start from a configuration written
for a newer one, whose new keys the older binary does not know. A refusal would turn every added key into a node that
cannot be rolled back; a warning names the typo and keeps that property. (The unit file refuses unknown keys, §218 and
§219: a unit file is a declaration checked before it is deployed, not a node's start-up file.)

**What does not change.** Every key the configuration reads, its meaning and default; the tables that already refuse an
unknown key — `[authority]`, `[[mcp_bridge]]`, `[[gateway_consent_principals]]` — still refuse it; `GroupTopologyPolicy`
read from the KV (a group's `topology_policy`) and every other record read from the KV stay lenient — only the file load
warns. A variable without the `GOSSIP_` prefix is not looked at, so a misspelt prefix (`GOSIP_BIND_PORT`) is not detected
(*not built*); the names are compared as spelt (upper-cased on Windows, whose environment is case-insensitive). In a build without `compliance` an `[oidc]` table is held whole and refused by
`start()` by name, so its keys are not listed. No metric is added: the count is `mycelium doctor`'s.

**Will the compiler tell me?** Yes for a `Doctor` struct literal or an exhaustive destructure (a `let Doctor { … }`
pattern without `..`): `Doctor` gains `unknown_keys` and becomes `#[non_exhaustive]`, which breaks exactly what the new
field already breaks and ends the series — a field added later breaks no one. Otherwise no: each key is a `warn!` at
run time. Where the warning shows: a binary that installs a `tracing` subscriber (`mycelium`, `mycelium-stem`) prints it;
a program without one (the templates install none) shows nothing, and `mycelium doctor <file>` is how its user sees the
keys. "Logged once" holds per load: a program that loads the file more than once (the two-domains template loads each
node's file more than once per process) logs each key once per load.

**What you do.** Read the start-up log, or run `mycelium doctor <config.toml>`, and correct or remove each key it names.
A key a newer release reads can stay in a file shared across versions; the older node warns about it and runs.

**Not detected** (false negatives, by construction): a misspelt map-entry *name* — a group under `topology_policies`, a
group under `oidc.group_scopes` — is a key the map accepts, so only the keys inside its table are checked; a value the
configuration parses into something other than a table is not descended into; and if the parsed configuration fails to
serialise back or the text to reparse, the list is empty (neither happens with today's types, which the
full-configuration test holds).

- ***Check:*** `cargo test -p mycelium-core --lib -- unknown_node_config_keys_are_named_with_their_dotted_paths
  a_correct_node_config_names_no_unknown_key a_node_config_key_from_a_newer_release_still_loads`;
  `cargo test --lib -- doctor_names_the_files_unknown_keys`; `mycelium doctor node.toml | grep 'unknown keys'`. The
  environment: `cargo test -p mycelium-core --lib -- an_unknown_gossip_env_var`; `cargo test --lib --
  doctor_names_the_unknown_env_vars every_gossip_env_var_read_in_the_workspace_is_known`; `cargo test --test cli_json --
  doctor_names_an_unknown_gossip_env_var`; `GOSSIP_BIND_PROT=1 mycelium doctor | grep 'unknown environment'`.
- **Code:** `mycelium-core/src/config.rs` (`GossipConfig::unknown_keys`, `parse_file_text`, `load_from_file`;
  `ENV_PREFIX`, `ENV_READ_ELSEWHERE`, `unknown_env_vars`, `apply_env_overrides`); `src/doctor.rs` (`Doctor::unknown_keys`,
  `Doctor::unknown_env_vars`).

## 222. An SDK application provides an MCP tool through the gateway: `mcp/provide`, scope `mcp:provide` (2.43.0, #974)

**What changes.** A gateway client can provide an MCP tool again — the replacement for §19's closure of raw
`tools/{name}/{node}` writes and for the tool case of §52's serve door, which refuses `rpc/serve/mcp.invoke`. Both
closures stay: a raw `tools/` write is still `403 protected_key`, and `rpc/serve/mcp.invoke` still `403`. The new door
is shaped as `mycelium-wasm-host` serves a hosted component: **the node registers and serves the tool itself**, and
hands each call its own gateway admitted to the one stream that provides it (the founder's decisions of 2026-12-12).

- **`POST /gateway/mcp/provide`** with the body `{name, schema?, description?, stops_on_cancel?}` (at most 64 KiB,
  `413 request_too_large`), answered with an event stream, registers `tools/{name}/{this node}` through the node's
  in-process MCP registration and keeps it while the stream is open. Events: `provided` once, then `call`
  (`{call_id, tool, principal, carried_mandate, arguments}`; `call_id` is 128 random bits — from the operating system
  in a `tls` build, from the simulation seam's generator otherwise), `cancel` (`{call_id, reason, message}`) when the
  node stops waiting for a call — `cancelled` (by its caller, or its authority lapsed or was revoked: the node cannot
  tell which), `timed_out` (no answer within five sixths of the dispatcher's own wait — 25 s of `/mcp`'s 30 s, or of an
  embedder route's timeout — counted on this node's monotonic clock from when its gateway dispatched the call, so the
  caller is answered the tool's error before its dispatcher gives up; a call with no time left is refused before the stream
  sees it, and one whose dispatcher has stopped waiting, or a second delivery of one, is dropped unanswered and counted in `GET /stats`
  `gateway_hosted_calls_dropped` — beside `caller_envelopes_replayed`, which counts the replays a node with a TLS
  identity drops first) or `shutting_down` — and `withdrawn`
  (`{tool, reason, message}`: `taken_over`, `superseded`, `overflowed` — 32 events its client did not read — or
  `shutting_down`, after a held call's `cancel`; `provided_elsewhere`) as the stream's last event when it no longer
  serves the name; the SDKs raise it as
  `ToolWithdrawnError`, and an end without one as `ToolWithdrawnError("stream_ended")`. When the stream ends, the registration is withdrawn and a call it was handed and had
  not answered is answered a JSON-RPC error at once.
- **Callable only through this node's gateway.** The record carries `"x-mycelium-gateway-hosted": true` (an extra key
  in the schema object, so a reader that predates it parses the record as before; this node's `tools/list` strips it).
  Every other node's `/mcp` `tools/list` and `tools/call`, and its grant door, pass a marked record of another node
  over: a stream never takes a call another gateway would have sent elsewhere. The providing node also refuses any call
  of the tool its own gateway did not dispatch — a member's direct `mcp.invoke` (this node's own code included), or
  another node's gateway — with JSON-RPC `-32601`, `data.reason` `gateway_hosted_tool`, before the stream sees it.
  "Its own gateway" is every door of it that dispatches on a client's behalf: `/mcp`, and an embedder's route calling
  `rpc_call_as(.., "mcp.invoke", ..)`, which runs only the checks that route runs itself.
- **A stream never takes a name another node provides.** A name another node provides unmarked — a Rust tool, a bridge,
  a hosted component — is refused `409 tool_name_held` at open (a snapshot of the records this node holds). A provider
  whose record arrives after the stream opened wins: this node's `tools/call` and grant door choose an unmarked
  provider of the name over its own stream's record, and `tools/list` lists that provider's schema; the stream is
  ended within a second (`withdrawn`, `provided_elsewhere`), even while this gateway cannot yet send to that provider
  (the name's calls then answer `tool not found` until it can). Another principal's closed stream's registration is
  never displaced: while it is live, the open is `409`.
- **One registrant per name per node.** A name held on this node by another principal's stream, a Rust tool, a bridge
  or a hosted component is refused `409 tool_name_held`. Checked and registered under one hold of the node's
  registration lock, so two streams racing for a name cannot both take it. Without it the newest registration would
  serve the name (ER10, §137) and a second registrant would take the first one's calls. **The same principal takes
  its own name over**: its new stream registers as the newest and serves at once; the old stream is sent `withdrawn`
  (`taken_over`) and closed, and a call it held is answered an error. A reconnect after a dropped or half-open
  connection is not locked out by the node's own stale registration: a stream closed in the last 30 s is taken over
  too, its registration displaced if the node has not yet withdrawn it. While the same principal's own open of the name
  is still being made — or another principal's closed stream's registration still holds the name while it is
  withdrawn — the open is
  `409 tool_name_settling` (retryable; `ToolNameSettlingError`); two requests on different threads can see it.
- **Caps**: at most 16 streams per principal and 256 per node (`429 too_many_provided_tools`), and 60 opens per
  principal a minute (`429 provide_rate_limited`) — each open's record and each close's tombstone is gossiped to every
  node and written to each WAL. Also refused: a body that could not be read (400 `request_unreadable`), a body that is
  not the request (400 `invalid_request`), a name outside MCP's alphabet (`A-Z a-z 0-9 _ - .`, 1–128 bytes; 400 `invalid_tool_name`), a
  schema that is not a JSON object (400 `invalid_schema`), a `description` beside the schema that differs from the
  schema's own (400 `description_conflict`), and a registration the node did not make — its store full, or shutting
  down (503 `not_registered`). A newer unconditional registration of the name on the node (a Rust tool,
  `connect_mcp_server`) serves it under ER10: the stream is then sent `withdrawn` (`superseded`) and ends.
- **What runs before the stream sees a call through `/mcp`**, all on this node: `/mcp`'s `mcp:invoke` scope in a `compliance`
  build whose gateway authenticates (without `compliance` no scope is checked, `mcp:provide` included) (an open loopback gateway admits any local process as `anonymous`); the client's signature in a
  `tls` build, when the client signed the call; the evaluator preflight and grants (`tool:{name}@{node}`) in a `tls`
  build with an evaluator attached; the caller-context check, signed by the gateway only when the node has a TLS
  identity; provider enforcement (`Door::McpTool`) in a `tls` build with it on — a stream that did not declare
  `stops_on_cancel` is a tool that cannot stop, so a call under a cancellable rule is refused `door_cannot_stop`; and
  the check that the call came in through this node's gateway, always — it rests on the frame's sender, which nothing
  authenticates when the node has no TLS identity (a build without `tls`, or a `tls` build with `[tls]` unset).
- **`POST /gateway/mcp/provide/respond`** (`{call_id, result}` or `{call_id, error}`) answers only a call handed to a
  stream **the same principal** opened: another principal's is `403 not_your_stream`; one answered, cancelled, ended
  or never handed out — or one that ended as the answer arrived — is `404 unknown_call`. A `200` means the caller is
  given this answer.
- **The scope `mcp:provide`** (decision 1) covers both routes. `mesh:serve` and `mcp:invoke` do not.
- **SDKs** (decision 3): `mycelium-py` `MyceliumAgent.serve_tool(name, schema, description, stops_on_cancel)` (an async
  iterator of `ToolCall`), `arespond_tool(call, result, error)` and its blocking form `respond_tool`; `mycelium-ts`
  `serveTool(name, options)` and `respondTool(call, result, error)`. Typed errors: `ToolNameHeldError` (409),
  `ToolNameSettlingError` (409, retryable), `ToolWithdrawnError` (the stream's end), `ToolProvideRefusedError` (400,
  413, 429, 503), `ToolProvideForbiddenError` (403: the scope, or `not_your_stream`),
  `UnknownToolCallError` (404).

**Will the compiler tell me?** No — an addition: a scope and two routes. What was refused before stays refused (raw
`tools/` writes, `rpc/serve/mcp.invoke`), and a stream-provided tool takes no call another provider would have
served: a stream never takes a name another node provides (refused at open, and passed over for a provider whose
record arrives later), other gateways pass its record over, and its own node refuses any call its gateway did not
dispatch.
The cost: **an application's tool is not reachable from other nodes** — a client of another node's gateway does not see
it. **On a mesh with nodes older than this release**, an older node does not know the marker: it lists the tool, and
if the providing node's id sorts first among the name's providers it sends its clients' calls there, where they are
refused `gateway_hosted_tool` rather than served by another provider of the name. Upgrade every node before relying
on a stream's name being one no other node provides.

**Migration.** An SDK application that registered a tool by writing `tools/{name}/{node}` (before 2.27.0) or served
`mcp.invoke` on `rpc/serve` (before 2.36.0) opens `mcp/provide` instead, with a token holding `mcp:provide`, and
answers each `call` with `provide/respond`. The schema is the `tools/` value it wrote; the arguments arrive decided,
not as a raw JSON-RPC payload. Its clients call it through the gateway of the node it is connected to.

**What it does not do.** Calls are handed one at a time per tool: the node's tool loop runs one call to its end before
it takes the next, as for an in-process tool, so a slow answer delays the calls behind it (by at most 25 s each). A
`cancel` is the node's own stop: it promises nothing about work in the SDK process, and the SDK reads it while it waits
for the next call. A static token shared by several processes is one principal: any of them can answer a call handed
to another's stream (the call id, 128 random bits, is the only thing that tells them apart), and any of them can take
the other's name over — give each its own token. A name a stream let go (closed or dropped) is free to any
`mcp:provide` holder on the node once the node has withdrawn its registration. The answer window, the caps and the
"no other node provides it" check read this node's records and clocks; a record that has not arrived is not seen.

- **Check:** `cargo test --lib --features compliance,a2a -- mcp_provide`
  (`a_provided_tool_is_listed_and_called_through_mcp`, `the_tool_is_withdrawn_when_its_stream_ends_and_a_pending_call_is_answered`,
  `a_name_held_on_this_node_is_refused_409`, `another_principal_cannot_answer_a_call`,
  `a_call_the_preflight_refuses_never_reaches_the_stream`,
  `provider_enforcement_refuses_before_the_stream_and_a_lapse_sends_cancel`,
  `raw_tools_writes_and_serving_mcp_invoke_are_still_refused`, `mcp_provide_is_its_own_scope`,
  `an_invalid_request_is_refused`, `a_stream_provided_tool_is_callable_only_through_its_own_nodes_gateway`,
  `the_same_principal_takes_its_name_over_and_another_principal_is_refused`,
  `provide_streams_are_capped_per_principal_and_per_node`, `an_unanswered_call_times_out_before_mcps_own_wait`,
  `a_superseded_stream_is_told_and_ended`, `an_unanswered_call_does_not_hold_shutdown`, `a_tool_name_is_mcps_alphabet`,
  `the_registered_schema_carries_one_description_and_the_marker`, `a_stream_never_takes_a_name_another_node_provides`,
  `a_failed_takeover_does_not_resurrect_an_ended_stream`, `the_same_principals_reconnect_takes_over_or_is_told_to_retry`,
  `opens_are_rate_limited_per_principal`, `the_answer_window_runs_from_the_calls_issue`; the tests without `tls`
  also under `--no-default-features --features gateway`); `mycelium-py/tests/test_serve_tool.py`;
  `mycelium-ts/tests/serve_tool.test.ts`.
- **Code:** `src/agent/http/mcp_provide.rs`; `src/agent/mcp_handle.rs` (`register_gateway_hosted`); `src/agent/mcp.rs`
  (`GATEWAY_HOSTED`, the tool loop's refusal); `src/agent/http/mcp_bridge.rs` (`tool_provider`, `tools/list`);
  `src/agent/http/authz.rs` (`required_scope`).

## 223. A Lenient evidence journal no longer reads as enforcing `ae.recorded_before_dispatch` (2.43.0)

**What changes.** The guarantee `ae.recorded_before_dispatch` ("every authorisation decision is journalled, fsynced,
before dispatch") moves to revision 2. It resolves `enforced` only when the attached evidence journal was opened with
`EvidenceProfile::Strict`. A journal opened `Lenient` now resolves `not_configured`, naming the `Strict` profile as
what is missing. Rev 1 read any attached journal as enforced.

**Why.** Every append is fsynced under both profiles; what differs is the failure. Under `Lenient` a dispatch whose
record could not be established — a full queue, a failed write, a lost acknowledgement — proceeds without it, so the
promise is not kept. The guarantee report is the node's promise about itself: an `enforced` reading under `Lenient`
promised what the node does not keep, and weakening the promise's text instead would have weakened what a `Strict`
node can truthfully say.

**Who is affected.** Only an embedder that attaches a `Lenient` journal in code (`with_evidence_journal`).
`[authority]` opens its journal `Strict`, and the doctor, which builds its node from the configuration, is unaffected.
Every reader of the resolution follows it: the report (`guarantee_report()`, `GET /gateway/guarantees`, the start-time
log block), `unmet()` / `required_unmet()` / `node_requirements_satisfied()`, a profile's `check` — so `start()` under
`secure-single-domain` or `secure-multi-domain` refuses such a node by name — and `confinement_report().evidence_journal`,
which reads `Unset`.

**Will the compiler tell me?** No: it is a run-time resolution, and the catalogue's `needs` text names the profile.

- ***Check:*** `cargo test --lib --features tls -- a_lenient_evidence_journal_does_not_enforce_recorded_before_dispatch`.
- **Code:** `src/agent/guarantee.rs` (the `ae.recorded_before_dispatch` entry); `src/agent/evidence_journal.rs`
  (`EvidenceProfile`).

## 224. The gateway's group consensus routes apply the node's topology gate (2.43.0)

**What changes.** A gateway route that proposes in a named group now applies the policy the node's
`topology_policies` holds for that group, exactly as the in-process `group_propose` does: under `enforcement = "Hard"`, a
ballot whose voters reach quorum but span fewer than `spread_min_distinct` domains at `spread_depth` is not committed,
and the route answers **409** `{"error": "topology_unsatisfied"}`. The routes are `POST /gateway/overlay/elect`, and
`POST /gateway/overlay/lock/acquire` and `POST /gateway/overlay/consistent/set` when their exclusive proposal goes to an
electorate group whose name has a policy; the single-consumer claim behind `GET /gateway/overlay/log/group/subscribe`
is then not won either, and the subscriber stands by as it does for any lost claim.
The gateway's own self-vote now carries this node's `locality_path` into the gate, as the library's does. Before,
`overlay_make_engine` built every gateway engine with no policy and no locality, so these routes committed on voters
the library path refuses on the same node, and their `409 topology_unsatisfied` arms could not answer.

**Why.** One node, one policy: a caller must not get a different answer for reaching the same election through a
socket. The policy is read from the one place the library reads it (`GossipConfig::topology_policies[group]`); no
second source is introduced.

**Who is affected.** Only an operator who sets a `Hard` policy and drives that group's consensus through the gateway
(or an SDK that calls these routes). A node with no `topology_policies` entry for the group, or a `Soft` one, behaves as
before. Cluster-scoped proposals (`/overlay/lock/acquire` and `/overlay/consistent/set` with no exclusive electorate)
and `POST /gateway/consensus/cross_group_propose` carry no policy, as `cluster_propose` and `cross_group_propose` do.

**What does not change.** A group definition's own `topology_policy` (`[[group]]` in a unit file) still does not reach
the gate (not built); `sys/topology-override/{group}` still lifts it; the status codes of every other outcome.

**Will the compiler tell me?** No: a run-time refusal.

**What you do.** Treat **409** `topology_unsatisfied` as the library's `TopologyUnsatisfied`: restore nodes in the
missing domains, or relax the group with `POST /gateway/govern/topology-override {"group": "G", "override": true}`
([diagnostics § Consensus refused](../operations/diagnostics.md#consensus-refused--topology_unsatisfied)).

- ***Check:*** `cargo test --lib --features tls,metrics -- the_gateway_applies_the_nodes_topology_gate_as_the_library_does
  the_elect_route_answers_topology_unsatisfied_under_a_hard_policy the_gateway_self_vote_carries_this_nodes_locality_into_the_gate`.
- **Code:** `src/agent/http/overlay.rs` (`overlay_make_engine`); `src/agent/consensus_handle.rs` (`group_propose`, the
  library reader); `src/consensus.rs` (`topology_check`).

## 225. `audit.chain` reads `not_configured` under a store cap; a seal the store refuses is an error; `audit.sink` promises a counted best-effort mirror; `ae.authorised_at_seam` names its doors (2.43.0, #989)

**What changes.** Three guarantees move to revision 2, and one call changes its answer.

- **`audit.chain`** ("governance actions at the gateway are sealed into the tamper-evident chain") resolves `enforced`
  only with `[tls]` **and** `max_store_entries = 0`. A node with a live-entry cap now resolves `not_configured`, naming
  `max_store_entries`. Rev 1 read `[tls]` alone as enforced.
- **`seal_and_write`** — so `GossipAgent::audit` and every gateway seal — answers `Err` when the store did not keep the
  sealed record (the cap refused its new key, the record was oversized, or a newer value held the key). It answered
  `Ok` with nothing kept and the chain head moved past the empty slot. On a refusal by the cap or size the head is put
  back when it is still that record's, so the next seal takes the slot and the chain shows no gap — **unless another
  seal moved the head in between** (two seals refused at once): then that slot stays empty and verification reports
  the gap (`SequenceGap`). Such a record is not mirrored, since its slot may be reused. A record **superseded** by a
  newer value at its key — one a member planted with a future stamp — keeps the head past the slot (verification
  reports the gap) and is still offered to the sink, the only place it then exists — until a restart: recovery reads the
  planted slot as free and the next seal reuses its `seq`, so the sink can then hold two validly signed records at that
  `seq` ([#995](https://github.com/RichardTathata/mycelium/issues/995), not fixed here). A governance change whose seal
  fails is now counted `governance_unaudited` (it was not, under a cap). An oversized record (a large `detail` on
  `GossipAgent::audit`) is refused in every configuration.
- **`audit.sink`** keeps its resolution (`with_audit_sink` and `[tls]`) and changes its promise to what the drain
  keeps: sealed records are offered to the sink through a bounded drain, and a record the sink did not receive — the
  channel full or closed, or still queued when the drain stops at shutdown — is counted on `/stats` as
  `audit_sink_unmirrored` (new) and stays in the chain. A sink attached after `start()` has no drain; each record it
  misses is counted too. Not counted: copies still queued when a sink panics in `export` (the drain ends) or when
  `shutdown_with_timeout` aborts the drain. Rev 1 promised every sealed record mirrored; no setting made that true.
- **`ae.authorised_at_seam`** keeps its resolution and check, and its promise names the doors the preflight runs at:
  `/mcp` `tools/call`, `/a2a`, `/gateway/llm/call` and `/gateway/llm/stream`, `/gateway/federation/call`, the grant
  decision routes and a companion route calling `gateway_preflight`; a take, claim or emit door only when an exposure
  rule selects it. Rev 1 said "every gateway dispatch"; a raw `/gateway/rpc/call` or `/gateway/scatter` of an
  unregistered kind, and an unselected door, were never decided.

**Why.** A guarantee resolves on the mode that keeps its promise, not on attachment (§223). Under a cap the store can
refuse an audit record and the action proceeds, so `enforced` promised what a capped node does not keep. For the sink
and the seam no configuration keeps the rev-1 text, so the text now says what the code does, and the sink's losses
became countable.

**Who is affected.** A gateway node with `compliance`, `[tls]` and a non-zero `max_store_entries` (or
`GOSSIP_MAX_STORE_ENTRIES`): its report reads `audit.chain` `not_configured`, and `start()` under
`secure-single-domain` or `secure-multi-domain` (which require `audit.chain`) **refuses it by name** — remove the cap
(`0`) to start under the profile. An embedder calling `GossipAgent::audit` on a capped node now sees the `Err`. The
sink and seam changes alter no resolution.

**Will the compiler tell me?** No: run-time resolutions and an `Err` the signature already had.

- ***Check:*** `cargo test --lib --features compliance,a2a -- audit_chain_reads_not_configured_under_a_store_cap
  every_sealed_record_reaches_the_sink_or_is_counted a_seal_the_store_refuses_is_an_error_and_leaves_no_gap
  a_superseded_seal_still_reaches_the_sink a_sink_attached_after_start_counts_what_it_misses
  concurrent_refused_seals_leave_a_gap_verification_reports`.
- **Code:** `src/agent/guarantee.rs` (the three entries); `src/agent/audit.rs` (`seal_and_write`);
  `src/agent/lifecycle.rs` (the sink drain).

## 226. An Individual frame skips a direct route whose writer is backing off, and floods (2.44.0)

**What changes.** The gossip shard sends an `Individual` frame straight to its target's data writer, and to no one
else, when the target is one of this node's forwarding targets or is pinned (`connect_peer`). It now does so **unless
that writer is backing off**: its last connect or write failed and it has not connected since (the new
`WriterEntry::backing_off`). Then the frame floods to every forwarding target, as a frame with no direct route always
has, and is counted in `individual_flood_fallbacks`.

- **Still direct, as before §226:** a connected writer; a writer still on its first dial (a first contact, or a
  redial after the writer idled out); and no writer at all, where the frame spawns one that dials. A first contact does
  not flood.
- **A forwarding target is in that flood.** A pin outside the forwarding targets is handed its own copy too. A writer
  dials only when it takes a frame, so this copy is what makes the pin's writer redial once its backoff ends; the
  route is direct again as soon as it connects.
- **A data writer backing off does not close on idle** (#1005's review, R2-S1). It stays until it connects, is
  evicted, its queue closes, or the node stops. Eviction means SWIM marking the peer dead, the health monitor trimming
  it from the active set, its removal (C5), or `disconnect_peer`, which now ends a pinned writer that is backing off.
  Before, the writer closed at `writer_idle_timeout_secs` and took its `backing_off` flag with it. The next frame then
  spawned a writer with a clear flag, went direct, and was lost at the failed dial, so a peer reached less often than
  the idle timeout lost every frame. That is the case of an electorate whose ballots are more than 30 s apart. The
  bound is at most one writer per peer this node cannot dial. Its idle deadline is disarmed while it stays, so an
  empty queue does not wake it, and each frame it takes in its backoff is dropped, counted.
- **With no forwarding targets at all** (early startup, or a node whose only route is a pin), a pinned target is still
  a route: direct unless its writer is backing off. When it is, the writer is still handed the copy so it redials, and
  the frame is counted in `individual_flood_fallbacks`, though there is nothing to flood to. Before §226 every
  `Individual` frame was dropped there, pinned or not. A frame with no pin and no targets is still dropped and
  counted, as before.
- **With `group_aware_forwarding` off,** every frame goes to every forwarding target and a pin is not a route, as
  before §226, except in that empty-target case, where a pin is the only route there is.
- **The shard's cached sender is checked against the writer table** (#1005's review, M1). The state is read from the
  writer table's entry; if the shard's cached sender for that peer is a different, older queue, the cache takes the
  entry's queue. A writer replaced by an eviction and another door is no longer judged by the new writer's state while
  the frame goes into the old queue.

**Why.** A writer in its reconnect backoff drops what it dequeues (`count_never_left`). SWIM marking a peer dead, and
`evict_links`, leave the pin in place. So while a pinned or target writer could not connect, every `Individual` frame
to that peer was lost, not flooded. The loss lasted as long as this node could not dial the peer though relays reached
it: asymmetric reachability, or the peer's `max_connections` / `max_connections_per_source` refusing this node. That
broke the hot invariant that forwarding an `Individual` frame is unconditional, with a flood fallback. #864's request
path inherited the loss: a request with no connected writer went to the shard, which handed it straight back to the
same writer. A writer that is only dialling is not skipped. Flooding every first contact and every redial would cost a
full mesh's consensus votes their one-send path (`consensus_vote_cost_tests`).

**Who is affected.** Everyone who pins: `mycelium-tuple-space` (its primary and secondary pin each other), and an
electorate pinned before `consensus_votes_to_proposer` (§197). Such a pin now costs nothing in delivery once its
writer has failed: the frames flood through relays instead of being lost.

- **A dead pinned or target peer now costs a bounded flood per frame,** not one counted drop. The flood is bounded by
  the seen-set and the hop TTL, and lasts until the writer connects or the pin is dropped. Example: a
  `mycelium-tuple-space` primary whose secondary has died floods each heartbeat to it through the fleet, for as long as
  the pin stands.
- **What this does not close:** a dial that fails loses every frame the writer takes while it dials, counted, as
  before: the frame in hand and every frame queued behind it, for up to `handshake_timeout_ms` (10 s by default) of
  `Individual` frames to that peer. This applies to a first contact and to a writer that idled out while connected.
  Only the frames after that failure flood. A write that fails loses the batch in flight (fate unknown) and the queue
  behind it, which the writer drops during its backoff, counted; this is the writer's own warning. Its `backing_off`
  is set before its `connected` is cleared, so the shard floods from the failure on.
- **Copies to a backing-off pin can overstate loss.** The pin's copy sent while its writer is backing off is dropped
  there and counted in `dropped_frames` and the peer's `peer_drop_counts`, as before §226. For a pinned peer these
  counts can overstate loss: the relays carry the frame, so such a drop is not a lost delivery (not separated yet). A
  copy that does arrive after the relayed one is dropped by the receiver's seen-set before delivery and relay.
- **`individual_flood_fallbacks` has new causes:** a pinned or target peer whose writer is backing off, and the
  empty-target pin hand-off, which floods nothing. The tuning runbook's remedy for it, pinning the pair, does not apply
  to either.

**Will the compiler tell me?** For two source breaks, yes; for the routing change, no.

- `mycelium_core::writer::WriterEntry` gains the field `backing_off`, so a `WriterEntry` built by struct expression no
  longer compiles.
- `run_peer_writer` gains a `backing_off: Arc<AtomicBool>` parameter after `connected`, so a direct call no longer
  compiles.
- The routing change is at run time. No wire format or configuration changes.

- ***Check:*** `cargo test --lib -- shard_drop_tests:: request_room_tests:: consensus_vote_cost_tests::`.
- **Code:** `src/agent/tasks.rs` (`run_gossip_shard`: `direct_route_usable!`, the `ForwardHint::Individual` arm and the
  empty-target arm); `mycelium-core/src/writer.rs` (`WriterEntry::backing_off`, set where `run_peer_writer` arms its
  backoff, cleared at a connect; the idle arm's hold); `src/agent/topology.rs` (`disconnect_peer`); `mycelium-core/src/ops.rs` (`offer_request`, unchanged: its shard fallback now
  floods).

## 227. Electorate routes: a voter holds a direct route to a proposer it heard, while `consensus_votes_to_proposer` is on (2.44.0)

**What changes.** With [`consensus_votes_to_proposer`](#197-phase-2-votes-addressed-to-the-proposer-behind-consensus_votes_to_proposer-off-by-default-2420-874)
on, a node's phase-2 votes go `Individual` to the proposer, and a vote with no direct route floods. A node now opens an
**electorate route** to a proposer: a third kind of direct route for an `Individual` frame, beside a forwarding target
and a pin (`connect_peer`). Its consensus listener opens one when it admits a `PREPARE` or `PROPOSE` (after the
electorate's gate and, under `[tls]`, the signer check) and all of these hold:
- the switch is on at this node; routes follow it, and there is no separate switch;
- the proposal is `Group(g)` scoped (`Cluster` and `Groups` proposals open none);
- **`g` is a verified electorate** (maintainer's decision, 2026-12-16: verified electorates only). A plain group opens
  no route on any slot. Its scope is a frame field outside the signed payload and `grp/` is not owner-signed, so under
  `[tls]` an admitted member could re-emit a proposer's genuine `PREPARE` under a forged two-member group naming any
  node and the proposer; and no slot family closes it, because a `PREPARE` carries no freshness: a genuine
  `leader/{g}` one can be replayed for ever, to rotating forged `grp/g/` members, so route fan-in at a proposer would
  grow towards N over time. Plain-group routes wait for proposals that carry a signed group and freshness;
- the group is no larger than `k`, this node's resolved fan-out (the electorate's member count);
- the proposer is a member, is in this node's `peers`, and is neither one of its forwarding targets nor pinned.

The route warms the writer (spawn it and send a `Ping`, as `connect_peer` does) only when no live writer to the
proposer exists, so the dial happens during the proposer's phase 1, ahead of the votes. The route then carries every
`Individual` frame to that proposer: votes, promises, refusals and RPC.

- **Used only while connected.** The shard sends to a peer that is only routed (neither a forwarding target nor
  pinned) alone only while the route's writer is connected; targets and pins keep §226's rule. Otherwise (dialling,
  backing off or gone) the frame floods, counted in `individual_flood_fallbacks` and in the new
  `electorate_route_floods`. **At the frame's originator only**, the route's writer is handed its copy too, so it
  connects or redials once its backoff ends, and the route is direct again once the proposer answers; a relay holding
  a route to the target floods without the copy (lead's decision, 2026-12-16: PR 3b's Undialable cell measured about
  255 sends per remote frame with a copy at every routed relay, against about 221 without routes). A pin's writer is
  handed the copy on every node, as under §226. So the promise a warm races, and
  the votes of a dial that fails, flood as they did before routes (#1013's review). In the backoff that copy is dropped and counted in `dropped_frames` and `peer_drop_counts`, which
  overstates loss: the relays carry the frame. A warm leaves a writer that is backing off alone; the votes drive its
  redial — its own votes, since only the originator hands the copy — so a voter redials a proposer about once per
  backoff while it votes, and not at all while it does not.
- **Bounded by `k`.** A node holds at most `k` routes, `k` as resolved when each entry opened (the set does not shrink
  when `k` falls; it drains as entries release). Route sockets number at most `k`, plus one per entry removed (by a
  replacement or by the tick's release) while a writer to its peer was started or redialling. Each removal judges the
  entry once, so between the judgement and the removal a writer can start (a flood hands the routed peer its copy,
  which spawns one) or redial; it then connects belonging to no entry and keeps its socket until it idles out. With a
  non-zero `writer_idle_timeout_secs` (30 s by default) such a writer is brief, in practice `k + 1`; with `0` it
  persists until an eviction ends it, and such writers can accumulate. The cap assumes the node's one consensus listener; with two it is best effort, by one. Route sockets sit outside
  `max_active_connections`, the only exception besides pins, control lanes and reply writers. When the set is full, a
  new route is refused and its votes flood, unless an entry is **replaceable**: its writer has ended, is backing off,
  or its peer is now a forwarding target or pinned. A connected or dialling route is not replaced (approximately: the
  state is judged once, a window of one warm). A set filled with peers this node cannot dial cannot lock a new route
  out, and a connected route cannot be pushed out.
- **Released at each health tick** when its writer has ended (idled out, or evicted by SWIM, the active set's trim or a
  removal) or its peer is now a forwarding target or pinned. A route whose writer is backing off stays, with its redial
  path; it leaves by replacement or when an eviction ends its writer.
- **A proposer gains inbound connections:** up to `Σ (g_i − 1)` over the groups it proposes in, each `g_i ≤ k`. They
  count against its `max_connections` and `max_connections_per_source`.
- **No routes for a group larger than `k`**, the fleet-wide `consensus_electorate` included: its votes flood, as
  before. **Amended at 2.44.0 ([§229](#229-consensus_votes_to_proposer-is-on-by-default-votes-go-to-the-proposer-only-for-a-cluster-or-groups-proposal-or-a-verified-electorate-2440-874)):**
  they no longer flood. Such an electorate's votes go at the group's scope at a voter with no direct route to the
  proposer, and `Individual` (over that direct route) only where the proposer is already a forwarding target or pinned
  (`ConsensusEngine::phase2_vote_scope`).
- **With `group_aware_forwarding` off,** routes are opened and counted but carry nothing: that branch sends every
  frame to every forwarding target. With no forwarding targets at all, only a pin is a route, as under §226.
- **Without `[tls]`** an electorate's certificate, proposals and `peers` are hearsay, so a forged `PREPARE` can make
  this node open a route to a node another member named: at most `k` at a time. Dial attempts follow the forged rate, and the backing-off writers
  left behind are bounded by §226's undialable-peer bound (one per peer this node cannot dial), not by `k`. Hearsay
  in `peers` can also inflate `k` itself, logarithmically. A route that fails to connect is replaceable, and a route
  decides nothing about what a vote says or who counts it. No counter attributes a route to a forgery.
- **Per proposer, under `[tls]`, the bound holds, per electorate:** only verified electorates route, and an
  electorate's membership is committed at genesis with its members' signed votes. Two checks bind a route to it:
  `electorate_admits` admits a tagged proposal only when its digest matches this node's adopted electorate and this
  node is a member (its `(Some, Some)` arm, `d.contains(me)`); and the warm's own check requires the proposer to be a
  member and the electorate to have at most `k` members. So the routes to one proposer from one electorate are at most
  its other members (`g − 1 ≤ k − 1`); a proposer active in several electorates has the union of their members, minus
  itself, as fan-in. One caveat, which predates this section: once adopted an electorate's membership is fixed, but
  electorate genesis trusts the unsigned roster — `genesis_acceptable` (`src/consensus.rs`) accepts a genesis whose
  members equal the `grp/{g}` roster a node sees, and that roster is forgeable — so a member can steer *which* nodes
  form an electorate. The bound `g − 1 ≤ k − 1` still holds. **Without `[tls]` it does not hold:** proposals, `grp/`
  keys and an electorate's certificate are all unsigned there, so forged proposals (under forged electorates) can
  still aim routes at a proposer from about every node with `[persistence]` (only such a node adopts a genesis, `persistence_required`),
  bounded by the proposer's `max_connections`, as for any unsigned traffic.

**New readings.** `SystemStats::electorate_routes` (the set's size) and `SystemStats::electorate_route_floods` (frames
to a routed peer that flooded because its writer was not connected), the same keys in `GET /stats`, and the metrics
`gossip_electorate_routes` (gauge) and `gossip_electorate_route_floods_total`. A sustained rise in the second, beside
`individual_flood_fallbacks`, says the routes are not holding.

**With the switch off nothing changes.** **Amended at 2.44.0:** the switch is on by default, so routes open on every
node that does not opt out ([§229](#229-consensus_votes_to_proposer-is-on-by-default-votes-go-to-the-proposer-only-for-a-cluster-or-groups-proposal-or-a-verified-electorate-2440-874)).

**Will the compiler tell me?** For a `SystemStats` struct literal, yes: it gains two fields. For the routes, no: they
are a run-time change. No wire, frame, `ConsensusMsg` variant or configuration field changes; the warm-up is the
existing `Ping`. A recording made before 2.44.0 with the switch on diverges at the first warm-up's writer event, and
the divergence is reported (§197's replay note).

- ***Check:*** `cargo test --lib -- electorate_routes:: consensus_votes_to_proposer_tests:: shard_drop_tests::`.
- **Code:** `src/agent/electorate_routes.rs` (the set, `warm`, `release_stale`, `route_wanted`); `src/consensus.rs`
  (`warm_electorate_route`, called from `run_consensus_listener`'s admitted `PREPARE*` and `PROPOSE*` arms);
  `src/agent/tasks.rs` (`run_gossip_shard`'s `ForwardHint::Individual` arm; the health tick's release). Design:
  `docs/design/consensus-votes-individual.md` §8.

## 228. A carry superseded at the live record counts a conflict when the carrier's own acceptor holds another value above it (unreleased, #1009)

**What changes.** When a carry ballot ends `Superseded` and the slot's top decision record is the very envelope the
carry set out to carry, `carry_slot` used to count the slot as carried. It now also reads this node's own acceptor
memory for the slot. If that memory holds an acceptance **above the record's ballot** of another value, the slot is
counted as a conflict. Values are compared by envelope identity, or by digest for an acceptance known only by digest
or a legacy value. The conflict is counted as any other: `commit_conflicts`, `mycelium_electorate_carry_conflicts_total`,
the carry-conflict warning, and the slot named in the completion's `conflicts`. The completion still completes.

**Why.** With `consensus_record_acceptance_group` off at the carrier (the 2.41.0 default), a carrier that holds the
predecessor's decision record can adopt a shared member's outvoted acceptance and claim it. If it reads the shared
member's vote before its own listener's refusal, the two are a quorum. The commit is then refused at the live record,
so nothing is decided, but a majority of the successor now holds the outvoted value above the decision. §8.5 says this
gap is "detected, not prevented" and that the completion reports the slot. In this order the completion reported
`conflicts: 0`. The carrier can tell from its own memory, so it now reports the slot.

**Who is affected.** An operator who reads `commit_conflicts`, the carry-conflict metric or a completion's
`conflicts` while migrating between overlapping electorates with the switch off. The count can rise where it did not.
Nothing that is decided or read changes.

**What does not change.** What the successor decides and reads; the completion itself; a carry whose ballot committed;
a re-carry of the carrier's own earlier decision (its acceptance is at the record's ballot, not above it).

**Will the compiler tell me?** No: a counter and a report.

**What you do.** Nothing, unless you alert on carry conflicts: read a new one as the stranded acceptance §107 describes.
Turning `consensus_record_acceptance_group` on at the carrier prevents it.

- ***Check:*** `cargo test --lib --features test-frame-filter -- with_the_group_unrecorded_a_carrier_holding_the_record
  with_the_group_unrecorded_a_recarry`.
- **Code:** `src/agent/migration.rs` (`carry_slot`, `own_acceptance_above_differs`).

## 229. `consensus_votes_to_proposer` is on by default; votes go to the proposer only for a `Cluster` or `Groups` proposal, or a verified electorate (2.44.0, #874)

**What changes.** `GossipConfig::consensus_votes_to_proposer`, a switch since 2.42.0 and off by default in 2.42.0 and
2.43.0 ([§197](#197-phase-2-votes-addressed-to-the-proposer-behind-consensus_votes_to_proposer-off-by-default-2420-874)),
is **`true` by default**, and **what it does is narrowed** (the maintainer's decision of 2026-12-16; design note §9).
With it on, a node's consensus listener sends both phase-2 vote forms (`VoteForValue`, `VoteWithLocality`) `Individual`
to the proposer **only**:
- for a **`Cluster`** proposal, or a **`Groups`** (cross-group) one;
- for a **`Group(g)`** proposal when this node holds a **verified electorate** for `g` and a route can carry the vote:
  the electorate has at most `k` members (this node's resolved fan-out, the routes' own size test), or the proposer is
  already one of this node's forwarding targets or pinned.

  Only the size condition (at most `k` members) opens an **electorate route** to the proposer (§227: a group of at most `k` members, at most
  `k` routes, outside `max_active_connections`; each proposer gains up to `g − 1` inbound connections per group, against
  its `max_connections`), and only where the proposer is a member in this node's `peers`. A direct route always wins:
  no electorate route opens to a proposer that is already a forwarding target or pinned here
  (`ElectorateRoutes::warm` returns `Warm::Direct` first), whichever condition sent the vote `Individual`; that route
  carries the vote. At the proposer itself the vote is addressed to this node and stays local: nothing is sent and no
  route opens.

**A `Group` proposal on a plain `grp/` roster keeps the group's scope**, as before #874, and so does **a verified
electorate larger than `k`** at a voter with no direct route to its proposer: no route opens there, and an unrouted vote
was not shown cheaper (the design note's §8.10, g = 15 at N = 30: 2 618 sends against 8 003 at scope first placed,
5 194 against 5 001 last placed; [`what-is-proven.md`](../operations/what-is-proven.md#unrouted-vote-above-group-scope-past-k)).
This keeps a fleet-wide `consensus_electorate` larger than `k` voting at its scope. With the switch off, every vote goes
at its proposal's scope and no route opens.

A configuration file that does not name `consensus_votes_to_proposer` takes the new default: the field no longer carries
a field-level `#[serde(default)]`, which would have read a missing key as `false`.

**For operators who turned the switch on in 2.42.0 or 2.43.0:** it sent every vote `Individual`. From 2.44.0, **a
plain group's votes go at the group's scope again**: its other members admit and verify them, and the delivered metric
for `consensus.vote` rises on them. In a full mesh that costs `(g − 1)²` sends a vote instead of one. To keep one-send
votes for such a group, declare it an electorate (`declare_electorate`).

**Why.** Only the proposer counts a phase-2 vote, and at the proposal's scope every member admits, decodes and
verifies every other member's votes (`2g(g − 1)` admissions a ballot instead of `2(g − 1)`). Addressed to the proposer,
a vote is cheaper only where something carries it directly or its flood is no larger than the scope's. Measured (design
note §8.10): for a verified electorate, routes keep a vote at about one send, 4.1–14.4 sends a ballot against 512–4 036
at the group's scope, at N = 30 and 64; for a `Cluster` proposal, 4 794.0 against 17 147.6. For a plain group no route
opens (§227), and its unrouted `Individual` votes cost more than the group's scope in a partial mesh: 946.9 against
525.8 and 2 567.9 against 1 746.5 (TLS, g = 3 and 7), 1 483.0 against 1 009.2 (Sparse), and 1.2–1.5× at 30 nodes and
2.9–3.2× at 64 for a low-in-degree group (§6.2). So the default sends `Individual` only where it measured cheaper: where a route can carry the vote. A
`Groups` proposal forwards as the same full flood as a `Cluster` one, so the Cluster comparison applies to it
(*inferred*, not measured).

**The degraded cases.** Where a vote goes `Individual` and no route can hold, it floods:
- **A proposer its voters cannot dial** (a firewall, a connection cap, a refused handshake) while other nodes reach it.
  Measured (§8.10: N = 30, an electorate of five, all four voters undialable, 12 ballots): **about 21 700 sends with
  the switch on, with or without routes, against 12 527 at the group's scope — about 1.7×**. The scope arm ran on a
  mesh of its own, so the two are unpaired. Every ballot committed. In that case the default costs more bandwidth than
  2.43.0's default did.
- **A full route set** (more proposers than `k`): §8.10's Cap cell, cap forced to 2, **1 646.3 sends a ballot against
  1 585.2 at the group's scope**, about 4 % more.

Both show as `electorate_route_floods` rising beside `individual_flood_fallbacks` (`tuning.md`, *Electorate routes*).

**The liveness trade** (§197, *One copy of each vote*). A vote over a direct route is one copy; if the writer's queue
is full it is lost, counted in `dropped_frames`, and the ballot retries after its phase timeout. In §8.10 every ballot
committed in every cell; how many retried after a lost copy was not measured (design note §9.5).

**Opting out.** Set `consensus_votes_to_proposer = false` in the node's configuration, or
`GOSSIP_CONSENSUS_VOTES_TO_PROPOSER=false` (any value but `1`, `true`, `yes`, `on`), or the field in code. The node then
votes at every proposal's scope and opens no route, exactly as 2.43.0 did on its default. Opt out on an electorate's
members where its proposer cannot be dialled from them and the sends matter more than the admissions saved. Nodes on
and off mix in any order and any release, and a voter whose electorate view differs from the proposer's is still
counted: a proposer counts a vote whatever its scope.

**Will the compiler tell me?** No: a default and a rule at run time. No wire, frame, `ConsensusMsg` variant or signed
byte changes. A recording made with the switch in another position, or before 2.44.0 with it on, diverges at the first
vote forward whose scope differs, and the divergence is reported (§197's replay note).

**What you do.** To take the default, nothing; before upgrading, re-baseline `individual_flood_fallbacks`,
`gossip_signals_delivered_total{kind="consensus.vote"}` and connection counts, move any in-process reader of other
proposers' votes to the decision (`COMMIT`, `consensus/life/…`), and check proposers near `max_connections`. To keep
2.43.0's default behaviour, opt out as above.

- ***Check:*** `cargo test --lib --features tls,test-frame-filter -- consensus_votes_to_proposer_tests::
  electorate_routes::` (`a_plain_group_votes_at_the_groups_scope_with_the_switch_on`,
  `a_default_voter_in_a_verified_electorate_votes_individual_and_warms_a_route`,
  `a_cluster_ballot_votes_individual_by_default`, `with_the_switch_off_every_vote_goes_at_the_proposals_scope`,
  `a_group_scope_vote_beside_an_individual_one_is_counted_and_both_commit`,
  `an_electorate_larger_than_k_votes_at_the_groups_scope_without_a_direct_route`,
  `a_default_node_votes_to_the_proposer_beside_one_that_opts_out`) and `cargo test -p mycelium-core --lib --
  votes_to_proposer an_empty_configuration_file`.
- **Code:** `mycelium-core/src/config.rs` (`GossipConfig::default`, `consensus_votes_to_proposer`); `src/consensus.rs`
  (`ConsensusEngine::phase2_vote_scope`, called from `run_consensus_listener`; `warm_electorate_route`). Design:
  `docs/design/consensus-votes-individual.md` §9 (the decision and the flip) and §8.10 (the measurement).

## 231. A cancel's answer is bounded; past the bound it is `delivery_unknown`, and `notifications/cancelled` answers at once (unreleased, identity-and-lifecycle §9 O17)

**What changes.** A gateway's cancel doors no longer wait without bound for the revocation to reach disk.

- **`/a2a` `tasks/cancel` and `CancelTask`** wait at most `cancel_answer_timeout_ms` (default **5 000 ms**), counted
  from the request's arrival. The bound covers the revocation's durable write and, where the task's send answered
  while the cancel was being recorded, the wait for the provider's answer to the forward (up to 6 s before). Past
  it the door answers a JSON-RPC **result**: the task as it stands — `submitted` or `working` (in 1.0's spelling
  `TASK_STATE_SUBMITTED` or `TASK_STATE_WORKING`), never `canceled` —
  with `metadata.mycelium.cancel = "delivery_unknown"` on the task, in every generation, the pre-0.2 one included.
  Before, it waited, and answered `canceled`, `-32002`, or the `-32603` error.
- **An unknown outcome is answered the same way, inside the bound too** (the lead's decision M1 on #1028's review,
  2026-12-17, made under delegation and checked against the receipts rule): where the provider's answer to the forward
  was lost or forgotten, or the write's task ended without an answer (a panic, an abort), the cancel is answered the
  same delivery-unknown result. Before, those were the `-32603` error. **`-32603` is now only a write the disk
  refused.** The task's own send, which waits for the cancel (ER26), still answers `-32603` for an undecided record.
- **The write runs on** on a task of its own, never dropped by the bound: it is synced, applied and gossiped as
  before, and it decides a parked send and writes the task's record before it lets the send answer (ER26's one
  reading, unchanged).
- **A repeat cancel of the same task** joins the write in flight — no second write — and, once that write has
  settled, answers its final state: `canceled`, or the `-32603` refusal. A repeat after a `-32603` writes afresh, as
  before.
- **`/mcp` `notifications/cancelled`** answers `202` at once; before, the `202` waited for the disk. A write the disk
  refuses is logged, as before.
- **The dispatch-side revokes** — a call cancelled before it was sent (`cancelled_before_sent`), and a call the
  gateway could not hand on (`not_sent`, #864) — answer the client within the same bound; the revocation's write
  runs on.

**Why.** The gateway promises only what it knows. When it answers, it knows it signed the revocation and forwarded it;
it may not yet know the record is on disk. Under the receipts ADR (`docs/design/contracts-receipts.md` §2, rule 3) a
timeout returns partial evidence or `DeliveryUnknown`, never a negative — so past the bound the door answers what it
knows, as a result, not as an error that reads as "the cancel was refused".

**Who is affected.** An A2A client that cancels a task on a gateway minting `call:` mandates, where the disk or the
provider's answer is slow: it can now receive a result whose `status.state` is not `canceled`. Read
`result.metadata.mycelium.cancel`: `"delivery_unknown"` means the stop was signed and, where a forward applies, sent, and its record is still being
written or its outcome is not known here; poll `tasks/get` or cancel again (a repeat joins the write in flight and
answers its outcome). An MCP client whose
`notifications/cancelled` used to take as long as the disk. An operator who wants the old wait sets
`cancel_answer_timeout_ms` up to 300 000.

**What does not change.** The forward and the provider's stop (§9 O10); the journals' sync (§9 O12); the crash bound
(a gateway that crashes before the write returns keeps no record of it); `GossipAgent::cancel_call`, whose
`CancelReceipt` still exists only once the revocation is on disk; the `-32603` error for a write the disk refused,
which a repeat cancel still answers.

**Will the compiler tell me?** No: a wire answer and a new optional setting. `GossipConfig` is `#[non_exhaustive]`.

**What you do.** In an A2A client, read `result.metadata.mycelium.cancel` before reading a cancel's `status.state` as
final. Nothing else, unless you alert on the new counters: `GET /stats` `call_cancel_forwards`
(`door_answers_delivery_unknown`, `door_writes_joined`, `revokes_past_bound`) and the metrics
`mycelium_gateway_cancel_answers_delivery_unknown_total` and `mycelium_gateway_call_revokes_past_bound_total{site}`.

- ***Check:*** `cargo test --lib --features compliance,a2a -- answers_delivery_unknown within_the_bound
  starts_no_second_write not_durable_on_repeat fresh_write applied_and_gossiped decided_once
  after_the_write_lands_returns_canceled answers_202_while_the_write_is_held
  answers_delivery_unknown spelling counted_unknown`.
- **Code:** `src/agent/a2a.rs` (`handle_tasks_cancel_from`, `decide_cancel`, `answer_at_the_bound`),
  `src/agent/call_cancel.rs` (`DoorWrite`, `begin_door_cancel`, `cancel_mcp_call`, `revoke_within_bound`),
  `mycelium-core/src/config.rs` (`cancel_answer_timeout_ms`).

## 233. Every gateway route is closed unless declared public (unreleased, SR1)

**What changes.** On a gateway with a credential model (`gateway_auth_token`, or with `compliance` a token table or
`[oidc]`), a route handed to the gateway answers without a bearer only when it is **declared public**.

- **A router merged with `with_http_routes` is gated, every route of it and its fallback.** Before, the merged
  routers were gated by a prefix test on the raw request path: `/gateway/…` went through `gateway_auth`, `/a2a`
  through its optional auth, `/federation/…` through the federation credential, and **any other path answered
  without a bearer**. Now every route such a router brings goes through `gateway_auth`: a bearer, and under
  `compliance` the scope `required_scope` names for it, deny-by-default `admin` for a path the library does not know.
  A fallback the router sets (`Router::fallback`) answers every path no route matched, so it is gated too; a request
  it answers has no matched route and goes through `gateway_auth`.
- **In a `tls` build, a merged route under `/federation/` now takes `gateway_auth`, not the federation credential.**
  The prefix gate sent any merged `/federation/…` path to the federation credential. Only the library's own
  `/federation/catalog` is admitted by it now, declared in the library's route table; an application route under
  `/federation/` needs a bearer like any other merged route.
- **`GossipAgent::with_declared_routes(DeclaredRoutes)`** is new. `DeclaredRoutes::public(path, reason, handler)`
  declares a route public, with the reason, which is logged at start with the rest of the public set;
  `DeclaredRoutes::gated(path, scope, handler)` declares it gated under its own scope, which `gateway_auth` reads in
  place of `required_scope`'s and names in a `403`. **Refused at registration**, each a panic in the builder: a public
  wildcard (`{*rest}`); a public path whose first segment is a parameter (`/{seg}/probe` would serve `/gateway/probe`);
  a public path under `/gateway/` or `/federation/`; a parameter anywhere under `/.well-known/`, so `/.well-known` is
  never a public prefix and each path under it is declared whole; a path declared twice; an empty reason or scope. A
  parameter after a literal first segment is allowed (`/bulk/{corr_id}`).
- **Two routers that register one path and method refuse the start.** axum refuses the merge with a panic.
  Before, every router was merged as it was registered, so the panic was at `with_http_routes`; now the routers are
  merged when the gateway's router is assembled, which `start()` does before anything else it starts — no listener,
  no loop, the boundary not passed, the routes left registered. `start()` returns an error; under `panic = "abort"` (Mycelium's own release profile) the process aborts at start instead, still before any side effect. That includes `with_a2a()` beside an application's own `/a2a`. Another
  method on a declared path still merges, and is gated by its own router.
- **The decision reads `MatchedPath`**, the pattern the router resolved the request to, never the raw path.
- **The library's own routes are registered with their policies**, and the public set is read from that table:
  `/health`, `/ready`, `/stats`, `/metrics` and `/bulk/{corr_id}` (a capability URL) public; the A2A card paths
  (`/.well-known/agent-card.json`, `/.well-known/agent.json`) public one by one; `POST /a2a` admitted by its evaluator,
  as before; `/federation/catalog` (`tls` only) admitted by the federation credential, as before; `/mcp`,
  `/signals/{kind}` and `/consensus/{*slot}` gated, as before. `http::PUBLIC_PATHS` and `COMPANION_PUBLIC_PATHS` are
  gone.
- **skillrunner's `/mgmt` dashboard needs a bearer** (decided 2026-12-18): it is merged without a declaration, so under
  `compliance` it needs `admin`. The page reads only gated routes, so a caller without a bearer could not use it anyway.

- **`gw.extra_routes_auth` is a guarantee** (rev 1), resolving `enforced` on a gateway with a credential model and
  `not_configured` on one without. It was a DOC-ONLY class. **`secure-single-domain` moves to rev 6 and
  `secure-multi-domain` to rev 2**, each requiring it (21 and 28 ids). It resolves on the predicate `gw.not_open` reads,
  which both profiles already require, so the new revisions admit every node the old ones admitted; a tool that pins a
  revision or a profile's size moves with it.

**Why.** The gateway promises to answer without a credential only the paths it chose to expose. A gate that infers
exposure from how a path is spelled cannot keep that promise for a path it has never seen: a companion or embedder
route outside the three prefixes was public by construction, and only review could find one. skillrunner's `/mgmt`
was such a route, in no list (`docs/plans/external-security-review-2026-12-17.md` row SR1).

**Who is affected.** An embedder or operator of a gateway with a credential model that merges, with
`with_http_routes`, a route or a fallback meant to answer without a bearer: it now answers `401`.
`mycelium-agentfacts`' two `/.well-known/agent-facts*` routes were such routes: SR1's agentfacts PR declares them
public, each with its reason, so they answer without a bearer. Its `agent_facts_router` is gone: a **source break
outside the deprecation ledger**, which the compiler names. The function's routes are gated under SR1, so a deprecated
alias would compile into a silent `401`; and the crates ship as git tags, not published to a registry (`RELEASING.md`
§ Publishing). Call `mount_agent_facts(&agent, opts)`, or hand `agent_facts_routes(agent, opts)` to
`with_declared_routes`. An embedder whose routers conflict: `start()` now
returns the error instead of the registration panicking. Anyone who opens skillrunner's `/mgmt` without a bearer.
**A gateway with no credential model is unchanged**: `gateway_auth` admits every request there, declared or not. **The
CORS preflight** is answered before the gate, and **the library's 404 and 405** are unchanged. **A mixed fleet sees
nothing**: the change is per node and HTTP only; no wire change.

**Will the compiler tell me?** No: `with_http_routes` keeps its signature, and the change is what its routes answer.
Yes for `mycelium_agentfacts::agent_facts_router`, which is removed: a source break outside the ledger, because a
deprecated alias would compile into a silent `401`.

**What you do.** Declare each route meant to be public:

```rust
let routes = mycelium::DeclaredRoutes::new()
    .public("/app/status", "a status page for the load balancer", axum::routing::get(status));
agent.with_declared_routes(routes); // before start()
```

Leave every other route on `with_http_routes`, or declare it gated with the scope it needs. Send a bearer to
skillrunner's `/mgmt`. Handle `start()`'s error where two of your routers could register the same path and method; under
`panic = "abort"` it is an abort at start, before the node has started anything.

- ***Check:*** `cargo test --lib -- an_undeclared_merged_route_outside_the_gated_prefixes_answers_401
  a_route_declared_public_answers_without_a_bearer every_registered_route_is_in_the_public_set_or_closed
  a_merged_routers_fallback_is_gated a_route_conflict_between_routers_is_an_error_of_start
  a_route_conflict_refuses_start_with_nothing_started
  a_public_wildcard_a_public_gated_family_and_a_second_declaration_are_refused`; `cargo test --lib --features
  compliance -- a_merged_route_requires_its_declared_scope`; `cargo test --lib --
  the_extra_routes_guarantee_reads_enforced_with_the_default_closed_layer the_secure_profiles_required_set_is_pinned`;
  `cargo test -p mycelium-agentfacts -- on_a_credentialed_gateway_each_public_route_answers_without_a_bearer
  every_route_is_declared_public_with_a_reason`.
- **Code:** `src/agent/http/mod.rs` (`DeclaredRoutes`, `check_declaration`, `route_policy_gate`, `assemble_router`,
  `library_routes`, `A2A_ROUTES`, `FEDERATION_ROUTES`), `src/agent/http/authz.rs` (`DeclaredScope`, `gateway_auth`),
  `src/agent/lifecycle.rs` (the router assembled inside `start()`), `src/agent/guarantee.rs` (`gw.extra_routes_auth`,
  the two profiles), `mycelium-agentfacts/src/http.rs` (`agent_facts_routes`, `mount_agent_facts`).

## 234. The capability host's confinement (unreleased, SR3)

SR3 (`docs/plans/external-security-review-2026-12-17.md`, decided 2026-12-18) reports the wasm capability host's
confinement as guarantees and makes the production profiles require them. It lands in several PRs, and **this section
grows with them**: the memory cap first (below); the stem attaching its host policy, the two `stem.activation_*`
guarantees moving to the core, `Provisioner::new` becoming fallible, and the profiles' revision follow, each adding its
part here.

### The memory cap (SR3's B1)

**What changes.**

- **`[hosts].memory_limit_bytes` is new**: the most linear memory one hosted wasm component instance may hold, in
  total across its memories. Absent, it is the wasm host's `DEFAULT_MEMORY_LIMIT_BYTES` (256 MiB), the limit every
  instance had before. `validate()` refuses `0` (no component could start) and anything above 4 GiB
  (`MAX_HOSTED_MEMORY_LIMIT_BYTES`, the wasm32 address space), by name. The stem passes it to
  `WasmHost::with_memory_cap`.
- **An entry's signed `mem_bytes` is a request honoured only downward.** The instance's limit was 256 MiB whatever the
  entry declared; it is now the lesser of `mem_bytes` and the cap. `mem_bytes = 0` (undeclared) gets the cap, so an
  entry that declares nothing behaves as before under the default. **An entry that declares less than it uses has its
  start-up refused, or a `memory.grow` past its declaration answered `-1`.** A replacement instance after a trap runs
  under the same limit.
- **An entry whose `mem_bytes` is above the cap is refused at election**, rule `prov.eligible` **rev 4**, with the new
  reason **`memory_cap`**, counted in `mycelium_artifact_ineligible_skips_total{reason="memory_cap"}`. Before, it was
  installed and ran under 256 MiB, less than it signed for. The reason is distinct from the headroom reason `memory`
  because the remedy is: raise the cap on this host, where `memory` means a node with more free memory.
- **Blob and model entries are unaffected**: their `mem_bytes` remains a headroom request; the cap is the wasm
  runtime's (`ArtifactRuntime::memory_cap`, `None` by default).

**Why.** The instance limit was fixed: the operator could not lower it for a host that runs many components, and a
signed requirement was read only for headroom, never as the instance's bound. SR3 decided the cap is the operator's and
the signed request may only lower it, so a publisher cannot raise a host's bound and an entry is never run with less
than it declared.

**Who is affected.** An operator of a stem that hosts wasm components whose entries declare `mem_bytes`: an entry
that under-declares now fails to start or to grow, and one above 256 MiB (or above a cap you set) is no longer
installed. A publisher of such an entry. A dashboard keyed on `prov.eligible`'s reasons or revision. An entry that
declares `0` under the default cap, and every blob, are unchanged. No wire change; a mixed fleet sees each host decide
by its own cap.

**Will the compiler tell me?** No: a behaviour change at election and at install. The new trait method
`ArtifactRuntime::memory_cap` has a default, so an `ArtifactRuntime` written outside the crate still compiles.

**What you do.** Declare `mem_bytes` as what the component needs, or `0`; set `[hosts].memory_limit_bytes` at or above
the largest you host (or leave it at 256 MiB). An entry refused `memory_cap` is one to re-publish with a true
`mem_bytes`, or to host where the cap allows it.

- ***Check:*** `cargo test -p mycelium-wasm-host --lib --
  the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it
  hosts_memory_limit_bytes_reaches_the_stems_wasm_host`; `cargo test --lib -- the_loader_refuses_by_name`.
- **Code:** `src/capability_config.rs` (`HostsDecl::memory_limit_bytes`, `MAX_HOSTED_MEMORY_LIMIT_BYTES`),
  `mycelium-wasm-host/src/host.rs` (`WasmHost::with_memory_cap`, `instance_memory_limit`),
  `mycelium-wasm-host/src/runtime.rs` (`install_state`, `ArtifactRuntime::memory_cap`),
  `mycelium-wasm-host/src/provisioner.rs` (`eligibility`, `memory_cap`), `mycelium-wasm-host/src/stem.rs`
  (`wasm_host_for`), `mycelium-wasm-host/src/rules.rs` (`prov.eligible` rev 4).
