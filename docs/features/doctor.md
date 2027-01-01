# Doctor

## What it is

`mycelium doctor` is the [readiness report](../guide/00-concepts.md#doctor) without a node: what `start()` would print
and whether it would refuse, from a configuration file and the environment alone. It runs the node's own preflight and
profile check and takes the same [guarantee report](../guide/00-concepts.md#guarantee-report) over a node that is built and
never started, so it binds no port, creates no directory and attaches nothing. The text form counts the guarantees by
state, names the enforced ones on an `enforced:` line, and lists each one not enforced with its reason. Every guarantee
line also names its row of the [shared-responsibility matrix](../operations/shared-responsibility-matrix.md#from-a-doctor-line-to-its-row)
(`→ matrix: …`; the enforced ones grouped under one `enforced → matrix:` line per row), or `no row` with the reason, so
a state leads to who holds the control; the JSON form carries the same row per guarantee as `matrix`. It also prints the
[effective configuration](../guide/00-concepts.md#effective-configuration) — every field as loaded, after defaults,
file and environment, with its source named: the layer that **set** it, read from the file's own keys and the
`GOSSIP_*` variables that are set, so a field written at its default value is `file` and an override equal to the
value already there is `env`; a tuning
field at its auto value prints that value, the node derives the running one — and shows a secret as `set` or
`unset`, never its value. It names the file's **unknown keys** — keys the configuration does not read, misspelt or a
newer release's — by dotted path on an `unknown keys (N, ignored …)` line (JSON `unknown_keys`); they refuse nothing,
as the node itself only warns about them at load (`deprecations.md` §221). It names the set **unknown `GOSSIP_*`
environment variables** the same way, on an `unknown environment variables (N, ignored …)` line (JSON
`unknown_env_vars`), and what a start would warn of (`warnings`). `--format json` is one document on stdout,
schema `mycelium.doctor/1`, with the logs on stderr.

## When to use it, and when not

- **Use it when** you are about to start a node from a configuration and want the refusal, if any, before the node
  runs, with the profile's unmet guarantees named in `start()`'s words; or when you want to see which of a field's
  values won, and where it came from.
- **Not when** the node attaches an evaluator, a journal or an audit sink in code: `mycelium doctor` sees what the
  `mycelium` binary sees, which attaches none. An embedder runs `run_attached` with its own attaching function instead,
  or reads its own `guarantee_report()` after attaching. **A stem** runs `mycelium-stem --doctor` (`stem_doctor`, the
  stem's own attachment from its unit): `mycelium doctor` does not read the unit, so it reads the `host.*` and
  `stem.activation_*` guarantees `not_applicable` and can say *would start* for a stem that `mycelium-stem` refuses
  under `secure-single-domain` rev 8 or `secure-multi-domain` rev 4. Two journals `start()` would refuse are
  checked, so `doctor` names their refusal in `start()`'s words: the audit head journal
  (`{base_path}/{node}/audit/head.journal`, when `[tls]` and `[persistence]` are set, in a `compliance` build; stage
  `preflight`, field `persistence`, #1074) is only read; `[authority]`'s epochs journal is read and checked for
  writing (an existing file opened for append and closed, or a probe file created and removed in the nearest existing directory above a missing one).
  Run `doctor` as the node's own user: a permission error on either journal reads as a refusal that `start()`, run as
  that user, would not make. Other unreadable persisted state
  (the WAL and snapshot) is found only by opening the directory, which `doctor` does not do; that refusal stays with
  `start()`.

## Turn it on

This feature is turned on in code.

- [`run`](../../src/doctor.rs) — loads the three layers (defaults, the file, the environment), validates, builds the
  node without starting it, and runs the same functions `start()` runs.
- [`run_attached`](../../src/doctor.rs) — the same, with the embedder's attaching function applied to the node before
  `preflight()`, so what a program attaches in code is what the report reads and the refusal is that program's
  `start()`'s; the two-domain scaffold's `doctor` is this ([`templates/two-domains`](../../templates/two-domains/README.md)).
  The node is still never started, but the attaching function runs as written: a journal it opens is opened.
- [`preflight`](../../src/agent/lifecycle.rs) and [`profile_check`](../../src/agent/lifecycle.rs) — `start()`'s own
  refusal chain and profile check, extracted so `doctor` calls them rather than copies them.
- [`effective_fields_present`](../../src/doctor.rs) with a [`Presence`](../../src/doctor.rs) — the per-field source,
  by which layer set the field: the file's keys ([`file_keys`](../../src/doctor.rs)) and the fields of the set
  `GOSSIP_*` variables ([`GossipConfig::ENV_OVERRIDES`](../../mycelium-core/src/config.rs), held equal to
  `apply_env_overrides` by `env_overrides_table_names_every_variable_read`). [`effective_fields`](../../src/doctor.rs)
  compares values only and cannot see a layer that set a field to the value it already had (engineering review ER46).
  A table the file writes with no keys — an empty `[tls]` — is written in the file: writing it turns that section on,
  so every field under it reads `file`, though each holds its default. (`[persistence]` is never empty: it needs
  `base_path`; with only that key, its other fields read `file` too — the table is the file's.)
- [`GossipConfig::parse_file_text`](../../mycelium-core/src/config.rs) — the file layer, parsed as `load_from_file`
  parses it, with the keys [`GossipConfig::unknown_keys`](../../mycelium-core/src/config.rs) finds; `doctor` reports
  them as `unknown_keys` (`doctor_names_the_files_unknown_keys`).
- [`GossipConfig::unknown_env_vars`](../../mycelium-core/src/config.rs) — the set `GOSSIP_*` variables no reader
  consumes (`ENV_OVERRIDES` and `ENV_READ_ELSEWHERE` are the known set); `doctor` reports them as `unknown_env_vars`
  (`doctor_names_the_unknown_env_vars`; `tests/cli_json.rs`' `doctor_names_an_unknown_gossip_env_var`), and
  `every_gossip_env_var_read_in_the_workspace_is_known` holds the known set to the workspace's readers.
- [`MATRIX_ROWS`](../../src/doctor.rs) and [`matrix_row`](../../src/doctor.rs) — each core guarantee's row of the
  shared-responsibility matrix, which every guarantee line names; `scripts/check-pilot-kit.py` holds it equal to the
  matrix page's table.
- [`persistence`](../reference/configuration.md#persistence) — the one field `doctor` inspects on disk, read-only.
- `the_doctor_names_an_unreadable_audit_head_journal_and_opens_nothing` ([`src/doctor.rs`](../../src/doctor.rs)):
  a head journal entry that does not decode is the refusal `start()` gives, through both doors (`run` and `run_attached`), and the
  file is left as it was.
- `doctor_names_the_refusal_start_would_give`, in [`src/doctor.rs`](../../src/doctor.rs): runs `doctor` and
  `start()` over the same configuration under `secure-single-domain` and compares the words.

## See it work

No runnable example exists: the [example index's capability matrix](../../examples/README.md#the-capability-matrix)
has no row for this feature. The end-to-end runs are tests in [`src/doctor.rs`](../../src/doctor.rs):
`doctor_names_the_refusal_start_would_give` (the same words as `start()`),
`a_table_this_build_cannot_enforce_is_a_refusal_naming_the_feature` (a token table in a build without `compliance`),
`a_missing_persistence_directory_is_reported_and_not_created`,
`the_doctor_names_an_unreadable_audit_head_journal_and_opens_nothing` (a corrupt audit head journal, in `start()`'s
words), `the_effective_configuration_names_each_fields_source`,
`a_field_the_file_sets_to_its_default_value_is_the_files`, `the_source_is_the_layer_that_set_the_field_not_a_value_comparison`
(and, against the binary, `doctor_names_the_layer_that_set_a_field_even_at_the_same_value` in
[`tests/cli_json.rs`](../../tests/cli_json.rs)),
`a_secret_is_shown_as_set_and_never_its_value`, `a_credential_bindings_source_names_are_redacted` and
`every_top_level_field_is_in_the_configuration_reference_table`, `every_core_guarantee_names_its_matrix_row` and
`doctor_names_each_guarantees_matrix_row` (each line names its matrix row), and
`the_doctor_over_an_attached_node_reads_its_attachments_and_starts_refusal` (the doctor over a program's attachments). The command itself is documented in
[get a node and start it](../operate/get-and-start-a-node.md#ask-before-you-start).

## What it guarantees, and what it does not

- `doctor` adds no guarantee of its own; it reports the ones in the [guarantee catalogue](../reference/guarantee-catalogue.md)
  as the node would resolve them, with `started` reading false.
- It says what this build and this configuration would do; it cannot say `enforced` for a guarantee the catalogue
  marks `not_verifiable_here`, and `run` cannot see an attachment made in code (`run_attached` can). The persistence directory's
  `read-only` is its mode bits, not an access check.
- **Changed with it:** `GossipConfig::validate()` no longer creates `persistence.base_path` as its early check; it
  reads the nearest existing ancestor instead, and `start()` creates the node's directory as before
  ([deprecations § 57](../guide/deprecations.md#57-validate-no-longer-creates-the-persistence-base-path-2370-adopter-surface-x1)).
- **Changed with it:** a field's source is the layer that set it, not the layer whose value differs
  ([deprecations § 171](../guide/deprecations.md#171-doctor-names-the-layer-that-set-a-field-not-the-layer-whose-value-differs-2410-engineering-review-er46));
  an option given without its value is a usage error, exit 2
  ([§ 172](../guide/deprecations.md#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47)).
- The plan row is [`adopter-surface.md`](../plans/adopter-surface.md) X1; the source by presence is the engineering
  review's ER46 ([plan](../plans/external-engineering-review-2026-11-26.md)).

### Why a start is refused

`start()` refuses rather than run degraded, each as `InvalidField` naming the
setting — the full list, by `field`:

| `field` | Refused when |
|---|---|
| `gateway_named_tokens` / `gateway_scoped_tokens` / `oidc` | set in a build without `compliance` (it would ignore them and run an open gateway) |
| `tls` / `gateway_tls` | set in a build without `tls` (it would run plaintext) |
| `gateway_consent_principals` | set in a build without `gateway` and `tls`, or in a build that reads no consent certificate while the grade OID is provisional (it would accept the table and admit no consent decider) |
| `http_port` / `gateway_tls` | set in a build without `gateway` (it would run no gateway) |
| `oidc` | the issuer, or a configured `jwks_uri`, is not on a non-empty `egress.allow_hosts` |
| `audit_sink` | an audit sink is attached (`compliance`) without `[tls]` — nothing would be sealed |
| `gateway` | the gateway cannot bind its port or load its certificate |
| `http_addr` | the gateway binds a non-loopback address with no credential model (no token, no token table, no `[oidc]`) and `gateway_allow_unauthenticated` is unset |
| `persistence` | unreadable state; a second owner of the directory, or a failed startup snapshot; a directory that cannot be created — `docs/operations/deployment.md` § *Persistence start refusals* |
| `profile` | a guarantee the configured profile requires is unmet; the message names each |
| `http_addr` / `bind_address` | not a valid IP address |

## Go deeper

- Runbook: [get a node and start it](../operate/get-and-start-a-node.md#ask-before-you-start) and the
  [production-readiness checklist](../operations/production-readiness.md), whose node-level items `doctor` answers.
- Reference: [the configuration reference](../reference/configuration.md) (the fields and their sources) and the
  [guarantee catalogue](../reference/guarantee-catalogue.md).
- No guide chapter and no design record; the plan row is the record.
- Code: [`src/doctor.rs`](../../src/doctor.rs), [`src/agent/lifecycle.rs`](../../src/agent/lifecycle.rs),
  [`src/main.rs`](../../src/main.rs).
