## [2026-12-27] ingest | grants and revocation checkpoints are signed for one fleet

- `mandate/grant` and `mandate/checkpoint`, through `SignedMandateGrant::{sign, authenticity}` and
  `SignedRevocationCheckpoint::{sign, authenticity}`; `knowledge::issuer::verify_record_by` is `verify_signed_by` for a record in the
  envelope. `verify_signed_by` stays for the knowledge records, cohort declarations, removals and capability policies.
- The fleet is an argument of each check, beside the member keys, and not of the constructors: an execution authority is attached before
  `start()`, and a node that makes its CA at the first start has no fleet id before it.
- `Mandate::digest` is over the payload as it was, tag included, so the possession proof and both SDKs' code for it did not change.
- The grant journals are not signed, and their 2.x form had no mark. Now each entry has `"v": 3`, and one without it refuses the start in
  `preflight`: a memory of uses dropped quietly is how a thing runs twice. The step that refuses whole 2.x directories can absorb
  `grant_journals::check`.
- Pages: [security](../security.md), [owner-signed records](../owner-signed-records.md).
