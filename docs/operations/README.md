# Operations

**A fleet that grows the capabilities it lacks, under rules it can show it kept.**

Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.
These are the DevOps-facing runbooks for deploying and operating such a cluster. The
developer-side counterpart is the [page on errors, tests and habits](../develop/building-on-it.md); the
vocabulary is in [00 · Concepts](../guide/00-concepts.md); what the project can prove today, and
what it cannot yet, is [what-is-proven.md](what-is-proven.md).

## Operator journey

1. Choose your [integration mode](../guide/installation.md) and follow [deployment](deployment.md).
2. Complete [the checklist before go-live](../operate/before-go-live.md), including trust and persistence.
3. [Observe the fleet](../operate/watching-the-fleet.md) and establish a baseline before changing it.
4. [Diagnose faults](../operate/diagnosing.md), then use the [recovery procedure](deployment.md#backup--restore).
5. Compare your acceptance results with [what is proven](what-is-proven.md); hand over using the [engagement kit](engagement-kit.md).

For a mechanism-level explanation or example, use the [capability map](../capabilities.md).

**Learn the newer surfaces:** [seven developer tutorials](../guide/tutorials/README.md) — stem fleets,
declarations, shadow acceptance, authority boundaries, replay, and declared versus observed.

## Start here

- **Deploying?** → [deployment.md](deployment.md), then run the
  [before go-live](../operate/before-go-live.md), the checklist (the north star).
- **Watching a live cluster?** → [watching the fleet](../operate/watching-the-fleet.md) (endpoints, `/stats`,
  scraping) + [metrics.md](metrics.md) (every emitted metric, what to alert on).
- **Something's wrong?** → [diagnosing](../operate/diagnosing.md) — localize / explain / diagnose a
  coordinator-free fleet.
- **Need to prove what happened?** → [audit.md](audit.md) — the tamper-evident trail,
  revocation transparency proofs, and proving a guardrail stopped an agent.
- **Proving what this node enforces?** → [ask the node](../operate/before-go-live.md#ask-the-node) — the
  startup report (`GET /gateway/guarantees`), the `secure-single-domain` profile that refuses to start
  on an unmet guarantee, the generated [guarantee catalogue](../reference/guarantee-catalogue.md) and
  [rule catalogue](../reference/rule-catalogue.md), and `mycelium explain` over a decision trace
  ([diagnosing](../operate/diagnosing.md) § replay bundles).

| Doc | What it covers |
|---|---|
| [what-is-proven.md](what-is-proven.md) | **the dated line** — proven in CI on every merge · demonstrated with the bound stated · not yet shown and what would show it; refreshed at every release |
| [before go-live](../operate/before-go-live.md) | **the go-live checklist** — one pre-flight tying the topic docs below into a single sweep (security · persistence · sizing · observability · supply chain · companions) |
| [customer-pilot.md](customer-pilot.md) | **first customer-led project** — scoping, de-risking, and treating the pilot as the external validation the internal audit loop can't self-supply |
| [pilot-kit/](pilot-kit/README.md) | **the pilot kit** — the pilot's first day as a walk CI runs: the two-domain scaffold, `doctor` on every node, the fault classes against its declaration, and a report built from their output alone, one section per exercised guarantee |
| [engagement-kit.md](engagement-kit.md) | **the consultancy kit** — one bounded customer integration end to end: qualification, pre-site and integration workbooks, the pinned pack, the acceptance script, handover, closeout; three roles named; its own acceptance test |
| [deployment.md](deployment.md) | the library-embed model, ports, seeds, TLS/auto-CA, containers, restart behaviour, stopping a node (SIGTERM, the grace period, a second signal) |
| [capability lifecycle](../operate/capability-lifecycle.md) | **the two ways a capability arrives** — directly deployed or installed by a host from the catalogue — as one workflow: declare (unit files) · check (`mycelium wire-check`) · deploy · publish · watch · read back what actually bound |
| [watching the fleet](../operate/watching-the-fleet.md) | the public endpoints (`/health` `/ready` `/stats` `/metrics`), reading the tripwire counters, **viewing AgentFacts**, Prometheus, dashboards |
| [metrics.md](metrics.md) | **the metrics reference** — every emitted Prometheus series (gossip · emergent · governor · artifact · guardrails · reason), by family, with what to watch for |
| [diagnosing](../operate/diagnosing.md) | **diagnosing a coordinator-free fleet** — localize/explain/diagnose, one runbook entry per emergent pathology, Prometheus alert recipes |
| [tuning and scaling](../operate/tuning-and-scaling.md) | elastic membership + capacity via `/gateway/govern`; **seeing scaling** live; live tuning |
| [artifacts.md](artifacts.md) | the cluster-wide **artifact catalogue** — where it lives, registering, authoring + publishing a deployable |
| [companions.md](companions.md) | **operating the companions** (tuple-space · blackboard · wiki) — durability/WAL, capability-ring failover, the wiki's node-independent store, teardown invariants |
| [stability and control](../operate/stability-and-control.md) | **admission at the companions' queues** — the tuple space's watermark and `admission()` counts, the blackboard's `high_watermark`, what a rising `rejected` means, what these bounds are not |
| [stability and control](../operate/stability-and-control.md) | **the shadow-mode rollout** (v3 item 4 §7) — `Legacy` → `Observe` → `EnforceLocal` → `EnforceAllocated`, what each step changes per governor, the tripwires to watch before stepping up, rollback |
| [../reference/configuration.md](../reference/configuration.md) | **who owns each configuration field** — every `GossipConfig` field: the component that reads it, the feature that enforces it, where a bad value is refused (and where it is silently accepted), whether a change needs a restart, its default and env var |
| [tuning and scaling](../operate/tuning-and-scaling.md) | the full config reference + env-var precedence, auto-derivation, hard invariants, per-size scaling profiles, RPC-heavy-pair pinning, performance baselines |
| [rbac.md](rbac.md) | signed role claims, capability authz, OAuth2 gateway ACLs |
| [sso.md](sso.md) | generic-OIDC SSO at the gateway |
| [gateway-tls.md](gateway-tls.md) | native HTTPS for the gateway (so tokens aren't cleartext) |
| [confined-fleet.md](confined-fleet.md) | **running untrusted agents as a confined fleet** (Boundary H7) — separate pods, the NetworkPolicy, the node settings, the reader policy, the confinement report and its `unmet()` list; the manifests in `deploy/confined-fleet/` |
| [federation.md](../operate/federation-in-operation.md) | **connecting two independently admitted meshes** (v3 item 2) — the invariant that federation never joins the transports, standing a partner up, overlapping key rotation, revoking *both* halves, and why some federated answers are `DeliveryUnknown` rather than failures |
| [shared-responsibility-matrix.md](shared-responsibility-matrix.md) | SOC 2 control map — what Mycelium provides vs. what you own (adopter/auditor evidence) |
| [data-erasure.md](data-erasure.md) | GDPR right-to-erasure via crypto-shredding (`SubjectKeyRegistry`) |
| [audit.md](audit.md) | the tamper-evident, hash-chained audit trail |
| [cert-rotation.md](cert-rotation.md) | hot Ed25519 identity/cert rotation with no disruption |
| [crown-jewel.md](crown-jewel.md) | data-at-rest cipher hook + egress allowlist + threat model |

Start with [deployment.md](deployment.md), then [watching the fleet](../operate/watching-the-fleet.md). Before a
production go-live, run [the checklist before go-live](../operate/before-go-live.md); for a first
customer engagement, add [customer-pilot.md](customer-pilot.md).
