## [2026-12-15] ingest | Every release-workflow job has a time limit; the checker refuses one without

**What.** Every job in `.github/workflows/release.yml` states `timeout-minutes` (version 10, Linux builds 60, macOS 90,
bundle 20, publish 30), and `scripts/check-release-workflow.py` refuses a job without one or with one above 120 (rule
`timeout`; three self-test plants, 79 in all).

**Why.** v2.43.0's Linux aarch64 build hung in `apt-get` and ran to GitHub's 6-hour default before it failed, holding
the Release that long. The slowest successful build in the six runs before this change took 30 minutes (macOS), the
slowest Linux build 20.

**Durable.** A fired limit is a stalled runner more often than a slow build: read the log, then re-run all jobs
(`RELEASING.md` § 7). A limit is raised in the open, with the run that needed it, never to get a run green.

**Not done.** Most `ci.yml` jobs also have no `timeout-minutes`; that is a separate change, sized from each job's
history, since a CI job, unlike a release, is re-run on every push.

Pages: `operations.md` (release section), `features/published-node.md`, `what-is-proven.md` (binary provenance).
