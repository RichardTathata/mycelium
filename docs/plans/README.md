# `docs/plans/` — index

The front door for this directory. A plan here is one of three kinds: a **shipped
execution record** (what was built and *why* — kept as institutional memory, not a
to-do), a **design sketch** (rationale, possibly superseded by a build plan), or a
**research-track** item — plus one **recurring register**, reviewed monthly. A `✅` status header in the file is authoritative; this
index just routes you to the right one.

**Canonical homes elsewhere:** per-milestone *design* lives in
[`ROADMAP.md`](../../ROADMAP.md); architecture invariants in
[`CLAUDE.md`](../../CLAUDE.md); cross-cutting design decisions in
[`docs/design/`](../design/). These plans are strategy/sequencing + execution
record, not duplicates of those.

> **As of 2026-07-04, every engineering plan is shipped.** v2.0's acceptance gate is met —
> all 16 milestones (M1–M16) ([`v2.0.md`](v2.0.md)) — and both former *proposed* plans have
> since shipped: **Legible Emergence** (complete, phases 0–5, 2026-07-03) and
> **mycelium-wiki** (complete, build phases 1–5 + gateway/SDKs + access broker, 2026-07-04;
> the only remaining slice is the *additive* disconnected KV-native variant). The one open
> non-engineering item is a **research experiment** (three-arm work distribution, for Paper 1).
>
> **v3.0 — the contracts axis (adopted 2026-09-05; **delivered** v2.5.0 → v2.12.0, rev 1.15):** [`v3-contracts-axis.md`](v3-contracts-axis.md) —
> eight items (typed contracts · federated domains · knowledge layer · adaptive stability · scoped mandates ·
> deterministic replay · gateway caller identity · threat model), plus the authorisation seam and the commitment
> companion, with one dependency graph, phase gates, and a decision register of every departure from the external
> review's six plans, which are vendored unmodified under [`external/`](external/).
>
> **Shipped in two releases.** **v2.8.0** (2026-09-18) carried the axis itself — all eight items, the largest MINOR
> since 2.0 and entirely additive. **v2.9.0** (2026-09-19) carried the *evidence* that it holds: a whole node
> replaying deterministically, and a runnable decisive demonstration per item, two of which found real defects.
> Since then §12's delivery surfaces have landed — the seven how-to guide chapters (18–24), the axis vocabulary,
> the [federation runbook](../operate/federation-in-operation.md), and the contracts-axis metrics — and **§12 and item 2's
> row 11 both closed on 2026-09-23** (the SDK receipt narrative, two wiki pages, federation's SDK verbs and a
> third domain). **The plan's §10 is the state of play**: four things remain and none is blocked on unwritten
> code — V1's offline nightly runner, AE4's four joint AWS/GCP runs, two open design questions, and §13's
> recorded questions, which belong to the next epoch.
>
> **Still open:** the deck and philosophy passes, the companion onboarding checklist, the **Phase-C adversarial
> self-audit** over items 1 + 2 + 7, and the private RA/AE slices (a separate repository — see §8).
>
> **Proposition alignment (proposed, 2026-09-28):** [`proposition-alignment.md`](proposition-alignment.md) — the
> story is told in four sentences, its limits in six places, its start on three funnels; a review found a stale GitHub
> description, two dead SDK links and a crate doc that says *two primitives*. One canonical sentence in
> `docs/positioning.md` quoted verbatim and gated by a script in `make check`; one deck title with authority and
> evidence leading the buyer story; one dated proof page (`what-is-proven.md`); one five-step path on every funnel.
> **Executed the same day** (P1–P5, PR #434): the script red on seventeen doors and paths, then green.
>
> **Design-time tooling (delivered in v2.17.0, 2026-09-30, and v2.18.0, 2026-10-01):**
> [`design-time-tooling.md`](design-time-tooling.md) — the unit file (requirements, groups, lanes, authority
> vocabulary, `[hosts]`, `[[presence]]`, `[[activation]]` and `[[serve]]` beside `[[capability]]`; every field in
> [`docs/reference/unit-file.md`](../reference/unit-file.md)) and an offline `mycelium wire-check` that applies the
> mesh's own match rule to a directory of units before deployment, with JSON output pinned by
> `docs/reference/declaration.schema.json`. Shipped beside them: the artifact tool `mycelium-artifact
> publish|list|verify|accept` and the gateway door `POST /gateway/artifacts/publish`; ranged pulls staged to disk and the
> `object_store` adapter (S3 in CI); the stem node `mycelium-stem`, which declares and provisions from its unit file;
> fuel by publisher and *proposed → shadow lane → reviewer accepts* for agent-authored entries; declared activation and
> model serving (v2.18.0); the examples' declaration directories, and the artifact-shaped co-op demos run both ways —
> as code and as stems — in CI (`make test-stem-examples`); and an SDK agent's unit file through
> `POST /gateway/units/declare` (Q2). The runbook is [`capability-lifecycle.md`](../operate/capability-lifecycle.md).
> **Still open:** S4, real-bucket evidence (the GCS path has run against no bucket; no emulator takes the crate's
> upload); Q4, widening the component world (recorded, not decided); Q5's cross-language golden vectors. It says
> *would bind*, never *is bound*. **The design-time half of the composition theme** — §13 of the axis plan is the
> runtime half (the records); this is the vocabulary they are written in.
>
> **Post-360 hardening (adopted 2026-10-10; R0 and wave 1 — G, P3, C, D, P1, A with C1/C2, B, P2 without migration — in v2.32.0, #595–#602; wave 2 — Φ, P2's migration, P5, J, H, E, F, Q, I — in v2.33.0, #604–#616; F2, S, T in v2.34.0, #622–#624; K–P with E's and Q's follow-ups in v2.35.0, #631–#638; R, K2, L's and M's egress proxy and M's re-probe follow-up in v2.36.0, #641–#651):** [`post-360-hardening.md`](post-360-hardening.md) —
> the batch after the 2026-10-09 360 review's must-do fixes (#582–#592): release 2.32.0, the external review's items
> (refuse an exposed unauthenticated gateway, a consensus electorate as a governed group, `deny(unsafe_code)` in core,
> the `http.rs` split), and rows A–J (locks and leases, resource bounds, companion WALs, WASM limits, the gateway
> remainder, a wire-and-crypto MINOR, SDKs, companions, the private repo, hygiene). It records one decision that
> shapes several rows: **consensus is a Layer III protocol, never a service** — no deployment may make a named node
> set the place agreement happens; leadership is leased by default and acceptor state decays.
> **Delivered in v2.33.0 (2026-10-13):** Φ, P2's migration, P5, J, H, E, F (with its one-release window; #587 opened
> none to close), Q, and the private row I. **Delivered in v2.34.0 (2026-10-16):** F2 (the unsigned-frame refusal
> unconditional, #624), S (identity proofs on by default, #623), T (the CA-key warning, #622), and three §3.6
> follow-ups (#627–#629). **Delivered in v2.35.0 (2026-10-17):** K (policy over history, #638), L (credentials at
> egress, #637), M (activation commands confined, partly, #636), N (#633), O (`strands-session-mycelium` 0.1.0, #634),
> P (#635), E's envelope nonce cache and Q's handshake refusal. The private re-pin to v2.35.0 is done (private #32,
> `5e807a2`: `rustls` 0.23.46, and the Cedar adapter passes row K's five history cases). **Delivered in v2.36.0
> (2026-10-19):** R (inference routing as policy, #643 — §5's question decided a row), K2 (history limits across the
> fleet, #642, #648, #651), L's activation-command half and M's hosts and live allow-list (the activation egress
> proxy, #644, #646), M's re-probe follow-up (#641), and two old defects fixed on the way (#647, #650). **Next:** the
> feature pages ([`feature-pages.md`](feature-pages.md)), the rows' *not built* lists (§3.6), and the private re-pin
> for R's and K2's Cedar cases.
>
> **Realignment repairs (adopted 2026-10-04; delivered — piece 1 in v2.23.0, #518–#524; pieces 2 and 4 with R7 in v2.24.0, #526–#532; the private exporter, piece 3, on the same pin; R8 and R9 in v2.25.0, #534–#535 — every row closed; S5's and A3's unbuilt halves found by doc-coverage run 20 and delivered in v2.26.0, #542–#543):** [`realignment-repairs.md`](realignment-repairs.md) —
> an external review's twelve findings, each verified by `file:line` and six re-run as probes (eleven hold; F01 is
> narrower, F02 and F03 are wider than reported), and the four pieces that repair them without blocking one another:
> the security/durability patch `v2.23.0` (the journal truncates its torn tail and owns its file; the WAL's startup
> repair pinned and its failure a refusal; one egress-gated client builder with no redirects; the gate parsing the
> URL the way the client does), the SDK release (TypeScript lossless on 64-bit values with the wire **unchanged**,
> the shapes matched to the gateway, `sseStream` with a lifetime, the live suite in CI, an incomplete LangGraph
> checkpoint raising), the private exporter plan, and architecture decided small ("no control plane" kept and
> defined, the config split deferred, strict eligibility from source-established coverage). Twelve decisions in §4.
>
> **Zero gaps (delivered 2026-10-03, v2.22.0 — #507–#512):** [`zero-gaps.md`](zero-gaps.md) — the nine code-shaped gaps the repository
> recorded after the guarantees plan closed (five on `what-is-proven.md`, two `~` cells on the doc-coverage matrix,
> two from the publication lint of the same day), each with its seam named by `file:line`, a decision, and an
> increment with a test seen failing first: an object-store stem source (D1), `[[serve]].api_key_env` resolved at
> start and refused by name (D2), a ranged fetch over the mesh for blobs past the frame cap (D3), `llm_agent`'s
> tools as components with a self-described schema (D4), an arbiter for ticks due at one paused instant so a live
> node replays decision for decision (D5), an effects refusal counter, the SDKs' `set()` receipt, a port, a gauge.
> Exit: the proof page lists no gap a commit can close.
>
> **Guarantees and the rule catalogue (I1–I7 delivered — I2/I3 in v2.19.0, I1's rule half and I4–I7 in v2.20.0, 2026-10-03):**
> [`guarantees-and-rule-catalogue.md`](guarantees-and-rule-catalogue.md) — one inventory, two readers. A
> **supported secure profile**: every guarantee the substrate can claim, resolved at start to *enforced · not
> configured · not in this build · not verifiable here*, and a node under a named profile refusing to start when one
> it requires cannot be met (the 360 review's top recommendation; F1, a token table the build could not enforce, was
> one instance). And a **rule catalogue with bounded decision tracing**, piloted on stem provisioning, that must
> change no decision it records. The inventory comes first because auditing a guarantee's row — its feature, its
> setting, its enforcement point, what checks it at start — is how the next F1 can be exposed. **It was:** I1's audit
> found three more settings a build could not enforce (v2.18.1), and I3's own acceptance test found that today's TLS
> init needs the fleet CA's private key on every node (§8). Shipped: the registry and the startup report
> (`guarantee_report()`, `GET /gateway/guarantees`, the log block at `start()`), and the profiles `dev` and
> `secure-single-domain`. Then: the rule catalogue (26 entries, generated and gated), the decision trace core, the stem-provisioning pilot, replay attachments and `mycelium explain`, and the governor and admission on the trace (I4–I7, v2.20.0). The plan's §8 found three more defects on the way — a failing activation probe recorded as a live install, a self-election draw outside the replay seam, and persisted state a node could not read being compacted over — and the TLS init that put the CA key on every node is fixed (`mycelium tls issue`). Then v2.20.0's refusals (the egress list reaching every client, a gateway that cannot come up failing `start()`, unreadable state refused) and v2.21.0: `secure-single-domain` rev 2 (`id.ca_key_off_node`, `persist.unreadable_refused`), the trace completed to the node binary's bundle with the recording-versus-replay comparison run, Q1–Q3 decided — **delivered**; what stays unshown is on `docs/operations/what-is-proven.md`.
>
> **v3.0 (proposed, 2026-07-05/06):** a pattern-landscape scan found the substrate covers the
> *coordination* pattern space natively or by composition ([`ROADMAP.md`](../../ROADMAP.md) → v3.0).
> **Two primary deliverables**, each substrate-native: [`mycelium-reason.md`](mycelium-reason.md) — the
> LLM-authoring DX companion — and [`mycelium-guardrails.md`](mycelium-guardrails.md) — structural,
> coordinator-free guardrails (per-receiver enforcement, no central chokepoint). Plus packaging
> candidates + one ANP adapter. (RAG / HITL / content guardrails are *use-case functions* — external
> services accessed through the mesh, the wiki precedent — not substrate work.)

---

## Shipped — execution records (the "what + why")

The reasoning behind decisions — including the **declined-with-reasoning** calls a
future contributor needs so they don't re-litigate a settled choice — lives here.

| Plan | Workstream / scope | PRs |
|---|---|---|
| [`soc2-audit-gap-closure.md`](soc2-audit-gap-closure.md) | ✅ **COMPLETE 2026-07-22.** The five pentest/SOC 2 gaps closed + the shared-responsibility matrix: WS-0 matrix · A gateway TLS · B rotate+revoke · C audit sink · D checkpointing · E identity auth (1a/1b/2/3) · F crypto-shred. Pure-library path; every matrix cell flipped. All CI-verified | — |
| [`v2.0.md`](v2.0.md) | The v2 master plan + acceptance scorecard (all 16 milestones) | — |
| [`v2-m1-mycelium-core.md`](v2-m1-mycelium-core.md) | WS-A M1 — workspace split → `mycelium-core` | — |
| [`v2-m2-consensus-feature.md`](v2-m2-consensus-feature.md) | WS-A M2 — `consensus` feature gate | — |
| [`v2-m3-core-handles.md`](v2-m3-core-handles.md) | WS-A M3 — core-handle pushdown | #8 |
| [`v2-wsb-scale-transport.md`](v2-wsb-scale-transport.md) | WS-B — M4/M5 SWIM, M11 codec + Merkle, wire v12 | #19/#21/#22 |
| [`v2-wsc-metabolism.md`](v2-wsc-metabolism.md) | WS-C — M8 auto-derivation, M9 hot-reload/tuning governor | #26/#27 |
| [`elastic-sizing-intent-governed.md`](elastic-sizing-intent-governed.md) | WS-C — `IntentReconciler` → `MembershipGovernor` → operator surface | — |
| [`v2-wsc-m7-m10.md`](v2-wsc-m7-m10.md) | WS-C — M7 distributed rate-limiting, M10 live timing reconfig (fence-free) | #105–#107 |
| [`v2-wsd-security.md`](v2-wsd-security.md) | WS-D — M6 capability authz + CT revocation log | #77–#82 |
| [`v2-wsf-schema-evolution.md`](v2-wsf-schema-evolution.md) | WS-F — registered declarative schema migrations | #83–#88 |
| [`v2-wsg-coordination.md`](v2-wsg-coordination.md) | WS-G — M13 keyed `take`, G2 exactly-once contract, G3 blackboard | #89–#100 |
| [`v2-wsg-g3-blackboard.md`](v2-wsg-g3-blackboard.md) | WS-G / G3 — the `mycelium-blackboard` companion crate (6 phases) | #95–#100 |
| [`mycelium-tuple-space.md`](mycelium-tuple-space.md) | The `mycelium-tuple-space` companion crate (5 phases) | — |
| [`v1x-completion.md`](v1x-completion.md) | v1.x Production Readiness Gap → done (RBAC/audit/crown-jewel/OIDC/cert-rotation), `v1.2.0` | #1 |
| [`docs-and-examples-alignment.md`](docs-and-examples-alignment.md) | The two-audience docs + coop example-suite alignment (7 workstreams) | — |
| [`example-suite.md`](example-suite.md) | The 11-demo Food-Rescue Co-op example suite | — |
| [`legible-emergence.md`](legible-emergence.md) | Diagnosable coordinator-free fleets (Detect→Localize→Explain→Intervene) — phases 0–5, incl. the operator surface. ✅ complete 2026-07-03 | — |
| [`mycelium-wiki.md`](mycelium-wiki.md) | The `mycelium-wiki` companion — group-scoped LLM-curated wiki (data plane · curator control plane · reconcile + change-driven lint · MCP + HTTP gateway + py/ts SDKs · access broker · worked example). ✅ phases 1–5 shipped 2026-07-03/04; audited Run 32. Remaining: the additive KV-native variant | — |
| [`council-substrate-hardening.md`](council-substrate-hardening.md) | **Phase 6** of the Transparency-Platform council-wiki substrate ([design record](../design/transparency-council-substrate.md)): closing the six toy-scale → council-scale gaps the 2026-08-15 step-back critique named — batch commits + batch gate · `cat-file --batch` read plane · pull-on-promote/push-per-round failover · contention measurement · the pluggable `PageFormat` entity codec. ⏳ **planned 2026-08-15, not started**; council-scale claims gated on P6.4's measured run | — |
| [`external-review-2026-10-31.md`](external-review-2026-10-31.md) | ✅ **Delivered — every row released.** The external code security review of 2026-10-31 (rev 0.9): R1–R4 in v2.39.0, R5–R9 in v2.40.0, each closed on evidence in §5. The review is vendored at [`external/2026-10-31-code-security-review.md`](external/2026-10-31-code-security-review.md). | #712–#714, #718–#722 |
| [`identity-and-lifecycle.md`](identity-and-lifecycle.md) (wave 1a) | ✅ **Wave 1a released in v2.40.0**, each row closed on evidence in §8: I0 `[authority]` (#733), I1 client certificates, signatures and client-held grants (#741–#745), I3 signed decisions and the RFC 8785 digest (#750, #754, #756), I5 OIDC token exchange (#757, #759, #760). Waves 1b and 2 are listed under *Proposed — not yet started*. | #733, #741–#745, #750, #754, #756, #757, #759, #760 |

## Design sketches (rationale)

| Doc | What it is |
|---|---|
| [`../design/platform-sketch.md`](../design/platform-sketch.md) | A hypothetical **platform distribution around the library** — eleven services, each a participant that promises to the fleet and never a dependency of its execution; what exists today, the stated gaps, where it is delicate. **A sketch, recorded 2026-12-09 at the maintainer's request: not a plan, no rows, no commitment**; the library's positioning is unchanged. |
| [`mycelium-blackboard.md`](mycelium-blackboard.md) | The blackboard *design rationale* (worked example, `rd`/`in` split, non-goals). ✅ Built — the phased build plan is [`v2-wsg-g3-blackboard.md`](v2-wsg-g3-blackboard.md). |

## Proposed — not yet started

[`runtime-gaps-2026-12-09.md`](runtime-gaps-2026-12-09.md) — **runtime gaps: a lost majority recovered, a footprint
measured, one application under failure** (**agreed 2026-12-09** by delegation, rev 0.1). From a comparative reading of
Akka's published capabilities page against `main` at `867130c0`; most of what it raised was already on
[`what-is-proven.md`](../operations/what-is-proven.md), and three items are new work. **RG1**, disaster recovery for an
electorate that lost its majority — an operator's signed forced genesis from the survivors' durable acceptor records,
the former members fenced, what may be lost stated in the record; a *design* row first, which also decides whether a
member restarted over an empty or older store is refused rather than warned (*not yet buildable*). **RG2**, per-node
resident memory, startup to ready and idle CPU, and the same under sustained load, on the published node with TLS,
persistence and evidence recording on, with a bench job against a stored baseline; no footprint claim until its numbers
exist (the hosted half — footprint, startup, idle, the bench job — *buildable*; the sustained-load half needs a machine, as V1 does). **RG3**, one application — order,
reservation, a steward's grant, an external fulfilment call, a projection, the evidence — across independent nodes under
a fault matrix, with no new mechanism (*buildable*). **RG4** (rev 0.2, 2026-12-15), LLM usage an operator can account
for: the provider's reported usage labelled as reported, counters on the serving node by skill, configured model and an
operator-stated billing class, per-caller attribution in the serving node's evidence record, no prices (*buildable*). **RG5** (rev 0.3, 2026-12-17,
the maintainer's decision), a later copy of a signal with more hops left than the copy first passed on: counted first,
then relayed once more from the counter's data; forwarding stays unconditional (step 1, the counter, *closed on evidence*, #1027; step 2 *buildable* once its reading is recorded). Platform programmes were considered and left out; durable workflows
and an entity's ownership lifecycle are an open question for the maintainer, not a row.

[`external-security-review-2026-12-17.md`](external-security-review-2026-12-17.md) — **the external security
architecture review of 2026-12-17: four rows, and six from SR4's audit, all closed on evidence and released in v2.44.0, SR5's refusal in v2.45.0** (rev 0.8, 2026-12-24; the maintainer asked for the rows on 2026-12-17 and decided SR1's and SR3's questions on 2026-12-18). The
review read v2.43.0's documentation only and reports no confirmed vulnerability; its other points are already tracked
(owner-signed records and §9 O16; `prov.enforcement` in both profiles). **SR1**, every gateway route closed unless
declared public: a default-closed layer deciding on the matched route, and route policy at registration, which gives
CR6 its route table (`deprecations.md` §233). **SR2**, a proptest that a URL the router resolves to one handler
gets one authorisation decision, however it is spelled, against the real router in process. **SR3**, the wasm host's
confinement reported by the node and required by the production profiles; its table of what a guest is granted, and
what is not pinned (§234). SR1 and SR3 were decided 2026-12-18 (`/mgmt` closed, `gw.extra_routes_auth`
an enforced guarantee in both secure profiles, SR1 before CR6; the ids `host.component_bounded`, `host.component_no_ambient`
and `host.install_signed` plus the two `stem.activation_*` ids required, a 60 s deadline cap, memory set in `[hosts]`). SR1 is *closed on evidence* (2026-12-18: #1038, #1039 and #1042, §233).
SR2 is *closed on evidence* (2026-12-19: a test, no behaviour change; it found no disagreement). SR3 is *closed on
evidence* (2026-12-19: #1044–#1047 and #1048; `secure-single-domain` rev 7 and `secure-multi-domain` rev 3 require the
five ids, §234). **SR4**, an audit of
capability installation against integrity, authenticity, namespace authorisation, confinement and lifecycle, is *closed
on evidence* (2026-12-19: a table over every install entry point and ten characterisation tests, no behaviour change).
Its gaps are six rows, decided 2026-12-19 (each as its row recommends) and **all six closed on evidence** (built SR9, SR10,
SR6, SR7, SR8, then SR5, the last, on 2026-12-20): **SR5**, a publisher bound by the node's operator to the
namespaces it may provide (`[hosts].publisher_namespaces`, `host.install_namespaced`; an unbound key counted in 2.44.0,
§240, and refused since #1060, released in v2.45.0, §243; built ahead of CR7, whose sequence it leaves to compare within one key); **SR6**, the shadow lane's KV state apart from the
incumbent's; **SR7**, a library provisioner's trust list changed after its first round (refused); **SR8**, one chooser that checks before it chooses, for `WasmHost::provision_for`, the operations guide and
the coop examples; **SR9**, substrate namespaces closed at eligibility; **SR10**, an installed tool registering only
into a vacant MCP name. The rest are CR7 items 1–4, D9 and CR4.

[`post-quantum.md`](post-quantum.md) — **post-quantum cryptography: hybrid key exchange now, crypto agility designed,
hybrid signatures blocked** (**agreed with the maintainer 2026-12-08**, rev 0.1; decisions D1–D9). Three rows from the
Rust ecosystem watch's W5: **PQ1**, hybrid `X25519MLKEM768` key exchange on the mesh, the gateway, the bulk fetch and
the federation edge, every config built on an explicit aws-lc-rs provider rather than the process default, classical
peers still accepted (built in the plan's first PR, #940; released in v2.42.0); **PQ1b**, the same for Mycelium's own reqwest clients, which run on
native-tls today (*buildable after a decision*: which roots); **PQ2**, crypto agility — algorithm-tagged signatures and keys,
wire v13, an ML-DSA-65 size budget, dual-accept upgrade, re-signing (*design*: ADR draft
[`../design/crypto-agility.md`](../design/crypto-agility.md)); **PQ3**, hybrid Ed25519 + ML-DSA-65 signatures
(*blocked* on composite certificate issuance in rcgen and the IETF LAMPS composite drafts; verification already exists
upstream and PQ1 keeps it out of the accepted set). **The claim:** after PQ1,
post-quantum *confidentiality in transit* for sessions that negotiate the hybrid group; identity, authority and
signatures stay classical until PQ3.

[`security-operations.md`](security-operations.md) — **security operations: SIEM export, SDK dependency audits, signed
release assets** (**agreed with the maintainer 2026-11-22**, rev 0.1; decisions D1–D12 taken as recommended). Three
rows answering a CISO-style security assessment: **SO1**, the audit chain exported to a SIEM — a JSON-lines file sink
attached from configuration that refills its gaps from the chain, a cursor on `/gateway/audit` carrying signatures,
and opt-in credentials on `/metrics` and `/stats` (`metrics:read`) — *planned for the wave 2 MINOR*; **SO2**, the npm
and PyPI dependencies audited in CI as the Rust ones are (not built); **SO3**, GitHub artifact attestations (Sigstore,
SLSA v1 provenance) on every release tarball, `SHA256SUMS` and image, each verified in the workflow before it is
attached or `latest` moves (built; first proven at the next tag). SO2 and SO3 need no MINOR and land before wave 1b's
tag; scheduled in [`identity-and-lifecycle.md` § 4](identity-and-lifecycle.md#4--sequence-and-release-shape).

[`external-critique-2026-11-12.md`](external-critique-2026-11-12.md) — **the third-party critique of 2026-11-12:
verification and the plan that answers it** (**agreed with the maintainer 2026-11-12**, rev 0.4 — rev 0.4, 2026-11-13, adds a second candidate shape for CR13's second step; rev 0.3: all sixteen decisions of its §5 answered as
recommended; rev 0.2 took #773's independent review). The critique is vendored unchanged at
[`external/2026-11-12-360-critique.md`](external/2026-11-12-360-critique.md) — the reviewer's summary and reply; the
full per-layer document has not been received. Every finding was read against `main` at `156ca329`, nothing built
or run: none is false, several are narrower or already stated limits, three are not confirmed (self-install is
opt-in in code; `TaskCtx` was not shown to cause the `too_many_arguments` allows; the upgrade notes do state the
conditions), and the counts hold. Its root cause is the
owner-signed rule ([wiki](../wiki/dev/owner-signed-records.md), #772), whose inventory the rows are grouped from.
Rows CR1–CR30 and two questions decided with no row (D4, D5) — CR24–CR29 added 2026-11-13: a component's slot names in the raw listing; the signal routes refusing the substrate's own kinds (CR25, delivered, #780); supervisor signals signed or scoped; the other library kinds on the signal streams; a sender and time bind on a signed consensus frame; a gateway door for a hosted capability outside the `tool` namespace (not buildable until designed). **The agreed order (D11):** CR1 delivered (#774, #777, #778; released in v2.41.0); inside wave 1b, CR2's first PR (the use marker; delivered, #786), CR13's counter (delivered, #782) and CR12 (delivered, #793); CR3–CR11 and the rest after
wave 1b, CR10 (a Stateright model) in parallel — built, released in v2.41.0 (`mycelium-model`, CI job `model`). CR30 (a carry asks where each acceptance was made): step 1 delivered, released in v2.41.0 (#787), behind a switch that is off by default. The rows: the KV read guard (delivered) and the log read doors; grant records (the use marker on a node-local durable record: a KV record alone cannot carry it), the audit
head and `cap/`·`req/`·`prov-shed` signed by their owners; one door function for authorization; catalogue version,
expiry and revocation with provenance before staging; the exclusive verbs refusing without an electorate, and a
model of the acceptor; `#[non_exhaustive]` on `GossipConfig`; then a counter, and by decision a refusal, of an inbound entry stamped beyond the
drift bound, and a per-record WAL checksum (an on-disk format change, against the pinned fixtures); structure last.

[`external-engineering-review-2026-11-26.md`](external-engineering-review-2026-11-26.md) — **the third-party
engineering review of 2026-11-26: verification and the plan that answers it** (**rev 0.4, 2026-11-30 — tier 1, tier 2 and
rounds 23–28's buckets W, T and K released in v2.41.0** (#839–#863); closures in the rows, promise by promise, since 2026-12-05 (ER33 only partly delivered: R10-06 not built); §9's low batch released in v2.42.0 (#898, #902); ER26 (#950) and tier 3 — ER34 and ER37 (#975, #976), ER35 (#969, #971), ER36 (#970), ER38 (#967, #968) — released in v2.43.0; open: ER19, D4's reproduction; rev 0.3,
2026-11-27, decisions taken by delegation: the maintainer delegated §5, thirteen decisions taken
where consistent with the architectural objectives and a Promise approach, D1 then open (decided 2026-12-15: not vendored); rev 0.2 took four corrections
from the design of its tier 1 and added row ER6-T; the triage and designs still to be read by the maintainer). Twenty-two rounds of testing by a third party, 127
tickets, each reproduced through a public door on `v2.40.0` and a checkout at `542df4ae`. Every ticket was read
against the code, the candidate-urgent ones again at `01bb75b2`, nothing built or run: none is refuted, six need
no action, and the priorities run high — this plan's triage is 11 urgent, 41 medium, 69 low (eight tickets
concern the private companions and are tracked there). The review is not vendored (D1, decided 2026-12-15); the verification notes are
at [`external/2026-11-26-engineering-review/verification/`](external/2026-11-26-engineering-review/verification/).
Rows ER1–ER38: tier 1 the mailbox key, a lengthened schedule period, a transient tuple space's effect ids, one
running build per capability, a replaced component that keeps serving, blackboard failover, keyed tuple outputs,
the live log cursor and a governed group's `gcap/`; tier 2 led by one mechanism behind four tickets — two
registrations of one name withdraw each other; tier 3 in batches.

[`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) — **the engineering review's urgent
rows, as built** (**rev 0.4, 2026-11-30 — built and merged; released in v2.41.0** (#839–#847; follow-ups #848, #855, #857),
ER5 PR 2 #871; closures in the rows, promise by promise, since 2026-12-05; rev 0.3, 2026-11-27, decisions taken by delegation, took the re-check of
ER3, ER6 and ER7, which amended ER6's design and refuted the tuple space's id fence). The implementation plan for ER1–ER9 of the plan above: for each row the code as it is at `01bb75b2`, the
entry points and the grep that found them, one recommended design with what was rejected, compatibility, the
invariants touched, the fail-first tests and the documents. Designed by reading at rev 0.3, then built. It
corrects the parent plan in three places (a schedule's phase change is not safe; ER4 needs no new lock; ER6
cannot retire by absence) and adds a row, ER6-T, the tuple space's failover twin. The two urgent rows of the
private companions are planned in the private repository.

[`feature-pages.md`](feature-pages.md) — **feature pages** (delivered, rev 0.14; agreed with the maintainer
2026-10-19; F1 delivered #654, F2 #655, F3 in five PRs #725–#737 (2026-11-07), F4's fifth rule and `/doc-coverage`
pass #724 and the pass run once, its findings closed (2026-11-08); F3 and F4 released in v2.40.0). One short page per feature: what it is, when to use it, the settings
that turn it on, its example, its guarantees and *not built* items, and links to the guide, runbook, design and
code. Kept true by a CI gate over a checked-in feature registry, a pass in `/doc-coverage`, and a fifth
verification-policy rule.

[`adopter-surface.md`](adopter-surface.md) — **the adopter surface** (agreed with the maintainer 2026-10-23, rev 0.20; X0, X1, X2 and X10 released in v2.37.0, X3–X9 and X11 in v2.38.0 — the first wave delivered; of the second (Y1–Y12), every row but Y9 released in v2.39.0 (2026-11-06), and Y9 paused by the maintainer until a cloud credential is held;
sequenced after feature-pages F2). From a comparison against Eve, the OpenAI Agents SDK, LangGraph, Mastra and
Temporal, checked against the code: twelve rows for what is missing — the node published as a binary and an image, `mycelium
doctor` and `init` (Rust and Python templates), a default-deny
**grant** beside the veto-based approval, one correlation id through the decision trace, evidence journal, receipts and
reason trace, an external side-effect contract in `mycelium-effects` (a reconciliation probe before any retry),
`mycelium test --faults` over an adopter's declaration, the adapter contract table, a per-unit `runtime` key, a
declaration watch loop, a closing documentation-and-examples pass through the existing gates and audits with a
first-hour tutorial that is the timing job in prose, and
selective recovery as the plan's exit (a parent hash carried through every record, declared effect classes, the
dependency closure read offline from node-local journals; D33's rule that compensation is a new promise, built), and a
second wave sketched to decided questions (a context selector, declared recurring work, an observing dashboard, span
export, the causal exposure policy, an Eve agent directory run unchanged as a pinned demonstration, and the multi-fleet weaknesses turned into rows — a
`secure-multi-domain` profile with a `fed.*` guarantee family, a two-domain scaffold, a scale run on a runner the
workflow provisions, the pilot kit; D14–D18, D24–D27). Its one claim, *one hour to a governed fleet*, is printed only as a CI job
measures it on a tagged release (§1.1, D19). What
the comparison proposed that already ships is tabled in its §1; a task lifecycle, a context selector, schedules and a
dashboard are deferred in §6 with the question each must answer first.

[`identity-and-lifecycle.md`](identity-and-lifecycle.md) — **identity and lifecycle, waves 1b and 2** (wave 1a delivered; see *Shipped*) (proposed 2026-10-31; **agreed
with the maintainer 2026-11-07**, rev 0.49 (rev 0.49, 2026-12-25: §9 O6's refusal of an unsigned grant decision (#1068, §259), released in v2.46.0; rev 0.48, 2026-12-24: §9 O6's first PR, the start fence lifted for a minted grant request (#1068, §249), released in v2.45.0; rev 0.47, 2026-12-22: §9 O16's step 1 *buildable* on the maintainer's decision of that day — a node's own genesis vote reads its own journal of explicit joins and leaves, and a signed copy at `sys/grp-consent/{node}/{group}` is published for other readers, superseding consent at `grp/{g}/{self}`; step 2 in design; rev 0.46, 2026-12-21: §9 O3 closed on evidence, #1063, §242; rev 0.45, 2026-12-20: §9 O5 closed on evidence, #1066, §241; both released in v2.44.0; rev 0.44, 2026-12-17: §9 O16–O18 added from the maintainer's decisions
of that day — O17 and O18 *buildable*, O16 in *design*: an electorate founded only on each member's own signed `grp/` entry, then every
roster reader verifying the others' (O16, `deprecations.md` §230 reserved); a cancel's answer bounded, a result marked
delivery-unknown past it (O17, §231); `PEER_WRITE_STALL_DEFAULT_MS` re-measured, floored at 60 s (O18, §232); rev 0.43, 2026-12-10: §9 O11's PR 2 — the reader under `flush` queues without awaiting a sync — closes §9 O11, and with exit 14's `flush` soak **row I4 closed**; rev 0.42, 2026-12-09: records v2.42.0 — the registered PEN 67762 (#919) and §9 O15 (#936, with #931) released; rev 0.41, 2026-12-08: §9 O15 closed on evidence; rev 0.40, 2026-12-07: §9 O15, a SWIM observer that measures itself late stretches its timeouts and holds a suspect whose frames still arrive (#868); rev 0.38, 2026-12-05: wave 1b in part released in v2.41.0, I7-S closed; rev 0.37: I7-S's PR 2; rev 0.36: the release gate narrowed; revs 0.23–0.35 in the plan's status line; rev 0.22: F1 of #781's review fixed, the built-in `llm.invoke` provider runs the provider check; rev 0.21: I4's PR 1b, the provider's admission — Q9 answered, a `call:` mandate fits only its own envelope; rev 0.20: I4's build opened — the split, the maintainer's Q1, Q2 and H1, the build's defaults, the maintainer's decisions on three differences the build raised, and PR 1a, the execution authority's half; rev 0.19: wave 1b's MINOR also carries the critique plan's CR2 first PR, CR13's counter and CR12; rev 0.18: row I2 written buildable, R1–R4 decided 2026-11-12, with #768's review; rev 0.17: row I4 written buildable, N1–N5 resolved, #766; rev 0.16: row I7 written from S-presence, the maintainer's decisions of 2026-11-12 recorded, P1–P7, buildable, #764); **wave 1a released in v2.40.0** — I0 (#733), I1 (#741–#745), I3 (#750, #754, #756), I5 (#757, #759, #760), each closed on evidence in §8 — and wave 1b's three spikes written (S-cancel #731, S-succeed #732, S-presence #729, #747); **wave 1b in part released in v2.41.0** — I4's PRs 1a–4 with §9 O10, O13 and O14, I2's PRs 1, 2a and 2b-1, I7's PRs 1, 2 and 3a, and I7-S closed (PRs 1 and 2); **row I4 released in v2.43.0** (§9 O11's PR 2, #948, and the soak under `flush`); **Next:** finish wave 1b — I2's PRs 2b-2 to 3 and I7's PR 3b — then wave 2; the two OIDs moved to the registered IANA PEN 67762, released in v2.42.0 with §9 O15 (`deprecations.md` §196; the sub-arc registry `docs/reference/oid-arcs.md`), so every build issues and reads both, and the retired documentation-PEN arcs are refused by name; reviewed five times — rev 0.1 against the decisions, rev 0.3 against the mechanisms, rev 0.4 and
rev 0.5 each against five premises, every premise failure in wave 1 or the developer identity; the fifth, on the merged
document in #715's thread, corrected thirteen stated facts in place). From a comparative reading of Orca and Eve against
`main` at `9cbd3b82`. Eight decisions D1–D8: every acting principal keyed by a certificate the fleet CA issues off-node,
services first, published under `sys/client-cert/` through a gateway door with the `mycelium-client://` scheme refused at
the handshake (D1); the envelope at v1 with the client's signature `cs` binding the call and a per-process `cn` under an
eviction-only floor (D1′); a cancellable call under a `call:` mandate the gateway holds, cancel as its revocation (D2);
a decision's actor is the principal whose key signed it, on a one-of-two-scope route (D3); CA succession by a
pre-committed successor (D4); a relay scope for carried decisions (D5); key-less principals lose action scopes, OIDC by
token exchange (D6); OS-presence consent graded on the record (D7); and **D8, the split**: wave 1a (I0 the authority
attached from configuration for this unit's rules, I1 client certificates for services, I3 signed decisions, I5 token
exchange) is built from the plan; wave 1b's rows (I4 cancellation, I2 succession, I7 the developer identity) are written
after three spikes — S-cancel, S-succeed, S-presence — whose code settles what the reviews could not. Wave 2 is the
developer surface (N3 `--format json` for `explain`, `declare` and `tls`, N5 the agent guide the binary serves, N4
`mycelium dev --isolate`, N1 `mycelium mcp`, N6 `mycelium watch`, N7 the Orca plugin); E1–E6 the examples and records,
with the Eve supervisor example and the Y6 re-pin.

[`boundary-h.md`](boundary-h.md) — **Boundary H, a colluding population of admitted members** (proposed
2026-09-24, rev 0.1, not adopted). It implements threat model revision 3's §5 Boundary H in four phases:
- prerequisites: issuer binding, signed mandate grants, and the knowledge layer's own deferred PRs;
- evidence counting;
- authority and history;
- a decisive demonstration shaped like the 2026 OpenAI–Hugging Face incident.

The SOC 2 audit-gap plan (previously here) shipped complete 2026-07-22 — see the execution-records table
above.

Prior proposed plans (Legible Emergence; mycelium-wiki) have shipped — see the execution-records
table above. The other open engineering slice is the **additive** disconnected KV-native wiki
variant (design record [`../design/wiki-concurrent-edit.md`](../design/wiki-concurrent-edit.md)),
started only if a no-external-store deployment needs it. Research-track work (Paper 1's three-arm
experiment) is tracked in [`docs/wiki/domain/publications.md`](../wiki/domain/publications.md).

## Recurring — reviewed monthly

[`rust-ecosystem-watch.md`](rust-ecosystem-watch.md) — **the Rust ecosystem watch** (started 2026-11-10): a register,
read once a month, of upstream Rust work Mycelium could inherit or offer — build provenance, the official MCP SDK,
telemetry correlated with the evidence, WASI 0.3, post-quantum TLS, async memory, build speed. Each row states where
Mycelium is (`file:line`), what adopting it buys and costs, and its state (`watch` · `spike` · `plan` · `adopted` ·
`declined`); a review log records every month, including the ones where nothing changed.

## Research track — in progress

| Doc | Status |
|---|---|
| [`three_arm_workdist.md`](three_arm_workdist.md) | ⏳ **In progress** — the three-arm work-distribution experiment Paper 1 §9.5 calls for. The harness code is built (`examples/three_arm_workdist.rs` + `three_arm_runner.sh` + `three_arm_plot.py`); the *run + analysis + write-up* is the pending research deliverable. The one genuinely-open plan in this directory. |

---

*Completed plans are kept, not deleted: a `COMPLETE` header graduates a plan from a
to-do into documentation — it earns its place by recording the reasoning. They are
not moved to an archive subdir because ~13 cross-links from ROADMAP/CLAUDE/the guide
point into this directory; the status headers + this index provide the legibility
without the link churn.*
