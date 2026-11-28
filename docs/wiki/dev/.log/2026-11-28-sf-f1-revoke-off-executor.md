## [2026-11-28] ingest | SF-F1: a revocation waits for its fold off the executor

`revocation::revoke_key` ends with `refresh_through`, a synchronous wait (`yield_now` between asks) for a fold that
started after its write. Its callers on the executor — `gw_identity_revoke` (`src/agent/http/compliance.rs`) and the
async `GossipAgent::rotate_identity_on_compromise` — now run it in `spawn_blocking`. Enumerated with
`git grep -n 'refresh_through\|refresh_answers\|run_for(\|revoke_key\|revoke_identity_key' -- src`: no other HTTP
handler reaches the wait; `change_roots` asks `refresh_answers` in a loop with `tokio::task::yield_now().await` between
asks (each ask is one bounded fold, not a spin); the background folds (`refresh`, `client_cert::refresh`) run one
pass on their task, as before. The general lore: a synchronous wait on another thread's progress never runs on a tokio
worker.

Pages: none. Outside the wiki: `CHANGELOG.md`, the doc of `GossipAgent::revoke_identity_key`.
