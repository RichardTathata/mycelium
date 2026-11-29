## [2026-11-28] ingest | ER11: the agent's own records go to the WAL — the enumeration

R7-03 with R12-03, R8-04 and ER10-F1 (`docs/plans/external-engineering-review-2026-11-26.md` ER11). The invariant is
*apply to the store, then hand the record to the WAL*. A local write that skips the WAL is not only lost on an abrupt
exit: the snapshot scans the whole store, so it can **catch an earlier value whose later change the WAL never saw**, and
replay then restores the earlier value (R12-03's "a completed task's state reverts").

**The enumeration (rule 1).** `grep -rn -A12 "apply_and_notify\(_reporting\)\?(" src mycelium-core/src`, test modules set aside: every
`apply_and_notify(` / `apply_and_notify_reporting(` call with no `wal` / `append_*` call within twelve lines — 20 sites in
`src/`, 9 in `mycelium-core/src/`. The plan's "about forty" counted the local-gossip sites
(`grep -rn "local_kv_wire_msg(\|make_kv_wire_msg(" src` — 25) as well; every one of those is in a function below. Then
classified by what a stale replay of the key does:

| Site | Writes | Class | Done |
|---|---|---|---|
| `state_machine.rs` `write_kv_and_signal` | `agent/{n}/state` | should persist — a task's state, no refresher, unaged (R12-03) | **WAL'd** |
| `state_machine.rs` `write_counter_kv` | `agent/{n}/task/{id}/turn·calls` | should persist — the budget counters beside the state | **WAL'd** |
| `state_machine.rs` `write_policy_kv` | `agent/{n}/policy` | should persist — written on construction and `set_policy` only (R8-04 rides) | **WAL'd** |
| `http/overlay.rs` `gw_overlay_log_append` | `log/{s}/{hlc}/{n}` | should persist — application data; `KvHandle::append` (`kv_set`) appends | **WAL'd** |
| `http/overlay.rs` `gw_overlay_log_compact` | tombstones under `log/{s}/` | should persist — `compact_log` (`kv_delete`) appends | **WAL'd** |
| `http/overlay.rs` `gw_overlay_consistent_set` | the key after its commit | should persist — `consistent_set` (`kv_set`) appends | **WAL'd** |
| `mycelium-core` `kv_persist.rs` `HeldKey::withdraw` / `Drop` | a successor's value or the tombstone (`tools/`, and every refresher's key) | should persist — the first write (`register_written`) is appended, so the withdrawal must be or replay restores a withdrawn value (ER10-F1) | **WAL'd** |
| `mailbox.rs` `tombstone` | the consumed event's delete | should persist (R7-03) | already WAL'd by ER1 — not redone |
| `capability_ops.rs` `write_opacity_key` / `clear_opacity_key` | `sys/load/{self}/req-…` | soft state, re-derived by the requirement watcher; see finding F1 | left |
| `emergent_groups.rs` `write_opaque` / `clear_opaque` | `sys/load/{self}/grp-req-…` | soft state, as above | left |
| `opacity.rs` `manage_opacity_gated_ctx` GoOpaque / GoTransparent | `sys/load/{self}/{kind}` | soft state, the governor's own mark; finding F1 | left |
| `emergent_groups.rs` `write_provide` | `gcap/{g}/…/{self}` | meant soft state: re-asserted every `GCAP_REASSERT_INTERVAL`, aged at read (`CapEntry::is_fresh`) | left |
| `emergent_groups.rs` exit tombstones of `gcap/` | the projection's delete | meant soft state: the value it deletes is aged at read | left |
| `emergent_groups.rs` `emit_membership` | `grp/{g}/{self}` (emergent groups) | soft state re-derived from capabilities; admission is local (`signal_boundary`), so a replayed stale key admits nothing; finding F2 | left |
| `mycelium-core` `kv_persist.rs` persist loop's tick | `cap/`, `req/`, `svc/`, … re-asserts | meant soft state: refreshed every tick, aged at read | left |
| `consensus.rs` `kv_set_returning`, `kv_delete`, `set_async`, `release_envelope` | consensus records | not a gap: each returns the update and every caller appends it (`wal_try`, `persist_sync`, `release_envelope_try`) | — |
| `mycelium-core` `connection.rs` `apply_inbound` | inbound records | not a gap: `apply_inbound_then_append` appends | — |
| `mycelium-core` `ops.rs` `kv_set_requiring_sync` | the strong path | not a gap: persist-first by design (`append_sync` before the apply) | — |
| `mycelium-core` `persistence.rs` `do_snapshot` lowering | `sys/load/{self}/persistence` | local only; finding F3 | left |
| `lib.rs` `wire_frame_apply` | — | the fuzz harness, not production | — |

**Findings (not fixed here; each needs more than a WAL record):**
- **F1.** The node's own opacity marks (a requirement's, a group requirement's, the governor's) are read **unaged** by
  `is_self_opaque` (`src/agent/opacity.rs`, by design — they are transitions). A snapshot taken while one is raised
  restores it after an abrupt exit, and the new process, which did not raise it, never lowers it. A WAL record of the
  lowering narrows this but does not close it (a crash while raised leaves the same state). The fix is a sweep of the
  node's own replayed marks at start.
- **F2.** `grp/{g}/{self}` written by emergent membership can replay stale the same way; admission is local
  (`signal_boundary`), so peers forward group signals to a node that no longer admits them — bounded waste, not a
  wrong delivery.
- **F3 (inference, not reproduced).** `do_snapshot` raises `sys/load/{self}/persistence` before it scans the store,
  so the snapshot holds the mark raised, and its lowering is applied only. After an abrupt exit, replay restores the
  raised mark; `defer_snapshot_on_self_opacity` ages it, `is_self_opaque` does not, so the node may read itself opaque
  (`is_overloaded`, `SelfDegraded`) until its next snapshot lowers it.

**R8-04.** `AgentPolicy::state_timeouts` keys are written in `ExecutionState::to_kv_str`'s form (a JSON key must be a
string; serde's derived form of `Invoking { tool }` is not one, and the whole policy went unpublished). Unit states'
keys are unchanged. Tests: `the_state_machines_records_survive_an_abrupt_exit`,
`a_policy_with_a_timeout_on_a_data_state_is_published_and_reads_back`, `a_tools_withdrawals_reach_the_wal`,
`the_log_doors_writes_survive_an_abrupt_exit` — all seen failing first.
