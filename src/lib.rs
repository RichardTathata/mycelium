//! # mycelium — a coordinator-free substrate for AI agent fleets
//!
//! **A fleet that grows the capabilities it lacks, under rules it can show it kept.**
//!
//! Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.
//!
//! An embedded, broker-less library in three layers, with capability discovery across them:
//!
//! - **Layer I — KV store**: epidemic last-write-wins state propagation over TCP.
//!   Every agent holds an eventually-consistent view of the full cluster's key-value state.
//! - **Layer II — Signal mesh**: ephemeral scoped events that flood the cluster epidemically.
//!   Each agent holds a local [`Boundary`](signal::Boundary) (its receptor set) that decides
//!   whether it *acts* on an incoming signal — forwarding is always unconditional.
//! - **Layer III — Consensus**: opt-in epidemic agreement — ballots and quorum, `consistent_set`,
//!   locks, leader election, a durable log — reached for only where an operation needs it.
//! - **Capabilities**: discovery by *what a node does* — advertise, resolve, requirements and demand
//!   pressure, emergent groups — the atom every higher pattern is built from.
//!
//! Above them: RPC and bulk transfer, actor mailboxes, MCP tool routing, A2A interop, and the
//! contracts axis — typed receipts, gateway authorisation with an evidence journal, scoped
//! mandates, federated domains, deterministic replay (`mycelium-sim`).
//! Each agent chooses its own payload serialisation; the substrate routes by signal `kind`
//! string and carries opaque [`bytes::Bytes`].
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use mycelium::{GossipAgent, GossipConfig, NodeId, SignalScope, signal_kind};
//! use bytes::Bytes;
//! use std::{sync::Arc, time::Duration};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let node_id = NodeId::new("127.0.0.1", 7946)?;
//!     let mut config = GossipConfig::default();
//!     config.bind_port = 7946;   // the agent listens on `bind_port`, not the NodeId's port — set both
//!     config.bootstrap_peers = vec![NodeId::new("127.0.0.1", 7947)?];
//!
//!     let agent = Arc::new(GossipAgent::new(node_id, config));
//!     agent.start().await?;
//!
//!     // Layer 1 — KV state
//!     let _ = agent.kv().set("load/self", Bytes::from_static(b"queue=0"));
//!     let val = agent.kv().get("load/self");
//!
//!     // Layer 2 — signals
//!     agent.mesh().join_group("nlp");
//!     agent.mesh().emit(signal_kind::INVOKE, SignalScope::Group("nlp".into()), Bytes::new());
//!
//!     agent.shutdown().await;
//!     Ok(())
//! }
//! ```
//!
//! See [`GossipAgent`] for the full API. See [`GossipConfig`] for all tunable parameters.
//! See [ROADMAP.md](https://github.com/RichardTathata/mycelium/blob/main/ROADMAP.md) for the
//! layer-by-layer architecture and higher-layer design.
//!
//! **Building a use case on top of Mycelium?** Start with
//! [Building on Mycelium](https://github.com/RichardTathata/mycelium/blob/main/docs/guide/building-on-mycelium.md)
//! — the integrator contract (dependency, public-API-only rule, reserved KV prefixes, the
//! invariants to respect, and a copyable `CLAUDE.md` snippet), then the
//! [FAQ](https://github.com/RichardTathata/mycelium/blob/main/docs/guide/faq.md).
//!
//! ## Crate layout — `mycelium` vs `mycelium-core`
//!
//! This crate is the **full runtime** (Layers I + II + III: gossip KV, signal mesh,
//! consensus, capabilities, services, the HTTP/MCP/A2A gateway, and TLS/RBAC/audit) and is
//! what most users want. The Layers I + II substrate alone — gossip KV + signal/boundary mesh,
//! with no Axum/gateway and roughly a third of the dependency tree — lives in the separate
//! [`mycelium-core`](https://crates.io/crates/mycelium-core) crate, which `mycelium`
//! re-exports and depends on. Depend on `mycelium-core` directly only for a minimal embed that
//! needs last-write-wins KV propagation and the scoped event mesh but not RPC, consensus, the
//! capability system, or the gateway. The crate boundary makes the inverted-dependency
//! invariant a compile-time guarantee (the substrate cannot reference the layers above it).
//! You can also trim *this* crate toward the core with `default-features = false` (drops the
//! gateway) and `--features gateway` without `consensus` (drops the agreement layer); a
//! consensus-disabled node still forwards PROPOSE/VOTE/COMMIT, it just never acts. The split
//! landed in v2.0 M1 — see [ROADMAP.md](https://github.com/RichardTathata/mycelium/blob/main/ROADMAP.md)
//! §v2.0 Milestones for the rationale.
//!
//! ## KV namespace ownership
//!
//! The KV store is the single substrate; higher layers own dedicated key
//! prefixes. Higher layers write directly to their prefix via
//! `make_gossip_update` + `apply_and_notify`. This is intentional and not a
//! layer violation: ownership is documented, encoding is shared, and no
//! foreign writer ever touches another layer's prefix.
//!
//! | Prefix                              | Owner / purpose                                              |
//! |-------------------------------------|--------------------------------------------------------------|
//! | `grp/{group}/{node}`                | Signal Mesh — group membership                               |
//! | `sys/load/{node}/{kind}`            | Signal Mesh — opacity (load + auto-opacity composition)      |
//! | `sys/load/{node}/req/{ns}/{name}`   | Phase 3 requirement opacity (composes via `is_self_opaque`)  |
//! | `sys/load/{node}/group-req/{g}/{i}` | Group-requirement opacity; written by the emergent-group membership task when a `CapabilityGroupDef::requires` filter is unsatisfied — for an emergent group's member, and for a governed group's live member that matches its filter (ER9) |
//! | `sys/quorum/{kind}/{sender}`        | Persistent quorum evidence                                   |
//! | `sys/topology-override/{group}`     | Consensus — operator escape hatch (value: `b"true"`); written through `POST /gateway/govern/topology-override` (`govern:write`; audited with `compliance`) |
//! | `sys/health/{node}`                 | Emergent detectors (Phase 2) — periodic store self-report feeding cross-node store-convergence |
//! | `sys/rate/{observer}/{sender}`      | Distributed rate observation (WS-C M7) — per-observer rate evidence, fps as ASCII u64, short-TTL |
//! | `sys/role/{node}`                   | RBAC — signature-verified role claim (checked against `sys/identity/{node}` at read) |
//! | `sys/audit/{node}/{seq}`            | WS2 audit — per-node hash-chained, Ed25519-signed tamper-evident record (`compliance`) |
//! | `audit/{ts_unix_nanos}/{node}`      | SkillRunner's **plain** audit trail *without* `compliance` (`src/bin/skillrunner/audit.rs`) — unsigned, time-keyed JSON; with `compliance` the same records go to `sys/audit/…` instead |
//! | `sys/audit-checkpoint/{node}/{seq}` | WS-D audit — signed mid-chain boundary enabling export-then-prune retention (`compliance`) |
//! | `sys/revocation/{node}/{key-hex}/{revoker-hex}/{kind}` | One of a node's keys has ended, `retired` or `stolen`, and since when ([`SignedRevocation`]): signed by the node's newer key pair, with both keys' certificate records; honoured by every verifier of a node's key (`tls`) |
//! | `sys/ca-revocation/{node}/{key-hex}/{digest-hex}` | The fleet's CA has ended one of a node's keys ([`SignedCaRevocation`]), signed by the CA's key pair (`mycelium tls revoke`) and written by any member (`tls`) |
//! | `sys/identity-cert/{node}/{key-hex}` | post-360 row Q — a node's **certificate record**: a CA-issued certificate naming the node by `mycelium://<node>`, then the CA's endorsement of the node's key pair (`mycelium_core::tls::NodeRecord`); the only source of key standing (`tls`) |
//! | `sys/client-cert/{principal-hex}/{key-hex}` | identity-and-lifecycle I1 — a service's **client certificate**: the DER of a CA-issued certificate naming `mycelium-client://{issuer}/{name}` for the principal `token:{issuer}/{name}`, issuance (ms) in the serial; published by `POST /gateway/identity/client-cert`, judged by the certificate, never by write time; the newest supersedes (`tls`). Also identity-and-lifecycle I7's **consent certificates**, `mycelium-consent://{issuer}/{name}` over a P-256 key with its grade, for `consent:{issuer}/{name}` — `{key-hex}` the 130-digit X9.63 point; each principal its own supersession |
//! | `sys/ca-commit/{node}/{predecessor-hex}` | identity-and-lifecycle I2 (PR 2b) — a **CA commitment a node pinned**, one key per committing CA (`{predecessor-hex}` the SHA-256 of that CA's certificate), republished by that node while it trusts that CA: the `ca-commit.pem` document (the successor CA's certificate and the old CA's signature over it, `mycelium tls commit`). **For detection only**: a node pins a commitment from the file its operator placed (`{auto_cert_dir}/ca-commit.pem`) and from nowhere else — a copy here is never a source of a pin. **Verified at read**: a reader checks a copy against a root it trusts (the old CA signed it) and compares it with its own pin; one that fails is read as absent and counted (`GET /stats` `ca_commitment_unverified`), one that verifies and differs from the pin the reader holds for that copy's CA is refused and counted (`ca_commitment_conflict`) — two commitments from one CA are a mistake or a stolen CA key. Bounded against a member flooding the prefix: a value over 4 KiB is skipped unread, a scan reads 1,024 copies in key order, and what it left is a gauge (`ca_commitment_scan_skipped`). Absence means no detection, never a different trust (`tls`) |
//! | `sys/capauthz/{ns}/{name}/{digest}` | Who may provide a capability: a [`StandingRecord`] an authority signed (`mycelium authority capability-policy`), written by any member. Counts under a key on the reader's list (`capability_authorities`) (`tls`; applied under `compliance`) |
//! | `sys/config/{param}`               | `ClusterTuner` advisory config (WS-C M9) — a fleet recommendation a node may adopt, today `writer_channel_depth` (u64 LE), written only when it changes (`src/agent/cluster_tuner.rs`, `CONFIG_PREFIX`) |
//! | `sys/govern/timing`                 | Timing governor — the fleet timing intent (evaporating soft state; local-wins), written through `POST /gateway/govern/timing` (`src/agent/timing_governor.rs`, `TIMING_INTENT_KEY`) |
//! | `sys/govern/fleet`                  | Tuning governor — the fleet tuning intent, written through `POST /gateway/govern/tuning` (`src/agent/tuning_governor.rs`, `GOVERN_FLEET_KEY`) |
//! | `sys/govern/membership/{group}`     | Membership governor — one evaporating `MembershipIntent` per governed group, written through `POST /gateway/govern/membership` (`src/agent/membership_governor.rs`, `MEMBERSHIP_PREFIX`) |
//! | `consensus/committed/{slot}`        | Consensus — committed slot state                             |
//! | `consensus/electorate-cert/{group}/{epoch}` · `…/{group}/retire` · `…/{group}/carried/{predecessor}` · `…/{group}/drop/{predecessor}` | Electorate certificates (P2) — the decided envelope and the signed votes that decided a genesis `electorate/{group}/{epoch}` (every member it names), a retirement `electorate/{group}/retire` (a strict majority of the retired electorate), a migration's completion `electorate/{group}/carried/{predecessor}` or a drop `electorate/{group}/drop/{predecessor}` (a strict majority of the successor), whose values are the `ElectorateDecl` / `Retirement` / `Completion` / `PredecessorDrop` under `consensus/committed/`; written by the deciding proposer; a node adopts a record only when its certificate verifies (`src/agent/electorate.rs`, `ELECTORATE_CERT_PREFIX`) |
//! | `consensus/ballot/{slot}`           | Consensus — ballot tracking, a liveness aid; kept across commits (2.30.0) so a proposer usually draws above the last ballot; last-writer-wins, not monotonic across nodes — the decided floor and each acceptor's promise keep a draw above what it has seen |
//! | `consensus/decided/{slot}`          | Consensus — the ballot the slot's latest commit was decided at (u64 LE); a floor below which acceptors refuse (2.30.0) |
//! | `consensus/lease/{slot}`            | Consensus — the **legacy** epoch-lease window (u64 LE ms), written beside the decision record and reported by `GET /consensus/{slot}`; no reader decides by it |
//! | `consensus/life/{slot}/{ballot}`    | Consensus (2.32.0, row A) — the **decision record**: the decision envelope (value, window or permanent, lineage, original proposer, fencing token) decided at that ballot, the same bytes from every writer; readers take the highest ballot. `{slot}` is escaped (`%`→`%25`, `/`→`%2F`). A record below the slot's top is tombstoned by collection (`docs/design/lock-lifecycle.md`) |
//! | `consensus/life/{slot}/s`           | Consensus (2.32.0) — the slot's **sentinel**: written with its first decision record, never collected, so a slot that has had records is told from one never decided |
//! | `consensus/life/{slot}/end/{lineage}-{proposer}` | Consensus (2.32.0) — a **release marker**: ends the decision lineage it names; written by the holder, never by a record write |
//! | `consensus/life/{slot}/v/{digest}`  | Consensus (2.32.0) — a decision value over 4 KiB, content-addressed |
//! | `consensus/trust/{group}/{node}`    | Consensus — trust slices                                     |
//! | `cap/{node}/{ns}/{name}`            | Node-level capability advertisements                         |
//! | `cap/{node}/locality/self`          | Locality — a `LocalityPath`, not a capability (under `cap/` but skipped by capability scans) |
//! | `req/{node}/{ns}/{name}`            | Node-level requirement declarations                          |
//! | `cap-group/{group}`                 | Emergent capability-group definitions                        |
//! | `gcap/{group}/{ns}/{name}/{contrib}`| Group-level capability projections — written by a node that matches the group's filter: on that match for an emergent group, and while it is in `grp/{group}/` for a governed one (ER9) |
//! | `mailbox/{target}/{kind}/{hlc_hex}/{sender}` | Service Patterns — event mailbox entries (value: `sender_len(2LE) | sender_bytes | payload`); the sender segment keeps two senders' events at one stamp apart (ER1); the 2.40 shape `…/{hlc_hex}` is still read |
//! | `schemas/{schema_id}`              | Schema registry — authoritative JSON Schema bytes for a capability `schema_id`; written via `publish_schema`; gossip-propagated and WAL-persisted |
//! | `tools/{name}/{node}`              | Layer IV MCP tool registrations (value: JSON Schema bytes). Written by the node only — `register_mcp_tool*`, a bridge, a hosted component, or a gateway client's `POST /gateway/mcp/provide` stream (scope `mcp:provide`, #974), which the node registers for the client, marks `x-mycelium-gateway-hosted` (callable only through that node's gateway) and withdraws when the stream ends; the raw KV routes refuse the prefix (§19) |
//! | `agent/{node}/state`               | Layer V agent state machine — current state string (gossips to mesh) |
//! | `agent/{node}/policy`              | Layer V serialised AgentPolicy (readable by monitors/supervisors) |
//! | `agent/{node}/task/current/turn`   | Layer V turn counter for `max_turns` enforcement              |
//! | `agent/{node}/task/current/calls`  | Layer V tool-call counter for `tool_budget` enforcement       |
//! | `grant/{agent}/{request}`          | adopter-surface X3 — a grant request the agent's state machine wrote (tool, arguments digest and rendering, policy revision, expiry) or a gateway for a client, signed as `grant/request` by the node that asked, which the id and `asked_by` name (`grant_requests`); anything else here is read as absent and counted (`/stats` `grant_requests_unverified`); route-owned: the raw KV routes refuse the prefix, to read as to write, and leave its names out of the listing. A decision names its tool, resource, digest and expiry (`Shown`, identity-and-lifecycle I7-S), and the addressed node refuses one this record contradicts, and a record that disagrees with itself |
//! | `grant/{agent}/{request}/issued`   | the signed grant (`SignedMandateGrant`, scope `grant:{request}`) written by `POST /gateway/grants/{agent}/{request}` (`grant:issue`) |
//! | `grant/{agent}/{request}/refused`  | a supervisor's refusal, with who refused and why, signed as `grant/refusal` by the node that answered, for this request (`grant_refusals`); anything else here is read as absent and counted (`/stats` `grant_refusals_unverified`) |
//! | `grant/{agent}/{request}/checkpoint` | the issuing node's revocation checkpoint for the grant's scope — sequence 1 at issue (nothing revoked), sequence 2 at revocation (the term named); every node's authority is fed it from the KV, so a grant issued or revoked at one node is known at every other |
//! | `grant/{agent}/{request}/revoked`  | the issuing node's revocation, the same signed checkpoint of sequence 2, at a key of its own: a door refuses a new call where anything was ever written here, a deletion included, and the issuing node writes it again while the grant stands (`grant_revocations`) |
//! | `call/{gateway}/{term}/checkpoint` | identity-and-lifecycle I4 — a `call:` mandate's revocation checkpoint for its scope `call:{term}`, written by the gateway that issued the mandate (`{gateway}` its `node:` principal): sequence 1 at the mint, the next to cancel the call. A provider reads its own copy when it admits the call (`ExecutionAuthority::assess_call`) and is fed it afterwards only while it holds the call's window. Route-owned: the raw KV routes refuse the prefix (`protected_key`). **Verified at read**: any member can gossip a key here, so a copy is used only when its body names the gateway and scope of its key and is signed by that gateway's node key; one that fails is treated as absent and counted (`GET /stats` `call_checkpoints_refused`). Written durably by a gateway with `gateway_mint_call_mandates` before it sends the call, and again — sequence 2, the term revoked — to cancel it; the gateway re-asserts its own value when another lands at the key (`call_checkpoints_reasserted`). Collected past D-5's floor (`agent::call_issuer`) |
//! | `call/{gateway}/{term}/revoked-{tag}` | the gateway's cancel of the call, the same signed checkpoint, at a key of its own (#1225), which a hash of the signature on the call's mandate tells and no record says: a provider begins no call where anything was ever written here, a deletion included, and the gateway writes it again while the call's window stands |
//! | `call/{gateway}/{term}/window` | identity-and-lifecycle I4, PR 2 — the end of the `call:` mandate's window (`CallWindow`, signed by the issuing gateway's node key as `call/window`), written beside the first checkpoint: what any node reads D-5's retention floor from, the window's end + 2·skew + `max_drain_secs`. **Verified at read** (body against key, signature under the key's gateway); one that fails is absent, and the collector then keeps the pair to the checkpoint's `issued_at_ms` + `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs` — a forged record only delays collection. Route-owned with `call/` |
//! | `grant/{agent}/{request}/consumed` | written by the agent's commit: the request's grant admitted one transition, so the same tool and arguments ask again |
//! | `grant/{agent}/{request}/used/{door}` | written by an enforcement point (`gateway`, `provider`) that admitted a call under the grant: a grant admits one call at each door, and a second presentation there is refused `GrantUsed` (adopter-surface X3, second PR). Since critique plan row CR2 the value is a record signed by the door's node — a use, or the release of one — and a reader takes **anything but *never written*** at the key as used, a tombstone included; only the door that made a use, from its own journal, reads its release as unused (`agent::grant_use`) |
//! | `sched/{id}/last/{node}`           | adopter-surface Y2 — the highest slot `{node}` ran for a `[[schedule]]`, `"{slot} {period_ms} {phase_ms}"`: written by the node after a run's work succeeds, never lowered within one declaration — an entry of its own that no reader would count (another period or phase, or more than `MAX_AHEAD_SLOTS` ahead) is replaced by the slot run (`schedule::counted`), unless its stamp is newer, when LWW keeps it and the run's trace says `superseded`; every candidate reads the highest entry under its own period and phase, so a new holder knows what its predecessor ran (`src/schedule.rs`, `last_prefix`); one entry per node that ever held it. The holding itself is the advertisement `cap/{node}/schedule/{id}.holder`, which evaporates (the lease). A gateway client's schedule (Y12) runs as `{id}~{principal}` (`schedule::client_scoped_id`), so its entries are `sched/{id}~{principal}/last/{node}` — `~` is refused in every declared id, so they never meet an application's |
//! | `faults/{class}/…`                 | adopter-surface X6 — the writes `mycelium test --faults` makes on the in-process fleet it builds for one run (a synced write per node, the revoke class's plant and forged write, a replay marker); never written on an adopter's node |
//! | `agent/{node}/provision/{item}/error` | Last provisioning failure — written by the **application** provisioning handler, not the substrate |
//! | `ui/viz` · `ui/label`              | **The application's**, read by the substrate — a node advertises its own browser page (the `ui/viz` convention the showcases and the Ops Console use). Not reserved: an application writes it. The gateway's cross-origin layer answers a value under `ui/` (and no other key's) to a listed origin (`src/agent/http/cors.rs`, `UI_KEY_PREFIX`; adopter-surface Y3), so nothing else belongs here |
//! | `sys/identity/{node}`              | mTLS — 32-byte Ed25519 verifying key history (current‖retained); written at startup by TLS-enabled nodes; no key is trusted for being here (3.0.0) |
//! | `sys/identity-proof/{node}`        | identity-auth Phase 2 — `signer_key(32)‖sig(64)` authenticating the identity entry; peers accept a key only if the proof chains to a trusted key (`tls`) |
//! | `sys/consensus-accepted/{node}/{slot}` | the acceptor's durable record — its promise and acceptance, `0x02‖promised‖promised_to‖accepted_ballot‖digest‖value?` (2.30.0; the pre-2.30.0 40-byte `ballot‖digest` still reads), so a restart cannot break a promise or vote twice at one ballot; self-owned, kept after commit (`consensus`) |
//! | `sys/identity-signed/{node}`       | identity-auth Phase 3b — the **sealed** record: `version(1)‖history‖proof(96)` in ONE entry, so keys and proof can never arrive apart; preferred by readers, and the only form accepted under `require_identity_proofs` (`tls`) |
//! | `sys/process/{node}`               | the name of the node's process and when it started (`mycelium_core::process`): a call that leaves by relays names the process it is for, and another refuses it. Written at each start; under `[tls]` signed by the node (`identity/process`); self-owned (`sys/` tripwire) |
//! | `sys/caller-context/{node}`        | v3 item 7 — the node strips + verifies the `GatewayCaller` envelope on its RPC receive path (value `b"1"`, the envelope version); a gateway dispatches only to nodes carrying it. Written at start by every node; self-owned (`sys/` tripwire) |
//! | `sys/ae-tally/{node}/hb` · `sys/ae-tally/{node}/c/{counter}/{actor}` | post-360 row K2 — the **fleet tally** (`HistoryScope::FleetTally`): every node built with `gateway` and `tls` writes a heartbeat (`{"as_of": ms, "enforces": bool}`) from `start()`, re-asserted every third of `control_max_staleness_ms`, and at a graceful shutdown a last one with `"departed": true`; a node withdraws its own aged entries, and another node deletes a non-peer's keys each by its own times — an entry once every time is past its window plus the staleness and drift bounds, or at once if it holds only times from the future (past the drift bound: forged; an owner scrubs them from its own entries every tick), one that cannot be read with the heartbeat, and the heartbeat last, once none of the node's entries it holds is live and its `as_of` is past `MAX_FLEET_WINDOW_MS` plus both bounds — each at the stamp of the record it read (`ops::kv_delete_held`), so any newer write wins; an enforcement point writes, per counter (a digest of the policy's declared counter id with the kind of point) and actor (digested), the times of its recent permits (`{"w": window_ms, "t": [ms…]}`, the newest `limit`), withdrawn once every time has aged out. Unsigned; self-owned (`sys/` tripwire). The consensus scope's seats are decision records under `consensus/life/` (slot `ae-seat/{counter}/{actor}/{n}`, released by the holder a window after admission, leased for the window plus `SEAT_LEASE_MARGIN_MS` (25 025 ms) as the crash fallback, records kept for good) (`src/agent/fleet_history.rs`) |
//! | `sys/ae-exposure/{node}` | adopter-surface Y5 — a node's **exposure summary** for the causal exposure policy's fleet tally: written on the tally heartbeat's tick by every node built with `gateway` and `tls` (`{"as_of": ms, "source": bool, "actors": {digest: {"unresolved": n, "oldest_at_ms": ms}}}`, at most 4 096 actors, `"truncated": true` past them — read as unknown coverage), and at a graceful shutdown a last one with `"departed": true`. One key per node, overwritten, never collected: bounded by the fleet's membership. Unsigned; self-owned (`sys/` tripwire) (`src/agent/exposure.rs`) |
//! | `sys/membership/removed/{node}/{digest}` | A member removed from the fleet: a [`StandingRecord`] an authority signed (`mycelium authority remove-member`), written by any member. Counts under a key on the reader's list (`membership_authorities`), and is then kept in the journal (`tls`) |
//! | `cap/{node}/llm/inference`         | LLM backend capability (model, context, backend, endpoint attrs) |
//! | `cap/{node}/llm/installable`       | LLM models that can be pulled (model, size_gb, est_mins attrs) |
//! | `cap/{node}/llm/loading`           | LLM model pull in progress; the shipped provisioner writes a `pct` (0–100) attr (the `llm_agent` example's *simulated* pull uses `progress`) |
//! | `cap/{node}/{ns}/installable`      | Any dynamically provisionable software capability             |
//! | `cap/{node}/{ns}/loading`          | Provisioning in progress; `pct` attr 0–100, written by `mycelium-wasm-host`'s `Provisioner` (read by `mycelium-reason`'s `ModelDependency::loading_progress`) |
//! | `svc/{kind}/{node}`                | Persistent capability advertisements (`advertise_persistent`; tombstoned on handle drop) |
//! | `log/{stream}/{hlc_hex}`           | Append-only KV log entries (`KvHandle::append`)              |
//! | `clog/{…}`                         | Consumer positions for group log subscription (`subscribe_log_group`): `…/cursor` the `(hlc, key)`, `…/offset` an HLC one below it (`log_cursor`) |
//! | `lock/{name}`                      | Distributed lock state (JSON holder/token/expiry; tombstoned on `LockGuard` drop) |
//! | `prompts/{ns}/{name}`              | LLM prompt templates (`llm` feature; configuration — the `cap/` entry is the presence heartbeat) |
//! | `skills/{ns}/{name}/{node}/input\|output` | SkillRunner skill registrations (signal-kind routing for `skill.invoke`) |
//! | `installable/{ns}/{name}/{hex}`    | `mycelium-wasm-host` — the artifact catalogue (encoded `InstallableEntry`: kind, content address, cost hints, signed resource requirements) |
//! | `comp/{node}/{ns}/…`               | `mycelium-wasm-host` — confined component KV (a WASM guest's scoped subtree; the host's enforcement point) |
//! | `wiki/{group}/proposal/{id}`       | `mycelium-wiki` companion — evaporating edit proposals (drained by the curator) |
//! | `tuple/inflight/{ns}/{id}`         | `mycelium-tuple-space` companion — advisory in-flight claim (JSON value; expiry is read-side, swept by the primary) |
//! | `sys/tuple/{node}/{ns}/…`          | `mycelium-tuple-space` companion — monitoring counters, role, and the backpressure pheromone (`…/pressure/{stage}`) |
//! | `cap/{node}/llm/{model}`           | `mycelium-reason` companion — a served model *is a prompt skill* (`serve_model` → `register_prompt_skill`); the presence cap for `llm/{model}` (template in `prompts/`) |
//! | `cap/{node}/llm-meta/{model}`      | `mycelium-reason` companion — the parallel **attributed** model-metadata ad (`ctx_window`, `family`, extras); separate cap so attribute updates don't LWW-churn the skill's own persist task |
//! | `cap/{node}/reason/blob-cache`     | `mycelium-reason` companion — this node serves content-addressed blobs (RPC `reason.blob.fetch`); `MeshBlobStore` discovers providers via this cap |
//! | `log/reason/{run_id}/{node}/{hlc}` | `mycelium-reason` companion — fleet-reasoning trace substreams (one per writer; a shared stream would collide same-ms HLC keys — `TraceRecorder`/`replay`) |
//! | `ckpt/{thread}/{ns}/{id}`          | `langgraph-checkpoint-mycelium` — LangGraph checkpoint **index** rows (metadata inline; payloads in the blob tier). Written by the Python saver via the gateway KV endpoint |
//! | `ckptw/{thread}/{ns}/{id}/{task}/{idx}` | `langgraph-checkpoint-mycelium` — LangGraph pending-write index rows (one blob per write) |
//! | `strands/{session}/…`              | `strands-session-mycelium` — a Strands Agents session: `session`, `agent/{id}`, `agent/{id}/count`, `agent/{id}/msg/{index}`, `multi/{id}` (the prefix is the package's default and settable). Written by the Python package via the gateway KV endpoint |
//! | `facts/{node}/{field}`             | `mycelium-agentfacts` companion — node-signed per-field AgentFacts CRDT publication (`try_publish_field`; LWW-assembled by readers) |
//! | `mandate/{scope}`                   | **Reserved** (v3 item 5, `docs/design/scoped-mandates.md`) — `(holder, authority epoch)`. An *announcement*; the enforcing check lives inside the protected resource's own atomic boundary |
//! | `log/wiki/{group}/proposals`        | **Reserved** (v3 item 5) — durable wiki proposals via the existing `append` verb; the evaporating KV queue stays a delivery hint |
//! | `knowledge/head/{issuer}/{stream}`  | **Reserved** (v3 item 3, `docs/design/knowledge-layer.md`) — bounded signed *discovery heads* only. Records and evidence live in an authorized store, so LWW moves a pointer and never erases a competing statement |
//! | `rights/head/{holder}`              | **Reserved** (v3 item 4, `docs/design/adaptive-stability.md`) — a holder's bounded *claim* of the allocated rights it holds, signed for its fleet (`PublishedRightsHead::verify`), or unsigned and so unproven. The ledger itself is node-local, fsynced and never gossiped: a right in the medium would evaporate with its holder's discovery entry and be issued twice |
//! | `cn/{requirement}` · `cn/{requirement}/award` · `log/cn/{requirement}/{offers,reports,assessments}` | `mycelium-commitment` companion (v3 §6.9, CN1) — the contract net as five records: the announcement head and the **one award per requirement** (a receipt-bearing write, refused rather than overwritten) in the medium; offers, reports and assessments as `append` streams. No component assigns another participant's obligation |
//! | `manifest/…`                       | Mesh manifest (`mesh_manifest::manifest_keys`) — `current` · `version` · `history/{ver}` · `control/system` · `control/group/{g}`; the namespace is defined here, written by operator/app code through the public KV API |
//!
//! Layer-III writes that read or write KV (consensus engine,
//! `sys/topology-override` reads) are documented at their call sites as
//! deliberate escape hatches, not layer violations — the consensus engine
//! owns the `consensus/` prefix and reads `sys/topology-override` as a
//! policy input, both of which are explicitly part of its namespace
//! contract.
//!
//! **Ownership is promise-strength, not mechanism-strength.** The substrate
//! does not enforce this table: any node can write any key, and LWW will
//! accept it. Higher layers' invariants (e.g. "committed slots are
//! commit-once") are therefore exactly as strong as every node's compliance
//! with this contract — by design, since teaching Layer I to enforce a
//! higher layer's law would invert the dependency that makes it the
//! foundation. Violations are made *legible* instead: the consensus
//! listener's commit-conflict tripwire ([`SystemStats::commit_conflicts`])
//! detects and refuses to endorse conflicting commits.
//!
//! ## Durability contract
//!
//! Gossip is the only replication mechanism; there is no quorum acknowledgement.
//! For a key to survive a full-cluster restart, **at least one node that holds
//! the key must have `PersistenceConfig` set** so the WAL survives process exit.
//! Nodes without persistence recover via anti-entropy from live peers; they
//! cannot contribute to full-cluster recovery.
//!
//! Capability and soft-state keys (`cap/`, `sys/load/`, `grp/`, `req/`) are
//! **not** WAL-persisted by design — they regenerate via `advertise_capability`
//! within seconds of reconnection. Hard-state application keys (`test/`,
//! `agent/`, `consensus/`, `tools/`) should be written via `set_async` on at
//! least one persistent node per write if restart durability is required.
//!
//! ## Speech act patterns (FIPA-ACL → Mycelium)
//!
//! The table below maps the seven FIPA-ACL performatives to idiomatic Mycelium
//! primitives — methods of the handles a [`GossipAgent`] gives out (`mesh()`, `service()`,
//! `capabilities()`, `consensus()`). Use this as a vocabulary bridge when porting FIPA-based or A2A
//! interaction protocols to the gossip substrate.
//!
//! | FIPA-ACL performative      | Mycelium primitive                                                          | Notes                                                                                      |
//! |----------------------------|-----------------------------------------------------------------------------|--------------------------------------------------------------------------------------------|
//! | `INFORM`                   | [`emit`] / [`emit_ordered`]                                                 | Epidemic broadcast; no acknowledgement. `emit_ordered` adds causal HLC sequencing.        |
//! | `REQUEST`                  | [`rpc_call`] / [`rpc_respond`]                                              | Point-to-point call with correlation nonce; awaits reply or timeout.                       |
//! | `QUERY-IF` / `QUERY-REF`   | [`resolve`] / [`watch_capabilities`]                                        | Snapshot or live-streaming capability satisfaction check.                                  |
//! | `PROPOSE`                  | [`group_propose`] / [`cluster_propose`] / [`cross_group_propose`]           | Paxos over gossip: prepare, then value-bound votes (2.30.0); `GroupQuorum` sets per-group fractions. |
//! | `AGREE` / `REFUSE`         | [`rpc_respond`] or [`emit`] with `SignalScope::Individual`                  | Point-to-point reply to a specific RPC request or correlation nonce.                       |
//! | `SUBSCRIBE`                | [`signal_rx`] / [`signal_rx_from`] / [`watch_capabilities`]                 | Push channel; `signal_rx_from` restricts delivery to trusted senders.                     |
//! | `CFP` (call-for-proposals) | [`advertise_capability`] + [`declare_requirement`]                          | Providers advertise; consumers declare needs. Emergent groups form without a coordinator.  |
//!
//! [`emit`]: MeshHandle::emit
//! [`emit_ordered`]: MeshHandle::emit_ordered
//! [`rpc_call`]: ServiceHandle::rpc_call
//! [`rpc_respond`]: ServiceHandle::rpc_respond
//! [`resolve`]: CapabilitiesHandle::resolve
//! [`watch_capabilities`]: CapabilitiesHandle::watch_capabilities
//! [`group_propose`]: ConsensusHandle::group_propose
//! [`cluster_propose`]: ConsensusHandle::cluster_propose
//! [`cross_group_propose`]: ConsensusHandle::cross_group_propose
//! [`signal_rx`]: MeshHandle::signal_rx
//! [`signal_rx_from`]: MeshHandle::signal_rx_from
//! [`advertise_capability`]: CapabilitiesHandle::advertise_capability
//! [`declare_requirement`]: CapabilitiesHandle::declare_requirement

#![deny(unsafe_code)]
#![warn(clippy::clone_on_ref_ptr)]

pub mod capability;
pub mod capability_config;
pub mod wire_check;
// `mycelium doctor` — the readiness report without a node (docs/plans/adopter-surface.md, X1).
pub mod doctor;
// `mycelium init` — a scaffold that CI builds and runs (docs/plans/adopter-surface.md, X2).
pub mod init;
// `mycelium skills` — the agent guide the binary serves (docs/plans/identity-and-lifecycle.md, N5).
pub mod agent_guide;
/// `mycelium explain --correlation` / `--closure` — one run's records as a chain, and one record's dependency
/// closure, across evidence journals and decision traces (adopter-surface X4).
pub mod closure;
// Trace export as spans (adopter-surface Y4, D17): a record's identity and outcome sent to an OpenTelemetry collector,
// never its inputs — and not an evidence path. The OTLP side is under `otel`.
pub mod span_export;
// The two causal fields a request carries into every record its work produces (adopter-surface X4).
pub use agent::causal;
/// The causal exposure policy (adopter-surface Y5, D18): new dependent work held while an actor's unresolved closure
/// is past a threshold — its size, or its oldest record's age — never the work that resolves it; shadow first.
pub use agent::exposure;
// Exposure at the take, claim and emit doors (adopter-surface Y11): a tuple take, a blackboard claim and the four emit
// doors decided by the evaluator and the exposure gate when an exposure rule selects them, untouched otherwise.
pub use agent::door;
/// `mycelium declare` — a project's declaration sent to a gateway, once or kept current (adopter-surface X10).
#[cfg(feature = "gateway")]
pub mod declare;
// `mycelium dev consent` — the developer's side of a consent decision (identity-and-lifecycle I7, PR 3a): a
// software consent key kept off the worktree, a prompt rendered from the fleet's record, a bounded request queue,
// and the signer. Behind the provisional gate: a build that reads no consent certificate refuses by name.
#[cfg(all(feature = "tls", feature = "gateway"))]
pub mod dev_consent;
/// `mycelium test --faults` — the existing proofs against an adopter's declaration (adopter-surface X6).
pub mod faults;
#[cfg(feature = "tls")]
pub mod tls_show;
/// `mycelium identity` — the keys a fleet's nodes have ended, and calling one stolen.
#[cfg(feature = "gateway")]
pub mod identity_cli;
/// `mycelium audit` — an audit log as a file that proves itself, and its check.
#[cfg(feature = "compliance")]
pub mod audit_cli;
#[cfg(any(feature = "gateway", feature = "tls"))]
pub mod cost_of_the_time;
/// `mycelium tls renew` — certificates made again before they end.
#[cfg(feature = "tls")]
pub mod tls_renew;
/// `mycelium authority` — the key of an authority over a fleet, and what it signs: a member's removal, a policy over a capability.
#[cfg(feature = "tls")]
pub mod authority;
// Declared recurring work (adopter-surface Y2, D15): a `[[schedule]]`'s holder elected by rendezvous, its tick
// through the timer seam, a missed run a catalogued decision, every run under the idempotency key `sched/{id}/{slot}`.
pub mod schedule;
// The effects vocabulary and the side-effect contract (adopter-surface X5; in the substrate since X9).
pub mod effects;
// The adapter contract — what each runtime adapter carries, by property, and the test that shows it
// (adopter-surface X7); a unit's `runtime` names a row (X8).
pub mod adapter_contract;
// Stop signals for a long-running node: SIGINT or SIGTERM, installed before the bind, a second one exits.
pub mod shutdown;
pub mod mesh_manifest;
pub mod election;
// What a companion's store knows of its items, and how two stores become one: ids, the ledger and its one operation, the
// pages two stores compare by. Shared by the tuple space and the blackboard; opens no file and sends nothing.
pub mod item_ledger;
// Federation identity and policy objects (v3 item 2 — `docs/design/federated-domains.md`).
// The contract (types, canonical signing bytes) and, under `tls`, the transport's first arm (`edge`,
// `client`, item 2 PR 8); no `federation/` KV prefix.
pub mod federation;
// The scoped-mandate contract (v3 item 5 — `docs/design/scoped-mandates.md`).
// The contract and the epoch check; the enforcement point inside a resource is a later PR.
pub mod mandate;
// The adaptive-stability contract (v3 item 4 — `docs/design/adaptive-stability.md`).
// Action classes, the confidence predicate, profiles, `ControlSpec`, spacing and settling —
// pure decisions only; no governor is changed and the rights ledger is a later PR.
pub mod control;
// Typed knowledge records (v3 item 3 — `docs/design/knowledge-layer.md`).
// Records and links only: no store, no resolution, no gossip.
#[cfg(feature = "tls")]
pub mod knowledge;

// Layers I+II substrate live in the `mycelium-core` crate (ROADMAP §v2.0 M1, complete).
// Re-exported here so existing `crate::store::…`, `crate::signal::…`, `crate::config::…`,
// `crate::CoreCtx`, etc. keep resolving unchanged across the crate boundary, and the
// public `mycelium::{config, signal, error}` API surface is preserved.
// `hlc` is public because companion crates hand out packed HLC timestamps (`TraceEvent.hlc`,
// log keys) and need `hlc::physical_ms` to read them without copying the bit layout — it is
// already `pub mod hlc` in `mycelium-core`, so this commits to nothing that crate does not.
pub use mycelium_core::{config, error, hlc, signal};
/// **The signing envelope** (`mycelium/sig/v3`) and its registry of domains: `docs/reference/signatures.md`. An
/// application signs its own data with [`GossipAgent::sign_app`] and checks it with [`sig::verify_app`]. Which
/// of the substrate's own records are signed in this form is at the top of that page.
#[cfg(feature = "tls")]
pub use mycelium_core::sig;
/// **A key pair in a file**, Ed25519 and ML-DSA-65: what a pair record of [`sig`] is signed with. `mycelium-artifact keygen`
/// makes one for a publisher or a reviewer.
#[cfg(feature = "tls")]
pub use mycelium_core::tls::key_file::{KeyFileError, PairKey};
#[cfg(feature = "tls")]
pub use agent::SignAppError;
/// Issue a node certificate **off-node** — on the host that holds the fleet CA's key, never on the node
/// (`id.ca_key_off_node`; `mycelium tls issue`). The node then starts from `[tls] cert_pem` / `key_pem`
/// and the CA certificate alone. `mint_ca` makes that host's CA in the first place (`mycelium tls ca`).
/// `tls_writable_by_others` names a certificate directory or `ca-cert.pem` another local user could replace, with
/// the `chmod` that closes it.
#[cfg(feature = "tls")]
pub use mycelium_core::tls::ca_revocation::{CaRevocation, SignedCaRevocation, CA_REVOCATION_PREFIX};
#[cfg(feature = "tls")]
pub use mycelium_core::tls::standing::{CapabilityPolicy, MemberRemoval, StandingRecord, StandingRefused, Statement};
#[cfg(feature = "tls")]
pub use agent::standing::Carried;
#[cfg(feature = "tls")]
pub use mycelium_core::tls::{revoke_node_key, RevokedKey, issue_node_cert, mint_ca, writable_by_others as tls_writable_by_others};
/// **A fleet's id and the marker that carries it** on a CA certificate made for 3.0: `fleet_profile` reads and checks a CA
/// certificate, `first_fleet_id` is how a first CA's keys make the id, and [`GossipAgent::fleet_id`] is this node's
/// (`docs/reference/oid-arcs.md`).
#[cfg(feature = "tls")]
pub use mycelium_core::tls::{first_fleet_id, fleet_of_ca_pem, fleet_profile, FleetProfile, FleetProfileError};
/// **The CA's commitment to its successor** (identity-and-lifecycle I2): `commit_successor` is `mycelium tls commit` —
/// on the issuer's host, the old CA mints its successor and signs `ca-commit.pem`, the file an operator copies into
/// each node's certificate directory; a node pins the first it is given and refuses another. The successor has new keys
/// and keeps the fleet's id.
#[cfg(feature = "tls")]
pub use mycelium_core::tls::{commit_successor, CaCommitError, CaCommitment, CA_COMMIT_FILE};
#[cfg(feature = "tls")]
pub use agent::ca_commit::{ca_commit_key, CA_COMMIT_PREFIX};
/// Identity-and-lifecycle I1: a **client certificate** for a service's process (`mycelium tls issue --client`),
/// naming `mycelium-client://{issuer}/{name}` for the gateway principal `token:{issuer}/{name}`. Refused at the
/// mesh by both verifiers; published by `POST /gateway/identity/client-cert`; a newer one supersedes the older
/// key ([`GossipAgent::client_key_standing`]).
#[cfg(feature = "tls")]
pub use mycelium_core::tls::{client_file, client_file_name, client_identity, issued_by_ca, consent_file_name, read_client_file, client_uri, issue_client_cert, valid_client_segment, ClientIdentity, CLIENT_URI_SCHEME};
/// Identity-and-lifecycle I1: where a client principal's key stands — current, superseded by a newer
/// certificate, or unknown — and the record path a client certificate is published under.
#[cfg(feature = "tls")]
pub use agent::client_cert::{client_cert_key, consent_cert_key, ClientKeyStanding, PublishRefusal as ClientCertRefusal, Published as ClientCertPublished, CLIENT_CERT_PREFIX};
/// Identity-and-lifecycle I7: a **consent certificate** for a developer's P-256 key (`mycelium tls issue --client
/// <name> --consent --public-key <spki.pem> --grade <grade>`), naming `mycelium-consent://{issuer}/{name}` for the
/// principal `consent:{issuer}/{name}` and carrying its [`ConsentGrade`] — the issuer's statement of what the
/// enrolment told it, which no verifier can check. Issued over the public key alone; refused at the mesh; published by
/// `POST /gateway/identity/client-cert`; never fed as a possession key. The grade extension's OID is
/// `1.3.6.1.4.1.67762.7.1`, under the registered IANA PEN 67762 ([`CONSENT_GRADE_OID_IS_PROVISIONAL`] is `false`):
/// every build issues and reads it; a grade under the retired documentation-PEN arc `1.3.6.1.4.1.32473.7.1` is read by
/// none.
#[cfg(feature = "tls")]
pub use mycelium_core::tls::{
    consent_grade_oid_der, consent_identity, consent_uri, issue_consent_cert, p256_point_from_spki_pem, p256_spki_pem, ConsentGrade, ConsentIdentity,
    CONSENT_GRADE_OID, CONSENT_GRADE_OID_IS_PROVISIONAL, CONSENT_URI_SCHEME,
};
/// Identity-and-lifecycle I1 (D1′): a client's own signature on a gateway call. A service signs each `tools/call` or
/// A2A send with its client certificate's key ([`ClientSigner`]) and sends `cs`/`cn` in `params._meta`; the provider
/// checks it at its receive boundary. [`client_signature_payload`] is the published format the SDKs compute too.
/// [`canonical_json`] is the RFC 8785 (JCS) form the SDKs reproduce byte for byte, the one implementation the companions
/// sign over too (#933); [`canonical_json_exact`] refuses an integer literal it cannot bind exactly.
pub use agent::client_sig::{
    canonical_json, canonical_json_exact, client_arguments_digest, client_signature_payload, door_binding_a2a, door_binding_mcp, holds_unsafe_integer, ClientNonce, ClientSignature,
    UnsafeInteger,
    ClientSigned,
};
#[cfg(feature = "tls")]
pub use agent::client_sig::ClientSigner;
/// Identity-and-lifecycle I3 (D3, D5): a supervisor's signed answer to a grant request. A decider holding a client
/// certificate signs it ([`ClientSigner::sign_grant_decision`]) and sends it as the decision body's `signed` field;
/// the node it is addressed to records the decider as the actor. [`grant_decision_payload`] is the published format
/// the SDKs compute too; since identity-and-lifecycle I7-S an issue or refusal names what its decider saw ([`Shown`],
/// [`ClientSigner::sign_grant_decision_naming`]).
pub use agent::grant_decision::{grant_decision_payload, recording_grade_accepted_when, Shown, SignedDecision, SignedWith, GRADE_SERVICE, KNOWN_GRADES};
#[cfg(feature = "tls")]
pub use agent::grant_decision::{sign_grant_decision, sign_grant_decision_graded, sign_grant_decision_naming};
/// The replay seams' install point, re-exported under `sim` so a **companion** on the public API
/// can record and replay its own runs under the kernel (item 6; first used by CN2).
/// Re-exported in every build, not only under `sim`: a companion routes its draws and clocks through
/// the seam so a recording can own them — the non-`sim` arm is the plain implementation, and a call
/// site that can only be seamed in a `sim` build is a call site nobody seams (the wasm host's
/// self-election draw, 2026-10-03).
pub use mycelium_core::sim_seam;
/// The largest frame one peer writes to another, its version byte included. A companion that sends its own state in RPC
/// answers derives its limits from this, less room for the envelope (#1180); a larger answer is dropped by the writer.
pub use mycelium_core::MAX_FRAME_BYTES;
/// The self-connect test every outbound dial that owns its socket runs after the connect (#895).
pub use mycelium_core::self_connect;
/// The rule catalogue's descriptor types (plan I1): each crate registers its decision points as
/// `&'static [RuleDescriptor]`; this crate's are `rules::RULES`.
pub use mycelium_core::rule;
/// The decision trace core (plan I4): a bounded, nonblocking sink of records a decision point fills from
/// values it already produced. Off unless a decision point is handed a sink.
pub use mycelium_core::decision;
/// This crate's decision points, described — the catalogue's core entries (plan I1).
pub mod rules;

/// The histogram buckets the node's Prometheus recorder applies (engineering review 2026-11-26, §9, R27;
/// `deprecations.md` §189). The recorder the library installs for `/metrics` (the `metrics` feature) sets these; an
/// application that installs its **own** `metrics_exporter_prometheus::PrometheusBuilder` must apply them itself —
/// `set_buckets_for_metric(Matcher::Full(name.into()), &LATENCY_BUCKETS_MS)` for each of `HISTOGRAM_METRICS` — or
/// it exports these metrics as summaries, with no `_bucket` series.
pub mod metrics_buckets {
    /// The bucket bounds of the latency histograms, in ms: 1 ms to 30 s.
    pub const LATENCY_BUCKETS_MS: [f64; 14] =
        [1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1_000.0, 2_500.0, 5_000.0, 10_000.0, 30_000.0];

    /// Every metric the workspace records with `histogram!`, each exported as a Prometheus histogram with
    /// [`LATENCY_BUCKETS_MS`]. A `histogram!` without buckets configured is exported as a summary, and a `_bucket`
    /// query reads nothing.
    pub const HISTOGRAM_METRICS: [&str; 2] = ["gossip_rpc_latency_ms", "gossip_control_lane_connect_ms"];
}
pub(crate) use mycelium_core::{
    connection, framing, locality, node_id, persistence, seen, store, stream, tls, writer,
};

mod agent;
pub mod schema_evolution;
#[cfg(feature = "consensus")]
mod consensus;
#[cfg(feature = "consensus")]
mod consensus_life;

pub use agent::{
    AgentPolicy, ExecutionState, AgentStateMachine, PolicyViolation,
    BulkError, BulkServeHandle,
    GossipAgent, MailboxHandle, McpCall, McpError, McpToolHandle, McpToolRefused, McpHandle,
    MeshEvent, Refusal, RpcError, RpcRequest, RpcRequestRx, ScatterError, ScatterResult, SystemStats,
    CallerAttestation, CallerError, GatewayCaller, RequestPrincipal,
    CALLER_CONTEXT_VERSION, PRINCIPAL_ANONYMOUS,
    federation_principal, legacy_token_principal, named_token_principal, node_principal, oidc_principal, positional_token_principal,
    AckResult, CapabilitiesHandle, LogEntry,
    KvHandle, MeshHandle, ServiceHandle, ShardError,
    SchemaError, SchemaHandle, SchemaPublishResult,
    is_protected_kind, companion_kind_scope, companion_kind_family, companion_family_scope, BUILTIN_PROTECTED_RPC_KINDS,
    is_substrate_kind, SUBSTRATE_KINDS, SUBSTRATE_KIND_PREFIXES, HOSTED_CAPABILITY_KIND_PREFIX, HOSTED_CAPABILITY_OPERATION, hosted_capability_of, hosted_capability_call,
};
// Layer III consensus + the consistency overlay built on it (v2 M2 feature gate).
// The AE evaluator seam (runtime authorisation at the gateway) — present where it is enforced.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::{
    preflight, preflight_with_history,
    ActionEnvelope, ActionEvaluator, ActionMapping, AeEvidence, AeReference, Decision, DecisionKind,
    EvidenceState, Execution, check_fleet_bounds, FleetBoundsError, FleetCount, FleetCounter, FleetState, MAX_FLEET_SEATS, MAX_FLEET_WINDOW_MS, History, HistoryEntry, HistoryInput,
    HistoryLimit, HistoryRequest, HistoryScope, HistoryView, SeatClaim, FLEET_TALLY_CAVEAT, MandateBinding, MandateState, MappingKind, MappingStatus,
    PreflightRefusal, RecordKind, ReferenceEvaluator, Rule, Verdict, AE_EVIDENCE_SCHEMA,
    AE_REFERENCE_SCHEMA,
};
/// What a companion's gateway door needs to act **as the HTTP client, under the evaluator**, the
/// way `/mcp` and `/a2a` do: the auth layer's resolved principal (read, never constructed),
/// `ServiceHandle::rpc_call_as`, and `GossipAgent::gateway_preflight` /
/// `gateway_record_execution` (inert without `tls`). Added for `mycelium-reason`'s façade, which
/// dispatched protected `llm.invoke` as the node.
#[cfg(feature = "gateway")]
pub use agent::{GatewayDispatchError, GatewayPreflight, GatewayRefusal, ResolvedPrincipal};
/// SR1: routes handed to the gateway with their policy — `GossipAgent::with_declared_routes`. A route
/// merged with `with_http_routes` declares nothing and is gated.
#[cfg(feature = "gateway")]
pub use agent::{Admission, DeclaredRoute, DeclaredRoutes, RoutePolicy};
/// Post-360 row R — what a routing door establishes about where a call would go and what it carries,
/// handed to `GossipAgent::gateway_preflight_routed` so the evaluator decides on them.
#[cfg(feature = "gateway")]
pub use agent::{ClassSource, DataClass, Destination, Locality, RefusedDestination, RouteFacts};
// AE4's contract fixtures — what the seam requires of *any* evaluator behind it. Public because
// its whole purpose is to be run against an evaluator this repository did not write: fixtures an
// adopter cannot see cannot hold their replacement evaluator to anything.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::ae_contract;
// Outbound HTTP clients that re-check every redirect against the egress policy (realignment repairs R3).
#[cfg(feature = "gateway")]
pub use agent::egress_client;
/// Credentials attached at egress (post-360 plan row L).
#[cfg(feature = "gateway")]
pub use agent::egress_credentials::{CredentialError, CredentialUse, EgressCredentials, RedactStream, Redactor};
/// The capability host's policy, as the guarantee report reads it (SR3).
pub use agent::host_policy::{
    ActivationAssessor, HostPolicy, StemAssessment, WasiGrants, HOST_CALL_DEADLINE_CAP_MS, HOST_GUARANTEE_IDS,
    HOST_MEMORY_LIMIT_MAX_BYTES, STEM_ACTIVATION_GUARANTEE_IDS,
};
pub use agent::confinement::{ClockSync, ConfinementReport, NetworkConfinement, Setting as ConfinementSetting};
pub use agent::guarantee::{
    GuaranteeDescriptor, GuaranteeEntry, GuaranteeId, GuaranteeKind, GuaranteeReport, ProfileRef,
    NodeView as GuaranteeNodeView, Profile as GuaranteeProfile, ProfileRefusal, Resolution as GuaranteeResolution,
    REPORT_SCHEMA as GUARANTEE_REPORT_SCHEMA, DEV as DEV_PROFILE, SECURE_SINGLE_DOMAIN as SECURE_SINGLE_DOMAIN_PROFILE,
    SECURE_MULTI_DOMAIN as SECURE_MULTI_DOMAIN_PROFILE,
    check as check_profile, profile_named, catalogue_markdown as guarantee_catalogue_markdown,
    catalogue_json as guarantee_catalogue_json,
};
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::gateway_authority::{
    arguments_digest, mandate_operation, possession_request, resource_key, Assessment,
    ExecutionAuthority, NamedStop, PresentedCallMandate, PresentedMandate, WorkGuard, MAX_CALL_WINDOWS, MAX_CALL_WINDOWS_PER_GATEWAY,
    RECLAIM_PER_HOLD,
};
/// Identity-and-lifecycle I4: the grace past a call's lapse within which a receiver that declared it stops may still
/// answer uncounted (`RpcRequestRx::stops_when_authority_lapses`).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::provider_enforcement::LAPSE_ANSWER_GRACE_MS;
/// Identity-and-lifecycle I4, PR 3: a cancel's receipt (`GossipAgent::cancel_call`) — each class the promise of the
/// agent that answered, and nothing above it.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::call_cancel::{CancelClass, CancelReceipt, CancelRefusal, CANCEL_CONFIRM_WAIT_MS, CANCEL_FORWARD_TIMEOUT_MS, MAX_MCP_CANCEL_ENTRIES};
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::refusal_rate::RefusalsNotRecorded;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use agent::evidence_journal::{
    read_evidence_journal, read_evidence_journal_from, Appended, EvidenceCursor, EvidenceJournal,
    EvidenceProfile, JournalEntry, JournalError, JournalPage,
};
#[cfg(feature = "consensus")]
pub use agent::{ConsensusHandle, ConsistencyError, Leadership, LeadershipBasis, LeaderTerm, LockGuard, LockService, DEFAULT_LEADER_LEASE};
// WS-C M9: self-managing-metabolism config tuner + governance.
pub use agent::{accept_all, clamped, reject_all, ConfigPolicy, CONFIG_PREFIX};
pub use agent::{
    GovernIntent, GovernorSnapshot, HotParam, ParamDirective, ParamSnapshot, Ratchet,
    GOVERN_FLEET_KEY, GOVERN_INTENT_TTL_MS,
};
// Elastic group sizing (Track 2a).
pub use agent::{MembershipAction, MembershipIntent, MEMBERSHIP_INTENT_TTL_MS, MEMBERSHIP_PREFIX};
#[cfg(feature = "consensus")]
pub use agent::{acceptor_memory_empty_for_electorate, acceptor_promises_forgotten, consensus_votes_without_persistence, electorate_persistence_refused};
pub use agent::{
    electorate_records_refused, electorate_retirements_undecided, Completion, ElectorateDecl, ElectorateError, PredecessorDrop,
    Retirement, Superseded, ELECTORATE_CERT_PREFIX, ELECTORATE_SLOT_PREFIX, SAFETY_SLOT_FAMILIES,
};
#[cfg(feature = "consensus")]
pub use agent::{migration_completions, migration_manifest_pages, migration_slots_carried, MigrationPhase, MigrationState};
// Legible Emergence — fleet diagnostics as data (localize · explain · diagnose). `localize`
// (`fleet_snapshot`) and `diagnose` (`fleet_diagnosis`) are node-local reads exposed here;
// `explain` is intentionally gateway-only (`GET /gateway/explain`) — it is a cross-node `sys.explain`
// RPC fan-out, not a local read, so it has no in-process accessor by design. `GroupStatus`
// stays crate-internal (bare name is the mesh type); reach it via `FleetSnapshot.governed_groups`.
pub use agent::{
    FleetDiagnosis, FleetSnapshot, Finding, Severity, StoreConvergence, ThrottleEdge, ViewConfidence,
};
#[cfg(feature = "gateway")]
pub use agent::McpClientHandle;
#[cfg(feature = "llm")]
pub use agent::{PromptTemplate, PromptSkillError, PromptSkillHandle, LlmBackend, LlmResult, LlmError, OpenAiBackend, EchoBackend, LlmHandle};
#[cfg(feature = "compliance")]
pub use agent::{role_key, RoleClaim, SignedRoleClaim, ROLE_PREFIX};
#[cfg(feature = "compliance")]
pub use agent::{
    audit_key, audit_stream_prefix, verify_chain, verify_chain_keys, verify_linked, verify_stream_from_genesis,
    AuditAction, AuditBasis, AuditDoubt, AuditKeyState, AuditOutcome, AuditRecord, AuditSegments, AuditSigners, AuditSink, AuditStanding,
    verify_evidence, AskedNote, AuditSealed, AuditTally, EvidenceBranch, EvidenceNote, EvidenceReport, EvidenceSigner, EVIDENCE_SCHEMA, AuditVerifyError, ExplainedBranch, JudgedRecord, BRANCH_TARGET, WitnessNote, WITNESS_TARGET, SignedAuditRecord, AUDIT_PREFIX, KEY_LINK_TARGET, JOURNAL_CUT_TARGET, KV_SET_ASIDE_TARGET,
};
#[cfg(feature = "compliance")]
pub use agent::{
    checkpoint_key, leaf_hash, merkle_root, verify_inclusion, AuditCheckpoint, ProofStep,
    SignedAuditCheckpoint, AUDIT_CHECKPOINT_PREFIX,
};
#[cfg(feature = "tls")]
pub use agent::{Revocation, RevocationKind, RevocationRefused, SignedRevocation, MAX_REVOCATION_REASON, REVOCATION_PREFIX};
#[cfg(feature = "compliance")]
pub use agent::OidcConfig;
pub use capability::{
    CallerContext, CapConstraint, CapEntry, CapFilter, CapRanking, CapValue, Capability, CapabilityEvent,
    CapabilityGroupDef, CapabilityGroupHandle, CapabilityReg,
    capability_group_name_problem, capability_name_problem,
    DemandStatus, RankingOrder, RequirementHandle, RequirementStatus,
    WiredEmitOutcome, WiringProvider, WiringStatus,
};
pub use capability_config::{
    CapDecl, CapabilityProbeEntry, FilterDecl, GroupDecl, HostsDecl, ActivationDecl, ACTIVATION_PLACEHOLDERS, ConfineDecl, ConfineBackend, CONFINE_PATH_PLACEHOLDERS, parse_confine_connect, EgressDecl, EgressHost, parse_activation_egress_host, ACTIVATION_EGRESS_BASE_ENV, ACTIVATION_EGRESS_PROXY_ENV, ServeDecl, LaneDecl, LaneRole, MandateDecl,
    NodeCapabilityConfig, PresenceDecl, ProbeEvent, ProbeState, RankingDecl, RuleDecl, SemverTriple,
    TomlCapValue, TomlConstraint, HOSTABLE_KINDS, MAX_HOSTED_MEMORY_LIMIT_BYTES,
};
#[cfg(feature = "gateway")]
pub use capability_config::run_capability_probes;
pub use mesh_manifest::{
    GroupManifest, GroupStatus, MeshManifest, MeshMeta, MeshStatus,
    manifest_keys, semver_gt,
};
pub use config::{AuthorityConfig, AuthorityTier, GrantEntitlement, CredentialBinding, CredentialForm, credential_placeholder, credential_placeholders_in, CREDENTIAL_PLACEHOLDER_MARKER, DomainProfile, EgressPolicy, PROFILE_NAMES, GatewayNamedToken, GatewayConsentPrincipal, GatewayToken, GatewayTlsConfig, GossipConfig, GroupTopologyPolicy, McpBridgeConfig, PersistenceConfig, SyncMode, TlsConfig, TopologyEnforcement};
pub use persistence::DataAtRestCipher;
/// Exclusive ownership of a persistence file (`<file>.lock`), the lock the KV WAL and the node-local
/// journal hold — re-exported so a companion's own log is refused to a second owner the same way.
pub use persistence::OwnershipLock;
/// Create a directory chain and sync each new entry, and sync the directory naming a file — the
/// steps a companion's log takes on open so its first acknowledged record has a durable name
/// (external review 2026-10-31 R6).
pub use persistence::{create_dir_all_synced, create_dir_all_synced_observed, dir_syncs_passed_over, sync_parent_dir, sync_parent_dir_observed};
/// How a node writes what is its own user's alone to read, for a companion's files and the binaries'.
pub use mycelium_core::owner_only;
pub use locality::LocalityPreference;
#[cfg(feature = "consensus")]
pub use consensus::{ConsensusConfig, ConsensusListenerHandle, ConsensusResult, GroupQuorum, consensus_kind, consensus_ns, electorate_roster_mismatches, electorate_waiting_refusals};
pub use mycelium_core::error::GossipError;
// The contracts axis' receipt vocabulary (item 1 PR 2) — what an acknowledgement proves, by rung.
pub use mycelium_core::receipt::{
    content_hash, AttemptId, CommitError, CommitReceipt, DedupOutcome, DestinationCommit,
    LocalApplication, LocalDurability, OperationId, PreparedWrite, ReceiptError, ReplicaSync,
    WriteReceipt,
};
/// Crypto-shredding helper for GDPR right-to-erasure (WS-F) — see [`mycelium_core::erasure`].
#[cfg(feature = "tls")]
pub use mycelium_core::erasure::SubjectKeyRegistry;
pub use node_id::NodeId;
pub use signal::{
    AdvertiseHandle, OpacityHandle, OpacityHint, OpacityState,
    Signal, SignalScope, WatchHandle, signal_kind, kv_ns,
};

/// The acceptor's decision functions for the model in `mycelium-model` (critique plan row CR10). Gated by the
/// `model-internals` cargo feature, which no shipped build enables. **Not stable.**
#[cfg(feature = "model-internals")]
#[doc(hidden)]
pub mod model_internals;

/// Re-exports for the cargo-fuzz harness under `fuzz/`. Gated by the
/// `fuzz-internals` cargo feature so normal builds do not widen the
/// public API. The functions here wrap internal `pub(crate)` decoders
/// (`WireMessage`, `Capability::decode`, …) into `&[u8] -> _` calls that
/// fuzz targets can hammer directly.
///
/// **Not stable.** Any item here can move or change shape between
/// patch releases; if you depend on these from outside `fuzz/`, expect
/// breakage.
#[cfg(feature = "fuzz-internals")]
pub mod fuzz_internals {
    use bytes::Bytes;

    /// Attempts to decode `data` as a `WireMessage` using the live hand-rolled
    /// codec (`mycelium_core::codec::decode_wire`). Returns whether decoding
    /// succeeded; the actual message is discarded.
    pub fn wire_message_decode(data: &[u8]) -> bool {
        mycelium_core::codec::decode_wire(data).is_ok()
    }

    pub fn capability_decode(bytes: &[u8]) -> bool {
        crate::Capability::decode(bytes).is_some()
    }
    pub fn cap_filter_decode(bytes: &[u8]) -> bool {
        crate::CapFilter::decode(bytes).is_some()
    }
    pub fn capability_group_def_decode(bytes: &[u8]) -> bool {
        crate::CapabilityGroupDef::decode(bytes).is_some()
    }
    pub fn locality_path_decode(bytes: &[u8]) -> bool {
        crate::locality::LocalityPath::decode(bytes).is_some()
    }
    pub fn load_state_decode(bytes: &[u8]) -> bool {
        let b = Bytes::copy_from_slice(bytes);
        crate::signal::decode_load_state(&b).is_some()
    }

    /// Decode→process: decode `bytes` as a `CapEntry` and, on success, drive the decoded value through
    /// `is_fresh` at extreme clock inputs. Reaches the value-processing arithmetic (`3 × interval`) the
    /// decode-only targets miss — the peer-supplied-arithmetic family (audit 2026-07-15).
    pub fn cap_entry_is_fresh(bytes: &[u8]) -> bool {
        match crate::CapEntry::decode(bytes) {
            Some(e) => e.is_fresh(0, u64::MAX) | e.is_fresh(u64::MAX, 0),
            None => false,
        }
    }

    /// Decode→process for a full wire frame: decode `bytes`, and for a `Data` frame drive the decoded
    /// update end-to-end through `hlc.observe → apply_and_notify → hlc.tick` with the drift bound
    /// disabled (the HLC-poison-prone config). Exercises the peer-supplied-arithmetic + LWW +
    /// secondary-index + live-count surfaces the decode-only targets never reach (audit 2026-07-15 sweep).
    pub fn wire_frame_apply(bytes: &[u8]) -> bool {
        match mycelium_core::codec::decode_wire(bytes) {
            // signed-dispatch: allow (a match pattern in the fuzz harness)
            Ok(mycelium_core::framing::WireMessage::Data(upd)) => {
                let kv  = mycelium_core::store::KvState::new(0);
                let hlc = mycelium_core::hlc::Hlc::with_max_drift(0);
                hlc.observe(upd.timestamp);
                mycelium_core::store::apply_and_notify(&kv, &upd);
                let _ = hlc.tick();
                true
            }
            _ => false,
        }
    }

    // ── Trust-edge parsers (§12.6) ────────────────────────────────────────────
    //
    // A parser sits on a **trust edge** when it reads bytes a partner or a client controls, before
    // anything about them has been verified. The axis added four such parsers, and the Phase-C
    // adversarial audit reached three of its four defects through exactly this kind of input — so
    // these join the input-fuzz gate rather than a list of things that ought to be fuzzed.
    //
    // Each entry point asserts the **invariant the parser is relied on for**, not merely that it
    // does not panic. A parser that returns a wrong-but-well-formed answer is the failure that
    // matters here; a crash is the easy case.

    /// The caller-context frame: the first thing read off an RPC payload, before any signature
    /// check, on bytes a gateway client may control.
    ///
    /// The invariant is **byte conservation**. Whatever the classification, every input byte is
    /// accounted for exactly once and none is invented: a client must not be able to shape a
    /// payload so that bytes it wrote as envelope reappear as application input, or the reverse.
    /// That is the smuggling property the raw-emission guard depends on.
    pub fn caller_frame_classify(data: &[u8]) -> bool {
        use crate::agent::gateway_caller::{split_frame, Frame, MAX_ENVELOPE_BYTES, RECORD_ROOM};
        let bytes = bytes::Bytes::copy_from_slice(data);
        match split_frame(&bytes) {
            Frame::Framed { envelope, app } => {
                // 5-byte magic + 2-byte length, then the envelope, then the rest.
                const HDR: usize = 7;
                assert!(envelope.len() <= MAX_ENVELOPE_BYTES + RECORD_ROOM, "envelope exceeded its own bound");
                assert_eq!(
                    HDR + envelope.len() + app.len(),
                    data.len(),
                    "framing lost or invented bytes"
                );
                true
            }
            Frame::Own { app, .. } => {
                // The same header, then two numbers of eight bytes, then the rest.
                assert_eq!(7 + 16 + app.len(), data.len(), "framing lost or invented bytes");
                true
            }
            Frame::Unframed(rest) => {
                assert_eq!(rest.as_ref(), data, "an unframed payload was altered in passing");
                false
            }
            Frame::Malformed(_) => false,
        }
    }

    /// The caller-context **envelope**, one layer past the frame: the JSON, the `via` node id and
    /// the two base64 credential fields, all read before the signature is checked.
    /// The closure reader (adopter-surface X4): a trace's text as a corpus, every chain and closure rendered; the
    /// invariant is termination with each record visited once, under a cycle of parents too.
    pub fn closure_corpus_render(data: &[u8]) -> bool {
        crate::closure::fuzz_corpus_render(data)
    }

    pub fn caller_envelope_decode(data: &[u8]) -> bool {
        crate::agent::gateway_caller::fuzz_envelope_decode(&bytes::Bytes::copy_from_slice(data))
    }

    /// A presented federation credential's wire form — one header value on `/a2a`, entirely
    /// partner-controlled and parsed *before* the credential is authenticated.
    ///
    /// The invariant is **parse stability**: the verifier rebuilds the canonical signing bytes from
    /// the parsed fields, so a value that parses one way and re-renders another would verify a
    /// different credential from the one presented.
    #[cfg(feature = "tls")]
    pub fn presented_call_parse(data: &[u8]) -> bool {
        use crate::federation::edge::PresentedCall;
        let Ok(text) = std::str::from_utf8(data) else { return false };
        match PresentedCall::from_header_value(Some(text)) {
            Ok(Some(call)) => {
                let again = PresentedCall::from_header_value(Some(&call.to_header_value()));
                assert_eq!(Ok(Some(call)), again, "a credential did not survive its own round trip");
                true
            }
            // `None` is unreachable with `Some(_)` in, and a malformed header is the expected
            // outcome for most inputs — what must not happen is it being read as *absent*.
            Ok(None) => unreachable!("a present header parsed as absent"),
            Err(_) => false,
        }
    }

    /// A signed catalogue reply, as a client parses it off the wire before verifying it. Same
    /// stability invariant, and it bites harder here: the signature covers bytes derived from the
    /// parsed fields.
    #[cfg(feature = "tls")]
    pub fn catalog_reply_parse(data: &[u8]) -> bool {
        use crate::federation::edge::CatalogReply;
        let Ok(text) = std::str::from_utf8(data) else { return false };
        match serde_json::from_str::<CatalogReply>(text) {
            Ok(reply) => {
                let rendered = serde_json::to_string(&reply).expect("a parsed reply must re-render");
                let again: CatalogReply =
                    serde_json::from_str(&rendered).expect("a rendered reply must re-parse");
                assert_eq!(reply, again, "a catalogue reply did not survive its own round trip");
                true
            }
            Err(_) => false,
        }
    }

    /// The hand-rolled fixed-int codec, on the two objects that reach it from outside the process:
    /// a `LedgerEvent` read back from the rights ledger on disk, and a `PublishedRightsHead` read
    /// from `rights/head/{holder}` in the gossip medium.
    ///
    /// §12.6's sweep flagged this as an unfuzzed decoder on a live path, and a 20k-case mutation
    /// sweep found **no panic** — `serde_fixint` checks its remaining length before every read, so
    /// the unchecked subtraction in `remaining()` is not reachable. This target exists because that
    /// sweep is far weaker than coverage-guided fuzzing, and because a hand-rolled binary decoder
    /// reading bytes off disk is precisely the shape behind the unbounded-allocation decode DoS
    /// that sat uncaught through M2 Run-20.
    ///
    /// The invariant is round-trip stability rather than byte equality: `from_slice` deliberately
    /// tolerates trailing bytes, so re-encoding need not reproduce the input.
    pub fn fixint_decode(data: &[u8]) -> bool {
        use crate::control::ledger::{LedgerEvent, PublishedRightsHead};
        use mycelium_core::serde_fixint;

        let mut decoded = false;
        if let Ok(event) = serde_fixint::from_slice::<LedgerEvent>(data) {
            let re = serde_fixint::to_vec(&event).expect("a decoded event must re-encode");
            let again = serde_fixint::from_slice::<LedgerEvent>(&re)
                .expect("a re-encoded event must decode");
            assert_eq!(event, again, "a ledger event did not survive its own round trip");
            decoded = true;
        }
        if let Ok(head) = serde_fixint::from_slice::<PublishedRightsHead>(data) {
            let re = serde_fixint::to_vec(&head).expect("a decoded head must re-encode");
            let again = serde_fixint::from_slice::<PublishedRightsHead>(&re)
                .expect("a re-encoded head must decode");
            assert_eq!(head, again, "a rights head did not survive its own round trip");
            decoded = true;
        }
        decoded
    }

    /// A trust bundle, as an operator's configuration is read into the process.
    ///
    /// §12.6 names trust bundles as a trust-edge parser and they are the weakest edge of the four:
    /// a bundle is **bilateral operator configuration**, with no registry and deliberately no way
    /// for a third party to add an entry. It is fuzzed anyway, because it is the object that decides
    /// which keys are acceptable at all — a misparse here is not a refused call, it is the wrong
    /// answer to *who do we trust*. Every partner id it carries must satisfy `DomainId::new`.
    pub fn trust_bundle_parse(data: &[u8]) -> bool {
        use crate::federation::TrustBundle;
        let Ok(text) = std::str::from_utf8(data) else { return false };
        match serde_json::from_str::<TrustBundle>(text) {
            Ok(bundle) => {
                for p in &bundle.partners {
                    assert!(
                        crate::federation::DomainId::new(p.domain.as_str()).is_ok(),
                        "a bundle parsed a partner id no constructor would make",
                    );
                }
                let rendered = serde_json::to_string(&bundle).expect("a parsed bundle must re-render");
                let again: TrustBundle =
                    serde_json::from_str(&rendered).expect("a rendered bundle must re-parse");
                assert_eq!(bundle, again, "a trust bundle did not survive its own round trip");
                true
            }
            Err(_) => false,
        }
    }

    /// A domain descriptor, which a partner signs and which is parsed before its signature is checked, and
    /// a domain policy, which is this operator's own file. Both carry a field a later decision is keyed
    /// on — `exports` and `revision`.
    pub fn federation_objects_parse(data: &[u8]) -> bool {
        use crate::federation::{DomainDescriptor, DomainPolicy};
        let Ok(text) = std::str::from_utf8(data) else { return false };
        // A parsed id must satisfy its own constructor. Deleting `DomainId`'s validating
        // `Deserialize` fails this within seconds of fuzzing, which is how the gap was found.
        fn well_formed(id: &crate::federation::DomainId) -> bool {
            crate::federation::DomainId::new(id.as_str()).is_ok()
        }

        let mut parsed = false;
        if let Ok(d) = serde_json::from_str::<DomainDescriptor>(text) {
            assert!(well_formed(&d.domain), "a descriptor parsed an id no constructor would make");
            let rendered = serde_json::to_string(&d).expect("a parsed descriptor must re-render");
            let again: DomainDescriptor =
                serde_json::from_str(&rendered).expect("a rendered descriptor must re-parse");
            assert_eq!(d, again, "a descriptor did not survive its own round trip");
            parsed = true;
        }
        if let Ok(p) = serde_json::from_str::<DomainPolicy>(text) {
            assert!(well_formed(&p.domain), "a policy parsed an id no constructor would make");
            for (partner, _) in &p.grants {
                assert!(well_formed(partner), "a grant parsed an id no constructor would make");
            }
            let rendered = serde_json::to_string(&p).expect("a parsed policy must re-render");
            let again: DomainPolicy =
                serde_json::from_str(&rendered).expect("a rendered policy must re-parse");
            assert_eq!(p, again, "a policy did not survive its own round trip");
            parsed = true;
        }
        parsed
    }
}

/// test-only: a bind-verified, process-unique loopback port allocator for companion
/// integration tests — retires the `free_port` TOCTOU flake class.
#[cfg(feature = "test-util")]
pub use test_util::alloc_port;

// ─── Tests ────────────────────────────────────────────────────────────────────


// Public under `test-util` (feature-gated, test-only) so companion integration tests can call
// `mycelium::test_util::alloc_port()`; a plain module for the core's own `#[cfg(test)]` build.
#[cfg(any(test, feature = "test-util"))]
pub mod test_util;

#[cfg(test)]
mod lib_tests;

/// Ed25519 golden vectors for some of this crate's signing sites (`tests/fixtures/ed25519/vectors.json`, the ed25519-dalek 2 → 3
/// upgrade).
#[cfg(all(test, feature = "compliance"))]
mod ed25519_golden_tests;

/// A federated call over two real gateways.
#[cfg(all(test, feature = "a2a", feature = "compliance"))]
mod federation_call_tests;

#[cfg(test)]
mod resource_bounds_tests;

#[cfg(test)]
mod consensus_drop_tests;

/// A consensus message is bound to its fleet.
#[cfg(all(test, feature = "consensus", feature = "tls"))]
mod consensus_fleet_tests;

/// A node of another wire version is refused at its first frame.
#[cfg(test)]
mod wire_refusal_tests;

/// #874 PR 1: what a phase-2 vote costs, measured (`docs/design/consensus-votes-individual.md` § Measured).
#[cfg(all(test, feature = "consensus"))]
mod consensus_vote_cost_tests;

/// #874: where a phase-2 vote goes (`ConsensusEngine::phase2_vote_scope`).
#[cfg(all(test, feature = "consensus"))]
mod consensus_votes_to_proposer_tests;

#[cfg(test)]
mod control_lane_tests;

/// #864: a node's own RPC request waits for room toward its target, or is answered `NotSent`.
#[cfg(test)]
mod request_room_tests;

/// #746, #990: a request or reply to a peer that restarted, and what a healthy fleet must not drop.
#[cfg(test)]
mod restarted_peer_tests;

/// A node that is full tells the callers of what it did not run.
#[cfg(test)]
mod callee_busy_tests;

/// A call in more than one copy is run by the process it names.
#[cfg(test)]
mod process_name_tests;

/// A group's definition stays when the node that declared it stops or dies, and goes when its handle is dropped.
#[cfg(test)]
mod group_definition_tests;

/// A node that stays full reads as full at its peers, and a dead one does not.
#[cfg(test)]
mod full_mark_tests;

/// A node that restarts empty gets the fleet's state at its first tick or the next, not at the periodic pull.
#[cfg(test)]
mod late_joiner_tests;

#[cfg(all(test, feature = "tls"))]
mod restarted_tls_tests;

/// Under `[tls]` a request counts as its sender's only where the connection or a signature shows it.
#[cfg(all(test, feature = "tls"))]
mod own_connection_tests;

#[cfg(test)]
mod inbound_room_tests;

#[cfg(test)]
mod one_road_tests;

#[cfg(test)]
mod swim_oracle_tests;

/// #917: a seed every node bootstraps to keeps an inbound path after the SWIM de-pin.
#[cfg(all(test, feature = "consensus"))]
mod seed_inbound_tests;
