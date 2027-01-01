# Revocation authority — who may revoke a node's key, and which of its keys verify

**Status:** rev 4, 2026-12-26, **implemented** for 3.0: the record, its two kinds and the cut-off (§2.2, §2.3), and a node that
retires its own replaced keys (§2.4). Rev 3 (2026-10-12) was built on PR #616 (post-360 plan row Q,
`docs/plans/post-360-hardening.md`); §8 to §13 are its record, and name forms rev 4 replaced.

**History.**
- **Rev 1 (`9209d44e`)** was narrowed by a design review.
- **Rev 2 (`c17fcd0f`)** was the reviewer's minimal sound set.
- **Rev 3** folds in the confirming review's three named changes. It then simplifies one step further, where the
  implementation showed a rev-2 mechanism had nothing left to do (§2.1). That step is called out below so the
  reviewer can check it.

The code is canon:
- `src/agent/revocation.rs` holds the fold, and `src/agent/revocation_record.rs` the record;
- `src/agent/signed_stamps.rs` holds the highest stamp a node has signed;
- `mycelium-core/src/removal.rs` (`KeyStanding`) and `mycelium-core/src/context.rs` (`trusted_keys`) hold what every
  verifier reads;
- `mycelium-core/src/tls.rs` (`cert_identity`, `verify_member_cert`, `generate_node_cert`) handles the certificates.

## 0. What #616 settled, and kept

Every verifier of a node's key reads one answer, `CoreCtx::trusted_keys` / `retain_trusted`:
- the KV `SignedData` arm and the unsigned identity exemption (`connection.rs`);
- identity chaining (`helpers.rs`);
- consensus (`consensus.rs`);
- `known_verifying_keys`, which covers roles, audit and capability authorization;
- caller envelopes (`gateway_caller.rs`);
- knowledge keys (`knowledge_keys.rs`);
- since rev 3, `mycelium-agentfacts` too.

What #616 got wrong was the input to that answer. Any key the reader held for a node could revoke any other, for
ever. Rev 3 replaces that input.

## 1. Standing comes from certificate records, and nothing else

**Certificate record.**
- Stored at `sys/identity-cert/{N}/{key-hex}`. The value is a certificate with the fleet CA's **endorsement** of the node's
  key pair (`mycelium_core::tls::NodeRecord`; since 3.0). It counts only when:
  - the fleet CA issued it and endorsed it, and it is valid now (`NodeTls::verify_node_record`, judged at the wall clock
    through the seam). A record that fails is counted (`identity_cert_refused`) and takes no place under any cap;
  - it names N by a `mycelium://{N}` URI;
  - it has the key its path names as its subject public key info.
- One record per key, so two facts never share an LWW slot.
- It proves itself, so it is exempt from the unsigned-frame refusal, like the sealed identity record. That is how
  first contact reaches a peer that does not hold N's key yet (`connection::certificate_record_proves_itself`).

**First issue.** Since 3.0 every certificate also says when its key was **first** certified for its name (extension
`1.3.6.1.4.1.67762.3.1`), and wherever this document orders keys by issuance, that is the time meant. A certificate made again
for an old key has a new serial and the same first issue, so it never lifts the key above one that replaced it.

**Issuance time.**
- `generate_node_cert` writes the issuance time into the certificate's **serial number**, in milliseconds.
- **Why not `notBefore`, as rev 2 said:** `notBefore` is whole seconds, so a start and a rotation in the same second
  would tie. And a certificate dated *now* would be refused at the handshake by a peer whose clock is behind. So
  `notBefore` keeps its fixed 2024 date.
- A certificate whose issuance is later than `wall_now_ms` plus the skew bound gives no standing. It is counted
  (`identity_cert_future` on `/stats`, with a warning naming the node) and re-judged at the next fold.
  - The skew bound is `max_clock_drift_ms`, or 300 s when that is 0.
  - `wall_now_ms` is used rather than `decision_now_ms`, because a peer frame can push the HLC forward without bound.

**Anchored versus legacy.**
- A node with a valid record is **anchored**. Its trusted keys are **exactly its anchored keys that it has not
  ended**. None of the following verifies for it:
  - a bare key;
  - a poisoned key;
  - a first-sighted key;
  - a v1-only key;
  - a legacy IP-only handshake anchor.
- A node with no valid record is **legacy**. It is judged from `peer_keys` exactly as before row Q, and **no
  revocation of its keys counts** (§4).
- **One root.** A node's anchored keys are ordered by issuance. Two certificates issued in the same millisecond are
  siblings. A self-signed first-sighted genesis gives no standing, and an anchored node does not trust it.
- **Saturation.** S* is the node's newest in-window anchored key overall. A saturated node (§3) trusts S* alone. A
  node with no anchored key cannot be saturated: only an anchored signer makes a revocation count.

## 2. Who may revoke whom

### 2.1 Successor-only, by certificate

A revocation of key P for node N, signed by S, **counts iff** all of this holds:
- the record is signed by S's key **pair** (`identity/revocation`, `docs/reference/signatures.md`);
- the certificate it carries for each of S and P is one the fleet CA made and endorsed for N, **judged as of its own issue**. So it
  counts also after either certificate has ended: a revocation has to outlast the key it ends, and the certificate of the key
  that signed it says nothing about that. Where a certificate it carries is not under this node's roots, one this node keeps for
  the same key stands in;
- S was first certified **strictly after** P.

Authority flows only to the past:
- A thief holding an old key cannot revoke a newer one. This answers #616 review finding 3.
- A key the CA never certified for N cannot revoke anything, and none can be revoked. This answers P1 and P2.
- A node that rotates outranks every older key. `rotate_identity` mints the new key's certificate through
  `generate_rotation` → `generate_node_cert`, now with the URI SAN.
- A CA re-issue outranks every older key too.

**What rev 3 cuts beyond the confirming review: succession links, Proved, next-hop designation and ties.**
- Links existed to give an uncertified successor standing. Nothing in the tree produces one:
  - every rotation mints a certificate;
  - in the secure posture rotation cannot run at all, because `generate_rotation` needs the CA key.
- With every successor certified, two revocations of one key never disagree about a successor. "S is newer than P"
  is a fact of S's and P's certificates, so nothing needs designating or tie-breaking.
- A revocation signed by a key that is itself later revoked still counts against older keys. Authority only flows
  backwards, so this restores nothing and silences nothing new.

### 2.2 The record

- **Path:** `sys/revocation/{N}/{P-hex}/{S-hex}/{kind}`. S is in it, so a thief's later write or a tombstone never replaces the
  owner's (critical attack 1). The kind is in it, so calling a retired key stolen leaves both records standing, and a reader
  that sees them in either order ends with the same answer.
- **What S signs:** the node, its own stamp, P, the kind, the cut-off, a reason, and the hash of each certificate record.
- **What it carries:** both certificate records. One without P's cannot be read as a revocation: rank could not be shown.
- **Size:** about 15 KB, of which the two certificate records are 11.4 KB and the signature 3.4 KB.
- **Checked before any signature:** its length, that it is encoded in the one way, that the path and the certificates are the ones
  the signed part names, and that the cut-off is not after its own stamp.

### 2.2a The CA's own revocation

Rank answers "which of the node's keys", so it has nothing to say when the thief holds the key with the highest rank. The CA made
the ranks. Its word on a key therefore needs none:

- **Path:** `sys/ca-revocation/{N}/{P-hex}/{digest of the record}`. Nobody can replace a record, and an earlier cut-off stands beside
  the later one.
- **What the CA signs**, with its key pair (`ca/key-revocation`): the node, P, the kind, the cut-off, a stamp and a reason. No
  certificate goes with it. A reader checks it against the CA keys it already trusts, so a newcomer can too.
- **It counts at once**, whatever the certificates' dates, and for a key no reader has seen yet.
- **The ended key's own revocations stand**, whatever stamp they bear. A stamp is what the thief writes, so honest ones cannot be
  told from the thief's, and letting them fall would bring back a key that was once called stolen. What it costs is bounded: S ends only
  keys certified before S, and a key issued since the theft is not one.
- **Except where S was first certified after the cut-off.** Then nothing S ended stands. That is a key dated ahead, which would end the
  live key on its date, though certified before that key was issued. `tls revoke` raises a time before S was made to that moment, unless S is
  dated ahead of the CA host's clock, so the exception is never met by an early guess.
- **Decided from the certificates and the cut-off alone**, so the order of arrival does not matter. A reader keeps the records of up
  to four signers for one ended key: a thief's record with an earlier cut-off does not replace an honest one, which would be missed when the
  thief's falls.
- **Who makes it:** the operator, offline (`mycelium tls revoke`). **Who carries it:** any member. Every member that counted it keeps
  it, with the identity journal under `[persistence]`, and writes it back at its periodic check when it is missing.
- **What it trusts:** the CA, which could already certify any key for any node. It promises only about keys it certified itself.

### 2.3 Two kinds, and the cut-off

Both kinds end P at once for **live use**: a write, a vote, a call, a grant, a role, a fact or a handshake under it is refused
wherever the record has arrived. They differ in what they say about the past.

| | `retired` | `stolen` |
|---|---|---|
| Who writes it | the node, by itself (§2.4), or the CA | the node, or the CA, because a person said so |
| The cut-off | not below anything P signed | the last moment P was certainly safe; **required**, with no default |
| History signed by P | stays N's (`CoreCtx::history_keys`) | no longer verifies; the audit log is judged by what links a record and who saw it when (`src/agent/audit_history.rs`) |
| Refused frames | `kv_retired_key_refused` | `kv_revoked_key_refused` |

- **The earliest cut-off holds**, over the records of P this node keeps (§3: of up to four signers), and separately over those that call it stolen
  (`removal::KeyEnd`). "The last to arrive" would depend on the order. "The latest" would let whoever can sign a
  revocation widen what a stolen key may keep.
- **Its limit:** when more than four keys ended P and the CA then ends one of them, whose records fall, the cut-off kept can be later
  than the earliest still standing. P stays ended. Nothing reads the cut-off yet; what will apply it to stored values must allow for this.
- **What the cut-off does in this release:** it is signed, kept, compared and shown (`GET /gateway/identity/revoked`). No reader
  yet judges a record by its date against it: see §6.

### 2.4 A replaced key retires

A newer certificate does not end an older key. Before rev 4 a rotated key stayed good for every live use until its certificate
ended. Now the node writes the record itself:

- **at the cut-over of `rotate_identity`**, after the last signature under the old key: the cut-off is the next tick of the clock;
- **at its first start under a new key**, for each older key the CA certified for it that no record has ended.
  - Under `[persistence]` the old key's certificate and the highest stamp it signed are in
    `{persistence}/identity/signed-stamps.jsonl`. The cut-off is that stamp, whatever the clock says now.
  - Without it the certificate comes back from a peer, and the cut-off is the time the record is written.

A node that cannot find the old certificate cannot write the record. The old key then stays good until its certificate ends.

**A node whose own records say its key has ended refuses to start.** So after a rotation the old key file cannot be put back.

## 3. The fold, the journal and hiding

**The fold** (`revocation::refresh`):
- **Runs:**
  - at start, after the identity prewarm and after the owner adopts its own revocations;
  - on any change under `sys/identity*` or `sys/revocation/`;
  - and every `max(60 s, health_check_interval_secs)` on the timer seam.
- **Computes**, for each node with records:
  1. its anchored keys, from the store's certificate records, the certificates carried by its revocations, and the
     anchored keys this process has already judged;
  2. then which revocations count;
  3. then its standing, published to `CoreCtx::key_standing` as a whole.
- Nothing is trusted before revocations are judged: a verifier reads only the published standing.
- The fold is single-flight. A call while one is running makes that one run again.
- **Anchored keys this process has judged are kept for its life.** Hiding a certificate record does not demote a node
  in-process.

**Restart, hiding, and the journal:**
- Every revocation that tells this node something new (a key not ended before, or an earlier cut-off) is appended to a
  node-local journal: `{persistence}/identity/revocations.journal`,
  using `src/agent/journal.rs` (fsynced, with torn-tail repair). The fold reads it at start.
- So a revocation hidden while the node was down still counts after its restart. The records carry their
  certificates, so the anchors come back with them.
- **It is bounded by bytes:** 256 MiB of revocations and 256 MiB of kept certificates, counted at each record's greatest length. For a
  key at most two records are kept of each key that ended it, and of four such keys: the one with the earliest cut-off, and the one with
  the earliest that calls it stolen. A superseded one leaves the file when it is rewritten, and not before its successor is on disk.
- **Per node, 64 ended keys.** Past that the oldest *retired* one is forgotten: 64 newer keys keep it out of the 16 this node trusts.
  **A stolen key is never forgotten:** a node with 64 of them is saturated and fails closed, trusting only S*. The saturation is
  journaled and counted (`revocation_journal_refused`).
- A node without persistence has no journal. Its residual is stated in §6.

**The owner's side.**
- `sys/identity-cert/` and `sys/revocation/` join `SELF_OWNED_SYS_PREFIXES`, so the tripwire counts a peer's write to
  the owner's records.
- The owner republishes its certificate record and its revocations:
  - when it sees them changed under those prefixes;
  - periodically;
  - with a fresh HLC, so it wins LWW.

## 4. Live keys and history

- 3.0 reads no 2.x revocation, and no other form than §2.2's: a fleet is founded anew (`docs/guide/deprecations.md` §268).
- **Two key sets: live and history** (the final review's finding 1). After N is re-anchored, a key of N that
  never had a URI-SAN certificate (one retired before the upgrade) no longer verifies anything **live** for N: a
  write, a role claim, a caller envelope, a consensus message. **History** verifies under a separate, verify-only
  set — every key held for N minus the keys N called stolen (`CoreCtx::history_keys`) — read by audit-chain recovery,
  verification and pruning; knowledge records keep attribution under it, though not present standing. So a
  chain sealed under a pre-upgrade key still verifies and its genesis is never re-sealed. The owner republishes the
  certificate record of every key it holds, not only its current one.

## 5. Scope

**These verifiers honour revocation and standing:** all of §0's. Consensus no longer falls back to the raw
`sys/identity/{signer}` value: a signer with no trusted key is refused.

**Not reached:**
- unsigned `Data` frames, until row F2 (since then refused at every TLS node, `deprecations.md` §40);
- anti-entropy entries, which carry no author;
- writes verified before the revocation arrived (detection, not prevention);
- a connection already open when the revocation is counted (its signed frames are refused one by one).

**The mTLS handshake** refuses, on both sides, a certificate whose key its owner has ended by a revocation this node counted
(`mycelium-core/src/tls.rs`, `refuse_if_revoked`; `NodeStanding::ended`), and goes on doing so for good (across a restart, through
the journal under `[persistence]`), so neither the newest-16 cap on anchored keys nor saturation lets a long-ended key back in. The owner
is the node the URI SAN names or, for a URI-less certificate, the node that revoked its key. It checks *revoked*, not
*distrusted*: a node that has just rotated connects before its certificate record is everywhere. The mesh does not resume TLS
sessions, since a resumed session re-runs no verifier.

## 6. Limits, stated where operators read

The following limits are stated in the `rotate_identity_on_compromise` / `revoke_identity_key` docs, in the runbook
(`docs/operations/cert-rotation.md`), in the guarantee report (`id.revocation_authority`) and in the threat model:

- **No protection against a CA holder.**
  - In the development posture `ca-key.pem` sits beside every node's key, and rotation needs it. Any member, or a
    host-level thief, can issue a certificate dated now that outranks every key of any node.
  - The future bound stops "for ever", not "now".
  - CA compromise is the same in any posture.
- **In the secure posture rotation cannot run.** Recovery is re-issue only.
- **The cut-off is recorded, and the audit log alone applies it** (`src/agent/audit_history.rs`). Until the other readers that compare are built:
  - values a `stolen` key wrote stay in the store, before the cut-off and after it;
  - other history a stolen key signed stops verifying, what it signed before the theft included;
  - outside the audit log, what a *retired* key signs into history after its cut-off is not told from what it signed before.
- **A cut-off set after the theft** leaves what a thief signed before it looking honest. Nothing can show it, so the command
  asks for the time and says to give an early one.
- **A thief with a node's current key** can end that node's older keys, with any cut-off, and so discredit their history.
- **Where the retirement has not arrived**, a replaced key stays good until its certificate ends.
- **A change of roots:** a revocation shows certificates under the CA of its time. A node that joins after a succession has narrowed the
  roots, and keeps no certificate for those keys, does not count it.
- **Unsigned `Data` and anti-entropy are not covered.**
- **A node with a legacy certificate is not protected.** No revocation of its keys counts at upgraded nodes, and its
  keys are judged as before row Q, including TOFU and proofs-off poisoning.
- **A node without persistence** forgets, across a restart, a revocation hidden fleet-wide while it was down, until
  the owner republishes it.

## 7. Cost

- **Parse before verifying.** A path that disagrees with its body is dropped with no signature check.
- **A record that comes in a frame whose signature cannot be checked is judged by itself** (`revocation::proves_itself`): up to five signature checks, by
  the connection that read it. A connection has 64 such checks at once and then four a second (`bounds::ProofAllowance`); past them the frame is dropped like
  any other whose signature is not good. What was found genuine is remembered, and no signature is checked again. In
  an unoptimised build a junk record took 0.8 ms and a genuine one 1.1 ms the first time, so 64 at once are about 50 ms. Nothing that fails is stored or passed on, so junk comes
  only from who made it, and takes nothing from a genuine record on another connection.
- **Each record is checked once.** What the signature said is remembered by the hash of the path and the bytes, so a record seen again
  costs a hash. After a change of roots the chains of the two certificates are judged again and no signature on the revocation or their
  endorsements; a record that no CA here signed is tried again only when the CA keys have changed.
- **A fold checks a limited number of a node's records for the first time**, those a known key signed before the others: 64 under the lock
  that one judging holds, and where the node's pile is larger than 256, a quarter of it before that lock is taken (`ca_ended::slice`). The next
  fold goes on where this one stopped. So a pile of junk delays a genuine record, and does not hide it
  (`identity_records_over_cap` counts what was put off).
- **At most 16 anchored keys per node,** newest first issue first.
- **The store is read once for all nodes** (`rows_by_node`): three walks, however many names its paths hold. So a judging grows with the
  records, and not with the square of the names, which any member can invent.
- **Not done, and stated:** the fold judges every node with records on each change (coalesced by single-flight). It
  does not recompute only the node that changed. The work is bounded per node by the caps above.

## 8. Test plan, as built

(Rev 3.) The failing-first runs were on a `git archive` of `e5c2c27e`, with its own target dir and touched sources. Results:

| Test | Status | On `e5c2c27e` |
|---|---|---|
| `a_poisoned_identity_key_neither_revokes_nor_signs_for_an_anchored_member` | fails first | "POISON: a key A wrote into C's identity revoked C's key at B" |
| `a_first_sighted_key_after_a_restart_cannot_revoke_an_anchored_member` | fails first | the first-sighted key was trusted for C |
| `a_fork_from_a_revoked_key_is_not_trusted_after_the_verifier_restarts` | fails first | "RESTART: a key chained through C's revoked key is trusted for C after B restarted" |
| `a_retired_key_cannot_revoke_its_successor_and_rotation_continues` | fails first | "THIEF: a retired key revoked its successor at B" |
| `a_revocation_hidden_while_the_verifier_was_down_still_counts` | fails first | "HIDDEN: after B restarted, the hidden revocation no longer counted" |
| `an_owner_republishes_its_overwritten_certificate_record` | fails first | no certificate record |
| `mycelium-agentfacts` `a_field_signed_by_a_key_written_into_the_raw_identity_does_not_verify` | fails first | "a key written into the raw identity entry signed a verified field" |
| `a_tls_only_node_honours_a_revocation` | **passes** there | #616 had already moved the module under `tls`. The review's finding 7 was missing coverage, which this test now provides. |
| `a_legacy_ip_only_certificate_anchors_nothing` | guard; passes there | certificate records did not exist |
| `a_certificate_issued_in_the_future_outranks_nothing` | guard | uses the new counter, so it does not compile there |

#616's tests stay as regressions. Unit tests cover:
- the v2 layout read by a v1 reader;
- the path-versus-body check;
- `KeyStanding`'s per-node standing.

## 9. The final review's round (named fixes, 2026-10-13)

The final review of `38da0472` found two high defects and four smaller ones; each is fixed and tested (seen failing
on `38da0472`):

1. **History needs its own key set** — §4's "Two key sets" above; `history_keys` for audit recovery, verification
   and pruning; the owner republishes the certificate record of every key it holds.
2. **A re-issue must never un-revoke.** A key ranks by its **first** (lowest) issuance seen, never a later
   re-issue's; a counted (and journaled) revocation stays counted — no later fold un-counts it; and a node starting
   with a key its own records show revoked (a key file restored from a backup, `key_pem` reloading a retired key)
   **refuses to start**, by name. A node keeps the certificate record already stored for its current key rather than
   overwriting it with a re-issue.
3. **The fold's cost is bounded before any check:** a revocation record carrying more than two certificates is
   refused at parse; judged certificates are cached by SHA-256 (at most 4 096, cleared when full); a revoked key must
   be one held for the node, at most 32 revoked keys per node (anchored first) and 8 records per key (those naming an
   already-anchored revoker first, then by the issuance their carried certificate claims) are considered before any
   CA or signature check. Stated bound, tested: a fold over five records carrying 2 000 certificates each takes under
   250 ms (3.6 s before).
4. **A clock stepped back** cannot mint a successor that ranks below its predecessor: a rotation issues at
   `max(wall_now_ms, newest own issuance + 1)` (`generate_rotation_after`).
5. `anchors_seen` and the never-uncounted set merge through papaya `compute`; `adopt_own_revocations` adopts only
   records signed by the node's current or anchored keys, reading its history from its own sealed record (never the
   raw `sys/identity/{self}`); repeated `revoke_key` for one `(P, S)` keeps the first record, and the journal takes one
   entry per `(P, S)` path.

## 10. The confirming review (2026-10-13)

- **N1 (fixed).** A revocation of a key that has no anchor yet counts only **provisionally**: it is re-judged on every
  fold and never recorded as counted or journaled, so a thief's revocation judged before the successor's certificate
  arrives does not lock in. A signer this node has counted as revoked signs nothing that counts. At start the node's
  own current certificate is an anchor before its records are judged, so a missing own-certificate record cannot turn
  a planted record into a start refusal.
- **N2 (fixed).** The history a node republishes at start is built from its own certificate records and its own
  verified sealed record (`own_history_at_start`), never the raw `sys/identity/{self}` value.
- **N3 (stated, not built).** The certificate cache is cleared when full (4 096 entries), not LRU: junk certificates
  for roughly a hundred nodes can churn it, costing on the order of 1–2 s per fold, linear in the junk.
- **N4 (stated).** A holder of the fleet CA key can make a node refuse to start (by issuing a certificate that outranks
  the node's key and revoking it). Within the stated CA-holder limit; the refusal is loud and recoverable by an
  operator re-issue.

## 11. The N1/N2 check (2026-10-13)

- **NEW-1 (fixed): audit recovery never seals over an existing record.** When a node's own persisted stream stops
  verifying under its keys, the records from the first that does not verify to the stream's last are kept untouched,
  numbering resumes after the last of them (the next seal links to the last *verified* record, so the unverified ones
  seed nothing), and they are reported loudly: an error naming the node and the seq range, `GET /stats`
  `audit_unverified_records` / `audit_unverified_from_seq`, and the guarantee report's `audit_unverified`. This is the
  safety net for the whole class. **Stated:** a node upgrading after a rotation made on a version before row Q — whose
  rotation record is signed by the prior key, which has no certificate (N2 stays closed: that record shape is not
  accepted) — reports its pre-upgrade audit records as unverified until its history is re-anchored; nothing is
  destroyed. A planted record in the stream is likewise kept and reported, no longer sealed over.
- **NEW-2 (fixed): the revoked-signer rule is dropped.** Refusing a signer this node had counted as revoked made two
  compromise rotations learned out of order leave the oldest key trusted; a revocation's authority flows only to the
  past, so what a since-revoked signer revoked earlier stands. N1 stays closed by the provisional rule and
  first-issuance ranking.

## 12. The safety net's review (2026-10-13)

- **H1 (fixed): no record a member writes can move the numbering.** Only keys that are `{seq:016x}` and whose record
  names that seq and node are read into a stream; anything else under the prefix is counted (`audit_malformed_keys`)
  and ignored. Recovery resumes after the last record that verifies; a seal skips a slot a kept, unverified record
  occupies — only the contiguous run of occupied slots directly after the head is ever passed, never a far-away
  record — and links across it by hash. The sequence never wraps: `checked_add`, and exhaustion refuses the seal,
  loudly. `sys/audit/` and `sys/audit-checkpoint/` are self-owned prefixes, so a peer's write into a node's stream
  trips the `sys/` tripwire.
- **M1 (fixed): a stream reads segment by segment.** Verification walks the records that form one hash-linked chain
  from the anchor (genesis, or the checkpoint at the first record) — the verified prefix and the tail sealed after
  records that do not verify, which links to the prefix by hash; seqs may jump over occupied slots, hashes may not.
  `audit_verify` stays `Ok` only when every record verifies; `GossipAgent::audit_segments` and `GET /gateway/audit`
  (`segments`) say which records verify and which do not, so one planted record no longer leaves the rest
  unverifiable.
- **L1 (fixed):** `audit_unverified_records` counts the records, not the span between the lowest and highest.
- **L2 (fixed by keeping, stated):** `audit_prune_to_checkpoint` prunes only records that verify; a kept, unverified
  record is never pruned, so retention cannot discard what the net kept. The `AuditSink` exporter mirrors records as
  they are sealed and does not export unverified ones; they stay in the node's stream, reported.

## 13. The H1/M1 review (2026-10-13)

- **N-A:** the hash-walk rule is public, `verify_linked`, one implementation with the node's own; the contiguous
  verifiers are unchanged and their docs point at it (`deprecations.md` §39, `docs/operations/audit.md`).
- **N-B:** the tripwire test holds the counter quiet first and asserts a delta of exactly one per write.
- **N-C, revised (the N-A–N-D check's high):** a cap that refused to seal let 4 097 cheap writes stop a node's audit
  trail. A seal never refuses because of planted records: it finds the first free slot outside the audit lock in one
  ordered pass (the lock held only for an O(1) check of the head's slot per attempt — measured: under 50 ms of lock
  wait while one seal steps over a 50 000-record run), seals there, and reports the run; garbage occupies nothing.
  (Superseded by #995, `deprecations.md` §245: garbage, a record naming another seq or node, and a tombstone hold
  their slot, never sealed at.)
  The look-ahead is slot by slot from the head (O(run), not O(stream): one planted record on a 20 000-record stream,
  0.7 ms against 170 ms), and scan-then-recheck retries are capped at 8 before the slot is found under the lock.
- **N-D:** kept, unverified records stay until an operator removes them; `docs/operations/audit.md` says how.
- **The pre-existing checkpoint-boundary residual is fixed:** a pruned stream whose boundary record was removed anchors
  at the newest checkpoint below its first record, so numbering resumes at the boundary, not at genesis.
