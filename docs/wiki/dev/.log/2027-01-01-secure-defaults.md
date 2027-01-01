## [2027-01-01] ingest | what a node refuses at its start

- `guarantee::mesh_exposure` and `needs_memory` are pure over the configuration and what is attached; `preflight` refuses, so the doctor does too.
- Loopback is read from IP addresses alone: a `NodeId` and `bind_address` hold nothing else. `0.0.0.0` is not loopback, and a remote bootstrap peer
  reaches out as a listener does.
- A bearer does not close `/a2a`; only an evaluator does. The open gateway's waiver is the one that covers it.
- SWIM put nodes of another fleet among the peers, which quorums without a fixed electorate are counted from. It takes a node now when
  `trusted_keys` holds one for it (`SwimState::set_member`). A forged report of a death still lowers the count: `what-is-proven`.
- `owner_only::close_all` closes everything below its directory, so its caller asks `anothers` first.
- `cargo clippy --lib --tests` has `tls` now; the line that finds code dead without it is `--no-default-features --features cli,gateway,consensus`,
  without `--tests`, since the dev-dependencies turn `tls` on.
