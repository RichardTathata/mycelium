# A platform distribution around the library — a sketch

**Status:** a **sketch**, recorded 2026-12-09 at the maintainer's request. **Not a plan, not agreed for build, no
commitment**: it has no rows, no owner and no order anyone is held to. The library's positioning is unchanged —
*an embedded library for agent fleets with no coordinator* ([`positioning.md`](../positioning.md), gated by
`scripts/check-positioning.sh`; the binding framing in the wiki's
[deployment-framing](../wiki/domain/strategy/deployment-framing.md)). What follows asks one question: if someone
built a **separately named distribution** that packaged and operated Mycelium fleets for an organisation, what would
it contain, what exists today that it would stand on, and where would it be delicate? The runtime-gaps plan
([§0.1](../plans/runtime-gaps-2026-12-09.md#01--considered-and-left-out)) leaves platform programmes out of the
library's rows on purpose; this sketch is consistent with that, since nothing here is a row and nothing here goes into
the library. §0.1 reasons that such a programme needs a party running it for the fleet — a coordinator; §1's rule is
the condition under which it would not be one: a party that runs *beside* the fleet, which the fleet does not need in
order to execute. Every *today* below was checked against `main` at `867130c0`, and the runtime-gaps plan at
`432cd54b`. Licensing and commercial matters are out of scope.

In this note *the platform* means that hypothetical distribution, and *the library* means Mycelium as it ships.

## 1 · The governing rule

**Every platform service is a participant that makes promises to the fleet, never a dependency of the fleet's
execution.** In Promise Theory terms each service promises something about itself — *I will issue certificates your
policy allows*, *I will keep your evidence for seven years*, *I will publish this intent* — and each node decides for
itself whether to use what is offered, as it does today. No node promises anything that depends on the platform
being reachable.

So the test for any service is what happens when the platform goes away. **Nodes keep gossiping, deciding, healing
and enforcing** — healing from artifacts some node of the fleet already holds (so a platform-hosted store must be
mirrored by a librarian inside the fleet, never be its only copy; artifact bytes are pulled peer to peer from a holder,
[artifacts](../operations/artifacts.md)): membership, consensus, presence floors, mandates and the evidence journal are all local to the
fleet. What is lost is **management, visibility and new provisioning** — no new certificates, no new artifacts in the
hosted store, no fleet map, no archive receiving records — until it returns. That keeps *no coordinator* true: a
platform that **operates** a fleet, not one that **coordinates** it. Two limits follow: a hosted ingress (service 8)
must sit in front of gateways that stay directly reachable, or it is a dependency; and a fleet without the trust
service runs only as long as its certificates' lifetimes — so the trust service is the one dependency, bounded by those
lifetimes; with customer-held keys (§4) the customer can issue without the platform.

The library already has this shape in one place: a governed group's membership follows an *evaporating intent* an
operator publishes, each candidate decides for itself, and "if the operator vanishes, the cluster keeps running on the
last intent and self-heals" ([tuning and scaling](../operate/tuning-and-scaling.md);
[governed membership](../features/governed-membership.md)). A platform service would be one more party publishing
such intents and offering such artifacts, never the party that decides.

It follows that whatever aggregates *across* nodes lives in the platform, not in the library. The library's own rule
for its dashboard is that a panel needing a server-side process polling every node gets a new route on a node instead
([adopter-surface](../plans/adopter-surface.md) D16, D28; the [Ops Console](../features/ops-console.md) has no server
and no proxy); fleet and datacenter observability "belongs to the operator's stack"
([deployment-framing](../wiki/domain/strategy/deployment-framing.md)). A platform would be such a stack, outside the
library.

## 2 · The services

| # | Service | What it adds | What exists today | The stated gap |
|---|---|---|---|---|
| 1 | **Identity and trust** | A managed fleet CA with its key in an HSM or KMS, off every node; certificate issuance and rotation; OIDC wiring; consent enrolment; revocation as a service | CA admission on the mesh ([mesh mTLS](../features/mesh-mtls.md); peer admission is the CA, never `cluster_name`); off-node issuance (`mycelium tls ca`, `mycelium tls issue`; the guarantee [`id.ca_key_off_node`](../reference/guarantee-catalogue.md#id.ca_key_off_node), which the `secure-single-domain` profile requires, `src/agent/guarantee.rs`); CA succession by a pre-committed successor, in part (`mycelium tls commit`, `ca-commit.pem`, `src/main.rs`; [identity-and-lifecycle](../plans/identity-and-lifecycle.md) I2); [client certificates](../features/client-certificates.md); [consent certificates](../features/consent-certificates.md) under the registered PEN 67762 ([OID arcs](../reference/oid-arcs.md)); [OIDC at the gateway](../features/gateway-sso.md), token exchange included; [revocation authority](revocation-authority.md) | [Recovery from a compromised fleet CA key](../operations/what-is-proven.md#recovery-from-compromised-fleet-ca-key) — not built; the secure posture keeps the key off-node but recovers by re-issue only |
| 2 | **Fleet provisioning** | A Kubernetes operator or Helm chart, Terraform modules, an edge installer; placement, configuration distribution, scaling the **host** count | Release binaries and the image, each with attested build provenance whose Sigstore bundles verify offline ([installation](../guide/installation.md#the-published-node); [binary provenance](../operations/what-is-proven.md#binary-provenance), SO3); reference scaffolding in `deploy/kubernetes/` and `deploy/terraform/`, a demonstration profile with no PVCs, TLS or gateway auth, and **no Helm chart by decision** ([deployment](../operations/deployment.md#cloud--kubernetes--bare-metal)); [unit files](../features/unit-files-and-wire-check.md); capability installation inside the fleet by [stems](../features/stem.md) from a [signed catalogue](../features/signed-catalogue.md); membership bands governed by intent ([elastic sizing](../plans/elastic-sizing-intent-governed.md), shipped) | The library sizes *membership* among the nodes that exist; adding or removing hosts is the operator's orchestrator today, by design |
| 3 | **Artifact catalogue and registry** | A hosted store for signed WebAssembly components: provenance, withdrawal, expiry, mirroring to the edge | The signed catalogue (`mycelium-wasm-host/src/catalog.rs`); the artifact library over `s3://` and `gs://` (`ObjectStoreFetcher`, `mycelium-wasm-host/src/object_store_source.rs`) — "there is no registry server" ([artifacts](../operations/artifacts.md)); [the catalogue claim](../operations/what-is-proven.md#signed-catalogue-line-reaches-second-node) | [A withdrawn or superseded catalogue line is refused](../operations/what-is-proven.md#catalogue-line-cannot-be-replayed) — not built: a line's signature covers no sequence or expiry, so a hosted store would not close it alone (critique plan CR7 would); the object-store adapter has met [no real bucket, and GCS no emulator](../operations/what-is-proven.md#models-pulled-from-s3-gcs) (S4) |
| 4 | **Policy and authority management** | Authoring, review, versioning and distribution of rules and mandates; `wire-check` and `mycelium test --faults policy-diff` as a pre-deploy CI service | [Mandates](../features/mandates.md); [declared authority](../features/declared-authority.md) and `[[rule]]`s; `mycelium wire-check` ([unit files and wire-check](../features/unit-files-and-wire-check.md)); the fault classes, `policy-diff` among them (`src/faults.rs`; [diagnosing](../operate/diagnosing.md); [test-faults](../features/test-faults.md)) | — (the pieces run today from an operator's CI; the service would be packaging) |
| 5 | **Durable state operations** | Managed persistence volumes, snapshots shipped to object storage, backup and restore, disaster recovery | [Persistence](../features/persistence.md): a WAL and a periodic snapshot, golden fixtures replayed in CI (`tests/fixtures/persistence/`); the two supported backups and the restore set ([deployment § Backup & restore](../operations/deployment.md#backup--restore)). The object-store adapter carries **artifacts**, not snapshots: nothing ships a snapshot anywhere today | The backup procedures are not exercised by CI (the same section says so); [disaster recovery of an electorate that lost its majority](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority) — not built; the adjacent hazard, a member restarted over an empty or older store, is at most warned (an empty store) or caught only if a peer's copy of its own record arrives first, otherwise not detected (an older one), and nothing refuses the start; planned as [RG1](../plans/runtime-gaps-2026-12-09.md#rg1), a design row first |
| 6 | **Observability and diagnostics** | Metrics and trace collection, a fleet map, SIEM export; answers to *why is this waiting, who owns it, which guarantee applies* | Prometheus `/metrics` and `/stats` ([metrics and tracing](../features/metrics-and-tracing.md); [metrics reference](../operations/metrics.md)); [span export](../features/span-export.md); [diagnosing](../operate/diagnosing.md) (`mycelium doctor`, `/gateway/diagnose`); the [guarantee report](../features/guarantee-report.md); the [Ops Console](../features/ops-console.md), a static page with no server; export to a SIEM or WORM store through an `AuditSink` a program wires ([audit](../operations/audit.md) §4) | SIEM export from configuration is [security-operations](../plans/security-operations.md) **SO1**, planned for the wave 2 MINOR, not built |
| 7 | **Evidence and audit** | An evidence-journal archive with retention; an external anchor for the audit chain; compliance export | The [evidence journal](../features/evidence-journal.md); the signed, hash-linked [audit trail](../features/audit-trail.md) (`src/agent/audit.rs`, with an `AuditSink` mirror); checkpoint, export and prune ([audit](../operations/audit.md) §4, §5) | [A truncated audit chain is detected](../operations/what-is-proven.md#audit-chain-truncation-is-detected) — not built: no signed head, no external anchor. An archive outside the fleet is where such an anchor would live; the library would still need the signed head to verify against it |
| 8 | **Managed gateway and edge** | Hosted ingress, API keys, rate limits, tenant isolation at the edge | The [HTTP gateway](../features/http-gateway.md) with token tables and scopes; [OIDC](../features/gateway-sso.md); [gateway TLS](../features/gateway-tls.md); the [MCP](../features/mcp-tools.md) and [A2A](../features/a2a.md) doors | — (no row; an ingress in front of a node's own gateway is deployment) |
| 9 | **Upgrade orchestration** | Rolling upgrades that follow each release's upgrade order and compatibility window; canaries; rollback | The mixed-version contract and its procedure ([deployment § Rolling upgrades](../operations/deployment.md#rolling-upgrades)): node by node between releases of one wire version, the fleet stopped for another (`WIRE_VERSION` in `mycelium-core/src/framing.rs`), gated by the pinned frames; each release's upgrade notes ([deprecations](../guide/deprecations.md)). "Rolling a fleet is your orchestrator's job" | [RG3](../plans/runtime-gaps-2026-12-09.md#rg3)'s fault matrix includes a rolling upgrade, which would be this service's first test; *do not downgrade a node mid-slot* stands, so rollback is not free |
| 10 | **Federation directory** | Discovery and brokering of exported services between independently admitted meshes | [Federation](../operate/federation-in-operation.md): bilateral, a filtered catalogue per partner, trust not transitive, never joining the transports ([federated domains ADR](federated-domains.md)) | — (no row; partners are stood up pair by pair today) |
| 11 | **Developer surface** | A hosted development fleet, templates, a local runner, a console | The SDKs (`mycelium-py`, `mycelium-ts`); the CLI and the [published node](../features/published-node.md); [`mycelium init`](../features/init.md); the [pilot kit](../operations/pilot-kit/README.md); the [Ops Console](../features/ops-console.md) | [Wave 2, the developer surface](../plans/identity-and-lifecycle.md#wave-2--the-developer-surface-one-minor): N3 and N5 released in v2.41.0, the other rows open (N7 and N4's identity half wait on I7) |

Two of these are mostly packaging of what ships (4, 8). Three would close, or help close, a line on
[`what-is-proven.md`](../operations/what-is-proven.md) only together with a library change (1, 3, 7): a hosted service
cannot make a signature cover what it does not cover.

## 3 · Optional, and strategic — not gaps

- **An application-runtime layer** — durable workflows and an entity's ownership lifecycle (where an entity lives,
  how it moves when its node dies, how it sleeps and wakes). This is the open question the runtime-gaps plan records in
  [§0.1](../plans/runtime-gaps-2026-12-09.md#01--considered-and-left-out), for the maintainer, not as a row. It is the one choice in this note that would change what Mycelium *is*;
  every other service here leaves the library as it is.
- **Model serving by integration.** The library already routes to models: a stem's `[[serve]]` section registers a
  model it hosts as a prompt skill backed by an OpenAI-compatible endpoint ([model serving](../features/model-serving.md)),
  and `mycelium-reason`'s router decides each candidate under policy ([inference routing](../features/inference-routing.md)).
  What a platform would add is operating the model servers themselves (vLLM or similar, and the accelerators under
  them) behind that door. Not built, and not the library's to build.

## 4 · Where it is delicate

- **The trust service concentrates authority.** Whoever holds the fleet CA key can issue a certificate that outranks
  any node's key ([the row](../operations/what-is-proven.md#recovery-from-compromised-fleet-ca-key)). Every node has
  promised in advance to admit whatever chains to the CA it trusts, so whoever holds the key can use that promise to
  place any identity in the fleet; no node can refuse it at the time. So the platform should offer
  **customer-held keys** (the customer's HSM or KMS, the platform only requesting signatures), and say plainly, per
  deployment, who can impose what on whom. In Promise Theory terms, a platform that holds the key offers only a
  promise to issue what the customer's policy allows, and **nothing but its own conduct keeps that promise**; with
  customer-held keys the platform can only ask, and the customer's signer keeps or refuses each issuance. The library
  does not change this; [sovereignty](../sovereignty.md) is the argument for why it matters.
- **Multi-tenancy.** Fleets isolate each other cryptographically: separate CAs, separate admission, federation only
  as a granted edge. The risk is the **platform's own data plane** — collected logs and metrics, the evidence
  archives, the console's sessions — where tenants' records sit side by side under one operator. That isolation is
  the platform's claim to make and test, not the library's.
- **The federation directory must not become a trust broker.** Federation's trust is bilateral and not transitive; a
  directory that lists partners is discovery, and a directory that vouches for them would be the transitive trust the
  federation ADR refuses.
- **Positioning.** A platform would be a **separately named distribution around the library**, so the library's
  description stays true and `scripts/check-positioning.sh` keeps guarding it. The library's front doors would not
  describe it; it would describe itself, and link to the library.
- **Out of scope:** licensing and commercial terms.

## 5 · An order, if it were built

Identity and trust → Kubernetes provisioning → observability, with evidence beside it → the catalogue registry →
backup and DR (after [RG1](../plans/runtime-gaps-2026-12-09.md#rg1)) → upgrade orchestration → a console. The first three would already
make a credible managed offering: a fleet whose CA key is off every node, which installs and comes back the same way
every time, and whose operators can see it and keep its records. This is an order of dependencies, not a schedule.
