# The CLI's JSON documents

Every `mycelium` subcommand an agent or a script reads takes `--format json` and prints one JSON document on stdout
(`declare`: one per line), named by a `schema` id. Its logs go to stderr, so stdout parses as a whole. A refusal — a
usage error, a file that does not load, a key that would be replaced without `--force` — is a message on stderr and a
non-zero exit, with nothing on stdout. **`declare` is the exception:** what a tick decides is an event, so a
declaration `wire-check` refuses (`refused`), a unit the gateway refuses (`rejected`), a gateway that refuses the
watch itself or does not answer (`error`) and a retraction it does not confirm (`retracted` with `failed`) are lines on
stdout with exit 1; only a usage error leaves its stdout empty.

**An option that takes a value and has none is a usage error** in every subcommand (engineering review ER47): the
option last on the line, or followed by another option — `--…`, or `-` and one ASCII letter (`-c`, `-h`); a negative
number and a lone `-` are values — exits 2 with `<option> needs a value` on stderr and nothing on stdout — never a run without the value (a trailing `wire-check … --library` once checked without the
library). A bearer token (`--token`) may begin with `--`; only a missing one is refused. `--help` on any subcommand,
`tls` and `dev` included, prints the usage on stderr and exits 0.

## The contract: additive within a version

Decided by the maintainer on 2026-11-12, for every `mycelium.*/N` id this page lists — `doctor/1`, `test-faults/1`,
`rules/1`, `design/declaration/1`, `explain/1`, `closure/1`, `declare/1`, `tls/1`, `identity/1`, `audit/1`, `authority/1`, `skills/1` — and every later
one:

- **Within `/N`, a document only grows.** A field may be added — to the document, to an object inside it, or as a new
  `declare` event. No field is removed, renamed or given another type; a value that could be `null` stays nullable,
  and a field that could not does not become so.
- **A reader ignores what it does not know**: an unknown field, and an unknown `declare` event. A reader that refuses
  an unknown field is not reading this contract.
- **A set of values and a list may grow too** (stated 2026-11-18, with `wire-check`'s third call shape): within `/N`
  a string field that names one of a set — a finding's `kind`, a call shape's `operation`, an event's name — may take
  a value it did not take before, and an array may hold more items than it did. A reader treats a value it does not
  know as it treats an unknown field, and does not rely on an array's length. A value is never renamed or given
  another meaning.
- **A breaking change is a new version**: `/N+1`, announced with an entry in
  [`deprecations.md`](../guide/deprecations.md) saying what changed and how a reader moves.
- [`declaration.schema.json`](declaration.schema.json) is **not a reader's validator**: it says
  `"additionalProperties": false` throughout, so it refuses a field this contract allows to be added. It pins today's
  shape for the repository's own gate (`tests/declaration_schema.rs`) and moves in the PR that adds a field; a reader
  validating `wire-check`'s document with it must expect that, or validate only the fields it reads.
- The goldens pin today's fields exactly, so an added field changes a golden in the PR that adds it — in the open,
  as this contract requires — and a removed or renamed one fails it.

| Command | Schema | Golden(s) |
|---|---|---|
| `mycelium doctor --format json` | `mycelium.doctor/1` | none; its fields are [`Doctor`](../../src/doctor.rs)'s |
| `mycelium wire-check --format json` | `mycelium.design/declaration/1` | [`declaration.schema.json`](declaration.schema.json) |
| `mycelium rules --format json` | `mycelium.rules/1` | [`rule-catalogue.json`](rule-catalogue.json) |
| `mycelium test --faults --format json` | `mycelium.test-faults/1` | [`tests/fixtures/pilot-kit/faults.json`](../../tests/fixtures/pilot-kit/faults.json) |
| `mycelium explain <trace> --format json` | `mycelium.explain/1` | [`explain.json`](../../tests/fixtures/cli/explain.json), [`explain-target.json`](../../tests/fixtures/cli/explain-target.json) |
| `mycelium explain --correlation <id> … --format json` | `mycelium.closure/1`, `view: "chain"` | [`explain-correlation.json`](../../tests/fixtures/cli/explain-correlation.json) |
| `mycelium explain --closure <hash> … --format json` | `mycelium.closure/1`, `view: "closure"` | [`explain-closure.json`](../../tests/fixtures/cli/explain-closure.json), [`explain-closure-missing.json`](../../tests/fixtures/cli/explain-closure-missing.json) |
| `mycelium declare [--watch] --format json` | `mycelium.declare/1`, one line per event | [`declare.json`](../../tests/fixtures/cli/declare.json), [`declare-refused.json`](../../tests/fixtures/cli/declare-refused.json), [`declare-watch-*.json`](../../tests/fixtures/cli) |
| `mycelium tls ca\|issue\|commit\|renew\|revoke\|pin\|show --format json` | `mycelium.tls/1` | [`tls-ca.json`](../../tests/fixtures/cli/tls-ca.json), [`tls-issue-node.json`](../../tests/fixtures/cli/tls-issue-node.json), [`tls-issue-client.json`](../../tests/fixtures/cli/tls-issue-client.json), [`tls-renew.json`](../../tests/fixtures/cli/tls-renew.json), [`tls-revoke.json`](../../tests/fixtures/cli/tls-revoke.json), [`tls-pin.json`](../../tests/fixtures/cli/tls-pin.json), [`tls-show.json`](../../tests/fixtures/cli/tls-show.json) |
| `mycelium identity revocations\|revoke\|carry --format json` | `mycelium.identity/1` | [`identity-revocations.json`](../../tests/fixtures/cli/identity-revocations.json), [`identity-revoke.json`](../../tests/fixtures/cli/identity-revoke.json), [`identity-carry.json`](../../tests/fixtures/cli/identity-carry.json) |
| `mycelium audit verify\|note\|branch --format json` | `mycelium.audit/1` | none; `verify`'s fields are [`EvidenceReport`](../../src/agent/audit_evidence.rs)'s |
| `mycelium authority keygen\|remove-member\|capability-policy\|sign-again\|show\|carry --format json` | `mycelium.authority/1` | [`authority-keygen.json`](../../tests/fixtures/cli/authority-keygen.json), [`authority-remove-member.json`](../../tests/fixtures/cli/authority-remove-member.json), [`authority-capability-policy.json`](../../tests/fixtures/cli/authority-capability-policy.json), [`authority-sign-again.json`](../../tests/fixtures/cli/authority-sign-again.json), [`authority-carry.json`](../../tests/fixtures/cli/authority-carry.json) |
| `mycelium skills list\|get <name> --format json` | `mycelium.skills/1` | [`skills-list.json`](../../tests/fixtures/cli/skills-list.json), [`skills-get.json`](../../tests/fixtures/cli/skills-get.json) |
| `mycelium dev consent approve\|revoke …` (always JSON on stdout; the prompt goes to the terminal) | `mycelium.dev.consent/1`, one line per request | none; its fields are [`Answer::line`](../../src/dev_consent.rs)'s, asserted by [`tests/dev_consent_cli.rs`](../../tests/dev_consent_cli.rs) |

`tls issue --node --force` adds `replaced_key` where it writes over a node's certificate: the public key it replaces, as
`mycelium identity revoke --key` takes it.

The `explain`, `declare` and `tls` rows are identity-and-lifecycle N3, and `skills` its N5. Their goldens are checked by
[`tests/cli_json.rs`](../../tests/cli_json.rs), which runs the built binary: every object's keys, every array's length
and every value must equal the golden's. A value that differs between runs is written in the golden with the run's own
directories and gateway as `${CA}`, `${OUT}` and `${GATEWAY}` (and the guide's text as `${GUIDE}`), compared exactly once substituted; a fingerprint of a
fresh key as `"<sha256>"`, which the test cross-checks against `tls pin`; and a free-text report or error as
`"<contains:TEXT>"`, a number of days as `"<days>"`, and a time in the last hour as `"<ms>"`. A field added, dropped or renamed fails there.
`--format text` (the default) prints what each command printed before.

## `mycelium explain <decisions.jsonl> --format json` — `mycelium.explain/1`

The text form's explanation ([`explain_json`](../../mycelium-core/src/decision.rs)).

- `file` — the trace, as given.
- `targets` — in first-seen order, each `{target, steps}`; a step is the record's `seq`, `node`, `rule`,
  `rule_revision`, `trigger`, `outcome`, `reason`, `effect` (`null` where the record has none — the text's `-`),
  `reads` (each input's `source`, `value`, `provenance`, `truncated`), `unattributable` (it read a gossiped or sampled
  input), `indeterminate` (every input it shows is seam-covered and it dropped some, so a replay cannot say whose a
  difference is — neither attributable nor `unattributable`; engineering review ER32, added within `/1`),
  `inputs_truncated` and `inputs_dropped` (the inputs the sink dropped past its bound, `completeness.inputs_dropped`;
  0 where the record does not say — the text form does not print it). A step is the record's fields, not the record:
  the record is in the trace.
- `rules` — every rule used, `{id, summary}`; `summary` is the catalogue's, or `null` without one (`--catalogue`).
- `counts` — `records`, `targets`, `unattributable`, `indeterminate` (steps marked so), `inputs_truncated`,
  `inputs_dropped` (summed), `unparsed` (lines that did not parse).
- `dropped` — a sentence: what the sink dropped is in its counters, not in this document.

## `mycelium explain --correlation | --closure … --format json` — `mycelium.closure/1`

The schema id the text form already prints at its head is kept; `view` is `"chain"` or `"closure"`
([`chain_json`, `closure_json`](../../src/closure.rs)).

- `files` — each file read: `path` as given, `kind` (`journal` or `trace`), `records`, `unparsed`, `duplicates` (an
  earlier file's records, byte for byte), `dropped` (the sink's counters from `decisions.stats.json`, `null` when not
  given — which is not zero).
- `records` — each with its `mark` (`captured`, `reconstructed`; in a closure the root without a parent is
  `captured, a root`), `source`, `file`, `index`, the full `hash`, `kind`, `at_ms`, `node`, `enforcement_point`,
  `correlation`, `operation_id`, `attempt_id`, `parent` (the full hash) and `parent_held` (whether a file holds it;
  `null` without a parent), `summary`; in a closure also `depth` and `boundary` (a federation edge: the leaf, not the
  end of the chain).
- A chain's `correlation` and `counts`: `records`, `captured`, `reconstructed`, `unattributable_in_files` (records
  with no id at all), `other_correlation`, `other_attempt` (records of the chain's operations, with no correlation,
  of an attempt no captured record names — not joined; ER32, added within `/1`). A record is *reconstructed* only
  when its `operation_id` **and** `attempt_id` are a captured record's; its `index` is its line or frame in its file.
- A closure's `root`, `root_found` (`false`: the root is in none of the files, and `records` is empty), `root_cited_by`
  (when not found), `root_parent_missing` (the root's own parent when no file holds it), `fleet` — `journals` (journal
  files with records of their own), `fleet` (`--fleet`, or `null`), `nodes_named` (every node a record names),
  `journal_nodes` (the distinct nodes a journal given holds records of), and `complete`, counted by nodes, not files:
  `false` when a node named is not among `journal_nodes` or they are fewer than `--fleet`; `true` only when every node
  named is among them and they number at least `--fleet`; `null` when every node named is covered but no `--fleet` was
  given, so the reader cannot tell — `holes` (`{hash, cited_by}`), `hole_reason` and `counts` (`records`, `files`,
  `boundaries`, `holes`).
- `order` — how records are ordered, and how far each source is trusted.

## `mycelium declare --format json` — `mycelium.declare/1`

One JSON object per line ([`event_json`](../../src/declare.rs)): once, a single line; under `--watch`, a line per
event, so the stream is JSON Lines. An unchanged tick prints nothing, as in the text form. `event` is one of:

- `declared` — `gateway`, `units`, `skills`, `not_enforced` (what the node said it does not enforce), `warnings` (a
  skill without a placeholder, and a previous handle whose retraction the gateway did not confirm).
- `refused` — `wire-check` found errors: `errors`, `report` (wire-check's text report), `previous_stands` (whether
  this watch holds an earlier declaration). Exit 1 on the first tick.
- `rejected` — the gateway refused a unit the check passed: `unit`, `error`; its previous declaration stands (since
  ER13 the new text is declared before the old handle is retracted, so nothing was withdrawn), and the rest of the tree
  is declared; a second refused unit is named in `error`; `not_enforced` and `warnings` as on `declared` (ER13,
  review round 1, additive). A gateway that is down
  or answers 5xx, 408 or 429 is an `error`, not a rejection, and the next tick tries again.
- `error` — a tick did not complete: the watch itself was refused (no credential, no scope, no gateway), a skill
  failed, or — on a tick whose declaration is unchanged — a superseded handle's retraction is still unconfirmed (it
  is tried again at every poll, with no backoff, until the gateway confirms or answers 404; ER13): `error`.
- `heartbeat_lost` — a heartbeat failed: `error`, naming each unit. A handle the node no longer knows (404) is
  declared again at the next tick; any other failure keeps the handle, marked *kept* in `error` (ER13, review round 1).
- `retracting` — Ctrl-C under `--watch`, before the retraction: `declarations`, the count about to be retracted.
- `retracted` — after it: `retracted` (the units whose DELETE the gateway confirmed), `skills_deleted` (the skill
  templates, `ns/name`, whose DELETE it confirmed; ER13, additive), `skills_failed` (`{skill, error}` for each it did
  not; exit 1) and `failed`
  (`{unit, handle, error}` for each it did not; exit 1). A failed one lapses with its lease.

## `mycelium tls … --format json` — `mycelium.tls/1`

**Paths and fingerprints only.** A document names the files written and the SHA-256 of each certificate's
`SubjectPublicKeyInfo`, read back from the file on disk; it never carries a key or a certificate body —
`tests/cli_json.rs` asserts no PEM block, no line of any file written and no hex form of a key (its DER, its seed, its raw public key) appears in the output. `command` is `ca`,
`issue`, `pin`, `commit` or `show`; `warnings` holds what `tls_writable_by_others` says about a directory another local user could
write (on stderr in the text form).

- `ca` — `cert` (`ca-cert.pem`), `key` (the path of `ca-key.pem`, which stays on this host), `spki_sha256` (the CA
  certificate's; not a pin, since no gateway presents the CA's key), `fleet_id` (64 hex digits). Every `issue` and `commit`
  document has `fleet_id` too: the CA's.
- `commit` (identity-and-lifecycle I2, additive) — `commitment` (the path of `ca-commit.pem`, the one file copied to
  nodes), `successor_cert`, `successor_key` (the path of the successor's `ca-key.pem`, which stays on this host) and
  `successor_spki_sha256`. Golden `tests/fixtures/cli/tls-commit.json`
  (`tls_commit_as_json_matches_its_golden_and_carries_no_secret`, `tests/cli_json.rs`): since the registered IANA PEN
  67762 (`deprecations.md` §196) the binary as it ships commits; until then it refused with exit 2 and no document.
- `issue`, `kind: "node"` — `node`, `cert`, `key`, `spki_sha256` (the value `tls pin` prints for this certificate,
  the one a partner pins), `ca_cert`, `ca_spki_sha256`.
- `issue`, `kind: "client"` — `principal` (`token:{issuer}/{name}`), `issuer`, `name`, `cert`, `key`, `spki_sha256`
  (the value `tls pin` prints for this certificate), `client_file` (the path of the public
  `client-{issuer}-{name}.json`: its `schema`, `principal` and `fleet_id`). Its `warnings` check the same two directories as `--node`'s.
- `issue`, `kind: "consent"` (identity-and-lifecycle I7, additive) — `principal` (`consent:{issuer}/{name}`), `issuer`,
  `name`, `grade` with `grade_source: "operator"` (the grade is what the operator was told at enrolment and vouches
  for; no node can check it), `cert`, `spki_sha256` (of the developer's P-256 key), `client_file` (the public
  `consent-{issuer}-{name}.json` that names the principal and the fleet, to send with the certificate), and no `key`: none is written.
  Golden `tests/fixtures/cli/tls-issue-consent.json`. Not issued by a shipped binary while the grade extension's OID is
  provisional ([consent certificates](../features/consent-certificates.md)).
- `show` — `path` as given, and `files`: for each certificate and key file, `path` and `kind` (`ca`, `node`, `client`,
  `consent`, `certificate`, `commitment`, `key`, `client_key`, `issue_list`, `other`), and where they apply `refused` (why Mycelium 3.0 does not take
  it), `names` (the node or principal), `fleet_id`, `generation`, `key_id`, `endorsement` (of a node's
  certificate: `valid` when the CA beside it endorsed the key, `unchecked` when that CA is not there), `first_issued_ms` (when the
  key was first certified), `replaced: true` (the issue list beside it holds a newer key for the name), `issued_keys` (of an issue
  list: how many), `issued_by`, `not_after_ms` and `days_left`. A field
  that does not apply is absent. `fleet_id_claimed: true` marks a successor CA, whose id is its own claim: only the commitment of
  the CA before it (`ca-commit.pem`) confirms it. `problem` is there when the files together are no fleet's: none is a certificate or
  a key, or they are of two fleets. **Exit 1 when a file is `refused` or there is a `problem`, with the document printed**; 2 for a path that cannot be read,
  without one. A key file is shown by its public half's id. `show` does not check that a certificate was issued by the CA
  beside it ([`tls_show.rs`](../../src/tls_show.rs)).
- `pin` — `cert`, `spki_sha256`. A CA certificate or a file with a key is refused as in the text form.

## `mycelium audit … --format json` — `mycelium.audit/1`

In a build with the `compliance` feature, as the release is; another build says so on stderr and exits 2. `command` is
`verify`, `note` or `branch`. `evidence` has no JSON form of its own: what it prints is the evidence file ([how to use them](../operations/audit.md)).

- `verify` — `holds`, and `report`: what the file shows ([`EvidenceReport`](../../src/agent/audit_evidence.rs)). **The document is
  printed for exit 0, 3 and 1**: every record stands; so they do, and the node has explained a second history; not all do, or some are
  missing. A file that cannot be read is a refusal: exit 2, nothing on stdout.
- `note` — what the gateway answered: `node`, `seq` (how far its log goes), `noted_by` (how many other nodes noted it now) and `asked`,
  each `{witness, seq, at_ms}` or `{witness, error}`. Exit 1 when `noted_by` is 0, with the document printed.
- `branch` — what the gateway answered: `ok`, `content_hash` (of the record that says it) and `waiting`: `true`, with `content_hash`
  `null`, while a node that has just started fetches its log; it says so after that.

## `mycelium skills … --format json` — `mycelium.skills/1`

The [agent guide](../features/agent-guide.md) the binary embeds ([`list_json`, `get_json`](../../src/agent_guide.rs)).
`command` is `list` or `get`. A name the binary does not serve is a refusal: stderr naming the guides there are, exit
2, nothing on stdout.

- `list` — `skills`, each `{name, about}`.
- `get` — `name`, `about`, and `text`: the guide's Markdown, whole, with the binary's release tag filled in — the
  bytes `mycelium skills get <name>` prints in the text form. It carries no path of the machine that built the binary
  and no credential (`nothing_served_names_a_machine_or_a_secret`).
