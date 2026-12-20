## [2026-12-20] ingest | SR7: a provisioner's trust lists are fixed after its first round

- **The invariant:** a node's trust list is a promise fixed for the life of its process. `Provisioner::require_provenance`
  and `require_reviewers` return a `#[must_use]` `Result<(), TrustListError>`: accepted before the first
  `provision_round`, refused by name after it (`FixedAfterFirstRound`, `fixed_after_first_round`), the list unchanged.
  A change of list is a new `Provisioner` (in process, with an availability gap while it re-installs, or on restart), which re-decides what is hosted — the library now matches the stem. A refusal is
  warned and counted (`mycelium_artifact_trust_list_refused_total{setter}`): a discarded `Result` on a first
  `require_provenance` after a round leaves the empty list, which accepts any signer (review round 1, F5).
- **"After the first round"** is `rounds > 0`: `provision_round` increments it as its first act past the shutdown check.
  No lock: the setters and the round all take `&mut self`, so they cannot interleave.
- **Not chosen:** counting then withdrawing installs a narrowed list no longer admits (option (a)) — it withdraws a
  rotating publisher's installs before the new key's lines arrive, or needs a grace only an embedder would set.
- **SR4's pin reworked in the open:** `a_live_install_is_not_re_decided_when_the_trust_list_changes` is now
  `a_trust_list_cannot_be_narrowed_under_a_live_install`.
- Pages: [security](../security.md) (the SR4 paragraph), `docs/features/signed-catalogue.md`,
  `docs/features/shadow-acceptance.md`, `docs/operations/artifacts.md`, `docs/guide/deprecations.md` §238, the plan's
  SR7 row.
