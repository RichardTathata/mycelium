# dev/security — the v1.x security surface (WS1–WS5) + crown-jewel posture

↑ [dev/](dev.md) · canon: `docs/threat-model.md` · runbooks: `docs/operations/{rbac,sso,audit,cert-rotation,crown-jewel}.md`

Everything here obeys the **detection-not-prevention / promise-strength** posture
([runtime-invariants](architecture/runtime-invariants.md)): enforcement happens where a
resource is *served*, never by teaching Layer I a higher-layer law. All shipped
(v1.x engineering complete); plan record: `docs/plans/v1x-completion.md`.

## WS1 — RBAC / identity (`compliance` feature)

Four layers, all additive/opt-in (`src/agent/rbac.rs`, gateway middleware in
`src/agent/http/authz.rs`):
1. **Signed role claims:** `advertise_roles` writes an Ed25519 `SignedRoleClaim` to
   `sys/role/{node}`; `roles_of` returns it only if the signature verifies against the
   node's identity key learned from the cluster — a forged KV write reads back `None`.
2. **Provider-side capability authz:** `caller_authorized` enforces
   `authorized_callers` at the served path (the one place it's genuinely enforceable).
3. **OAuth2 scope gateway ACLs:** `gateway_scoped_tokens` maps bearer→`resource:verb`
   scopes; deny-by-default (unmapped route ⇒ `admin`). `/health|/ready|/stats|/metrics`
   stay public (M16 edge criterion). **Merged application routers** (`with_http_routes` —
   every companion's gateway surface) get the same bearer-then-scope layer on every route and
   their fallback; since SR1 (`deprecations.md` §233) the default-closed layer (`route_policy_gate`)
   decides on `MatchedPath`, and only a route declared public (`DeclaredRoutes`) answers without a
   bearer — until then a prefix test on the raw path left a merged path outside `/gateway/` public
   by construction (`gw.extra_routes_auth`). SR2's property test (`route_normalisation_tests.rs`) holds router and
   gates together: a URL spelled another way (percent-encoding, `%2F`, `//`, dot segments, case, `;param`,
   backslash, `%00`) resolves to nothing or to the same route under the same decision. *Fixed 2026-09-04:* the
   layer wrapped only the library's nested router, so `/gateway/reason/route`,
   `/gateway/wiki/ingest`, `/gateway/tuple/put` … answered without a bearer while the
   companion docs claimed coverage — gates in core and `mycelium-reason`, ledger entry
   in `docs/analysis/ratings.md`. Companion paths have **scope families** in
   `required_scope` (`llm:*` for reason, `wiki:*`, `board:*`, `tuple:*`, `artifact:publish` for the wasm-host gateway door since 2026-09-30), exact paths only;
   unlisted companion paths stay `admin`. *Fixed 2026-09-05 (external review, finding 4):*
   the **node-level** `/mcp`, `/signals/{kind}`, `/consensus/{slot}` were public by routing
   comment while this page and `rbac.md` listed only the four probes — `POST /mcp` `tools/call`
   invoked any cluster tool **with the node's identity** (confused deputy: provider-side
   `authorized_callers` sees the node, not the HTTP caller). Now behind the same `gateway_auth`
   layer with scopes `mcp:invoke` / `mesh:read` / `consensus:read`. `GET /bulk/{id}` stays
   public **by design** — a capability URL (64-bit random per-call nonce, fetched peer-to-peer
   with no shared bearer). The public surface is exactly: `/health|/ready|/stats|/metrics`,
   `/bulk/{id}`, the A2A descriptor and `POST /a2a` (an optional bearer on it is resolved to the
   caller principal, an unrecognised one is 401 — item 5 below). Gates:
   `regression_node_level_routes_require_bearer_when_token_set`,
   `node_level_routes_honour_scoped_tokens` (`src/agent/http/http_tests.rs`).
4. **`sys/` namespace tripwire (core, feature-free):** inbound writes naming *self* under
   `sys/identity|identity-signed|identity-proof|load|role|tuple|caller-context|consensus-accepted/{node}`
   → `warn!` + `sys_namespace_violations`, **only when the write changed what this node held and this
   node did not write it** (`counts_as_foreign_write`: a frame whose originator hash is another node's,
   or an anti-entropy entry that replaced a value it held — anti-entropy repairing its own record after
   a restart never counts; the adversarial review of #591 measured 62 false counts before) (the acceptor record and the two other identity forms since
   2026-10-10: each is written only by its own node — `persist_acceptor`, the start/rotation identity
   writers). Detection only — never make it a write guard. `consensus/decided/{slot}` is written by
   whichever node commits and `consensus/ballot/{slot}` by any proposer, so they have their own tripwire in
   Layer III instead (`ConsensusEngine::decided_floor` and `read_ballot` → `consensus_decided_floor_anomalies`:
   a value more than `2^32` above every ballot this node has **itself** observed for the slot — its promise and
   verified COMMIT ballots, never the shared ballot key, which a forger can raise alongside — counted once per
   slot; still obeyed). A slot with no ballot left ends a proposal as `Timeout` `ballot_exhausted`, never an
   overflow.
5. **Gateway caller identity (v3 item 7, 2026-09-13; `src/agent/gateway_caller.rs`):** the
   confused deputy the 2026-09-05 fix left open — every gateway dispatch (`tools/call`, `/a2a`,
   `rpc/call`, `scatter`, `emit_reliable`, `llm/*`) ran as the **node**, so layer 2's
   `authorized_callers` saw the gateway and never the client. Now the auth layer constructs a
   `GatewayCaller` (principal `oidc:{sub}` / `token:#{i}` / `token:legacy` / `anonymous` · `via`
   = this node · `scopes` = credential ∩ route, never `*`) and the node attests it (under `tls`, one signature, `call/envelope`, over
   `principal ‖ via ‖ scopes ‖ issued_at ‖ sha256(payload) ‖ id ‖ target ‖ kind ‖ claimed resource ‖ sha256(m, cm, cs, cn, ot)`); it rides inside the
   RPC payload after the nonce (**wire v12 unchanged**), `RpcRequest::payload()` strips it, and
   the provider verifies `via == sender` + the signer against the keys it knows for `via`.
   Providers authorise with **`request_authorized`** (a client by *principal* — listing the
   gateway node admits nothing; a node by id/roles as before); guardrails `check_caller` /
   `guarded_rpc_serve` and SkillRunner use it, and denial seals name the principal + `via`.
   **The gateway refuses rather than impersonates, and has no other mode** (`gateway_caller_profile` was removed in 3.0.0; `legacy` in a file or the environment refuses the start):
   forged context (ignored at the gateway / `CallerError` at the provider), missing context
   (`-32020`), over-scoped assertion (intersection by construction), and a provider without
   the `sys/caller-context/{node}` marker (`-32021` / HTTP 412, naming it, for a named target; a door that
   chooses its provider passes it over and answers its "no provider" — #802, the gateway sends only on a promise it
   holds). What still names the node: a companion's own RPC behind its HTTP route (tuple space, blackboard, wiki
   ingest, reason blobs), `/gateway/explain` and `/gateway/kv/quorum`, in the node's self envelope — decided at the gateway's door, the
   client unseen by the peer (`docs/features/gateway-caller-identity.md`).
   Gates: `gateway_caller_tests` (`src/agent/http/gateway_caller_tests.rs` — the four negative cases, the
   `authorized_callers` gate under `tls`+`compliance` with a mesh forgery, `/a2a` principal
   resolution) + `agent::gateway_caller::tests` (framing, sign/verify, tamper, unknown signer).
   **Review-hardened before merge (2026-09-14, four findings):** a gateway node
   publishes marker `"2"` and wraps its own RPCs in a signed `node:{self}` envelope, so a raw
   `/gateway/signal/emit` of RPC-shaped bytes is `Missing`, never the node; principals are
   issuer-qualified (`token:{issuer}/…`, `oidc:{idp}/{sub}`; `gateway_identity_issuer`,
   `gateway_named_tokens`); `rpc_rx` verifies at the receive boundary for every loop in every crate
   (**one carve-out, the cancel kind's receiver, §9 O14:** a frame byte-identical — SHA-256 of the whole frame — to
   one it already verified *signed* is answered that frame's own answer before the boundary, to the envelope's `via`
   only, never twice under one nonce, with no verify and no new work; only a frame that verified and that `admit`
   accepted enters the set, never keyed on an id, so a forged copy sent first cannot suppress the genuine one, and a
   lead dropped unanswered abandons its entry so the next copy is processed afresh — past the verify, whose replay window already holds those bytes, but through `provider_enforcement::check` (C3, its C4 admission) as a lead is — `src/agent/exact_repeats.rs`),
   and the LLM / MCP / explain receivers verify directly (**verifying the caller is not deciding the call**: the LLM
   receiver verified and ran until 2026-11-13, when #781's review found it never called
   `provider_enforcement::check` — the five receivers the node serves protected work through call both: `rpc_rx`,
   the MCP tool loop, the bridged MCP loop, `rpc/serve` and `handle_llm_invoke` (a tool a gateway client provides,
   `mcp/provide`, #974, is served by the MCP tool loop, so it is decided there before its stream sees the call; the
   loop serves it **only a call this node's own gateway dispatched** — `gateway_hosted_tool` otherwise — and other
   nodes' `/mcp` pass its marked record over, so a stream never takes another node's calls of a name; and a stream
   takes only a name no other node provides — refused at open, and passed over on its own node for a provider whose
   record arrives later — [log](.log/2026-12-12-mcp-provide.md), [review log](.log/2026-12-13-mcp-provide-review.md),
   [second review log](.log/2026-12-13-mcp-provide-review-2.md),
   [third review log](.log/2026-12-13-mcp-provide-review-3.md),
   [fourth review log](.log/2026-12-13-mcp-provide-review-4.md),
   [fifth review log](.log/2026-12-13-mcp-provide-review-5.md),
   [sixth review log](.log/2026-12-13-mcp-provide-review-6.md),
   [seventh review log](.log/2026-12-13-mcp-provide-review-7.md),
   [eighth review log](.log/2026-12-13-mcp-provide-review-8.md),
   [ninth review log](.log/2026-12-13-mcp-provide-review-9.md)). **Not every receiver there is:**
   `bulk_serve` carries no caller context and runs no check, and a raw `signal_rx` receiver has no public way to
   run it — each *not built* on `what-is-proven.md` (#785's review; [log](.log/2026-11-13-llm-door-provider-check.md),
   [review log](.log/2026-11-14-llm-door-review.md)). **A hosted capability's `cap.invoke/{ns}/{name}` is protected
   work at an enforcing provider** since 2026-11-14 (`provider_enforcement::protected_here`, not a wider
   `is_protected_kind`): decided on what the kind names — a `tool/*` component as the tool the MCP loop decides,
   any other namespace as `cap.invoke` on `cap:{ns}/{name}@{node}`. The wasm host's MCP bridge reaches its
   component over an in-process channel, never an RPC to its own node, **because a signal's `sender` is not
   authenticated by the connection** (`mycelium-core/src/connection.rs` delivers it as written): "from this node"
   is a field a member can set, so no door may exempt it ([log](.log/2026-11-14-hosted-capability-protected.md))); framing is three-way and malformed refuses,
   with a producer bound. Strength: *HardPrevention* at a `tls` provider; *SelfImposedPrevention* on an unauthenticated
   mesh (`CallerAttestation::UnauthenticatedMesh`). Runbook: `docs/operations/rbac.md` §7; log
   [`.log/2026-09-13-item7-gateway-caller-identity.md`](.log/2026-09-13-item7-gateway-caller-identity.md).

**WS4 OIDC SSO** (`src/agent/oidc.rs`): JWT validated against IdP JWKS, groups→scopes into
the same gate. Alg-confusion-safe (asymmetric-only allowlist *before* key selection);
iss/aud/exp checked; JWKS cached with refresh-on-unknown-kid — single-flight under lock-order
row 17 (a detached fetch task, a cached `kid` never waits), a forced refresh at most once per
30 s (2 s while no fetch has ever succeeded), one 10 s deadline per fetch (2026-10-10). A successful
fetch is authoritative — the IdP's published set, read key by key, replaces the cache, an empty set
withdrawing every key — and keys a failed fetch leaves in place serve for at most `JWKS_MAX_STALE`
(24 h) after the last success (2026-10-31, external review F4; `.log/2026-10-31-r4-jwks-withdrawal.md`).
Human-operator auth, not agent identity.

## The signing envelope: one place signs, one place verifies (2026-12-26)

`mycelium-core/src/sig.rs` builds the signed bytes, signs and verifies; format, registry and refusal names:
`docs/reference/signatures.md`. **Converted so far: the caller envelope** (`call/envelope`) and **the
federation's three records** (credential, catalogue, descriptor; `src/federation.rs` → `sign_as`, `PartnerKeys`), the consensus
messages (`src/consensus.rs` → `sign_payload`), the CA's endorsement of a node's key, and two records a node reads back as its
own: a call's window (`call_issuer::window_payload`) and a grant's use (`UseRecord::payload`), both through
`gateway_caller::{sign_as, signed_by_node}`, which the next conversions can use; a mandate's grant and a
revocation checkpoint and a proof of possession (`SignedMandateGrant::authenticity`, `SignedRevocationCheckpoint::authenticity`), whose keys come from a reader's
member view or its configured external issuers (`knowledge::issuer::verify_record_by`); and AgentFacts' two (document, field;
`mycelium-agentfacts`, through `GossipAgent::sign_origin`, which signs in the two *origin* domains only), and the contract net's six (announcement, offer,
close, award, report, assessment; `mycelium-commitment` → `sign_as`, `holds`); the knowledge layer's records, heads and cohorts and the rights
ledger's head (`knowledge::issuer::Issued` picks a record's domain by its issuer; `src/control/ledger.rs`). The other
sections of this page describe signatures a later change converts. The rules a conversion keeps:

- **One form, and nothing that says whether to ask for it.** The caller envelope had a second signature without a target, for
  providers of an older release, and a provider asked for the full one only where it held the gateway's marker. A member that
  deleted the marker brought the weak form back. A rule that turns on the presence of a record any member can delete fails
  open; the marker is gone with the form it guarded.
- **Keep the keys read for an author, and compare with the keys trusted now at each use** (`CoreCtx::sig_keys`,
  a `sig::KeyCache`): the cache saves the reading and holds no trust. One cache serves the node. The caller envelope takes its
  keys through `gateway_caller::verifying_public_keys_for`, which adds this node's own current key to what
  `CoreCtx::trusted_public_keys` gives: a gateway calls its own tools, and its new key is in use before its record is judged.
- **A caller names a domain, never a suite.** `Domain<S>` holds both, and `S` (`Fleet`, `Origin`, `Unscoped`) decides
  what the caller must state, so a missing fleet id does not compile. The wrong *constant* does: each converted
  reader needs a forged-record test of its own.
- **Candidate keys come from the author the record names**, never from the hint. The hint only filters them. Never store or
  index by hint, and never use signature bytes as an identity: the same payload signs differently each time.
- **A signature has one accepted encoding**, which takes more than the hint: strict DER and the low `s` for P-256 (either
  value verifies, so `p256_high_s` refuses the other), `S` below the order for Ed25519, canonical base64. A signer outside
  the library must normalise `s`.
- **Reading a public key is not free**: the prime-order check costs about a verification. Keep the `PublicKey`.
  `federation::PartnerKeys` is the pattern where configuration holds raw keys: it reads each once and asks the
  configuration's own rule which are acceptable now, so there is one rule. A key that cannot be read gets a refusal of its
  own, never the author's *bad signature* — but only when the author has no usable key left, or every forger is told of it.
- **An *origin* record states its fleet, and a reader inside a fleet does not believe it:** it compares the statement with its own
  id before it verifies (`SignedField::verified_in`). `sig::verify` alone would accept any fleet the record names.
- **Another library's Ed25519 `verify` is laxer than ours** (a small-order `R`): the reference lists the exact checks.
- **A raw signing function refuses `mycelium/sig/`** (`sig::is_enveloped`): `GossipAgent::sign_with_identity`. Add the test to any new function that
  signs bytes it is handed. **The one exception is `tls::sign_bytes`**, which most records signed today go through: its
  callers build the message and hold the key. The signature-sites check lists each of its callers.
- **ML-DSA and ECDSA are randomised inside the backend**, so the seam records the signature, not the randomness
  (`sim_seam::input_bytes`).
- **A new domain** is a line of `registry!` and a line of `tests/fixtures/sig-v3/generate.py`'s own table; the test
  `the_registry_and_the_vectors_agree` fails on one without the other.
- **A new signing site fails CI** (`scripts/check-signature-sites.py`, by type through clippy's `--force-warn`, which an
  `allow` does not silence), and so does a baseline line whose site is gone. A conversion lowers its lines. The list can
  also grow, but a new or raised line must say why on the line.

## Every signature the substrate verifies is domain-tagged (2026-10-09, 2.32.0)

The identity proof was a bare signature over the key history (`32 × N` bytes, nothing more) and a consensus
payload was signed bare too; a `PrepareAck`/`Promise` carries the **proposer's** `accepted_value` back, so a
member could have a victim sign a value embedding the member's key at a 32-byte boundary, publish that signed
answer as `sys/identity-signed/V`, and be merged into V's key set through V's own trusted key — then sign as V.
Now: an identity proof signs `mycelium.identity/proof/1 ‖ u32 len ‖ history`
(`helpers::identity_proof_message`). A consensus message is signed in the envelope (`sig::domain::CONSENSUS_MESSAGE`,
`ConsensusEngine::sign_payload`), so it is bound to the fleet and the key as well; its verifier takes the signer's trusted keys as
`CoreCtx::trusted_public_keys`, each read once and kept (`sig::KeyCache`). What is kept is a key read, never an answer per
node: who a key speaks for is asked again for every message (`a_kept_key_follows_what_is_trusted_now`). `GossipAgent::sign_with_identity` signs what it is given, so its doc states the contract:
the caller owns the message's domain. Tests:
`a_signed_consensus_answer_is_not_an_identity_proof`, `an_acceptor_answers_only_a_request_signed_as_a_consensus_message_of_its_fleet`,
`a_bare_identity_proof_is_refused_now_the_window_is_closed`. Row F also tags **KV `SignedData`**
(`mycelium.kv/update/1`, `framing::kv_signing_message`; no other form is read), so only role claims, audit records and revocation events are still untagged
(`what-is-proven.md`).

**Row F's other two (2026-10-12).** Under `[tls]` an unsigned `Data` frame was applied — and the node itself sent
twenty-four kinds of write unsigned (twenty-three in the agent; #611's review found the connection handler's
quorum-evidence write in a file the first gate exempted whole) (membership, mailboxes, state machines, opacity, the gateway's routes, the
soft-state advertiser), so a refusal would have dropped a fleet's own traffic. Every write site now goes through
`framing::local_kv_wire_msg`, `scripts/check-signed-dispatch.sh` keeps a bare dispatch from returning, and
`kv_require_signed_frames` refused the frame (default off for 2.33.0). **Row F2 flipped it:** a TLS node refuses an unsigned frame and a bare KV signature
with no setting to change it (the setting went at 3.0.0); the two self-authenticating records (sealed identity, CA-verified certificate) stay exempt. The review's first finding was worse than the unsigned
frame: a **signed** frame's `signer` was never bound to its `sender`, so a member's own valid signature carried a
write attributed to anyone — now refused (`kv_signer_mismatch`). Anti-entropy is the stated residual — a
`StateResponse` entry carries no author, so the refusal is bypassable there — restated by F2, not closed (a
signed `SyncEntry` is a wire change).
And the certificate key: `tls::ed25519_key_from_cert_der` now reads the SPKI structurally (rustls-webpki), because
the byte-scan's premise — "the cert is CA-validated" — covered the issuer, not the bytes; a node holding the CA key
chooses its certificate's serial. **The lesson:** a safety argument of the form "the input is validated" has to
say *by whom*, and whether the validator is the adversary.

## The identity-proof window, and a diagnosis that was wrong (2026-09-24)

`require_identity_proofs` defaults to **`true`** since post-360 plan row S (2.34.0;
`docs/guide/deprecations.md` §41). An identity entry this node cannot authenticate is rejected rather
than accepted-and-flagged. It was first flipped to `true` on 2026-09-23 and reverted the next day.
**Read the correction first, because the original write-up of this section asserted a cause it had
not checked.**

### The correction

The revert was triggered by an intermittent `S12 leader election … Nodes disagree on leader` in the
overlay Docker suite, after twelve consecutive greens. That failure was attributed to the flip. **It
cannot have been caused by it.** Every identity writer and both readers (`prewarm_peer_keys`,
`start_identity_watcher`) live inside the `if let Some(ref tls_cfg) = self.config.tls` block in
`src/agent/lifecycle.rs`; the overlay suite's nodes are the demo binary, which configures no TLS,
and the compose file sets no TLS env. With no TLS there are no `sys/identity/` entries, the
validator never runs, and **the flag is inert**.

So S12 was not the flip, and not #369's election-rule change either — that landed after the failing
commit. It was explained later the same day ([the S12 log](.log/2026-09-24-s12-leader-election-open.md)):
S12 joined no group, so each node's election had a quorum of one and committed its own candidate
before exchanging a vote; closed by the electorate refusal (#377).

The mistake is worth naming because it is the same one the [testing
page](testing/testing.md) warns about, run backwards: a red run was taken as evidence about a
*cause*, on the strength of "it was the only change in that commit", without checking whether the
mechanism could reach the test. One correlation, six documents.

### What is real

Identity and proof *were* two separate `kv_set` calls — two gossip messages with no ordering
between them. In a **TLS** fleet a peer could therefore learn an identity before its proof, reject
it, and hold no key for that node until the proof arrived. The key recovers by itself
(`start_identity_watcher` subscribes to the broader `sys/identity` prefix, not `sys/identity/`,
precisely so a late proof re-validates its entry), so the window is transient — but a one-shot
decision taken inside it would not be.

That is a **hazard, not an observed failure**, and the distinction is the whole point of this
section. It justifies the fix on its own; it does not justify a story about a cluster splitting.

### The fix: Phase 3b's sealed record

`sys/identity-signed/{node}` carries `version(1) ‖ history ‖ proof(96)` — the same key history and
the same proof, in **one** KV entry. One entry cannot arrive in two parts, so the hazard is removed
**by construction rather than by timing**, which is the only kind of removal worth having. Every TLS
node writes it *and* the legacy pair, so a node predating the release still learns keys; readers
prefer it; and with `require_identity_proofs` set, readers accept **only** it — the pair is refused
not because it is invalid but because it is two messages.

Rotation writes the sealed record too. It has to: readers *prefer* it, so a rotation that updated
only the pair would leave every proof-requiring peer reading the pre-rotation history and never
learning the new key. Any time a reader gains a preference, every writer of the old thing is a bug
until it writes the new one.

### Row S: the default, flipped again (2026-10-13)

Re-examined before flipping: the revert's cause was S12's quorum of one, not this flag, and the window
it named is closed by the sealed record (2.14.0). What the default closes is the residual rows F and Q
left: a member garbling another node's sealed record and proof and writing a bare key list naming its
own key — a valid frame under its own signature — was merged at every receiver, reaching the
verify-only history set (`CoreCtx::history_keys`: forged audit history) and, for a node on a legacy
certificate, its live trusted set (full impersonation; no such set since 3.0.0). Pinned by
`by_default_a_poisoned_identity_key_does_not_reach_the_history_set` (seen failing on
4251d50a). Two things the flip exposed beyond the value: the field's **field-level `#[serde(default)]`**
resolved a TOML file that never named it to `bool`'s `false`, not the struct's default — flipping
`Default` alone would have left every file-configured node off
(`a_config_file_that_never_names_identity_proofs_requires_them`); and the environment override read any
value but `1`/`true`/`TRUE`/`yes` as `false`, so a typo silently disabled a security default — now strict.
**The general lesson:** a field-level `#[serde(default)]` on a `bool` is `false`, whatever the struct's
`Default` says; a default flip touches both. Mixed fleet: since 2.33.0 only a tagged proof is accepted either way, so the default newly refuses
only a pre-2.3.0 node (no proof), the one `false` re-admits. **Rotation laundering** (#623's review): `rotate_identity`
built the new history from the raw `sys/identity/{self}` and signed it with the trusted prior key, so a planted key
entered the sealed record — now built from `revocation::own_history`
(`rotation_does_not_launder_a_poisoned_bare_identity_into_the_history`).

### What is pinned

The default, with its reason, in `config::tests::the_default_requires_identity_proofs`. That a
sealed record authenticates on its own and the legacy pair does not, in
`lib_tests::identity_proof_default` — `the_legacy_pair_is_refused_when_proofs_are_required` is the
canary: if it ever stops holding, the hazard is back. And end to end,
`test_identity_proofs_required_two_nodes_still_authenticate`, which states in its own doc that it
**cannot** measure a cross-process race and proves only that the sealed path is wired and
sufficient.

### The limit none of this closes

*Proofs required* is **not** *identity authenticated*. The *history* of a node never seen is taken on
first sight: a self-signed entry is accepted because there is nothing established to chain it to.
`requiring_proofs_does_not_close_trust_on_first_use` is written to **fail if that window is ever
closed**, so the claim cannot rot. **Since 3.0.0 that history is all it reaches**: `trusted_keys` reads
certificate records only, for every CA (next section), so a member cannot introduce a live key for a node
nobody has met. Audit verification still reads the history set.

## The fleet, its marker and its keys (3.0.0, 2026-12-26)

- **`fleet_profile` (`mycelium-core/src/tls/fleet_profile.rs`) is the one reader of a CA certificate**, reached through
  `root_profile` by every start, rotation, change of roots and issuing command. A new place that reads a CA calls it. It checks
  the marker against the certificate's own keys (a first CA's id is their hash), the generation, the CA flag and the
  self-signature: webpki checks none of a root's own fields.
- **`roots_close_legacy` is true for every root that passes**, so `CoreCtx::trusted_keys` never reads `peer_keys` on a node with
  `[tls]`. `peer_keys` feeds the history set and names a signer by its hash, nothing else.
- **The handshake teaches no key for records.** A node's own certificate record is the first frame on each connection it
  makes, control lanes included (`revocation::own_certificate_frame`, through `NodeTls::own_record`), and a reader judges a record it
  has just applied before it reads on (`connection::judge_applied_record`). **Both halves are needed**: a frame refused for an
  unknown signer is not sent again and comes only with the next state pull, 30 s at the defaults, and a record judged by the
  identity watcher alone loses to the frame right behind it. A lane needs the record as well: a call can leave on one before any
  data connection is up, and was refused `unknown_signer`.
- **A record handed over on each connection does not reach a call that crosses a third node.** A provider that joins through a hub
  is known to the gateway before it has pulled the gateway's record: half the first calls were refused (#753). The gateway sends the
  same envelope again (`gateway_caller::call_until_known`). **Resend the signed bytes, never a new envelope**: the replay window
  then makes "at most once" the provider's fact, whatever the first answer claimed. **Whoever sends again must** hear the answers
  to every copy already sent (a false refusal took the place of the real answer, which came to a copy nobody listened for), keep
  to the call's own deadline, and ask before each copy whether the call was cancelled. **The cancel needs the same retry**: it meets
  the same refusal, and a provider that learns the key next would run a call whose cancel it had refused.
- **A part that proves itself does not prove it was there.** The mandates and the client's signature sat outside the gateway's
  signature because each verifies alone; a relay could take one out. The statement now covers a digest of them, absence included.
- **A record that is new to a node is passed on, and no other** (`connection::pass_record_on`): straight onto each peer's connection
  queue, so it is ahead of the writes behind it, which go through the shards. With the record kept at the direct peer, a joiner's
  first write reached the rest of the fleet up to 31 s late in 3 of 25 runs. "New" is that applying it changed the store, so a
  reconnect, a replay and a restarted peer's empty store flood nothing past the first node that holds it.
- **What a record costs a reader is bounded, whoever sends it.** It is judged only when the store holds exactly its bytes, its key is
  not trusted, and those bytes were not judged before under the same roots; and only its own node is judged (`judge_node`), not the
  fleet. A genuine record under a delete marker, sent over and over, had each copy judge the whole fleet on the reader: 209 ms at
  400 records.
- **A certificate record is a certificate and the CA's endorsement of the node's key pair** (`tls/node_record.rs`, §274).
  `NodeRecord::parse` then `NodeTls::verify_node_record` is the one reader: the connection, the fold, the owner's publishing and a
  start all pass there. Without the endorsement a certificate is good for the handshake alone, and it is refused **before** the cap of
  16 keys, or sixteen forged certificates would push the real key out.
- **Rank is the first issue** (`first_issued_ms`, OID 67762.3.1), not the serial, for a node's keys and for a client's and a consent
  key's (`client_cert::Mark`; there the serial breaks the tie between two certificates of one key, which a grade depends on). The CA's
  issue list (`tls/issue_list.rs`) is what keeps a key's first issue when it is certified again. One process holds it at a time (`issued.lock`): a
  command waits 30 s and is refused, a node goes on without it.
- **A date ahead of the clock is nobody's rank.** Peers ignore such a certificate, so its key is dated again (`date_issue`), the later
  line for a key holds in the list, and neither the list nor a stored record dated ahead sets a floor for the next key
  (`revocation::dated_ahead`). A record this node owns is written over whatever stamp the store holds (`ops::kv_set_over`): one
  written while the node's own clock ran ahead otherwise stands until that time.
- **`own_newest_issuance` counts only records the CA made for this node.** It read any record under the node's prefix, so a member
  could date the node's next key a year ahead and have every peer ignore it.
- **A frame is marked as seen only when its signer has a trusted key**, or a revoked key made it: one refused before that is taken when
  it comes by another path. Holding *some* key for the signer is no answer, since any member can write a bare identity record.
- **Judged once does not mean judged already.** A node opens a data connection and a control lane at once, and both begin with its
  record. The reader of the second copy waits for the first one's judging (`connection::judged_elsewhere`); without that a call on
  the second connection was refused `unknown_signer`. It lets go of its own `judging` guard first, or two readers would wait for each
  other.
- **A key has three standings, and each reader picks one** (§277). *Live* (`trusted_keys`): neither retired nor stolen; for whatever takes
  effect now, mandates and grants included (`knowledge_keys::live_member_keys_of`). *Past* (`history_keys`, `past_identity_keys`,
  `member_keys_of`): retired keys too, never a stolen one; for a record that stands and says when it was made. A new reader that takes
  the past set for something live gives a replaced key back to whoever copied it.
- **A replaced key retires because the node says so**, not because a newer certificate exists: `rotate_identity` after `activate`, and
  `retire_replaced` at a start. The cut-off is never below a stamp the key signed. `signed_stamps.rs` keeps a ceiling on disk ahead of the
  stamps, since the clock at the next start can be behind the one that signed. Without `[persistence]` the old certificate comes
  back from a peer.
- **Which of a key's certificates stands is one rule** (`tls::stands_over`, `KeptCert::stands`): the earliest first issue, then the latest
  end. The owner publishes by it and a peer keeps by it; if the two differed, a peer could drop the certificate the owner stopped
  publishing. The first issue comes first, so that a key certified as new by a CA that lost its list gains no rank.
- **A renewed certificate is taken live, a new key at a start** (`src/agent/renewal.rs`): the same key and the same roots, so only what the
  node presents changes (`NodeTls::renewal_material`). It holds `identity_owner`, as a rotation does.
- **What a node presents and what it publishes can differ**, where it lost its files and the store has a certificate that ranks higher.
  So the published one gives way when it nears its end (`publish_before_the_published_ends`): peers read the store, and not the handshake.
- **The CA's revocation (`sys/ca-revocation/`) comes before rank** (`ca_ended::take_up`, first in `fold_node`). What the ended key
  itself ended stands, unless that key was certified after the cut-off (`Ends::upholds`). Never decide it by a record's stamp: the thief
  writes it. `EndedKeys` keeps the records of up to four signers for one key, since dropping an honest one that a thief's outbids would
  bring the key back once the thief's falls.
- **A slice of checks needs a memory that junk cannot empty, something that asks for the next slice** (`RecordMemory`, `IdentityLedger::more`),
  **and a size that grows with the pile** (`ca_ended::slice`): every pass reads the pile, so a fixed slice costs its square. The large
  slice is checked before the judging lock, which connections wait for.
  Sixty-four a fold and a shared memory cleared at 4,096 hid a genuine record for good. What this node writes or carries is counted
  directly. The watcher rests as long as each pass took (`start_identity_watcher`); a caller that waits for its own
  answer never does, since it folds on its own thread.
- **A scan for one node's records walks all of `sys/`** (`scan_kv_prefix` has an index by the first path segment only). In a loop over
  nodes it costs the square, and names are free to invent: read once and group (`rows_by_node`, `all_counted_revocations`).
- **A task that serves several channels in a fixed order starves the later ones** when a pass outlasts the pause between two changes: take
  every channel that has something in each pass (`start_identity_watcher`).
- **A revocation is judged by certificates as they were issued** (`verify_node_record_as_issued`) and gives nothing live standing: the
  same records are offered to the anchors only when valid now.
- **A statement about somebody else is never signed by a node's key** (`mycelium_core::tls::standing`). A node promises for itself, and
  its key is replaced, retired and certified for a time, so what it signed for good would fall with it, and no date in the record helps:
  the signer writes it. An authority's key has no certificate; the reader's list decides, and dropping it from the list drops all it said.
- **Absent and unverifiable are two answers** (`standing::policy`). Where absent means open, a record that does not verify must not
  read as absent, or any member opens a door by writing over it; and a node that lists no authority must not read it as closed.
- **Never read a role claim back to sign it again.** A rotation repeats the claim this process made (`IdentityLedger::role_claim`).
  Whatever is in the store may be the thief's, and signing it would launder it.
- **Work limits on untrusted records count what is new, not what is there.** The fold looked at the first eight records of a key, in
  an order a member could choose with the certificates it claimed. Now each is checked once and remembered, so junk delays a genuine
  record and cannot hide it.
- **Not trusted is not revoked.** `CoreCtx::is_key_revoked` is the only thing to report as revoked: a key without standing is one
  whose certificate record is not judged yet, as every key is at first contact and after a rotation. A healthy pair counted
  `kv_revoked_key_refused` while the two were read as one.
- **A test that waits for two nodes to know each other waits on `trusted_keys`**, not on `peer_keys`, which a handshake fills.
- **Files are read before anything is written** (`check_identity_files`, in `preflight` so `doctor` says the same): a refused start
  leaves the directory as it was. It refuses everything `load_or_generate` would, so a new refusal goes there, and a row in
  `a_refused_identity_writes_nothing_and_doctor_says_the_same` compares the directories. A rotation reads the CA and the key file it replaces first.
- **A client's key file has one form in every version**, so nothing but its name says what it is; the same for a consent public key
  sent by hand.
- Fixtures: `mycelium-core/tests/fixtures/certs/`, and 2.46's files under `2x/`, which are for refusals.

**Who this matters to beyond the mesh:** `mycelium-commitment`'s offer/award signatures verify
against keys a caller resolves, and `sys/identity/{node}` is the obvious source for a node
participant. That chain is as strong as the caller's key resolution, which for a node never seen
is TOFU on any configuration.

### What remains

A rollout, not a defect: a node accepts what its peers publish, and a peer on an older release
publishes only the pair. Turn the flag on once every node writes a sealed record
([cert-rotation](../../operations/cert-rotation.md) has the check); flip the *default* a release
later, deliberately.

## Threat model revision 2 (v3 item 8, 2026-09-13)

`docs/threat-model.md` §5 adds the four boundaries the contracts axis introduces — **D** a foreign principal across a
domain edge (item 2: transports never joined, three trust relationships apart, bilateral bundles, no leader, SWIM off in
the enforced profile), **E** an authenticated-but-abusive client (item 7 shipped: the attested `GatewayCaller`; AE0's
`indeterminate ≠ permit`; the gateway is a route-level preflight), **F** evidence confidentiality and the
hash-as-credential (item 3: opaque addresses, heads in KV and bodies in an authorised store, equivocation preserved,
evidence never grants what authorisation denies), **G** a compromised former holder and a forged epoch (item 5: the
decisive epoch invariant enforced inside the store's atomic boundary, `MandateSuperseded`, three lifecycle events
apart) — plus the shared rule *authority is recomputed, never inherited*. §6 fixes what identity, evidence and replay
artefacts may carry: verified claims and scoped attestations, never credentials; replay bundles redacted at the
recording seam with a named protected-artefact class. Items 2, 3 and 5 cite it from their PR 1 ADRs (plan §6.5, done).
Log: [`.log/2026-09-13-threat-model-rev2.md`](.log/2026-09-13-threat-model-rev2.md).

**Handover eligibility: unknown history is never eligible (2.24.0, realignment repairs A3).** An appointment's
incumbency limits (consecutive terms, cumulative tenure, cooling-off) are only as good as the history they are
evaluated over. `mandate::handover::eligible` evaluates whatever it is handed and says so; the strict form beside
it, `mandate::eligibility::eligible_strict` (`src/mandate/eligibility.rs`), takes a `TermHistory` whose
coverage its **source** established — chained terms verified at construction (a break narrows what is vouched for
to the suffix after it), an `Origin` (the role's first term or a trusted baseline), the current head — and answers
each configured rule `Eligible`, `Ineligible` or `Unknown`, never `Eligible` on history that does not suffice;
`eligibility::ready` requires the handover journal read **and** every rule decided in favour. The rule is the
same as *authority is recomputed, never inherited*, applied to a role's past: a caller's `complete: true` would
only move the assumption. Guide 21 § Eligibility; `examples/strict_eligibility.rs`;
[`.log/2026-10-05-a3-strict-eligibility.md`](.log/2026-10-05-a3-strict-eligibility.md).

**The source, built (2.26.0, #543).** `mandate::history_source::history_from_appointment_stream`
(`src/mandate/history_source.rs`) builds that `TermHistory` from an appointment stream in the knowledge layer:
pinned to one `(issuer, stream)`, walked back from **this node's reader's checkpoint** along signed `prev`
digests — the checkpoint head under a current key, older heads under any key the issuer held (the hash chain
fixes them) — so a presenter's other heads cannot add coverage. A gap or a repeated term breaks the chain; a
forked stream (since the reader was opened) vouches for nothing; a baseline binds only at the head digest it
names. Stated limits: "current" is as of the reader's checkpoint, a restart forgets a fork, and a reader that
must advance across a revoked head stays put (knowledge K2). It took three independent reviews; the first found
a version that could report full coverage over a false history. Also from its example: a consecutive-terms run
at the limit behind a stale head is now `Unknown` — a later term breaks a run. Records: `docs/design/scoped-mandates.md`
(the source the plan named, and what it vouches for) and `docs/design/knowledge-validity.md` (*a third resolver
position*: the walk's starting head must be under a current key, older heads need only be attributable — K2 unchanged).
[`.log/2026-10-07-a3-history-source.md`](.log/2026-10-07-a3-history-source.md).

**The doors that take a KV key write application keys only (2.26.0 for `sys/`/`consensus/`, #544; every owned
namespace in 2.27.0 — #549).** `POST`/`DELETE /gateway/kv`, `POST /gateway/kv/quorum` and
`POST /gateway/overlay/consistent/set` refuse every key in a namespace the substrate or a companion owns —
`OWNED_KV_PREFIXES` in `src/agent/http/authz.rs`, kept in step with `src/lib.rs`'s ownership table by
`every_namespace_in_the_table_is_classified_for_the_raw_kv_routes` — **403** `protected_key`, naming the route that owns it where there is one; the checkpointer's `ckpt/`/`ckptw/`
rows, the mesh manifest, the schema registry and an application's `agent/{node}/provision/…` report stay writable,
and `POST /gateway/overlay/log/{append,compact}` refuse a stream under `cn/`, `wiki/` or `reason/` **403**
`protected_stream` (`OWNED_LOG_STREAMS`). Under `kv:write` the KV doors could publish a governance intent, rewrite a prompt template,
enrol another node in a group, forge a capability, a requirement or a mailbox sender, plant the `sys/caller-context/`
marker or delete an acceptor's ballot; under `consensus:write` the log routes could forge a reason trace or delete a
commitment's offers. The topology escape hatch moved to
`POST /gateway/govern/topology-override` (`govern:write`; audited with `compliance` and `[tls]`).
[`.log/2026-10-07-code-gaps-doors.md`](.log/2026-10-07-code-gaps-doors.md) ·
[`.log/2026-10-07-ingest-549-551.md`](.log/2026-10-07-ingest-549-551.md).

**The read doors follow the same table (the kv:read decision, 2026-11-12; `deprecations.md` §99).** #549 closed
the writes and left the reads: `GET /gateway/kv?key=` read any key under `kv:read` — a grant record, the audit
chain, a mailbox entry — and `GET /gateway/overlay/consistent/get` did under `consensus:read`, through its raw-key
fallback. Both refuse an owned key **403** `protected_key` now (`refuse_protected_key_read`, the same predicate as
the write side, `raw_kv_writable`), naming the route that reads the namespace. `GET /gateway/kv/keys` answers names:
each row of `OWNED_KV_PREFIXES` carries `names_hidden`, set for `grant/`, `mailbox/`, `audit/`, `sys/audit/`, `sys/audit-checkpoint/`,
`sys/client-cert/`, `mandate/`, `rights/`, `sched/` and (I4) `call/`; a listing leaves those names out and a prefix inside one is 403, while
the rest stay listed because the Ops Console (`grp/`, `sys/identity`, the namespace map), CI's readiness probes
(`sys/caller-context/`) and operator procedures read them. The lesson is the verification policy's rule 1 applied
late: #549 enumerated every door that *writes* a KV key and none that reads one. Three dependants moved to routes of
their own (`GET /gateway/schedules/last`, `topology_overrides` on `GET /gateway/govern`, skillrunner's panel on
`GET /gateway/audit`, or its own `/gateway/skillrunner/invocations` without `compliance`). The test pins the
listed rows as well as the hidden ones, so a new row fails until it is classified. **Limits:** public `/stats`
counts every live key (`store_entries`); the two new reads report unsigned records
([owner-signed-records](owner-signed-records.md)). **Open:** `call/` needs a row, names
hidden, when identity-and-lifecycle I4 lands. Tests: `src/agent/http/kv_read_tests.rs`, one per door.
[`.log/2026-11-12-kv-read-guard.md`](.log/2026-11-12-kv-read-guard.md).

**The log read doors follow the write doors' table too (critique plan row CR1's follow-up, 2026-11-12;
`deprecations.md` §101).** `GET /gateway/overlay/log/scan`, `/log/subscribe` and `/log/group/subscribe` read any
stream under `consensus:read` — a commitment's offers, a wiki's proposals, a trace without `llm:read` — and the
group route also proposed a claim and wrote a position under `clog/{stream}/…` for it. They refuse a stream under
`cn/`, `wiki/` or `reason/` **403** `protected_stream` now (`refuse_owned_stream_read`), by the predicate append and
compact use (`owned_log_stream`, over `OWNED_LOG_STREAMS`, whose rows now each carry how the stream is read): before
the store is read, a watcher registered, a claim proposed or an event sent, so the answer is the same for a stream
that exists and one that does not. A stream is classified as the bytes it is stored under, after the query is
percent-decoded; a lookalike (`CN/…`, `/cn/…`, an empty name) is another stream and holds none of the owned
entries. **The key names follow the same table** (the maintainer's decision on #777): `raw_kv_name_hidden` and
`refuse_hidden_prefix` also consult `in_owned_stream_keyspace`, so `GET /gateway/kv/keys` leaves out every name
under `log/{row}` and `clog/{row}` and refuses a prefix inside one — derived from `OWNED_LOG_STREAMS`, not six more
rows of `OWNED_KV_PREFIXES`, so the two cannot drift. **A new component stream is classified only as far as this:**
`every_log_stream_in_the_table_is_classified_for_the_log_routes` fails on a `log/{name}/…` key in `src/lib.rs`'s
ownership table that is neither a row nor a stated application stream; nothing derives streams from the `append`
call sites, and `check-kv-namespaces.sh` leaves the log verbs out of its call set, so a stream with no such key in that table is open until someone adds the row (the table's doc says
so). Rule 1's enumeration found no other door that reads a stream by a name the caller chooses — no MCP tool,
no A2A skill, no companion route — and no dependant: the companions read their streams in process and `mycelium-py`'s
`ReasonClient.trace` reads `/gateway/reason/trace/{run_id}`. **Left open then, closed by the next paragraph:** `GET
/consensus/{slot}` returned a component-owned slot's value under `consensus:read`. Tests:
`src/agent/http/log_read_tests.rs`, one per door, the table's rows pinned.
[`.log/2026-11-12-log-read-guard.md`](.log/2026-11-12-log-read-guard.md).

**The routes that take a slot name classify by a table of their own (the slot decision of 2026-11-12;
`deprecations.md` §102).** A slot name is not a KV key — `leader/`, `consistent/`, `electorate/` and
`ae-seat/` are no row of `OWNED_KV_PREFIXES`, and an application may name a slot `agent/…` — so the slot routes
read `SLOT_FAMILIES` (`src/agent/http/authz.rs`), each row carrying how its decision is read (`None`: served) and
where it is proposed. **Read:** `GET /consensus/{slot}` answered every slot under `consensus:read` — an award, a
group's claim, an electorate's members around `govern:read`, a seat's attempt id. It refuses
`cn/`, `clog/`, `electorate/` and `ae-seat/` **403** `protected_slot` now (`refuse_owned_slot_read`),
before the store is read, and `consistent/{key}` exactly when the consistent-get door refuses `{key}`; `lock/` and
`leader/` stay served (decided: the operator's read of a holder has no other non-proposing route). **Propose:**
rule 1's enumeration for writes found one **consensus** route whose caller names the slot, `POST
/gateway/consensus/cross_group_propose` (the raw signal routes, which carry a caller-chosen *kind*, are below); every other proposing route builds the slot from a fixed family
(`consistent/{key}` with the key checked, `lock/{name}`, `leader/{group}`, the group subscription's
`clog/{stream}/{group}/claim` with the stream checked, `electorate/…` behind `govern:write`), and no MCP tool, A2A
skill or companion route proposes. On the unguarded route a fleet of one voting in `g` **decided** `cn/…/award`,
an `ae-seat/…` slot, `clog/…/claim`, `lock/x` and `consistent/{key}` (an owned key's too) — 200,
the value committed; `electorate/g/…` and `leader/g` were already refused by Layer III's electorate door (409
`electorate_mismatch`). It refuses all seven families now (`refuse_owned_slot_proposal`) before the engine is
built, so no ballot or acceptor record is written. What a forged decision did: an award's slot taken before the
declarer's (`award_of_verified` drops it, but the slot is taken); a seat held by no call; a lock no guard releases. **A new family is classified only as far as
this:** `every_slot_family_is_classified_for_the_slot_routes` fails on a family in `SAFETY_SLOT_FAMILIES`,
`FLEET_EXCLUSIVE_PREFIXES` / `FLEET_EXCLUSIVE_SUFFIXED` (what `is_fleet_exclusive_slot` reads, now data),
`ELECTORATE_SLOT_PREFIX`, `SEAT_SLOT_PREFIX` or the slot-name section of `scripts/kv-namespaces-nonkeys.txt` with
no row; a component proposing on a literal in none of those is open until its row is added. **Not the
owner-signed rule:** these are doors for an HTTP client; the slots' records stay as the inventory has them —
`consensus/life/…`, the legacy `consensus/committed/` reading and the acceptor's memory (*Consensus, electorates
and exclusivity*) and `cn/{requirement}/award` — and a member still proposes on any slot.
**Left open, stated:** the slot *names* are still listed by `GET /gateway/kv/keys?prefix=consensus/` (critique plan
row CR24). **The signal routes reached the same values by another door, and are closed** (2026-11-13, critique
plan row CR25; the section *A kind the caller names*, below): a `mesh:read` tap on `/signals/consensus.propose`
or `consensus.commit` received a proposed award's slot and value from a peer, and a `mesh:write` emit of a raw
`consensus.commit` frame was written as a decision by a learner without `[tls]` — both run as failing tests
before the refusal (`src/agent/http/substrate_kind_tests.rs`). So the scopes on the slot routes now bound what a
gateway client reaches of a slot's value; a member is not bound by them. Tests:
`src/agent/http/slot_guard_tests.rs` and `mycelium-commitment/tests/award_slot_route.rs`.
[`.log/2026-11-12-slot-guard.md`](.log/2026-11-12-slot-guard.md).

**`/a2a` calls only what its agent card lists (2.27.0 — #550).** The agent card
listed every advertised capability as a skill, so an external agent was offered the fleet's plumbing — provisioning
tiers (`{ns}/loading`, `{ns}/installable`), `prov-shed/*` marks, `llm-meta/*`, `artifact/librarian`,
`reason/blob-cache`, the companions' election and role marks (`.primary`/`.secondary`/`.candidate`/`.curator`, and `.store`, which the advertise doors refuse too: `capability::reserved_capability`) — none
of which answers `skill.invoke`, and **prompt skills** (`register_prompt_skill`: `mycelium-reason`'s `llm/{model}`, a
stem's `[[serve]]`), which answer `llm.invoke`. Worse, `tasks/send` resolved an id the card left out and dispatched
`skill.invoke` there, where a co-hosted receiver could run under the guessed name. One predicate now serves both
doors — `not_an_a2a_skill` (`src/agent/a2a.rs`, over `is_infrastructure_capability`), used by `card_skill_ids` and by
`resolve_skill` on the send and stream paths — so the card lists exactly what `tasks/send` will call. The rest is
refused (`-32001` on `tasks/send`, a `failed` status event on the stream), a prompt skill naming
`POST /gateway/llm/call`, because routing it through `/a2a` would reach a model without `llm:invoke`. A companion
advertising a new kind of plumbing capability adds it to `is_infrastructure_capability`. Gate:
`agent_card_leaves_out_infrastructure_capabilities`, seen failing first.
[`.log/2026-10-07-ingest-549-551.md`](.log/2026-10-07-ingest-549-551.md).

**Three generations of A2A, one send path (2.35.0 — post-360 row N).** `/a2a` serves A2A 1.0's `SendMessage`,
`SendStreamingMessage`, `GetTask`, `CancelTask`, 0.3's `message/send`, `message/stream`, and the pre-0.2 `tasks/*`
methods, and the card is at `/.well-known/agent-card.json` with `supportedInterfaces` (the old path kept for one
release, `deprecations.md` §46). The security property is that a new protocol name is **not a new door**: every send
parses into a `SendRequest` and runs `dispatch_send` (unary) or `tasks_send_subscribe` (streamed) — the federation
edge, the reservation and owner rule, `ae_preflight`, the mandate to the provider, the evidence record — so the C7
bypass matrix tries all six send names and the federated refusals (unary only; no get or cancel across the edge) are
asserted in every generation's name. A standard client sends no skill: `metadata.skillId` names one, else the
embedder's `with_a2a_default_skill` (or the configuration's `gateway_a2a_default_skill`, refused at start beside a
different code default), else `-32602`. The default is a name, not a grant — it runs the same doors. A
`taskId` is refused, so a 1.0 client cannot address another identity's task through a send. The real `a2a-sdk` drives
a node in CI (`a2a-sdk` job, `tests/a2a-sdk/`). Not moved yet: the SDKs' `A2aClient`.
[`.log/2026-10-17-a2a-current-spec.md`](.log/2026-10-17-a2a-current-spec.md).

**One reading of an A2A task (engineering review ER26, 2.43.0; `deprecations.md` §208).** The task table
(`A2aState::tasks`) is the gateway's one record of a task, and every answer about it is read from the record after the
write that decides it. Its writers: `reserve_task` (the pending entry), `TaskReservation::settle` (a send's end,
unary and streamed — it replaced `complete`, which returned nothing, so a send could not know its write was refused),
`TaskMark::set` (a stream's `working`/`input-required`, recorded before the event), `handle_tasks_cancel` (a
`canceled` record that stays, and `record_parked_completion`), `evict_stale_tasks` (TTL) and the reservation's
`Drop`. Its readers: `handle_tasks_get`, `handle_tasks_cancel` (whose answer is read from the record,
`answer_from_record`, so two concurrent cancels agree), the in-flight re-send, and `settle`'s answer to the sender.
**A cancel that has begun owns the record:** a send whose answer arrives then parks it on the call's `CallSink` and
waits until no cancel of the call is deciding (`CallSink::begin_deciding`/`decided`, a guard dropped on every exit of
the cancel and when its request ends first), then answers exactly what the record says — `canceled`, `completed` with
the recorded result, or, where the record is still pending (a cancel not recorded, or a forward whose answer is not
known), the cancel's `-32603`, never a terminal state. A pre-0.2 re-send writes only over the completed record it
re-sends. The cost is stated as §208 states it: a send can wait for its cancels' durable writes, which have no timeout
of their own (`finish_revoke`), and for the forward's answer, within 5 s and a second. Push notifications and
persistence have no reader or writer (not served; in memory). A non-blocking send is refused `-32004` by name (D13).
[`.log/2026-12-10-er26-a2a-one-reading.md`](.log/2026-12-10-er26-a2a-one-reading.md). **A stop the provider no longer
keeps is not a completion** (#956, `deprecations.md` §211): the provider keeps its newest 1 024 stop records, so a
`not_running` — *finished on its own* — is the provider's to say only where no record pushed since the call registered
has aged out; otherwise it answers `forgotten` (`ExecutionAuthority::call_stop_may_be_forgotten`). And the gateway reads
`not_running` as decisive only from the first attempt of a term's first forward (`read_repeat`; `PendingRevoke::repeat`),
since a provider that predates `forgotten` answers a repeated forward that way. Either is unknown at `/a2a`: the task
kept, `-32603`. [`.log/2026-12-11-956-forgotten-stop.md`](.log/2026-12-11-956-forgotten-stop.md).

## Threat model revision 3 draft — Boundary H (2026-09-23)

`docs/threat-model.md` §5 adds **H**, a colluding population of admitted members: the plural of §4's "trusted member
acting maliciously within its authorization", which revisions 1 and 2 model only one member at a time. Its gains
are each verified in code:
- any member may advertise any capability name, so a stolen power can be offered as a service;
- a single peer's `Supports` accepts a release under the default `ReaderPolicy`, and `min_supporting` counts records;
- one challenger of any group jams a verdict to `Rejected` or `Conflicted`;
- a key holder can reissue its own audit suffix undetected, and the chain cannot show acts never recorded.

Mitigations in force are attribution, observation by membership, reader-configured independence, mandate expiry
(which stops new admissions; admitted work needs plan A1), and domain containment. The proposals are sequenced in
`docs/plans/boundary-h.md` (rev 0.2, revised after an external design review) and are **not adopted**. The residual
is stated bluntly:
collusion and cooperation are the same behaviour, acts off the substrate are invisible, and there is no central halt
by design. Motivated by the 2026 OpenAI–Hugging Face agent incident.
Log: [`.log/2026-09-23-threat-model-boundary-h.md`](.log/2026-09-23-threat-model-boundary-h.md).

## A kind the caller names: the substrate's own are refused at the gateway (2026-11-13)

The handler table (`mycelium-core/src/signal.rs`, exact match on the kind's bytes) is one table: the consensus
acceptor and learner, the `sys.` responders, a hosted component's serve loop and a pending RPC reply all register
on it, and so does a gateway tap (`register_tap`), a client serve stream (`register_client`) and anything a raw
route emits. Ten doors take the kind from an HTTP caller. They refused protected work (C1) and the reply kinds on
the streams, and nothing else, so (each reproduced fail-first, `src/agent/http/substrate_kind_tests.rs`):

- **read:** a `mesh:read` tap on `consensus.propose` / `consensus.commit` received each proposal's and commit's
  slot and value — the data #774, #777 and the slot guard closed on the KV, log and slot routes;
- **write:** on a mesh without `[tls]`, `signal/emit` under `mesh:write` delivered a made-up `CommitTerm`, which
  every learner wrote as the slot's decision (`decode_verify` is a bare decode without `[tls]`; a commit carries no
  quorum certificate — CFT, not BFT). With `[tls]` only a replay of a tapped signed frame was possible:
  `sign_payload` covers the message, not its sender, scope or a time;
- **forged reply:** `PendingReply` claims on the nonce and `sig.sender == target` (`src/agent/rpc.rs`); a tap on
  the request's kind shows the nonce and an emit's sender is the gateway's node, so a client of the provider's
  gateway answered for it.

Two more, found by the review of #780 and the survey, each also reproduced fail-first:

- **bulk payload:** `invoke.bulk`'s ticket is `nonce ‖ port ‖ kind` and `GET /bulk/{nonce}` is public, the nonce
  its credential (`src/agent/bulk.rs`); a `mesh:read` tap on the responder's gateway read the ticket and fetched
  the caller's staged payload;
- **around `/mcp`:** `rpc/call` with `method: "cap.invoke/…"` reached a hosted component's serve loop under
  `mesh:write`, with no `mcp:invoke` and no preflight — the shape `mcp.invoke` had before closure plan C1.

**The rule now:** `SUBSTRATE_KINDS` (the consensus kinds, the two `sys.` kinds, and `invoke.bulk` by name) +
`SUBSTRATE_KIND_PREFIXES` (`src/agent/mod.rs`, ungated; `is_substrate_kind`) are refused `403 protected_kind` on
observe, serve, mailbox and send, for every token; the reply kinds on send; `cap.invoke/…` on observe, mailbox
and send (its door is `/mcp`, for the `tool` namespace); and `confine_kind` refuses a substrate kind and a reply
kind a host listed (rule `host.emit_admission` rev 2). Layer II is untouched (detection, not prevention): a
member sends and receives every kind.

**The default for a kind outside every list is open.** A new internal kind is refused only if it is named under
`consensus.` or `sys.` — **name a new node-to-node kind under `sys.`** — or if it is a string constant, which
`every_kind_constant_is_classified_for_the_gateways_doors` then makes someone classify: it reads `signal_kind`,
`consensus_kind` and every `…KIND…` constant in the library crates and companions, and each must have a row,
*refused* (checked against the doors' own functions) or *open by decision* (with its reason). It does not see a constant whose name lacks `KIND` and whose value is outside the two prefixes (outside those two
modules a constant is recognised by its name alone), nor a kind written as a literal at its call site or built
with `format!`: `skill.invoke` (in the protected list), the
companion families (`blackboard.` / `tuple.` / `wiki.`, gated by family scope), `cap.invoke/` (refused by
prefix) and a component's `comp/…`.

**Open, stated** (`rbac.md`, `deprecations.md` §103, critique plan CR26–CR29): unsigned supervisor signals
(`agent.veto` by any `mesh:write` holder, fails closed); `boundary.*`, `agent.state`, `artifact.*`,
`reason.blob.fetch` observable and sendable; a tap on an ordinary RPC kind shows the caller envelope and mandate;
the mailbox stream refuses these kinds where a member filled the mailbox; a member can still answer another
member's `rpc_call` (a gateway client cannot — `rpc.result` and `bulk.result` are refused on send);
**`MeshHandle::request` claims its reply on the nonce alone, on a result kind the application names, so a gateway
client with `mesh:read` and `mesh:write` can still forge that reply** (no library code calls `request`; CR27); a
hosted capability outside the `tool` namespace has no gateway route (*not built*, CR29); no freshness or sender
bind on a signed consensus frame.

## The owner-signed rule (2026-11-12)

**A security-bearing record kept in the gossip KV is signed by its owner and verified at read.** Any admitted member
can write or tombstone any key — Layer I's posture, kept — so a record that decides authority, admission,
cancellation, retention or audit is never trusted for where it sits. The rule constrains how an upper layer stores
and reads its own state; it adds no write guard. Its four conditions, what it does not cover (availability, and soft
state whose worst case is detected and bounded), and the inventory of every namespace a decision reads are on
[owner-signed-records](owner-signed-records.md). The inventory's open rows include the audit
chain's unsigned head, the grant `consumed` and `revoked` markers (the use marker is *Partly* since critique plan
CR2's first PR: closed at the door that made the use, a tombstone-horizon limit at any other), unsigned `cap/`/`req/`/`prov-shed` advertisements, the tally and exposure summaries, and a
caller envelope's key-less principal.

## WS2 — tamper-evident audit (`compliance`)

Per-node hash-chained signed records at `sys/audit/{node}/{seq:016x}` (a global chain would
need a sequencer = coordinator). `SignedAuditRecord` = Ed25519 over canonical bytes;
`verify_chain` returns a precise error naming the offending seq. Sealing holds lock #8 only
for seq/hash/head (~µs); signing and the KV write happen after release. `GET /gateway/audit`
(scope `audit:read`). Records are plain KV — tampering fails verification, is never blocked.
Under the same scope, `GET /gateway/records/{decision,evidence}/{sha256}` (Y4) serves the record a span names, its exact
bytes, and for evidence the chained reference record that cites its hash (`operations/audit.md` §3a;
`src/agent/http/compliance.rs`). Decisions come from the sinks registered with the route, read through a tap per
reader (`TapSlot`) into `src/agent/record_index.rs` — never the ring's lock.

## WS3 — crown-jewel posture (feature-free)

Threat frame: the twin/fleet-state is the concentrated SPOF map; the question regulated
buyers ask is *blast radius*, not "is it secure" (brokered competitors can't answer it —
their broker IS the crown jewel). Two opt-in controls:
- **`DataAtRestCipher`** hook (`src/persistence.rs`) at the four on-disk boundaries (WAL
  append/replay, snapshot write/read). Key custody is the operator's (wrap a KMS); scope is
  disk only.
- **`EgressPolicy { allow_hosts }`** — a **hostname** allow-list, enforced at every outbound HTTP
  path the substrate chooses (MCP bridge, capability probes, LLM backends, SkillRunner, the wasm host,
  the wiki sink, the federation client, OIDC — the `egress.allow_list` row of
  [`reference/guarantee-catalogue.md`](../../reference/guarantee-catalogue.md)). Fail-closed on
  unparseable hosts. **Since 2.23.0** (realignment repairs R3, R3b, R4): every client is built by
  `mycelium::egress_client`, which re-checks **each redirect hop** (`EgressPolicy::redirect_verdict` — at
  most five, never https → http, every target on the list) where the clients used to follow ten unchecked;
  the gate reads a URL's host with the **client's own parser** (the WHATWG `url` crate — the hand-rolled one
  let `http://evil\@allowed/` through as `allowed`); and an object store is gated on the **endpoint it
  dials**, not the bucket name (`dial_hosts`). Not covered: name resolution (an allowed name resolving to a
  denied address), a cloud identity's credential traffic, redirects inside `object_store`'s own client.
- **Credential bindings at the egress gate** (post-360 row L, 2.35.0) — `[[egress_credentials]]` /
  `GOSSIP_EGRESS_CREDENTIALS` name a host (exact, never a suffix), an optional path prefix, a form (bearer, header,
  basic) and a value source; the value is read once at `start()` into `EgressCredentials`
  (`src/agent/egress_credentials.rs`), held as a sensitive `HeaderValue`, and attached only where
  `CredentialBinding::authorises_url` (`mycelium-core/src/config.rs`) says — a caller holds the placeholder
  `mycelium-credential:<name>`. The gate **follows redirects itself** (a reqwest redirect policy cannot change
  headers, and reqwest strips only `Authorization`/`Cookie` cross-origin, never a custom `x-api-key`), resolving each
  hop afresh: off the binding, no value and no placeholder. Elsewhere a placeholder request is refused before it is
  sent. Users: `[[serve]].credential`, `OpenAiBackend::with_credentials`, and `[[mcp_bridge]].credential` (a declared
  MCP bridge, `src/agent/mcp_declared.rs`; each request to the server goes through the gate as `BridgeTransport` in
  `src/agent/mcp.rs` sends it, and the answer is masked with the binding's `Redactor` before it is parsed, so a
  server's echo of the value reaches neither a gossiped `tools/` value nor a caller). Guarantee `egress.credentials`. The places a
  secret enters a node, and which use a binding, are tabled in `operations/crown-jewel.md`. Not covered: placeholders
  in a query or body, zeroisation, a `value_env` variable's presence in the process environment, a proxy the gate's
  client honours, and an `[[activation]]` command without `[activation.confine.egress]` (a separate process with no
  path to the gate; with the table it reaches the gate through its stem's egress proxy — below). A binding may name a
  `port`, and one to `localhost` in any spelling or an IP literal must (each port is a different process; pinning to the first use was rejected as
  order-dependent); only 301/302/303/307/308 are followed; two bindings on one header are refused; a refusal names a
  binding by index and name, never a field's contents (a value pasted into the wrong field was being echoed).
- **Crypto-shred erasure (WS-F, `tls`)** — `SubjectKeyRegistry` (`mycelium-core/src/erasure.rs`):
  per-subject DEK envelope encryption; GDPR erase = destroy the DEK → all ciphertext dead. The
  per-subject layer *above* the KV value, composing with `DataAtRestCipher`. Physical deletion isn't
  guaranteeable in a gossip+WAL mesh, so key-destruction is the mechanism; production custody is a
  KMS. Design: [`design/data-lifecycle-and-erasure.md`](../../design/data-lifecycle-and-erasure.md);
  runbook [`operations/data-erasure.md`](../../operations/data-erasure.md).

## WS5 — hot cert/identity rotation (`tls`)

`NodeTls` contents live behind `ArcSwap` (read via accessors per connection — never cache a
config past a rotation; no listener drain-swap needed). `rotate_identity`: generate →
publish `sys/identity/{self}` = `new‖old` → wait → activate.
**Retained-key verification (option B):** `peer_keys` accumulates a per-node key set
(union via `merge_peer_keys` — see [concurrency](concurrency/lock-free-and-atomics.md));
every verify path tries the set. Caveat: a retired key still verifies — compromise needs
explicit **revocation** (WS-D shipped the CT-style revocation log + `/gateway/transparency`
inclusion proofs, PRs #77–#82; revocation is now also applied on the consensus verify path,
audit 2026-07-15 pass 3). **Since post-360 plan row Q** revocation reaches *every* verifier
of a node's key through one answer, `CoreCtx::trusted_keys` (`mycelium-core/src/context.rs`), over
`CoreCtx::key_standing` (`mycelium-core/src/removal.rs`). Standing comes only from **certificate records**
(`sys/identity-cert/{node}/{key}`: the CA-issued certificate naming the node by `mycelium://<node>`, with the CA's endorsement):
an anchored node trusts exactly its anchored, unrevoked keys; a revocation of P counts only when signed by an
anchored key first certified after P. Records are keyed `(P, S)`, self-contained, journaled when counted, republished by the
owner. The decision record is `docs/design/revocation-authority.md` (rev 3, three design reviews); its limits — the CA
holder, the secure posture's re-issue-only recovery, legacy certificates — are stated there and in the runbook.
**The handshake too** (row Q's follow-up, 2.35.0): both sides of a mesh handshake refuse a certificate whose key is
revoked by its owner by a revocation this node counted (`refuse_if_revoked`, `mycelium-core/src/tls.rs`;
`NodeStanding::counted`, kept past the anchored set's cap) — never another node's
revocation (a node may revoke a key that is not its own) and never a provisional one (a rotated node must connect). **The mesh resumes no TLS session**: a resumed TLS 1.3 session re-runs
no certificate verifier, so any check placed in a verifier — the removal ledger since C5, revocation now — is skipped
on a reconnect that resumes. Put a new admission check in the verifier *and* keep resumption off.
**Client certificates are not mesh certificates** (identity-and-lifecycle I1): a certificate naming
`mycelium-client://{issuer}/{name}` is a service's (`mycelium tls issue --client`), refused by both verifiers after the
chain and removal checks (`refuse_if_client`); `verify_member_cert` — the chain alone — still accepts it, because the
client-cert fold (`src/agent/client_cert.rs`) judges its issuance there. A client has no revocation ledger entry: a newer
certificate for the principal **supersedes** the older key, by a per-principal high-water mark that only rises
(journaled under `[persistence]`, `identity/client-certs.journal`), so an overwrite of the newer record cannot bring the
older key back. A record counts by the certificate it holds, never by its KV write time — `sys/client-cert/` is
member-writable, like `sys/identity-cert/`.
**Consent certificates are a second principal kind in the same fold** (identity-and-lifecycle I7, PR 1, 2.41.0; in every build from 2.42.0, §196): a
P-256 key's certificate naming `mycelium-consent://{issuer}/{name}`, for `consent:{issuer}/{name}`, with a grade
extension (`consent_identity`, `mycelium-core/src/tls.rs`). The scheme is bound to the key kind — no reader accepts the
consent scheme over Ed25519, the client scheme over P-256, or both schemes — and **no grade, no consent**. Each
principal has its own mark, so a consent key never supersedes a `token:` key (H1: the defect that made this a separate
principal was a P-256 certificate superseding a `token:` key that `feed_client_keys` could not withdraw). Inside the
fold a consent key is known by SHA-256 of its point (the path names the 130-digit point), so the journal form is
unchanged. `client_key_standing` is `Unknown` for `consent:` and `feed_client_keys` feeds `token:` only, so no Ed25519
check (`cs`, possession) can be answered for a consent key. **The grade is the enrolment's claim, signed by the CA, not
a property any verifier can check** (S-presence): write it so everywhere. **The grade OID is registered**
(`1.3.6.1.4.1.67762.7.1`, IANA PEN 67762; `caGeneration` is `…67762.2.1`; the sub-arc registry is
`docs/reference/oid-arcs.md`; `deprecations.md` §196): every build issues and reads it. Until then it sat under the
documentation PEN 32473 and only a test build issued or read it. **The retired arcs fail closed in every build**: a
grade under `32473.7.1` is no consent identity (the door refuses it by name, the fold counts it), and a `caGeneration`
under `32473.2.1` reads `CaGenerationError::Retired`, never generation 0 — never reinterpreted, since an OID is
permanent once a certificate carries it. **The release rule (2026-12-04, narrowing decision (e), kept after the
registration):** a provisional OID constant would be a warning at a release, not a blocker; what blocks is a release
build, or a published crate's default, that enables `provisional-consent-grade` or `provisional-ca-generation` (now
test switches only: a gate closed on one thread) (`scripts/check-release-blockers.sh`
follows each release build through the workspace's feature graph), and mycelium-core refuses to compile either feature
without `--cfg mycelium_unstable_provisional_oids` (a `compile_error!`; `scripts/check-provisional-oid-cfg.sh`), so a
downstream crate cannot turn one on by accident. The same check refuses a release build or published default that
reaches a test-only feature (any workspace feature named `test-…` or `…-internals`, such as `mycelium-core/test-support`)
or `sim`, and any published crate's feature that reaches one (a dev-dependency may enable one; 2026-12-11,
`RELEASING.md` § 2). `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` (below) would block a
release by itself while `true`; it is `false` since I7-S's second PR, so `--release` over the tree reports no blocker. A consent point must lie on P-256 (RustCrypto `p256`), at issue and at read.
**A consent principal decides, and the record says whose statement the grade is** (I7, PR 2, 2.41.0; in every build from 2.42.0).
`grant_decision::verify` (`src/agent/grant_decision.rs`) lets **the decider's principal pick the domain** (`domain_of`), and with it the
key's kind: a P-256 point and `grant/decision-consent` for a `consent:` decider, an Ed25519 key and `grant/decision-service` for any
other. The public `SignedDecision::verify_signature` goes by the same; while it took the key's length for the kind, it held a consent
decision under a service's key. A consent signature is checked with the one P-256 verifier, `sig::verify` (`mycelium-core/src/sig.rs`), and `SignedDecision::verify_signature` returns `false` in
every build where the provisional gate is closed. The grade is inside the signed payload and must equal the grade of **the certificate at the principal's
mark** (`client_cert::consent_key_grade`): one key can hold two certificates with different grades at one path, so a
certificate whose judged issuance is not the mark's gives no grade and the decision is refused and counted
(`grade_unread`) — the owner-signed rule's "absence fails closed", and the reason the grade is not read from whatever
verified certificate sits at the path. The node records `signed_with` = `{key, grade, grade_source}` on the answer's
record, the evidence record and the envelope: `grade_source` is `operator` for a consent grade and
`certificate_scheme` for `service`. **Keep that field wherever the grade is shown**: the node's promise is the
signature, the chain, the standing and the equality of the two grades; the grade itself is the issuing operator's
statement. Consent's authority is its own table, `gateway_consent_principals` (`grant:issue` or nothing), read for a
consent decider in every build; a rule accepts a **set** of grades (`Rule::signed_with`), never a minimum, and an
unsigned decision is none of them.
**The grade is bound outside the KV** (the maintainer, 2026-11-17; #810's finding 1). A consent certificate is a KV
record: any member can write an older, genuine one back, and a node that never read the newer one — joined late, or
restarted on an empty directory — has the older as the newest it knows. So each `gateway_consent_principals` entry
names the one grade accepted (`signed_with`, required), and `decision_actor` admits a decision only when the signed
body, the certificate and the entry agree (`decision_grade_not_accepted`, `consent_grades_not_accepted`). **The lesson
beyond consent: a "newest wins" fold is only as good as what a node has read; a fact that must not roll back at a
fresh node needs an anchor outside the KV — here the operator's own configuration.** It binds the grade, not the key.
**Where a grade may be read from, and how it reaches the evaluator** (#810's review). The verified statement is the
node-local evidence journal's `signed_decision.signed_with`, which also names the certificate the grade was read from
(`certificate_issued_ms`, `certificate_sha256`). The copy on a `grant/…/refused` record is unsigned and
member-writable — never audit from it — and an issue's record carries none. The verified decision travels from
`http/grants.rs` to the preflight as a typed value with private fields (`VerifiedDecision`), built in one place: **no
enforcement point reads a grade, or a signed decision, from `params`**, so a companion door cannot assert one by
naming its point `gateway:grants/issue`. The general rule: a fact an enforcement point verified goes to the envelope
in a typed, crate-private argument, never through the request's own `_meta`.
**The developer's device is the only agent that can say how a consent key is guarded** (I7, PR 3a, 2.41.0, in every build from 2.42.0:
`mycelium dev consent`, `src/dev_consent.rs`, `mycelium-core/src/consent_key.rs`). `dev`'s software key is a `0600`
PKCS#8 file in a `0700` directory under the home, refused when either is wider, a symbolic link, or inside a worktree
(any ancestor holding `.git`). **`dev` signs with it only under a certificate graded `tty`**: a certificate calling
that key `os_presence(macos, unbound)` or `recording` is refused at enrolment and on every use
(`grade_not_this_keys`), so the signer never signs under a statement about its key that it does not make true. That
is the device's promise about itself; no node can check it, and the grade on a record stays the operator's statement
(`grade_source: operator`). The prompt is rendered from the request record a gateway served under the id, escaped,
and only `approve` or `refuse` typed at `/dev/tty` is signed; the record is read again before signing. **What that
leaves, stated:** `tty` does not mean a person typed (the tests sign through a pseudo-terminal with nobody there);
and the signed decision names the request's id and terms, not the tool or digest, so what the grant binds is the
addressed node's own copy of the unsigned request record (inventory row `grant/{agent}/{request}`, I4a). **The rule
for the next signer (the macOS shim, N7's plugin): a signer's grade is what that signer itself enforces, checked by
the signer against its certificate before it signs — never taken from the certificate alone.**
**What #813's review found, and the rules it leaves** (2026-11-19). (1) **A signature binds what it names and
nothing else.** A signed grant decision names the request's id and terms, not the tool, resource or digest, and the
node issues from an unsigned record: one approval was moved to another tool and digest, and admitted twice after the
answer was tombstoned ("a replay finds the request already answered" rested on a deletable KV record). Row I7-S
closed it: PR 1 the rewrite, PR 2 the replay (the addressed node's own journal of its answers, and a start fence where
it has none); `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `false`. **When a person is shown
something and signs, ask of every shown field: is it in the signed bytes? If not, who can change it afterwards?**
(2) **Check a record against itself before showing it**: `dev` now recomputes the arguments' digest and refuses a
record whose arguments do not hash to it, or whose resource is not its tool at its node. (3) **A prompt's decisive
lines go last, below everything the requester controls, and every field is bounded**: the requester's own arguments
scrolled the real tool out of an 80×24 terminal. Escape everything but printable ASCII, and a space after a space:
an allow-list of "letters and digits" still passed right-to-left letters, combining marks and full-width forms, and
padding laid out a copy of the prompt's own block (the confirm round). The "last on the screen" claim holds for a
terminal at least 80 columns wide; say the width wherever the claim is made. (4) **A path check is a check of the real path**: resolve links before asking whether a
directory is in a worktree; read a secret from a descriptor opened `O_NOFOLLOW` and `fstat`ed (type, owner, mode,
link count); create with `O_EXCL`; replace by rename, and remove what could not be written whole. Keep a test that
fails when the bytes are read through the path again. A file name that must be unique per principal carries a
digest: case-insensitive filesystems fold the rest. Mode bits are not the whole access check on macOS — an ACL is
not read (accepted by the maintainer for the software key, 2026-11-20), and the page, the refusal and the tool's own
output say so. (5) **Flush the terminal before a prompt** (`tcflush`): typed-ahead text with no
newline otherwise answers a bare return. It protects a person from their own keystrokes and stops no process that can
type.
**The roots can change on a live node** (identity-and-lifecycle I2, PR 1, 2.41.0): `NodeTls` holds its chain
checks behind `ArcSwap` and a **roots generation** (`mycelium-core/src/tls.rs`). `reroot_material` builds material for
the node's *current* key over a set of roots with no CA key; `activate` swaps the chain checks, then bumps the
generation (`Release`); a reader loads the generation (`Acquire`) before the verifier (`verify_member_cert_tagged`), and
the revocation fold's and the client-certificate fold's verdict caches treat an older generation as a miss — **never
clear such a cache at a change of roots instead**: a judgment running across `activate` inserts its old verdict after
the clear. **Keep apart what depends on the roots and what does not:** the chain and the dates are judged under each generation,
while an endorsement's verdict is a function of the record, the fleet and the CA keys tried, so it is kept with those named
(`EndorsementVerdict`), a refusal like an acceptance. It lives in a `RecordMemory` (`src/agent/record_memory.rs`), whose entries go
with their records: no cap and no clearing, so junk pushes no endorsement out. A fold cut short keeps what it checked. A clock that is behind makes it forget the records dated ahead of that clock, which are
refused before it is asked: one more check of each once the clock is right. **It is no
defence against junk:** any member can write certificate records, and the cache of whole verdicts in front of it is emptied at
4,096, so past that every pass judges the chain of each junk record again, holding the lock that orders one node's judging.
10,000 of them cost 21.6 s a pass in a debug build. **A kept verdict on dates stands on its side of them** (`CertSpan`): kept
until the certificate's end, a refusal made while a clock was far ahead or behind outlived the wrong clock. `fleet_server_verifier()` hands out one delegating verifier, so a client built once (the bulk fetch's)
follows. `activate` is one writer at a time (`activate_lock`) and refuses same-CA rotation material built over
roots the node no longer trusts; `rotate_identity` builds over the current roots (`rotation_after`), so the handshake and
`verify_member_cert` never trust different sets. `ca_cert_pem` must hold exactly one certificate (it used to keep the first silently). An issuer writes the CA
certificate's own subject as the issuer name: webpki finds the issuer **by name**, so the old fixed-parameter rebuild
(rcgen's default subject) only worked while every CA had that name; every CA made here is
`CN=Mycelium fleet <first 16 hex of the fleet id> CA generation <n>`. Not yet: `anchors_seen` and the client marks are not re-judged, and
nothing drives a change of roots — I2's PRs 2 and 3 (`docs/plans/identity-and-lifecycle.md` §8).
**A client's own signature** (I1, D1′): a call through `/mcp` or `/a2a` may carry `params._meta.cs`/`cn`, signed by the
principal's client key, as `call/client` for one fleet, over the principal, operation, resource, arguments' digest and `cn`. **The
fleet's id comes from the issuer, never from the gateway** (`client-{issuer}-{name}.json`; `ClientSigner` takes it as an argument and
has no default): a client that asked the gateway would sign for the fleet the gateway names. `cs.f` repeats the id unsigned, for a
refusal by name and nothing else. The gateway carries it
beside its own statement, whose signature covers a digest of it, and the **provider** checks it in `gateway_caller::verify` — binding, signature, the key's
standing (current, by the client-cert fold), freshness — and admits each `cn` once per principal → key → instance
(`client_sig.rs`). A relay that strips `cs` is refused `bad_signature`; a gateway that leaves it out makes the call unsigned, which for a principal with a certificate on
record is refused `client_signature_required` at the gateway's doors and at the provider (§9 O3, `deprecations.md`
§242; counted and served from 2.40.0).
**A client can hold a grant** (I1, second half): the request is keyed `grant/{hex(principal)}/{request}` (a node
holder stays literal), and the client proves possession with its certificate key, which the client-certificate fold
feeds into every attached execution authority's `SharedExternalIssuers` (one per principal, replaced only by a newer
issuance, so interleaved feeds cannot restore a superseded key). **A client key is never an issuer's:**
`verify_record_by` (and `verify_signed_by`, for a record not in the envelope yet) reads configured keys only, and the one reader of client keys is `GrantVerifier::check`'s
possession step (`verify_client`) — so no mandate, checkpoint, cohort declaration, head, record or removal verifies
under one. The issue signs the resource it evaluated into the grant (`bound:resource:`); the revocation evaluates that.
The SDKs sign and prove possession as the service (I1, PR 3): `McpClient` and `A2aClient` with a `ClientSigner`; the
possession proof's bytes are pinned by `tests/fixtures/possession/vector.json`, which the gateway's own `GrantVerifier`
accepts in `the_possession_vector_is_the_gateways`. The gateway checks a client's signature (and the key's standing, not `cn`) before
its preflight claims a grant's use, at `/mcp` and both `/a2a` doors (I1, PR 4), so a refused signature spends nothing. Since I3's PR 1 the mandate/grant arguments digest is RFC 8785 in every language,
with a one-release window for the pre-I3 `serde_json` form (counted, named on the record; closed by §9 O5, so a
mandate on that form is refused, `deprecations.md` §241) and a number of magnitude 2^53
or more refused wherever a mandate binds it. Rust's canonical numbers are ECMAScript's, ties to even, from `ryu`. Before
#750's review, `{:e}` rounded a tie up, so 1 220 of 299 896 sampled doubles were written differently in Rust than in
Python and TypeScript, in `cs` too. `tests/fixtures/cs/es_numbers.json` pins 606 of them in all three suites. The digest is of the
value the gateway parsed, so it needs the double every language reads: until 2026-12-20 a shipped build's serde_json lacked
`float_roundtrip` (only test builds had it, through a dev-dependency) and read some 17-digit decimals one ulp low
(`95728.27934372761`), so an SDK's digest over one was not reproduced; `scripts/check-serde-float-roundtrip.sh` now
reads the shipped graph, and the possession vector pins that decimal in all three languages. In the
window (2.40.0 to 2.43.x), a grant's binding and its proof could each be in either digest form: both are computed from
the call's own arguments, so either pairing bound exactly them. Since I3's PR 2 a grant decision may be **signed** by a supervisor holding a client
certificate (`src/agent/grant_decision.rs`): the node it is addressed to verifies the signature, the decider's key
standing, the request, its own address and freshness, and records the **signer** as the actor; a client carrying it
needs only `grant:relay`, the route's second admitted scope (`authz::alternative_scope`). A body without `signed`
is refused `decision_unsigned`, whichever scope the bearer holds (§9 O6, deprecations §259). Since I5's PR 1 a provider whose `[oidc]` sets `exchange_audience` verifies an OIDC user's **exchanged token** itself
(`src/agent/exchanged_token.rs`). The token is DPoP-bound to the gateway's node key and checked against the key that
signed its envelope, so a member that lifts it into an envelope of its own is refused (`ot_bound_to_another_key`). Its
`jti` is admitted once per provider, whichever gateway carries it, in one window that refuses rather than evicts. The
keys come from the node's one OIDC verifier, which its gateway uses for bearers too, read without waiting; a token
arriving while none is held is refused, retriable. **Lesson from #759's review:** a check and the window that remembers
its result must read **one instant** — the token's `exp` was read against the system clock and its window pruned
against the HLC, which a peer can push ahead, so a token in its last moments was forgotten as it was admitted and
admitted again. `verify_received` now reads `decision_now_ms` once and passes it to every comparison. Since I5's PR 2 the **gateway** obtains the token: for an OIDC user's action it exchanges the user's own bearer
at the IdP (RFC 8693) under its client credential, with a DPoP proof under its node key (`src/agent/oidc_exchange.rs`),
and an exchange that yields no token refuses the call; the run against Keycloak 26.8.2 is CI's `oidc-exchange-live`.

> **`sys/identity` authentication — partially closed (WS-E, in progress).** `sys/identity/{node}`
> is a plain Layer-I KV value with **no signature**, and `merge_peer_keys` **accumulates** any key
> that appears there — so historically a compromised or buggy admitted node could LWW-poison a
> peer's verifying-key set, defeating the pass-2 `signer_authorized` bind (a **Byzantine-insider**
> vector, formally outside CFT-not-BFT, closed as defense-in-depth).
> - **Phase 1a (shipped):** `tls::ed25519_key_from_cert_der` extracts a peer's key from its
>   CA-validated cert.
> - **Phase 1b (shipped 2026-07-22):** the outbound writer **harvests** each directly-connected
>   peer's CA-validated key into `peer_anchor_keys` (on `CoreCtx`) + `peer_keys`, and a
>   `sys/identity` KV key differing from the anchor trips `identity_anchor_conflicts` (`/stats`).
>   Detection + an authenticated anchor for connected peers; KV overwrites are **not yet rejected**.
> - **Phase 2 (shipped 2026-07-22):** signed `sys/identity-proof/{V}` = `signer_key‖sig` over the
>   identity history; a node signs its own entry on publish/rotation (rotation signs with the
>   *prior* key so peers chain trust). On merge (`helpers::validate_and_merge_identity`), a key
>   enters `peer_keys` only if the proof is signed by a key already trusted for V (anchor/prior) or,
>   for an unknown V, TOFU-accepts a self-signed first entry. A proof signed by an **untrusted** key
>   is **rejected** — the poisoning vector is closed for any connected/established peer. No proof ⇒
>   rollout tolerance (Phase 3 tightens).
> - **Phase 3 (shipped 2026-07-22):** config flag `require_identity_proofs` (default off then; **on**
>   since post-360 row S) — when set,
>   an identity entry *without* a valid proof is rejected outright, closing the "mimic a pre-upgrade
>   node" residual. Gated by a **config flag, not a wire bump** — Phase 3 changes no frame format
>   (proofs gossip as ordinary Data frames), so a `WIRE_VERSION` bump would gate nothing; the
>   two-release rollout discipline (enable only after the fleet fully writes proofs) is documented
>   in [cert-rotation](../../operations/cert-rotation.md).
>
> Full design: [`docs/design/identity-authentication.md`](../../design/identity-authentication.md).

## Federated domains — the trust boundary (v3 item 2, 2026-09-17)

Record `docs/design/federated-domains.md`; code `src/federation.rs` + `src/federation/`. **A domain is one
independently admitted gossip mesh.** Federation connects *exported services* across domains and **never joins
transports** — the two meshes stay two meshes, which is the whole security claim. Three trust relationships kept
apart (record §3): admission into a mesh · trust in a partner domain's identity · authorisation of one call.

The decisions that carry the boundary, each a checked thing rather than a sentence:

- **D5 — the invocation edge *is* A2A.** No second protocol; `FederatedCaller` / `verify_federated_call`
  (`federation/call.rs`) sign and verify the existing call shape. **On the wire (PR 8, 2026-09-18):** the
  credential rides on an ordinary `tasks/send` to `/a2a` in the `x-mycelium-federation-call` header
  (`federation/edge.rs`, `PresentedCall`). The gateway **authenticates at the auth layer and authorises in the
  handler** — `FederationEdge::authenticate` (signature, destination, lifetime, expiry, skew) before the body
  is read, `FederationEdge::authorize` (the export and body bindings and the policy grant) once the body has named the
  skill. The provider is told `federation:{origin}/{principal}`, never the gateway. Two rules the HTTP layer adds
  (`src/agent/federation_http.rs`): a presented credential that fails is **refused, never anonymised** (a revoked
  partner must not become an anonymous caller), and a bearer plus a credential on one request is a 400.
  Discovery is `GET /federation/catalog` under a credential for the reserved export `federation.catalog`, and
  the reply is the *filtered* list — the grant, not the export list.
- **D6 — reuse the cryptography, never the trust.** OIDC's primitives are borrowed; its issuers are not trusted.
  A `TrustBundle` (`federation.rs`) **decides which key** may sign a partner's descriptor, so a
  self-signed descriptor is not authorised by being internally consistent. Rotation and revocation are first-class.
- **A credential is good at one domain (3.0.0, `deprecations.md` §270).** `FederatedCaller::destination_domain` is in the
  signed bytes; `call.rs` → `authentic` compares it with the edge's own `DomainId` after the signature and before
  everything else, for the call and the catalogue alike. Before it, partner B could present at partner C what an origin
  both trusted had signed for B: the origin, the export and even the body all matched. The lesson is the envelope's
  *unscoped* rule: **a record with no fleet in it must say in its payload whom it is for**, and the reader compares that
  with its own name, never with one from the request. What a name cannot tell apart is two deployments that share it.
  No mixed mode with 2.x; a header without `destination` is answered with what to do. Every call binds its body; the
  switch that made it optional is gone.
- **No code path relies on an unverified catalogue (3.0.0).** The keys are constructor arguments, not settings:
  `FederationEdge::new` takes the signing key, `FederationClient::new` the partner's `PartnerTrust` entry, so *unsigned* is a refusal and not a
  posture. Before it, one unsigned reply with the highest policy revision there is made a client refuse every later
  catalogue: **remember nothing from what was not verified**, and compare a signed answer with the time of the request.
  The entry is the bundle's own type, so `TrustBundle::acceptable_keys` is the one rule for credentials and catalogues: with
  a single key in the client, a provider could not change its key without an outage at every consumer.
- **D7 — no `federation/` KV prefix.** Foreign state never enters the gossip medium. `scripts/check-kv-namespaces.sh`
  (`make check`, CI) fails on a forbidden prefix literal in production code — the plan had claimed this sweep
  existed; it was built at PR 1 when it turned out not to.
- **D25 — the NANDA boundary.** AgentFacts publication is the *edge*, not the trust root ([companions](companions/companions.md)).
- **Canonical encodings** are length-prefixed, fixed-width LE — chosen over canonical JSON because we own both ends. They
  are payloads of the signing envelope, whose domain keeps one kind of record from verifying as another; the tag they
  begin with names the layout's version. A `DomainPolicy` is configuration: never sent, never signed.
- **A gateway that goes silent is handled** (`GatewayPool`, `on_gateway_silent`); a `PartnerLink` has a
  `Refreshing` state because *reconnected is not ready*; revocation mid-partition is a first-class transition.

**The transport's first arm is built (PR 8, 2026-09-18):** `federation/edge.rs` (provider side, attached with
`GossipAgent::with_federation_edge`) and `federation/client.rs` (`FederationClient`: `PartnerLink` →
`RemoteResolver` → `GatewayPool` → HTTP, the lock never held across the await). The PR 1 harness's
`assert_never_merged` now runs **after a call has crossed** (`lib_tests.rs` →
`a_federated_call_crosses_and_the_meshes_still_never_merge`), which is when it stops being trivially true: the
membership and native-namespace legs of the release gate are met for the simplest topology. **The gate's
choreography (PR 9, 2026-09-18) — met in its in-process form:** every node under the enforced profile (§9: TLS,
SWIM off) and each mesh under its own auto-generated CA; lose the only gateway (explicit `DeliveryUnknown`s,
link `Down`), keep working locally, change the grant mid-partition, replace the gateway, reconnect (refused until
discovery refreshes, and what it refreshes to is the changed grant), retire the dead gateway
(`FederationClient::retire_gateway`), honour authority issued before the partition to its expiry and not past
it; non-merger asserted from the membership tables, the `consensus/` namespace (keys and values) and the
**connection tables** (the traces leg: `GossipAgent::connected_peers`, held connections, and the crate-internal
`writer_peers`, every attempt — ER36, `deprecations.md` §217) before, during and after; a node holding
B's CA cannot join A (`lib_tests.rs` → `the_release_gates_choreography_over_the_transport`). **The catalogue
reply is signed (PR 10a, 2026-09-18):** `CatalogReply` is signed under the domain's key over a tagged canonical
form that covers the domain **and the partner it was filtered for**, so a reply cannot be replayed to another
partner or answered by a gateway without the key; the edge always signs and the client
always verifies — an unsigned, forged, wrong-domain or misaddressed catalogue is
`ClientError::Catalogue` and the link stays `Down`. Freshness stays the resolver's job. **The gate is met
without a caveat (PR 10b, 2026-09-18):** the two-mesh **Docker** suite runs the same choreography with one
container per node and the federation link cut by `docker network disconnect` — the two things the in-process
test could not claim. `make test-federation`; CI job `federation`; files `examples/federation_node.rs`,
`docker/docker-compose.federation.yml`, `tests/integration/run_federation.sh`. Every assertion reads a node's
own tables, never a log line. **Since 2026-10-27 (adopter-surface Y7) every mesh node runs under
`secure-multi-domain`:** certificates issued off-node by a `pki` role into one volume per node, HTTPS gateways the
consumer pins, the authority, audit and electorate settings, each node's own guarantee report read for the profile
met, the evaluator and the body binding each shown refusing, and a node keeping its CA key refused at start by name.
The consumer is a bare client, not a node under the profile, so the client side's `fed.*` facts are not shown there;
**the two-domain scaffold (Y8, `templates/two-domains`, CI job `Scaffold`) shows them:** each gateway runs an edge and
holds a client for the other, and its own report reads all seven `fed.*` node facts `enforced` while it runs. **Found
there:** the edge kept no record of the credentials it had served, so the same presented call with the same body was
served again inside its window — the body binding stops a rewrite, not a replay. **Closed by #696:**
`FederationEdge::claim` (`src/federation/edge.rs`) serves a credential once per gateway, keyed by the digest of its
signed bytes until it expires, refusing a second presentation `Replayed` (-32003) and, past its bound, what it can no
longer rule out `ReplayUndecidable` (-32004) — per gateway and in memory, both stated (federation runbook § A credential
is one call).

**TLS on the edge, anchored on a pin (row 11, 2026-09-23):** `src/federation/pinning.rs`. The credential made a
federated call unforgeable; it was still **readable**, and closing that needed a trust anchor the design did not
have — partner trust is one Ed25519 key per partner, bilaterally chosen, with no X.509 material anywhere. Three
candidates, and the choice is recorded in the module doc: the public Web PKI (a root far larger than the
bilateral trust it would carry, under a design whose whole point is bilateral), an exchange of private CAs (more
machinery, a second rotation story, and a CA signs *any* name — it buys delegation, the one property a two-party
link does not need), or **pin the key in the bundle**. The third, because it is the same rule the module already
states for descriptors: *the bundle decides which key, never the document.* `PartnerTrust::tls_spki_sha256` is a
**list** (`pin_tls`/`unpin_tls`) for the same reason `retiring` exists — one pin makes a TLS key change a flag
day. Two refusals, both meaning **nothing was sent**: `Tls(PinMismatch)` and `Tls(PlaintextEndpoint)`, and
neither is a `DeliveryUnknown`, which would say *it may have run* and bar an at-most-once caller from retrying.
**The lesson worth keeping** is where the SPKI comes from: `mycelium_core::tls::ed25519_key_from_cert_der`
found a key by **scanning the DER for the Ed25519 SPKI prefix**, argued sound *because its input is already
CA-validated* — a premise absent at a pinning verifier, whose input is whatever an attacker sent, and (post-360
row F found) false inside the mesh too, where a node holding the CA key mints the certificate; the core read is
structural since. A plant puts the victim's key bytes in an attacker-signed certificate's **serial number** (it
precedes the real SPKI in the encoding) and asserts the scan is fooled while the structural read is not. The
same reasoning admits `ed25519_spki_sha256`, which *writes* the RFC 8410 encoding for an already-trusted key —
the safe direction — gated by a test that it equals the structural read of a real certificate. Gate:
`lib_tests.rs` → `a_pinned_federation_link_talks_only_to_the_key_the_bundle_names`, two gateways running the
*same* edge and differing only in their TLS key.

**Two partners on one edge (2026-09-23, landed 2026-09-25).** Every per-partner claim was tested with
**one** partner configured, where a claim about *this partner* cannot be told apart from a claim about the
edge. Planting `acceptable_keys` to return every key in the bundle, instead of the claimed origin's, left
all 24 federation tests of the day green and let one partner mint credentials in another's name: a `200`
where a `401` belongs. Now gated at two partners: per-partner catalogues, grants that do not cross, **a
trusted partner cannot speak for another trusted partner**, per-partner revocation, and **the common
neighbour is not a bridge**. No production change. `lib_tests.rs` →
`three_domains_one_edge_and_the_middle_domain_is_not_a_bridge`, plus four tests in `federation/edge.rs`.

**The budget runs both ways (2026-09-23) — the Phase-C audit's last finding, closed as a decision
with a mechanism.** `GatewayPool` metered slots per partner on the *consumer* side only: it bounded
what we send a partner, and nothing bounded what a partner sends us. The threat is not an anonymous
flood (the credential gate stops that) but a **compromised or buggy partner**, whose credentials are
by construction minted by *them*.

The alternative considered and rejected was the `rate` module's M7 shape — shared observation, local
decision — applied to partner domains: it catches a partner fanning out across several of our
gateways, and it puts **foreign domain names into `sys/`**, which is exactly what D7 prevents, and
tells every node in the mesh which partners exist and how hard each calls. It is also unbuildable
without a local counter to clamp; M7's own design is per-peer limit first, aggregate second.

So: `CallPolicy::max_in_flight_per_partner` (0 = unlimited, nobody acquires a cap by upgrading),
`FederationEdge::admit` → a `PartnerSlot` **RAII guard** (release on reply, on a later refusal, on
an unwind — a release a handler must remember is one it misses, and a leaked slot is a partner
permanently short of capacity with nothing saying so), `CallRefusal::AtCapacity` and JSON-RPC
**-32004**, kept apart from -32003 because a transient load answer must not read as a standing
authority answer. **Capacity is asked after authority**, so an unauthorised partner cannot exhaust
an authorised one's allowance. Lock-order row 40; never nested with row 38.

Two limits stated rather than implied: the count is **one gateway's** (N gateways ⇒ N × cap), and it
bounds **concurrency, not rate**. Gates: `the_edge_meters_calls_per_partner_and_refuses_rather_than_queues`
and `the_per_partner_cap_refuses_a_concurrent_call_at_the_live_gateway` — the second drives two
*concurrent* calls through a real gateway against a provider that blocks until released, because
with an instant provider the first call finishes before the second arrives and the cap is never
consulted.

**The consumer side reaches local clients — the SDK verbs (row 11, 2026-09-23):**
`GossipAgent::with_federation_clients` attaches one `FederationClient` per partner to the node, and five gateway
routes drive them: `GET /gateway/federation/{domain,partners,catalog/{domain}}` under **`federation:read`**,
`POST /gateway/federation/{connect,call}` under **`federation:invoke`** (`src/agent/federation_http.rs`, the
consumer half; handlers in `src/agent/http/federation_routes.rs`). The SDKs do **not** re-implement the edge protocol: the
signing key and the trust bundle stay in the node, so one implementation of the trust decisions serves all three
languages — the alternative would have put credential minting into two more languages and the domain's private
key into an SDK process.

Two rules this adds to the boundary:

- **The credential names the local caller, and the body cannot say otherwise** — item 7's fix at one more
  boundary. `FederationClient::call_as` takes the principal from the authenticated request; a gateway minting
  under its *own* configured principal would record a service account in the partner's evidence for work it
  never asked for, and reading it from the body would let any holder of `federation:invoke` have this domain
  vouch for an unauthenticated identity. On an open gateway the principal is `anonymous` — honest, and the
  reason the runbook says to configure tokens *before* connecting two domains.
- **A refusal states whether anything was sent.** `sent` and `delivery` (`none` · `refused` · `completed` ·
  `unknown`) travel in every refusal body, and both SDKs raise a **distinct type** for `unknown`, so the one
  outcome that must not be blindly retried cannot be caught alongside ordinary failures. The in-crate match has
  **no `_` arm**: `ClientError` is `#[non_exhaustive]` to other crates but not to this one, so a new refusal
  stops the build at the place that must decide what it means. The outbound call is also its own **AE
  enforcement point** (`gateway:federation/call`), because an evaluator guarding `/mcp` and `/a2a` and not this
  route is a remit with a third door open. Gate: `lib_tests.rs` →
  `the_gateway_verbs_carry_the_local_caller_across_the_boundary`.

**More than two domains (row 11, 2026-09-23) — what two could not state.** With exactly two domains,
*filtered for the asker* is indistinguishable from *the export list*, a grant to one partner from a
grant, and **trust is not transitive** cannot be expressed at all. The chain alpha → beta → gamma
(alpha and gamma strangers) states all three, and `lib_tests.rs` →
`three_domains_compose_without_trust_composing` pins them: gamma's link to alpha is refused
`UnknownDomain` **at the auth layer**, so it never learns what alpha exports; beta's catalogue to
gamma names beta's own export and nothing beta holds from alpha (a grant you hold is not re-exported
by holding it); alpha exports two skills, grants one, and a planted credential for the other is
refused at the edge without reaching a provider; non-merger is asserted **pairwise over all three
meshes**, since a domain joined through a third would pass a check of only the pair that exchanged
bytes; and `GatewayPool` slots are **per partner**, so a busy neighbour at a hub is not a denial of
service on everyone else — with two domains "per partner" and "per gateway" are the same number.
**Row 11 is closed.**

**What is still not built:** streaming
(`tasks/sendSubscribe` under a credential is refused: federated calls are unary, §5).
`examples/federated_domains.rs` still runs in one process and says so. Ledger: [history](history.md) → *item 2*.

## A named token is a token model (2026-09-23)

`gateway_auth`'s open-gateway predicate (`src/agent/http/authz.rs`) counted `gateway_auth_token` and
`gateway_scoped_tokens` and **not** `gateway_named_tokens`, which 2.10.0 added and `resolve_token` has honoured
since. A deployment whose only credential model was named tokens therefore ran an **open gateway**: no bearer
required, and `open_gateway_scopes` granting each request exactly the scope its route asks for — deny-by-default
inverted. Affected 2.10.0–2.12.0; `GossipConfig`'s own docs say to *prefer* named tokens, so the recommended
configuration was the affected one.

**Why it survived two audits and a fuzz campaign:** the tokens worked. Presenting one was admitted, so every
positive test passed; the only way to see the hole was to present **nothing**, and the one test that configures
named tokens sets the positional table too. Same shape as 2.11.1's unreached fuzz seeds — *a gate that looks
covered because its positive case passes*. The general lesson for this codebase: **an auth test that never sends
an unauthenticated request proves nothing about the gate**, and a predicate listing credential sources is a
completeness claim of the lock-order-table kind — adding a source means adding a term. Pinned by
`named_tokens_alone_still_close_the_gateway` (404-free negative, positive control, and the scope bound still
applied), which fails when the fix is reverted.

**The same hole, reached by a build (2026-10-02).** That fix lives behind `#[cfg(feature = "compliance")]`: the
predicate's non-`compliance` arm is `have_scoped = false`, because only `compliance` can resolve a token to scopes.
But the tables, and `GOSSIP_GATEWAY_NAMED_TOKENS`, are parsed and validated in **every** build — so the default
`mycelium` binary, given a named-token table and no positional token, started cleanly and ran open, with no
warning. Found by doc-coverage run 18 checking that the documented env var *works if followed literally* (the
`GOSSIP_CLUSTER_NAME` class, here with security impact). The check lives in `start()`, not core's `validate()`:
core's `compliance` feature can be unified on by another crate while this crate's is off, so a core-side check
could pass while the gateway still ran open. Pinned by `a_token_table_this_build_cannot_enforce_refuses_to_start`
(`src/lib_tests.rs`, `gateway` without `compliance`), seen failing on the unfixed code. The lesson extends the
one above: **a configuration a build cannot enforce must fail closed at start**, not be accepted and ignored.

**The audit that followed found three more of the class the same day** (the plan
`docs/plans/guarantees-and-rule-catalogue.md`, increment I1, §8). `[oidc]` was worse than the token tables: the
field is `#[cfg(feature = "compliance")]` and `GossipConfig` tolerates unknown keys, so the table was **dropped at
parse time** — a node the operator configured for SSO started clean and open. `[tls]` and `[gateway_tls]` exist in
every build but their enforcing code does not, so they were kept and ignored (and `domain_profile = enforced`
passed `validate()` on `tls.is_some()`, a dead field). All three now refuse in `start()` beside the token-table
check; `[oidc]` parses in every build as `OidcNotInBuild` so it *can* be refused. Also found: `with_a2a`'s warning
predicate required *no bearer*, though a bearer never gated `/a2a` — the exposed case was the silent one; the
warning moved to `start()`. Tests seen failing first: `an_oidc_table_…`, `a_tls_table_…`. **The pattern:** a
`#[cfg]`'d field plus a serde that ignores unknown keys is a setting that vanishes; a field present in every build
with `#[cfg]`'d consumers is a setting that lies. The plan's I2 report is what makes both visible by construction.

**An open gateway is a loopback gateway (2.32.0, plan `post-360-hardening.md` row P1).** The classes above
were settings a build could not enforce; this one was the *default* doing what it said. With no credential model
`gateway_auth` serves every route to `anonymous`, and the docs called that *suitable for loopback-only
deployments* — nothing checked that the deployment was one, so `http_addr = "0.0.0.0"` and no token served the
whole gateway to anyone who could route to the port. `start()` now refuses that, as field `http_addr`, unless
`gateway_allow_unauthenticated = true` (`GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED`, strict boolean) waives it, with
one warning. Decisions: **loopback** is `127.0.0.0/8`, `::1` and an IPv4-mapped loopback — `0.0.0.0` and `::`
listen everywhere and are not; a **hostname** never reaches the bind (`validate()` requires an IP literal), and
anything unparseable reads as exposed. **Every gateway build** checks it: without `compliance` the only credential
is `gateway_auth_token` (tables and `[oidc]` are refused there already). **One rule for blank secrets** (the
independent review of #598): `validate()` refuses an empty or whitespace-only token in every form, by name, and
`resolve_token` never matches a blank presented bearer. The review's case: a TOML `[[gateway_scoped_tokens]] token
= ""` with `scopes = ["*"]` counted as a credential, and HTTP/2 (served under `gateway_tls`) does not trim
`Authorization: Bearer `, so an empty bearer resolved to `*` — the env parser refused a blank named token, the TOML
path did not: two doors to one setting with different rules. `guarantee::gateway_credential_model` is the one
predicate `gw.not_open`, `gw.exposed_closed` and `start()` read; `gateway_auth` keeps its own (it reads
`ctx.oidc`). Pinned by `a_blank_gateway_token_is_refused_in_every_form` and
`resolve_token_never_matches_an_empty_presented_bearer`, both seen failing first. No HTTP/2 end-to-end test: the
unit test on `resolve_token` covers the empty string whichever transport delivers it. Visible as
guarantee `gw.exposed_closed` (`not_applicable` on loopback, `not_configured` under the waiver), required by
`secure-single-domain` **rev 3**, which refuses one node rev 2 admitted — a gateway whose only credential was a blank `gateway_auth_token`, which `gw.not_open` rev 1 read as enforced (and which `validate()` now refuses in every profile) — and otherwise names the waiver when `gateway_allow_unauthenticated` is set (the review's finding 2: an earlier draft said *refuses no node rev 2 admitted*, which the blank-token change made false). The demos' own `0.0.0.0` listeners — `three_node_demo`'s chat UI and dashboard, `llm_agent`'s UI, `federation_node`'s control port, `confined_fleet_node`'s operator port — are application code beside the library and outside this check; `docker/docker-compose.yml` publishes the waived gateways on the host's loopback only. In-repo, the two
demo nodes that bind `0.0.0.0` with no credential (`three_node_demo`, `federation_node`) set the opt-in with a
comment; `confined_fleet_node` carries named tokens. Pinned by `an_exposed_gateway_with_no_credential_refuses_to_start`
(seen failing first: it started, `Ok(())`) and `an_exposed_gateway_starts_with_a_credential_on_loopback_or_with_the_opt_in`.

**Cross-origin reads are a browser's question, not an authority (adopter-surface Y3, D28).** The Ops Console became a
static page reading each node from the browser, so a gateway needed to say which pages may read it:
`gateway_cors_origins` (`src/agent/http/cors.rs`). Off by default — the layer is not installed at all, so nothing
changes for a node that does not set it. Set, it answers **only** `GET`/`HEAD` on `CORS_READ_PATHS` and only for an
exact listed origin, echoed (never `*`), `Vary: Origin`; `*` and `null` (every sandboxed frame's and `file:` page's
origin) are refused by `validate()`. The one thing it answers before `gateway_auth` is a `GET` preflight, which carries
no credential by the browser's design; the read itself is authorised like any other, so **on a gateway with a
credential model** it widens *which pages a browser lets read an answer*, not *who may obtain one* — CORS is
enforced by the reader, and a non-browser client was never subject to it. **On an open gateway it would widen
who**: the operator's browser reaches the loopback gateway and runs a listed page's script, so `start()` refuses a
non-loopback origin without a credential model (`an_open_gateway_refuses_an_origin_that_is_not_on_this_host`, seen
failing first). The KV value route is answered for one `ui/` key only (`admits_path`), so a listed page reads the
`ui/viz` link and no other value (#693's review, finding 2). Private Network Access is not answered, stated. A write is never answered with the header, and its preflight is not answered, so a page's
JSON or bearer-carrying write is not sent. Pinned by `with_cors_unset_no_answer_carries_an_allow_origin` and
`with_cors_set_only_listed_origins_read_only_the_read_paths` (four plants each seen failing), and in a real browser by
`scripts/ops-console-render.sh`'s `unlisted-origin` and `no-bearer` cases.

**A governed group's membership is governance (2.29.0).** `/gateway/mesh/group` (`mesh:write`) refuses a group under a
live membership intent 403 `governed_group`; `/gateway/govern/group` (`govern:write`, audited) moves the node. The
handler had named *who may change an electorate* an open question since 2026-09-24; the boundary chosen is the
membership intent, because an election runs over any group and the intent is the operator's statement that this
group's population is governed. Which membership *version* an election counts stays open.

## The wasm host's doors (2026-10-10, PR #586)

Two invariants, each a refusal rather than a tripwire because the wasm host is the one place the
substrate prevents (the guest is foreign code in the node's process — `mycelium-wasm-host/src/lib.rs`):

- **A guest's emit is confined.** `mesh.emit` admits only `comp/{namespace}/…` or a host-listed kind,
  never a protected RPC kind (`mycelium::is_protected_kind`: the built-ins plus `protected_rpc_kinds`) and
  nothing from a namespace that is empty or contains `/` — `confine_kind` in
  `mycelium-wasm-host/src/confine.rs`, rule `host.emit_admission`. Why: a self-originated request reaches
  `rpc_rx` unframed and is treated as a plain member call (no mandate, no evaluator), so an unconfined emit
  of `mcp.invoke` walked past every door that checks authority for it. The protected-kind predicate is one
  ungated function (`is_protected_kind`, `src/agent/mod.rs`) and every gateway door asks it through
  `refuse_protected_kind`; a new door must ask it too. **A second per-kind rule sits on the same doors since
  2026-10-31** (external review F1, plan row R1, #714): a *companion's* kind — `blackboard.*`, `tuple.*`, `wiki.*` —
  needs the companion's family scope as well as the door's own, decided in the auth layer
  (`authz::companion_kind_gate`, with the credential's whole scope set; `companion_kind_scope` and
  `companion_kind_family` in `src/agent/mod.rs`, ungated): in a raw route's body, the kind's own verb's scope
  (`read`/`depth`/`reach`, `depth`/`reach`, `access` → `:read`; every other verb → `:write`; what one replica says to another, `.store`, is refused as the
  substrate's own, since #714's second round found a write-only token reading a board through it); in a signal stream's or the mailbox
  stream's path, the family's `:read` (a tap receives every frame; a mailbox hands on what a `:write`-gated delivery
  put there); in the serve stream's path, the family's `:write` (serving is answering). A new
  door that carries a kind, in the body or the path, must ask this gate too — `RAW_KIND_ROUTES` and
  `PATH_KIND_ROUTES` in `authz.rs` are the lists, and each companion's own tests diff the verbs it serves against
  the table. Two places do not: the wasm host's emit door (`confine_kind`)
  re-implements the same disjunction over a list `with_protected_kinds` copies in — equivalent, a second copy to keep in
  step — and `refuse_unservable_kind` (`src/agent/http/authz.rs`) checks the built-in kinds only, deliberately.
- **A `[hosts]` table names its provenance policy.** Empty `trusted_publishers` is refused at load
  (`NodeCapabilityConfig::validate`) unless `accept_unsigned = true` says otherwise on purpose — the 2.18.1
  rule: a setting a node cannot be seen to mean is refused, not run silently. The provisioner's own
  predicate (`provenance_ok`) still reads an empty list as *admit all*; the refusal lives at the unit file.
- **A catalogue line is a pair-signed record with an expiry, and an acceptance names its fleets (2026-12-27).** A key is named by its
  id (`pair:<hex>`, `sig::KeyId`) and the line carries the key, so a reader hashes the key, asks whether the id is trusted, and only
  then reads it (`sig::KeyCache::pair`). ML-DSA signing is randomised, so **a signature's bytes identify nothing**: an acceptance is
  over the line's content, a republish compares content (`same_content`), and nothing compares two encodings to learn whether they
  are one line. A round reads each line several times, so verified signatures are remembered by the digest of everything they were
  checked over (`catalog::verified`), successes only. Expiry is read after provenance, once a round (`now_ms`), by both passes and by
  the contest: an expired line of the first publisher must not hold a name. It stops new installs only (D9).
- **What an install decides, and what it does not (SR4's audit, 2026-12-19).** Integrity and authenticity are
  decided before every install the provisioner starts, and demand alone installs nothing where provenance is required
  (provenance is read before demand). Not decided: **which namespace a trusted key may provide** — any trusted key may
  hold any name, and with it the namespace's KV subtree, the operator's `[[activation]]` for it, the MCP tool and the
  rules written for it — **closed by SR5** (2026-12-20): the operator binds each trusted key to the namespaces, or
  `ns/name`s, it may provide (`[hosts].publisher_namespaces`; `Provisioner::bind_publishers`, `PublisherBindings`), read
  at the receiver and never part of the signed line. A line whose verified signer is bound elsewhere is refused
  `namespace_not_bound` at both passes, the publish route (403) and staging; where two bound keys hold one name, the
  first in `trusted_publishers` is the one a new install takes and the other is `contested` (a held install stays until a
  probe failure, a withdrawal or a restart; one rule, `first_bound`, read by
  both passes and `resolve_bound`), so CR7's sequence will compare lines of one key. An **unbound** trusted key was
  counted for one release (2.44.0, §240) and is **refused** since #1060 (`deprecations.md` §243): it has promised no
  namespace, so `PublisherStanding::refuses` reads it as a key bound elsewhere at every door, and
  `host.install_namespaced` (rev 2) reads *enforced* on every signed host; offline, `mycelium-artifact verify --unit`
  reads one node's unit and names each line it refuses `namespace_not_bound` by the provisioner's own rule
  (`PublisherStanding::refuses_install`, #1081), so CI and the node read one rule for whether a key is bound to a line —
  though not for `contested`, which depends on the other lines a node sees and `verify` does not report; a
  provisioner that binds less than its attached policy is refused `policy_binding`; a shadow-lane proposal ran under the live lane's bounds but in the
  incumbent's KV subtree and signal family — **closed by SR6** (2026-12-20): a shadow is confined to the namespace
  `{ns}.shadow` (`state_namespace`, `mycelium-wasm-host/src/runtime.rs`), and a catalogue line whose namespace ends
  `.shadow` is refused at `from_kv` and by `provision_round` as a `.shadow` name is; a trust list narrowed in process
  left live installs serving — **closed by SR7** (2026-12-20): after a provisioner's first round `require_provenance`
  and `require_reviewers` are refused by name (`TrustListError::FixedAfterFirstRound`, `fixed_after_first_round`), so a
  library's list is fixed for the process as a stem's is, and a change of list is a new `Provisioner` (in process, with
  an availability gap while it re-installs, or on restart), which re-decides; a hand-wired install chose before it
  checked — **closed by SR8** (2026-12-20): `InstallableCatalog::resolve_bound(filter, trusted, bindings, reviewers, fleet)` keeps only
  lines whose provenance verifies and that are loadable, and none in a `.shadow` or substrate name, before it takes the
  cheapest (an empty trust list chooses nothing), so a member's cheaper unsigned line is never the one chosen; the guide
  and the coop demos choose through it, the unchecked host method went at 3.0.0, and `resolve_best` is
  documented as checking nothing; substrate namespaces were closed unevenly — **closed by SR9** (2026-12-19): a catalogue line in
  `llm-meta`, `schedule`, `prov-shed`, `artifact` or `locality` (`SUBSTRATE_NAMESPACES`), or claiming a plumbing mark
  (`is_plumbing_capability`: `{x}.primary` and its kin, a provisioning tier, `reason/blob-cache`; `src/capability.rs`),
  is refused at eligibility for every publisher and not staged, while the advertise doors stay as they were; and an installed `tool/x` took over an MCP tool `x` the
  node already served, since the bridge registered unconditionally and the newest registration serves — **closed by
  SR10** (2026-12-19): the bridge registers only into a vacant name, as a gateway-hosted tool and a declared bridge do
  (`register_mcp_tool_unstoppable_vacant`); a held name is refused, counted (`mycelium_artifact_tool_name_held_total`),
  logged and recorded (`prov.activation` rev 4, `tool_name_held`), the install still serves `cap.invoke/tool/x`, and the
  catalogue's own earlier registration (a reinstall's predecessor; by name, per provisioner) does not hold the name. The
  install's registration is *yielding* (`kv_persist::Vacancy`): the operator's declared bridge registers over it,
  whichever came first, and is counted (`names_displaced`). The table, per entry point:
  `docs/plans/external-security-review-2026-12-17.md` §SR4; the pins are SR4's characterisation tests in
  `mycelium-wasm-host/src/provisioner.rs`, `host.rs` and `secure_profile_tests.rs`.

Beside them, bounds rather than refusals: a component's linear memory (`DEFAULT_MEMORY_LIMIT_BYTES`), a
stage's pull (`DEFAULT_MAX_STAGE_BYTES` and the entry's `size_bytes`), and a shadow install never bridged
as an MCP tool. The memory cap is the operator's since SR3's B1 (`[hosts].memory_limit_bytes`, 0 and above 4 GiB
refused; an entry's signed `mem_bytes` honoured only downward, an entry above the cap refused at election,
`prov.eligible` reason `memory_cap`; `deprecations.md` §234). Not built: a unit-file field for extra emit kinds.

**Execution limits (row D, 2026-10-10).** A guest call is bounded in wall-clock time, not only in
instructions: every engine has epoch interruption on, and each call and each instantiation gets
`DEFAULT_CALL_DEADLINE` (5 s; `WasmHost::with_call_deadline`, `[hosts].call_deadline_ms`) — metered or
not, the operator's entries included — ending in `WasmHostError::DeadlineExceeded`
(`mycelium-wasm-host/src/host.rs`). Guest code runs on `spawn_blocking`, never on a runtime worker
(`serve_loop`, and install's compile/instantiate/`describe`, in `runtime.rs`), and a trapped instance is
replaced from the install's compiled component, so a trap-inducing payload costs an instantiation, not a
Cranelift compile — and not even that once the install is gone (`Served::gone`, set by `uninstall`). The
tick count saturates: a deadline too large to count is no deadline, never a truncated one (wasmtime adds
the delta unchecked). Why: before this, a stem with no fuel declared ran guests unmetered on the async
task — one looping call pinned a worker for ever, and a payload that trapped bought a full compile per
request. The epoch ticker is a thread per host (wall time, outside the replay seams — the inventory
records it). `Instance::invoke` stays synchronous: an embedder calling it from async code moves it to
`spawn_blocking` as the serve loop does — the co-op `catalog`, `catalog_viz` and `mcp_toolgrowth` demos,
which call it directly, do (instantiation included).

**Activation commands confined (2.35.0 — post-360 row M).** An `[[activation]]` is a host process, not a
guest, so the wasm sandbox never covered it: by default its `command` and `probe` still run with the stem's
privileges. A unit may now name `[activation.confine]` (`ConfineDecl`, `src/capability_config.rs`) and the stem runs
both under it (`mycelium-wasm-host/src/activation_sandbox.rs`): **Seatbelt** on macOS (`sandbox-exec`, a generated
`deny default` profile, paths passed as `-D` parameters so a path is never profile text), **Landlock + seccomp** on
Linux. The Linux shape is the one to keep: both are applied to a **dedicated thread** that then spawns the command —
Landlock domains and seccomp filters are per-thread and inherited by children — so the stem's other threads stay
unrestricted, nothing runs between `fork` and `exec` (no `pre_exec`, no `unsafe`), and multi-threaded `unshare` (which
`CLONE_NEWUSER` refuses, and Ubuntu's AppArmor restricts) is not needed. Seccomp covers what Landlock cannot: UDP and
every non-TCP socket, non-TCP stream protocols (SCTP, MPTCP), Unix sockets (Landlock does not limit `connect` to a
named one), and `io_uring` (which opens sockets past `socket(2)`). Landlock's rights are taken at a **hard
requirement**: an older kernel is a refusal, never a quieter sandbox. The rule is 2.18.1's: **a profile the node
cannot apply refuses the activation by name, never runs it unconfined** — and a profile no backend can hold (a
hostname, an address) is refused at load. The guarantee report says which applies (`stem.activation_confined`,
a core guarantee since SR3, resolved from the assessor `mycelium-stem` attaches before `start()` with `attach_before_start`); the per-activation answer is `Stem::activation_confinement`. Its review (#636) found what each hook does not see: Landlock's TCP rules miss TCP Fast Open (`MSG_FASTOPEN` sends) and `listen`'s auto-bind, and seccomp's syscall-number match misses x32 — all three refused by the filter now; the always-readable set names files, not `/etc` whole (the node key's home); a profile is resolved once and held open, so a symlink a confined run plants cannot widen the next. A replaced path is re-resolved with every check (#641), and its review closed the race underneath. Every path is now resolved from `/`, one component at a time from its parent's descriptor. Symlinks are followed only until the walk enters a writable root, recognised by identity rather than spelling. The identity comes from what was opened, so a link planted inside a root, at any component and at any moment, is refused, even when the path reaches the root through an operator shortcut. On Linux, a symlink on a filesystem that holds a write root and is mounted more than once (a bind mount) is not followed either. Views through another filesystem (FUSE, overlay, NFS) are stated as undetected. Currency walks the path again, so a flipped ancestor link is seen too. Not
built: an OpenShell (container) backend, resource limits, and on Linux below Landlock ABI 6 a limit on signals.
[`.log/2026-10-17-activation-confined.md`](.log/2026-10-17-activation-confined.md).

**The activation egress proxy (2.36.0 — rows L and M's *not built* items).** Limits by host and a live list are
not something either backend can do — Landlock limits ports, Seatbelt `localhost` or any address — so they live in a
process the stem owns: `[activation.confine.egress]` (`EgressDecl`) makes the stem start a forward proxy per such
activation on `127.0.0.1` (`mycelium-wasm-host/src/activation_egress.rs`), confine the command to that one port
(`activation_sandbox::prepare_with` adds it to `connect`) and start it in a **cleared environment** naming the proxy and
a per-proxy token. The proxy matches the requested **name** to the list (`RwLock` row 64, swapped by
`Stem::set_activation_egress_hosts` or `mycelium-stem`'s `SIGHUP`), sends absolute-form `http://` requests on over the
entry's scheme through `EgressCredentials::send_once` (the gate attaches a placeholder's value only where the binding
authorises; no redirect followed — the command follows it through the proxy again), and tunnels `CONNECT` with no
header rewrite. Decided against: TLS interception with a minted CA (a key that impersonates every host, for a header
the plain-HTTP hop rewrites anyway); a KV- or gateway-held list (KV is fleet-writable — detection, not prevention —
and a route would be a door for a node-local concern). One proxy per activation rather than per stem: a port and a
token name exactly one allow-list and one set of bindings, and a proxy that cannot start refuses only its activation.
Its first review (#644) widened the point to every confined command: each starts with a cleared environment, a
binding it could read another way (a `value_file` in its read paths, a same-valued variable) refuses the start, and
an upstream's echo of a value is masked before it is relayed (`Redactor`). What stays: under Landlock the proxy's
port is open on any address (`stem.activation_egress` reads `not_configured` there), names not addresses, no
credential inside `CONNECT`, no path limit, a value returned transformed. [`.log/2026-10-18-activation-egress-review.md`](.log/2026-10-18-activation-egress-review.md).
[`.log/2026-10-17-activation-egress-proxy.md`](.log/2026-10-17-activation-egress-proxy.md).

## `unsafe` — denied in every library crate (2026-10-10, post-360 P3)

Every workspace library with code carries `#![deny(unsafe_code)]`: the root crate (`src/lib.rs`),
`mycelium-core` (`mycelium-core/src/lib.rs`) and each companion's `src/lib.rs` (sim, tuple-space,
blackboard, wiki, wasm-host, agentfacts, reason, guardrails, effects, commitment, the coop examples, and the
acceptor's model, `mycelium-model`).
`loom-spike` and `mycelium-gateway-free-tests` have empty libraries and carry nothing. **No production
`unsafe` remains**; the DEK wipe in `SubjectKeyRegistry::destroy` was the last (a `write_volatile` loop),
and is `zeroize` now (`wipe` in `mycelium-core/src/erasure.rs`, pinned by `wipe_zeroes_every_dek_byte`).
The `unsafe` left is test-only, edition 2024's `std::env::set_var`/`remove_var`, each under one scoped
`#[allow(unsafe_code)]` with its `SAFETY:` line: core's `set_test_env` (`config.rs` tests; it takes the
`env_test_lock()` guard as a parameter) and one wasm-host test (`stem.rs`, a variable unique to it). The
SAFETY lines name the real hazard — a libc `getenv` on another test thread, which no test lock prevents —
and why test code tolerates it. The census covers **library crates**:
`grep -rn 'unsafe' --include='*.rs' src mycelium-*/src examples/coop/src` minus comments and messages.
Outside it, `examples/conway.rs` (a root example binary, for `libc`) is the one example that uses
`unsafe`; `examples/conway-gpu` is outside the workspace.

The wipe's limit is the module doc's (*Copies the wipe does not reach*, `mycelium-core/src/erasure.rs`):
`destroy` wipes the key it removes and `install_key` the key it replaces
(`destroy_wipes_the_key_it_removes`, `install_key_wipes_the_key_it_replaces`, through a test-only hook in
`wipe`); `decrypt_for`'s local copy, the copy `get_or_create` returns, ring's expanded key schedule, every
live key when the registry drops, and bytes a map leaves in freed memory are not wiped. `Zeroizing<[u8; 32]>`
storage is the path to closing all but ring's; until then KMS custody is the erasure boundary
(`docs/operations/data-erasure.md`).

## Ed25519: one library, two verification modes, pinned bytes (2026-12-06, ed25519-dalek 3)

Every Ed25519 signature in the tree is made by `ed25519-dalek` (3.0.0 since rust-ecosystem-watch W10 closed;
`curve25519-dalek` 5.1.0). The library crates sign through `mycelium_core::tls::sign_bytes`. Most companions call
`Signer::sign` themselves, over canonical bytes they build. Verification comes in **two modes**, and the difference is
deliberate where it is used:

- **Strict**, `mycelium_core::tls::verify_bytes` → `VerifyingKey::verify_strict`: refuses a weak (small-order) key and
  a mixed-order or non-canonical `R`. Every record the core and `mycelium` read uses it: consensus payloads, owner-signed
  KV records, identity, audit, role claims, grants and decisions. The signing envelope, and the
  federation's records, AgentFacts, the contract net's and the knowledge layer's in it, verify strictly too, by its own rule.
- **Lax**, `Verifier::verify` (cofactorless, not strict) in `src/agent/revocation.rs` and in the companions' readers:
  `mycelium-wasm-host`'s catalog provenance. It accepts
  a small-order key with the identity signature for any message (`core.accept.small_order_key_identity_sig` in the
  fixture). A reader that trusts a key only because it is *configured* is safe either way. A reader that would take the
  key **from the record it verifies** must not use the lax mode; none of the lax readers does. `SignedFacts::verified_as_stated` (agentfacts)
  reads its own record's key and is strict; trusting that key is the caller's decision.

**Pinned, so an upgrade cannot move them silently:** `tests/fixtures/ed25519/vectors.json` (written by 2.2.0 before
the upgrade) holds the RFC 8032 vectors, signatures over fixed seeds and messages, verifying keys, the PKCS#8 bytes a
node key is written in, the records of six signing sites, and the strict/lax acceptance of eight edge shapes. The
other sites (the KV update (`framing.rs`), `CaCommitment::sign`, the revocation records, the identity proof, the OIDC exchange, the grant records) are covered only through the pinned primitive, `sign_bytes` / `Signer::sign`; a change
to the bytes such a site builds is not caught here. Every fixture entry has an owning test, which fails on an entry it
does not compute. The 914
C2SP/CCTV vectors gave identical answers on 2.2.0 and 3.0.0 (run out of tree; the result is recorded in the PR and in
the watch doc's W10).

**Randomness for keys is not a replay seam.** A key or an unguessable token draws from the OS through
`mycelium_core::sim_seam::os_random_fill` / `os_random_u64` / `generate_signing_key`, which return an error (never a
panic, never a fallback) when the OS source fails. It is never the recorded kernel's deterministic RNG: a replayed run
must not mint a predictable key. So it is not a replay seam, and `check-sim-seams` counts its callers as well as any
direct draw (`OsRng`, `SysRng`, `getrandom::`). #915's review found the first version exempted the door, which made the
gate blind to a new draw routed through it.

## JSON parsing: nesting depth is serde_json's, and `raw_value` is on (2026-12-07, RUSTSEC-2026-0650)

Every door that reads a request body parses it with serde_json, most of them straight into `serde_json::Value`:
`POST /a2a` (`src/agent/a2a.rs`, `a2a_jsonrpc_full`, public by design and parsed before any credential is looked at),
`POST /mcp` (`src/agent/http/mcp_bridge.rs`, `mcp_handler`; gated by the bearer only where a token model is configured),
the `/gateway` routes that take `Json<Value>` (`src/agent/http/kv.rs`, `gw_kv_set` on `POST /gateway/kv`;
`src/agent/http/caps.rs`, `gw_units_declare` on `POST /gateway/units/declare`, which then parses the TOML carried in
its JSON with the `toml` crate), and RPC payloads and KV records an admitted member writes
(`src/agent/call_cancel.rs`, `admit`). The only bound on nesting depth is serde_json's own limit of 128; no code in the
tree sets a recursion limit or disables it (no `disable_recursion_limit`, no `unbounded_depth`), and none names
`RawValue`.

**The limit had a hole.** axum's `json` feature turns on serde_json's `raw_value`, so it is on in every gateway build.
With it, serde_json before 1.0.157 read an object keyed `$serde_json::private::RawValue` by parsing its string with a
fresh deserializer, and the depth limit started again at every layer: the advisory's 400-layer payload (1.7 MB, under
axum's 2 MB body limit) is 48 000 levels deep and aborts the process. Fixed by serde_json 1.0.157, which every
manifest now requires: it refuses a token object nested inside another (`unsupported nesting of RawValue`). One layer
is still unwrapped and re-parsed, so **the effective depth with `raw_value` on is about 256** (128 outside the token,
128 inside it), not 128. Pinned by `deeply_nested_raw_value_json_at_mcp_is_refused_not_a_crash` and, under `a2a`,
`…_at_a2a_…` (`src/agent/http/http_tests.rs`): each door gets the payload from its own child process (a stack
overflow aborts the whole process, so it cannot run in the harness), waited on with a deadline, and must answer
`-32700` while `/health` still answers.

*Informational, not a defect we act on:* the single-layer unwrap is a parser differential. A body
`{"$serde_json::private::RawValue":"<json>"}` parses here as `<json>` itself, where any other JSON parser (a proxy, a
WAF, an SDK) sees an object with one string member. No door we know of decides on a body as another parser saw it:
a federated credential binds the raw bytes (`a2a_jsonrpc_full`), a client signature the canonical form of the `Value`
this node parsed. A filter placed in front of the gateway that inspects JSON would be the case to check. RUSTSEC-2026-0649 (a `RawValue` deserialized from a `Map` is not validated) has no reader in
the tree.

**Keep in mind:** a dependency's feature can open a parsing path our code never names. When an advisory is gated on a
serde_json feature, check `cargo tree -e features -i serde_json`, not our own manifests.

## TLS key exchange: one explicit provider, `X25519MLKEM768` first (2026-12-08, post-quantum PQ1)

**The rule.** Every rustls config Mycelium builds is built with `builder_with_provider(mycelium_core::tls::crypto_provider())`
(`mycelium-core/src/tls/provider.rs`), and so is every verifier inside one (`WebPkiClientVerifier` /
`WebPkiServerVerifier::builder_with_provider`). **Never `ClientConfig::builder()` / `ServerConfig::builder()` /
`Verifier::builder()` in library code**: those read the *process default*, which whoever installs first decides — an
embedder or a dependency — and the node's promise to its peers (the hybrid group offered first) would follow it. Before
PQ1 the mesh and gateway did exactly that; the bulk fetch and federation edge named `ring`, which has no ML-KEM.
`ensure_crypto_provider` still installs the provider as the process default **if none is**, for an embedder's
`ClientConfig::builder()`; it never overwrites one.

**The provider changes key exchange, not verification.** `crypto_provider()` carries `CLASSICAL_SIGNATURE_ALGORITHMS`,
exactly `ring`'s former verification set. aws-lc-rs's own list adds ML-DSA-44/65/87, ECDSA P-521 and ECDSA with SHA-512;
taking the provider whole would have widened every verifier silently (#940's review, round 1, caught it). A test holds
the set equal to `ring`'s entry for entry, and a P-521 chain is refused. Likewise the provider's key loader refuses at
load a key `ring` did not load (P-521, ML-DSA, RSA above 4096 bits; round 2), so a gateway on one fails at configuration,
not at its first handshake. Widening either is PQ3's decision.

**The claim, exactly.** Post-quantum *confidentiality in transit* for sessions that negotiate the hybrid group (two
PQ1 nodes; a PQ1 gateway and a client that offers it). Identity, authority and signatures stay classical — Ed25519 for
nodes, the CA and records; P-256 for consent keys — until [PQ3](../../plans/post-quantum.md#pq3). Classical peers still
connect on X25519 (no wire change). Never write "post-quantum secure".

**How to check a new TLS site.** `grep -rnE "ClientConfig::builder\(|ServerConfig::builder\(|Verifier::builder\(|crypto::ring::"
src mycelium-core/src mycelium-*/src` — every production hit is a defect except test code that builds a pre-PQ1 peer on
purpose. reqwest's own clients (LLM, A2A, MCP bridge, OIDC, egress, the wasm host's fetches) read the process default
and fall back to `ring` — **but only on reqwest's rustls backend**. Mycelium's own reqwest clients (the CLI's calls to
its gateway, `declare` and `dev consent` with write bearers; a node's LLM, A2A, MCP, egress and OIDC clients) run on
reqwest's default **native-tls** backend (`Cargo.toml` keeps reqwest's default features), so their key exchange is the
platform library's and no rustls default reaches them; round 2 of #940's review caught a claim otherwise. Making them
hybrid is row [PQ1b](../../plans/post-quantum.md#pq1b) (a root-store decision). `install_process_default()` is an
embedder helper for rustls clients that read the default; `main` calls it harmlessly ([plan D7](../../plans/post-quantum.md)).

**Keep in mind:** `ring` is still compiled (rcgen, the consent key's P-256 signing, the erasure helper's AES-GCM, one
SHA-256), and reqwest's `rustls-tls-manual-roots` still compiles rustls's `ring` provider for reqwest's own fallback —
`ring` is no longer the provider *Mycelium's configs* use, and no opt-out feature brings it back: features
unify across an embedder's graph, so one crate could lower every node's floor. Tests assert the negotiated group with
`mycelium_core::tls::handshake_in_memory` (`test-support`).
