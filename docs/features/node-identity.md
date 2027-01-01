# Node identity, proofs and revocation

## What it is

Under `tls` each node has an identity key, the fleet CA's certificate for it, and the CA's endorsement of it, published as one
record that names the node. A peer trusts the key for that reason alone: a key found in any other identity record is trusted for nothing. A **fleet** has an
id, which its CA carries, and nodes of two fleets do not peer. A node moves to a fresh key and retires the
old one by itself; a person says when a key was stolen, and since when. Either counts only when a key the fleet CA first certified later for that node signs it, and once it
gossips every verifier of the node's keys — KV writes, consensus, the audit chain, caller envelopes, the handshake —
refuses the revoked key. An operator can remove a member outright, naming every key it held. All of it rests on the
fleet CA's key being off the node.

## When to use it, and when not

- **Use it when** a key may be stolen or a member must leave for good, and the fleet must stop trusting it without a
  coordinator.
- **Not when** the CA key itself may be compromised: a holder of it can issue a certificate that outranks any node's
  key, and recovery is re-issue only ([what-is-proven § the compromised CA key](../operations/what-is-proven.md#recovery-from-compromised-fleet-ca-key)).

## Turn it on

The proofs are on by default on a [mesh with mTLS](mesh-mtls.md); the CA key comes off the node by issuing its
certificate where the CA key is. The two-domain scaffold's
[`kitchen-gw.toml`](../../templates/two-domains/nodes/kitchen-gw.toml), which CI's two-domains job starts, does both.

- `mycelium tls ca` founds the fleet and prints its id; [`fleet_id`](../../src/agent/mod.rs) returns it in code. `mycelium tls
  show` lists what is in a certificate directory, and whether the CA there endorsed a node's key. `issued.jsonl`, beside the CA's
  key, lists every key it has certified ([the issue list](../operations/cert-rotation.md#the-issue-list)). Only a CA it made is taken: one from a 2.x release or another tool, and a 2.x key
  file, refuse the start by name ([`deprecations.md` §268](../guide/deprecations.md#268-a-fleet-has-an-id-and-30-takes-only-a-ca-and-keys-made-for-it-300)).
- [`require_identity_proofs`](../reference/configuration.md#require_identity_proofs): `true` by default. It decides which keys
  enter a node's *history*, which audit verification reads, and is inert without `[tls]`.
- [`tls`](../reference/configuration.md#tls) with `cert_pem` and `key_pem` from `mycelium tls issue`: no `ca-key.pem`
  in the node's directory, and a certificate naming the node by URI, which revocation authority needs.
- With the CA key off the node, a node cannot rotate in place: [`rotate_identity`](../../src/agent/mod.rs) re-signs
  with the CA key, which it then does not hold. The compromise flow is re-issue — `mycelium tls issue --force` a new
  certificate where the CA key is, restart the node with it — then
  `mycelium identity revoke --key <old> --stolen-since <time>` ([`revoke_identity_key`](../../src/agent/mod.rs), or
  `POST /gateway/identity/revoke`, in a build with `compliance`), signed by the new current key pair. `rotate_identity` is for the development posture, where the CA key is on the node
  ([cert rotation § Compromise remediation](../operations/cert-rotation.md#compromise-remediation--replace-the-key-then-say-when-it-was-stolen-soc-2-ws-b)).
  `--key` is the `public key` that `mycelium tls show` prints for the old certificate, or its key id; `tls issue --force` prints the key it replaces,
  and without `--key` the command lists the node's keys. Before it asks, `revoke` says whose key it is, since when it stands and which key
  the node signs with now, and it sends nothing for that one (`a_stolen_key_is_replaced_and_revoked_by_what_the_commands_print`,
  [`tests/cli_json.rs`](../../tests/cli_json.rs)).
- **A replaced key retires by itself**, at a rotation and at the first start under a new key: there is nothing to turn on.
  `mycelium identity revocations` (`GET /gateway/identity/revoked`) lists the keys that have ended.
- **A certificate is renewed without a new key or a restart**: `mycelium tls renew` on the CA's host, for one file or a directory; a node
  takes the new file while it runs. A node that signs for itself keeps its certificate over restarts and renews it by itself. From 60
  days before the end the log, `/health`, `/stats` and `doctor` say so ([the steps](../operations/cert-rotation.md#renewing-a-certificate)).
- **The fleet's CA can end any key it certified**, also the one a node signs with now, or one a thief holds that ranks higher:
  `mycelium tls revoke` on the CA's host, then `mycelium identity carry <file>` to any member
  ([the steps](../operations/cert-rotation.md#when-the-node-cannot-the-ca-revokes)). It asks before it notes the newest key on its list for a node, and without a
  terminal it needs `--yes` (`a_key_is_ended_from_the_cas_directory_and_carried_in`, [`tests/cli_json.rs`](../../tests/cli_json.rs)).
- **A member is removed by an authority**, a key pair the nodes list (`membership_authorities`) and nobody's node key: `mycelium authority
  remove-member`, then `mycelium authority carry <file>` to any member ([the steps](../operations/cert-rotation.md#removing-a-member)). It
  cannot be undone. The node is refused at the handshake once seen. Each refused handshake is counted by
  reason — `removed`, and beside it the other mesh refusals `no_identity_key`, `unreadable_names`, `client`, `consent`,
  `revoked`, `other_fleet` and `ended` — as `mesh_handshakes_refused` / `mesh_handshakes_refused_by_reason` on
  [`/stats`](../operations/observability.md#reading-stats) and `gossip_mesh_handshakes_refused_total{reason}`. A removed
  member's frames that still reach a node — on a session it opened before its removal, until the removal closes it (a
  short window: that session's next frame, counted in `sessions_closed_by_removal`); otherwise on a session without TLS;
  or forwarded by a member that has not applied the removal — are dropped at the connection and counted by frame
  (`removed_member_frames_refused`, `gossip_removed_member_frames_refused_total{frame}`). `deprecations.md` §204: a
  removed member that keeps redialling or sending shows there.
- `a_pre_issued_node_cert_starts_without_the_ca_key_and_mints_nothing`, in
  [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs).
- `ca_cert_pem` names **one** certificate, the fleet CA's: a file of two is refused at start by name (2.41.0,
  [`deprecations.md` §111](../guide/deprecations.md)). `mycelium tls ca` gives the CA a subject naming the fleet and
  its generation, and every issuer writes that subject as a certificate's issuer, so a certificate from another
  fleet is refused as `other_fleet`
  ([cert rotation § Succeeding the fleet CA](../operations/cert-rotation.md#succeeding-the-fleet-ca-identity-and-lifecycle-i2--what-this-release-has-and-what-it-does-not-yet)).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`identity_one_record`](../../examples/README.md#the-capability-matrix): two nodes that require proofs authenticate
each other's signed claims from the one sealed record. CI runs it. It does not run the race the one record prevents,
which needs two processes and lives in the Docker suites.

## What it guarantees, and what it does not

- **No key without the CA's endorsement:** `unendorsed_certificates_do_not_push_out_a_real_key`,
  `at_first_contact_only_an_endorsed_record_makes_a_key_count` and
  `a_renewed_old_key_cannot_revoke_the_key_that_replaced_it`, in
  [`src/agent/endorsement_tests.rs`](../../src/agent/endorsement_tests.rs).
- **No key without a certificate:** `a_node_seen_first_in_a_bare_identity_record_has_no_trusted_key` and
  `a_refused_identity_writes_nothing_and_doctor_says_the_same`, in
  [`src/agent/fleet_profile_tests.rs`](../../src/agent/fleet_profile_tests.rs).
- **A replaced key signs nothing more:** `a_replaced_key_signs_no_more_live_writes`, in [`src/lib_tests.rs`](../../src/lib_tests.rs), and
  `a_start_under_a_new_key_retires_the_old_one_no_earlier_than_its_last_write`, in
  [`src/agent/revocation_tests.rs`](../../src/agent/revocation_tests.rs). **Not** where the record has not arrived, or was never
  written because the node found no certificate of the old key: there the old key is good until its certificate ends.
- **The end of a key needs nothing else to arrive first:** the record proves itself, so a peer that has not the new key's certificate takes it, stops trusting the
  old key and trusts the new one: `a_revocation_counts_at_a_peer_without_the_new_keys_certificate`. What does not prove itself is refused
  (`a_revocation_that_does_not_prove_itself_is_refused_like_any_other_write`), and a connection has a bounded number of such checks
  (`junk_revocations_cost_a_bounded_number_of_checks_and_hold_up_no_genuine_one`), all in [`src/lib_tests.rs`](../../src/lib_tests.rs).
- **An ended key stays ended:** `a_revocation_counts_after_its_signers_certificate_has_ended` and
  `the_earliest_cut_off_holds_in_any_order_and_after_a_restart`, in the same file.
- **A renewed node keeps its trust:** `a_renewed_node_is_trusted_when_its_old_certificate_ends`,
  `a_running_node_takes_a_renewed_certificate_and_no_other` and `an_old_certificate_put_back_changes_nothing`, in
  [`src/agent/renewal_tests.rs`](../../src/agent/renewal_tests.rs).
- **A certificate lasts 365 days, and no longer than the fleet's CA, which lasts ten years:** `a_certificate_lasts_a_year_and_ends_with_its_ca_at_the_latest`. Once it
  has ended no peer believes what its key signs, none opens a new connection to the node, and the node
  [does not start](../operations/cert-rotation.md#a-fleet-that-stood-still-for-more-than-a-year): `a_node_does_not_start_under_a_certificate_that_has_ended`, both in
  [`mycelium-core/src/tls/issue_tests.rs`](../../mycelium-core/src/tls/issue_tests.rs). **Not:** open sessions are not closed, though an idle one closes by itself within `writer_idle_timeout_secs`.
- **What calling a key stolen does not do yet:** no reader compares the date of a stored value or of a history record with the time
  given ([the ledger](../operations/what-is-proven.md#what-a-stolen-revocation-does-not-do-yet)).
- **Not covered:** a holder of the CA's key; a copy of the CA, which is the same fleet; the history of a node nobody here has met,
  taken on first sight and read by audit verification alone, where a record forged today verifies as an old one does.
- **Guarantees:** [`id.proofs_required`](../reference/guarantee-catalogue.md#id.proofs_required),
  [`id.ca_key_off_node`](../reference/guarantee-catalogue.md#id.ca_key_off_node),
  [`id.revocation_authority`](../reference/guarantee-catalogue.md#id.revocation_authority) and
  [`id.removal_authority`](../reference/guarantee-catalogue.md#id.removal_authority).
- **Under a change of roots** (plan row I2, PRs 1 and 2a): a node changes only its own trust (under one owner with
  `rotate_identity`), and everything it judged under the old roots is judged again — and a certificate's expiry is
  judged while the node runs, as at a restart. An anchored key keeps its certificates — one per issuer, journaled under `[persistence]` — and
  leaves only when they fail the roots the node trusts now, never because its record left the store; a node left with
  no anchor is trusted for nothing. A change to another fleet's CA is refused. A CA's `caGeneration` is under the registered arc
  `1.3.6.1.4.1.67762.2.1`; one under the retired documentation-PEN arc `1.3.6.1.4.1.32473.2.1` is refused by name in every
  build, never read as generation 0. Live mesh sessions
  are re-judged before their next frame and closed when the new roots refuse the peer (`sessions_closed_by_roots`).
- **A CA commits to its successor, and a node pins that** (plan row I2, PR 2b-1; `deprecations.md` §120): on the
  issuer's host `mycelium tls commit --ca-dir <dir> --successor <dir>` mints the successor CA and writes
  `ca-commit.pem`, the signature of the old CA's two keys over its successor — once. An operator copies that file into a node's
  certificate directory; the node assesses it against the root it trusts, pins it under its own `succession/`
  (durably, before it goes on) and from then on refuses a second commitment from that CA, counting each
  (`ca_commitment_conflict`); a file it cannot read as a commitment, or one a trusted CA did not sign, refuses the
  start. A pin is
  per committing CA: once the node trusts the successor it pins one commitment from the successor the same way,
  beside the first. It pins from that file only: nodes republish what they pinned at `sys/ca-commit/{node}/{predecessor}`
  so that a conflicting commitment — a mistake, or a stolen CA key — is seen and counted, and a copy there is never
  pinned. A node holding a commitment refuses to start without `[persistence]`. The commitment changes nothing a node
  trusts. Since the registered IANA PEN 67762 (`deprecations.md` §196; [`docs/reference/oid-arcs.md`](../reference/oid-arcs.md))
  a shipped build makes and reads one: the successor carries `caGeneration` under `1.3.6.1.4.1.67762.2.1` (CI's
  `scripts/check-shipped-ca-generation-refusal.sh` runs the binary as it ships through `tls commit`), and a
  commitment to a successor under the retired arc `1.3.6.1.4.1.32473.2.1` is refused by name and nothing pinned. The
  test-only feature `provisional-ca-generation` (which compiles only with `--cfg mycelium_unstable_provisional_oids`,
  §185) now only exposes the switch that closes the gate on one thread; no release build may enable it.
- **The kept anchors' journal is compacted** (the same PR): its budget — 32 certificates per peer — counts the
  anchors a node keeps now, so anchors it has dropped stop counting; the last record of a peer it keeps nothing of
  stays, as its memory that the peer was anchored; a crash before the compaction's rename leaves the journal as it
  was, and one after it leaves the compacted journal whole.
- **Not built:** rotation in place under the off-node posture (recovery is re-issue); the CA key cannot be rotated,
  and its compromise is recovered by re-issue only — CA succession (plan row I2) has its reload path, its standing
  rules, the commitment and the pin in the library and nothing yet that changes a node's roots: the successor-signed
  record, its phases under `succession/` (PRs 2b-2 to 2b-4) and `tls succeed` (PR 3) are I2's next PRs; a removed member's gateway tokens are a
  separate revocation ([cert rotation § Removing a member](../operations/cert-rotation.md#removing-a-member)).
- **Evidence:** the ledger rows
  [identity proofs required by default](../operations/what-is-proven.md#identity-proofs-required-default-so-member),
  [a revoked key stops verifying](../operations/what-is-proven.md#key-node-has-revoked-stops-verifying) and
  [a TLS node starts without the fleet CA](../operations/what-is-proven.md#tls-node-starts-without-fleet-ca),
  [a node takes a new root set live](../operations/what-is-proven.md#node-takes-new-roots-live-and-caches-rejudge),
  [a CA's commitment pinned from the operator's file only](../operations/what-is-proven.md#ca-commitment-pinned-from-operators-file-only),
  [the kept-anchor journal compacted](../operations/what-is-proven.md#anchor-journal-compacted-crash-safely) and
  [one root in `ca_cert_pem`](../operations/what-is-proven.md#ca-cert-pem-one-root-and-named-fleet-ca).

## Go deeper

- **Guide:** [09 § Node identity](../guide/09-security.md#node-identity) and
  [§ Identity proofs](../guide/09-security.md#identity-proofs-on-by-default-and-what-turning-them-off-means).
- **Runbook:** [cert rotation](../operations/cert-rotation.md).
- **Design:** [`identity-authentication.md`](../design/identity-authentication.md),
  [`revocation-authority.md`](../design/revocation-authority.md) and [`member-removal.md`](../design/member-removal.md).
- **Code:** [`src/agent/revocation.rs`](../../src/agent/revocation.rs), [`src/agent/revocation_record.rs`](../../src/agent/revocation_record.rs),
  [`src/agent/signed_stamps.rs`](../../src/agent/signed_stamps.rs), [`src/agent/standing.rs`](../../src/agent/standing.rs),
  [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs).
