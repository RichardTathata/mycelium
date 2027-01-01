# Removing a member (ADR, Boundary H closure plan C5)

**Status:** **implemented** 2026-09-26 (adopted the same day on its recommendations, §6; as built, §7). Plan:
[`plans/boundary-h-closure.md`](../plans/boundary-h-closure.md) C5 (finding F7). It builds on the issuer-binding ADR
([`knowledge-issuer-binding.md`](knowledge-issuer-binding.md), P1's external-issuer path), the A1 ADR
([`authority-at-execution.md`](authority-at-execution.md), whose revocation view this mirrors), and the confined-fleet
ADR ([`confined-fleet.md`](confined-fleet.md)).

> Posture, once: **revoking what a member may do is not removing the member.** A1, C3 and C4 stop a member's
> *authorised work*. A member that is still a member can still gossip, still be a peer, and still hold whatever
> the mesh gives every member. Removal is the operator saying: *this identity is no longer one of us.*

---

## 1. The problem

Today an operator cannot cut a member off (F7):

- **Identity-key revocation is self-revocation.** `sys/revocation/{node}/…` must be signed by the node's own current
  key: it exists so an honest node can retire a compromised key, and a colluding node will never sign its own. (The fleet's CA can
  end a key too, `sys/ca-revocation/`; that ends a key, and not a membership: the node can be issued another.)
- **It affects signatures, not traffic.** Revoked keys fail verification; RPCs and gossip from the node are still
  accepted.
- **At the transport, any certificate chaining to the fleet CA is a member.** There is no revocation list or
  deny-list. Removing a member today means rotating the CA and reissuing every other node.

## 2. Decision (proposed)

### 2.1 The act

An operator-signed `MemberRemoval { node, keys, seq, issued_at_ms, reason }`:
- signed by a **configured membership authority** (P1's external-issuer path; `GossipConfig::membership_authorities`);
- naming the node and **every key it is known to hold** (current and retained), so a rotation does not escape it;
- written to `sys/membership/removed/{node}` (a new reserved namespace), and also offered directly to each node
  (`offer_member_removal`), the way revocation checkpoints are, so a colluding member cannot suppress it by refusing
  to forward.

**Monotonic, like A1's revocation view after #402:** a removal, once seen, stands; there is no "un-remove", only a
fresh admission under a **new identity**.

### 2.2 Where it is enforced

| Layer | What a removed member gets |
|---|---|
| RPC receive (`RpcRequestRx`, the MCP loops, the SDK serve stream) | Refused before any serve path, whether it calls directly or its principal arrives through a gateway envelope |
| Gossip ingest | Updates originated by a removed node are not applied |
| Membership / SWIM | Not admitted as a peer; its liveness claims are ignored |
| TLS handshake | A client/server certificate verifier rejects a removed node's identity key, so it cannot rejoin by reconnecting. The mesh does not resume TLS sessions (since post-360 row Q's follow-up): a resumed session re-runs no verifier, so before then a member that had connected once could reconnect on its cached session |
| Knowledge (P1) | Its signatures verify as `Removed` (attributable history, never current) |
| A1 / C3 | Its mandates are refused, since the holder is removed, independent of the authority's checkpoints |

### 2.3 The design question: what does "unknown" mean for membership?

A1 fails **closed** when revocation standing is unknown: without a fresh checkpoint, protected work stops. The same
rule applied to membership would mean: a node that has not heard from the membership authority within *F* treats
**every** peer as possibly removed, and stops talking to all of them. An authority outage would then partition the
whole fleet.

Three options:

| Option | Behaviour when the membership view is stale | Cost |
|---|---|---|
| **A. Fail open on staleness** | Keep every peer not yet seen removed. Removals already seen stand (monotonic) | A removal takes effect as fast as it propagates, and a node partitioned from the authority keeps a removed peer until it hears |
| **B. Fail closed** | Refuse every peer until a fresh membership checkpoint arrives | An authority outage longer than *F* stops the mesh |
| **C. Split by layer** (recommended) | Transport, gossip and membership fail **open** (A); **protected work** already fails closed through A1 and C3 | The removed member's *authorised* work stops within A1's bound; its *presence* goes when the removal arrives |

**Recommendation: C.** Protected work is where harm is done, and it already has a closed-failing clock (A1). Presence
(gossip, liveness, being a peer) is what keeps the fleet coordinating through an authority outage. Failing it closed
would turn a single authority fault into a fleet-wide one, which is the Coordinator Trap this substrate exists to
avoid.

### 2.4 The assumption that decides whether removal is real

**A removed member must not be able to mint a new identity the fleet will accept.** If member nodes share the
fleet CA's private key (the `auto_cert_dir` development default), a removed member can issue itself a fresh
certificate and a fresh identity key, and rejoin as a stranger. Removal then only removes a *name*.

So the strict profile requires:
- the CA key held **off** member nodes (an operator-held CA, or a per-node certificate issued by an enrolment
  service);
- admission of a new identity to be an operator act, not something any holder of the CA can do.

The confinement report gains a line for it: `ca_key_on_node`, which the node **can** see (whether the CA's private
key is in its own certificate directory), reported `Present` or `Absent`. `Present` is an unmet strict setting.

## 3. What this does not claim

- **Instant removal.** It takes effect when it arrives: gossip propagation, or the operator's direct offer.
- **Removal of work already running.** In-flight work stops through C10's cancellation, not through removal.
- **Anything about a member whose CA-holding makes rejoining possible.** §2.4's profile is what makes removal mean
  something; without it, removal is a name change.

## 4. Gates (when built)

- A removed member's direct RPC, a gossip update it originates, and a reconnect are each refused; an unremoved
  member is unaffected (the plant).
- A forged removal (unknown authority, bad signature) is ignored.
- A removal seen once stands against a later view that omits it.
- A removal naming a retained key catches a node that rotated after being removed.
- With the membership authority silent past *F*: peers stay (option C), and the removed member's protected work is
  still refused (A1).
- The confinement report flags a CA key on the node.

## 5. Questions for review

1. Option **C** (split by layer), or a different stance on stale membership?
2. Is requiring the CA key off member nodes acceptable for the strict profile, given that the development default
   shares it?
3. Should a removal also **revoke the removed node's outstanding mandates** at every authority, or is "the holder is
   removed" at A1 enough?

## 6. Review outcome (2026-09-26)

1. **Stale membership: option C, split by layer.** Presence (gossip, liveness, peering) fails open; protected work
   already fails closed through A1 and C3.
2. **The strict profile requires the CA key off member nodes**, reported by the confinement report's
   `ca_key_on_node`.
3. **Removal refuses the removed node's mandates at A1** (the holder is removed); no separate revocation is issued.

## 7. As built (2026-09-26)

- **An authority is a key pair of its own, listed in the configuration** (`membership_authorities`; 2026-12-27, `deprecations.md` §290),
  and never a node's: a node's key is replaced, retired and certified for a time, and a removal is for good. No certificate and no date
  plays a part, so nobody need be there for a removal to stand. `mycelium authority` signs offline;
  `GossipAgent::carry_standing_record` applies and publishes; `removed_members` lists them.
- **Counted removals are kept** in the identity journal and written back when the shared store loses them.
- **The confinement line is `ca_key_off_node`**, a `Setting` like the report's others: `Set` when the CA key is
  absent from `auto_cert_dir`, `Unset` when it is present or there is no TLS. Same fact as §2.4's `ca_key_on_node`,
  phrased so that `Set` is the strict profile.
- **Knowledge verifies the removed node's signatures as `Revoked`**, not a new `Removed` variant: its keys join
  the revoked set, which is what makes A1 refuse its mandates too (§6.3). Attributable history, never current, as
  §2.2 asks.
- **Membership is covered on both transports.** On TCP, the connection loop drops a removed node's pings, state
  requests (since #936), signals and gossip writes (by node, and for writes by origin and signer) — each refusal counted
  at its frame (`TransportBounds::count_removed_member_frame`; `/stats` `removed_member_frames_refused` and
  `_by_frame`; `deprecations.md` §204; gate: `lib_tests::a_removed_members_refused_frames_are_counted_by_frame`; before
  2026-12-08 none was; the handshake's refusal of its certificate is counted too, as `mesh_handshakes_refused`
  `{reason="removed"}`, gate `tls::ca_race_tests::every_mesh_handshake_refusal_is_counted_by_reason`; and a TLS session
  the member opened before its removal is closed on its next frame, judged by its certificate's key, counted in
  `sessions_closed_by_removal`, gate `lib_tests::a_removal_closes_the_removed_members_live_tls_session_and_no_other`;
  before #939's review it stayed open while the member kept sending) — and the node leaves the peer table and the
  outbound writers: its data writer is evicted, the task signalled to exit, as its control lane is (before
  `c5-evict-data-writer`, a blind `remove` left the task running on its established mTLS session, fed by the shards'
  cached sender; gate: `lib_tests::member_removal::a_removed_members_data_writer_is_shut_down_and_nothing_more_reaches_it`).
  A ping's piggybacked `known_peers` never re-introduce it: a peer that has not yet applied the
  removal still lists it, and the Ping arm skips it (from #801; before, only the sender was checked, so peer
  exchange brought a removed member back — every tick with SWIM off). Gate:
  `lib_tests::test_piggybacked_removed_member_not_added`. Every insert into the peer table — the Ping arm's sender
  and piggybacked peers, SWIM's `BecameAlive` — re-checks the removed set after it inserts and takes the member out
  again, so a removal that lands between the check and the insert still wins. The removal stores the set, then
  clears the table; an inserter stores the table, then loads the set — the store-buffering pattern — so both sides
  put a `SeqCst` fence between their store and their load (`standing::remove_member`; `connection.rs`'s Ping arm,
  twice; `swim.rs`'s `BecameAlive`), and at least one sees the other. Gates, each landing a removal in the window
  through a test-only hook: `lib_tests::test_a_removal_between_the_ping_arms_check_and_insert_still_wins` (the
  sender) and `swim::tests::a_removal_between_the_check_and_the_insert_still_wins` (`BecameAlive`). The piggybacked
  peers' re-check has no hook of its own (it is the sender's code, per entry), and the fences have no test: a
  memory-model fence cannot be made to fail deterministically on a test machine. On SWIM's UDP path (`mycelium-core/src/swim.rs`, from #801; before it, this line claimed the
  connection loop covered SWIM, which it did not): a removed node's `Ping`, `Ack` and `PingReq` are dropped unanswered,
  a `PingReq` naming it is not relayed, it is never a probe target, relay or rejoin target, and a `BecameAlive` for
  it never re-enters `peers` or the fan-out watch. Each refusal is counted (`SwimState::removed_refused`). The agent
  hands SWIM the removed set at start (`SwimState::set_removed`). Gate:
  `swim::tests::a_removed_member_is_never_probed_or_taken_back_into_peers`,
  `swim::tests::a_third_partys_gossip_does_not_readmit_a_removed_member` (a third party's `Alive` for it).
- **Keys named are extended with what the node has seen:** the removal's keys, plus every current and anchored key
  the applying node holds for that member.
- **Not covered:** an HTTP client of some gateway that holds a token issued to the removed member's agents. Tokens
  are a gateway credential, not a mesh identity; revoke them in the gateway's token configuration.
- **Gate:** `lib_tests::member_removal` (three TLS nodes: refusal of untrusted and forged removals, monotonic repeat,
  keys revoked, gossip spread, writes refused, no rejoin, the unremoved member unaffected);
  `membership::tests`, `removal::tests`, `confinement::tests::a_ca_key_on_the_node_is_an_unmet_setting`.
