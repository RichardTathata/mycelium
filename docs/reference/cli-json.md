# What the commands print as JSON

Add `--format json` to a command of `mycelium`, and it prints one JSON document that a program can read. Its `schema` says what it is. `declare` prints one document for each event, each on a line of its own.

- **The document is on stdout, and nothing else is.** Messages and logs go to stderr.
- **A refusal prints no document.** Wrong options, a file that cannot be read, a key that would be overwritten: you get a message on stderr and an exit code that is not 0.
- **A finding prints a document, and the exit code is 1.** `doctor` does this when the node would not start, `wire-check` when it finds an error, `test --faults` when a test fails.
- **`declare` reports refusals as events**, on stdout and with exit code 1. Only wrong options give none.
- An option without its value is refused with exit code 2. It is never left out silently. `--help` prints to stderr, with exit code 0.

## What you can rely on

Within a version, such as `mycelium.tls/1`, **a document only grows:**

- New fields can come, new events, new words in a field that names one of several, and longer lists. **Your program passes over what it does not know.**
- No field goes away, or gets another name or another type. A field that is never `null` stays so.
- No word gets another meaning.

Anything else makes a new version, `/2`, and an entry in [what is deprecated](../guide/deprecations.md).

Do not check what you get with [`declaration.schema.json`](declaration.schema.json). It refuses fields that it does not know, because it is there for our own tests.

## Which command prints what

| Command | `schema` | An example |
|---|---|---|
| `doctor` | `mycelium.doctor/1` | its fields are those of [`Doctor`](../../src/doctor.rs) |
| `wire-check` | `mycelium.design/declaration/1` | its form is [`declaration.schema.json`](declaration.schema.json) |
| `rules` | `mycelium.rules/1` | [the rules](rule-catalogue.json) |
| `test --faults` | `mycelium.test-faults/1` | [a report](../../tests/fixtures/pilot-kit/faults.json) |
| `explain <file>` | `mycelium.explain/1` | [all targets](../../tests/fixtures/cli/explain.json), [one target](../../tests/fixtures/cli/explain-target.json) |
| `explain --correlation <id>` | `mycelium.closure/1`, with `view: "chain"` | [a run](../../tests/fixtures/cli/explain-correlation.json) |
| `explain --closure <hash>` | `mycelium.closure/1`, with `view: "closure"` | [complete](../../tests/fixtures/cli/explain-closure.json), [with something missing](../../tests/fixtures/cli/explain-closure-missing.json) |
| `declare`, also with `--watch` | `mycelium.declare/1`, one line for each event | [declared](../../tests/fixtures/cli/declare.json), [refused](../../tests/fixtures/cli/declare-refused.json), [others](../../tests/fixtures/cli) |
| `tls ca`, `issue`, `commit`, `renew`, `revoke`, `pin`, `show` | `mycelium.tls/1` | [a CA](../../tests/fixtures/cli/tls-ca.json), [for a node](../../tests/fixtures/cli/tls-issue-node.json), [for a client](../../tests/fixtures/cli/tls-issue-client.json), [renewed](../../tests/fixtures/cli/tls-renew.json), [others](../../tests/fixtures/cli) |
| `identity revocations`, `revoke`, `carry` | `mycelium.identity/1` | [the list](../../tests/fixtures/cli/identity-revocations.json), [revoked](../../tests/fixtures/cli/identity-revoke.json), [carried](../../tests/fixtures/cli/identity-carry.json) |
| `authority keygen`, `remove-member`, `capability-policy`, `sign-again`, `show`, `carry` | `mycelium.authority/1` | [a key](../../tests/fixtures/cli/authority-keygen.json), [a removal](../../tests/fixtures/cli/authority-remove-member.json), [a policy](../../tests/fixtures/cli/authority-capability-policy.json), [signed again](../../tests/fixtures/cli/authority-sign-again.json), [carried](../../tests/fixtures/cli/authority-carry.json) |
| `skills list`, `get <name>` | `mycelium.skills/1` | [the list](../../tests/fixtures/cli/skills-list.json), [one guide](../../tests/fixtures/cli/skills-get.json) |
| `dev consent approve`, `revoke` | `mycelium.dev.consent/1`, one line for each request. They always print JSON | its fields are those of [`Answer::line`](../../src/dev_consent.rs) |

The examples are also our tests: [`tests/cli_json.rs`](../../tests/cli_json.rs) runs the commands and compares every field. In them, `"<ms>"`, `"<sha256>"`, `"<days>"`, `"<contains:…>"` and names such as `${OUT}` stand for what is different in each run.

## `mycelium explain <decisions.jsonl> --format json` — `mycelium.explain/1`

Why a node did what it did, from its file of decisions.

| Field | What is in it |
|---|---|
| `file` | the file, as you named it |
| `targets` | one for each thing decided on, in the order in which they first appear: `{target, steps}` |
| `rules` | each rule that was used, `{id, summary}`. `summary` is `null` without `--catalogue` |
| `counts` | `records`, `targets`, `unattributable`, `indeterminate`, `inputs_truncated`, `inputs_dropped`, and `unparsed`: lines that could not be read |
| `dropped` | a sentence that says where to see what was never written to the file |

A step has `seq`, `node`, `rule`, `rule_revision`, `trigger`, `outcome`, `reason`, `effect`, which may be `null`, and:

| Field | Meaning |
|---|---|
| `reads` | what the rule looked at: `source`, `value`, `provenance`, `truncated` |
| `unattributable` | it looked at something that came from other nodes or was sampled. Played again, a difference need not be the rule's fault |
| `indeterminate` | some of what it looked at was not kept, so nobody can say |
| `inputs_truncated`, `inputs_dropped` | how much was shortened or not kept. 0 if the file does not say |

## `mycelium explain --correlation | --closure … --format json` — `mycelium.closure/1`

What belongs to one run, or all that led to one record. `view` is `"chain"` or `"closure"`.

In both:

| Field | What is in it |
|---|---|
| `files` | each file: `path`, `kind` (`journal` or `trace`), `records`, `unparsed`, `duplicates` (the same records as in an earlier file), and `dropped`. `dropped: null` means that nobody said, and not that it is none |
| `records` | each with `mark`, `source`, `file`, `index` (its place in the file), `hash`, `kind`, `at_ms`, `node`, `enforcement_point`, `correlation`, `operation_id`, `attempt_id`, `parent`, `parent_held` and `summary` |
| `order` | how the records are ordered, and how far to trust each source |

`mark` says how we know that a record belongs here. `captured`: it says so itself. `reconstructed`: it names the same operation **and** the same attempt as one that says so. `parent_held` says if one of the files has the record before it, and is `null` if there is none.

A chain has `correlation` and `counts`: `records`, `captured`, `reconstructed`, `unattributable_in_files` (without any id), `other_correlation`, and `other_attempt` (the same operation, another attempt, and so not counted in).

A closure has in each record also `depth`, and `boundary`: here the chain goes on in another fleet. And it has:

| Field | What is in it |
|---|---|
| `root`, `root_found` | the record you asked for, and if a file has it. If not, `records` is empty and `root_cited_by` says who names it |
| `root_parent_missing` | what came before the root, if no file has it |
| `holes`, `hole_reason` | records that are named and that no file has: `{hash, cited_by}` |
| `fleet` | if you gave the files of all nodes: `journals`, `fleet` (your `--fleet`), `nodes_named`, `journal_nodes`, `complete` |
| `counts` | `records`, `files`, `boundaries`, `holes` |

`complete` is `true` when there is a file from every node that is named, and from at least as many as `--fleet` says. It is `false` when one is missing, and `null` when you did not say how many there are.

## `mycelium declare --format json` — `mycelium.declare/1`

Each line has an `event`. With `--watch`, a round that changes nothing prints nothing.

| `event` | When | Fields |
|---|---|---|
| `declared` | the node took it | `gateway`, `units`, `skills`, `not_enforced` (what the node says it does not enforce), `warnings` |
| `refused` | the check of your files found an error. Nothing was sent | `errors`, `report`, `previous_stands` (what you declared before still holds) |
| `rejected` | the gateway refused one unit. What it had before stays, and the others were sent | `unit`, `error`, `not_enforced`, `warnings` |
| `error` | a round was not finished: no permission, no answer, or a skill that failed. The next round tries again | `error` |
| `heartbeat_lost` | the node could not be told that you still want it. If it has forgotten the unit, the next round declares it again | `error`, with each unit. *kept* means that the unit still holds |
| `retracting` | you pressed Ctrl-C | `declarations`: how many will be taken back |
| `retracted` | after that | `retracted`, `skills_deleted`, and what did not work: `failed` (`{unit, handle, error}`), `skills_failed` (`{skill, error}`) |

A gateway that is down, or answers 408, 429 or 5xx, gives an `error` and not a `rejected`. What could not be taken back ends by itself, when its time is over.

## `mycelium tls … --format json` — `mycelium.tls/1`

**No key and no certificate is ever in a document**, only paths and fingerprints. `command` says which command it was. `warnings` says so if other users of the machine could write into the directory. `spki_sha256` is the fingerprint of the public key in
a certificate, the one that `tls pin` prints.

| `command` | Fields |
|---|---|
| `ca` | `cert`, `key` (the path: this file stays where it is), `spki_sha256`, `fleet_id` |
| `issue`, `kind: "node"` | `node`, `cert`, `key`, `spki_sha256`, `ca_cert`, `ca_spki_sha256`, `fleet_id` |
| `issue`, `kind: "client"` | `principal` (`token:{issuer}/{name}`), `issuer`, `name`, `cert`, `key`, `spki_sha256`, `client_file` (public: it names the client and the fleet), `fleet_id` |
| `issue`, `kind: "consent"` | `principal` (`consent:{issuer}/{name}`), `issuer`, `name`, `grade`, `grade_source: "operator"` (a person said so, and no node can check it), `cert`, `spki_sha256`, `client_file`, `fleet_id`. There is no `key`, because none was written |
| `commit` | `commitment` (the one file that you copy to the nodes), `successor_cert`, `successor_key` (the path: it stays), `successor_spki_sha256`, `fleet_id` |
| `renew` | `certificates`, each with `from` and `outcome`: `renewed`, `kept` or `refused`. Then, as it applies, `to`, `names`, `ended_ms`, `ends_ms`, `first_issued_ms`, `reason` |
| `revoke` | `node`, `revoked_key`, `kind`, `cut_off_ms`, `revocation` (the path of the file to carry to a node) |
| `pin` | `cert`, `spki_sha256` |
| `show` | `path`, `files`, and `problem` if the files do not belong to one fleet |

In `show`, each of `files` has a `path` and a `kind`: `ca`, `node`, `client`, `consent`, `certificate`, `commitment`, `key`, `client_key`, `issue_list` or `other`. What does not apply is left out:

| Field | Meaning |
|---|---|
| `refused` | why Mycelium does not take this file |
| `names`, `fleet_id`, `generation`, `key_id` | for whom it is, in which fleet, under the how-manieth CA, and the key |
| `endorsement` | `valid`: the CA beside it vouches for the key. `unchecked`: that CA is not there |
| `issued_by`, `first_issued_ms`, `not_after_ms`, `days_left` | who issued it, since when this key is known, and how long it lasts |
| `replaced` | `true`: there is a newer key for this name |
| `issued_keys` | in the list of what was issued: how many |
| `fleet_id_claimed` | `true`: this CA says itself that it follows another. Only the file `ca-commit.pem` of the one before proves it |

`show` exits with 1 if a file is `refused` or there is a `problem`, and prints the document all the same. It does not check that a certificate comes from the CA beside it.

## `mycelium identity … --format json` — `mycelium.identity/1`

| `command` | Fields |
|---|---|
| `revocations` | `revocations`, `removed_members`, `fleet_id`, `node` (who answered), `listed_at_ms` |
| `revoke` | `revoked_key`, `stolen_since_ms` |
| `carry` | `revocation` |

A revocation has `node`, `revoked_key`, `kind` (`stolen` or `retired`), `cut_off_ms` (from when on the key counts for nothing), `cut_off` (the same as a clock stamp), `written_ms`, `revoked_by` and `reason`, which may be `null`.

## `mycelium authority … --format json` — `mycelium.authority/1`

| `command` | Fields |
|---|---|
| `keygen` | `directory`, `authority` (what you write into the list of each node), `fleet_id` |
| `remove-member`, `capability-policy`, `carry`, `show` | `record` |
| `sign-again` | `authority` (the new one), `records` |

A record has `says` (`member_removed` or `capability_policy`), `reason`, `issued_at_ms`, `authority`, and `can_be_undone`, which is `false` for a removal. A removal names the `node` and its `keys`, a policy the `capability` and the `required_roles`. `file` is where it was written. After
`carry` there are also `in_force` and `stored`.

## `mycelium skills … --format json` — `mycelium.skills/1`

The [guides for coding agents](../features/agent-guide.md) that are in the program.

| `command` | Fields |
|---|---|
| `list` | `skills`, each `{name, about}` |
| `get` | `name`, `about`, `text`: the whole guide in Markdown |

If there is no guide of that name, the exit code is 2, and the message names those there are.
