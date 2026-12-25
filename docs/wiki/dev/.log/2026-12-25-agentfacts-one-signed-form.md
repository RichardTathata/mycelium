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
  (typed structs with no float), `mycelium-reason`'s knowledge-record body (it can hold a float), and the node's
  `config_digest`.

Pages: `owner-signed-records.md`, `docs/features/agentfacts.md`, `docs/features/reason-router.md`, `what-is-proven.md`.
