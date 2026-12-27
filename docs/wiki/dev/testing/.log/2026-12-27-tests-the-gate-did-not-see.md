## [2026-12-27] ingest | Tests that could pass without testing, and tests the gate did not see (#1117, #1156)

- **#1117:** the last two forgeries sent once are sent until the verifier's reader has them (`forgery_reaches`, `unsigned_forgery_reaches`). With every forgery
  lost on its way, the certificate test passed before and fails now.
- **#1156:** the documentation tools' tests ran in a workflow that starts only for some paths and that the coverage gate never reads. They have
  a job of their own in `ci.yml`, `docs-tools`, whose listing the gate requires.
