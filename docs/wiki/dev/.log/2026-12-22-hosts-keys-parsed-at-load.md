## [2026-12-22] ingest | a `[hosts]` key that is not an Ed25519 key is refused at load (#1086)

- **The invariant:** one unit file, one reading. wire-check and a stem are two readers of the same promise, so a
  `[hosts]` key — every entry of `trusted_publishers`, `operator_publishers`, `trusted_reviewers` and every
  `publisher_namespaces` key — is parsed strictly in `NodeCapabilityConfig::validate` (`parse_publisher_key`,
  `src/capability_config.rs`) with the stem's rule and wording, and refused by field name otherwise. Every loader
  inherits it: wire-check, `test --faults`, `mycelium declare`, `units/declare`, the stem and its SIGHUP reload.
- **The bug family:** a lenient parser that never fails (`PublisherKey::parse` keeps a non-key as `Unparsed(String)`)
  plus a comparison by value made two equal placeholders one "key". Any comparison over such a parser needs a strict
  gate in front of it; `the_load_time_key_parser_agrees_with_publisher_key_parse` pins where the two agree (all but
  white space and a `+` sign, which only the lenient one takes).
- **Closes** the gap the 2026-09-30 X2 log recorded ("`wire-check` never parses the key"): the co-op fixture's
  placeholders, kept on purpose by the engineering review's record because no stem ran the fixture, are now real test
  keys. wire-check also counts no placeholder binding or reviewer in a `Unit` built in code (`admits_publisher_for`,
  `names_a_reviewer`, `src/wire_check.rs`).
- **Not done here:** `PublisherKey::parse` (`src/agent/host_policy.rs`) delegating to the strict parser, and the stem's
  and `mycelium-artifact`'s own parsers, which still accept `+f` and byte-slice the hex (a multi-byte character in 64
  bytes panics) — #1130.
- Pages: `docs/guide/deprecations.md` §252; `docs/features/unit-files-and-wire-check.md` and its registry entry
  (`links = ["unit:[hosts]"]`); `docs/reference/unit-file.md` § `[hosts]`.
