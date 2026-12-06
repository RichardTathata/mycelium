## [2026-12-05] ingest | Engineering review §9 low batch, Rust half: figures that name what they count; two quota and catalogue fixes

The engineering review of 2026-11-26, §9 "Low — one batch", its Rust items (R23, R24, R25's gauge, R27 ×3).

**A figure names what it counts, and nothing more** (deprecations §188–§191). Four `/metrics` and `/stats` figures
said more than they measured: the entry figure counted tombstones in four places and not in a fifth (now live entries
everywhere, with `store_tombstones` / `gossip_store_tombstones` beside it — but not on the gossiped `sys/health/` record, whose
one reader compares live entries: a wire field nothing reads is not added); the latency "histograms" were summaries, because the Prometheus recorder
exports a `histogram!` with no buckets configured as a summary (now `prometheus_builder` lists every `histogram!`);
the staleness gauge read `0` — "fresh" — when it was unknown (now no sample: the recorder cannot unset a gauge, so the
scrape leaves it out); and the write counters missed every writer that applies to the store directly (now
`mycelium_core::ops::count_local_write`, called where each local write is applied). The durable finding for the
counters: **a counter belongs where the effect happens, not in the verbs that happen to exist** — the direct
`apply_and_notify` writers outnumbered the counted verbs.

**R23.** A reservation that outlives a failed write must come back to what is on disk, not to zero: `Held::disk_len`
in `mycelium-reason`'s blob account. A write that adds nothing is never refused by a quota.

**R24.** "Newer replaces older" is decided by the record's own stamp, not by arrival order (`RemoteResolver::observe`).

Pages: `dev/operations.md` (`/stats`). Outside the wiki: feature pages `metrics-and-tracing.md`, `reason-router.md`;
`metrics.md`, `observability.md`, `diagnostics.md`; the Grafana dashboard; `deprecations.md` §188–§191; `CHANGELOG.md`.
Left: `connected_peers` not reading `WriterEntry.connected` (ER36's note; a topology API, not a metric).
