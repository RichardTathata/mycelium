# 2027-01-01 — a held opacity mark is renewed

- The governor's mark, a requirement's and a group requirement's were stamped once; peers count a mark only while its stamp is young, so a
  node full for longer than the reader's bound read as free. Found by a docs writer, by reading.
- Whoever holds a mark stamps it again every `opacity::mark_renewal_ms`. Updated: `architecture/runtime-invariants.md`,
  `docs/features/opacity.md`. Tests: `src/full_mark_tests.rs`.
- A group's definition is the fleet's: a stop of its definer wrote a tombstone after the flush, at home only. Now a stop leaves it, and a handle
  dropped while the node runs retracts it synchronously. Tests: `src/group_definition_tests.rs`; `docs/features/governed-membership.md`.
- `GET /stats` is completed from `SystemStats`' own serialization, so a new field is served without being added; `TaskCtx::system_stats` reads it
  without the agent (`NodeLoops`). Dead loops are on `/health` and `/metrics` too. `mycelium doctor` starts no node, so it cannot say them.
