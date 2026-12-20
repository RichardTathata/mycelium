## [2026-12-20] ingest | the pre-I3 arguments digest is refused (identity-and-lifecycle §9 O5)

`dev/security.md`: I3's one-release window for the pre-I3 `serde_json` arguments digest is closed. A mandate bound to,
or proved over, that form is refused at every door (`BoundToOtherArguments`, or a possession mismatch); a standing
request recorded with it is not reused; `mycelium dev` refuses such a record. Plan `docs/plans/identity-and-lifecycle.md`
§9 O5; feature page `docs/features/grants.md`; `deprecations.md` §241 (and §93's closing note).

- **One place decides it:** every reader goes through `gateway_authority::digest_forms` (the doors' preflight, the
  provider's re-assessment, the agent's wait) or `recorded_digest_matches` (the request door's reuse, the agent's
  wait's reuse, `dev`'s `PromptRecord::find`); both now hold the RFC 8785 digest only. The issue door, which compares
  the record's digest byte for byte and never recomputes it, was a reader the first grep missed: it now refuses an
  issue on a record whose shown arguments hash to no RFC 8785 digest it names (`arguments_unverified`, `dev`'s name).
- **Precedent for a closed window's counters:** §40's — the `/stats` fields kept, reading zero, for one release so a
  dashboard does not break on a missing key; the metric no longer emitted. Public items the plan said to remove are
  retired in place (`#[deprecated]`, never produced) as §59 did, since a public type does not change shape on 2.x.
