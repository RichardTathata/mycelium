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

**The gate:** R7 refuses a literal in the band (underscores allowed) in a port context.
- `NodeId::new(host, N)` and `SocketAddr::new(ip, N)`, with the next four lines joined so a call rustfmt splits is
  seen.
- A `…port…` name (as a word; not `report`) given the number by `=` or as a struct field (`bind_port: N`,
  `http_port: Some(N)`).
- A `u16` binding, or a `process::id()`-derived line.
- `127.0.0.1:N`, or a literal formatted into `"…127.0.0.1:{}"`.
- An env default `("PORT_BASE", N)`, an address tuple, or `--port N`.

`//` comments are cut first. It reads `.rs` only; R6 reads `.sh`, `.yml` and `.yaml`. In any other file, a
harness port literal is not read.

Still missed:
- a bare argument (`start_node(20000)`);
- an array, or a range (`for p in 20000..20010`);
- a name with neither `port` nor `u16` on its line;
- a `port:` field split from its value;
- a port computed at run time.

**#914's review (four low findings, fixed in the PR):**
- The first R7 required `=`, so the struct-literal form passed. So did a `NodeId::new` split over lines, or with a
  non-literal host.
- Four of R7's ten patterns could be deleted with the self-test still green. Each pattern now has a plant only it
  matches, and deleting any one of the eleven fails the self-test.
- `refusing_port`'s bind-check was a `std` bind of 127.0.0.1. That sets `SO_REUSEADDR`, and on macOS it succeeds
  beside a `0.0.0.0` listener, which then accepts the connect meant to be refused. Both copies now probe `0.0.0.0` and
  `[::]` without `SO_REUSEADDR` (socket2, as private PR #37 did). This is pinned by
  `a_port_a_wildcard_listener_holds_is_not_refusing` in `test_util` and in `writer.rs`. Both failed first on the old
  probe: "port 15700 is held on 0.0.0.0, and the probe called it free".
- Two follow-ups:
  - The test holds its wildcard listener on an OS-picked port, kept for the whole check. Held on a refusing-band
    port, another test's `refusing_port` could dial it and connect.
  - The joined `SocketAddr::new` read stops at the call's closing paren. It had flagged `wait(x, 20_000)` on the
    next line; that case is now a clean self-test file.

**Evidence:** origin/main's gate passes a planted `NodeId::new("127.0.0.1", 19_995)`; the branch's gate names it
(rc 1) and passes once it is removed. The branch's gate on origin/main names the 41 lines; on the branch none. The
`--self-test` plants 21 R7 shapes and one clean file of near misses: buffer sizes, timeouts beside a `port` binding,
`report_interval: 20_000`, a split call whose band number is not its port, a comment, and refusing-band identifiers.

Page updated: [testing.md](../testing.md) § Ports.
