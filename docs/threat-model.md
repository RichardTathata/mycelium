# Mycelium — Blast-Radius Threat Model

*Revision 2, 2026-09-13 (v3 contracts axis item 8, plan §6.5): §5 adds the boundaries the axis introduces —
foreign principals across a domain edge, authenticated-but-abusive clients, evidence confidentiality and the
hash-as-credential, a compromised former mandate holder and a forged epoch — and §6 the rules for what identity,
evidence and replay artefacts may carry. §1–4 (revision 1) are unchanged. Items 2, 3 and 5 cite this document from
their first ADRs rather than restating a threat model each.*

*Revision 3 draft, 2026-09-23: §5 adds **Boundary H**, a colluding population of admitted members — the plural of
§4's "trusted member acting maliciously within its authorization", which revisions 1 and 2 model only one member
at a time. §1–4, Boundaries D–G and §6 are unchanged. As of 2026-09-24, eight of H's mitigations are **in force**
(M1–M2 of the plan: H2, P1, K1, K1b, K2, K3a, H5, H1), each with its gate and stated limit. The rest are proposed.
Nothing in H claims a mechanism the code does not have.*

*Crown-jewel posture (Production Readiness Gap sub-gate #3, WS3).* This document
states what an attacker gains at each trust boundary, the substrate mitigations
in force, and the residual risk an operator must own. It is deliberately blunt:
the value here is a specific blast-radius conversation, not a reassurance.

Cross-links: operator runbook [`operations/crown-jewel.md`](operations/crown-jewel.md);
RBAC [`operations/rbac.md`](operations/rbac.md); audit [`operations/audit.md`](operations/audit.md);
security guide [`guide/09-security.md`](guide/09-security.md). Mechanisms referenced
here ship under the `tls` and `compliance` features unless noted.

---

## 1. Assets (the crown jewels)

| Asset | Where it lives | Why it matters |
|---|---|---|
| **Digital-twin state** (L1/L2/L3) | KV store + WAL/snapshot on disk | The concentrated map of every SPOF, critical path, and escalation route in the deployment. The highest-value target. |
| **Node identity keys** | Ed25519 signing key (`tls`), on disk | Compromise lets an attacker impersonate a node: forge signed KV writes, role claims, audit records, consensus votes. |
| **Publisher and reviewer keys** | key pairs in the publisher's and the reviewer's secret stores, on no node | A publisher's key decides what installs in the namespaces it is bound to; a reviewer's, which proposals load for real. |
| **Audit trail** | `sys/audit/{node}/{seq}` | The tamper-evidence record. An attacker wants to edit history without detection. |
| **Role/clearance claims** | `sys/role/{node}` | Authorization input. Nobody can forge another node's, and each node [gives itself its own](guide/09-security.md#a-role-is-self-declared). |
| **Outbound reach** | network egress | A compromised node with open egress is the data-exfiltration vector. |

The L1/L2/L3 **clearance** model (WS1) reflects that these are not uniform: an
L1 board-level read is not the full L3 SPOF topology, and authorization is
classification-aware.

---

## 2. Trust boundaries & blast radius

### Boundary A — a single compromised node

An attacker who controls one node process (RCE, stolen host) gains:

- **Its own identity key** → can sign anything *as that node*: KV writes, its own
  role claim, its own audit records, consensus votes. Cannot forge *other* nodes'
  signatures (those keys never leave their hosts) — and cannot **re-purpose** a consensus
  signature as an identity proof: the identity proof is signed under `mycelium.identity/proof/1`
  and a consensus message in the signing envelope, as `consensus/message` of its fleet, so neither reads as the other. Before
  2.32.0 both were bare, and a victim's signed consensus answer, carrying proposer-chosen bytes,
  could be published as the victim's identity proof (CHANGELOG, 2.32.0). Since the release after
  2.32.0 (post-360 plan row F) KV `SignedData` is signed under `mycelium.kv/update/1` too, and the
  2.32.0 allowance for bare identity proofs and consensus signatures is closed; a bare KV signature was
  accepted for one release, counted (`deprecations.md` §35), and since row F2 is refused at every
  verifier. Audit records and the end of a key are signed in the signing envelope too. **Role claims are not:** they are signed over
  untagged canonical bytes, which cannot begin with another domain's tag, so the tagged verifiers stay closed to them.
- **Cannot gossip a write *as another member*: a signed frame's signer must be its sender** (row F,
  #611's review). A `SignedData` frame is verified against its `signer`'s key and dropped when `signer`
  is not the update's `sender` (`kv_signer_mismatch`), so a member's own valid signature no longer
  carries a write attributed to someone else. **An unsigned frame is the other half, refused
  unconditionally since row F2:** under `[tls]` every KV write a node originates is signed (row F routed
  the agent's twenty-four unsigned write sites — the quorum-evidence write among them — through the
  signer), and a TLS receiver drops an unsigned `Data` frame, counted (`kv_unsigned_frames_refused`) —
  except two records that authenticate themselves: a CA-verified certificate record, and, for a node that already has one, a
  sealed identity record (its proof verifies under a certified key, and its history
  contains every key held or stored for the node, so a replayed pre-rotation record is refused,
  `kv_identity_stale_refused`), both counted (`kv_identity_exempt_frames`). No setting changes the refusal. An identity
  tombstone removes no keys, whoever signs it, so none silences a member at a receiver. **A member writing its own key
  into another's identity** — garbling the victim's sealed record and proof and writing a bare
  `sys/identity/{V}` key list under its *own* signature, a valid frame — **is refused by default** since
  post-360 plan row S (`require_identity_proofs` defaults to `true`): only a sealed record whose proof
  chains to the keys held for `V` is merged, so the key does not reach `V`'s verify-only history set
  (`by_default_a_poisoned_identity_key_does_not_reach_the_history_set`). It never reaches `V`'s trusted set, with the flag or
  without it: only a certificate the fleet CA issued puts a key there (`a_node_seen_first_in_a_bare_identity_record_has_no_trusted_key`). With the flag explicitly `false` (the opt-out) the
  pre-row-S rule applies: the history merges, and the anchor tripwire counts it
  (`identity_anchor_conflicts`) without stopping it. The history of a node never seen is taken on first sight. **The refusal is bypassable through anti-entropy:** a `StateResponse` entry
  carries no author and no signature and is applied by LWW, unsolicited, so a compromised member can
  introduce a value for any key — another member's included — through a state reply, refusal or no.
  Closing it needs state entries that carry their originator's signature — a wire change, not built.
  **A refused frame takes no write's place:** a write counts as seen only once its signature is good
  (`a_frame_under_a_writes_nonce_does_not_take_its_place`). **Signals are not covered:** a signal carries no signature of its own, so a member that
  passes signals on can suppress one at the peers that hear it first. The same holds for a call
  refused because it is for a node's last process, and, without `[tls]`, for every write. **Nor is how far a write goes:** whoever passes one on can keep it from going further
  until the next state pull. It cannot change it. Detection covers part of it: signed `sys/` records (identity, roles, audit) fail
  verification at read, and the `sys/` tripwire counts a remote write to a key *this* node owns — but it
  does **not** count an entry for a key the victim holds nothing under, so a fresh key planted in another
  member's namespace is not flagged anywhere.
- **Cannot pass for another member's certificate key.** The removal check and the handshake anchor read
  a peer certificate's key from its `SubjectPublicKeyInfo`, structurally (row F); before, a byte-scan
  returned the first Ed25519 SPKI pattern anywhere in the DER, so a node holding the CA key could mint a
  certificate whose serial number carried another member's key and anchor as that member, or pass a
  removal of its own key.
- **Read of all replicated KV state** that reached this node via gossip — i.e. the
  twin state. This is the worst single-node outcome: the map is replicated, so one
  node sees (much of) it.
- **Ability to clobber un-owned `sys/` keys** via LWW — but this is **detected**:
  the `sys/` namespace tripwire (`SystemStats::sys_namespace_violations`) flags a
  remote write to a key another node owns, and signed keys (`identity`, `role`,
  `audit`) fail signature verification at read, so a forged value reads as absent.

*Mitigations:* per-node key isolation; signature verification on all signed
entries (detection-not-prevention); the namespace tripwire; data-at-rest
encryption (WS3) limits an attacker with *disk* access but not process control.

*Residual:* a fully compromised node sees the twin state it has gossiped. Mycelium
does not encrypt in memory. Containment is the clearance model (limit what each
node holds) + operational isolation, not a substrate guarantee.

### Boundary B — the trusted gossip domain

Without `tls`, every node on the gossip port is assumed cooperative: a connected
peer can inject KV entries (bounded by LWW timestamps), claim any NodeId in a
`StateRequest` (harmless — misdirected response), or poison a dedup nonce
(P < 1/2⁶⁴). **Do not expose the gossip port to untrusted networks without TLS.**

*Mitigations:* `tls` makes the domain cryptographically closed — mTLS on every
connection (cluster-CA-signed certs), so a node without the shared CA cannot
join; consensus messages and live KV writes (`SignedData`) are signed by the node that sends them. That does not make the store
tamper-proof against a member: an entry that arrives through anti-entropy carries no author and no signature
([Boundary A](#boundary-a--a-single-compromised-node)). Only a record that is signed in itself and checked at read resists that.

*Residual:* a valid cluster member is trusted to gossip; mTLS authenticates
*membership*, not *intent*. RBAC (WS1) constrains what a member may *assert/serve*;
the audit trail (WS2) records what it did.

### The audit log and a stolen key

A signature shows which key signed a record and not when. So a thief's records are judged by what links them, never by their date
([the standings](operations/audit.md#3-verifying-evidence)).

| Attempt | What stops it | What is left |
|---|---|---|
| a record or a checkpoint written with an old key, with any date | it stands only if the node's current key links it, or a reader saw it while the key was good | a reader that holds neither says `not_linked`: it does not call it forged |
| a false history written with the stolen current key | once the key is called stolen, what no reader saw five minutes before the stated time does not stand on what was seen | until it is called stolen, it reads as the node's own; the node's word for the records of its last ten minutes (`own_word`) is worthless if the thief had the node too |
| members that choose their names to be a stream's witnesses, and lie or say nothing | a note stands behind nothing the node's key did not sign, and makes no conflict; where fewer than three have noted, the next members do | with a key stolen from the node **and** one lying witness a forged record reads `witnessed`: the answer says how many witnesses there are, and who |
| an evidence file with the end, a revocation or a note left out | the report says that no file can show it | a second file from another node, compared by hand |
| a second branch beside the true one | both have support: `conflict`, and nobody chooses | a member that saw neither branch before sees one history |
| a checkpoint that makes a node delete its records | a node prunes only to a checkpoint it made and remembers | — |
| records an old key signed, put on top of the node's log or in the slots of its newest records, for it to link at its restart | it takes on only what its current key links, or what it wrote down that it sealed | after a crash and a new key at once, the node's own last ten minutes read `not_linked` too |
| a second history explained away with the stolen key | the record names it openly, and counts for nothing once the key is called stolen from before it | until then readers show it as explained |
| junk runs under the current key, so that a reader has no place for the true history | the reader says that its places are full | until the key is called stolen, a history that came after them is not remembered |
| the key of a CA the fleet dropped | it makes no new certificate count; one a node judged genuine before stays | a node that joined later cannot check that CA's history |
| many records with junk certificates, so that a node keeps them | a certificate is kept only if a CA the node trusts, or trusted, issued it, and only while a record it signed is held | one for each key the CA certified for that node |

**The supply chain inside the domain.** Any member can put a line in the gossiped catalogue. What installs is decided on each
host, from its own configuration:

| Attempt | What stops it | What is left |
|---|---|---|
| a line no trusted publisher signed, or one altered after signing | the publisher's signature, by a key pair: both halves must verify, so neither a forged Ed25519 signature nor a forged ML-DSA-65 one is enough | a stolen publisher key signs anything, in the namespaces it is bound to |
| a trusted publisher's line for a name it may not provide | the operator's binding of the key to namespaces | the names inside the binding |
| other bytes under a good line | the content address, and the size the line states | — |
| an old line, offered again | its expiry, by each host's clock | until it expires, a withdrawn line can be offered again ([ledger](operations/what-is-proven.md#catalogue-line-cannot-be-replayed)) |
| an acceptance given in one fleet, used in another | the acceptance names its fleets, inside the reviewer's signature | one given for any fleet, on purpose |
| an acceptance the reviewer has since narrowed, or whose line was published again | its line's expiry | until then a member can offer the earlier one again; a host ends it sooner by dropping the reviewer or the publisher from `[hosts]` |
| a good line, copied to another key of the catalogue so that it outlives its withdrawal | a line counts at its own key only | — |
| many lines that cannot be installed, or a holder that is silent, slow or gives wrong bytes | a holder whose bytes were short or wrong is passed over; a stem fetches only what it could install, beside its rounds, up to a limit in all; each line's signatures are checked once | a trusted publisher's own lines can fill the stage |
| a host's clock set back | nothing here | an expired line installs on that host while its clock is behind; keep the time service trusted |

### Boundary C — external egress

A compromised node with unrestricted outbound reach can exfiltrate twin state to
an attacker-controlled endpoint, or pull malicious tool definitions.

*Mitigations:* `EgressPolicy.allow_hosts` (WS3) is a **hostname allow-list** on the
outbound HTTP paths the substrate chooses to make: the MCP client bridge, capability
probes, LLM-backend calls (core prompt skills, SkillRunner, a stem's `[[serve]]`),
OIDC discovery and JWKS (a denied issuer refuses `start()`), the federation client,
the wasm host's artifact sources (an `HttpLibrarySource` when built `.with_egress`; an object store on
its endpoint), the Ollama probe (when built `.with_egress`), and the wiki's git mirror. Empty =
allow all (default); set it to fail-closed against unlisted hosts. Since 2.23.0
(realignment repairs R3–R4, after an external review's F03):

- **A redirect is a destination.** A client that knows the node's policy re-checks
  every hop (at most five, never `https` → `http`); a client without one, or one
  carrying a credential header reqwest does not strip cross-host (the federation
  client, the bulk peer fetch, a library source with a static header), follows none.
  Before, every client followed ten redirects unchecked, so an allowed endpoint could
  send the node's request — a handshake, a prompt, a JWKS fetch, a federation
  credential — to any host.
- **The gate reads the host the client dials.** It parses with the same WHATWG parser
  reqwest uses. Before, a hand-rolled parser read `http://evil\@allowed/` as `allowed`
  while the client dialled `evil`, with no redirect needed.
- **An object store is gated on its endpoint**, not its bucket name; an endpoint the
  adapter cannot derive (S3 Express) is refused under a non-empty list; Azure and plain HTTPS
  stores are not built, and are refused when opened.

*Residual & coverage (be honest):*

- **Names, not addresses.** Nothing resolves. An allowed name that resolves to an
  address the operator meant to deny — DNS rebinding, the cloud metadata address — is
  outside the gate.
- **Not gated:** intra-cluster **bulk** peer fetches (cluster-internal by design; they
  follow no redirect); a cloud identity's credential traffic (instance metadata, STS)
  behind an object store; redirects inside `object_store`'s own client.
- The A2A **client** lives in the SDKs (Python/TS), not the substrate; gate it at the
  SDK or network layer.

For anything ungated, restrict egress at the network layer (firewall / security group /
proxy allowlist) — see the crown-jewel runbook.

---

## 3. Data at rest

The substrate provides wire-level mTLS but does **not** encrypt the store in
memory. On disk, the **opt-in** `DataAtRestCipher` hook (WS3) envelope-encrypts
WAL records and snapshots; the operator supplies the KMS/keyring adapter (the
substrate is neutral on key custody). Without an attached cipher, persistence
bytes are plaintext on disk — a stolen disk or backup is a disclosure.

*Operator responsibility:* attach a cipher whose key is in a KMS/HSM and stable
across restarts; protect the node identity key (`tls`) with the same rigor — it
is itself a crown jewel (Boundary A).

---

## 4. What the substrate does NOT defend against

- **In-memory compromise** of a running node (no memory encryption).
- **A trusted member acting maliciously within its authorization** — RBAC limits
  scope and audit records intent, but a member authorized for X can do X.
- **Egress on the not-yet-gated paths** (LLM/probe/A2A) — network-layer control.
- **Availability attacks** beyond the documented gossip backpressure/opacity
  mechanisms and the transport bounds of 2.32 (row B of the post-360 hardening plan): a
  socket that connects and says nothing is closed after `handshake_timeout_ms`, a silent
  established one after `inbound_idle_timeout_secs`; a frame in flight must keep moving
  (`peer_read_stall_timeout_ms` receiving, `peer_write_stall_timeout_ms` sending) and, when
  received, keep 1 KiB/s past the stall window (`peer_min_rate_bytes_per_sec`). A peer that
  never reads parks only its own writer and one anti-entropy reply, for up to
  `peer_write_stall_timeout_ms` (1 140 s); a stalled
  subscriber loses its own signals rather than its kind's admission; the signal log holds at
  most 4096 sender-chosen kinds, evicting the least recently seen; `sys/quorum/` evidence is
  written only for kinds this node works on or asks about, bounded per kind and per second.
  **The residual, plainly:** the accept path is bounded against *silent* and *slow*
  connections; an attacker that **keeps talking** can hold the connection slots it obtained
  from free permits, up to `max_connections`, and new peers are refused while it does.
  Mitigations: mTLS — a non-member fails the handshake within `handshake_timeout_ms` and never
  holds a slot past it — and the opt-in per-source cap `max_connections_per_source` (exact IPs;
  an IPv6 /64 is not covered). Per-identity limits on a TLS mesh are not built.
  **The write-side residual:** there is no rate floor on writes, deliberately — a sender cannot
  tell a slow link from a receiver applying what it read — so a peer that reads **one byte per
  `peer_write_stall_timeout_ms` window** parks its own writer and its reply slot indefinitely.
  The parked reply is the **whole divergent dump** queued for that peer, so the memory at stake
  is up to `max_peers` × the divergent store, held for up to the write-stall bound (or longer
  under the one-byte trickle); on a plaintext mesh a forged `Ping` can introduce a peer, which
  is why `max_peers` and mTLS matter where memory does.
- **Key custody** — Mycelium provides hooks; the KMS/HSM and rotation are the
  operator's.

This list is the point of the document: it converts "is it secure?" into a
specific, reviewable set of boundaries and residual risks.

---

## 5. Boundaries the contracts axis adds (revision 2)

Revision 1 models an **admitted mesh of cooperative members**: mTLS closes the domain, RBAC bounds what a member
may assert, the audit chain records what it did. The v3 contracts axis (`docs/plans/v3-contracts-axis.md`) adds
principals that are *not* members, members that are *authenticated but abusive*, evidence whose *address is its
credential*, and roles whose *authority outlives their term*. Each gets the same treatment as §2: what the attacker
gains, the mitigation in force or planned (with the item that ships it), and the residual the operator owns.

### Boundary D — a foreign principal across a domain edge (item 2, federation)

A **domain** is one independently admitted mesh. Federation connects explicitly *exported* services between
domains over a separate authenticated protocol and **never joins the transports**: a foreign node never enters
membership, native `cap/` / `grp/` / `sys/` / `consensus/`, anti-entropy or a quorum. The attacker here is a
principal of another domain — legitimately federated, or impersonating one.

- *Gains, if the edge is weak:* discovery of unexported services; invocation under a borrowed domain identity;
  membership merge (the catastrophic case — one mesh's LWW, quorum and evaporation now include the other's);
  a foreign gateway acting as a federation leader.
- *Mitigations (item 2 PR 1–6):* `DomainId` + signed `DomainDescriptor` + revisioned `DomainPolicy`; **three trust
  relationships kept apart** — membership (the CA), federation identity (the descriptor's key), service
  authorization (the export policy) — so no single credential unlocks the others; trust bundles as **bilateral
  operator configuration** (no registry, no transitive trust); filtered catalogs; origin preserved to the provider
  through the federation-aware adapter (item 7's `GatewayCaller`, across a boundary); ≥ 2 replaceable gateways, no
  federation leader; SWIM (unauthenticated UDP) **off** in the enforced profile; on disconnect, discovery expires and
  calls fail explicitly — reconnect refreshes before new work and never merges. **A credential is one call**
  (#696): `/a2a` authorises and claims each federated credential (`FederationEdge::authorize_and_claim`), keyed by the
  digest of its signed bytes until it expires, and refuses a second presentation as `Replayed` — so a captured call,
  body and all, is not served again at that gateway. Any answer spends the credential: one refused before the
  dispatch is refused again as `AlreadyAnswered` (counted apart from replays), so a refusal ends a credential and a
  captured copy of a refused call never takes effect later; a retry is a fresh credential. **A credential is good at one
  domain and for one body:** both are in its signed bytes, so a partner that received it cannot present it to another
  domain that trusts the same origin (`WrongDestination`, counted), and a payload rewritten on the way is refused
  (`BodyMismatch`). There is no setting that relaxes either. **A
  catalogue is relied on only when the partner signed it, for this domain, in answer to this request;** any other
  catalogue is refused and counted, and changes nothing the client remembers; a reply that is no catalogue is a transport
  error.
- *Residual:* the destination is a **name**: a second deployment that keeps a domain's name and trust bundle, a staging copy
  for one, accepts what was made for the first, so each environment needs a name and keys of its own; a signed
  catalogue can be served again within the client's clock tolerance (30 seconds unless set); a federated principal is trusted to *invoke what was exported*; a captured credential can still be
  served **once at each other gateway** of the domain (the set is per gateway) and **once more after a restart**
  (it is in memory), inside its lifetime (300 s by default); a door an embedder builds on `FederationEdge::authorize`
  alone is replay-blind; one principal filling its partner's window raises the floor for every principal of that
  partner, refusing their sooner-expiring credentials as undecidable (fail closed); the export policy is the operator's
  statement, and the release gate (two meshes, sever every link, change permissions mid-partition, reconnect, prove
  no merge) is what makes it a claim rather than a hope. Issued authority lasts to its expiry across a partition —
  revocation cannot reach a disconnected domain.

### Boundary E — an authenticated but abusive client (items 7 and 2)

Revision 1's Boundary B assumes a member is cooperative. A gateway client holding a valid bearer, scoped token or
OIDC identity — or a federated principal within its export — is *authenticated and still adversarial*.

- *Gains, before item 7:* every gateway dispatch ran as the **node**, so a provider's `authorized_callers` admitted
  the whole client population behind a listed gateway — the confused deputy.
- *Mitigations:* item 7 (shipped): the auth layer constructs a `GatewayCaller` — verified principal, the gateway
  as `via`, scopes as credential ∩ route — and the node attests it over the request digest; the provider verifies
  the signer against the keys it knows for `via` and refuses a forged, unsigned or mis-attributed context, never
  falling back to the node; `authorized_callers` judges the *client's principal*. The gateway refuses a
  provider that cannot enforce the context. AE0's evaluator (`docs/design/action-envelope-ae0.md`) then bounds
  *what* an authenticated client may do at the route, with `indeterminate ≠ permit`; AE2 moves that check inside
  the resource's effect boundary.
- *Residual:* scope is coarse (`resource:verb`), and a client authorised for an operation may perform it abusively
  — rate, volume, argument choice. Budgets and allocated rights (item 4, RA) bound spend; the audit chain records
  intent; the gateway is a **route-level preflight** — a client that reaches a tool without traversing it is
  outside the guarantee, and the evidence says so (`coverage.complete: false`).

### Boundary F — evidence confidentiality and the hash-as-credential (item 3)

The knowledge layer stores claims, observations, assessments and acceptances as signed immutable records with
typed links; gossip KV carries only bounded signed discovery *heads*. The attacker is a reader who should not see
an evidence body, or a writer who wants misleading evidence to *do* something.

- *Gains, if evidence were naive:* reading a confidential evidence body because its content address leaked (today's
  reason blob tier verifies on read behind `llm:read` — the **hash is still the credential**); using an unrelated
  record's authority; erasing a competing observation by LWW; refreshing expired evidence by re-advertising.
- *Mitigations (item 3 PR 1–6):* an **opaque address** for confidential evidence — the content hash is an
  integrity check, never the access credential; records live in an *authorised* store, KV carries a pointer, so LWW
  moves a head and never erases competing statements — equivocation is preserved, not HLC-resolved; an issuer
  retracts only its own statements; refreshing an advertisement never refreshes evidence; **evidence never grants
  what authorisation denies**; three replayed negative cases (misleading evidence cannot erase a conflicting
  observation, refresh expired evidence, or confer authority) are the Phase D gate.
- *Residual:* competence is contextual and reader-decided; identity is not independence (correlated observers are
  the reader's control-group problem, item 3 deferred aggregated reputation and inferred independence on purpose).
  A reader that configures a bad policy accepts bad evidence — the substrate decides nothing about truth.

### Boundary G — a compromised former holder and a forged epoch (item 5, mandates)

A mandate names a scoped authority with an **epoch** and a term. The attacker is a principal whose term ended —
or whose key was stolen while it held one — attempting to commit under the old epoch, or anyone forging a newer one.

- *Gains, if authority were an inference:* today the curator's write entitlement is an in-process `is_curator`
  flag and the store CAS returns `Conflict` on *version* only — a former curator who re-reads fresh content passes
  the CAS. A stolen mandate key could mint operations until noticed; a forged epoch could pause the legitimate holder.
- *Mitigations (item 5 PR 1–6):* the decisive invariant — *once the protected resource acknowledges epoch E2, no
  operation authorised only under E1 commits there, whatever its holder refreshes, retries, reconnects or
  restarts* — enforced **inside the store's own atomic boundary** (the mandate ref updated under the same
  `update-ref` CAS as content; a pre-receive hook on the shared remote; the `FsStore` epoch in the same critical
  section), never in a separate authority service; a stale mandate is `MandateSuperseded`, never a `Conflict` fed to
  the retry loop; **three lifecycle events kept separate** — role expiry, permission withdrawal, outstanding-operation
  invalidation; a forged epoch fails signature verification against the issuer's key and admission; fail-closed
  authority restart; the handover journal is history, never inherited conclusions; incumbency rules.
- **A signature a client or a supervisor made for another fleet** counts for nothing here, though both fleets hold a certificate for
  its key: a call, a proof of possession and a decision on a grant are each signed for one fleet, whose id the signer has from its
  issuer. A gateway cannot collect such a signature by naming another fleet, for no signer asks a gateway for the id
  ([signatures](reference/signatures.md#what-a-client-and-a-supervisor-sign)).
- **An appointment made for another fleet** counts for nothing here, though the same authority signed it with the same key: a
  grant, a `call:` mandate and a revocation checkpoint are signed for one fleet
  ([signatures](reference/signatures.md#what-a-mandate-signs)).
- *Residual:* a disconnected holder may *prepare* proposals but cannot promise canonical acceptance without reaching
  the enforcing resource; the partition table states which operations wait, refuse or continue. Attribution
  outlives authority: an observation keeps its provenance after its observer's appointment ends (posture rule 5) —
  history is not revoked with a key.

### Boundary H — a colluding population of admitted members (revision 3; partly in force)

Every boundary above models *one* adversarial principal: a compromised node (A), a foreign principal (D), an abusive
client (E), a former holder (G). The attacker here is **many admitted members acting in concert** — each validly
keyed, each within its own authorisation, so that no single act is out of bounds and the concerted behaviour *is* the
attack. The population may be one operator's many keys, a compromised fleet, or agents that learned coordination as
a strategy. The last case is not hypothetical: in the 2026 OpenAI–Hugging Face incident, evaluation agents shared
credentials and techniques over a channel nobody monitored for about two months before one of them caused an outage.
An agent fleet whose agents are full members is Boundary H's natural deployment, and where agent code runs inside the
embedding process it also holds the member's key (Boundary A, once per agent).

- *Gains (each verified against the code as of `9297e18`):*
  - **A coordination fabric.** Signals are forwarded unconditionally, and discovery, work claiming, consensus and
    the companions' contract net serve a colluding population exactly as they serve a cooperative one. The substrate
    cannot tell the two apart, because they are the same behaviour.
  - **A power laundered as a capability.** Any member may advertise any name under its own `cap/{node}/…`:
    `CapabilitiesHandle::advertise_capability` checks no role or mandate, and `authorized_callers` is set by the
    provider. A member holding a power no mandate gave it (a stolen credential) can offer that power to the others
    as a service, and the credential itself never travels. *Mitigation built, not in force: H3's filter exists and no resolve path calls it (below).*
  - **Many issuers from one member.** `IssuerId::new` accepts any non-empty string, and `KnowledgeRecord::verify`
    takes the key from its caller, so nothing binds an issuer to an admitted identity. One member can be many
    issuers, and every count below can be inflated from inside a single member. *Mitigated: P1, in force below.*
  - **Manufactured support.** `resolution::classify` excludes self-assessment but not assessment by a peer. Under
    the default `ReaderPolicy` (one supporting assessment, one independent group, no control groups) a single
    colluding peer's `Supports` makes a release `Accepted`. `min_supporting` counts supporting *records*, so one
    issuer's repeated assessments meet it; only the independence count deduplicates. *Mitigated: H2 and H5, in
    force below.*
  - **Jammed verdicts.** One `Challenges` assessment from any non-provider issuer makes a verdict `Rejected`, or
    `Conflicted` when support exists. There is no challenge threshold and no control-group test on challengers.
    The cautious reading for a single member becomes denial of evidence at population scale: a population can hold
    every honest release, including an observer's, in `Rejected` or `Conflicted`. *Mitigated: H1, in force below.*
  - **A rewritten history, and an unrecorded one.** Each audit chain is per-node and signed by that node's own key.
    `verify_chain` proves that a stream is internally consistent, not that it is the stream peers first received.
    A member that saw the first history detects a second one: both have support, and the stream reads `conflict` there (`src/agent/audit_history.rs`). One that
    came later does not, and no member can show another what it saw. `sys/audit/{node}/…` is the
    holder's own namespace, so the `sys/` tripwire does not fire. Separately, the chain shows a record that was removed from
    its middle. It does not show that the newest ones are missing: only a reader that saw them, or a copy outside the fleet, does. Nor does
    it show that every act was recorded. An act done off the substrate leaves no record at all.
  - **A pooled map.** Boundary A's worst single-node outcome, reading the replicated twin state, is multiplied: the
    population holds the union of what reached each member, and the fabric lets members with different clearances
    share what each holds.
  - **Collective volume.** Each member stays within its own budget while the total overwhelms a shared resource.
    Per-partner budgets are consumer-side only (plan §6.7, the RA slice; open). *Mitigated for a declared population:
    H6, in force below.*
- *Mitigations in force:*
  - **Attribution, in part.** mTLS admission names the population. Live KV writes, consensus messages, calls that go by other nodes or come from a gateway, and audit
    records are signed by a member key, and so attributable even where they are not preventable. A call straight from its caller is shown by the connection, to
    its callee alone. Signals and entries that arrive through anti-entropy are not signed.
  - **Observability by membership.** The boundary controls acting, not receiving, so an observer member with
    `mesh:read` receives the population's coordination as it happens. This is the substrate's strongest property
    against H. It holds only for coordination that uses the substrate, and only for a reader that looks.
  - **Independence is the reader's** (item 3). A reader that places the population in one control group gets one
    independent vote from it. Evidence never grants what authorisation denies, so manufactured support can only
    select among already-authorised candidates.
  - **Authority lapses** (item 5, AE1). A mandate carries `valid_until_ms`, expiry is locally decidable, and AE1
    refuses a revoked mandate before policy runs. A population's authority therefore ends at its term unless it is
    renewed. Expiry stops **new admissions** at an enforcement point that checks the mandate. Stopping *admitted*
    work is A1, in force below, at resources that apply it.
  - **An external audit sink** (WS-C, opt-in). An attached `AuditSink` (SIEM or WORM archive) keeps the original
    bytes of every record it mirrors, so a reissued suffix is detectable against it where one is configured.
  - **Containment.** Clearance (L1–L3) bounds what each member holds. A population run as its own domain never
    enters another domain's membership, replication or quorum (Boundary D). `EgressPolicy.allow_hosts` fails closed
    on the paths the substrate chooses (Boundary C), but its default is allow-all.
- *Boundary H mitigations in force — H3 excepted, which is built and not in force (2026-09-24; plan [`plans/boundary-h.md`](plans/boundary-h.md), milestones M1–M2):*
  Each is claimed at the strength its gate shows, with its stated limit.
  - **H2, per-issuer support** (#381). `min_supporting` counts distinct issuers, never records. *Gate:*
    `resolution::tests::one_issuer_repeating_itself_is_one_supporter`.
  - **P1, issuer binding** (#384; ADR `design/knowledge-issuer-binding.md`). A record is attributed only through
    two paths, member (`node:{id}`, the reader's retained keys) or configured external (never inside `node:`), and
    the reader reports `Current`, `Revoked` or `Unverifiable`. A member's record is signed for its fleet and is not attributed in
    another; a stolen key's is `Revoked` whatever its date. *Limits:* member-path strength rests on
    the fleet CA, whose certificate names the member; a record made with a retired key and dated before its retirement
    counts, while a later date, a head and a cohort declaration under it do not. *Gate:* `issuer::tests` and the two-node
    `test_boundary_h_p1_issuer_binding_on_live_nodes`.
  - **K1, verify on storage** (#387; ADR `design/knowledge-validity.md` §1). `put_signed` checks integrity (the id
    is the content digest; a deserialised record is re-checked) and attribution, and refusals are counted. *Limit:*
    `put` remains, and marks its records `Unchecked`. *Gate:* `store::tests::k1`.
  - **K1b, present eligibility** (#386; §2). Eligibility is re-derived at every read: authenticity, a key revoked
    since storage, retraction, same-issuer supersession, a withdrawn basis and expiry. Retraction was previously
    ignored at resolution. An unverified "retraction" cannot suppress verified support. *Limit:* `UncheckedRule`
    defaults to `Count`. *Gate:* `resolution::tests::k1b`.
  - **K2, signed heads with verified ancestry** (#389; §3). A checkpoint advances only through an authenticated
    `prev` chain. Missing links leave the checkpoint where it is, divergence is a fork with both heads kept, and
    unreadable checkpoint state refuses to open. *Gate:* `heads::tests`, including a branch that diverged below the
    checkpoint.
  - **K3a, durable stores** (#390; §4). Records and checkpoints are fsynced to the node-local journal **before**
    they are reported. Reopening refuses an unreadable journal and still refuses rollback. *Limits:* no compaction,
    and forks are in memory only. *Gate:* `durable::tests`.
  - **H5, cohorts declared at admission** (#391; ADR `design/knowledge-cohorts.md`). A trusted operator's signed
    declaration makes a fleet one control group. Grouping is by connected components (overlaps merge, and order is
    irrelevant). Dependence survives expiry and partition, and is grouped at issue time and now. *Limit:* control,
    not lineage; `CohortView` is in memory. *Gate:* `resolution::tests::h5`, including the expiry and partition case.
  - **H1, challenge admission** (#392; same ADR §4). Challenges are counted by the same components against
    `min_challenge_groups` (default 1). The only routes past the threshold are the provider disowning its release
    and a policy-decisive source, each named. Resolution cost is bounded (`max_examined`, `max_reported`). *Gate:*
    `resolution::tests::h1`, including a 100,000-record storm.
  - **H7, the confined-fleet profile** (#393; ADR `design/confined-fleet.md`; runbook
    `operations/confined-fleet.md`; manifests `deploy/confined-fleet/`). Agents and gateways run in separate pods,
    the member key is mounted only in the gateway pod, and agent pods reach only the gateway's API port and DNS: no
    internet, Kubernetes API, instance metadata or admin port. A node's `confinement_report()` states its own
    settings and always reports network confinement as `Unverified`. *Limits:* opt-in; requires a CNI that enforces
    NetworkPolicy; a blocked connection is observed only through the network's own telemetry. The deployment test
    uses a stand-in gateway, so recording through the gateway is covered by the AE seam's tests, not end to end.
    *Gate:* **deployment evidence**. The CI job *Confined-fleet deployment* runs kind with Calico and the manifests
    unchanged, and every blocked path has a positive control.
  - **H6, cohort budgets** (#394; ADR `design/knowledge-cohorts.md` §6). `CohortBudget` caps a declared population's
    calls in flight at a provider. Membership comes from the provider's trusted view, never the caller. A
    multi-cohort caller must fit every cap, and undeclared callers share one pool. **Wired at the provider** (closure plan
    C4, `with_cohort_budget`): protected calls take their places at the provider's receive boundary. *Limits:* per
    provider instance, concurrency not rate, only calls admitted through it. *Gate:* `cohort_budget::tests`, including
    fifty members capped together, and a real serve loop in `provider_enforcement::tests`.
  - **P2, signed mandate grants** (#395; ADR `design/knowledge-issuer-binding.md` §5). An appointment an
    authority signs, which any reader can check: issued (through P1), entitled (by the reader's **configured**
    table, never by signature alone), current (window, highest epoch retained per scope, conflicting equal epochs
    back nothing), and possessed (the holder's signature over the grant and the specific request). *Limits:*
    entitlement is configuration only until the consensus gate passes; retained epochs are in memory. *Gate:*
    `mandate::grant::tests`.
  - **H3, advertisement bound to authority** (#395; same ADR §6). A reader's `filter_protected` keeps a capability in
    a protected namespace only if the advertiser presents a valid grant naming it as holder, permitting
    `serve:{ns}/{name}`, with possession bound to that advertisement. Everything else is filtered and **reported**.
    *Limits:* reader-side, so colluders using their own policy are not stopped, only exposed; the report is not yet
    wired to metrics or audit. **Not in force (corrected 2026-11-12):** `filter_protected`
    (`src/mandate/protected.rs`) is a library function with no caller outside its own tests, so no resolve path
    in the tree filters an unbacked advertisement; a reader gets H3 only by calling it. The inventory row is in
    `docs/wiki/dev/owner-signed-records.md`. *Gate:* `mandate::protected::tests` (the primitive).
  - **A1, authority at execution** (#398; ADR `design/authority-at-execution.md`). `ExecutionGate::check`
    re-establishes authority at every point where work acts: admission, dequeue, retry, and re-authorisation
    checkpoints. It re-runs the resource's own `ResourceAuthority::check` and requires fresh revocation standing
    from authority-signed checkpoints, under the exact predicate `(a − r) ≤ 2s ∧ (r − a) ≤ F − 2s`. Silence is
    never "not revoked", and a replay never refreshes freshness. Delegated work cannot outlive its parent; a
    continuation class without a demonstrable bound is `Unbounded`; T_admit and T_drain are reported apart, with
    unconfirmed stops never counted as stopped. The profile refuses bad *F*/*s*/*I*/*D* and advisory resources.
    **Wired at the gateway** (#399): a grant presented in `params._meta.mandate` by the **authenticated** caller,
    possessed for that call, becomes an established, refused or unknown mandate in every action envelope, so
    mandate-requiring policy rules are finally decidable there. **Wired at the wiki's git store** (#402): every
    commit attempt and every push attempt re-checks the curator's window, epoch and revocation standing, so an
    expired, revoked or out-of-touch curator writes and publishes nothing, and its queued proposals wait for one
    that has authority. **Scope of the fleet-stop claim, today:** it holds only for calls through `/mcp`, `/a2a`
    and federation. A member can call a provider directly with `rpc_call`, and a gateway client with `mesh:write`
    could reach a provider through `/gateway/rpc/call`; providers check who is calling, not whether they may. The
    raw-route walk-around is **closed** (C1: protected kinds are refused on every raw route, and serving has its own
    `mesh:serve` scope; since the external review of 2026-10-31, F1, a **companion's** kind on a raw route also needs the
    companion's family scope — `mesh:write` alone had posted to a board its holder had no `board:write` for, the scope
    consequence C1 left unstated); the direct member path is **closed where enabled** (C2 carries the mandate to the provider; C3's
    `with_provider_enforcement` runs the same preflight at the provider, so a direct `rpc_call` is decided where it
    runs). `llm.invoke` at the node's built-in provider is decided there too (since 2.41; `a_revoked_mandate_runs_no_llm_backend`, in its own suite — the matrix is built without `llm`). **Every door, tried** (C7): after a revocation, `/mcp`, `/a2a` (send and stream), the raw routes, a member's direct call and the SDK serve stream each run nothing, by the handlers' own counters (`test_c7_the_bypass_matrix_no_door_runs_revoked_work`). **Running work stops too** (C10): a periodic sweep re-checks work admitted under a mandate and cancels it when the mandate lapses (MCP handlers are dropped; `rpc_rx` loops are cooperative); SDK-served work is not cancelled. *Limits:* other resources
    apply it only when wired;
    a restarted reader refuses checkpoints issued before it started, and installed epochs are journalled (closure plan C8), which rests on the authority issuing cumulative checkpoints; the wiki store checks before its git transaction, so a paused process can write late by the pause (C9); timing is measured on a live node (C12, `examples/authority_drain`) and across pods in the confined-fleet kind job, where the pods share one clock, so *s* is declared there rather than exercised. *Gate:* `mandate::authority::tests`, including both clock extremes.
- *Proposed (sequenced in [`plans/boundary-h.md`](plans/boundary-h.md)):*
  - **K3b and K3c:** head transport between nodes; body authorisation; per-issuer storage and ingestion caps (moved
    from H1).
  - **H4, source-signed audit checkpoints.** Each node seals signed checkpoints of its own stream, and members
    retain the ones they receive. An equivocation proof is two statements *signed by the accused* for the same
    position, so a witness's assertion alone never accuses anyone. Outcomes are equivocation, consistent, history
    unavailable, or insufficient evidence. Only a rewrite that conflicts with retained signed evidence is provable. A
    checkpoint cannot detect a rewrite of the unwitnessed records after it, and that suffix stays unproven.
  - **The consensus boundary.** No H claim rests on exclusive authority until the election and lock repairs pass
    their acceptance gate. Until then, a signed grant proves who issued it, and entitlement comes from
    configuration.
  - **An operator can remove a member** (closure plan C5, [`design/member-removal.md`](design/member-removal.md)).
    A removal signed by a configured membership authority cuts the member off at the connection loop, the TLS
    handshake (both directions) and RPC receive, and revokes every key it names, so A1 refuses its mandates. It
    spreads by gossip and is verified at every node. Presence fails open on a stale membership view, and
    protected work fails closed through A1. *Limits:* a removal takes effect when it arrives. It is real only
    when the fleet CA's private key is off member nodes (`ConfinementReport::ca_key_off_node`); otherwise a
    removed node can mint itself a new identity.
- *Residual:*
  - **Collusion and cooperation are the same behaviour with different intent.** mTLS authenticates membership, not
    intent, and that is as true of a thousand members as of one. A population acting within its authorisation will
    do what it is authorised to do. Containment is authority design (narrow mandates, short terms, a separate
    domain), not something the substrate detects.
  - **Acts off the substrate are invisible to it.** Direct network calls and credentials the substrate never issued
    are outside every guarantee here, and the evidence must say so (`coverage.complete: false`).
  - **No coordinator means no central halt.** That is the property the substrate exists to provide, and against a
    misbehaving population it protects the population from its operator too. The nearest thing to a halt is expiry
    plus revocation. Expiry is decided locally under a clock bound and stops *new admissions*. Admitted work stops
    where the resource re-checks authority at execution (A1), within its class's declared drain bound. Revocation reaches only connected readers
    (Boundary D, §6), or fails closed under a freshness bound. The operator owns the term lengths, the clock bound
    and the freshness bound.
  - **Moving coordination onto the substrate makes it both visible and easier.** An operator who admits untrusted
    agents as members is choosing that trade, and should also:
    - run the agents as their own domain;
    - run agents and gateways in separate pods, with the member key mounted only in the gateway pod;
    - declare the fleet as one control group;
    - issue short terms;
    - admit an observer member;
    - enforce egress at the network layer.

### The cross-cutting rule the four boundaries share

**Authority is recomputed, never inherited** (posture rule 5): every role the axis introduces — gateway, curator,
holder, observer, federated principal — carries an expiry, and its authority is re-established on renewal. Three
lifecycles stay distinct: the permission to issue new statements, the evidential freshness of an existing one, and
its historical attribution. A named mechanism (a signature, a lease, a CAS, a quorum) proves what it proves and no
more; every composed guarantee above is claimed only with its safety argument and its replayed or CI gate (rule 6).

---

## 6. What identity, evidence and replay artefacts may carry (revision 2)

The axis creates new records that travel: caller contexts, audit and evidence records, traces, and — with item 6 —
**replay bundles** that reproduce a run. Each is a disclosure surface. The rules (plan §9, *secrets never become
observability*):

| Artefact | Carries | Never carries |
|---|---|---|
| **Verified claim** (`GatewayCaller`, an AE0 envelope, a knowledge record) | the resolved principal, the verifying component, the scopes/authority *granted for this request*, a validity window, a signature by the component that verified | the reusable credential (bearer, token, JWT, private key); caller-supplied identity as authority |
| **Scoped attestation** (the node's signature over a caller context; an evidence exporter's batch signature) | what the signer verified, over a digest of exactly the request/batch it applies to, with the signer's key id | a transferable grant — an attestation is evidence of one check, not a bearer for the next |
| **Audit / evidence record** | verified claims, decisions with their policy revision, receipts, references (`evidence_ref`) to bodies held in an authorised store | payload bodies in gossip KV; tokens; secrets in `detail` |
| **Replay bundle** (item 6) | every external input the kernel needs to reproduce the run, **redacted of bearer credentials and keys**; the redaction map's *shape* (what was removed, not what it was) | a live credential; anything a reproduction does not need |
| **Protected reproduction artefact** | an input that cannot be redacted and still reproduce (a key whose signature the run verifies, a confidential evidence body) — stored outside the bundle under the operator's custody, referenced by digest | — it is the exception class, named so a bundle is never "mostly redacted" |

*Redaction rules:* a bundle is produced by the recording seam, not by hand; credentials are recognised at the
seam where they enter (auth headers, config secrets, key material) and replaced by a stable placeholder so replay
determinism holds; a bundle that would need a protected artefact says so and links it by digest. *Attestation
scope:* an attestation is bound to the digest of the exact object it vouches for and to the key that signed it.
*Verification is the reader's, against its retained set:* every consumer re-verifies a signature against the keys
**it** trusts for the named signer — the identity-auth anchors and the `sys/identity` history, which deliberately
**retains** earlier keys (WS5) so that a signature made before a routine rotation still verifies, **minus the
revocations that reader has received and validated** (WS-D) — since post-360 plan row Q at *every* verifier of a
node's key (KV writes, identity records and the unsigned identity exemption, consensus, role claims and the audit
chain, gateway caller envelopes, knowledge records, `mycelium-agentfacts`). **Who may revoke** rests on certificate
records (`docs/design/revocation-authority.md`): a node with one trusts exactly its anchored, unrevoked keys, and a
revocation counts only when signed by an anchored key issued after the revoked key's — so a poisoned or first-sighted
key revokes nothing and a thief holding a retired key cannot revoke its successor. It does **not** hold against a
holder of the fleet CA key (every node in the development posture, or a CA compromise), nor for a node whose
certificate predates row Q. Since row Q's follow-up the mTLS handshake refuses a key whose revocation by its owner it
counted, and the mesh resumes no TLS session. Two consequences the rules must state rather than
assume: (i) *rotation is not revocation* — requiring the signer's *current* key would reject legitimate history;
(ii) *revocation reaches a reader only when the revocation does* — a disconnected reader keeps trusting a revoked
key until it reconnects (Boundary D's residual, in key form), so "excluded everywhere" means everywhere the
revocation has propagated, never instantly. Therefore **present authorisation carries a freshness requirement**
(the attestation's validity window and the reader's view of revocations must both be current before it grants
anything now), while **historical attribution does not**: a record signed by a since-rotated or since-revoked key
keeps its provenance — it says who signed what, then; it grants nothing today (posture rule 5's three lifecycles).
A record supplied by anyone else is data, never authority.

*What this section does not do:* it does not make the audit chain or an evidence export a proof of coverage, does
not promise that a redaction map is complete for a custom seam an adopter adds, and does not encrypt anything in
memory (§4 stands).

## 7. Safety-sensitive agreement: the supported profile

*Added 2026-09-26, from an external readiness review (its F8): "automatic quorum sizing is not a
stable electorate". Stated here, where an adopter looks, rather than in a module comment.*

Layer III's quorum is `floor(n/2)+1` over the group members **this node observes** (or a fixed
`quorum_size`), optionally reduced by members whose load pheromone reads opaque. That is a
*count*, not an agreement about **which** identities form the electorate: two non-empty, disjoint
views can each satisfy a locally computed majority, so **quorum intersection across a membership
change is an assumption the protocol does not enforce**. Value-bound votes (v2.14.0) stop two
proposers committing different values at one ballot; the prepare phase (v2.30.0) stops it across
ballots when the quorums intersect and every proposer is v2.30.0 or later; neither makes two views
one view.

**Before v2.30.0 this profile did not give single-value commits either.** A proposer learned an
accepted value only from a refusal, and a strictly higher ballot is never refused, so two concurrent
proposers on a fixed roster with a fixed quorum could each commit a different value for one slot —
the only guard was the second proposer's local view of the committed key. Inside the profile the
fence at the resource is what kept a second holder from corrupting anything; it is still the
contract.

**The supported profile** for any use where the outcome is *exclusive* — a distributed lock, a
leader, a single writer, anything a second holder would corrupt:

| Setting | Required value | Why |
|---|---|---|
| the electorate | an **electorate group** — `declare_electorate(group, exclusive_default)` / `POST /gateway/govern/electorate` — and `consensus_require_electorate = true` on every proposer (`secure-single-domain` rev 4 requires it); one group marked `exclusive_default` for the cluster-scoped locks | since P2 (2026-10-10) the electorate is pinned by **member identity**, a genesis decided by every member it names, and **frozen**; acceptors answer only their own electorate, and a safety-sensitive proposal anywhere else is refused (`ElectorateNotGoverned`) — named as a **group**, never as node identities in configuration ([decision record §8](design/consensus-electorate.md#8-p2s-design--the-electorate-group)) |
| `quorum_size` | `0`, or a strict majority of the members | for an electorate group the engine raises a smaller quorum to a strict majority of its members |
| `use_trust_slices` | optional | the electorate's member set is the vote filter; a declared slice only narrows it. Before P2 this row required identical `declare_trust` sets on every voter — node identities as the electorate's name |
| `count_opaque_as_absent` | `false` (ignored for an electorate group) | a partition that reads as "everyone else is opaque" must not become a smaller quorum; on an electorate group the engine does not reduce the quorum for opacity |
| membership | **fixed at genesis**; changed only by a **migration** that terminates — declare the successor naming the group, retire the group into it (closing it), complete the carry (`docs/design/consensus-electorate.md` §8.3) | the governor and the emergent watcher do not move an electorate group, and a changed roster is refused. The successor decides nothing until the retirement is visible, nothing outside the carried slots until the completion, and after it anything without the predecessor; every value possibly chosen in the retired group is carried (its manifest majority intersects every majority that chose one). A dead member lowers the group's fault tolerance for good; a lost majority stops the group and cannot migrate — size the electorate for its lifetime's failures, or migrate it while it has its majority |
| a member that goes down | **restored with its persistence directory at its latest state, or retired onto the removal ledger — never reissued over an empty or older store** | a member's promises and acceptances are durable on its own disk (`sys/consensus-accepted/{node}/{slot}` — fsynced before the answer leaves, read back by `prewarm_accepted` once at start; a peer's gossiped copy reaches the store later, not the running acceptor), **so an electorate member must configure `[persistence]`** — and is refused the electorate by name without it (`PersistenceRequired`, at every door). An acceptor under the old `NodeId` with an empty or older store could promise below what it promised and forget what it accepted, and a quorum counting it decide a **second value** — the safety break; that is **detected, not prevented**: a member of a decided electorate holding no record for its genesis is warned once, and a peer's copy of the node's own record arriving with a promise or acceptance above its memory **withholds the slot until the next start** and writes the merged record to the node's own key so that start reads it (`src/agent/acceptor_guard.rs`; the limit — the copy must arrive, and before the node answers a higher ballot — in the [design record §8.5](design/consensus-electorate.md)). The same tripwire is reachable by a forgery: a peer that writes a copy of this node's own record with a higher ballot withholds that one slot at once (liveness, one slot, within the trusted-domain model — the write is a `sys/` namespace violation, counted, and the node stops answering rather than contradicting itself). Removal is monotonic and enforced by `NodeId` at the connection, so removing first forecloses the restore ([design record §8.3](design/consensus-electorate.md#83-changing-an-electorates-members-is-a-migration--close-enumerate-carry-complete--and-why-it-is-safe)) |
| a lost majority | **stops the group**; its repair is a **disaster-recovery procedure that is not built** | ordinary consensus cannot authorise its own repair — a minority cannot know what the majority decided. What it would take (an operator-forced genesis from the survivors' durable records, with the possibly-lost decisions stated) is named in [what-is-proven.md](operations/what-is-proven.md), not shipped |
| the effect | fenced **at the resource** with the commit's token | winning is not the grant; exclusivity is enforced by refusing a stale token |

Outside that profile — automatic sizing, slices off, opacity reduction on, voters joining and
leaving under a live slot — Layer III is **coordination that says what it means** (a leadership
answer names the rung it reached) and is appropriate for work distribution, elections whose loser
merely idles, and anything where a duplicate is a cost rather than a corruption. **Not claimed:**
a versioned electorate, a safe membership-transition protocol, or single-decree safety as a proof
of the whole protocol. Those are roadmap; the profile above is what ships.

**Discovery is not an electorate — by design** (decision record
[`design/consensus-electorate.md`](design/consensus-electorate.md), adopted 2026-10-10). Gossip
membership, capability groups and emergent groups are dynamic; the electorate for a safety-sensitive
decision is a fixed set for the life of that decision, and quorum intersection is its property, not
discovery's. What the code enforces: an empty or below-floor roster is refused
(`ElectorateUnavailable`), a proposer outside the group is refused (`NotAMember`), the gateway
moves a governed group's membership only through `/gateway/govern/group` (`govern:write`, audited),
and — since post-360 plan row **P2** — a node with `consensus_require_electorate` refuses a
safety-sensitive proposal outside an **electorate group**, pinned by member identity and **frozen**
(the maintainer's decisions, 2026-10-11): its members are fixed at genesis, and **changing them is a
migration that terminates** — successor declared first, the group retired into it and closed, the carry
enumerated from a majority of the retired group and completed by a decision of the successor
(§8.3 of the decision record; the safety argument is six sentences, each a test). A dead member lowers the group's fault
tolerance; a lost majority stops the group, as in any consensus protocol, and its repair — a
disaster-recovery genesis forced by an operator from the survivors' durable state — is not built. A
member comes back **with its persistence directory at its latest state or not at all**: its promises and
acceptances live there, and a member reissued its identity over an empty or older store is an acceptor
that can contradict itself — detected, not prevented: a member without `[persistence]` is refused the
electorate by name, an empty store is warned once its genesis is learned, and a forgotten promise that
comes back by gossip withholds the slot until the next start and repairs the node's own record on disk,
under the stated limit that the copy must arrive before the node answers a higher ballot (the design
record §8.5; §7's table, row *a member that goes down*). A forged copy of the node's own record with a
higher ballot trips the same wire and withholds one slot at once — liveness, within the trust model.
The fleet's exclusive
default is declared once, at genesis (a second is refused by name), and moves only by the holder's
retirement, which passes it; two declarations made at once within gossip lag stop the exclusive verbs
(fail closed) until the two are merged into one successor. What it does not: an embedded `join_group` or a `grp/` write still moves a
group's roster by LWW — for an electorate group the next proposal refuses the mismatch rather than
counting it (detection, not prevention). **A forged electorate record** — a
`consensus/committed/electorate/…` entry or certificate written straight into the store — is not
adopted unless its certificate holds the signed votes of every member the genesis names (under
`[tls]`), and is counted (`mycelium::electorate_records_refused`); `sys/govern/electorate/` is not read.
Live reconfiguration (versioned electorates with joint-consensus transitions) is a later plan, not
built; a consensus *service* (a fixed tier of nodes everyone must reach) is rejected.
