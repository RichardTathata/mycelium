# Developer consent certificates

## What it is

The fleet CA can certify a **developer's consent key**: a P-256 key that lives on the developer's device and decides
grants. The certificate names `mycelium-consent://{issuer}/{name}` for the principal `consent:{issuer}/{name}`, which
sits beside the service's [gateway principal](../guide/00-concepts.md#gateway-caller) `token:{issuer}/{name}` and never
replaces it. The certificate also carries a **grade**: what the enrolment said about where the key lives.
A consent principal **decides grants**: it signs a grant decision, any bearer holding `grant:relay` carries it, and
the node it is addressed to verifies it and records which key signed and the grade its certificate carries
(`signed_with`). Identity-and-lifecycle I7 builds it. This page covers the certificate and its principal, the
decision, and the developer's side for a **software** key: `mycelium dev consent`, which creates the key, shows the
request or the grant and signs what is typed. The macOS Secure Enclave key and its Swift shim are I7's last PR.

## When to use it, and when not

- **Use it when** a person, not a service, is to approve grant requests with a key the fleet CA vouches for, and the
  operator wants that authority kept apart from the person's service key.
- **Not when** the key is to sign calls, hold grants or join the mesh: a consent key does none of these (I7's
  [*Not built*](../plans/identity-and-lifecycle.md)).
- **In every build since the registered arc** (`deprecations.md` §196). The grade extension's OID is
  `1.3.6.1.4.1.67762.7.1`, under the project's registered IANA Private Enterprise Number 67762 (its sub-arcs:
  [`docs/reference/oid-arcs.md`](../reference/oid-arcs.md); [`CONSENT_GRADE_OID`](../../mycelium-core/src/tls.rs),
  [`CONSENT_GRADE_OID_IS_PROVISIONAL`](../../mycelium-core/src/tls.rs) `false`). A shipped binary issues consent
  certificates, reads them at the fold and the door, verifies a consent principal's decision, starts with a
  `gateway_consent_principals` table and runs every `mycelium dev consent` verb (CI's
  `scripts/check-shipped-consent-refusal.sh` runs the binary as it ships through each).
  - **The retired arc fails closed in every build.** Until v2.42.0 the OID was a provisional placeholder under the
    documentation PEN 32473 (RFC 5612), written only by test builds. A consent certificate carrying a grade under
    `1.3.6.1.4.1.32473.7.1` — alone, twice or beside a registered grade, which is then not read either — is no consent
    identity: the fold ignores it, the door refuses it by name (`422 consent_grade_oid_provisional`), and both count it
    (`consent_certificates_provisional` on `GET /stats`) once its chain verifies to the fleet CA; a self-signed one is
    `not_issued_by_the_fleet_ca`, uncounted. Re-issue such a certificate.
  - **The test switch stays.** The test-only feature `provisional-consent-grade` (which still compiles only with
    `--cfg mycelium_unstable_provisional_oids`, `deprecations.md` §185) now opens no OID path: it exposes the switch
    that closes the grade's gate on one thread, so the refusals behind it stay tested. The
    release workflow still refuses a tag whose builds, or a published crate's default, enable it
    (`scripts/check-release-blockers.sh`, `RELEASING.md` § 2).

## Turn it on

- On the developer's side, export the consent key's public half as SPKI PEM (`-----BEGIN PUBLIC KEY-----`). Raw X9.63
  is refused, so the input names its own algorithm ([`p256_point_from_spki_pem`](../../mycelium-core/src/tls.rs)).
  `mycelium dev consent key --issuer <issuer> --name <name>` creates a software key and writes that file
  ([`dev_cli`](../../src/main.rs), [`SoftwareConsentKey`](../../mycelium-core/src/consent_key.rs)):
  - the key is PKCS#8 in a `0600` file in a `0700` directory under the user's home:
    `~/Library/Application Support/mycelium/consent/` on macOS, `$XDG_DATA_HOME/mycelium/consent/` (default
    `~/.local/share/mycelium/consent/`) on Linux, as `consent+{issuer}+{name}+{digest}.key.p8`, where the digest is
    16 hex digits of the principal's SHA-256, so two principals that differ only in case are two files on a
    case-insensitive filesystem too. A key made by an earlier, unreleased build under a name without the digest
    is not found (`no_consent_key`): create it again. No release used that name. It is never the directory
    `dev` runs in;
  - the directory's **real path**, with every symbolic link resolved, must have no `.git` at or above it
    (`consent_dir_in_worktree`): a repository's worktree, a linked worktree, a home with a `.git` in it, and a link
    anywhere above the directory that leads into one. **Not detected:** a home tracked by a repository whose `.git`
    is elsewhere (`git --git-dir=… --work-tree=$HOME`, a bare dotfiles repository);
  - it prints where the public key is, a fingerprint of it, and **the grade that describes this key: `tty`**. Ask
    the CA's holder for `--grade tty` and nothing else: a software key is a file any process running as you can
    read. The private half is never printed. On macOS it also says that the mode is all `dev` checks, and how to
    look for an ACL;
  - a key a 2.x release made is refused (`consent_key_2x`) and left where it is: 3.0 keeps its keys under names of its own, so
    `dev consent key` makes a new one beside it. **Nothing can tell the CA's holder that a public key sent by hand is an old one**;
  - a key already there is kept (`consent_key_exists`) unless `--force`, since a new key voids the old certificate.
    A replacement is written beside the old key and renamed over it;
  - Windows is not built: no user-only ACL is set there, so `dev` keeps no key (`consent_key_platform_not_built`).
    No CI job compiles that refusal.
- On the host that holds the fleet CA's key: `mycelium tls issue --ca-dir <dir> --client <name> --consent --public-key
  <spki.pem> --grade <grade> --issuer <issuer> --out <dir> [--force]`
  ([`tls_issue_consent`](../../src/main.rs)). The grade is what the enrolment told the operator about where the key
  lives, and the operator vouches for it: one of `os_presence(macos, unbound)`, `tty` or `recording`; `service` is
  refused. The flags go with `--client` only: `--consent` with `--node` is refused before anything is written. It writes `consent-{issuer}-{name}.cert.pem`, the
  public `consent-{issuer}-{name}.json` that names the principal and the fleet, and no key file. **Send the developer both.** Issuing over an existing
  certificate needs `--force`. The issuer is the fleet's
  [`gateway_identity_issuer`](../reference/configuration.md#gateway_identity_issuer), as for a client certificate.
- Back on the developer's device: `mycelium dev consent enrol --issuer <issuer> --name <name> --cert <cert.pem>
  [--ca-dir <dir>] [--gateway <url>] [--token <bearer>]`. `dev` refuses a certificate that names another principal
  (`certificate_for_another_principal`), another key (`enrolled_key_mismatch`), **any grade but `tty`**
  (`grade_not_this_keys`), or that is not valid now by this device's clock (`certificate_expired`,
  `certificate_not_yet_valid`; a validity that cannot be read is refused too). It keeps a good one beside the key:
  the certificate alone, re-encoded, so nothing else in the file given is kept or sent on.
  `dev` signs for one fleet and reads its id from the `.json` beside the certificate, or, for a development node, from the CA
  certificate in the directory `--ca-dir` names; without it nothing is enrolled or signed (`fleet_unknown`), and `dev` never asks a
  gateway for it. With `--gateway` it
  publishes the certificate through the door below, under a bearer holding `identity:write`.
- **Once a year, enrol again.** The certificate lasts 365 days. The CA's holder makes it again with
  [`mycelium tls renew`](../operations/cert-rotation.md#once-a-year), for the same key, and the developer runs `dev consent enrol` with the new file. After the end
  `dev` refuses as `certificate_expired`.
- Upgrade every node first: an older node never reads a consent certificate, and its door refuses one
  ([`deprecations.md` §112](../guide/deprecations.md)).
- [`tls`](../reference/configuration.md#tls): a node judges a consent certificate against its CA anchor.
- [`persistence`](../reference/configuration.md#persistence): keeps a re-enrolment's supersession across a restart.
- Publish the certificate with `POST /gateway/identity/client-cert`, the door client certificates use, under
  `identity:write` in a build with `compliance` ([`gw_identity_client_cert`](../../src/agent/http/compliance.rs)). It
  answers the consent principal, the key as the point's 130 hex digits, and the grade beside `grade_source:
  "operator"`: the certificate's claim, not something the node checked.
- `the_consent_issue_flow_refuses_by_name_and_needs_force_over_an_existing_certificate`, in
  [`src/main.rs`](../../src/main.rs), runs the CLI flow.
- **To let the principal decide**, list it in
  [`gateway_consent_principals`](../reference/configuration.md#gateway_consent_principals) on the gateway its
  decisions are addressed to:

  ```toml
  [[gateway_consent_principals]]
  name = "richard"
  scopes = ["grant:issue"]
  signed_with = "tty"
  ```

  `signed_with` is required: the one consent grade this gateway accepts for the principal, the grade its certificate
  was issued at. **Re-certifying the key at another grade is two deliberate acts, in this order**: first update this
  entry at every gateway that admits the principal, then re-certify at the CA (`tls issue --grade`) and publish.
  Between the two the gateways refuse the principal's decisions (`decision_grade_not_accepted`), which is the
  fail-closed side. Done the other way round, a gateway whose entry still names the old grade has a window: one of
  its nodes that never read the new certificate, and finds only the older one at the path, still admits a decision
  at the old grade until the entry is updated.

  A consent principal's authority comes from this table and never from a named token's, so granting it gives nothing to the same
  person's `token:` principal, and removing the entry revokes the consent principal alone
  ([`decider_holds_grant_issue`](../../src/agent/http/grants.rs)). `grant:issue` is the only scope the table takes.
- **Give the policy a rule for the consent principal.** A rule for `token:{issuer}/{name}` does not admit
  `consent:{issuer}/{name}`: they are different actors. A rule may also name the grades it accepts, as a set:
  `signed_with = ["os_presence(macos, unbound)"]` in a unit file's `[[rule]]`
  ([`RuleDecl`](../../src/capability_config.rs)), or `Rule::accepting_grades` in code.
- **The decision itself** is the body the [grant](grants.md) decision routes already take, with `signed.k` the
  base64 of the key's 65-byte uncompressed point, `signed.f` the fleet's id, `signed.sig` the signature as
  [`grant/decision-consent`](../reference/signatures.md#what-a-client-and-a-supervisor-sign), and
  `signed.grade` the certificate's grade, inside the signature
  ([`grant_decision_payload`](../../src/agent/grant_decision.rs)).
- **To decide, at a terminal:** `mycelium dev consent approve --issuer <issuer> --name <name> [--gateway <url>]
  [--token <bearer>] [--ttl-secs <n>] <request>… | -` ([`answer_one`](../../src/dev_consent.rs)).
  - It takes request **ids** and nothing else: on the command line, or one per line on a piped standard input with
    `-`. `-` is refused when standard input is the terminal (`requests_from_a_terminal`): the ids and the answers
    would come from one keyboard. A line longer than 256 bytes is no id (`request_id_too_long`).
  - For each id it reads the key and its certificate again, then the request's record from the gateway (`GET
    /gateway/grants/pending`, a bearer holding `grant:read`).
  - **It checks the record against itself before it shows anything**
    ([`PromptRecord::find`](../../src/dev_consent.rs)). The arguments must hash to the digest the record names,
    which is what a grant binds: the RFC 8785 digest. The resource must be the record's tool at its node. A
    record that fails either prompts nothing (`arguments_unverified`, `record_unreadable`). So does a request whose
    arguments the record withholds (a data class the policy does not render) or cuts (over the 16 KiB rendering
    cap), and one whose arguments hold a number of magnitude 2^53 or more, which the digest does not pin exactly:
    `dev` refuses it and does not show it with a caveat, so such a request cannot be approved with `dev`.
  - It shows the record at the terminal it opens by name (`/dev/tty`). The arguments come first, cut to 400
    characters with what was cut said. The request, holder, tool, resource, digest and terms come **last**,
    directly above the question, each identifier cut to 96 characters, so they are on the screen when the answer
    is typed whatever the record holds, **on a terminal at least 80 columns wide**: `dev` does not read the
    terminal's width, and on a narrower one the first of those lines can be above the screen.
  - **Everything that is not printable ASCII is written as an escape** (`\u{…}`), in the arguments and in every
    identifier, and so is a space that follows a space. Arguments in another script are therefore shown as escapes
    and cannot be read as words. That is the price of showing nothing that reorders, hides, stacks on, or passes
    for other text, and nothing padded with blanks into rows that look like the prompt's own. Arguments filled
    with a visible character, such as dots, can still line up rows that read like those lines. They are plainly
    filled, they sit inside the arguments, and the real block is always the last thing shown.
  - Type `approve` to sign an issue (for `--ttl-secs`, default 300) or `refuse` to sign a refusal. Anything else,
    an empty line or no terminal signs nothing and sends nothing. **Whatever was typed before the prompt appeared
    is discarded**, entered or not, and the prompt says how many entered characters went.
  - It reads the record again, signs only if it still says what was shown, and sends the signed decision to the
    gateway under the same bearer (`grant:relay`). The bearer signs nothing.
  - At most 8 requests wait; one more is answered `busy` at once and never shown. Ids on the command line are all
    queued before the first prompt, so of more than 8 the rest are `busy`. `busy` is printed by `dev` only: the
    requesting agent learns nothing until its request lapses. Any member can keep a request from being prompted,
    by writing a second record under its id (`ambiguous_request`) or rewriting its arguments or resource
    (`arguments_unverified`, `record_unreadable`): availability only.
  - Run one `dev` per terminal. Two sharing a terminal each show a prompt, and a typed answer goes to whichever
    reads first.
  - It prints one JSON line per request (`mycelium.dev.consent/1`): `signed` with the gateway's own status and
    answer quoted, or `dismissed`, `busy`, `unknown_request`, `ambiguous_request`, `record_unreadable`,
    `arguments_unverified`, `record_changed`, `enrolment_refused`, `request_id_too_long`, `no_terminal`,
    `not_signed`, `gateway`. Exit 0 when every request was signed and admitted, 1 when one was not, 2 on a refusal
    by name.
- **To revoke a grant, at a terminal:** `mycelium dev consent revoke --issuer <issuer> --name <name> [--gateway <url>]
  [--token <bearer>] <request>… | -` ([`revoke_one`](../../src/dev_consent.rs)). The steps, the queue, the bearer's scopes and
  the exit codes are those of `approve`, with these differences:
  - **`--gateway` is the node that issued the grant.** Only its key can end the grant. Asked elsewhere, `dev` answers
    `issued_elsewhere` and names the node.
  - It reads the grant itself (`GET /gateway/grants/issued/{request}`, `grant:read`), and shows what the node issued: the holder, the
    tool, the resource, the digest of the arguments, and when the grant ends by itself. The arguments come from the request's
    record, which is not signed, so they are shown only where they hash to that digest. A grant that is `barred` can be revoked too:
    a member's record refuses it for new calls already, and only the revocation stops the work under way.
  - Type `revoke`. Anything else, `approve` included, signs nothing. There is no way back: a request has to be made again.
  - It reads the grant again before it signs. The signature names the holder, the request and the node.
  - **What cannot be revoked is answered by name, with no prompt:** `unknown_request`, `not_issued` (the request is open, was
    refused or lapsed), `grant_ended`, `already_revoked`, `issued_elsewhere`, and `grant_unreadable`: what stands there is not
    a grant the node signed for this request. A node with `[persistence]`
    goes by what it remembers issuing, so a member that removes or writes over the grant's record changes neither what is shown nor what is
    revoked ([grants](grants.md)).
  - **`outcome_unknown`**: the revocation was sent and no answer was read, so the node may have taken it. Revoke again; that is safe, and the
    answer is `already_revoked` if it did. `approve` answers the same of a decision. `gateway` says that nothing was sent.
  - After `503` or `507` the node that issued the grant has revoked it and refuses it, and `already_revoked` is true of that node. Another provider
    may not have the revocation yet: the node writes it again until it stands.
  - The person needs what an approver needs, an entry in `gateway_consent_principals`, and a rule that lets the
    principal do `grant.revoke` on the tool.

## See it work

No runnable example exists. E6 (`examples/orca_worktree/`) will walk consent after I7's later PRs.
`a_service_key_and_a_consent_key_under_one_name_never_supersede_each_other`, in
[`src/agent/client_cert_tests.rs`](../../src/agent/client_cert_tests.rs), issues one person a service certificate and a
consent certificate, in each order, and re-issues the service key. It shows that neither supersedes the other and that
only the service key is fed as a possession key. `a_consent_certificate_is_issued_over_a_p256_spki_alone_and_reads_back_its_principal_and_grade`,
in [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs), issues over a public key alone and verifies the chain.
`a_consent_decision_is_verified_and_recorded_with_the_grade_its_certificate_carries`, in
[`src/agent/consent_decision_tests.rs`](../../src/agent/consent_decision_tests.rs), has a consent principal issue and
revoke a grant through a relay and reads back, from the evidence journal and the revocation record, which key signed
and the grade recorded with it.
`a_policy_accepting_one_grade_refuses_the_same_decision_at_any_other`, in the same file, shows a rule's accepted set.
`a_decision_typed_at_devs_prompt_is_signed_by_its_software_key_and_recorded_tty`, in
[`src/agent/dev_consent_tests.rs`](../../src/agent/dev_consent_tests.rs), has `dev`'s own code create the key, enrol,
read the record, and sign an approval, a dismissal and a refusal against a node, with a scripted approver in place of
a person. `an_answer_typed_at_the_terminal_is_what_dev_signs_and_the_key_stays_off_the_worktree`, in
[`tests/dev_consent_cli.rs`](../../tests/dev_consent_cli.rs), runs the binary at a pseudo-terminal against a stub
gateway. `the_binary_revokes_a_grant_at_a_node_and_the_tool_refuses_it`, in the same file, runs it against a node: it publishes the
certificate, approves two requests, revokes one of the grants, and the tool then runs under the other alone.

## What it guarantees, and what it does not

- **The grade is the operator's statement, not a verified property.** The fleet CA signs what the operator who ran
  `tls issue --grade` was told at enrolment. No verifier can check it, because a verifier holding the public key cannot
  tell a Secure Enclave key from a software key (the spike
  [S-presence](../plans/spikes/2026-11-07-s-presence.md)). The device that created the key promises how it guards the
  key. Neither the CA nor any node can promise that.
- **What a node promises about a decision is what it checked.** The node a decision is addressed to checks the
  signature, the consent certificate's chain and standing, and that the grade the signed body names is the
  certificate's. It then records `signed_with` in its evidence journal: the key's kind (`p256`), the grade,
  `grade_source: "operator"`, and which certificate the grade was read from (its issuance and digest).
  That last field is the limit of the promise: the grade is the issuing operator's statement, carried unaltered, and
  not something the node, the relay or the evaluator observed. A policy that accepts only
  `os_presence(macos, unbound)` accepts that statement. A service's decision is recorded `ed25519`, `service`,
  `grade_source: "certificate_scheme"`: the node read that from the kind of certificate the key is in.
- **`os_presence(macos, unbound)`:** the Enclave asks for the user's finger, but the signing process chooses the
  prompt's text, so presence shows that a person was there, not what they were shown (I7's P5).
- **`tty`:** any process running as the user can sign with the key file, the developer's coding agent included. A
  `tty` decision may therefore have been made by the agent whose request it approves (I7's B). The tests of
  `mycelium dev consent` are the demonstration: a scripted approver, and a helper typing at a pseudo-terminal, each
  produce decisions a node records `tty`. No person was involved.
- **What `dev` promises is its own behaviour, on the developer's device.**
  - *How the key is guarded, and exactly what is checked.* Before a byte of the key is read
    ([`SoftwareConsentKey::load`](../../mycelium-core/src/consent_key.rs)):
    - the file is opened without following a link, and the open file must be a regular file, **owned by this
      user**, closed to group and others by its mode bits, with **one name** (`consent_key_too_open`,
      `consent_key_not_owned`, `consent_key_hard_linked`);
    - its directory must be a directory, not a link, owned by this user and closed to group and others
      (`consent_dir_too_open`);
    - no directory above it, **up to the home** (or `XDG_DATA_HOME` where that names the place), may be writable
      by group or others or belong to another user (`consent_dir_ancestor_too_open`). Nothing above the home is
      examined;
    - its real path is in no worktree, as above.
  - *What is not checked.* **An access-control list is not read.** On macOS an ACL can let another user read a
    file whose mode says `0600`, and a directory's inheritable ACL puts one on each key created in it. `dev` loads
    such a key. Reading an ACL needs a call into the platform's C library that this crate's no-`unsafe` rule keeps
    out. So on macOS `tty` claims the owner, the mode bits, the link count and the path, and not the ACL. Check
    with `ls -le`: a `+` after the mode means an ACL is present. The maintainer accepted this gap for the software
    key on 2026-11-20; it stands until the Touch ID signer (I7's last PR).
  - *It claims no more than it does.* `dev` signs with a software key only under a certificate graded `tty`. If the
    operator certified that key as `os_presence(macos, unbound)` or `recording`, `dev` refuses to enrol and refuses
    to sign (`grade_not_this_keys`): the certificate would say something about the key that the device does not do.
    This is `dev`'s refusal about its own key. It is not a check any node can make, and another signing program
    holding the same file is not bound by it.
  - *The key on use:* before **every prompt** `dev` reads the key and the certificate again and repeats every
    check above ([`serve`](../../src/dev_consent.rs)). A key widened, replaced or re-certified while `dev` runs is
    refused for the requests that follow (`enrolment_refused`).
  - *What it showed:* the prompt is rendered from the record a gateway served under the id, never from text a caller
    passed, and only from a record whose arguments hash to its digest. A request with no record, or an id two
    holders share, prompts nothing.
  - *What it signed:* only `approve`, `refuse` or, for a grant, `revoke`, typed whole at the terminal after the prompt was shown. It has no
    flag that approves without a prompt, standard input is never read for an answer, and whatever was typed ahead
    of a prompt is discarded.
- **What `dev` cannot promise.**
  - *That a person typed.* A process with a pseudo-terminal types as a person does, and so does any process that
    can write to the developer's terminal: it types after the prompt appears and is signed. Discarding typed-ahead
    input protects a person from their own early keystrokes. It stops no such process.
  - *That the gateway told the truth.* The record is what the gateway at `--gateway` answered, over the transport
    its URL names. The default is plain `http://` to this machine. Nothing signs the record, so `dev` checks it
    against itself and not against the requester.
  - *What the grant binds.* Since identity-and-lifecycle I7-S (PR 1) the signed decision names what the prompt
    showed: the request's **tool**, **resource**, **arguments digest** (the record's own string, which `dev` checked
    hashes from the arguments it showed, under RFC 8785 — the pre-I3 form a node honoured for one release is refused
    since identity-and-lifecycle §9 O5, `deprecations.md` §241) and **expiry**, after the grade
    (`PromptRecord::shown`). The addressed node compares them with its own copy of the request record and refuses a
    difference by name (`decision_names_another_request`), so a member who rewrites the record after the person typed
    `approve` — after `dev`'s second read included — no longer moves the approval onto another tool, digest, resource
    or expiry; a consent decision naming no block is refused `decision_shown_missing`. And a member who tombstones
    the answer (`…/issued`) can no longer have the same signed decision admitted again: since I7-S's second PR the
    addressed node answers from its own record of the answers it gave — a journal, never gossiped — and a node without
    one fences its start (`decision_predates_start`; [grants](grants.md)). **So `mycelium dev consent approve` against a newly created gateway is fenced for a request that gateway did not create** — refused `decision_predates_start` for up to the gateway's `max_clock_drift_ms` after its first start under `[persistence]` (300 s at the default), and approved once that has passed; `dev` signs afresh on each approval. A request the gateway itself created after its start (`POST /gateway/grants/request`, or its own node agent's call) is approved at once: `dev` names the block it showed, and the gateway lifts the fence when that block is exactly what it minted (#1068, PR 1; `deprecations.md` §249). Not one such a call **reused** from an earlier process (a standing request for the same tool and arguments is answered again, and keeps that process's tag): that stays fenced, which costs a wait and never a wrong admission. A request an agent on another node created is still fenced (*not built*). `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN`
    is `false`; the grade OID still blocks a release (`scripts/check-release-blockers.sh --release`).
  - *That the decision was admitted.* `dev` reports that it signed and sent, and quotes the gateway's answer.
- **No grade, no consent.** A consent certificate with no grade, a grade outside the set, or the grade twice never
  counts.
- **A key on the curve.** The point must lie on P-256, at issue and at read, so a corrupt public key file can never
  become a person's newest consent certificate and leave their real key superseded.
- **The scheme is bound to the key kind.** The consent scheme over an Ed25519 key, the client scheme over a P-256 key,
  and a certificate naming both count as neither.
- **Its own principal.** A consent certificate supersedes only an older consent key of the same `consent:` principal,
  and never a `token:` key. A `token:` certificate never supersedes a consent key. Under `[persistence]` the
  supersession survives a restart, through the same journal and budget as
  [client certificates](client-certificates.md).
- **Read the grade from the evidence journal, not from a KV record.** The journal is node-local and append-only. A
  refusal's and a revocation's record under `grant/` carry a copy of `signed_with`, and those records are unsigned:
  any admitted member can rewrite the copy, and the status route serves what is there. Nothing decides on it. An
  issue's record is the signed grant and carries no copy at all. To check a KV record, re-verify its `signed` body and
  read `signed.grade`.
- **Three statements must agree, and one of them is not in the KV.** A consent decision is admitted only when the
  grade the signed body names, the grade of the certificate the node read, and the grade the gateway's own
  `gateway_consent_principals` entry accepts are the same. The first two disagreeing is `decision_grade_mismatch`;
  the entry disagreeing is `decision_grade_not_accepted`, counted on `GET /stats` (`consent_grades_not_accepted`).
  The certificate is a KV record that any member can replace with an older, genuine one; the entry is the gateway
  operator's configuration, which no member can write. So a node never relies on which certificate reached it
  first: a gateway that joins late, or restarts with an empty persistence directory, and finds only an older
  certificate at a different grade, admits nothing under it.
- **What that does not cover.** It binds the grade, not the key. A node that never read a newer certificate for a
  *different, superseded* key at the accepted grade takes that key as current: the supersession residual of
  [client certificates](client-certificates.md). That is a node restarted without `[persistence]`, and equally a
  node that joins late, with `[persistence]`, while the newer record is absent from its view.
  - The holder of a superseded consent key can then approve, refuse and revoke grants as that principal, within
    policy.
  - It needs the old private key, the newer record absent from that node's view, and a gateway that joined after,
    or lost its persistence directory.
  - It ends when the newer certificate is read there.
  - Meanwhile an operator can stop it by removing or renaming the principal's `gateway_consent_principals` entry at
    that gateway.
- **The grade cannot be altered in transit or by a record.** It is inside the signature, so a relay that rewrites it
  breaks the decision. A body naming a grade other than its certificate's is refused (`decision_grade_mismatch`), and
  one naming none is refused (`decision_grade_missing`). At a node that has read the newer certificate, the grade is
  read from the certificate the principal's mark names: an older certificate for the same key, written back at its
  path by any member, gives the key no grade — the decision is refused until the newest certificate is on record again, and the node counts it
  (`consent_grades_unread` on `GET /stats`).
- **Consent decides only where an operator wrote it down.** A consent principal holds `grant:issue` through
  `gateway_consent_principals` alone, in every build. A superseded consent key decides nothing, before a restart or
  after one under `[persistence]`. `recording` is accepted only by a `sim` build.
- **A consent principal never holds a grant.** A decision for a request under a `consent:` holder is refused
  `409 consent_holder`.
- **A service key is never a consent key.** An Ed25519 key under a `consent:` principal, and a P-256 key under a
  `token:` one, are refused. A service names the grade `service` or none.
- **Never a possession key, a `cs` signer or a mesh identity.** A consent key is not fed to an execution authority's
  external issuers. `client_key_standing`, which the `cs` check and the doors read, answers `Unknown` for a consent
  principal. The mesh refuses the certificate for its key ("a mesh certificate must carry an Ed25519 identity key"),
  and refuses the consent scheme on an Ed25519 certificate too.
- **Not built yet:** the macOS Secure Enclave key
  and its Swift shim (I7's last PR), so nothing in this tree signs at `os_presence(macos, unbound)` and no person's
  Touch ID run has produced a decision; a software key on Windows; reading a macOS ACL; a `recording` signer for a
  `sim` build; a lock between two `dev` processes on one terminal; how another process hands a running `dev` a
  request id other than its standard input (N4's and N7's); `dev` verifying its certificate's chain (the nodes
  judge it); attestation of a key's access control (none is open to an unmanaged binary);
  an environment form of `gateway_consent_principals`; `mycelium test --faults grant` under a rule naming
  `signed_with` (it calls the decision directly, without a signature). All are listed in
  [identity and lifecycle § 8](../plans/identity-and-lifecycle.md#8--evidence), row I7.

## Go deeper

- **Plan:** [identity and lifecycle § I7](../plans/identity-and-lifecycle.md).
  No design record exists; the plan row is the record.
- **Related:** [client certificates for services](client-certificates.md), [grants](grants.md),
  [node identity, proofs and revocation](node-identity.md).
- **Code:** `consent_identity`, `issue_consent_cert`, `ConsentGrade`, `CONSENT_GRADE_OID` and `consent_file_name`
  in [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs); `SoftwareConsentKey` in
  [`mycelium-core/src/consent_key.rs`](../../mycelium-core/src/consent_key.rs); `dev`'s store, prompt, queue and
  signer in [`src/dev_consent.rs`](../../src/dev_consent.rs); the fold and `consent_key_grade` in
  [`src/agent/client_cert.rs`](../../src/agent/client_cert.rs); `verify` and `SignedWith` in
  [`src/agent/grant_decision.rs`](../../src/agent/grant_decision.rs).
