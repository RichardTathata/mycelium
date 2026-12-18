## [2026-12-18] ingest | the maintainer's decisions on SR1, SR3 and the inbound re-append question

The maintainer accepted the recommendations put to him on 2026-12-18: ten decisions (SR1 three, SR3 six, the WAL one).

- **SR1 and SR3 are buildable** (`docs/plans/external-security-review-2026-12-17.md`, rev 0.3). SR1: skillrunner's
  `/mgmt` closed; `gw.extra_routes_auth` an id resolving *enforced* under the default-closed layer, required by both
  secure profiles in the same MINOR (§233); SR1 before CR6 (one line in CR6's entry). SR3: the ids
  `host.component_bounded`, `host.component_no_ambient`, `host.install_signed`, and the two `stem.activation_*` ids
  moved to the core-declared form and required (§234); a 60 s deadline cap; the memory cap the operator's, in
  `[hosts]`, the signed `mem_bytes` honoured only downward; the clocks and randomness grant stated, not narrowed; a
  late `Provisioner::new` refused under a profile that requires the host ids, warned and counted otherwise.
- **Inbound re-append** (the question the 2026-12-17 flake-lane entry and #1030 reported): a received record the store
  classifies `AlreadyCurrent` or `Superseded` is not to be re-appended to the WAL. Not built; recorded in
  [runtime-invariants](../architecture/runtime-invariants.md) §Persistence.
  The build first enumerates every path that applies a record without its WAL append landing (a received record's
  `append_inbound` dropped under `async`/`os`, a local `append_try`, a poisoned writer, the spawned evidence append,
  a failed `append_sync`; counted in `dropped_appends` except a writer that has gone). The periodic snapshot (`snapshot_body`) repairs those
  anyway, so a later copy's re-append only narrows the crash window before it.
- SR3's memory cap is bounded above 0 and at most 4 GiB (the lead's decision); `mem_bytes = 0` means not declared; an
  entry above the cap is refused at election. The two `stem.activation_*` ids read *not_applicable* off a stem.
- **SR2 is buildable**, decided by the lead under the maintainer's delegation (a test, no behaviour change).

Updated: [runtime-invariants](../architecture/runtime-invariants.md) (§Persistence).
