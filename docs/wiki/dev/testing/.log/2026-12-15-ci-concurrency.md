## [2026-12-15] ingest | CI cancels a pull request's superseded run

`ci.yml` and `cluster-suites.yml` gain a workflow-level `concurrency` group: one per pull request (by number), with
`cancel-in-progress` on pull requests only; any other event is grouped by its own `run_id`, so it is never cancelled
or held pending. Cause: 5 of 12 queued or running CI runs were for superseded commits while about 5 jobs ran at once.
Page: `testing.md`, *A pull request's older CI run is cancelled by its newer one*.
