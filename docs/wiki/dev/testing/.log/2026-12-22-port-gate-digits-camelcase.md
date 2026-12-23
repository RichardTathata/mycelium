## [2026-12-22] ingest | The port gate missed `PORT2` and camelCase port names (#1094)

- **Mechanism:** R8's `PORT_SEG` was `(?<![^\W_])(?i:port)(?![^\W_])`. Both lookarounds refuse every letter and every
  digit, so a digit after `port` (`PORT2`, `port2`) and a letter of either case before it (`gossipPort`,
  `httpPortBase`) both escaped; case played no part. R7's `PORT_NAME` (`\b(?:\w*_)?(?i:port)\w*`) needed `\b` or `_`
  before `port`, so it missed the camelCase form too (digits already passed it).
- **Fix:** `PORT_SEG` reads `PORT`/`Port`/`port` with no letter on either side (a digit or `_` may follow), or a
  camelCase `Port` after a lowercase letter or digit with no lowercase letter after it; R8 still does not read
  `report`, `REPORT`, `Export`, `ports`, `maxPorts` or `portal`. `PORT_NAME` adds a camelCase `[a-z]\w*(?=Port)`
  prefix; R7, as before, reads any name in which `port` starts the name or follows `_`, whatever follows (`ports`,
  `portal`), and its camelCase reading is as wide (`maxPorts`, `reportPort`). The script's docstring lists, per rule,
  what is not read: `HTTPPort` and `httpPORT` (both rules), `GossipPort` (R7). The issue's suggested `(?<![a-z])`
  lookbehind would have missed `gossipPort` (the character before `Port` is a lowercase letter) and read `REPORT` and
  `Export` as port names.
- **Fail-first:** with the new plants and clean lines but the old matchers, the self-test named exactly the four new R8
  plants and `r7_camel_port.rs` as unnamed. Planted `(?<![a-z])(?i:port)(?![A-Za-z])`: the two camelCase plants go
  unnamed and the R8 clean file is named; planted `(?i:port)(?![A-Za-z])`: the clean file is named five times.
- **Review round 1 (#1095):** R8's name-given-N pattern missed a typed `let gossip_port: u16 = N` (R7's sibling
  already took the type), and its default pattern missed `unwrap_or(Nu16)`, `unwrap_or_else(|| N)` and
  `unwrap_or_else(|_| "N".into())`. Both widened; the four new plants were seen unnamed first. A closure with a body
  block and a computed default stay unread, stated.
- **Review round 2:** `unwrap_or(57500_u16)` escaped: EPH's lookahead refused any `_` after the number; it now refuses
  only `_` and a digit. A cast (`57500 as u16`) and `String::from("57500")` stay unread, stated; a port-named `let`
  of any type is read (names, not meanings).
- **Tree:** the wider matchers find no new site on `main` (16 sites before and after: R8 13, R2 3).

Pages: none rewritten; `dev/testing/testing.md` § Ports says only that R8 refuses such a literal, which stays true.
