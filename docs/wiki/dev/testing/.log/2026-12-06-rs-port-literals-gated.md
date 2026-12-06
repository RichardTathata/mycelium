## [2026-12-06] ingest | #904: port literals in `alloc_port`'s band in `.rs` files; now gated (R7)

**The gap.** #901's gate (`scripts/check-port-release.py`) refused hard-coded ports in 16000..32000 in scripts,
workflows and compose files (R6), not in `.rs` files. That band is `alloc_port`'s. Because the node's listener sets
`SO_REUSEADDR` + `SO_REUSEPORT`, a listener hard-coded there and an `alloc_port` caller in another test process can
both bind the same number silently; a dialled ghost there can be turned live.

**Enumerated:** `git grep -n -P '(?<![\w.])(1[6-9]_?\d{3}|2\d_?\d{3}|3[01]_?\d{3})(?![\d_])' -- '*.rs'`, kept to port
contexts, then the new rule's own scan of origin/main: 41 lines. Beyond #904's list, the grep found the
tuple-space companion's nine pid-derived listener bases (#904 named one), underscored `20_000 + i` / `21_000 + i`
`NodeId`s in `emergent.rs` and three hand-copied allocators in `tests/` (`% 16_000` seeded off the pid).

**Fixed, by role:**
- **Listened on** → `alloc_port`, one call per listener (no `base + 1`). `three_arm_workdist`'s `PORT_BASE` default
  moved to 11500, inside its runner's band.
- **Dialled ghost** → `test_util::refusing_port`, new in the root crate's `test_util` beside `alloc_port`; the same
  rule as `writer.rs::refusing_port` (the core cannot depend on the root crate, so that copy stays).
- **Identifier only** (a `NodeId` never dialled, a KV key's node segment) → a literal in the refusing band. Should
  anything dial it, the connect is refused. Seven `lib_tests` sets (25000–27600) were on live nodes whose own
  `alloc_port` number could have equalled one of them.
- The three hand-copied allocators now include `tests/support/ports.rs`.

**The gate:** R7, one line at a time, a literal in the band (underscores allowed) in a port context: `NodeId::new`,
an assignment to a `…port…` name, a `u16` binding, a `process::id()`-derived line, `127.0.0.1:N` or a literal
formatted into `"…127.0.0.1:{}"`, an env default `("PORT_BASE", N)`, an address tuple, `--port N`; `//` comments
are cut first. Not caught: a port computed at run time, or held in a name with neither `port` nor `u16` on its line.

**Evidence:** origin/main's gate passes a planted `NodeId::new("127.0.0.1", 19_995)`; the branch's gate names it
(rc 1) and passes once it is removed. The branch's gate on origin/main names the 41 lines; on the branch none. The
`--self-test` plants 12 R7 shapes and one clean file of near misses (buffer sizes, timeouts beside a `port` binding,
a comment, refusing-band identifiers).

Page updated: [testing.md](../testing.md) § Ports.
