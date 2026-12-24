# Publication claim maintenance

[Publications](README.md) · [Research guide](research-guide.md)

This is a historical audit record, not current capability status. For current bounds use
[what is proven](../operations/what-is-proven.md).

## Overclaim ledger

Dated record of persuasion-surface claims found drifting from shipped reality — the calibration
signal for the `/publication-lint` skill (is it catching overclaims before humans do?).

Runs are numbered in one sequence that never restarts: each run is one more than the highest number above. The
four runs from 2026-09-26 to 2026-10-25 were first logged as runs 3–6, reusing numbers from July; they are
renumbered 17–20 here, and other records that cite them (`docs/analysis/ratings.md`, `docs/wiki/dev/history.md`)
keep the old numbers.

- 2026-07-11 (lint run 1): **`presentation.html:926` — unsourced perf number.** "~1 ms overhead"
  for the language-bridge HTTP gateway has no backing benchmark (`benches/` covers kv / scan_prefix
  / signal_fanout / capability_resolve, not gateway overhead). FLAGGED, not auto-edited (author's
  perf copy): either add a gateway-overhead bench or soften to "sub-millisecond / negligible next to
  LLM inference latency." Severity: Major.
  **RESOLVED 2026-07-13:** added `benches/gateway_overhead.rs` (gateway HTTP path vs. direct
  in-process call, + a `/health` pure-transport floor). Measured on loopback: `/health` **≈40 µs**,
  `POST /gateway/kv` **≈44 µs** vs. direct `kv().set` **≈0.36 µs**, `GET /gateway/kv` **≈42 µs** vs.
  direct `kv().get` **≈0.02 µs** — so the real per-call gateway overhead is **~40 µs (0.04 ms)**, i.e.
  the "~1 ms" placeholder was **~25× pessimistic** (an *undersell*, the safe direction). Slide updated
  to "~40 µs loopback overhead (bench-measured, `benches/gateway_overhead.rs`)". The number is now
  reproducible: `cargo bench --bench gateway_overhead --features gateway,test-util`. Caveat kept
  honest by the bench's own doc — loopback, single node, so it isolates the axum+serde+reqwest
  round-trip, which is exactly what a single-node "overhead" figure should mean.
- 2026-07-11 (lint run 1): fixed two version/terminology staleness (not overclaims):
  `presentation.html:1298` stale "wire v11" → v12; `:1210` non-canonical "Broadcast" scope →
  "Cluster" (the code/guide/wiki vocabulary is Cluster·Group·Individual).
- 2026-07-13 (lint run 2): **clean re: overclaim — no new finding.** Targeted the delta since run 1
  (this session's wiki section-CAS + `coordination-approaches.md`). Verified honest:
  the two Byzantine references in `paper1` are proper **CFT-not-BFT disclaimers** (§291, §367); the
  `presentation.html:1042` distributed-lock "two Critical bugs (no mutual exclusion; unreleasable)"
  is **self-audit framing of #164 as *found & fixed* with regression gates**, not a live defect; all
  `guarantee` uses are qualified (CAP/at-least-once), and every "platform / control-plane / cluster
  manager" hit is the *"Mycelium is **not** a platform"* contrast, not a self-description. **Avoided a
  bad auto-fix:** `paper1.md` §367/§373 pin `(wire version 10)` / `(wire version 11)` — these are
  **provenance-correct** (signing landed at v10, `hlc_seq` at v11, per `framing.rs`), *not* stale
  current-version claims; "fixing" to v12 would have been wrong. Two carried/notable, neither
  auto-edited:
    - **Carried (Major, still open):** `presentation.html:926` "~1 ms overhead" — still unsourced (no
      gateway-overhead bench in `benches/`); now reads "invisible next to LLM inference" (context
      added) but the bare number persists. Same recommendation as run 1: add a bench or drop the number.
    - **Minor (fixed 2026-07-13, at user request):** `presentation.html:1797` said "the
      concurrent-prose-merge problem dissolves into single-writer-curator + a **dumb store**" — which
      trailed shipped reality after the store gained **section-granular compare-and-swap** on
      2026-07-13 (the eventual-single curator alone had a lost-update window; the CAS is what makes it
      airtight). Updated to "a single-writer curator + *per-section compare-and-swap* on the store — the
      curator serialises edits, and the CAS keeps even a transient dual-curator (mid-failover) from
      losing one." Keeps the slide's "the hard problem dissolves" thrust while naming the real mechanism.
  §6 relative links in both decks + `philosophy.md` all resolve.
- 2026-07-13 (lint run 3): **clean — verified the newly-added persuasion content, not a fresh
  finding.** Diff-gated to the deck edits made since run 2 (the new "The CAP Choice" slide + its
  consistency spectrum + the `dumb store`→section-CAS fix). Verified against code: the slide's **CP
  row** (`consistent_set` / `distributed_lock` / `elect_leader`) is consensus-backed
  (`consensus_handle.rs`, routes through `cluster_propose`/`group_propose`); the **companions row**
  (tuple-space / blackboard / wiki) calls **no** consensus (ring-elected) — the classification is
  correct. Honest ceiling held: the slide says "safe, not linearizable", "blocks ≠ fails",
  "exactly-once *effect*" (not delivery), and "**CAP isn't bypassed**… paying in weaker consistency,
  not availability" — the CAP claim is stated as *relocated, not escaped*, matching
  `coordination-approaches.md` (§5 cross-artifact consistent). Noted-and-kept (defensible, not a
  finding): "a fencing token / CAS makes two writers **harmless**" — strong wording, but true in the
  no-lost-update sense the section-CAS guarantees (never-lose). **Carried (Major, still open):** the
  `presentation.html:926` "~1 ms" gateway number remains unsourced.
- 2026-07-14 (deck edit, not a lint run): fixed a stale internal count — `presentation.html` said the Food-Rescue Co-op was "eleven-demo" in the interop-slide footnote while its own "Fourteen demos" slide (and the wiki) say fourteen → corrected to `fourteen-demo`. Caught while adding the **Visual showcases** pointer (the four `*_viz` + conway, `:8090`–`:8094`) to the deck + `examples/README.md`. Staleness, not an overclaim.
- 2026-07-14 (lint run 4): **clean — verified the new Visual-showcases deck pointer.** Diff-gated to the one persuasion-surface change since run 3 (the showcase callout on the interop slide). Verified against the built examples: the ports cited (`:8090`–`:8094`) match what `conway`/`microgrid_viz`/`stigmergy_viz`/`redistribution_viz`/`llm_council_viz` actually bind; `llm_council_viz` is `EchoBackend`-only (zero key/Ollama refs) so "no LLM key" holds; no absolute/BFT/platform language introduced; the `examples/README.md` § Browser-showcases reference resolves. The eleven→fourteen count staleness was already caught+fixed in the same edit (`536f360`, logged above). No findings.
- 2026-07-14 (lint run 5): **`presentation.html:1047` — status overclaim (roadmap sold as active).**
  The 100-node scale card claimed *"true 100-node coverage runs nightly on self-hosted hardware."* But
  the self-hosted runner is **"queued until the runner is registered"** (`.github/workflows/scale-
  nightly.yml` header + `docs/wiki/dev/testing/scale-tests.md:43-45`), so the CI nightly does **not
  actually run** — the deck dropped the *awaiting-registration* caveat the wiki carries and presented
  wired infrastructure as active coverage. Survived lint runs 1–4 undetected. Severity: **Major**.
  **FIXED**: reworded to *"a nightly self-hosted scale workflow is wired for full 100-node coverage
  (`scale-nightly.yml`, awaiting runner registration)."* **Calibration (2nd hit of a class):** like
  the wire-`v11` staleness (run 1), the deck restated an internal-doc fact but **shed the internal
  doc's own hedge** — a status verb (`runs`/`gated`/`nightly`) asserted more than the wiki/workflow it
  derives from. **Sharpening folded into §1:** status claims must be reconciled not only against
  `ROADMAP`/`plans` milestones but against the *hedge in the source doc/workflow itself* — if the wiki
  says "queued until registered" and the deck says "runs", that gap is the finding. Cross-checked the
  customer-pitch's "100-node cluster formation … runs on every change" — **defensible, left as-is**:
  "✓ Demonstrated" is honest (`make test-scale` forms 100 nodes) and the "CI-gated with no retries"
  scenarios are the AFN/coop *smokes*, not the 100-node scale suite. Separately confirmed the decks'
  `/gateway/diagnose` + "no control plane to see the fleet" claims (`customer-pitch.html:330-341`,
  `presentation.html:1511`) are now *demonstrable* via the read-only Ops Console (`examples/ops_
  console.rs`) — consistent, no drift. Sole finding fixed; rest of the persuasion surface unchanged
  since run 4.
- 2026-07-14 (lint run 6): **clean — no persuasion-surface change since run 5, and the session's
  shipped work introduced no drift.** Diff-gated: no `docs/publications/` or `philosophy.md` commit
  since run 5. Verified the deltas that *could* have staled a deck claim: (a) the examples audit
  registered `diagnostics` — re-counted the coop suite (16 bins − 2 `*_viz` = **14 non-viz batch
  demos**), so `presentation.html`'s **"fourteen-demo"** is still exact (registration made an existing
  autobin explicit, adding no bin); (b) the deleted `mesh_demo` has **no** deck/paper reference; (c)
  the browser-showcase ports (`:8090`–`:8094`) are unchanged by the audit (the newly dark-themed
  *operator* demos `three_node_demo`/`llm_agent` are `:8080`/`:8100`, correctly *not* in the deck's
  pitch-showcase set); (d) the FAQ↔ch15 langgraph node-survival cross-linking is *consistent with* —
  and now better-demonstrated by — the papers'/philosophy's "no orchestrator" positioning, no
  overclaim. No findings.
- 2026-07-15 (lint run 7): **one Minor staleness — the deck's browser-showcase list fell behind the
  tree.** No `docs/publications/`/`philosophy.md` commit since run 6, but the session shipped a
  **new browser showcase**, `wiki_council_viz` (`:8095`, a live chat over a fleet of wiki-grounded
  specialists, no LLM key), and `presentation.html`'s "Want to watch it?" callout enumerated only
  `:8090`–`:8094` — a *pinned list that goes stale the moment the set grows* (the same class as the
  wiki examples-page by-category drift). Not an overclaim (the deck was accurate for what it listed);
  a **Minor undersell/staleness**. **Fixed**: appended `wiki_council_viz` to the callout. Re-verified
  `"fourteen-demo"` is untouched (the new showcase is a `mycelium-wiki` example, not a coop bin). No
  other drift.
- 2026-07-15 (lint run 8): **clean — deck kept current with the new capability, not caught stale.**
  `wiki_council_viz` gained a real on-mesh local LLM (Ollama served as the `llm/{model}` capability,
  phrased over the mesh; grounded-extraction fallback). The deck's showcase line was updated *in the
  same commit* from "no LLM key" to "each phrasing via a **local model served on the mesh** — Ollama,
  no cloud/key" — verified accurate against the code (`register`/`call_prompt_skill`), and **not an
  overclaim** (the LLM path genuinely works; the fallback is noted in README/examples). Pre-empted the
  "no LLM key" staleness that would otherwise have surfaced at the next lint.
- 2026-07-15 (lint run 9): **clean — deck showcase enumeration kept complete + accurate.** The new
  `guardrail_viz` browser showcase was added to the "Want to watch it?" callout *in its own commit*
  (`:8096` — "watch an agent structurally stopped at a Tier-C gate, with the tamper-evident denial
  proof"); the callout now lists all seven showcases `:8090`–`:8096`. Verified the claim against the
  running demo (unauthorized invocation → STOPPED + a sealed, chain-verified denial) — accurate, not
  an overclaim. The separate showcase-metrics change touched no persuasion surface. No findings.
- 2026-07-15 (lint run 10): **clean — no persuasion-surface change.** The UI-example-contract work
  (the contract page, the concepts box on nine browser examples, the wiki-lint check) touched
  `examples/`, `docs/wiki/`, and the skill — no `docs/publications/` or `philosophy.md` commit since
  run 9. Nothing to reconcile. No findings.
- 2026-07-15 (lint run 11): **clean — no persuasion-surface change.** The examples capability-matrix +
  five new run-doc READMEs touched `examples/`, `docs/wiki/`, and `docs/guide/09-security.md` — no
  `docs/publications/` or `philosophy.md` commit since run 10, and no deck/paper links into the renamed
  `examples/README.md` sections. Nothing to reconcile. No findings.
- 2026-07-15 (lint run 12): **clean — no persuasion-surface change.** The matrix-offpage-links +
  ops_console externalization + slimmed showcases touched `examples/`, `docs/wiki/`, `docs/guide/`, and
  `docs/plans/` — no `docs/publications/` or `philosophy.md` commit since run 11, and no deck/paper
  links into the renamed `examples/README.md` sections. Nothing to reconcile. No findings.
- 2026-07-15 (lint run 13): **clean — no persuasion-surface change.** The README Demos→nav change touched
  only root `README.md`; no `docs/publications/` or `philosophy.md` commit since run 12, no deck/paper
  links into the removed `#demos` anchor. Nothing to reconcile. No findings.
- 2026-07-15 (lint run 14): **clean — persuasion surface preserved verbatim through the philosophy port.**
  `docs/philosophy.html` (a publication-lint target) was retired and ported to `docs/philosophy.md`. The
  content is a **verbatim** port (pandoc + unwrap + formatting-only polish; HTML-vs-MD body-word delta +4,
  fully explained), so **no claim changed**: 0 `Byzantine`/`BFT`/`tamper-proof` overclaim, the "What This
  Architecture Is Not" honest-limits ceiling intact, CFT-not-BFT framing unchanged. The skill's targets +
  the doc-map now name `philosophy.md` (0 stale `.html` refs). Decks and papers untouched. No findings.
- 2026-07-15 (lint run 15): **clean — a deck run-command correction, no claim change.** The only
  persuasion-surface delta since run 14 is `presentation.html`'s provisioning demo command gaining
  `--features wasm` (doc-coverage run 9's must-work-if-followed fix). The slide's argument (the suite
  *exercises* the substrate) is unchanged — only the trailing `<code>` run command was corrected. No
  overclaim, no roadmap-vs-shipped drift. The two new artifact-library showcases are examples, not a
  persuasion surface. No findings.
- 2026-08-16 (lint run 16): **clean — reality moved twice, the claims held.** First run since both
  v2.3.0 (2026-07-24: gateway TLS · audit export · authenticated `sys/identity` · rotate+revoke ·
  crypto-shred) and the council-substrate arc (2026-08-15/16); the five targets themselves are
  unchanged since run 15. Both drift directions swept: **no overclaim** (0 Byzantine/tamper-proof
  hits — the decks correctly say tamper-*evident*; every "guarantee" is the qualified opt-in-ordering
  framing; every "platform"/"control plane" occurrence describes competitors or the thing Mycelium
  is not; 0 crisis-domain framing) and **no stale-limitation claims** (the decks never asserted the
  pre-v2.3 gaps, so nothing reads as false now). Wire v12/PREV 11, scope vocabulary, and
  "feature-complete v2" all verified current. Papers: paper1 makes no empirical claims of its own
  (the "implemented + reproducible" line is a correctly-attributed *citation* of Rodriguez's repo)
  and — correctly — does **not** claim the pending council-scale work-distribution case study;
  paper2a's numbers trace to its committed `data/` sweeps — **wrong, see 2026-10-03: they do not**. **One Minor author-flag, not a fix:**
  the capabilities slides predate v2.3.0's SOC-2 additions and the wiki git-substrate — absence is
  not mislabeling, but both are undersell *opportunities* (customer-pitch slide 354's security list
  and the presentation's compliance card could each gain a line) — the author's call on deck scope.
  **RESOLVED 2026-08-16 (same day, user-directed):** both decks updated to shipped reality — the
  presentation's compliance card gains the v2.3 wave (gateway TLS · audit export · authenticated
  identity · revocation · crypto-shred) and its coordination slide goes **two ways → three** (the
  wiki as the durable mode) plus a **"Four wiki usage patterns, all shipped"** callout
  (store-as-truth + git audit mirror · git-as-truth · claim-check bulk ingest ·
  tuple-space-leased extraction — the user asked for the patterns to be called out explicitly);
  the customer pitch gains crypto-shred on the regulated-industries card, SIEM export on the audit
  card, a **Curated Knowledge** pattern pill, and the Built card's security list + knowledge-canon
  line. Every added claim is shipped-and-gated (v2.3.0 tag; the wiki patterns on main, CI-green,
  27+ store tests + the exactly-once gate); tamper-*evident* language preserved; no numbers added.

- 2026-09-26 (external customer-materials review, not a lint run): **`customer-pitch.html` — six
  lines making one overstated argument**, fixed in one pass: `:220` "each node holds only what is
  relevant to it" (admission is scoped, dissemination is not — the same drift the guide README had);
  `:233` "nothing to fail"; `:291` "nothing to take down, subpoena, or saturate"; `:294`
  "anti-fragile"; `:318` "mixing them is free"; `:395`/`:399` "a moat that can't be copied".
  Also `:153` "every mainstream multi-agent framework … routes every request" (universal claim, not
  established here), `:373` erasure without its key-custody conditions, and `:381` "Honest next"
  listing policy adapters and the exporter as future work when both are implemented (private
  companion) with combined acceptance outstanding. The defensible strength, now what the deck says:
  no *obligatory* central coordination dependency, explicit boundaries, recovery mechanisms and
  observable limits. Undersell fixed in the same pass: the title and hero no longer centre agent
  fleets alone, the small first step is on the Shift slide, the qualification slide qualifies by
  workload rather than by number of legal entities. The engineering deck's title widened to match.
  Lesson for `/publication-lint`: it checks claims one at a time; this argument was six lines that
  each read as rhetoric alone and as a falsifiable claim together.

- 2026-09-26 (lint run 17, after v2.15.1 and the two external reviews): **five findings, three
  fixed, two flagged.** *Critical, fixed:* `customer-pitch.html:377` folded the 100-node scale result
  into "a test suite that runs on every change" — the 100-node suite runs only on the nightly
  self-hosted runner, which the same slide's *Honest next* says is offline; the sentence now separates
  the measured scale result from the per-change Docker suites (4-node, 3-node, two-mesh, confined
  fleet). *Major, fixed:* `presentation.html:1442`/`:1456` still said **`Broadcast`** for the scope
  that has been `Cluster` since 2026-07-10, and the code sample named a variant that does not exist
  (run 1 fixed `:1210` and missed these two — a name-by-name fix where a grep was needed; this run
  grepped). *Major undersell, fixed:* `paper1/paper.md:377` and `main.tex:910`/`:932` called the
  keyed-exact-match `take` **roadmapped**; `take_by_key` shipped as M13 on 2026-06-20 — the PDF is
  derived and needs re-rendering. *Minor, fixed:* `presentation.html:758` "In production:" read as a
  production-use claim; now "In a real deployment:"; the `v3 · Contracts` eyebrow gained "shipped
  2.8.0–2.15.1" so the axis is labelled rather than inferred. *Flagged, author's call:*
  `presentation.html:744` "zero config" (recommend *no per-stage configuration*), and the
  **"Production Ready"** eyebrow at `:1122`, which sits beside the pitch's own "no third-party
  production deployment yet" — the slide is about release gates, and *Release discipline* would say
  that without the tension. Clean: no Byzantine/trustless/tamper-proof language anywhere; "linearizable"
  appears only as *not linearizable*; wire v12/PREV 11 correct; no crisis framing; no dead links or
  missing figures; philosophy §"What This Architecture Is Not" agrees with both decks.

- 2026-09-28 (positioning pass, not a lint run — `docs/plans/proposition-alignment.md`): **four
  titles, one sentence.** The two decks carried two different `<title>`s (*Coordination for
  applications and AI agents, without a coordinator* · *Adaptive Substrate for Services and AI Agent
  Fleets*), the README a third sentence and the FAQ a fourth. Both decks now open with the one
  sentence from `docs/positioning.md`, gated by `scripts/check-positioning.sh` in `make check`.
  The buyer deck was **reordered** to lead with authority and evidence (the wedge slide moved to
  second; two new slides — *What it did* and *A fleet that fills itself* — each with a *labelled*
  callout separating shipped from planned; the value eyebrows renamed from *N of 4*). The engineer
  deck gained a **What Is Proven** slide before the appendix, and its `sV4` callout no longer says
  the policy adapters and exporter are *not claimed here* — both are implemented in the private
  companion with combined acceptance outstanding, the same correction the pitch received on
  2026-09-26. Both decks' GitHub links moved off the pre-move account. The dated source for every
  status line on both decks is now one page, `docs/operations/what-is-proven.md`. Not an overclaim
  finding; a consistency pass with one correction (`sV4`).

- 2026-10-02 (lint run 18, after v2.18.0): **one overclaim class reached both decks and the
  appendix, one undersell class reached every status slide.** *Critical, fixed:*
  `presentation.html:1563` (A5) said *"a compromised node cannot inject false KV entries"* — a
  Byzantine-shaped claim the code does not make: `SignedData` rejects an altered frame or a write
  under a key the writer does not hold, and a compromised node still signs falsehoods under its own
  key. *Major, fixed — the `compliance` qualifier:* the gateway enforcement point, evidence journal,
  scoped RBAC and OIDC are all `compliance`-gated, and the default build (including the `mycelium`
  binary) carries none of them — found the same day a named/scoped token table was shown to be
  parsed and ignored without the feature (fix in flight). `customer-pitch.html:160` (wedge),
  `:402` (Built: role-based access, OIDC, gateway authorisation), `presentation.html:901` (`sV4`)
  and `:1319` (the bypass matrix, a `compliance`+`a2a` test) now say so; `:1145` gained
  *with `require_identity_proofs` on — it is default-off* before "a forged `sys/identity` write is
  rejected". *Major, fixed — "linearisable":* `philosophy.md:315`, `paper2a/main.tex:742`/`:925` and
  `substrate_convergence.html:529`/`:714` sold Layer III as linearisable (run 17 grepped the `-z`
  spelling only); now *quorum-agreed*. `philosophy.md:346`/`:358` and `paper2a/main.tex:926` called
  Layer III *stateless* and every leader result *a KV entry with a TTL* — the lease is opt-in
  (`committed_lease_secs`, default `None`) and acceptor memory is durable since v2.14.0; reworded.
  *Major undersells, fixed:* the buyer deck's fleet slide still labelled the declaration file and the
  offline check **planned — "nothing of it is built"**, and listed fuel budgets and the second
  signature as plan; all shipped in v2.17.0/v2.18.0 — the card is now *shipped*, the callout keeps
  the true limits (S3 emulator only, no real bucket, a stem cannot read an object store, an
  activation is not a sandbox). The engineer deck gained the design-time tooling on `sV3`, both
  proof summaries moved to 2026-10-01 with the new CI-proven rows (stems, real-model demos, fuel and
  shadow lane, composed effect), the showcase now says fifteen demos / thirteen in `coop-smoke` and
  that the two real-model deploys run in CI as stems, and the guide is 25 chapters not 17.
  `paper1` (`paper.md:391`, `main.tex:1000`) called the blackboard companion *"not yet implemented"* —
  shipped in v2.0; and both still named the `System` scope / `system_propose` (renamed 2026-07-10).
  *Minor, fixed:* the hero's "5 crates tested" (13 are CI-tested), the `InstallableEntry` sample
  (a `.provides()` builder that does not exist), and paper1's duplicated incident-response example
  beside the microgrid one. *Flagged, author's call:* `presentation.html:744` "zero config" and
  `:1122` "Production Ready" (both carried from run 17); `:1005` "Ops burden: Zero — no processes"
  against the deck's own `sV1` ("zero ops isn't no processes"); `:910` "Two layers" beside the
  three-layer model; `:640` "heals in under one health interval" (unsourced); `philosophy.md:192`
  "no sidecar, no external certificate authority" beside the deck's SDK sidecar and the CA-anchored
  identity; `substrate_convergence.html:984`/`:993`/`:1425`/`:1511`/`:1537` repeat the *stateless,
  TTL'd leader* claim across a longer argument. Verified clean: wire v12/PREV 11, scope vocabulary in
  the decks, no trustless/tamper-proof language, no crisis framing in the decks, no dead links;
  `check-positioning.sh` exit 0. PDFs of paper1 and paper2a need re-rendering.

- 2026-10-03 (materials coherence follow-up, not a full publication-lint run): qualified the engineering deck's always-available gossip, never-reordering mailbox and no-operator claims; replaced the broad audit-readiness closure claim with mechanisms plus operator acceptance. Buyer three-verdict copy no longer implies every binary policy engine fails open. Research guide now distinguishes delivered I1–I3 from remaining rule tracing. Added structural coverage/resource checks; these do not establish claim truth or WCAG conformance. Browser verification covered both decks' navigation and reading mode, engineering mobile overflow, and the appendix heading.

- 2026-10-03 (lint run 19, after v2.19.0–v2.21.0): **no Critical. Nine Major in the papers and philosophy, six
  on the decks, all drift behind shipped code, none ahead of it.** The one that is not a doc edit: **paper 2a's
  latency table, its figure and the abstract's "two to three orders of magnitude" do not trace to the committed
  `data/`** — the committed sweep gives a 10× (N=10) to 110× (N=40) mean gap, a flat gossip mean of 40–48 µs,
  a broker p99 ceiling of 29 ms (not the 500 ms RPC-timeout tail the text narrates), and a broker N=40 run
  that completed 323 of 1 000 decisions; the table's numbers have never been in any committed CSV, and run 16's
  ledger line asserting traceability was wrong (corrected above). **Not rewritten here:** a published paper's
  results are the author's correction (erratum or re-run with the CSVs committed), stated to the author.
  **Fixed:** federation sold as roadmap in paper 1's limitations and future work (shipped v2.8.0, hardened to
  v2.13.0); "5-node Docker cluster" in both papers (the harness is 4 nodes, as the buyer deck says); a stale
  wire version (11 → 12); the blackboard and contract-net companions described as unbuilt in the philosophy
  and paper 1 while paper 1 says three paragraphs later that the blackboard shipped; `suggest_leader` described
  as a lexicographic rule it does not implement and the tuple-space election as lowest-id (both pre-v2.14.0);
  Layer III "stateless" in paper 2a (acceptor memory is durable since v2.14.0); the 2026-06-08 working draft
  `substrate_convergence.html` now carries a superseded banner and no longer says there is "no legal entity to
  regulate or purchase"; the philosophy's "What This Architecture Is Not" gains the fault model it was the
  ceiling for and never stated (crash-fault, not Byzantine; where authority is checked and by whom). Decks:
  both proof slides said "as of 2026-10-01 (v2.18.0)" three releases on, while claiming refresh at every
  release; neither named the guarantee report, the profile, the rule catalogue, the decision trace or the
  fail-closed start (the hero sentence's own proof surfaces) — an undersell; the replay card said "a whole node
  replays without divergence" where v2.21.0 found a live node diverging at the kernel's 20th choice;
  federation attributed to the AgentFacts crate (public discovery) on two slides against the deck's own
  "domains are not NANDA" card; "no downtime deploys" against the 2.14.0 consensus note; "four CLI
  demonstrations that found real defects" vs the buyer deck's and the proof page's "two of which"; and
  eighteen appendix details (three metric names that do not exist, a Bloom filter that is a hash map, a
  `builder()` that does not exist, a `MembershipGovernor` type that does not exist, two scenario names, an
  overlay count of 3 for 4, a port, a companion called built-in, a DOI called "submitted", three absolutes
  the deck's own neighbours contradict). **Why three releases of drift reached the decks:** `RELEASING.md`
  §6 names both decks as version-state anchors and none of the three same-day releases touched them — the
  class the day's wiki-lint found in `CLAUDE.md`'s open list. *Flagged, author's call:* the "zero" absolutes
  (`presentation.html` "Zero setup overhead", "One library. Zero infrastructure.", "Zero hardcoded endpoint
  config", the sV1 "zero ops" framing carried from run 18); "no installer" / "no persistent queue" in the
  philosophy beside the stem provisioner and the WAL'd tuple space (different senses, quotable); `related-
  work.md` calling Layer II "the signal/boundary control plane"; paper 1's "305 unit tests" (not reproducible
  at the tag; now dated to it); the unused `fig_three_arm.tex` caption overstating the drift effect (∼4×
  where the committed data gives ∼3×, and pull degrades ∼2.4×). *Repository gaps, not deck retreats:*
  `provisioning_viz` and `guardrail_viz` both bind :8097; `ROADMAP.md` is headed 2026-09-26 with v2.7.0 as
  its newest line; the philosophy has no gate the way `positioning.md` does. Verified clean: no Byzantine /
  trustless / tamper-proof / linearizable claim outside its negation; no crisis-framed example; wire v12 /
  PREV 11; scopes; no dead link; `check-positioning.sh` and `check-materials.py` exit 0; every number with a
  unit on the decks sourced. PDFs of paper 1 and 2a need re-rendering.

- 2026-10-03 (run 19 follow-up, option 1 chosen by the author): **paper 2a's sweep re-run and committed.**
  The full {gossip, broker} × {10, 20, 40} grid ran on the runner's defaults; no decision reached the 500 ms
  timeout; the table, the figure (its caption now computed from `summary.csv`), the abstract's magnitude
  ("thirty to a hundred times", one to two orders) and §8's latency, tail, staleness and throughput
  paragraphs read from the committed data. The staleness ordering **reversed** against the earlier sweep
  (broker lower at every N here) and the text now says a single run supports neither ordering. The Zenodo
  record needs a new version; the PDF needs re-rendering.

- 2026-10-10 (the consensus electorate decision, `docs/design/consensus-electorate.md`; not a full lint run): three
  engineering-deck sentences claimed safety across an electorate change the code does not give. *At most one of two
  concurrent writes succeeds* now says *on a fixed electorate*; *a higher ballot adopts what was already accepted* now
  says *when the quorums intersect (a fixed electorate)*; and the *Why not Raft* callout's *epidemic consensus tolerates
  node turnover* — which read as safety under electorate churn — now says progress needs a live quorum and a
  safety-sensitive decision holds its electorate fixed. The buyer deck makes no consensus-membership claim. Major
  (a reviewer would be misled on a safety property; no buyer-facing claim).
- 2026-10-25 (lint run 20, after v2.37.0, on the X11 docs pass): **one Critical — paper 1's consensus fault model
  (`paper.md`, `main.tex`) claimed safety across electorate change ("nodes that join or leave … cannot cause two
  conflicting values to commit"; "reduced quorum"), against `consensus-electorate.md` and the threat model §7; the
  2026-10-10 deck fix never reached the papers.** Source fixed here (safety on a fixed electorate; membership change a
  migration); the Zenodo record (DOI 10.5281/zenodo.20665238) needs a new version and a re-rendered PDF — the author's.
  Fixed on the same pass: the X11 front doors now label grant, recovery and `test --faults` as on `main`, next release;
  tutorial 7's tag and cadence (steps 4–5 need the next tag) and step 4's evaluator placed in the fault class's fleet;
  the engineering deck's compliance card ("all detection-not-prevention, all opt-in", against S, F2, P1), both replay
  sentences (closed in v2.22.0; the persisted-node divergence named), the GDPR qualifier; the philosophy's "is built".
  **Left for the author:** "no daemon" in the gated expansion beside the published node; both proof slides at v2.21.0
  (the run-18 class — `RELEASING.md` §6 by hand); the "Zero …" absolutes carried from run 19.
