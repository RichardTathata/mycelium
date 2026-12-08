## [2026-12-08] ingest | a removed member's refused frames, and every refused mesh handshake, are counted (C5, the follow-up to #936)

#936 gave the `StateRequest` arm the removal check the `Ping`, `Signal`, `Data` and `SignedData` arms already had. None
of the five counted its refusal, while the UDP side did (`SwimState::removed_refused`), so a removed member that did
not know it was removed kept sending with nothing an operator could see. Detection, not prevention: one counter, by
frame, and nothing refused changes.

- Pages touched: `dev/architecture/runtime-invariants.md` (the C5 carve-out: each arm's refusal counted, the counter
  named, how a new arm joins it), `dev/operations.md` (the `/stats` row).
- Outside the wiki: `docs/operations/observability.md`, `metrics.md`, `docs/features/node-identity.md` (the removal
  bullet), `docs/design/member-removal.md`, `docs/guide/deprecations.md` §204 (`SystemStats` gains a field: a struct
  literal breaks), `CHANGELOG.md`, and `docs/plans/identity-and-lifecycle.md` (§9 O15 closed on evidence).
- Code: `mycelium-core/src/bounds.rs` (`RemovedFrame`, `HandshakeRefusal`, `TransportBounds::count_removed_member_frame`, a `const`
  assert holding the counters to `RemovedFrame::ALL`), `connection.rs` (the five arms; the `Ping` arm at its check and
  its re-check after the `peers` insert), `src/agent/http/node.rs`, `introspect.rs`, `src/agent/mod.rs`
  (`SystemStats::removed_member_frames_refused`, `mesh_handshakes_refused`), `tls.rs` (`mesh_checks`), `removal.rs`. Modelled on CR13's `StampDoor` (2026-11-13).
- Enumeration (`grep -rnE "is_node_removed|is_hash_removed|is_key_removed|removed_refused" mycelium-core/src src`):
  the five arms, now counted; the `Ping` arm's `known_peers` skip, not a refusal of the frame; `stamp_alive`'s guard,
  a second line behind the arms; the sealed-identity check (a removed key's record is `Revoked`, counted in
  `kv_revoked_key_refused`); SWIM's UDP path, counted apart; the outbound control lane and request path and the
  gateway's agent-level checks, not receive doors of the read loop.
- **The handshake, added at the coordinator's request the same day:** the published binary is a `tls` build, and on a
  TLS mesh the handshake is the door a removed member meets first, so the frame counter alone left the operator mostly
  blind. Both mesh verifiers' checks after the CA chain (`tls.rs` `mesh_checks`: `refuse_if_removed`,
  `refuse_if_client`, `refuse_if_revoked`, each returning its reason) are counted by `HandshakeRefusal` — `removed`,
  `no_identity_key`, `unreadable_names`, `client`, `consent`, `revoked` — on `KeyStanding`, which both verifiers already
  hold (no verifier given a new handle; `removal.rs`). The client, consent and revoked refusals were sibling gaps older
  than C5. Enumerated handshake-time checks besides: the CA chain (rustls's; not counted — the bulk fetch may then accept
  that certificate under its operator roots), the handshake timeout and per-source cap (counted already:
  `inbound_connections_timed_out`, `inbound_per_source_refused`), a session re-judged under new roots (counted:
  `sessions_closed_by_roots`), the bulk verifier (delegates to the fleet verifier, so counted there), federation's pinned
  verifier (another mesh's, out of scope).
- Not built: a per-member breakdown (frames and handshakes only, and an unsigned frame's origin is not authenticated); a
  count of foreign-chain refusals.
