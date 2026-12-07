## [2026-12-07] ingest | #868: the mints test's provider shared the gateway's starved runtime; SWIM declared peers Dead

The 12.8 s stop and the unanswered client in `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`
were root-caused to SWIM false positives under runtime starvation: `BecameDead` evicts the data writer and the control
lane, dropping the cancel's copies. The provider now runs on its own runtime in every `pair`-based test of
`call_cancel_tests.rs`, and the mints test queues its burst until every mint has begun or half the `slow` tool's run less F has passed (a floor of F's worth, else a starvation failure). This does not close #868: a gateway starved by
its own flood can still declare a healthy provider Dead (the open product fix: a local-health-aware failure detector).
Page: [testing](../testing.md) § "Two in-process nodes on one runtime share its starvation".
