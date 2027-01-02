# Production Readiness — the go-live checklist

↑ [Operations](README.md)

A single pre-flight that ties the topic guides together. Mycelium is a **library, not a
platform** — "production" means *your* binary embeds `GossipAgent` and you own the deployment. This
checklist is the sweep to run before that binary carries real traffic. Each item links the deep doc;
this page is the index + the gate.

> **How to use it:** walk top to bottom. Every ☐ is either *done*, *consciously waived* (write down
> why), or *blocking*. Nothing here is Mycelium-specific ceremony — it is the same discipline any
> distributed data-plane deserves.

> **Before the checklist:** [what-is-proven.md](what-is-proven.md) is the dated line between what
> the project proves in CI, what it has demonstrated with a bound, and what it has not yet shown —
> read it first, so a go-live decision rests on the third table and not on the README.

> **First, `mycelium doctor <config.toml>`** ([diagnostics § Before you start](diagnostics.md#before-you-start-mycelium-doctor)):
> it names every guarantee the configured profile would refuse on, in `start()`'s words, without starting a node, and
> prints each field with its source. The items below that a node can answer for itself are what it reports; the
> `not_verifiable_here` ones (the network, the clock, a counterparty) stay a human's. **A stem runs
> `mycelium-stem --units <unit.toml> -c <config.toml> --doctor` instead:** `mycelium doctor` does not read the unit, so it
> reads the capability host's and the activations' guarantees `not_applicable` and can say *would start* for a stem
> that `mycelium-stem` then refuses.
>
> **Then `mycelium test --faults <units-dir> --config <config.toml>`** ([diagnostics § Before the fleet carries
> anything](diagnostics.md#before-the-fleet-carries-anything-mycelium-test---faults)): a fleet built from your
> declaration and configuration, in process, under the faults the substrate claims to handle — a revoked key, a
> restart, a node gone dark, a recorded run replayed, a widened policy, a lost acknowledgement, a grant across a
> restart — each guarantee and rule id reported with its
> resolution on that fleet, and the classes this build or configuration cannot run named as such.

## 1 · Identity & transport security

> `mycelium doctor` answers for this section: `mesh.tls`, `mesh.signed_writes`, `id.proofs_required`,
> `id.ca_key_off_node`, `id.revocation_authority` — each `enforced` or the setting or feature it lacks. Rotation
> rehearsed and what proofs do not give you stay yours.

- ☐ **mTLS on** — build with `--features tls`; every node has an Ed25519 identity and peer connections
  are mutually authenticated. Without it the mesh is unauthenticated (fine for a trusted LAN, **not**
  for production). → [deployment.md §TLS](deployment.md), [cert-rotation.md](cert-rotation.md)
- ☐ **Identity persisted** — set `auto_cert_dir` so a restarted node keeps its identity (no re-issue,
  no signature churn). → [cert-rotation.md](cert-rotation.md)
- ☐ **Certificates renewed every year** — a date in a calendar that somebody owns, and an alert on `gossip_identity_cert_days_left` below 60. After its end a
  node is believed by nobody and does not start. → [cert-rotation.md § Once a year](cert-rotation.md#once-a-year)
- ☐ **Rotation rehearsed** — you have run a hot cert/identity rotation with no disruption at least once
  in staging. → [cert-rotation.md](cert-rotation.md)
- ☐ **KV write signing** decided — Ed25519-signed gossip frames (`SignedData`) if writes
  must be attributable/tamper-evident on the wire.
- ☐ **Sealed-identity coverage checked** — `require_identity_proofs` is on by default (post-360 row S),
  so every node must publish `sys/identity-signed/{node}` (key history and proof in **one** entry)
  with a tagged proof. It guards the key history audit verification reads; whom a node trusts now rests on the CA. The Ops Console's
  **Integrity** tab answers this, or:
  `curl -s localhost:PORT/gateway/kv/keys | grep -c 'sys/identity-signed/'`
  → [cert-rotation.md](cert-rotation.md), `cargo run --example identity_one_record --features tls,compliance`
- ☐ **One fleet, made for 3.0** — `mycelium tls show` over the certificate directory names one fleet and refuses nothing, and
  every environment (production, staging) has a CA of its own. → [cert-rotation.md § The fleet, its CA and its
  id](cert-rotation.md#the-fleet-its-ca-and-its-id)

## 2 · Authorization & the gateway edge

> `mycelium doctor` answers for this section: `gw.not_open`, `gw.exposed_closed`, `gw.token_tables`, `gw.oidc`,
> `gw.tls`, `gw.caller_profile`, `ae.authorised_at_seam`, `ae.recorded_before_dispatch`, `prov.enforcement`,
> `prov.gateways_named`,
> `a2a.admission`, `authz.execution_authority`, `authz.durable_epochs`, `egress.allow_list`, `egress.credentials`,
> `cons.safety_profile`; an evaluator or an authority attached in code is outside its view and reads `not_configured`
> until the node starts.

- ☐ **Read the node's guarantee report first.** Every item in this section that is a *node setting* is
  one line of `GET /gateway/guarantees` (scope `fleet:read`), and of the block the node logs at start:
  `enforced`, or why not — `not_configured` names the setting, `not_in_build` names the feature,
  `not_applicable` names the role fact. What the node cannot see (network confinement, clock sync) is
  listed as `not_verifiable_here` and is yours to evidence. A report whose
  `late_attachments` is non-zero was logged before something was attached; the route recomputes live.
  → [`src/agent/guarantee.rs`](../../src/agent/guarantee.rs), plan [`guarantees-and-rule-catalogue.md`](../plans/guarantees-and-rule-catalogue.md)
- ☐ **Start under the `secure-single-domain` profile** (`profile = "secure-single-domain"` or
  `GOSSIP_PROFILE`). The node then **refuses to start** unless each of these resolves `enforced` (or
  `not_applicable` to its role), and names every one that does not, with what is missing and where to
  read — rev 9: `mesh.tls` · `mesh.signed_writes` · `id.proofs_required` ·
  `gw.not_open` · `gw.exposed_closed` · `gw.extra_routes_auth` · `gw.tls` ·
  `gw.caller_profile` · `ae.authorised_at_seam` · `ae.recorded_before_dispatch` · `prov.enforcement` · `prov.gateways_named` ·
  `a2a.admission` · `authz.execution_authority` · `authz.durable_epochs` · `audit.chain` ·
  `egress.allow_list` · `persist.configured` · `persist.sync_mode` · `persist.unreadable_refused` ·
  `id.ca_key_off_node` · `cons.safety_profile` · `host.component_bounded` · `host.component_no_ambient` ·
  `host.install_signed` · `host.install_namespaced` · `stem.activation_confined` · `stem.activation_egress`. It needs a `compliance` + `tls` build (anything less reads `not_in_build` and
  refuses). **Rev 9's addition** is `prov.gateways_named` — another node speaks for a client here only where `gateways` names it. **Rev 8's addition** is `host.install_namespaced` — a signed install only within its publisher's binding
  (`[hosts].publisher_namespaces`); it resolves on exactly what `host.install_signed` does, so rev 8 admits every node
  rev 7 admitted. **Rev 7's additions** are the capability host's three `host.*` ids and the stem's two `stem.activation_*`
  ids: a node that hosts no component and runs no `[[activation]]` (an embedded node, the `mycelium` binary, a stem with
  no `[hosts]`) reads them `not_applicable`, so rev 7 admits every such node rev 6 admitted; a stem must set
  `[hosts].fuel_per_call` where a non-operator publisher is trusted, keep its installs signed and its deadline at most
  60 s, and confine every activation (`deprecations.md` §234). A stem's operator checks these with
  `mycelium-stem --doctor`, which attaches what the stem's start attaches; `mycelium doctor` reads them
  `not_applicable` without the unit. **Rev 6's addition** is `gw.extra_routes_auth` — a route handed to the gateway answers without a bearer only when it is declared public; it resolves on the credential model `gw.not_open` reads, so rev 6 admits every node rev 5 admitted (`deprecations.md` §233). **Rev 5's** is `mesh.signed_writes` — unsigned and bare-signed KV frames refused, which resolves on exactly what `mesh.tls` does, so rev 5 admits every node rev 4 admitted (`deprecations.md` §40). **Rev 4's** is `cons.safety_profile` (below); **rev 3's** is `gw.exposed_closed` (with `gw.not_open` at rev 2). **Upgrade note:** rev 3
  refuses one node rev 2 admitted — a gateway whose only credential was a blank `gateway_auth_token`, which
  `gw.not_open` rev 1 read as enforced (`validate()` now refuses a blank token in every profile; set a real
  secret). Otherwise an open gateway already failed `gw.not_open`, and the new id names the waiver when
  `gateway_allow_unauthenticated` is set.
  **Rev 2's two additions are settings, not attachments:** `persist.unreadable_refused` is the
  default (`[persistence] on_unreadable = "refuse"`), and `id.ca_key_off_node` holds only for a node
  started from a certificate **issued where the CA key lives** — `mycelium tls issue --ca-dir <ca>
  --node <ip:port> --out <dir>` on the issuer's host, then `[tls] cert_pem` + `key_pem` on the node with
  `ca-cert.pem` (never `ca-key.pem`) in its `auto_cert_dir` → [cert-rotation.md § Issuing node
  certificates off-node](cert-rotation.md). A node holding the CA key also logs one warning at start naming the consequence (one compromised host mints every node's identity; revocation cannot recover it) unless it runs `profile = "dev"` (post-360 row T). A node that re-signs its own certificate with the CA key at
  start refuses to start under the profile, naming `id.ca_key_off_node`. **Rev 3's addition is a setting too:**
  `cons.safety_profile` is `consensus_require_electorate = true` (**leave the line out on a stem**, and in any build without `consensus`: it makes no proposals, so the profile reads `not_applicable` there, and the setting is
  refused) — a lock, a leader election or a consistent
  write is then refused (`electorate_not_governed`) unless an **electorate group** decides it: declare each
  with `POST /gateway/govern/electorate` (`govern:write`, every member running the consensus listener), mark the one
  the cluster-scoped locks use `"exclusive_default": true` — once, only once every node runs P2. **An electorate's
  members are fixed at genesis; changing them is a migration** (declare the successor naming the group, retire the
  group into it, `"complete": true` on the successor — the default follows the retirement): size each electorate for
  the failures it must survive, or migrate it while it has its majority (a lost majority stops it and cannot migrate) →
  [guide 04 § Discovery is not an electorate](../guide/04-consensus.md). **What it does not cover, by
  construction:** the external prerequisites — network confinement, clock sync —
  which the report lists as `not_verifiable_here` and this checklist owns; and the at-rest cipher and
  the audit sink, which the report shows and this revision does not require. The whole set, with each
  guarantee's resolution under four reference configurations, is the generated
  [guarantee catalogue](../reference/guarantee-catalogue.md). Without a profile the node runs as `dev`:
  nothing required, and the log says it is not a production profile.
- ☐ **A node of a federating domain starts under `secure-multi-domain`** (`profile = "secure-multi-domain"`;
  adopter-surface Y7). Rev 1 requires everything above, at rev 5, and the seven federation facts the node can check:
  `fed.domain_enforced` (`domain_profile = "enforced"`: TLS required, SWIM off) on every member, and on a node that
  attaches an edge or clients `fed.pinned` · `fed.body_bound` · `fed.partner_slots` · `fed.caller_named` ·
  `fed.catalogue_signed` · `fed.partner_egress`. A member with neither an edge nor a client reads those six
  `not_applicable` (it faces no partner). The partner's own posture, non-merger and clock agreement across the edge
  are listed `not_verifiable_here` and are yours to evidence, with the partner's report. The edge and the clients are
  code attachments, so `mycelium doctor` cannot see them; read the running node's report →
  [federation § Starting under `secure-multi-domain`](federation.md#starting-under-secure-multi-domain).
- ☐ **Gossip is mutual TLS** — a node whose mesh reaches beyond its own machine refuses to start without `[tls]`, unless
  `allow_plaintext_mesh = true` (`GOSSIP_ALLOW_PLAINTEXT_MESH`), which warns once at start and leaves `mesh.tls` unmet, so
  this profile refuses it. **Check that no production node sets it.** → [mesh mTLS](../features/mesh-mtls.md).
- ☐ **Gateway is not open** — the HTTP gateway has **no auth by default**, and serves that open gateway
  **only on loopback**: a non-loopback `http_addr` (`0.0.0.0`, `::`, a LAN address) with no credential
  model **refuses to start**, naming `http_addr` (2.32.0; plan `post-360-hardening.md` row P1),
  unless `gateway_allow_unauthenticated = true` — the explicit insecure opt-in, which warns once at start
  and reads `not_configured` on `gw.exposed_closed`, so this profile refuses it. **Check that no
  production node sets it.** Set `gateway_auth_token`, or front it with the OIDC/OAuth2 ACLs. **Token tables and `[oidc]` need a
  `compliance` build, and `[gateway_tls]` a `tls` build** — a build without the feature refuses to
  start with the table set (since 2026-10-02; before, it accepted and ignored it). Intentionally
  public, in every build: `/health`, `/ready`, `/metrics`, **`/stats`** (node id, cluster name, peer
  count, violation counters), `/bulk/{id}` (a capability URL), `/.well-known/agent.json`, and `/a2a`'s
  optional auth (next item); everything else must be gated. → [rbac.md](rbac.md), [sso.md](sso.md)
- ☐ **Gateway TLS** — the gateway is **plaintext HTTP by default**; bearer tokens/JWTs are then sent
  in the clear. Set `gateway_tls` for native HTTPS (a `tls` build — any other refuses to start with
  it set), or terminate TLS with a proxy. Never expose a plaintext gateway on a routable interface.
  → [gateway-tls.md](gateway-tls.md)
- ☐ **RBAC / capability authz** configured if multi-tenant — signed role claims + capability ACLs.
  → [rbac.md](rbac.md)
- ☐ **Egress allowlist** set if nodes reach external tool/LLM/MCP servers (WS3 egress gate). →
  [crown-jewel.md](crown-jewel.md)
- ☐ **Data-at-rest** cipher hook wired if the KV/WAL holds sensitive state. → [crown-jewel.md](crown-jewel.md)
- ☐ **Audit trail** enabled if you need a tamper-evident record (`--features compliance`, hash-chained).
  → [audit.md](audit.md). Rev 2's two additions are on the profile item above.

- ☐ **`/a2a` is not an open surface** — unlike `/mcp` (which requires `mcp:invoke`), the A2A route
  has **no scope floor**: a federation credential names a partner, a bearer resolves to a principal
  whose *scopes are dropped*, and nothing at all is anonymous. With **no** `ActionEvaluator`
  attached the seam is inert and an anonymous caller reaches **skill dispatch** — confirmed by
  probe, not inferred. **Configuring a bearer is not a requirement to present one:** the route's
  auth layer turns an *absent* `Authorization` header into an anonymous principal and proceeds
  (`a2a_optional_auth`), so a bearer only identifies callers who choose to send it. What actually
  admits or refuses is one of: an **`ActionEvaluator`** whose policy denies anonymous principals
  (`with_action_evaluator`, the enforcement point this route was built for); a **federation
  credential required at the edge** (`CallPolicy`, [federation.md](federation.md)); or an **ingress
  in front of the route** that terminates TLS and rejects unauthenticated requests before they reach
  the node. Pick one, and then run the negative probe — an unauthenticated `POST /a2a`
  `tasks/send` naming a real skill — one listed on `/.well-known/agent.json` — must **not** dispatch it
  (a prompt skill or a plumbing capability is refused `-32001` — `-32003` first for a federated caller the
  edge refuses — whatever your authority setup, so naming one proves nothing) (the handler's methods are `tasks/send`,
  `tasks/sendSubscribe`, `tasks/get`, `tasks/cancel`; any other name is `-32601` and proves nothing) (the skill's own counter stays at zero,
  the response is a refusal, and the evidence journal records the denial if an evaluator is attached).
  `start()` **warns** whenever `/a2a` is mounted with no evaluator, whatever bearer is configured
  (before 2026-10-02 the warning required *no bearer* too, so this exact configuration was silent).
  `with_a2a()` warns when it mounts with none of these. → [rbac.md](rbac.md),
  `cargo run --example a2a_skill_authority --features tls,a2a` (the refused call is act two)

- ☐ **Consensus used for an exclusive effect?** (a lock, a leader, a single writer) Then run it under
  the **supported profile** and nothing looser: `quorum_size` **fixed** to a strict majority of a
  **fixed** voter set, `use_trust_slices: true` with **every** voter declaring that same set,
  `count_opaque_as_absent: false`, and **membership changes outside the profile** (drain and
  re-form; do not add or remove voters under a live slot). The quorum is derived from what each node
  *observes*, so intersection across a membership change is an assumption, not a guarantee, and
  opacity-driven shrinking can hand two partitions two majorities. And enforce exclusivity **at the
  resource** with the fencing token — winning an election is not the grant. →
  [threat-model.md §7](../threat-model.md#7-safety-sensitive-agreement-the-supported-profile),
  guide [04](../guide/04-consensus.md), `cargo run --example coordination_integrity --features consensus`

- ☐ **Execution authority, if agents act on protected resources** — an `ExecutionAuthority` is
  attached (`with_execution_authority`), revocation checkpoints reach it within the freshness
  window, `with_durable_epochs` is set so a **restart does not restore revoked authority**, the
  provider side runs `with_provider_enforcement()` where the work runs, and every `mesh:read`/
  `mesh:write` token that *serves* an RPC kind has been reissued with **`mesh:serve`** before the
  one-release grace ends (2.15.0). Rehearse: revoke a mandate and watch running work stop within its
  class's bound (`cargo run --example authority_drain --features compliance`).
  → [rbac.md §2, §7](rbac.md), [confined-fleet.md §3](confined-fleet.md), guide [21](../guide/21-mandates.md)
- ☐ **You can remove a member** — an authority's key is made and kept offline, every node lists it
  (`membership_authorities`; guarantee `id.removal_authority`), the CA key is **off every node** (`ca_key_off_node` in the
  confinement report), and a removal has been rehearsed on a test fleet: the removed keys are refused
  at the TLS handshake and `sys/membership/removed/` carries the record. And you have decided the
  rule for an electorate member that goes down: **restore it with its latest persistence directory,
  or remove it — never reissue its identity over an empty or older store** (its promises and
  acceptances live there; removal forecloses the restore). → [cert-rotation.md
  § Removing a member](cert-rotation.md), [confined-fleet.md](confined-fleet.md)

## 3 · Persistence & restart

> `mycelium doctor` answers for this section: `persist.configured`, `persist.sync_mode`, `persist.unreadable_refused`
> (and `at_rest.cipher`, whose item is §2's data-at-rest line: it is attached in code, `with_data_at_rest_cipher`, so
> over the `mycelium` binary it reads `not_configured`); `mycelium test --faults restart` replays your fleet's own WAL and refuses planted unreadable state,
> and `--faults grant` shows a grant issued before a restart verifying after it.

- ☐ **One agent per persistence directory, one owner per journal** — each node writes under its own
  `{base_path}/{node_id}`, and each node-local journal (`DurableEpochs`, the evidence journal, the rights
  ledger) has its own path. A second owner is refused at start or open by name (2.23.0); a node that
  cannot create its directory refuses to start (2.24.0). On Kubernetes: a per-pod PVC, never a shared
  read-write-many volume. The messages and what to do: [deployment.md § Persistence start
  refusals](deployment.md#persistence-modes).

- ☐ **Persistence enabled** with a `sync_mode` matched to your durability need; consensus committed
  slots are always fsynced regardless — check the commit's receipt (`cluster_propose_receipt` and its siblings; gateway
  `"local_durability"`): only `"on_disk"` establishes it; `"failed"` means committed cluster-wide but not on this node's
  disk, and `"not_configured"` that the node has no persistence and promised nothing.
  → [deployment.md §Restart behaviour](deployment.md)
- ☐ **Restart rehearsed** — single-node WAL replay **and** full-cluster cold restart (anti-entropy
  recovery) both verified in staging. A restarted node re-bootstraps with no rejoin ceremony.
- ☐ **Snapshot cadence** (`snapshot_interval_secs`) tuned so replay time is bounded.
- ☐ **The writes that must be durable ask for it.** Under the default `Async` a receipt honestly
  reports `buffered` — survives a process crash, **lost to a power failure**. Audit the handful of
  operations whose loss you could not accept and make them `set_requiring_sync`, which **refuses**
  rather than applying an undurable write. You do not need `Flush` cluster-wide to get this.
  → [deployment.md §Choosing a sync mode](deployment.md), [guide 18](../guide/18-contracts-and-receipts.md)
- ☐ **No alert treats `DeliveryUnknown` as a failure.** It means the operation's fate is *unknown*,
  never that it did not happen. Paging on it as an error trains operators to retry at-most-once work,
  which is the one thing the vocabulary exists to prevent.
- ☐ **The golden on-disk fixtures replay in your pipeline**, not only in ours. `tests/fixtures/persistence/`
  is the regression floor for what an acknowledgement means; if you fork or vendor, a PR that changes
  an ack's meaning changes a pin, in the open. Run them as part of your own acceptance.
- ☐ **Backup is one point in time, and covers everything that carries authority.** A **quiesced
  copy** or a **single atomic filesystem snapshot** of the data dir (WAL + snapshot), `auto_cert_dir`,
  the `DurableEpochs` journal, the evidence journal and any companion store — *together*, never
  copied live (a live copy can take the old snapshot and the truncated WAL). Restore = all of them
  from the **same** point, then verify a **revoked** mandate is still refused. An earlier version of
  this line said *"put the dirs back + restart"*; that wording is retracted.
  → [deployment.md §Backup & restore](deployment.md#backup--restore)

## 4 · Sizing & back-pressure (the scale sweep)

- ☐ **Cluster-size knobs set** — pick the sizing row for your node count (`max_forwarding_peers`,
  `epidemic_extra_peers`, `gossip_shards`, `writer_channel_depth`, intervals). The full sizing tables
  by cluster size (≤20 / 20–100 / 100–1 000 / >1 000) live in
  [tuning.md §Scaling guidelines](tuning.md). Most defaults auto-derive from cluster size (WS-C).
- ☐ **SWIM on** (default) — the UDP failure detector is required past ~100 nodes; legacy TCP-ping
  saturates the connection table well below that. → [tuning.md §Gossip transport modes](tuning.md)
- ☐ **Connection cap** — set `GOSSIP_MAX_ACTIVE_CONNECTIONS` (partial mesh) for large clusters to avoid
  the O(N²) ceiling. **Known ceiling:** the 100-node `make test-scale` formation-within-240s target
  shows Docker-bridge iptables variance (8–94/100 across identical runs) — *environmental*, not a code
  regression; identical gossip/anti-entropy code converges cleanly at 20/30/50 nodes. On real
  hosts/overlay networks this ceiling does not apply, but **rehearse formation at your target scale on
  your real network** before go-live. → [tuning.md](tuning.md)
- ☐ **Ingress rate limit** (`max_inbound_frames_per_sec`) and **channel depths** sized for your burst
  fan-in. → [tuning.md §Hard invariants](tuning.md)
- ☐ **Back-pressure understood** — the `sys/load/` opacity mechanism sheds admission under load; you
  have decided what "overloaded" means for your kinds.

## 5 · Observability & diagnosis

> `mycelium doctor` answers for this section: `audit.chain`, `audit.sink`; `net.confinement` and `clock.sync` it
> lists as `not_verifiable_here` — the network and the clock are yours to evidence.

- ☐ **Metrics scraped** — `--features metrics`, Prometheus at `/metrics`, the Grafana dashboard
  imported. → [observability.md](observability.md)
- ☐ **Readiness gate wired** — load balancers probe `GET /ready` (200 only once capabilities gossip +
  peers connect), not just `/health`.
- ☐ **Fleet diagnosis reachable** — `/gateway/explain` + `/gateway/diagnose` (Legible Emergence) are
  enabled and access-gated; an operator can answer "why is the *fleet* in this state" without a central
  collector. → [diagnostics.md](diagnostics.md)
- ☐ **Alerts** — the per-pathology Prometheus alert recipes are loaded. → [diagnostics.md](diagnostics.md)
- ☐ **Role concentration watched (P10)** — `role_concentration_pct` is scraped and alerting at
  `for: 30m`, `warning`. A fleet where one node holds every single-writer role reads as **healthy on
  every other detector** (P2 watches churn, P6 watches gaps, and concentration produces neither), so
  this is the only thing looking down that axis. → [diagnostics.md](diagnostics.md),
  `cargo run --example coordination_viz --features metrics`

## 5a · Coordination integrity

- ☐ **Control profile chosen** — the governors default to `Legacy` (they act as before the contracts
  axis); step up `Observe` → `EnforceLocal` → `EnforceAllocated` on evidence, per
  [control-profiles.md](control-profiles.md). This is not the guarantee profile of § 2 — that table
  names the four things called *profile*.

- ☐ **Groups are joined before they are elected in** — an election over a roster this node cannot see
  is **refused** (`electorate_unavailable`), not decided alone. Join via `mesh().join_group(..)` or
  `POST /gateway/mesh/group` (`/gateway/govern/group` under `govern:write` for a governed group), and check the roster is complete on *every* node before relying on a
  result. → [diagnostics.md §electorate_unavailable](diagnostics.md)
- ☐ **Exclusivity is fenced at the resource, not assumed from the election** — carry
  `Leadership::epoch` (the commit's HLC, monotonic across holders) to whatever the leader writes, and
  refuse a lower token there. A successful election is a decision about a value at a ballot; it is
  **not** a lease, and nothing keeps it true. → `cargo run --example coordination_integrity`
- ☐ **Understood the limit** — LWW decides which *record* survives; it cannot undo work two callers
  each performed after being told they had won. If your resource cannot refuse a stale token, no
  election result from any system will save you.

## 6 · Evolution & supply chain

- ☐ **Wire-version policy understood** — a node speaks one wire version and refuses every other. A release with the same
  one is rolled out node by node; one with another needs the whole fleet stopped. Read which in the release's notes
  first. → procedure: [deployment.md § Rolling upgrades](deployment.md#rolling-upgrades);
  policy: `WIRE_VERSION` in `mycelium-core/src/framing.rs`.
- ☐ **No node of another version is left running** — `GET /stats` `wire_version_refused` stays at 0.
- ☐ **`cargo audit` clean** — CI gates it with `--deny warnings` on every tracked lockfile: a vulnerability, or an
  unmaintained, unsound or yanked advisory, fails the job unless the job names it with a date and a reason. Today one is named, *unmaintained* with no defect
  advisory, on its lockfile's line in `.github/workflows/ci.yml`:
  - `chrono` RUSTSEC-2026-0543, on the root lockfile, only through `object_store` (the wasm host's optional feature:
    in the published stem, in no node binary). `humantime` (RUSTSEC-2026-0542) left with `object_store` 0.14.3 and
    `paste` (RUSTSEC-2024-0436) with wgpu 31; neither is accepted any more.

  Re-run against your locked build.
- ☐ **Feature set pinned** — you build exactly the features you run (`tls` / `metrics` / `a2a` / `llm`
  / `compliance` / `gateway`), and `--no-default-features` still builds if you embed the minimal core.

## 7 · The companions you actually use

Each companion crate (`mycelium-tuple-space`, `-blackboard`, `-wiki`, `-wasm-host`, `-agentfacts`,
`-effects`, `-commitment`, `-reason`, `-guardrails`; `-sim` has nothing to operate) is built on the
public API and has its own gates + worked example ([companions.md](companions.md) has a section
per crate). If your deployment uses one:

- ☐ its role/failover model is understood (elected role + capability-ring failover — call `shutdown`
  on teardown for the wiki),
- ☐ its store/persistence dependency is provisioned (the wiki needs a node-independent store — shared
  FS / S3 / doc store — and a membership policy for the access broker),
- ☐ its gateway/SDK surface is access-gated like the core gateway,
- ☐ **if the wiki's git mirror is enabled** (`git-mirror`): the push host is in the `EgressPolicy`
  allowlist (deliberately — the mirror carries the corpus off-box), push credentials live only on
  curator-capable nodes, the remote is force-push-locked and treated read-only (the
  `push_divergences()` tripwire fires otherwise), and the mirror's history-retention is written into
  your erasure procedure ([data-erasure](data-erasure.md)).

→ companion pages under [`docs/wiki/dev/companions/`](../wiki/dev/companions/companions.md).

---

**Next:** for a *first customer engagement* specifically, pair this with the
[customer-pilot.md](customer-pilot.md) checklist — it scopes the engagement and treats the pilot as the
external validation the internal test loop structurally cannot provide.
