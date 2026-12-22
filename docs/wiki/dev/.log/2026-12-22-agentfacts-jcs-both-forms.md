## [2026-12-22] ingest | AgentFacts signatures verify over RFC 8785 as well as the legacy form; the trace anchor hashes RFC 8785

**What (#933, `deprecations.md` §248):** the AgentFacts edge document, each gossiped AgentFacts field and the
`mycelium-reason` trace anchor signed or hashed `serde_json`'s rendering and re-rendered it to verify. The root crate
now exports its one RFC 8785 implementation (`mycelium::canonical_json`, `canonical_json_exact`). AgentFacts readers
verify JCS first and the legacy form only where its bytes differ, counting legacy-only verifications
(`legacy_form_verified`); signers still sign legacy. The trace anchor hashes JCS with the HLC as a hex string, names
`"form":"jcs"` in its sealed detail, and `verify_anchor` checks a run against the latest verified anchor record.
Pages touched: `owner-signed-records.md` (the `facts/` row).

**Durable knowledge:**
- **Readers move before signers.** A signer can promise only its own bytes; a reader on the older release accepts one
  form. Changing the signed form is three releases: readers accept both (legacy counted), signers switch, legacy
  refused (counted first) — the §241 pattern. Signing the new form first breaks every older reader, including
  fetchers in other domains no operator here upgrades.
- **RFC 8785 is not injective on integers beyond 2^53.** It writes `9007199254740993` as `9007199254740992`, so bytes
  that bind a value a reader acts on must refuse such an integer literal (`canonical_json_exact`), or a value can be
  swapped under a signature that still verifies. A float is written distinctly whatever its magnitude, so the exact
  form refuses integer literals only (unlike `holds_unsafe_integer`, the SDKs' line, which also refuses integral
  floats ≥ 2^53).
- **A packed HLC is past 2^53** (about 1.1e17): hashed as a JSON number under JCS, neighbouring stamps collide. Write
  it as its 16-digit hex string, the log key's form.
- **JCS and `serde_json` differ for ordinary values**, not only large floats: `2.0` → `2` / `2.0`, `1e15` →
  `1000000000000000` / `1000000000000000.0`. A legacy count therefore counts real traffic (any integral float).
- **Try the cheap form once.** Rendering both forms and verifying once where the bytes agree keeps the board's read
  path at one Ed25519 check per key for most fields; forms are the outer loop, keys the inner.
- **A form named in a sealed record is read from the verified record**, never from a caller's string: a rewritten
  anchor record fails its signature and is not read.
