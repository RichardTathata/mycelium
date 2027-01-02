# Error Handling in Mycelium

Mycelium exposes distinct error types per domain. Each handle returns exactly
the type that matches its failure modes; callers never need to downcast a
catch-all error to discover what went wrong.

---

## Error type taxonomy

| Type | Returned by | Recoverable? |
|------|-------------|:------------:|
| [`GossipError`](#gossiperror) | `GossipAgent::new` / `start` / config load | Depends on variant |
| [`ConsistencyError`](#consistencyerror) | `ConsensusHandle::consistent_set`, `distributed_lock`, `elect_leader` | Yes — retry |
| [`RpcError`](#rpcerror) | `ServiceHandle::rpc_call` | Yes — retry / call another peer |
| [`ReceiptError`](#receipterror) | `KvHandle::set_with_receipt`, `set_requiring_sync`, `retry_with_receipt`, `GossipAgent::set_with_replica_sync` | Depends on variant — and one variant is *neither* |
| [`ScatterError`](#scattererror) | `ServiceHandle::scatter_gather` | Yes — retry or reduce `min_ok` |
| [`SchemaError`](#schemaerror) | `SchemaHandle::publish_schema`, `seed_schemas_from_dir` | Depends on variant |
| [`BulkError`](#bulkerror) | `ServiceHandle::bulk_call` | Depends on variant — a `Timeout` can be permanent |
| [`ShardError`](#sharderror) | `ServiceHandle::emit_sharded` | Yes — wait for providers |

Feature-gated extras: `PromptSkillError` (`llm` feature), `LlmError` (`llm`),
`McpError` (internal to the MCP bridge, not public).

---

## `GossipError`

Re-exported from `mycelium-core` (`mycelium::GossipError`). All ten variants:

```rust
pub enum GossipError {
    InvalidField { field: &'static str, reason: String },   // a setting out of range, or refused at start() (below)
    FieldConflict { field_a: &'static str, field_b: &'static str, reason: String }, // e.g. http_port == bind_port
    NodeIdMismatch { node_id: String, bind_addr: String },  // node_id doesn't encode the bind address
    FrameTooLarge { size: usize, limit: usize },            // a frame exceeds MAX_FRAME_BYTES
    UnsupportedWireVersion { received: u8, current: u8, hint: &'static str }, // a peer of another wire version
    AlreadyRunning,                                          // start() called twice
    Shutdown,                                                // start() after shutdown (create a new agent)
    Io(std::io::Error),                                      // listener bind, TLS cert setup
    Toml(toml::de::Error),                                  // config file parse failure
    Parse(std::num::ParseIntError),                         // env-var parse failure
}
```

**When you see it:** mostly startup (`new` + `apply_env_overrides` + `start`) and
config loading (`GossipConfig::load_from_file`). Two are not startup-only:
`FrameTooLarge` guards the wire path and `UnsupportedWireVersion` is raised when a peer
speaks another wire version than this node's.

**Start refusals.** `start()` refuses rather than run degraded, each as `InvalidField` naming the
setting — the full list, by `field`:

| `field` | Refused when | Since |
|---|---|---|
| `gateway_named_tokens` / `gateway_scoped_tokens` / `oidc` | set in a build without `compliance` (it would ignore them and run an open gateway) | 2.18.1 |
| `tls` / `gateway_tls` | set in a build without `tls` (it would run plaintext) | 2.18.1 |
| `tls` | without `[tls]`, `bind_address` or a bootstrap peer is not a loopback address and `allow_plaintext_mesh` is unset; a `GOSSIP_TLS_*` variable is blank | 3.0.0 |
| `gateway_a2a` | `/a2a` is served on a non-loopback `http_addr` with no action evaluator and `gateway_allow_unauthenticated` is unset | 3.0.0 |
| `gateway_consent_principals` | set in a build without `gateway` and `tls`, or in a build that reads no consent certificate while the grade OID is provisional (it would accept the table and admit no consent decider) | unreleased (I7) |
| `http_port` / `gateway_tls` | set in a build without `gateway` (it would run no gateway) | 2.25.0 |
| `oidc` | the issuer, or a configured `jwks_uri`, is not on a non-empty `egress.allow_hosts` | 2.20.0 |
| `audit_sink` | an audit sink is attached (`compliance`) without `[tls]` — nothing would be sealed | 2.20.0 |
| `gateway` | the gateway cannot bind its port or load its certificate | 2.20.0 |
| `http_addr` | the gateway binds a non-loopback address with no credential model (no token, no token table, no `[oidc]`) and `gateway_allow_unauthenticated` is unset | 2.32.0 |
| `persistence` | unset on a node that votes in the electorate `consensus_electorate` names, issues call mandates, decides grants, or limits across the fleet; unreadable state; a second owner of the directory, or a failed startup snapshot; a directory that cannot be created; a `<base_path>/<node>/` that holds files and nothing of a node's — `docs/operations/deployment.md` § *Persistence start refusals* | — |
| `profile` | a guarantee the configured profile requires is unmet; the message names each | 2.19.0 |
| `http_addr` / `bind_address` | not a valid IP address | — |

**Recoverability:**
- `InvalidField` / `FieldConflict` / `NodeIdMismatch` / `Toml` / `Parse` — fix the
  configuration; always fatal at startup.
- `Io` — typically fatal at startup (port in use, cert not found). Runtime TCP errors
  (peer unreachable, write timeout) are **not** raised here — they are absorbed and
  surfaced via `system_stats().dropped_frames` and `peer_drop_counts()`.
- `FrameTooLarge { size, limit }` — the frame exceeds `framing::MAX_FRAME_BYTES`. KV writes
  are size-gated at `framing::MAX_KV_WRITE_BYTES` (= `MAX_FRAME_BYTES − 64 KiB`), so **chunk
  large state yourself**. An oversized *inbound* frame is dropped (counted in `dropped_frames`)
  without tearing down the connection, and anti-entropy *skips* an oversized entry rather than
  stalling — so this rarely reaches a caller, but it is the error to expect if you hand a single
  value larger than the budget to a write.
- `UnsupportedWireVersion` — the peer is on another wire version, and its connection is closed; `hint` says which side to upgrade
  ([deployment § Rolling upgrades](../operations/deployment.md#rolling-upgrades)).
- `AlreadyRunning` — the agent is running, or another `start()` is starting it: a started agent is started once. A `start()` that was **refused**
  (any other error) leaves the agent as it was before the call, so the same instance can be started again once the
  cause is fixed.
- `Shutdown` — the agent was shut down (or a `shutdown()` overtook this `start()`): create a new `GossipAgent` instead
  of restarting a shut-down one.

---

## `ConsistencyError`

```rust
#[non_exhaustive]
pub enum ConsistencyError {
    Timeout { ballots_tried: u32 }, // no quorum reached within deadline
    Superseded,                     // the slot was decided for another caller's value
    TopologyUnsatisfied,            // quorum met but Hard topology gate failed
    ElectorateUnavailable { observed_members: usize, declared_min: usize }, // no electorate: nothing decided
    NotAMember { group: Arc<str> }, // this node is not in the group's roster: nothing proposed (2.32.0)
    ExpiredBeforeGrant,             // won, but the lease had run out before the answer: nobody holds it
}
```

**When you see it:** `consistent_set`, `consistent_get`, `append`,
`distributed_lock`, `elect_leader`.

**Recoverability:**
- `Timeout` — retry; the cluster may be partitioned or underloaded. Check
  `ballots_tried` to distinguish a slow cluster from a hard split.
- `Superseded` — the slot was decided for another value: a concurrent writer committed first, or (2.30.0)
  this call's prepare phase found a value a quorum had already accepted and committed that instead. Re-read
  the current value and decide whether to retry with a new key or accept the other writer's value.
- `ElectorateUnavailable` — the group roster this node sees is empty (an unknown or unjoined group) or
  smaller than a fresh `MembershipIntent { min }` declares, so no electorate could be established and nothing
  was decided. Join the group — `POST /gateway/mesh/group`, or `/gateway/govern/group` (`govern:write`) for a group under a membership intent — or wait for the roster to converge (`GET /gateway/mesh/group?group=G`); do not
  read it as a refusal of the value.
- `NotAMember` — this node is not in the group's roster, so it did not propose: its own vote would be one the
  electorate does not contain. Join the group (the same routes as above); nothing was decided.
- `ElectorateNotGoverned` (P2) — the node requires an **electorate group** for an exclusive outcome
  (`consensus_require_electorate`) and this safety-sensitive proposal's scope was the whole cluster (`group: None`)
  or a group with no electorate declaration. Nothing was proposed. Declare the group (`declare_electorate`,
  `POST /gateway/govern/electorate`) and, for the cluster-scoped lock and consistent verbs, mark one group
  `exclusive_default`. Over HTTP **403** `electorate_not_governed`.
- `ElectorateStale` (P2) — a member of the proposal's electorate holds a later one: a pending genesis this proposer
  held was superseded. Nothing was decided by this proposal; retry, which reads the electorate in force. **409**
  `electorate_stale`.
- `ElectorateMismatch` (P2) — the electorate and this node's view disagree: the roster differs from the members (a
  node joined or left an electorate whose membership is fixed at genesis — undo it; changing members is not built in
  this release), a cross-group proposal over an electorate group, a `consensus_electorate` that disagrees with the
  fleet's exclusive default (or two groups marked the default), a genesis that would be a second default, or a slot
  proposed on a group that is not its home (a `lock/`-family slot off the fleet's electorate, `leader/{g}` off `g`).
  `detail` says which; nothing was proposed. **409** `electorate_mismatch`.
- `ClockApart` — this node's clock does not agree with a quorum's, or its own stamps are ahead of its clock; `detail` says by how much. Nothing was proposed, and trying again does not
  help before the clock is right ([why](04-consensus.md#the-proposers-clock-must-agree-with-the-others)). **503** `clock_apart`.
- `ExpiredBeforeGrant` — this call won the lock or the election, but the lease had run out before the others had answered. Nobody holds it and nobody else took it: try again,
  or ask for a longer lease ([why](04-consensus.md#dev-notes)). **409** `expired_before_grant`.
- `ElectorateError` (from `declare_electorate`) — `MembershipFrozen` (the group has an electorate and the roster
  differs — **409** `membership_frozen`), `NotAMember` (**403**), `InvalidGroup` (**400**), `Refused` (a precondition
  no retry changes — a second default, a door refusal; **409** `refused`), `NotDecided` (after the bounded retries;
  **409** `not_decided`).
- `TopologyUnsatisfied` — quorum has the right headcount but the Hard topology
  policy (e.g. "must span two racks") was not satisfied. Retry is unlikely to
  help unless nodes rejoin from the missing segments. If availability matters more than the spread
  for a while, an operator can relax the group's gate with `POST /gateway/govern/topology-override
  {"group": "G", "override": true}` (`govern:write`), which does not lapse — release it with
  `"override": false` ([04 § Hard topology](04-consensus.md)). Over HTTP this refusal is **409**
  `{"error": "topology_unsatisfied"}`.

---

## `RpcError`

```rust
pub enum RpcError {
    Timeout,  // no reply before the deadline
}
```

**When you see it:** `ServiceHandle::rpc_call`.

**Recoverability:** yes. The target node may be slow or temporarily
unreachable. Retry against the same node, or resolve a different provider via
`capabilities().resolve(...)` and retry there.

**A provider's refusal is a reply, not an `RpcError`.** With provider enforcement on, a refused protected call
answers with a body naming its `reason` (`{"error", "reason", "data"}`, or a JSON-RPC error on an MCP tool call); the
reasons are the [`provider.enforcement`](../reference/rule-catalogue.md#providerenforcement) rule's. Two of them
are about the mandate the call presented:
- **`data.detail` `mandate_revoked`**, under `action_denied` (`-32030`): the mandate is revoked. Nothing ran, and it will never be
  admitted again. Send the call without it, or with a new one. Both SDKs have it as `mandate_revoked` / `mandateRevoked` on the error.
- **`data.detail` `mandate_lapsed_before_run`**, under `authority_not_established` (`-32031`): the preflight permitted the call on an
  established mandate, and the mandate expired, was superseded or could no longer be confirmed before the work was registered, so nothing ran. Not
  retryable with the same mandate — obtain a current one.

---

## `ReceiptError`

```rust
#[non_exhaustive]
pub enum ReceiptError {
    Conflict { operation_id, expected, found },   // same identity, different content
    DeliveryUnknown { established, awaiting },    // the fate is unknown, not negative
    Rejected(String),                             // refused before anything was applied
    DurabilityNotEstablished { persistence_configured, reason },
}
```

**When you see it:** the receipt-returning writes. Full treatment in
[18 · Contracts & receipts](18-contracts-and-receipts.md).

**Note what is not here.** There is no variant meaning *nothing happened*, deliberately: no verb on
this path can establish that. This is the one error type in the library where the absence of a
variant is part of the contract.

**Recoverability, variant by variant:**

- **`Conflict`** — not recoverable by retrying. The same operation identity was reused with different
  content, and nothing was written. Either you have an identity-minting bug, or this is genuinely a
  new operation and needs a new identity.
- **`DeliveryUnknown`** — **neither recoverable nor a failure.** `established` carries the receipt as
  far as it got, and `awaiting` names what the caller was still waiting for. Retry only if the
  operation is idempotent under its own identity, which is what the identity is for. Never report it
  to a user as a failure.
- **`Rejected`** — recoverable once the request is fixed. This *is* a clean negative, because it is a
  statement about the request rather than about the world.
- **`DurabilityNotEstablished`** — the required-sync write applied nothing and gossiped nothing, so no
  reader, subscriber or peer saw the value from that call. `persistence_configured` distinguishes
  *this node was never able to* from *the attempt failed*. It does **not** promise the value can never
  appear here: the log writes before it syncs, so a later replay may restore bytes from a failed sync,
  or from one the disk had not answered within `wal_ack_timeout_ms`. `reason` says which.

---

## `ScatterError`

```rust
pub enum ScatterError {
    InsufficientReplies { got: usize, needed: usize },
}
```

**When you see it:** `ServiceHandle::scatter_gather`.

**Recoverability:** yes. Fewer than `min_ok` targets replied before timeout.
Check `got` / `needed` and either retry, reduce `min_ok`, or wait for more
capable peers to join.

---

## `SchemaError`

```rust
pub enum SchemaError {
    InvalidJson(String),                           // bytes are not valid JSON
    NotAnObject { kind: &'static str },            // JSON root is not an object
    InvalidSchemaId { id: String, reason: &'static str }, // malformed schema ID
    Io { path: PathBuf, source: std::io::Error },  // file read error
}
```

**When you see it:** `SchemaHandle::publish_schema`, `force_publish_schema`,
`seed_schemas_from_dir`.

**Recoverability:**
- `InvalidJson` / `NotAnObject` / `InvalidSchemaId` — fix the schema bytes or
  ID; these are always caller errors.
- `Io` — file system error during directory seeding; the `path` field
  identifies the offending file.

Note: `publish_schema` returns `SchemaPublishResult` (not an error type) to
distinguish `Published`, `Unchanged`, and `Conflict` outcomes. `SchemaError`
is only returned when the input itself is malformed.

---

## `BulkError`

```rust
#[non_exhaustive]
pub enum BulkError {
    Timeout,                                 // no bulk.result before the deadline
    CalleeRestarted,                         // the target restarted meanwhile: unknown, as Timeout
    Busy,                                    // the target is full and did not run it
    Refused(Box<Refusal>),                   // the target refused it for who called; nothing ran
    NoHttpPort,                              // caller has no http_port configured in GossipConfig
    PayloadTooLarge { limit: u64, len: u64 }, // over this node's max_bulk_payload_bytes; nothing sent
}
```

**When you see it:** `ServiceHandle::bulk_call`.

**Recoverability:**
- `Timeout` — **not always transient, so a retry is not always right.** The responder sends a
  `bulk.result` only when its handler ran; a reason that is none of the others below reaches the
  caller as this timeout. Transient: the responder was slow, its handler limit was full, the network dropped the
  ticket. **Permanent until something changes:** the payload is over the *responder's*
  `max_bulk_payload_bytes`; the caller's gateway certificate does not verify at the responder
  (another CA, no IP SAN for the caller's address, a revoked key); the responder has no roots for an
  `https` ticket; the responder predates R7 and drops an `https` ticket; the caller's
  `/bulk/{id}` answers something other than 2xx. The responder logs each with its reason and counts
  it (`SystemStats::bulk_fetches_refused`, `mycelium_bulk_fetches_refused_total{reason}`) — look
  there before retrying a call that keeps timing out. That the *fetch* was refused is **not** sent
  back to the caller.
- `Refused` — `reason` says why, as for `rpc_call`. `unknown_signer`: the target does not hold this
  node's key yet; the call has been sent again for some seconds already, so try later. Any other
  reason stays until the configuration, the key or the clock is put right.
- `Busy` — nothing ran; send it again. `CalleeRestarted` — it may have run.
- `NoHttpPort` — configuration error; set `GossipConfig::http_port` before
  starting the agent. This will always fail until the config is fixed.
- `PayloadTooLarge` — the payload is over the caller's own `max_bulk_payload_bytes`; nothing was
  staged or sent. Raise the cap on the caller **and** the responder, or send less. Retrying the
  same payload always fails.

---

## `ShardError`

```rust
pub enum ShardError {
    NoProviders,  // no peers match the capability filter at call time
}
```

**When you see it:** `ServiceHandle::emit_sharded`.

**Recoverability:** yes. Wait for providers to advertise the required
capability and retry, or widen the `CapFilter`.

---

## Propagation strategy

All six handles propagate errors via `?` throughout their implementations.
`GossipError` is the only error type that surfaces from startup and lifecycle
paths; domain errors (`ConsistencyError`, `RpcError`, etc.) only surface from
the specific calls that can fail at runtime.

There is no global error wrapper — callers match exactly the variants they
care about:

```rust
match agent.consensus().consistent_set("seq/head", &b"v2"[..]).await {
    Ok(())                                   => { /* committed */ }
    Err(ConsistencyError::Superseded)        => { /* read current, re-evaluate */ }
    Err(ConsistencyError::Timeout { .. })    => { /* retry */ }
    Err(ConsistencyError::TopologyUnsatisfied) => { /* alert ops */ }
    Err(ConsistencyError::ElectorateUnavailable { .. }) => { /* join the group / wait for the roster; nothing decided */ }
    Err(ConsistencyError::NotAMember { .. })     => { /* join the group; nothing proposed */ }
    Err(_)                                   => { /* #[non_exhaustive]: an unknown error is not a commit */ }
}
```

`unwrap()` inside the library is limited to slice-indexing operations where
the invariant is enforced by the type system, plus a small number of `Mutex`
lock calls where poisoning is recovered rather than propagated.

---

## Relationship diagram

```
GossipAgent lifecycle ──── GossipError
KvHandle ────────────────── (infallible set/get; ReceiptError for the receipt verbs)
MeshHandle ─────────────── (infallible emit / signal_rx)
ConsensusHandle ─────────── ConsistencyError
ServiceHandle ──────────── RpcError, ScatterError, BulkError, ShardError
SchemaHandle ───────────── SchemaError (malformed input)
                           SchemaPublishResult (conflict detection — not an error)
CapabilitiesHandle ──────── (infallible resolve; no runtime errors)
```
