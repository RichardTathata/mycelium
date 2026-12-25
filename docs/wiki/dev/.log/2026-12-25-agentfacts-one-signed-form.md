## [2026-12-25] ingest | One signed form for AgentFacts; an anchor must name its form

#1104's refusal, for 3.0 (`deprecations.md` §265). An AgentFacts document or field has one signature, over RFC 8785, and a
verifier tries no other form; a trace anchor that does not name `"form":"raw"` is refused by its own reason. Durable
points:

- **A two-form window leaves code behind that only the window needed**: the board's choice between the stored and the
  verified value, a lenient decode of an absent signature, a counter of old records. All went with the form.
- **With the old counter gone, nothing counted a refused record**, so one was added by kind
  (`mycelium_agentfacts_records_refused_total`), undecodable fields included; a node whose keys are unknown is not judged
  and not counted.
- **How a bare integer of 2^53 or more in verified bytes reads does not arise**: signer and verifier share one rule, and
  `a_bare_integer_beyond_2_53_never_appears_in_verified_bytes` shows it over the double range.
- **The seal keeps its `form`** with one form left: without the name, an old anchor would read as a changed run.
- Other digests over `serde_json` text that remain: `mycelium-commitment`'s four signed records and the digests over them
  (typed structs with no float), and the node's `config_digest`.
- **A verified body still has to be the key's.** Both field readers discarded the key, so a genuine field copied under
  another name was read, and one under another spelling of its node (`:07946`) had its own board entry: a node id parses
  from more than one text, so a path is compared as text. An older value of the same field put back at its own key is
  still read within the TTL; pinned, not closed.
- **A writer's `serde_json` has no depth limit and a reader's does** (127), and the limit applies to the whole body: a
  field that parses alone can make the board that carries it unparseable. The signer checks the body its reader will parse.
- **The key a document is verified under is not the key it names inside** unless the verifier compares them; it does now.
- **A packed HLC has no RFC 8785 number form** (it is past 2^53): `mycelium-reason`'s observation body, now RFC 8785,
  writes it as hex.

Pages: `owner-signed-records.md`, `docs/features/agentfacts.md`, `docs/features/reason-router.md`,
`docs/features/knowledge-layer.md`, `docs/features/client-certificates.md`, `what-is-proven.md`.
