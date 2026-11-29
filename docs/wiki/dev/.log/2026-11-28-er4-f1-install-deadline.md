## [2026-11-28] ingest | ER4-F1: an install is bounded by a deadline; the HTTP source bounds each read

The follow-up ER4 named (`docs/plans/engineering-review-urgent-fixes.md`, "Found while building"): nothing bounded an
install, so since ER4's one-build-per-name guard a pull that never resolved held `{ns}/{name}` until restart.

The durable rules: **a reservation that holds a name must have a bound on how long it holds it** — the install task
races the runtime's future against a deadline on `mycelium_core::sim_seam::sleep_ms` (stream
`wasm_host.install_deadline`; a cancelled sleep records nothing, so a recording is unchanged when installs resolve in
time — an unarmed replay checks the timer on entry (`sim_seam::replay_timer`), as for every other cancellable sleep), and the deadline path is the failed-install path (`release_reservation`, token-ours only). **Dropping an
install's future does not stop work on a blocking thread**: the blob runtime's pull now checks an `abandoned` flag
between pieces and its rename into place runs on that thread, so an abandoned pull leaves no temporary file; a
component compile or a source read blocked inside one call runs to its end and is discarded (stated). **An outbound
HTTP client needs a per-read bound**, not a total one: reqwest's `read_timeout` resets on each read, so a large body
that keeps arriving is never cut off.

Default chosen: 3 600 s, `[hosts].install_deadline_secs`. Pages: none in the wiki changed (row 21's sites are
unchanged; no new lock). Outside the wiki: `docs/features/demand-provisioning.md`, `stem.md`,
`docs/reference/unit-file.md`, `docs/operations/metrics.md`, `artifacts.md`, the rule catalogue (`prov.install`
rev 2), `docs/guide/deprecations.md` §TBD-ER4-F1, `CHANGELOG.md`.
