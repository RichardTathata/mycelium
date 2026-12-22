## [2026-12-22] ingest | The port gate missed `PORT2` and camelCase port names (#1094)

- **Mechanism:** R8's `PORT_SEG` was `(?<![^\W_])(?i:port)(?![^\W_])`. Both lookarounds refuse every letter and every
  digit, so a digit after `port` (`PORT2`, `port2`) and a letter of either case before it (`gossipPort`,
  `httpPortBase`) both escaped; case played no part. R7's `PORT_NAME` (`\b(?:\w*_)?(?i:port)\w*`) needed `\b` or `_`
  before `port`, so it missed the camelCase form too (digits already passed it).
- **Fix:** `PORT_SEG` reads `PORT`/`Port`/`port` with no letter on either side (a digit or `_` may follow), or a
  camelCase `Port` after a lowercase letter or digit with no lowercase letter after it. `PORT_NAME` adds a camelCase
  `[a-z]\w*(?=Port)` prefix. Still not read: `report`, `REPORT`, `Export`, `ports`, `maxPorts` (in R8), `portal`; and,
  stated in the script, `HTTPPort` and `httpPORT`. The issue's suggested `(?<![a-z])` lookbehind would have missed
  `gossipPort` (the character before `Port` is a lowercase letter) and read `REPORT` and `Export` as port names.
- **Fail-first:** with the new plants and clean lines but the old matchers, the self-test named exactly the four new R8
  plants and `r7_camel_port.rs` as unnamed. Planted `(?<![a-z])(?i:port)(?![A-Za-z])`: the two camelCase plants go
  unnamed and the R8 clean file is named; planted `(?i:port)(?![A-Za-z])`: the clean file is named five times.
- **Tree:** the wider matchers find no new site on `main` (16 sites before and after: R8 13, R2 3).

Pages: none rewritten; `dev/testing/testing.md` § Ports says only that R8 refuses such a literal, which stays true.
