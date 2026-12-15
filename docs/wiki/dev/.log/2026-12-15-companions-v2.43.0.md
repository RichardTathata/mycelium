## [2026-12-15] ingest | companions tagged for v2.43.0

Four companions were cut after v2.43.0 in their own PR (#998), not in the release PR: `mycelium-py` 0.3.0,
`mycelium-ts` 0.3.0, `mycelium-reason` 0.12.2, `mycelium-guardrails` 1.2.0; tags on that PR's merge commit, each pushed
on its own. Updated: [history](../history.md)'s v2.43.0 entry.

**Lesson.** The Python SDK installs from the main release tag's source archive (`mycelium-py/README.md`), so a companion
cut after the release leaves the SDK in the `vX.Y.Z` archive reporting its old version string while carrying the new
code. Bump the SDKs' versions in the release PR itself (as v2.42.0 did) whenever they changed since their tags, even if
their tags are pushed later.
