## [2026-12-22] ingest | AgentFacts signatures verify over RFC 8785 as well as the legacy form; the trace anchor hashes its records as stored

**What (#933, `deprecations.md` §248):** the AgentFacts edge document, each gossiped AgentFacts field and the
`mycelium-reason` trace anchor signed or hashed `serde_json`'s rendering and re-rendered it to verify. The root crate
now exports its one RFC 8785 implementation (`mycelium::canonical_json`, `canonical_json_exact`). AgentFacts readers
verify JCS first and the legacy form only where its bytes differ, return the value parsed from the bytes that
verified, and count legacy-form verifications by why (`legacy_signed`, `no_jcs_form`); signers still sign legacy
(#1104 tracks the switch and the refusal). The trace anchor hashes each record's key and value bytes as stored,
names `"form":"raw"`, and `verify_anchor` checks a run against the latest verified anchor record. Pages touched:
`owner-signed-records.md` (the `facts/` row).

**Durable knowledge:**
- **Readers move before signers.** A signer can promise only its own bytes; a reader on the older release accepts one
  form. Changing the signed form is three releases: readers accept both (legacy counted), signers switch, legacy
  refused (counted first) — the §241 pattern.
- **A canonical form identifies values a typed reader does not.** RFC 8785 writes `2` and `2.0` alike, `0` and
  `-0.0`; `serde_json::Value` and `as_u64` tell them apart. So a member can rewrite a signed record into a different
  typed value under a signature that still verifies. **A reader acts on the value parsed from the bytes that
  verified**, never on the value presented beside the signature.
- **RFC 8785 is not injective on integers beyond 2^53.** Bytes that bind a value must refuse such an integer literal
  (`canonical_json_exact`); a float is written distinctly whatever its magnitude, so only integer literals are refused.
  Verified bytes are parsed as they are: a large number written as an integer reads back as the integer (reading it
  as a double, as round 1 tried, reopened the swap above 2^53 for a legacy-signed integer).
- **Where no counterparty re-renders, hash the bytes as stored.** The KV keeps a value's bytes as written and gossip
  replicates them, so a self-sealed digest over key + value bytes needs no canonical form: nothing is refused (an
  unowned run cannot be made un-anchorable by one writer's value), and no rewrite collides.
- **A counter that waits to go flat must count only what re-signing fixes.** A value with no JCS form is counted
  apart (`no_jcs_form`); the counters count verifications, a rate, not records.
- **A form named in a sealed record is read from the verified record**, never from a caller's string, and from one
  read of the stream: the latest record that *is* an anchor, so a look-alike at the same target does not hide it.
- **Check one record by its own signature, not by a chain walk over one read.** `verify_linked` sees no store and
  crosses no gap, so one lost or tombstoned earlier slot made every later record unverified. A record's signature
  covers its seq and detail, and `audit_stream` reads it only at the seq it signs, so the record alone decides.
