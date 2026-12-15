# Changelog — mycelium-guardrails

All notable changes to this crate. It versions **independently** of the Mycelium substrate (at
2.x) — it is built on the public `mycelium` 2.x API only. Versioning follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

## [1.2.0] — 2026-12-15

On mycelium v2.43.0. A MINOR: no API change, but the text of two strength-report clauses changes (below), and code that
parsed it reads it anew. **Requires `mycelium` v2.43.0 or later** — the release that carries `impl Display for
CapFilter` (engineering review ER36; `deprecations.md` §217).

- **`strength_report()` names each `require_capabilities` filter whole** (ER36, R12-09). The clause's detail named only
  `ns/name`, so two requirements on one capability read alike and the constraint that held planning was not shown. It
  now reads each filter through `CapFilter`'s `Display` — its attribute constraints, `schema_id` and `max_age`, e.g.
  `planning blocked until these resolve: llm/chat where "model" = "qwen3"; llm/chat where schema_id = "chat/v2"`.
  **The separator between filters changed** from `, ` to `; `, because a filter's own constraints are separated by
  `, `. Code that parsed the detail text reads it anew. Seen failing first:
  `report_names_each_required_capability_with_its_constraints` (`src/policy.rs`).
- **The `max_turns` clause says what the limit does** (ER38 PR A; R12-05, D5). Its detail read `at most {n} LLM turns
  per task`; it now reads `tool calls in LLM turns 1..{n-1}; turn {n} is the final answer`, and for `n` of 1 or 0 `no
  tool call: the first LLM turn is the final answer` — turn N uses no tool, and `max_turns = 0` behaves as 1. No
  behaviour change; the doc comments of `Policy::max_turns` say the same, pinned by `report_tags_each_clause_with_its_tier`.

## [1.1.1] — 2026-11-12

On mycelium v2.40.0. A fix and a dependency floor; no API change.

- **A call made as soon as `guarded_rpc_serve` returns is served.** The loop registered its receiver inside the task it
  spawned, so a request delivered before that task first ran found no receiver and was dropped, and the caller timed
  out. The receiver is now registered before the spawn. Seen failing first:
  `a_call_made_as_soon_as_guarded_rpc_serve_returns_is_served` (`tests/guardrails.rs`). No API change.

- **Tokio's minimum is raised to 1.53.3** (RUSTSEC-2026-0386: `AsyncFd::new` and its siblings violate I/O safety;
  external review 2026-10-31, R9). An application whose lockfile pins Tokio below 1.53.3 must `cargo update -p tokio`.
  No code change.

## [1.1.0] — 2026-10-26

**The grant clause** (adopter-surface X3, additive). `Policy::require_grant_for(tools)` lists the tools that need a
**grant** — approval that is default-deny — before the agent's `Invoking` transition commits; it maps to
`AgentPolicy::require_grant_for`. `strength_report()` labels it Tier B at the transition and says the same grant is
verified again at the gateway and at a provider under enforcement (Tier C there); the existing
`require_approval_for` clause's detail now says what it is: *veto, not grant — an absent supervisor approves*.

## [1.0.0] — 2026-07-26

**API-stability commitment.** The guardrails surface is now stable — no breaking change without a
2.0 major bump: the tier-labelled `Policy` (Tier C `authorized_callers` hard-prevention, Tier A
`Boundary`, Tier B `AgentPolicy`), `Policy::strength_report()`, and the `prove_denials`
verification tool.

Freezing the API is honest because the crate's **scope is feature-complete**: its remaining limits
— promise-strength for the self-imposed tiers (A/B), eventually-consistent policy propagation, and
coarse revocation — are **by design**, inherent to a coordinator-free model with no central policy
authority, not missing features. `strength_report()` and `prove_denials` surface those limits
rather than hiding them.

Shipped in the initial tranche (PRs #137–#139, 2026-07-08); this release commits to that surface.

### Note

Promoted from `0.1.0` with no code change — a versioning correction. `0.1.0` under-signalled a
crate that is CI-gated (test + `compliance` matrices + clippy), documented (guide chapter 16), and
inside the self-audit scope.
