Lint the **persuasion surface**, the decks, papers and front-door copy that make claims, against shipped reality.
The dangerous direction is **overclaim**: roadmap sold as shipped, or a guarantee the substrate does not make. The
inverse, shipped work sold as roadmap, is an undersell. Both are drift between persuasion and reality, and no gate
judges either.

**Boundary:** the persuasion surface against what ships and `docs/operations/what-is-proven.md`. Not the wiki
(`/wiki-lint`), not reader pages or examples (`/doc-coverage`), not the scored self-audit (`/mycelium-analysis`).

**Status source, read-only.** `docs/operations/what-is-proven.md` (its row anchors, its *As of* header and its gap
table's *State on* date), the release tag and `CHANGELOG.md`. The lint **reads** `what-is-proven.md` and **never
writes it**: the release process owns that page. A claim the page contradicts is a finding on the claim; a page that
looks wrong is reported to the author, not edited here.

**Principles source.** [`docs/philosophy.md#principles`](../../docs/philosophy.md#principles), the one canonical
list. Read it there; do not restate it here.

## 0. Preconditions (gated, not re-checked by hand)

`python3 scripts/check-materials.py` and `./scripts/check-positioning.sh` exit 0 before a run starts. Titles, the
hero, the sentence, the front-door routes and the deck links are theirs; this lint does not redo them.

## Targets

Lint the source; rendered PDFs are derived.
- both decks: `docs/publications/presentation.html`, `docs/publications/customer-pitch.html`;
- the papers: `paper1/` (`paper.md`, `main.tex`, `related-work.md`), `paper2a/` (`main.tex` and
  `substrate_convergence.html`, numbers against its committed `data/`), `paper2b/`, `monetary-ecology/`;
- `docs/publications/linkedin-self-sovereign-fleets.md` and `docs/publications/research-guide.md`;
- `docs/philosophy.md`, and `docs/positioning.md`'s three expansions read for meaning (the gate checks only that
  the hero and sentence are quoted);
- the `README.md` hero, its intent router and its *What it can do* table;
- the GitHub repository description (`gh repo view --json description`) and the `description` fields of
  `Cargo.toml` and `mycelium-core/Cargo.toml`.

## 1. Claim against reality (the load-bearing check)

- **Every evidence claim names a `what-is-proven.md` anchor.** "Proven", "tested", "demonstrated", "measured",
  "production-ready", or a limit: find the row and quote it. No row is a finding. A "shipped" claim names its tag or
  `CHANGELOG.md` entry; a "roadmap" or "next" claim names its open plan row. Overclaim is Critical (a buyer acts on
  it); undersell is Major.
- **No dated copy of the page.** A deck links to `what-is-proven.md`; it does not summarise it under a date. A
  slide or paragraph that restates the page's lists "as of" a release is a finding.
- **Capability and API claims** exist in the code canon (grep `src/`, `mycelium-core/src/`, `mycelium-*/src/`). An
  API a slide describes that is not public is a finding.
- **Numbers** ("100 nodes", "N ms", "X×") trace to a bench (`benches/`), a committed data file or a
  `what-is-proven.md` row with its bound. A time claim for the first hour reads the `one-hour` workflow's measurement
  on the latest tag, never the target. An unsourced number is cut or sourced.
- **Architecture facts** match `mycelium-core/src/framing.rs` (wire version and `PREV`), the scope vocabulary
  `Cluster · Group · Individual`, and the three layers.
- **Code behind the pitch** is a product gap: report it as one. Do not soften a true claim to match, and never fix
  an undersell by deleting a true capability.

## 2. The honest ceiling

Every target stays inside `philosophy.md` § What This Architecture Is Not.
- **Crash-fault tolerant, not Byzantine.** The ceiling is stated at `src/consensus.rs` (module doc, *Signing*:
  "Byzantine fault tolerance is out of scope") and `philosophy.md` § What This Architecture Is Not (*Not
  Byzantine-tolerant*). "Byzantine", "trustless" or "tamper-proof against malicious nodes" is a Critical overclaim. A
  compromised node still signs falsehoods under its own key.
- **"Guarantee"** names an entry in the guarantee catalogue (`docs/reference/guarantee-catalogue.md`, generated from
  `core_guarantees()` in `src/agent/guarantee.rs`; companion guarantees are registered in their crates) and keeps its
  resolution: a node reports *node requirements satisfied*, never *deployment verified*. A "guarantee" with no entry
  is a finding.
- **"Linearizable"** is allowed for the commitment award only: `commit_award_linearizable` and `AwardedLinearizable`
  in `mycelium-commitment/src/lib.rs`, a consensus round on the award slot. Anywhere else (Layer III in general, KV
  reads, the papers' consensus layer) the word is a finding; the accurate word is *quorum-agreed*.
- **Consensus is safe on a fixed electorate.** A change of electorate is a migration
  (`docs/design/consensus-electorate.md`). A claim of safety across membership change is Critical.
- **Detection, not prevention, applies to Layer I.** The gossip KV detects and names violations (tripwires,
  counters); it does not prevent them, and a claim that Layer I enforces is a finding. Enforcement above Layer I is
  real but conditional: a claim that authority is checked carries *where you configure* an enforcement point.
- **Unearned absolutes:** "never fails", "zero-config", "zero infrastructure", "infinitely scalable". Each gets an
  evidenced qualifier or a cut.
- **Qualifiers that must travel with the claim:**
  - the `compliance` feature, for the gateway enforcement point, evidence journal, scoped RBAC and OIDC;
  - the development-posture default (`docs/positioning.md` § The sentence): a default node gossips in plaintext and
    trusts every peer;
  - counted versus refused: a window that only counts is not a refusal; name the release that refuses
    (`docs/guide/deprecations.md`);
  - "auditable" and "tamper-evident" hold only for records on the owner-signed inventory
    (`docs/wiki/dev/owner-signed-records.md`), including its list of where the rule does not hold yet;
  - replay is bounded by the sim-seam baseline (`scripts/sim-seams-baseline.txt`) and by `sim` being off in shipped
    builds;
  - "quantum-safe" carries the scope of `docs/plans/post-quantum.md`: confidentiality in transit for mesh and gateway
    sessions that negotiate the hybrid group; not the reqwest clients, not signatures, no mode that requires it.

## 3. Principles

Check every target against [`philosophy.md#principles`](../../docs/philosophy.md#principles). Each needs
judgement on every run:
- **Promise Theory.** A document promises only the library's own behaviour, never an operator's, an adopter's or a
  fleet's as a whole. *No deck promises what no single agent can keep*: "audit-ready", "compliant", "always
  available" describe a deployment the library cannot keep alone. Rewrite to what the library does and what the
  operator must do.
- **Library, not platform.** "Platform", "daemon", "control plane", "cluster manager", "orchestrator" describing
  Mycelium is a finding. The words in the negative ("no separate control-plane service") or describing what
  Mycelium is not are fine.
- **Constructive example domains.** Eco- or social-constructive (microgrids, food redistribution, co-ops); never
  war-room, crisis, military or surveillance framing, however well it sells.

## 4. Labels, consistency, whole arguments

- Every forward-looking claim is labelled **shipped**, **roadmap** or **research**. An unlabelled mix is a finding.
- The decks, papers, philosophy and positioning agree on the layer model, the scopes, the coordinator-free thesis
  and each number. A disagreement is fixed in both, to the code's value.
- **Check whole arguments, not only sentences.** Several lines that each read as rhetoric can make one falsifiable
  claim together; read each slide as one claim.
- **Grep for a claim class; do not fix it name by name.** A fixed phrase is fixed everywhere it occurs, and the
  phrase is added to `STALE` in `scripts/check-materials.py` so it cannot return.

## 5. Tense and version labels

`docs/publications/` may carry version labels. `philosophy.md`, `positioning.md` and the README stay in the present
tense, and their limits link to `what-is-proven.md`. A paper frozen at a DOI is not edited in place: it gets an
erratum or a new Zenodo version, and the author decides.

## Output and process

- Work in a worktree, open a PR, have it reviewed by an agent that did not write it, stage by path.
- Fix clear factual findings (a wrong status, a missing qualifier, a framing violation) in the PR. Flag tone and
  severity calls (how strong a claim is defensible, whether a scenario reads as crisis framing) with a
  recommendation: they are the author's.
- Report by severity (Critical: a buyer or reviewer would be misled; Major: undersell, unsourced number, missing
  qualifier; Minor: polish), each with `file:line`.
- Add one entry to `docs/publications/overclaim-ledger.md`: `- YYYY-MM-DD (lint run N, after vX.Y.Z): …`, where N is
  one more than the highest run number in the ledger. The sequence never restarts. Record there, as calibration
  misses, overclaims that a human or an external review caught before the lint did.

**Cadence:** every release and companion release, each phase exit, and the story and claim-honesty check of the
release housekeeping pass.
