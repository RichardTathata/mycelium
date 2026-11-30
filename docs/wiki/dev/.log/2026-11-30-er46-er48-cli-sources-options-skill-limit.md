## [2026-11-30] ingest | Bucket T (ER46–ER48): doctor's sources by presence, one option-value rule, skillrunner's limit

Engineering review rounds 23–28, bucket T. Three CLI/binary defects with one shape: **a tool that infers what it was
told from what it sees.** `doctor` named a field's source by diffing values, so a layer that set a field to the value
already there (a file key at its default, an override equal to the file) was attributed to the layer below; the source
is now read from presence — the file's keys and the set `GOSSIP_*` variables via `GossipConfig::ENV_OVERRIDES`, a table
a test holds equal to `apply_env_overrides` (ER46). Every hand-rolled option parser took a value with `next()` and
several dropped a missing one, so `wire-check … --library` ran without the library; one rule now holds in
`src/main.rs` (`option_value`, `secret_value` for tokens), `mycelium-artifact`, `mycelium-stem` and `skillrunner`: no
value, or a `--` option in its place, is exit 2 naming the option (ER47; with it `tls`/`dev` `--help` exit 0, DOT node
ids by kind and escaped, a partial rule catalogue linking only rules it holds; found building it,
`mycelium-artifact verify` of a path with no manifest created the directory and read `ok`, now refused — and, on
#862's review, `list` and the store-URL forms of both too; `-` and one letter reads as an option, a negative number does not). `skillrunner` built
`Semaphore::new(usize::MAX)`, past tokio's `MAX_PERMITS`, and panicked after advertising; omitted is now no limit
without a semaphore, `0` and past `MAX_PERMITS` are refused at load, and the limit is built before the advertisement
(ER48). The durable rule: **validate a declared bound where it is loaded, before anything is promised to the mesh.**

Pages: `dev/operations.md` (§ `mycelium doctor`). Outside the wiki: feature pages `doctor.md`, `skills.md`,
`unit-files-and-wire-check.md`, `rule-catalogue-and-decision-trace.md`, `signed-catalogue.md`, `stem.md`;
`operations/diagnostics.md`; `reference/cli-json.md`; guide 05 and `reference/skillrunner.html`; `deprecations.md`
§175–§178; `CHANGELOG.md`; the plan's §9 bucket T closure.
