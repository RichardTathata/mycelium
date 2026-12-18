## [2026-12-18] ingest | Two never-compiled modules removed (#1036)

`src/agent/signal_ops.rs` had no `mod` line since 2f7d5491 (June 2026), so its `GossipAgent::route_to` was never
built; `src/agent/consensus_ops.rs` held only a module doc. Both are deleted. `route_to` was
`consensus().suggest_leader` followed by `mesh().request(.., SignalScope::Individual(leader), ..)`, both public, so
an embedder composes the same in two calls.

Pages: `architecture/layers-and-crates.md` (Layer III row cites `consensus_handle.rs`); `docs/operations/rbac.md`
no longer names `route_to` among the transient listeners. Closed plans that name the files are left as records.
