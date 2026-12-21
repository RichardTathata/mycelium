## [2026-12-21] ingest | a grant decision refused before the evaluator is recorded as a decision

**What (#911):** the grant decision route and the revoke route refused a decision on authority grounds before their
preflight — `decision_actor` and `grant_decision::verify`, then `decide_grant` / `revoke_grant` up to the preflight —
and wrote no evidence record; some (`decision_names_nothing`, the revoke route's `not_the_issuer`, `already_revoked`)
were not even counted. Each now is a `GrantRefusal::Authority` carrying its verdict, and `record_refusal`
(`src/agent/http/grants.rs`) counts it by code (`/stats` `grant_decisions_refused`), logs it and — with an action
evaluator attached — writes a `Decided` record through `ae_record`: execution `none`, no policy revision, `checked` =
`refused before the evaluator: {code}`, `resource` the request's key, the presented signed decision kept.

**Durable knowledge:**
- **Act 5's line, stated as a rule** (`docs/guide/20-authorising-actions.md`): a refusal is unrecorded only when it is a
  fact about discovery or shape — the request or grant is not there (`unknown_request`, `not_issued`), the path or body
  is not a decision (`bad_request`), or no decision was made (`decision_in_flight`). A refusal that judges whether a
  presented decision carries authority here is a decision, even when no policy made it, and is recorded.
- **Verdict by AE0 §9, one rule:** a refusal established only by unsigned KV bytes, or by the absence of a KV record,
  is `Indeterminate` — any member can write or tombstone those records, or they have not arrived yet. That covers a
  record that does not check, `arguments_unverified`, `decision_names_another_request`, `not_the_issuer`,
  `already_answered` from `…/issued`, `already_revoked`, a record's own expiry, a key no certificate here names and a
  consent certificate not on record. It also covers where authority could not be established at all: a body the node
  cannot read, a build or configuration that judges no such decision, no identity, the start fence. `Deny` only where
  the node relies on its own journal, its own signature check or the decision's own signed statement. The refusal
  stands either way: absence fails closed. `DecisionRefusal::verdict` names every variant; the two absent-record
  causes of `not_the_decider` became their own variants (`CertificateUnread`, `KeyNotOnRecord`), answered as before,
  so verdicts under one code are told apart by type, not by message.
- **Attribution is a door:** a record's subject is history — the per-actor index observes every record, every gateway
  door shares the point `gateway`, and an actor keeps at most `PER_ACTOR` (1 024) entries. So a refusal record names
  the bearer that presented the decision, never the decider a signed body names, even where its signature verified: a
  relay replaying one genuine signed decision (`already_answered` each time) would otherwise fill the decider's history
  with denials, evicting its permits and leaving its history-limited rules `Indeterminate`. The decider stays in
  `signed_decision`.
- **A record of a refusal must not itself be a door** (#1078's review, M1, M2): a signed body that did not verify is
  the caller's text, so its record keeps it whole, flagged `"verified": false`, only up to 4 KiB (so an `Indeterminate`
  record re-verifies once the node can judge it), and above that a digest and bounded fields; the detail is cut to 512
  bytes and logged as a `Debug` field (a newline in a decider forged log lines when it was the format string); the
  routes take a 64 KiB body.
- **Not bounded:** nothing limits how many evidence records a caller can cause, at these routes or at `/mcp` and `/a2a`
  (`what-is-proven.md`, `evidence-journal-not-bounded`).

**Pages:** `docs/features/grants.md`, `docs/features/evidence-journal.md`, `docs/guide/20-authorising-actions.md`,
`docs/guide/deprecations.md` §244, `docs/operations/what-is-proven.md`.
