## [2026-12-12] ingest | ER36: diagnostics and counters that misled an operator (engineering review, tier 3)

- **Shape of the family:** a figure or message compared with another, or read as a cause, that did not mean what its
  reader took it to mean. Nothing ran wrongly, except Seatbelt's availability, which only changes the refusal's name.
- **Rule worth keeping — classify from a typed outcome, never from an error's text.** The activation hook read
  `command_timed_out` and `reference_not_placed_yet` by substring from messages that embed a command's stderr tail or a
  path (R14-07 and its sibling). The runner now returns `RunFailure { timed_out, message }` and the render
  `RenderFailure { not_placed, message }` (`mycelium-wasm-host/src/activation.rs`); the public `run`, `run_with_env`,
  `render` and `run_confined` keep their `String` errors.
- **A counter counts what succeeded.** `WasmHost::instantiations()` and `compiles()` were incremented before the work
  (R20, and its `compiles` sibling); now after it.
- **A list and a count named "connected" read different things.** `connected_peers()` now reads
  `WriterEntry::connected` (R11-09); `cached_connections` / `gossip_peers_connected` stay "live writers", dialling ones
  included, and their docs say so. The federation gate's traces leg sees connections held when it reads.
- **A total beside a total.** A cross-group timeout's `quorum_required` is the sum of each group's quorum, beside
  `votes_last_ballot`'s sum of accepts (R11-08); every cross-path timeout reports it, the early ones included.
- **Show the whole requirement.** `impl Display for CapFilter` (constraints, `schema_id`, `max_age`; not the ranking)
  names a required capability in `RequiredCapabilityMissing` and the guardrail report (R12-09).
- **Progress reports bytes in hand,** not the catalogue's `size_bytes` hint (R12-08, R21).
- **Ask the platform, not the filesystem.** Seatbelt's availability is a launch of `/usr/bin/true` under an allow-all
  profile, once per process — `sandbox-exec` existing is not enough inside another sandbox (R15-02, R16).
- **R19:** the unranked-departure warning names a late `prov-shed` mark as a third cause.
- **R27's metrics items** (into ER36) were already delivered by #902 in v2.42.0; closed on that evidence.
- Pages: `docs/operations/metrics.md`, `docs/operations/diagnostics.md`, `docs/operations/capability-lifecycle.md`,
  `docs/features/{confined-activations,declared-activation,guardrails}.md`, `deprecations.md` §213, the plan's ER36
  closure.
