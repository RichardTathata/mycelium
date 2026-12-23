## [2026-12-22] ingest | R7 missed a band port with a type suffix (#1096)

- **Mechanism:** R7's `BAND` ended in `(?![\d_])`, meant to stop a longer number (`20_000_000`) matching; it also
  refused the `_` of a separated suffix, so `cfg.bind_port = 20000_u16;` escaped every R7 pattern. Separately, the
  `SocketAddr::new(ip, N)` pattern required `\s*,?\s*\)` straight after the digits, so any suffix (`20000u16` too)
  escaped it whatever the lookahead said. #1095 had fixed the first half for R8's `EPH` only.
- **Fix:** `BAND` takes `EPH`'s lookahead, `(?!\d|_\d)`: a suffix may follow, more digits after a `_` may not. The
  `SocketAddr::new` pattern allows a `u16` suffix before the close; not `\w*`, which
  would weaken #914's stop at the call's closing paren. Durable rule: BAND and EPH share one suffix rule, and a
  pattern that needs a terminator after a literal must allow `(?:_*u16)?` before it.
- **Fail-first:** with the three new plants (`src/r7_suffix_underscore.rs`, and `SocketAddr::new` with `20000u16` and
  `20_000_u16`) and the new clean file but the old matchers, the self-test named exactly the three plants as unnamed.
  Old lookahead alone: the `_u16` plants fail; no `SocketAddr` suffix group alone: both `SocketAddr` plants fail; a
  loose `(?!\d)` lookahead: the clean file (`20000_000`, `1_000_000`, `20_000_000`) is named.
- **Not read, stated in the script:** a cast (`SocketAddr::new(ip, 20000 as u16)`).
- **Review round 1 (#1121):** the first fix's `(?:_?u16)?` missed `SocketAddr::new(ip, 20000__u16)` (valid Rust),
  which the other R7 routes read through the new lookahead; the group is now `(?:_*u16)?`, and the plant was seen
  unnamed first. R8's `unwrap_or(N)` default pattern had the same `(?:_?u16)?` group and missed
  `unwrap_or(57500__u16)`; it is `(?:_*u16)?` too, with a plant seen unnamed first.
- **Tree:** 16 sites before and after, none added or lost.

Pages: none rewritten; `dev/testing/testing.md` § Ports states R7 at the rule level, which stays true.
