# Identity and lifecycle — keyed principals, signed decisions, cancellation under a per-call mandate, and the developer surface

**Status:** **agreed with the maintainer on 2026-11-07**, rev 0.49 (rev 0.49, 2026-12-25: §9 O6's refusal of an unsigned grant decision (#1068, `deprecations.md` §259), released in v2.46.0; rev 0.48, 2026-12-24: O6's first PR, the start fence lifted for a grant request this gateway minted (#1068, `deprecations.md` §249), released in v2.45.0; rev 0.47, 2026-12-22, records the maintainer's decision of 2026-12-22 on §9 O16 and makes its step 1 *buildable* — a node's own vote on a genesis rests on its own node-local journal of explicit joins and leaves, and it publishes a signed copy at a new self-owned prefix (proposed `sys/grp-consent/{node}/{group}`) that other readers verify under `trusted_keys` and read as absent otherwise (N1-d), which supersedes the 2026-12-17 delegated decision that consent sits at `grp/{g}/{self}`; the signed stamp equals the stored entry's (N2-a); a re-sign only when a key is revoked, only from the journal (N5), hooked in `revocation::revoke_key` after its write (the lead's correction of the note's `rotate_identity` / activate, review round 1); an automated join never creates consent and an automated leave withdraws, `join_group` / `leave_group` no longer gating their write on `insert` / `remove` (N6); step 1's ten promises listed for closing on evidence; the note's sub-questions 2–5 recorded as open items in the row; step 2 stays design; `deprecations.md` §230 still reserved; no row closed; rev 0.46, 2026-12-21, closes §9 O3 on evidence — an unsigned call from a principal with a client certificate on record refused `client_signature_required` at the three doors that read `cs` and at the provider, `deprecations.md` §242; rev 0.45, 2026-12-20, closes §9 O5 on evidence — the pre-I3 arguments digest refused at every door, `deprecations.md` §241; rev 0.44, 2026-12-17, adds §9 O16–O18 from the maintainer's decisions of 2026-12-17 — O17 and O18 *buildable*, O16 *design* — O16, founding an electorate needs each member's own consent — **design, not buildable** after #1025's confirm round (N1, N2, N5, N6 recorded as design questions) — (step 1: a node votes yes only when its own `grp/{g}/{self}` entry, signed under its own key on every explicit join or leave, says joined — an in-memory record would not survive a restart, and today's boundary is also filled from `grp/`; step 2: every other roster reader verifies the other members' signed entries; `deprecations.md` §230 reserved), O17, a cancel's whole answer bounded at 5 s by default, past it a JSON-RPC result marked `metadata.mycelium.cancel = "delivery_unknown"` while the write runs on to its apply (§231 reserved), O18, `PEER_WRITE_STALL_DEFAULT_MS` re-measured quiet, loaded and on a slow disk and set to max(1.5 × the worst, 60 s) (§232 reserved); #1025's review answered by the lead's decisions of 2026-12-17, delegated; no row closed; rev 0.43, 2026-12-10, records §9 O11's PR 2 — under `sync_mode = "flush"` the connection reader queues each received record, and its quorum-evidence record, within a bounded lead shared by every reader (half the WAL writer's channel, each record holding its share until its batch has synced) and does not await its sync (decision 3 of 2026-11-21; the bound from round 1 of #948's review; d2 not taken, decided 2026-12-10; `deprecations.md` §207), and quorum evidence the store refuses at its cap is no longer appended or gossiped (found by the PR's enumeration) — closed on evidence in §9 O11, with which **§9 O11 is closed**; and **row I4 closed**: exit 14's 10⁵ soak re-run on that tree passes over a durable gateway under `flush` (32 min 45 s with the bounded lead, bound 1 at 4 ms p50 and 16 ms max, every forward `stopped`) and under the default, the row's other seventeen exits re-checked against the tree; no exit amended; rev 0.42, 2026-12-09, records v2.42.0: the registered PEN 67762 (#919) and §9 O15 (#936, with #931), released; no other row closed; rev 0.41, 2026-12-08, closes §9 O15 on evidence — each promise quoted next to its code or test, the mints test passing in every CI run of #936 and on main after it, its "no `Dead` in its logs" half shown by a local run because CI captures a passing test's output; no other row closed; rev 0.40, 2026-12-07, adds §9 O15 — the SWIM failure detector's local health and liveness from traffic, Lifeguard-style, built for #868's product half; rev 0.39, 2026-12-06, records the registered IANA PEN 67762 for v2.42.0 — the consent grade's OID is `1.3.6.1.4.1.67762.7.1` and `caGeneration`'s `1.3.6.1.4.1.67762.2.1` (the layout the maintainer confirmed on 2026-11-24), both constants `false`, every build issuing and reading both, the retired documentation-PEN arcs refused by name in every build, the sub-arc registry `docs/reference/oid-arcs.md`, `deprecations.md` §196; no row closed — I2 and I7 have PRs to come — each promise the arc kept quoted in §8's row "PEN 67762"; the test-only features and their `--cfg` opt-in **kept, as the conservative choice, for the maintainer to decide**; `check-release-blockers.sh --release` over the tree now reports no blocker; rev 0.38, 2026-12-05, records wave 1b in part released in v2.41.0 — I4's PRs 1a–4 with §9 O10, O13 and O14, I2's PRs 1, 2a and 2b-1, I7's PRs 1, 2 and 3a, I7-S's PRs 1 and 2, §9 O11's PR 1 — with I7-S closed and no other row closed, the two provisional OIDs warnings under rev 0.36's rule and no release blocker standing; rev 0.37, 2026-12-05, records I7-S's PR 2 — the addressed node keeps its own journal of the answers it gave, refuses a decision for a request it answered whatever the KV holds, fences its start where it cannot remember, and reads a grant's checkpoint only as its own — closed on evidence in §8, with `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` set `false`, so row I7-S no longer blocks the wave 1b release; rev 0.36, 2026-12-04, records the maintainer's decision narrowing decision (e): a provisional OID constant
is a warning at a release, and a release build enabling `provisional-consent-grade` or `provisional-ca-generation`,
which now need `--cfg mycelium_unstable_provisional_oids`, is the blocker — I2's release rule, I7's H2, I7-S unchanged
as a blocker; rev 0.35, 2026-11-21, records §9 O11's PR 1 — group commit in the KV WAL's writer, no batching window, closed on evidence in §9 O11 and §8 — and the maintainer's decisions of 2026-11-21 on O11: the PR split (the inbound reader under `flush` is PR 2, which with the `flush` soak closes I4's exit 14), a failed `Sync` poisons the writer (`deprecations.md` §170), the journals' writers a row of their own (§9 O12, not built), and `PEER_WRITE_STALL_DEFAULT_MS` to be re-measured after O11; rev 0.34, 2026-11-21, records §9 O10's fix — a gateway's cancel forwarded to the provider at once, only the caller's acknowledgement held for the durable write, a revocation the disk refuses forwarded all the same (the rule *"stands in this process only, and is not forwarded"* reversed, the maintainer's decision of 2026-11-20) — with O10 closed on evidence for the provider's stop, its crash bound stated and tested, and exit 14's soak re-run over a durable gateway — **passed under the default `sync_mode`** (10⁵ calls in 43 min 42 s, bound 1 at 4 ms p50 and 35 ms max) **and failing under `flush`** at batch 4 000 on what O11 owns (the mints, and the gateway's inbound reader, wait at the WAL; bound 1 held), so **row I4 is not closed**: exit 14's `flush` half waits on O11; rev 0.33, 2026-11-21, records I7-S's PR 1 — a grant decision names what its decider saw, the node compares it with its record and checks the record against itself, a decision naming nothing refused by default with a one-release opt-out — and the maintainer's decisions D1–D5 of 2026-11-20 on I7-S's scope; the replay, PR 2, not built, and `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` still `true`; each promise quoted beside its test in §8; rev 0.32, 2026-11-20, records I4's PR 4 — the soak, the figures, and **a defect the soak found, so row I4 is not closed**: 10⁵ cancellable calls, half cancelled while running, reconcile over a gateway with no `[persistence]`; over one with it under `sync_mode = "flush"` the soak fails at the collector's minute pass — a cancel waits its turn at the WAL, one sync per synced append, and is not forwarded until it is on disk (§9 O10, its scope corrected by #816's review, put to the maintainer with four candidate fixes, and decided the same day: forward the cancel at once and hold only the acknowledgement for the disk, its own PR; WAL group commit, §9 O11; exits 9 and 18 amended to what was measured and what ships); exit 18's figures are re-run on the shipped code and the spike's ledger row replaced; the memory per held window is measured; the row's other seventeen exits are indexed beside their evidence for the PR that closes it; rev 0.31, 2026-11-20, records #813's confirm round and the maintainer's decisions of 2026-11-20: the macOS ACL residual accepted for the software key, I7-S to cover service deciders too, no advisory for released versions — the note goes in the CHANGELOG entry of the PR that ships I7-S; rev 0.30, 2026-11-19, records #813's review of I7's PR 3a and the maintainer's decisions of 2026-11-18 on it: the approver signs what it saw — new row **I7-S**, its own PR, **a blocker of the wave 1b release** beside the grade OID; a software `tty` key on macOS accepted for now; Windows refused by name; the key pin still a candidate — with every finding fixed or stated in §8; rev 0.29, 2026-11-18, records I7's PR 3a — `mycelium dev consent`: the developer's software consent key kept off the worktree, the prompt from the record, the `busy` queue and the signer, so a consent decision is signed outside a test fixture, `dev` signing a software key's decisions only at `tty`; PR 3 split into 3a and 3b (the Swift shim and the `macos` job), each promise quoted beside its test in §8, and three points raised in the row for the maintainer, none built; rev 0.28, 2026-11-17, records I2's PR 2b-1 — the old CA's commitment, a node's pin of it, and the kept-anchor journal's compaction — PR 2b's split into four, the maintainer's decision of 2026-11-17 that the kept-anchor budget counts the anchors a node keeps now, and the maintainer's decisions of 2026-11-18 on it — a pin is per predecessor CA, and the five choices the PR raised accepted — each promise quoted beside its test in §8; rev 0.27, 2026-11-17, records I4's PR 3b, the node's own stop at the bridged MCP loop and the SDK serve stream under the maintainer's decision (C) of 2026-11-16, each promise quoted beside its test under I4, with the reviewer's note on what ends a declared SDK subscriber's registration settled (its own confirmation is the only confirmed stop); rev 0.26, 2026-11-17, records I7's PR 2, the grade in signed decisions, and the maintainer's decisions of 2026-11-17 on it — the grade bound outside the KV on the `gateway_consent_principals` entry (G), and PR 2's six choices accepted: one P-256 verifier at `grant_decision::verify`, the grade inside the signed message and the three-language vectors, `gateway_consent_principals`, `signed_with` on the record, the envelope and a rule, each promise quoted beside its test in §8, all of it behind the provisional gate; rev 0.25, 2026-11-16, records I2's PR 2a — standing under changed roots — and PR 2's split into 2a and 2b, each promise quoted beside its test in §8; rev 0.24, 2026-11-16, records I7's PR 1, the consent certificate and its principal, with the split into three PRs and the maintainer's decision of 2026-11-15 on the grade extension's arc (a registered IANA PEN arc; a provisional constant until it arrives; a release blocked on it), each promise quoted beside its test in §8; rev 0.23, 2026-11-15, records I4's PR 2, the gateway: the mint behind `gateway_mint_call_mandates`, the two records written durably before a call is sent, the revoke, the re-assertion, the collector of `call/` and `grant/`, each promise quoted beside its test under I4; the maintainer's decision of 2026-11-15 that the doors that cannot stop a running call refuse a cancellable one, with every door enumerated; `cancelled` terminal at `mycelium-reason`'s router; rev 0.22, 2026-11-13, with #785's review of 2026-11-14, records the fix of F1 from #781's review: the built-in `llm.invoke` provider runs the provider check, each promise quoted beside its test under I4, and PR 2's entry conditions no longer list that door; rev 0.21, 2026-11-13, records I4's PR 1b, the provider's admission: Q9 answered — a `call:` mandate's term must be `c{n}` of the envelope that carries it — what the PR delivers against exits 1, 2, 5, 6, 15 and 17, and the maintainer's three decisions of 2026-11-13 (exits 5 and 9 reworded for re-presentation; D-2 widened, a revoked term refuses under any rule; one refusal detail with a stable `data.cause`); rev 0.20, 2026-11-12, opens I4's build: the split into four PRs, the maintainer's decisions on Q1 (stop records), Q2 (the cancel receipt), from #775's review H1 (a KV copy of a call's checkpoint that fails verification is absent, not refused, with detectors; the cancel-forward the primary cancel path), and on three differences the build raised (exit 7's refusal is `cancel_not_from_issuer`, the exit's text changed; a member's own unframed call is not cancellable, not built; exit 12's sweep ceiling is the 5 s clamp), the build's engineering defaults, and what PR 1a delivers, all in the row; rev 0.19, 2026-11-12, records that wave 1b's MINOR also carries three items of the critique plan, [`external-critique-2026-11-12.md`](external-critique-2026-11-12.md), by the maintainer's decision D11 there: CR2's first PR (the grant use marker), CR13's counter and CR12; a note under I4 on its collector and one under I2 on CR5f; no row's text is otherwise changed. Rev 0.18, 2026-11-12, writes row I2 **buildable**. It records the maintainer's 2026-11-12 decisions on the round-3 review's R1–R4. After narrowing no node is legacy (R1, after narrowing only). A re-issued certificate carries its key's original first issuance in a successor-signed `firstIssuedMs` extension (R2). The issuer learns which keys are revoked from a new gateway inventory, `GET /gateway/identity/inventory` under `identity:read`, which it judges offline, and revocations survive succession (R3). Anchors keep their certificates, not digests, journaled, with a roots-generation cache (R4). I1's client certificates lose standing at narrowing, and `tls succeed` re-issues them. I7's consent certificates follow the same rule and are re-issued over their public key alone, with their grade. Exit 4 states I4's constraint, closing §9 O8: every gateway is anchored under the successor before any provider narrows, required, with an operator override (`tls succeed --narrow --accept-unanchored`, audited; the maintainer's decision, 2026-11-12), and a `call:` window (at most `GRANT_TTL_CAP_SECS`, 3600 s) is shorter than the succession window. #768's review is folded in: `legacy_closed` is derived from the roots' CA generation rather than `succession/` (H2); the rule lives in three readers (M1); the window floor is `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs` (M2); the generation guard covers `anchors_seen` (M3); and the client-certificate journal gains `RaisedWithCert` (M4). Engineering choices are labelled apart from the decisions. Exits 15–20 are added; the drifted `tls.rs:916` citation is now `:987`; I2 depends on the sim-seams gate fix; rev 0.17, 2026-11-12, writes row I4 buildable: N1–N5 resolved, with `file:line` at `d974fc76`, and the maintainer's decisions D-1–D-6 of 2026-11-12 recorded in the row — a `call:` mandate rides a second slot, is a cancellation handle no rule's `requires_mandate` reads, is self-issued by the envelope's gateway and is assessed once at `admit_after`; `cancellable` requires it; the KV, not a window table, survives a restart, with `call:` exempt from the start rule; a retention floor for `call:` and `grant/`; N1's grant half recorded as fixed by #735; exits 1–3, 5–7, 9–16 and 18 reworded, exit 17 new; I2 dependency noted; then #766's review (H1–H3, M1–M7, L1–L8): engineering defaults, marked as such and not decisions — `call_mandate_ttl_secs` (300 s, capped at a named `GRANT_TTL_CAP_SECS` = 3600 s), `gateway_mint_call_mandates`, the mint after the preflight and inside framing, a signed `call/…/window` record for D-5's floor, `Decision.cancellable` through `Preflight::Proceed`, `PresentedCallMandate` in `cm` with `PresentedMandate` untouched, the revoked set counted in the memory bound, the cancel doors' authority, a papaya MCP table; `authority_lapsed()` and the parked SDK-serve admission under both guards (new exit 17); the two uncancellable residuals; §5's I4 line rewritten, §6 item 5 extended, §9 O8 opened for I2's side; I7 noted as not interacting; then #766's confirm round: four decision clauses restored to D-1, D-2, D-5 and D-6, and the `window` record's verification bound to its key's gateway segment; rev 0.16, 2026-11-12, takes #764's review (M1–M6, L1–L9) and records the maintainer's decisions on I7 of the same day: P2 a fleet-certified P-256 consent key verified at `grant_decision::verify` only, issued over its public key with the CA off-node; P3 the CryptoKit blob path, no signed bundle; P1 `os_presence(macos, unbound)`, an enrolment claim no verifier can check; P4 the grade on the consent record, D7's three plus `service`; P5 a residual; P6 I1's supersession with every node upgraded first; then, after #764's confirm round, H1 a consent key under its own principal `consent:{issuer}/{name}` (nothing supersedes across kinds; never fed to possession) and H2 the grade written into the consent certificate by the fleet CA, the body's grade refused when it differs (P4 revised); after the second confirm round, A consent's own authority (`gateway_consent_principals`, `signed_with` at the evaluator), B the `tty` residual stated, the grade's OID on the `2.25` UUID arc, its message encoding and the P-256 key-hex pinned; the consent issue flow over an SPKI PEM with `--grade` and a `--force` guard — I7 **buildable on macOS**, its `tty` half then waiting on P7, decided the same day: a fleet-certified P-256 consent key in software on Linux and Windows, graded `tty`, so I7 is **buildable**; D7's *Revised from* and N7 follow; rev 0.15, 2026-11-12, writes row I7 from spike S-presence's note, `docs/plans/spikes/2026-11-07-s-presence.md`, and its maintainer's run of 2026-11-09: the four questions the stub left to the spike answered with what it settled — the fleet CA can certify a P-256 Enclave key and `ring` verifies it, the release pipeline cannot produce a signed bundle, Windows was not run so D7's `tty` stands, and presence is not attested to the verifier, so an `os_presence` grade is an enrolment claim — where the evidence and D7 disagree stated, every verifier a client key reaches enumerated, and I7 **not yet buildable: P1–P6 open**, the maintainer's; rev 0.14, 2026-11-12, records wave 1a — I0, I1, I3 and I5 — released in v2.40.0; rev 0.13, 2026-11-11, closes I5 on evidence across #757, #759 and its PR 2, with the decision that a gateway exchanges only for an action recorded on the row; rev 0.12, 2026-11-11, records #759's review on I5's provider half: the check's order restated and pinned, its clocks read at the receive boundary's instant, one OIDC verifier per node, the replay window keyed across gateways, `typ` and two start-time refusals, and the maintainer's decision that a hosted capability's invoke needs an `ot`; rev 0.11 records the maintainer's four I5 decisions of 2026-11-11 and spike S-exchange's note, `docs/plans/spikes/2026-11-11-s-exchange.md`: the gateway exchanges under its own client credential, `oidc.exchange_audience` is an explicit setting both ends read, the envelope cap stays at 8 KiB; after #757's review, the maintainer's decision to extend the spike to sender binding, and the row rewritten to it: the exchanged token is DPoP-bound to the gateway's Ed25519 node key (Keycloak 26.8.2, default features), the provider refuses a token not bound to the key that signed its envelope, and replay rests on that and the token's `jti` admitted once; rows I2 and I4 are **not yet buildable**: I2's **R1–R4 open**, the round-3 review's questions, and I4's **N1–N5 open**, the round-2 review's questions, which each row's build PR must settle; rev 0.10 writes row I4 from spike S-cancel's note, `docs/plans/spikes/2026-11-07-s-cancel.md`, and takes #731's review and its confirm round: S-cancel re-measured, its reclamation fixed for the feeder, and I4's exit given an item for every D2 decision; rev 0.9 writes row I2 from spike S-succeed's note, `spikes/2026-11-07-s-succeed.md`, and #732's review: a `cert_pem` node re-roots live, the trust set and the successor certificate persist under `succession/`, every cached judgment is re-judged when the roots change, and old-CA records lose standing (decided in the confirm round); rev 0.8 records the agreement, its text rev 0.7's); proposed 2026-10-31. Work starts in §4's order: wave 1a's I0 and wave 1b's spikes in parallel. Five independent adversarial reviews —
four on one day, the fifth on the merged document (#715's thread, 2026-11-05; the thread, this paragraph and the *Revised
from* column are the record of all five): rev 0.1 against the decisions, rev 0.3 against the mechanisms, rev 0.4 and rev 0.5 each against five
premises, both with the verdict *not yet buildable*. Every premise failure sat in wave 1 (I0–I4) or in the developer
identity (D7); none in I3, I5, N3, N5, N6 — the reviewer named those buildable. **Rev 0.6 is a split, not a rewrite
(D8):** wave 1a holds the rows a plan can close — I0 narrowed to this node's own unit, I1 narrowed to service principals
holding an Ed25519 key, I3, I5 — and wave 1b holds three **spikes** whose code, not this document, settles the three
premises the reviews could not: a `call:` mandate carried with its first checkpoint (I4), a certificate reload without a
restart (I2), and an OS-presence signer (the developer identity, now its own row I7; its spike found a signed bundle unneeded). Wave 1b's
rows are written *after* their spike, from what ran. Every stated fact the fourth review contradicted is corrected in
place. **Rev 0.7** takes the fifth review: `cn` carries a per-process instance id, without which two processes under one
certificate still collide (H1); `identity:write` exists and is `compliance`-gated (M1); the `sys/` tripwire counts only the
families it lists, so `sys/client-cert/` needs no exemption and its fold judges by signature and issuance, never by KV
time (M2); a provider without `compliance` refuses `ot` by name and the envelope's 8 KiB cap is stated (M3); the index entry
rewritten (M4); S-cancel's questions gain the gossip-latency bound and the unbounded drain classes (M5); Q5 un-cited — the
digest vectors exist, the signature vector is new (L1); `max_drain_secs`/`grant_retention_secs` marked new and
`cancellable`'s window restated as the 2.38 refusal (L2, L3); the shared `TrustedExternalIssuers` handle named as an API
change (L4); a client key's revocation given a home — supersession by re-issue (L5); E4 cites the thread (L6); paths
corrected (L7). Its confirming round found five more on the new text, taken in the same revision: the `cn` cache is a new
window type with a per-instance floor, since `ReplayWindow`'s `(u64, u64)` key cannot hold an instance and a counter
(N1); supersession keyed on the certificate's serial — its `issued_ms`, `notBefore` being fixed — as a high-water mark
kept in memory and the journal, so an overwrite or a restart under `[persistence]` cannot lower it (N2, with its journal budget stated, N6); `ot` refused as `not_in_build` and an
oversized envelope as the existing `caller_context_too_large` (N3); a clock step-back refused `stale`, `Replayed` only
under a floor (N4); the SDKs' `instance` drawn outside the seam (N5). D7's and N5's external facts are the spike's and E6's walk's to verify, not a review's. It comes out of a comparative reading of [Orca](https://github.com/stablyai/orca) (`981ad63b`, 2026-10-31) and
[Eve](https://github.com/vercel/eve) (`1.0.0-rc.1`, 2026-10-31) against `main` at `9cbd3b82` (v2.38.3 plus Y1–Y8 and
Y10–Y12 merged). Rows close on evidence (verification policy rule 2).

## 1 · Where this plan comes from

The adopter-surface plan ([`adopter-surface.md`](adopter-surface.md)) came from a 2026-10-23 comparison with Eve and
four SDKs and built only what did not already ship. This plan comes from the next reading, of two projects that sit at
different layers from Mycelium:

- **Orca** is an agent development environment — a desktop product where a developer runs coding agents, each in a
  worktree, with a coordinator/worker orchestration whose one home runtime holds one SQLite database and whose
  settlement authority for a federated dispatch is `run_home`. It authorises nothing itself: an agent's permission mode
  is chosen at launch and an ACP permission request is relayed to a human. It serves no MCP; it consumes MCP, a CLI
  with `--json`, and plugins with a declared capability set. Its stop report for a worker that ends without
  `worker_done` "never settles it" — the posture Mycelium states as *a timeout is `DeliveryUnknown`, never a negative*.
- **Eve** is an agent framework an application embeds — an agent is a directory of files, every conversation a durable
  workflow. Its approval model states three rules Mycelium holds independently: *approval is a gate, not
  authorization*; *approval doesn't make a repeated step safe — use idempotency keys*; *the approved call runs as the
  requester, never the approver*. Eve decides approval once, where the agent runs; Mycelium verifies a grant where the
  tool runs, at three doors. Eve has the surface Mycelium lacks — Slack and Teams approval cards; Mycelium has the
  verification Eve lacks.

**Eve is what an agent looks like on top of Mycelium; Orca is what a developer looks like in front of it.** Neither is
a dependency: both moved 60–300 commits in the five days of the reading, and D24's *pin, don't follow* stands.

What the reading exposed, and what already ships so it is not rebuilt (each *already ships* cell verified against the
code by the four reviews):

| Found | Already ships | Still missing |
|---|---|---|
| An organisation running interactive fleets needs a person to approve, stop and resume an agent's work | the grant (X3): routes, SSE stream, SDK verbs; the Ops Console (Y3), read-only; the authority-lapse sweep that stops running work registered under an **established** mandate within its drain bound (C9) | any surface that shows a pending grant to a person; a cancel that stops work (*not carried* on six rows of [`adapter-contract.md`](../reference/adapter-contract.md), *not applicable* on two); `admit_after` registers only established, mandate-bearing work, and a mandate is established by reading its issuer's checkpoint **from the KV** — an unknown standing is never read as established ([`gateway_authority.rs`](../../src/agent/gateway_authority.rs) `feed_grant_checkpoint`, [`authority.rs`](../../src/mandate/authority.rs) `RevocationStanding::Unknown`) |
| An SDK or Eve agent never runs *under* a grant | the grant, verified at three doors; possession verified for any principal whose key is in `TrustedExternalIssuers` | a grant *issued* to a client: `decide_grant` and `revoke_grant` refuse a `/` in the agent and every `token:` principal carries one (`token:{issuer}/{name}`, the issuer this gateway's node id unless `gateway_identity_issuer` is set); `revoke_grant` derives the evaluator's resource from a `node:` holder; `is_member_agent` parses a `NodeId`; every certificate reader is **Ed25519-only** (`ed25519_key_from_cert_der`, `cert_identity`, [`tls.rs`](../../mycelium-core/src/tls.rs)); `sys/` is refused on the raw KV routes, and the fifteen `sys/` families `SELF_OWNED_SYS_PREFIXES` lists ([`connection.rs`](../../mycelium-core/src/connection.rs)) are tied to a node-id segment (eight others — `sys/govern/`, `sys/membership/`, `sys/rate/`, `sys/quorum/`, `sys/health/`, `sys/config/`, `sys/capauthz/`, `sys/topology-override/` — are not, and a family the array omits is never counted), so **no door publishes a record for a principal that is not a node**, though any member's own `kv().set` can write one (detection, not prevention); `TrustedExternalIssuers` is an immutable value at three holders; **the published binary attaches neither an `ActionEvaluator`, an `ExecutionAuthority` nor an evidence journal** |
| A provider trusts the gateway's assertion of who called | the caller envelope, signed by the gateway's key naming the principal; row E's `sn`; `ReplayWindows` failing closed on eviction because envelope ids are ordered | the client's own signature over fields it can know, with a replay bound that fails closed and a canonical form both SDKs reproduce byte for byte |
| A coding agent needs the fleet's operations as tools | `doctor`, `rules`, `test --faults` and `wire-check` each with `--format json` and a `schema`; `explain --closure`'s `mycelium.closure/1`; `declare --watch`; three `init` templates; the pilot kit | `--format json` for `explain`, `declare`, `tls`; an MCP server over the node's operations; a local fleet per worktree; an agent guide the binary serves |

## 2 · Decisions

Each option was weighed for soundness, not for the size of the change (the maintainer's instruction, 2026-10-31). The
*revised* column records what a review found and what changed.

| Id | Decision (rev 0.7) | Why | Revised from |
|---|---|---|---|
| **D1** | **Every acting principal is keyed by a certificate the fleet CA issues off-node.** In wave 1a the holder is a **service** — a process holding an Ed25519 key (the Eve supervisor, an SDK agent): `mycelium tls issue --client <name>` issues a certificate whose **SAN** is `mycelium-client://<issuer>/<name>` *(new scheme)*; **both mTLS verifiers refuse a certificate carrying that scheme** (a pre-row-Q node certificate naming no URI stays admitted, as `refuse_if_revoked` deliberately does today); a **gateway door** *(new, I1)* publishes the record under `sys/client-cert/` with a stated tripwire exemption; `TrustedExternalIssuers` becomes a shared source at all three holders. `gateway_identity_issuer` is required for a client's **call** to be admitted (a start-time check is impossible: records arrive by gossip). A keyed principal may hold a grant and, where the evaluator names it, issue one. `oidc:` key-less in wave 1 (D6); `federation:` exempt by design. **The developer's key is not a fleet certificate in this plan** — it is I7's question, settled by spike. | the one trust path every provider already has; a gateway publishing a key re-opens rebinding. | rev 0.5's SAN refusal cut off every pre-row-Q node; its "start refusal" could not be decided at start; its developer key could not be verified by any Ed25519 reader. |
| **D1′** | **The envelope stays at v1 with optional `cs` and `cn`.** `cs` covers the operation, the resource, the arguments' digest over the **canonical form** — `serde_json`'s compact, key-sorted encoding, as `admit_after` digests today — — the digest already has a cross-language vector (`arguments_digest_golden_vector`, [`gateway_authority.rs`](../../src/agent/gateway_authority.rs); `a2a.py`'s `sort_keys` form; `a2a.ts`'s `canonicalJson`), and **one new vector pins the signature** — the client's `issued_at` and `cn`; verified before the nonce cache. `cn` is `(issued_at, instance, counter)`: `instance` a random 64-bit id the process draws once at start (through the seam), `counter` monotonic in the process; the Rust client draws `instance` through the seam, the SDKs from `os.urandom` / `crypto.randomBytes` outside the replay claim, and a `sim` replay takes a recorded envelope's `instance` from the recording. Two processes under one certificate share the principal and the key and no counter, so without `instance` their `(t, 5)` and `(t, 5)` are one key and the second is `Replayed` — the gateway's own `n` is a per-process HLC and never collides, which is what `instance` restores for a client. **The cache is a new window type** *(new)* keyed per **(principal, certificate key)** with entries `(issued_at, instance, counter)` and an **eviction-only floor per instance**: `ReplayWindow`'s own key is `(u64, u64)` fed from the gateway's `n`, and a lexicographic floor over `(t, instance, counter)` would order honest processes by their random id, so the existing window cannot carry `cn` — the new one keeps its *rule* (a delayed envelope inside the window is admitted; refused only past 65 536 later ones of the same instance or the freshness horizon), so a gateway reordering two honest envelopes trips nothing. Freshness runs on the client's own clock under the existing drift bound — stated; a client whose wall clock steps back is refused `stale` past the freshness horizon, and `Replayed` only while a floor raised by sustained eviction sits above the stepped-back time (no floor exists until an eviction, and `prune` clears it) — stated. | the floor *rule* exists and is proven at `ReplayWindows::admit`; the window for `cn` is new because the existing key shape cannot hold an instance and a counter without ordering by the random id; a last-seen floor would refuse reordering. | rev 0.5 read as a last-seen floor and keyed the cache by principal alone; rev 0.6 keyed the counter by certificate, which two processes under one certificate share (#715 H1), and cited Q5, which is about artifact signing (L1). |
| **D2** | **A cancellable call runs under a `call:`-scoped mandate the admitting gateway holds; cancel is its revocation — the row is written after the spike S-cancel.** What is decided: `call:` is a scope prefix; holder = `established_by` = the gateway; a revoked term is `Refused`; memory bounded; the issuer down ⇒ the term expires. What the spike settles: **how the provider establishes a mandate that outruns its checkpoint** — carried inside the envelope beside the mandate (as `PresentedMandate` carries grant + proof) or a bounded wait — and the latency each costs. | the one shape the provider can establish; the one premise a document cannot settle. | revs 0.1–0.5. |
| **D3** | **A decision's actor is the principal whose key signed it**; the signed bytes name the node the decision is addressed to; delivered elsewhere it is refused `not_addressed_here` *(new reason; `not_this_node` was a retired name on this route)*. The route admits **either** `grant:issue` on the bearer or `grant:relay` with a signed body — a one-of-two shape `required_scope` does not have today, stated. | — | the scope shape and the retired word. |
| **D4** | **CA succession is a pre-committed successor, acted on once and persisted — the row is written after the spike S-succeed.** Decided: `ca-commit.pem`, `tls commit`, a successor-signed record with the window's end inside it, act-once-persist, the KV shadow counted. Settled by spike: **whether a node on `cert_pem` can take a successor-issued certificate without a restart** (no reload path exists; `generate_rotation_after` needs `ca-key.pem`, which the secure profile forbids) — if not, the exit is one restart per node inside the window, and the row says so. | — | rev 0.5's exit "without a node restart" had no path. |
| **D5** | **A relay carries a signed decision under `grant:relay`**; an older gateway accepts the scope silently and it admits nothing. | — | unchanged. |
| **D6** | **Key-less principals keep read scopes and `grant:relay` after the window and lose action scopes** — `oidc:`, `anonymous`, the legacy `*` token — at `/mcp`, the KV routes and `/a2a`; OIDC returns by **token exchange** (I5) where the IdP supports it. | — | unchanged. |
| **D7** | **The consent primitive is an OS user-presence check whose result the repository verifies, graded on the record — the mechanism is settled by the spike S-presence (I7).** What the fourth review established from Apple's and Microsoft's documentation: a Secure Enclave key is **P-256**, reachable only from a **team-signed bundle with a provisioning profile** (a plain `cargo build` binary cannot use it, and the release pipeline builds plain binaries); the ACL cannot be read back, so the check is a negative probe (`interactionNotAllowed` must fail) plus `kSecAttrTokenIDSecureEnclave` and the enrolled public key compared on every use; `biometryCurrentSet` removes the typed-password leg; a fresh `LAContext` per approval. **Windows Hello keys are user+device scoped** — a same-user process that knows the credential name can request a signature — so Windows grades **no higher than `tty`** until shown otherwise. The grade on the record: `os_presence(macos)` · `tty` (Linux, Windows) · `recording` (a `sim` test build). | the rule "a check no co-resident process can satisfy, whose result we verify"; where none exists the record says so. | rev 0.5 assumed an Ed25519 key, a readable ACL and a Windows primitive. Rev 0.16 (the maintainer, 2026-11-12, from S-presence): the key is reached through a CryptoKit blob, not a team-signed bundle, and the macOS grade is `os_presence(macos, unbound)`, an enrolment claim no verifier can check — I7. |
| **D8** *(rev 0.6)* | **Wave 1 is split: 1a is built from this plan; 1b's rows are written from their spikes.** Four reviews found every premise failure three levels down in `tls.rs`, `gateway_authority.rs` and `provider_enforcement.rs`, where a document cannot see; the policy says rows close on evidence, and 1b's evidence is code. A spike is a day's work on a branch, kept or discarded, whose result (what ran, what it cost, what it could not do) is quoted in the row it settles. | the maintainer's standing rule: after ~3 rounds whose findings sit in review-added mechanisms, simplify and ship. | new. |

**A re-decision recorded.** [`adopter-surface.md`](adopter-surface.md) line 52 decided a task API "belongs in a companion
on tuple-space claims, never in the substrate". This plan **narrows** it: cancellation is the authority law applied per
call — a mandate's revocation — not a task API; resumable states, deadlines and progress stay in the companion.

## 3 · Rows

Every row follows the standing rules: the regression test is written first and seen to fail on the unfixed code; every
entry point is enumerated with its grep; an independent adversarial review runs before merge; a behaviour change
carries a CHANGELOG entry and an upgrade note; a row lands a feature page and a [`registry.toml`](../features/registry.toml)
entry. Names marked *(new)* do not exist in the tree today.

### Wave 1a — identity for services (one MINOR, buildable from this plan)

#### I0 · This node's evaluator, authority and journal from its declaration

*Delivered (#733); closed promise by promise in §8.*

**What:** `[authority]` *(new config table)*: the declaration directory, **`unit`** — the unit that is this node's
(`principal`, the join key in `capability_config.rs`) — the evidence journal's path, the tier, the freshness bound and
the entitlement rule. At `start()` the binary builds the reference evaluator **from that unit's `[[rule]]`s only**
(the `test --faults` builder, [`src/faults/grant.rs`](../../src/faults/grant.rs), keeps a bare `tool:x` rule *and* adds
`tool:x@node`; this row keeps the bare form for this unit and loads no other unit's rules — a declaration carries no
placement, so another unit's rule cannot be qualified here), the operation map covering every door the binary serves
(an unmapped door refuses the start by name), constructs the authority and attaches all three with
`with_action_evaluator`, `with_execution_authority`, `with_provider_enforcement` and `with_evidence_journal`. **A build
that cannot enforce the table (no `compliance`) refuses the start by name** — the v2.18.1 class; an older binary ignores
the table silently and the upgrade note says so. `doctor` reports `ae.*`, `prov.enforcement` and the journal.

**Stated, not solved:** a grant issued at this gateway for an agent on another node is evaluated here under this unit's
rules; the issuing rule (`requires_grant`, its issuer) must therefore be declared in **every** unit that may issue, as
the scaffolds already do. A fleet-wide rule set is a later row.

**Depends on:** nothing. **Enumerate:** `grep -rn "with_action_evaluator\|with_execution_authority\|with_provider_enforcement\|with_evidence_journal\|ExecutionAuthority::new" src examples tests`,
the faults builder, the operation map in `action_evaluator.rs`, `GossipConfig::load_from_file` in
[`mycelium-core/src/config.rs`](../../mycelium-core/src/config.rs) (tolerant — `#[serde(default)]`, no
`deny_unknown_fields` — which is why an older binary ignores the table silently; `OidcNotInBuild` there is the refusal to
copy) and the unit loader in [`src/capability_config.rs`](../../src/capability_config.rs), which does deny unknown keys.
**Exit:** the binary over the `governed-call` scaffold refuses a call no rule permits at its gateway door and a call
under a revoked grant at its provider door, both journaled; `no_evaluator` never appears; a second unit's rule in the
same directory does not admit at this node; an unmapped door, an empty directory, an undeclared unit, and a build
without `compliance` each refuse the start by name. **Not built, stated:** other units' rules; the Cedar evaluator from
configuration (private); a gate spanning more than one `ResourceAuthority`.

#### I1 · Client certificates for services (D1, D1′)

*Delivered (#741–#744 and its PR 4); closed promise by promise in §8; the refusal of an unsigned call is §9 O3.*

**What:**
- `mycelium tls issue --client <name>` *(new flag)*: an Ed25519 certificate with SAN `mycelium-client://<issuer>/<name>`;
  the key held by the service's process (environment variable or file; **an agent's shell inherits either**, so a key an
  agent can reach is an agent's key). Both mTLS verifiers refuse the scheme (seen failing first). Revocation of a client
  key is **its re-issue, by supersession**: the revocation ledger is node-keyed (`sys/revocation/{node}/`;
  `counted_revoker_of` and `refuse_if_revoked` judge a *node's* standing), so a client has no entry there; instead the
  client-cert fold keeps, per principal, a **high-water mark of the newest verified issuance** — the certificate's
  serial, which is its `issued_ms` (`CertIdentity.issued_ms`; every certificate this tree issues shares one fixed
  `notBefore`, so that field orders nothing) — **in memory and in the node-local journal**, the ledger's own pattern
  (`merge_anchors_seen`, the counted revocations kept across a restart), and a certificate at or below the mark is
  refused for good: a later overwrite of the newer record, by LWW or anti-entropy, cannot lower it. The journal half
  holds only under `[persistence]` and within a budget — the ledger's is 64 records per node and 65 536 in all, a
  node past it *saturated*, and a failed append keeps the fact in this process only — so the client arm gets its own
  line in that budget, one record per supersession per principal, and the exit says *under `[persistence]`*. Two certificates
  of one principal in one millisecond tie-break on the greater key hex, stated. The bound is gossip latency, not a
  counting window; a client arm of `sys/revocation/` is the alternative, the maintainer's to prefer — it would inherit
  the ledger's memory under the same `[persistence]` and budget, which is the argument for it.
- **`POST /gateway/identity/client-cert`** *(new door, under `identity:write` — an existing scope, `compliance`-gated at
  `/gateway/identity/revoke`; this door is gated the same, and a token already holding the scope for revocation gains it
  at the upgrade — §5)*: the gateway verifies the chain
  against the CA anchor and publishes `sys/client-cert/{principal-hex}/{key-hex}` *(new namespace, absent from
  `SELF_OWNED_SYS_PREFIXES` and therefore never counted by the tripwire — no exemption is needed; any member's own
  `kv().set` can write it, and the raw KV route's `sys/` refusal does not bind a member, so the fold judges by the
  record's signature and the certificate's CA issuance — `judge_cert`'s shape,
  [`revocation.rs`](../../src/agent/revocation.rs) — never by KV LWW time: a stale-but-genuine record carried by
  anti-entropy, or a member's overwrite of the newer record with garbage, cannot re-admit a superseded key once the
  mark has risen)*; a client-cert fold beside the node one; a superseded client key refused once the newer record is
  read, and still refused after that record is overwritten and, under `[persistence]`, after a restart.
- `TrustedExternalIssuers` shared at `ExecutionAuthority`, `ProviderBudget`, `MembershipAuthorities` (the last never
  entitles a client) — held by value with no setter at all three today, so the shared handle changes
  `ExecutionAuthority::new`'s signature (§5); a lock-order row.
- A `token:` principal with a certificate on record and no `cs`: counted (`gateway_actions_unsigned{kind}` *(new)*),
  then refused; a key-less principal: D6's window. A client's call at a gateway without `gateway_identity_issuer` is
  refused by name at call time.
- `cs`/`cn` (D1′): `frame_with_context_at` writes them; `verify` checks `cs` before the cache; the signature vector under
  `tests/fixtures/cs/` *(new)* beside the existing digest vectors, checked by Rust, jest and pytest.
- `grant/` keys: `node:` literal, client principals hex, readers decode by prefix (`pending()`, the stream's `rsplit`,
  the faults reader, `decide_grant`/`revoke_grant`'s `/` check, `is_member_agent`, the checkpoint and request keys).
  **The resource a client-held grant's decisions evaluate against** (`revoke_grant` derives `tool:{tool}@{node}` from a
  `node:` holder today) is **the provider node of the tool**, resolved from the `tools/` scan as `/mcp` does — stated,
  a maintainer may prefer the gateway. A client request door `POST /gateway/grants/request` *(new)* under `mcp:invoke`.
- SDKs: a `tools/call` client *(new in both)* and the A2A client carry `cs`/`cn`; `mycelium-ts` via `node:crypto`,
  `mycelium-py` via `cryptography` *(new optional dependency)*.

**Depends on:** I0. **Enumerate:** both verifiers and `verify_member_cert` (which must **not** apply the scheme refusal
— the client fold checks the chain), `grep -rn "fn verify_client_cert\|fn verify_server_cert\|fn verify_member_cert\|refuse_if_revoked" mycelium-core/src/tls.rs`;
possession; the envelope and `ReplayWindows`; `gateway_identity_issuer`; every `grant/` reader and writer (`grep -rn '"grant/\|grant_checkpoint_key\|is_member_agent\|unreadable_grant\|rsplit' src`);
the three holders; `SELF_OWNED_SYS_PREFIXES`, `OWNED_KV_PREFIXES` and `refuse_protected_key`; the folds and `judge_cert`;
`arguments_digest` and `admit_after`'s digest; both SDKs' A2A clients; the lock-order table.

**Exit:** a client certificate at the mesh refused by both verifiers; a pre-row-Q node certificate still admitted;
Y6's weather tool called through `/mcp` **under** a grant held by the example's `token:fleet/forecaster` on a
three-node fleet of published binaries (I0) with `gateway_identity_issuer = "fleet"`, refused without one, surviving a
restart; a foreign-key `cs` refused; a replayed `cn` refused and a reordered honest pair admitted; two processes under
one certificate not colliding (distinct `instance`); the cross-language vector green in all three suites; a superseded client key refused once the newer record
is read, still refused after the record is overwritten and, under `[persistence]`, after a restart; `revoke_grant` on a client holder evaluating `tool:{tool}@{provider}`; a pre-upgrade `grant/node:…` record
read unchanged. **Not built, stated:** OIDC (I5); the developer's keystore key (I7); M-of-N; an un-upgraded node's
reading of `sys/client-cert/` (shown against the previous binary).

#### I3 · Signed decisions (D3, D5)

*Delivered (#750, #754 and its PR 3); closed promise by promise in §8; the private Cedar adapter's re-pin is §9 O7, delivered 2026-11-12 (private #34).*

**What:** the decision routes take a body signed by a certificate-holding principal; the gateway verifies it, checks
the signer's `grant:issue`, checks the addressed node is itself (`not_addressed_here` *(new)*), and records the signer;
the route admits `grant:issue` on the bearer **or** `grant:relay` *(new scope)* with a signed body — `required_scope`'s
one-scope shape becomes one-of-two for these routes. SDK verbs sign. **And O1 (§9), placed here by the maintainer
(2026-11-09):** the mandate/grant `arguments_digest` moves to RFC 8785 (JCS) in Rust, Python and TypeScript — every reader
§9 O1 lists — with **a window for grants already issued** (a grant issued before the change binds the old digest: one
release accepts a binding or possession over either digest, and says which it matched, or the issuer re-issues; the
row chooses and states which) and **the large-integer rule** (an integer outside ±(2^53 − 1) refused where the digest is
taken, as I1's client signature refuses it, since JCS cannot bind it exactly). **Depends on:** I1. **Exit:** `not_the_decider`
*(new)* on a foreign signature; `not_addressed_here` on misdelivery; a relay with only `grant:relay` reaching the route
and succeeding with the signer as actor, refused unsigned; a re-targeted body refused; the journal names the signer; the
Cedar re-pin with a refusal case; for O1, an exponent-form float (`1e-5`, `1e21`) in a grant's arguments admitted from
Python and TypeScript, the cross-language vector carrying such cases in all three suites, a grant issued before the change
honoured or refused as the window states, and an integer outside ±(2^53 − 1) refused by name. **Not built, stated:**
M-of-N; an `oidc:` decider; a relay at an un-upgraded gateway.

#### I5 · OIDC by token exchange (D6)

*Delivered (#757, #759 and #760); closed promise by promise in §8.*

*Settled by spike S-exchange ([note](spikes/2026-11-11-s-exchange.md), 2026-11-11; evidence at tag
`spike/s-exchange-2026-11-11-r2`) and the maintainer's decisions of the same day (rev 0.11).*

**What:** RFC 8693 exchange at the IdP **by the gateway, under its own client credential**, the exchanged token
**sender-bound to the gateway's node key by DPoP** (RFC 9449), and verified at the provider.

- **The exchange** *(decided 2026-11-11)*: the gateway exchanges the user's gateway-audience token at
  `[oidc] exchange_token_endpoint` *(new)* as `exchange_client_id` *(new)*, with the client secret read from the
  environment variable `exchange_client_secret_env` names *(new; default `MYCELIUM_OIDC_EXCHANGE_SECRET`)*, for
  `audience = exchange_audience` *(new)*. It sends a DPoP proof signed with its Ed25519 node identity key (`alg:
  EdDSA`). The spike ran with a generated Ed25519 key, as the node's is: Keycloak 26.8.2 accepted the EdDSA proof and
  issued `cnf.jkt` equal to that key's RFC 7638 thumbprint.
- **The node key signs a JWS** (#757's confirm round, N2). The DPoP proof is a JWS: the node's Ed25519 key signs
  `BASE64URL(header) "." BASE64URL(payload)`, which begins `eyJ` and is printable text with no zero byte. That cannot be
  any message the node key signs for Mycelium, because every such message has one of three shapes, none of them a JWS
  signing input (#757's second confirm round):
  - **a raw `mycelium` tag first:** `DOMAIN_SEP`, `DOMAIN_SEP_ID`, `ID_MARKER_SEP`, `GRANT_DECISION_TAG`,
    revocation's `V2_DOMAIN`, `possession_message`, and the identity-proof, consensus and KV tags;
  - **a zero byte within the first eight:** the length-prefixed forms put a `u32` little-endian length before their
    tag (grants and checkpoints, `Mandate::canonical_bytes` and `RevocationCheckpoint`, signed at `http/grants.rs`;
    knowledge records and heads; cohort declarations; `MemberRemoval`; the federation descriptor, policy, call and
    catalogue), so bytes 1–3 are zero. The untagged `serde_fixint` kinds whose first field is a `NodeId` — role
    claims (`rbac.rs`), audit records and checkpoints (`audit.rs`), v1 revocation events (`revocation.rs`) — write
    it as a `u64` little-endian length of at most about 47, so bytes 1–7 are zero. `RightsHead::canonical_bytes`
    (`control/ledger.rs`) is the same shape with a `PrincipalId` first; whether the private RA companion signs it with
    a node key is not visible from this repository;
  - **`{` first:** AgentFacts' canonical JSON, which companions sign through `sign_with_identity`.

  A JWS signing input is base64url text joined by `.`: it holds no zero byte and cannot begin with `{` or with a
  `mycelium` tag, so no DPoP proof verifies as a Mycelium message, and no Mycelium signature verifies as a DPoP proof.
  **The rule this rests on:** every message signed with the node key must keep one of those three shapes; a new signed
  form is checked against them before it ships. Clients do not
  change. A gateway-audience token is never forwarded. The exchanged assertion travels in `ot` *(new)*, once per call.
- **When a node exchanges, and when it verifies** (#757's review, M4; restated by the maintainer on 2026-11-11, #760's
  review M1). **A node exchanges iff `exchange_token_endpoint` is set, and verifies iff `exchange_audience` is set**;
  whether it runs an HTTP port decides neither. With the endpoint set, a missing audience, client or secret, or an
  endpoint neither https nor loopback, is refused at start by name (`oidc_exchange_audience_unset`,
  `oidc_exchange_client_unset`, `oidc_exchange_secret_unset`, `oidc_exchange_endpoint_insecure`), identically in
  `validate()`, `preflight()` and so `mycelium doctor`. A provider with only a health port needs no secret, and a
  gateway that also provides may verify without exchanging: its OIDC users' actions toward a verifying provider are then
  refused `ot_required`. Under `gateway_caller_profile = legacy` nothing is exchanged and the settings are not demanded.
  - A gateway with an `[oidc]` table and neither setting behaves exactly as today: no exchange, no `ot`.
  - **A gateway exchanges only for an action** *(decided by the maintainer, 2026-11-11)*: the kinds a verifying
    provider requires an `ot` for (`needs_exchanged_token`, below — the protected kinds, the companions' write kinds, and
    since #759's Q1 a hosted capability's invoke). Every other call by an OIDC user is unchanged: no exchange, no `ot`.
    A non-`oidc:` principal is never exchanged for. **"Action" is read per node** (#760's review, L4): a kind one node
    lists in `protected_rpc_kinds` and another does not is exchanged for by neither or refused by one, so a protected
    kind is listed on every node that dispatches or serves it.
  - A node with `exchange_token_endpoint` (the exchange trigger, decided 2026-11-11) refuses to start, by name, when
    `exchange_audience` or `exchange_client_id` is unset, when the endpoint is neither https nor loopback, or when the
    variable `exchange_client_secret_env` names is unset or empty (`oidc_exchange_audience_unset`,
    `oidc_exchange_client_unset`, `oidc_exchange_endpoint_insecure`, `oidc_exchange_secret_unset`). **An exchanging node
    always verifies too**, since the endpoint requires `exchange_audience`, the verify trigger.
  - A provider with `exchange_audience` verifies `ot`, and needs `exchange_client_id` too: the `azp` it accepts. It
    also needs `[tls]` (`oidc_exchange_needs_tls`: the token binds to the node key that signs the envelope), and an
    `exchange_audience` other than `audience` (`oidc_exchange_audience_is_gateway_audience`) *(#759's review, L1 and Q3,
    2026-11-11)*.
  - A provider-only `[oidc]` table still fills today's required `audience`. It is read only to validate bearers at a
    gateway, so a provider-only node sets the value its gateways use. Nothing in it is new.
- **The provider's check, in order.** The verifier is `#[cfg(feature = "compliance")]`: a provider built without it
  refuses a call carrying `ot` at call time as `not_in_build`, naming `compliance` (the response error `govern.rs`
  already answers for a feature the build lacks), rather than running it unverified. The checks, the first failing one
  naming the refusal *(the order restated by #759's review, L3, 2026-11-11, and pinned by
  `the_first_failing_check_names_the_refusal`)*:
  1. **The header:** an allowed asymmetric `alg` (`none` and `HS*` are `ot_malformed`), a `typ`, if any, of an access
     token — `JWT`, which Keycloak 26.8.2 emits, or RFC 9068's `at+jwt` (`ot_wrong_type`; Q3, 2026-11-11: requiring
     `at+jwt` would refuse Keycloak's tokens), and a `kid` (`ot_malformed`).
  2. **The keys:** the issuer's JWKS from the provider's **own** `[oidc]` table (`issuer`, `jwks_uri` or discovery)
     (`ot_keys_unavailable`).
  3. **The signature.** A member's forged `ot` is refused here (`ot_signature_invalid`).
  4. `iss` the provider's issuer, absent included (`ot_wrong_issuer`).
  5. `aud` contains `exchange_audience`, as a string or in an array (`ot_wrong_audience`).
  6. `azp` equals `exchange_client_id` (`ot_wrong_client`).
  7. **Sender binding** (decided with the spike, 2026-11-11): `cnf.jkt` is present (`ot_unbound`), and equals the RFC
     7638 thumbprint of the Ed25519 key that verified **this envelope's** gateway signature (`ot_bound_to_another_key`).
     The envelope's signature is the proof of possession, made per call over the principal, `o`, `n`, the time and the
     payload's digest. A member that lifts an `ot` signs its own envelope with its own key, and is refused (#757's
     review, H1, H2).
  8. **The subject** (M2): the envelope's `p` equals `oidc:{iss}/{sub}` of the token (`ot_subject_mismatch`).
  9. **Lifetime and clocks** (M1): read against **the instant the receive boundary admits at** — the HLC's
     `decision_now_ms`, read once per received request — never the system clock (#759's review, M1, 2026-11-11), under
     the leeway of `max_clock_drift_ms`. `iat` present (`ot_without_iat`) and `exp` present (`ot_without_exp`); neither
     `iat` nor `nbf` in the future (`ot_not_yet_valid`); `exp` not passed (`ot_expired`). A token whose `exp − iat`
     exceeds `exchange_max_lifetime_secs` *(new, default 300, at most 3 600)* is refused (`ot_lifetime_too_long`).
  10. A token without `jti` is refused (`ot_without_jti`); Entra's `uti` is not read.
  11. **Replay** (M1): the token's `(iss, jti)` is admitted **once at this provider**, whichever gateway carries it,
      while it is unexpired.
- **The replay cache** (M1):
  - **Per provider**, in memory, keyed `(iss, jti)` **across gateways**, each entry held until its `exp` plus the
    leeway *(#759's review, Q2, decided 2026-11-11: the window was keyed per gateway, so one key under two node ids got
    two admissions; one map across gateways closes that, and frees a departed gateway's entries as they expire — L2)*.
    Expired entries leave in expiry order from a queue, so an admission removes only what has expired.
  - **At most 262 144 entries in all, 65 536 per gateway, and 16 384 per principal** (#757's confirm round, N1; the
    total #759's review, L2, `ot_provider_window_full`). Unlike the envelope's replay window, which evicts and keeps a floor, this one **refuses**: an entry is
    held until its `exp` plus the leeway, and a new token arriving while the provider's, its gateway's or its
    principal's share is full is refused, failing closed (`ot_provider_window_full`, `ot_window_full`,
    `ot_principal_window_full`, each counted).
  - **Three hard ceilings, each at the provider** *(restated after #759's confirm round, N1, 2026-11-11 — stated, not
    scaled)*: per gateway, 65 536 / (lifetime + drift) tokens a second; **provider-wide, 262 144 / (lifetime + drift)**;
    per principal, 16 384 / (lifetime + drift), **counted across every gateway** the principal calls through. At the
    defaults (300 s lifetime, 300 s drift) that is about **109**, **436** and **27 calls a second**; at the 3 600 s
    lifetime cap, about **17**, **67** and **4**.
  - **A cross-gateway denial, stated:** the provider-wide bound is four gateways' shares, so **four gateways at their
    share fill it**, and every other gateway's OIDC users are then refused `ot_provider_window_full` until entries
    expire — the per-gateway design did not have this. It bounds the provider's memory whatever the number of gateways,
    which the per-gateway windows did not (#759's review, L2); a total that scaled with the gateways seen would give
    that bound back. Like the per-gateway case below, the hard bound against it is the gateways' rate limits; **not
    built**.
  - **Why a per-principal bound, not eviction:** evicting by `iat` would raise a floor that refuses an honest token
    issued in the same second as an evicted one. A refusal per principal keeps one user, or one compromised account,
    from filling a gateway's share and denying that gateway's other users. **Four principals at their bound still
    fill it**, and sixteen fill the provider's; that denial of service is **not built** (the gateway's rate limits are the hard bound).
  - **After a restart the cache is empty.** A token presented before the restart can be presented once more after it,
    while unexpired, **only in an envelope signed by the bound gateway's key**: the sender binding holds across the
    restart. That leaves the gateway-as-attacker case below.
- **Keys before the first fetch** *(decided by the maintainer, 2026-11-11)*. The provider fetches the issuer's JWKS at
  `start()` and refreshes it in the background, through **the gateway's own verifier and its cache**
  (`OidcVerifier::keys_now`, a non-waiting read of the same plan; no second fetcher — one `Arc<OidcVerifier>` per
  node, `TaskCtx::oidc_verifier`, set at `start()` and reused by the gateway, #759's review, M2). Off a tokio runtime a
  verify starts no fetch and refuses with the keys it holds (L4). A key the issuer rotated in is
  picked up by a refresh started on an **unknown `kid`**, single-flight and at most once per 30 s cooldown, as well as
  by the 1 h TTL refresh on use. Keys more than 24 h past their last successful fetch are not used (R4's ceiling). A
  token carrying `ot` while no usable key is held, or naming a `kid` the held keys lack, is refused
  **`ot_keys_unavailable`**, retriable, and never admitted.
- **The refusal names** *(PR 1, 2026-11-11)*, in the check's order:
  - `ot_unsigned` (no `so`), `ot_signature_malformed` (a `so` that is not a 64-byte signature; #759's review, L3),
    `bad_signature` (`so` does not verify), and `ot_unverifiable` (on a mesh without `[tls]`, no key binds);
  - `ot_malformed`, `ot_wrong_type`;
  - `ot_keys_unavailable`;
  - `ot_signature_invalid`;
  - `ot_wrong_issuer`, **`ot_wrong_audience`** (a gateway-audience token forwarded rather than exchanged; the name
    agreed 2026-11-11), `ot_wrong_client`;
  - `ot_unbound`, `ot_bound_to_another_key`, `ot_subject_mismatch`;
  - `ot_without_iat`, `ot_without_exp`, `ot_not_yet_valid`, `ot_expired`, `ot_lifetime_too_long`, `ot_without_jti`;
  - at the receive boundary, `ot_replayed`, `ot_provider_window_full`, `ot_window_full`, `ot_principal_window_full`;
  - `ot_required`, and `not_in_build`.
- **An `oidc:` principal's action needs an `ot`** (M2). At a provider that verifies (`exchange_audience` set), an
  envelope whose `p` is `oidc:…` is refused without one (`ot_required`) when its kind is (#757's confirm round, N4):
  - a kind `is_protected_kind` names: `mcp.invoke`, `skill.invoke`, `llm.invoke` (`BUILTIN_PROTECTED_RPC_KINDS`), and
    each kind in the operator's `protected_rpc_kinds`;
  - a companion kind `companion_kind_scope` gives a `:write` scope: every `blackboard.*`, `tuple.*` and `wiki.*` kind
    except the read operations — `read`, `depth` and `snapshot` on a board, `depth` and `wal_replay` on a tuple space,
    `access` on a wiki — an unknown verb included, as that table treats it;
  - a hosted capability's invoke, the `cap.invoke/{namespace}/{name}` family (`mycelium_wasm_host::cap_invoke_kind`),
    *decided by the maintainer on 2026-11-11 (#759's Q1): it runs code*. The artifact kinds (`artifact.fetch`,
    `artifact.fetch_range`, `artifact.size`) and `reason.blob.fetch` are not actions.

  Every other kind is not an action here, and needs no `ot`. A provider that does not verify behaves as today.
- **The scopes** (M2) come from the envelope's `s`, as today: the gateway's mapping of the user's groups through its
  `group_scopes`. The `ot` establishes **who** the user is, not what they may do. The provider does not re-derive scopes
  from the token.
- **The gateway as attacker** (M3). A gateway holding the client secret receives users' gateway-audience tokens on
  every request. With them it can obtain an `ot` for any user who calls through it, at will, bound to its own key,
  until that user's token expires.
  - The binding stops a **member** acting as the user. It does not stop the **gateway** the user called through.
  - `azp` names the client, which every gateway of the fleet may share, not a node or a call.
  - A compromised gateway acts as every user who calls through it, as a compromised gateway does today.
- **The envelope cap stays at `MAX_ENVELOPE_BYTES` (8 KiB under a `u16` prefix)** *(decided 2026-11-11)*.
  - The spike measured an envelope with a presented grant, a `cs` and Keycloak's 1 309 B DPoP-bound token at **2 945 B**,
    5 247 B under the cap. With `so` (below) it is about 3 041 B.
  - The cap holds a token of up to **6.4 KiB** beside a grant and `cs`, about **6.3 KiB** with `so`.
  - Past it, the producer's existing refusal answers: `GatewayDispatchError::ContextTooLarge`,
    `caller_context_too_large`, counted in `mycelium_gateway_caller_refusals_total`.
- **Signed with the envelope** (#757's confirm round, N3). When `ot` is present the gateway **adds** a signature,
  `so` *(new)*, under the domain tag `mycelium:gateway-caller-ot:v1\n`, over the envelope's id `n`, its target `o` and
  the `ot`'s SHA-256. A relay cannot swap one user's token into another's envelope. `sn`, the existing signature, is
  unchanged, so a provider that predates I5 still verifies the envelope and ignores `ot` and `so`.
  - `so` adds about 96 B (64 B of signature in base64, and its field). The spike's DPoP-bound envelope is then about
    **3 041 B**, and the cap holds a token of up to about **6 460 B (6.3 KiB)** beside a grant, a `cs` and `so`.
- `doctor` reports `id.oidc_exchange` *(new)* — and, apart, `id.oidc_exchanged_token`, the verify half (#760's review,
  M1, 2026-11-11).

**Depends on:** I1.

**Exit:**
- an OIDC user's call verified at the provider;
- the same exchanged token presented twice refused, by its `jti` (the spike's reading of "a replay refused");
- **a token lifted into another node's envelope refused `ot_bound_to_another_key`**, and a token without `cnf`
  refused `ot_unbound`;
- a token whose subject is not the envelope's principal refused;
- a token whose `azp` is not the gateway's client refused;
- a gateway-audience token refused by name;
- a provider without `compliance` refusing `ot` as `not_in_build`;
- an oversized envelope refused `caller_context_too_large`;
- a member's forged `ot` refused by the JWKS;
- the exchange's settings refused by name at start when unset, and an existing `[oidc]` gateway without
  `exchange_audience` unchanged;
- an `oidc:` action without an `ot` refused at a verifying provider.

**Not built, stated:**
- an IdP without exchange (the client certificate is the path);
- a decision signed by an assertion;
- a token bound to its **call**: the spike found no supported mechanism, and sender binding is what is built;
- the exchanging gateway reusing its own bound token in several envelopes until `exp` (refused at each provider by
  `jti`, once per provider);
- the gateway as attacker (M3);
- the mTLS route (RFC 8705), shown viable and not chosen;
- an IdP other than Keycloak, and Entra's `uti`;
- the provider deriving scopes from the token.

### Wave 1b — three spikes, then the rows they settle (D8)

**Also in this MINOR (rev 0.19, 2026-11-12):** three items of the critique plan
([`external-critique-2026-11-12.md`](external-critique-2026-11-12.md), its D11, decided 2026-11-12) ship with wave 1b:
**CR2's first PR** (the grant use marker on a node-local durable record, with its signed release), **CR13's
counter** (an inbound entry stamped beyond the drift bound, counted and still applied) and **CR12**
(`#[non_exhaustive]` on `GossipConfig`, in the release where I7 already breaks an exhaustive literal). They are
rows of that plan, built and closed there; they are listed here because they share the release.

A spike is one branch, at most two days, read-only on `main`, whose report is a dated note in `docs/plans/spikes/`
*(new directory)* quoting what ran, what it measured and what it could not do. Its row is written afterwards from that
note and goes through the standing review as any row does. No spike ships. The table below also holds **S-exchange**, a spike for wave 1a's row I5, added on the maintainer's instruction of 2026-11-11.

| Spike | Question only code can answer | Done when |
|---|---|---|
| **S-cancel** | A `call:` mandate minted at admission reaches the provider before its checkpoint gossips. Carry the first checkpoint **inside the envelope** beside the mandate, through `assess` and `admit_after` to `begin`; measure the added bytes and the admission latency against today's grant path; show a revoked term read `Refused`; and two bounds the row must state: a term revoked between the gateway's framing and the provider's `admit_after` carries a checkpoint that predates the revocation, so the provider registers the work and stops it only when the revoking checkpoint arrives — the cancel's effect is gossip latency plus the drain bound; and `drain_bound` is `Unbounded` for the unenforced and unconfirmable classes ([`authority.rs`](../../src/mandate/authority.rs)), where a cancel writes `Refused` and stops nothing — the cancel receipt names the drain class it hit, or answers `DeliveryUnknown`. | a call registered with `begin` without a KV round-trip, or the bounded wait's cost measured; the memory-reclamation hook shown on 10⁵ calls |
| **S-succeed** | A node on `cert_pem` (secure profile, no CA key) takes a certificate issued under a successor CA **without a restart**: a reload path through `activate`, a two-root `RootCertStore`, `verify_member_cert` across the window. | the handshake succeeds under the new root on a live node, or the spike records that a restart is required and why |
| **S-exchange** *(wave 1a, added 2026-11-11)* | Can a per-call value be bound into a token Keycloak exchanges (RFC 8693), and failing that, can the token be **bound to the exchanging gateway** (DPoP, RFC 8705 mTLS) on a supported release; the exchanged token's size against the 8 KiB envelope cap. | a token carrying the binding on a pinned image, or the route shown not viable; the envelope measured with a grant and a `cs` — **done** ([note](spikes/2026-11-11-s-exchange.md)): no per-call binding in a supported configuration; DPoP and mTLS sender binding both viable on 26.8.2 with default features; 2 945 B |
| **S-presence** | `dev` signs with a Secure Enclave P-256 key from a **team-signed bundle**, verified by one P-256-aware verifier; the negative probe (`interactionNotAllowed` fails), `kSecAttrTokenIDSecureEnclave`, `biometryCurrentSet`, a fresh context per approval; and whether the release pipeline can produce such a bundle at all. | a signature produced only after the prompt and verified; the pipeline question answered yes or no; if no, I7 falls back to `tty` everywhere, graded — **done** ([note](spikes/2026-11-07-s-presence.md); the maintainer's run of 2026-11-09): a signature after a Touch ID prompt, verified; the pipeline answer no; the key reached from an ad-hoc binary through a CryptoKit blob, not the keychain |

#### I4 · Cancellation under a `call:`-scoped mandate — *written from S-cancel ([note](spikes/2026-11-07-s-cancel.md), 2026-11-07; evidence at tag `spike/s-cancel-2026-11-07-r2`) — **buildable: N1–N5 resolved and D-1–D-6 decided, 2026-11-12**; **built in PRs 1a–4 and §9 O10's fix; closed 2026-12-10 on evidence with §9 O11's two PRs: exit 14 met over a durable gateway under the default `sync_mode` and under `flush`***

*Note (rev 0.19, 2026-11-12):* the collector this row builds must also collect the **signed use markers and signed
releases** that CR2's first PR writes under `grant/…/used/` ([critique plan](external-critique-2026-11-12.md), CR2),
under the same retention floor (D-5), and CR2 states how its node-local use record is retained and collected, under
the same floor. Whichever of the two lands second states it in its PR.

Decided (D2): scope prefix; holder = the gateway; second mandate slot; `Refused` on revoke; `is_entitled`'s `call:`
arm (*superseded by D-6: no `is_entitled` arm; a `call:` mandate's issuer is its holder and the envelope's
gateway*); incremental feeder; in-memory reclamation with a lock-order row; a cancel-forward RPC kind *(new)*; A2A
`tasks/cancel` revokes before it removes (`handle_tasks_cancel` is sync — the revocation is spawned, stated); MCP
`notifications/cancelled` *(new handler)* with a bounded id → term table; retention `max_drain_secs` *(new)* + the sweep
ceiling for `call:`, `grant_retention_secs` *(new, default 7 days)* for `grant/`; a `cancellable` key is **refused by
name by a 2.38 reader** (`RuleDecl` and `MandateDecl` deny unknown keys, `deprecations.md` §58–§65) and read as a plain
allowance by a ≤ 2.37 one, so it is declared only on an upgraded fleet.

**Decided 2026-11-12 (D-1–D-6, the maintainer, from the N1–N5 resolutions below).** Each item is the decision only.
How it is built is under *Engineering defaults* below.
- **D-1. A `call:` mandate is a cancellation handle, not authority a rule can require.** It never meets a rule's
  `requires_mandate` (`src/agent/action_evaluator.rs:2144–2155`). Otherwise a gateway could mint a mandate for itself
  and meet any rule that requires one. It travels in its own envelope slot, never in `ActionEnvelope.mandate`.
- **D-2. A rule declared `cancellable` requires an established `call:` mandate at the provider.** Without one, the
  call is refused (-32031). Stripping slot 2 cannot make a cancellable call run uncancellable. **And a call whose
  `call:` term is already revoked is refused under any rule** *(widened by the maintainer's decision of 2026-11-13)*:
  the gateway cancelled it before it ran. **The limit:** under a rule that is not cancellable that is best effort —
  a relay that strips `cm` makes the same call run.
- **D-3. Slot 2 is assessed at one point, at the provider's `admit_after`, immediately before `begin`.** No second
  assessment can disagree with a first. What remains is the interval from that read to `begin`, and a revocation
  landing there is caught by the sweep (bound 1).
- **D-4. No durable window table.** The KV is the restart record. A provider that crashes before the revoking checkpoint
  reaches its WAL stops a re-presented call within bound 1, once the revocation is re-delivered. This is stated, not
  closed. **For the gateway it no longer holds** (2026-12-27, #1207): a gateway under `[persistence]` keeps the calls it issued in a
  journal of its own, `calls/issued.journal`, and cancels them after a restart. The provider still keeps no window table.
- **D-5. A retention floor for both key families.** A record is never collected while its mandate could still be
  presented: for `call:`, until `valid_until_ms` + 2·skew + `max_drain_secs`; for `grant/`, until `valid_until_ms` +
  2·skew. The floor holds whatever retention is configured, and `validate()` refuses a `grant_retention_secs` below the
  longest grant window.
- **D-6. A `call:` mandate is self-issued by the gateway that sends it.** Its issuer is its holder, which is the
  envelope's gateway. Minting is turned on by a gateway setting.

**Decided 2026-11-12, at the build (the maintainer, on the build's questions Q1 and Q2).**
- **Q1. `StopRecord` is unchanged.** N4's *"a stop record naming the grant / the term"* is met by an accessor
  returning a new `#[non_exhaustive]` type that pairs the record with `{ scope, term }`. Built in the build's PR 1a:
  `ExecutionAuthority::named_stop_records` and `NamedStop`.
- **Q2. The cancel receipt** is a `CancelReceipt { term, class | DeliveryUnknown }` from the cancel-forward's reply or
  its timeout, exposed through a library call and a `/stats` counter. The A2A answer carries only what is known when
  it answers. A receipt on the A2A or MCP wire is **not built** in I4. *(Recorded here at the decision; built in the
  build's third PR.)*

**Decided 2026-11-12, on #775's review (the maintainer, H1).** The record is `call/{gateway}/{term}/checkpoint`, which
any fleet member can write (Layer I detects, it does not prevent).
- **A copy read from the KV that fails verification is treated as absent, not refused.** The call then stands on the
  checkpoint carried in its envelope. Refusing would let any member deny a call by writing at its key.
- **With detectors, built in PR 1a.** Each is counted and in `GET /stats`:
  - `call_checkpoints_refused`: a copy that does not parse, names another gateway or scope than its key, or is not
    signed by that gateway — **whatever its sequence** (a forged copy at or below the held sequence is verified, not
    skipped as old);
  - `call_checkpoints_stale`: a copy the gateway did sign whose sequence is below the newest this node holds — the
    first checkpoint written back over the revoking one;
  - `call_checkpoints_missing`: no value at a key this node has read a verified copy from — a tombstone.
- **What the detectors do not see, stated.** A replay is counted `stale` only at a node that already holds the revocation. A provider the replay reaches before the revocation counts nothing and keeps running the call: one admitting later, one restarted, or one already running the call. A tombstone is counted `missing` wherever a verified copy had been read.
  In the third case — the common one — the provider read the first checkpoint at admission, the replayed first
  checkpoint carries a later stamp than the gateway's revocation, last-writer-wins drops the revocation, and all the
  provider sees is bytes it has already verified. Nothing is kept across a restart (D-4), so a restarted provider
  compares with nothing. The cancel is then denied at that provider for the rest of the mandate's window, at most
  `GRANT_TTL_CAP_SECS` (3 600 s; 300 s at the default).
- **The cancel-forward RPC (PR 3) is the primary cancel path. The KV checkpoint is the fallback**, and the record a
  restarted or later-admitting provider reads. The cancel-forward does not go through the KV, so a member that
  rewrites the key does not stop it.
- **In PR 2, the issuing gateway re-asserts its checkpoint when it sees a value at its own key that it did not
  write.** Neither that nor the cancel-forward is built in PR 1a.

**Engineering defaults (this row's, not maintainer decisions; the maintainer may change any of them).**
- **The minted window, `call_mandate_ttl_secs`** *(new)*.
  - The default is 300 s, the call's own timeout (`SERVED_RPC_TTL_MS`, `src/agent/http/mesh.rs:12`).
  - `validate()` refuses a value above `GRANT_TTL_CAP_SECS` = 3600 s. That constant is *new*: it names the literal cap
    a grant's TTL already has (`ttl_secs.unwrap_or(300).min(3_600)`, `src/agent/http/grants.rs:397`).
  - `valid_until_ms` = the mint's `decision_now_ms()` + the TTL.
  - **It bounds an uncancellable run in a partition.** Where the revoking checkpoint cannot arrive, or the drain is
    `Unbounded`, the work runs to this window and no further (bound 1, exit 13).
- **Minting: `gateway_mint_call_mandates`** *(new, default `false`)*. A gateway mints a `call:` mandate only when it is
  set (D-6, exit 3).
- **The mint's order.**
  1. The gateway's preflight decides first. A refused call mints nothing and spends no fsync, so minting before the
     preflight would save nothing.
  2. The mint then happens inside framing (`frame_envelope_at`, `src/agent/gateway_caller.rs`). The term is `c{n}`,
     from the envelope's id `n` (the gateway's HLC), drawn before the envelope is serialised. The mint signs the
     mandate, its first checkpoint and the possession proof, and inserts the gateway's window.
  3. The first checkpoint and the window record are written durably (`write_record_durable`).
  4. Only then is the envelope sent.
- **The wire shape: `PresentedCallMandate`** *(new type)* in the envelope's `cm`. It holds `{ grant, possession,
  checkpoint }`, with the checkpoint required and its signature base64.
  - `PresentedMandate` and its six literals outside the library are untouched.
  - The SDKs never produce `cm`, so their types do not change.
- **Two records per call, under `call/{gateway segment}/{term}/`.** Both are written durably by the issuer at the mint:
  - `checkpoint`: the `SignedRevocationCheckpoint`, as a grant's is;
  - `window`: `CallWindow { v: 1, scope, term, valid_until_ms }`, signed by the issuer's node key under the domain tag
    `mycelium:call-window:v1\n`.

  Any node computes D-5's floor from `window` (H1): `RevocationCheckpoint` carries no window
  (`src/mandate/authority.rs:130–141`). A collector that finds no `window` record, or one that does not verify, keeps
  the pair until the checkpoint's `issued_at_ms` + `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs`. A record verifies only when its signature is under the node key of the principal its key's
  `{gateway segment}` names (the segment inverted as `grant_holder_segment`, `gateway_authority.rs:191`) and its body's
  `scope` and `term` equal the key's; the checkpoint whose `issued_at_ms` the fallback reads is bound the same way, and
  the signed message's encoding is pinned in a golden. So a record another member writes at that key does not verify,
  and a forged record can only delay collection, never hasten it.
- **The rule's `cancellable` reaches `admit_after` on the decision** (D-2).
  - `Decision` (`src/agent/action_evaluator.rs:400`, `#[non_exhaustive]`) gains `cancellable: bool`, `false` from
    every constructor. The reference evaluator sets it from the matched allowance's `cancellable` key.
  - It travels through `Preflight::Proceed { cancellable }` (`src/agent/http/authz.rs:652`) into `AdmittedCall`.
  - **A foreign evaluator returns `false` until it maps the key** (§6 item 5). Under it, no rule is cancellable and
    D-2's requirement is not applied.
  - The refusal is `authority_not_established` (-32031), detail `call_mandate_not_established`, with
    `Execution::None` on the record, through #735's path.
- **`validate()` refuses `requires_mandate = "call:*"`** by name, since a `call:` mandate never meets it (D-1).
  `validate()` also refuses a `grant_retention_secs` below `GRANT_TTL_CAP_SECS` (D-5).
- **Revoked-set memory is counted, not avoided.** Each admitted scope holds at most one revoked-set entry until its
  window ends. The memory bound is therefore admitted calls × (checkpoint + revoked-set entry + window), as S5
  measured it (about 675 B per call), and exit 9 asserts it.
- **The cancel doors' authority.**
  - **MCP `notifications/cancelled`:** the id → term table is keyed by `(principal, MCP session id or request id)`, so
    a cancel from another principal finds nothing. That miss is refused and counted.
  - **The cancel-forward RPC kind:** a protected kind (`is_protected_kind`). A provider accepts it only from the term's
    issuing gateway, where the frame's verified sender is `established_by`.
  - **A2A `tasks/cancel`:** keeps its task-owner check.
- **The MCP table is a papaya map**, so it adds no lock and needs no lock-order row.
  - It holds at most 65 536 entries, and a full table refuses a new entry and counts it.
  - Eviction is by age past `call_mandate_ttl_secs`, read through `hlc.decision_now_ms()`.
  - Its `compute` closures are retry-safe.

- **The build's defaults (2026-11-12, accepted by the coordinator as engineering defaults, not the maintainer's
  decisions).**
  - **`max_drain_secs` defaults to 300 s** (Q3).
  - **The MCP table's session component** (Q4) is the `Mcp-Session-Id` header if the client sent one, else empty. The
    `/mcp` door keeps no session of its own. A colliding `(principal, session, id)` is not registered and is counted;
    its call runs and stops only at its window. This is a residual, stated with its counter when the door is built.
  - **Mint only for a protected kind** (Q5), whatever the gateway's own decision says about `cancellable`: the
    provider's rule decides. `validate()` refuses `gateway_mint_call_mandates` under `gateway_caller_profile = legacy`
    by name, since a legacy call has no envelope to carry `cm`.
  - **No SDK acknowledgement route** (Q6). The SDK-served path is always unconfirmed. **Not built.**
  - **The term is `c{n}` of the envelope that carries it, and the provider requires it** (Q9's answer, below).
  - **The 10⁵ soak** (Q10) is an `#[ignore]`d test run once and dated on `what-is-proven.md`. A 10³ version runs in CI.
- **The authority's own defaults (the build's PR 1a).**
  - **The scope is `call:{term}`, and the term is one short key segment.** One scope per call, so a call's key
    (`call/{gateway segment}/{term}/…`) and its scope are each found from the other. The term is not empty, at most
    `CALL_TERM_MAX_BYTES` = 64 bytes, and holds no `/`. A mandate with any other scope or term is not established.
  - **What the mandate binds.** It enumerates the one operation of its call, `mandate_operation(operation, resource)`,
    and no other. Its possession proof is over `possession_request(operation, resource, digest)` with the RFC 8785
    digest. The gateway's mint must therefore derive the operation, resource and arguments exactly as the provider's
    `derive` does (`src/agent/provider_enforcement.rs`).
  - **A provider refuses a window longer than `GRANT_TTL_CAP_SECS`** (`OutOfWindow`). It holds a `call:` scope's
    records until the window ends, so a longer window from a faulty or hostile member gateway would be memory held
    that long.
  - **The windows a provider holds are capped: `MAX_CALL_WINDOWS` = 262 144 in all, and
    `MAX_CALL_WINDOWS_PER_GATEWAY` = 65 536 for one issuing gateway.** A `call:` mandate that would be one more is
    not established and is counted (`call_windows_refused`). Under a cancellable rule the call is therefore refused,
    not run uncancellable. With the term capped, a held scope is under 1 KiB, so the cap is under 256 MiB. At the
    default 300 s window the per-gateway cap is about 218 calls a second, sustained, from one gateway to one
    provider. **Four gateways at their share fill the node's table, and a cancellable call from any other gateway is
    then refused there until windows expire. At the 3 600 s cap a share is held by about 18 calls a second.** The
    gateway is counted by the canonical name of its node (`node:{NodeId}`; an alias spelling is not established),
    so one node is one gateway. The caps are constants; making them settings is **not built**.
  - **Reclaim is in holds of at most `RECLAIM_PER_HOLD` = 1 024 windows, repeated in one sweep until nothing expired
    is left.** The cap bounds a hold, not how fast a node forgets. *(#775's H2: one hold per sweep was a ceiling of
    205 to 10 240 windows a second.)*
  - **`offer_checkpoint` keeps a `call:` checkpoint only for a held window**, checked under the same hold as the
    offer, and answers `CheckpointOffer::NotHeld` *(new variant)* otherwise. This is the spike's "the feeder skips",
    moved to the one place every offer passes.
  - **The feeder takes the written keys from a bounded queue** (exit 16's second alternative; 4 096 keys), filled
    where the KV's prefix watch sees each write. For each key it asks whether this node holds that call's window and
    reads the key only if it does, yielding every 64 keys. When the queue overflows it re-reads the windows it holds
    instead, 256 per hold of row 43. Its work follows the writes that concern this node. *(#775's M1: reading every
    held window on every fleet-wide write was linear in the windows held.)*
  - **No entitlement table entitles a `call:` scope**, named or not: `EntitlementTable::is_entitled` answers `false`
    for one, so `GrantVerifier::check` — capability backing (`src/mandate/protected.rs`), an agent's own wait — never
    finds a `call:` mandate `Valid` (#775's L7).
  - **`call:` work is stopped at its mandate's `valid_until_ms`** by the sweep, whatever `not_after_ms` it was
    registered with (#775's L5).
  - **N2's case 1 is refused, not cancelled.** A revocation written between the window's insert and the local read is
    seen by that read, so the call is refused `Revoked` and nothing is registered. The row's wording, *"cancelled
    within one sweep"*, holds for case 2.

**Decided 2026-11-12, on the three differences the build put to the maintainer.**
- **Exit 7: the cancel-forward gets its own refusal name.** The kind stays off `is_protected_kind` — a protected
  kind runs the provider's `check()` (`ae_decide`) and `needs_exchanged_token`, neither of which a gateway's cancel
  should (#766's M5). It is blocked at the raw routes by its own list, and a cancel-forward from a node that is not
  the term's issuing gateway is refused `cancel_not_from_issuer`. Exit 7's text is changed to that name, by this
  decision; it read `protected_kind`. Built in PR 3.
- **A member's own unframed call: not built, stated.** I4's cancellation covers calls that come through a gateway.
  N3's resolution said the holder is `node:{via}`, *"or `node:{sender}` on an unframed member's call"*; `cm` is an
  envelope field and an unframed call has no envelope, so nothing carries a `call:` mandate on one. Such a call
  cannot be cancelled under I4 ([ledger](../operations/what-is-proven.md#unframed-member-call-not-cancellable)).
- **Exit 12's "sweep ceiling" is the 5 s clamp on the sweep interval** (`sweep_interval_ms`). The exit's text is
  unchanged; this is its reading.

**Q9, answered in PR 1b (2026-11-13): a `call:` mandate fits only the envelope it was minted for.** `cm` is outside
the envelope's signature, which covers the principal, `via`, the scopes, the time, the id and the payload's digest
(`src/agent/gateway_caller.rs`, `attest`).
- **The swap worked.** A `call:` mandate's possession proof binds the operation, the resource and the arguments,
  not the call. So a relaying member could put another valid `cm` of the same gateway, minted for an identical call,
  into an envelope; the provider would register the work under the other call's term, and the gateway's cancel of
  the right term would miss it. The test is
  `a_call_mandate_lifted_from_another_envelope_of_the_same_gateway_is_not_established`; with the check taken out it
  fails: the lifted `cm` is established and the call runs.
- **The fix (engineering, PR 1b): the provider requires the mandate's term to be `c{n}` of the envelope that
  carries it.** `n` is inside the envelope's signature and is what the mint already derives the term from, so
  nothing is added to the wire and no signed bytes change. The alternative, a further gateway signature over `cm`
  (as `so` covers `ot`), would add an envelope field and a signature per call.
- **What it changes** (accepted by the maintainer, 2026-11-13; exits 5 and 9 reworded). A `call:` term reaches a
  provider only in its own envelope. The earlier default, *"the term need not be `c{n}`"*, is withdrawn.

**From the spike** ([S-cancel's note](spikes/2026-11-07-s-cancel.md), 2026-11-07). The evidence is the tag
`spike/s-cancel-2026-11-07-r2` (never merged), and the leak's reproduction is at `spike/s-cancel-leak-2026-11-07`. Its
numbers supersede the first version's, which #731's review corrected.

**Establishment.** The admitting gateway carries the mandate's **first revocation checkpoint inside the envelope,
beside the mandate**, as `PresentedMandate` carries a grant and its proof.
- Once the mandate has verified (issued, entitled, current, possessed), the provider offers the carried checkpoint and
  its own KV copy of the call's checkpoint. It offers them only for the mandate's own authority and scope.
- A provider that has never seen the checkpoint then establishes the mandate, and `admit_after` registers the work with
  `begin`. There is no network round trip and no wait (note S1, S7). There is one **local** read: the provider's own
  KV copy of the call's checkpoint (`local_call_checkpoint`, a `kv_get` and a parse), done outside the S2 measurement.

**The bounded wait is rejected.** One hop is fast on loopback, 0.43 ms at p50 and 0.48 ms at p95 (n = 100, note S6′).
The reason for rejecting it is that **under a partition it has no bound**.

**Without either, the outcome depends on the rule.** Where a rule admits the call without a mandate, the call is not
registered, and a cancel cannot stop it: the uncarried call ran to completion (note S7). Where a rule requires a
mandate, the `Unknown` binding is refused (`src/agent/action_evaluator.rs:2144–2155`). That was the spike's
reading. The row replaces it with D-1 and D-2: a `call:` mandate never meets `requires_mandate`, and it is a cancellable rule
that refuses a call without one.

**What it costs.**
- **On the wire:** +360 B on the presented mandate (612 → 972 B) against the 8 192 B envelope cap. The checkpoint's
  signature serialises as a JSON array; base64 would bring it to about 180 B. The full envelope was not measured.
- **At the provider:** the same `assess` cost as today's grant path. Carried: 114.6 / 113.8 / 136.4 µs mean / p50 /
  p99. Grant path: 116.1 / 115.0 / 138.8 µs. That is release, 20 000 calls interleaved, three repetitions'
  means within 1.5 µs of each other (their p99s spread 136.4–143.9 µs) (note S2). What the 1.2–1.5 µs gap consists of is **not measured**. The local KV read above is outside both
  figures.
- **At the gateway:** three signatures per call (the mandate, its first checkpoint, the possession proof), 38.7 µs mean.
  The durable write of each call's first checkpoint (exit 11) **is not measured**. It adds an fsync per admission, where
  today a grant's checkpoint is written once, at issue. Exit 11 measures it.

**The two bounds the row states.**
1. **A term revoked between the gateway's framing and the provider's `admit_after`** is admitted and registered,
   because its carried checkpoint predates the revocation. It stops when the revoking checkpoint arrives. A
   revocation already in the provider's KV when `admit_after` runs is read there and refuses the call (N1, N2,
   resolved below): the spike's code ran such a call unregistered, and skipped a revocation written between its KV read
   and its window's insert.
   - The cancel's effect is **the gossip latency + the sweep interval (*F* / 20, clamped to 100 ms–5 s) + the class's
     `drain_bound`**.
   - Measured on loopback, n = 20: **41.7 ms p50, 43.4 ms p95** from the revoking write to the call ending, with *F* =
     2 s (a 100 ms sweep) and a handler that stops at once (note S7).
   - A carried stale checkpoint cannot un-revoke (note S3).
   - **The bound holds only while the revoking checkpoint can arrive.** Under a partition, or for a class with an
     `Unbounded` drain, only the mandate's window caps the work.
2. **`drain_bound` is `Unbounded`** for a class whose resource cannot confirm a stop, and for an unenforced
   `max_duration` (`src/mandate/authority.rs`; note S4). There, a cancel writes `Refused` and stops nothing the
   resource confirms. The cancel's receipt names the drain class it hit, or answers `DeliveryUnknown`.

**Reclamation, as the spike now builds it.**
- **What is kept:** a `call:` scope's checkpoints and revoked set are kept **until its mandate's window ends, not until
  its work ends**, so a revoked call re-presented inside its window stays refused.
- **What may be held:** only **scopes this node admitted**. The background feeder skips a `call:` checkpoint for any
  other scope. The spike's first version let the feeder offer every fleet-wide `call:` checkpoint and reclaimed only
  its own scopes. That leaked every other call for good: 2 000 fleet checkpoints were held and never reclaimed. With
  the feeder skipping, they are not held at all (note H2).
- **Why this option:** it keeps a node's memory proportional to the calls it admitted. Tombstoning forgotten scopes
  would grow without bound. Keying reclaim on the checkpoint's own window would need a format change, and would still
  hold every fleet call until it expired.
- **The race survives it:** a node that admits a call after its revocation was written reads its own KV copy at
  admission. The window is inserted before that read, inside the same hold of row 43 (N2), so the race of bound 1 closes
  for any revocation already written.
- **A second mandate on one scope** with a later window moves the scope's expiry to the later end, so the scope is
  never reclaimed while that mandate still runs (note S7′).
- **How it is reclaimed:** from an expiry queue, at most **1 024 scopes per sweep**. On 10⁵ windows, an idle sweep holds
  row 43 for under 2 µs and the worst reclaiming sweep for 571 µs; 98 sweeps drain 10⁵ in 51.0 ms in total, through `sweep()` (note S5,
  S6). The first version scanned every window on every sweep and held row 43 for 130 ms.

**Three findings the row handles.**
- **`PresentedMandate` is public**, so a new field breaks an exhaustive literal. There are six outside the library at
  `e8e58b2e`: `tests/gateway_mandate_external.rs`, the examples `authority_drain`, `confined_fleet_node` and
  `composed_commit`, and two in `mycelium-effects/tests/composed.rs`.
  - **Decided (engineering, #766's review M4):** the checkpoint travels in a new `PresentedCallMandate` in `cm`, so
    `PresentedMandate` keeps its shape and none of the six literals changes.
  - The SDKs carry `PresentedMandate` as JSON (`mycelium-ts/src/a2a.ts:10`, `mycelium-py/src/mycelium/a2a.py`) and
    never produce `cm`, so their types do not change.
- **Every offered checkpoint opens a revoked-set entry for its scope**, even one that revokes nothing: one per call, not
  per revoked call. **Decided (engineering, M4):** the entry is counted in the memory bound (*Engineering defaults*,
  exit 9), not avoided.
- **The revoking checkpoint travelled under the grant key family by a plain KV write.** The row gives `call:` its own
  key family and feeder, and writes the first and the revoking checkpoint **durably** (`write_record_durable`), as a
  grant's checkpoint is.

**Not built by the spike, the row's work.**
- the gateway minting the `call:` mandate at admission, with the second mandate slot;
- the holder as the gateway behind a client's call;
- D-6's issuer rule for `call:` (the spike entitled any `node:` issuer fleet-wide, which the row must not);
- the cancel receipt;
- the cancel-forward RPC kind;
- A2A `tasks/cancel`;
- MCP `notifications/cancelled` and its id → term table;
- `max_drain_secs` and `grant_retention_secs`;
- the `cancellable` key;
- the window table across a restart: **not built, by decision** (D-4). The KV re-read at admission
  replaces it (N5).

**Residuals, stated (#766's review M2).** Two providers run a call uncancellable, whatever the gateway mints:
- **A provider without provider enforcement** never assesses slot 2. Its `check()` calls `admit_after(ctx, &principal,
  None)` (`src/agent/provider_enforcement.rs:262–263`), and nothing is registered.
- **An un-upgraded provider** parks `cm` in the envelope's `x`, as it does any unknown field, and never reads it.

Neither refuses the call. The gateway cannot tell either case from a provider that admitted the call and has not been
cancelled. A `cancellable` rule is enforced only where the provider enforces and is upgraded (§5).

**Rev 0.5's exit list.** The row said *"the exit list of rev 0.5 then stands, with the soak"*. That list is not in the
repository: the plan entered the tree at rev 0.6 (#715, one commit), and a `git log --all -S` search confirms it is not
in #715's thread. The exit below is written from D2 and the note. **The soak is stated here for the first time**, for
the review to confirm.

**N1–N5, resolved (2026-11-12).** These were the round-2 review's questions, and every one is now settled. Each
resolution names the place it is built and the test that shows it, seen failing first. The citations are at `main`
`d974fc76` (v2.40.0). They were found with `git grep -n "admit_after\|authority.begin\|mandate_established\|established_at_preflight\|feed_grant_checkpoint\|is_entitled\|RevocationView::started_at\|grant_scope\|kv_delete_held\|MAX_ENVELOPE_BYTES"`
over `src/` and `mycelium-core/src/`, and from the spike's diff, `git diff 6a64e8bc spike/s-cancel-2026-11-07-r2 -- src/`.

- **N1: a revocation between the preflight and `admit_after`.**
  - **The grant half was fixed by #735** (`85cea86b`, its review rounds `18473186` and `7c158d9a`). Rev 0.10 said
    *"`main` has the same shape for grants today"*, and that is no longer true:
    - `Preflight::Proceed` carries `mandate_established` (`src/agent/http/authz.rs:652`, set at `:1544`), and it
      becomes `AdmittedCall.established_at_preflight` (`src/agent/provider_enforcement.rs:332`, set at `:295`).
    - When the re-assessment no longer finds the mandate established, `admit_after` (`:353–410`) refuses the call
      `authority_not_established` (-32031), detail `mandate_lapsed_before_run`, and records `Execution::None`.
    - The test is `a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call`
      (`src/agent/http/grant_tests.rs:465`), held at the `test_hooks::PAUSE` hook (`provider_enforcement.rs:302–322`).
  - **The `call:` half is resolved by D-3.** Slot 2 is assessed once, in `admit_after`, immediately before `begin`, so
    it has no second assessment that could disagree with a first.
    - A cancellable call whose `call:` mandate is not established there is refused through #735's path (D-2).
    - A revocation landing after that read is the sweep's to catch (bound 1).
  - **Test:** the `PAUSE` test for a `call:` call. It is framed, held at `before_admit_after`, the revoking checkpoint is
    written, and it is resumed.
    - Expected: -32031 `call_mandate_not_established`, the tool not run, and `Execution::None` on the record. The same
      holds with both slots present, under a rule that requires the grant.
    - Seen failing first: with the refusal taken out, the call runs unregistered, which is the spike's shape.
- **N2: the window before the KV read.**
  - **Confirmed at the spike tag.** `admit_after` read `local_call_checkpoint` (a `kv_get`) before `assess_with_local`
    inserted the window (`keep_call_window`).
    - The feeder offers a `call:` checkpoint only for a scope with a window (`admits_call_scope`). It is woken by a
      coalescing `watch::Receiver<u64>` (`mycelium-core/src/kv_handle.rs:425`) and rescans on each wake
      (`src/agent/mod.rs:2020–2032`).
    - So a revocation written between the read and the insert was never offered.
  - **Resolution:** `ExecutionAuthority::assess_call(…, read_local)` in `src/agent/gateway_authority.rs` takes row 43
    **once**. Under that one hold it does five things in order:
    1. it verifies the mandate: its signature, D-6's issuer rule, N3's holder and its possession;
    2. it inserts the window;
    3. it calls `read_local`, which is `ops::kv_get`, a papaya read with no lock (`mycelium-core/src/ops.rs:210`);
    4. it offers the carried checkpoint and the local copy;
    5. it judges.
  - **Why that closes the race:**
    - A write applied before the read is seen by the read.
    - A write applied after it wakes the feeder after the window exists, because the feeder's `admits_call_scope` takes
      row 43 too.
    - The window is inserted only once the mandate has verified, so an unverified mandate plants nothing.
    - At the gateway, the mint inserts its own window before the first checkpoint's durable write.
  - **No new lock.** Row 43's entry gains *one KV read under the hold* when the build lands.
  - **A constraint on exit 16:** an incremental feeder may not rely on the coalescing watch to carry keys. On each wake
    it reads the checkpoint key of each held window, or it takes keys from a channel that falls back to a rescan when it
    lags.
  - **Test:** a hook inside `assess_call`, between the window's insert and `read_local`, writes the revoking checkpoint
    at that point. A second case writes it just after the read, with the feeder running.
    - Expected: in both cases the work is cancelled within one sweep, and a re-presentation reads `Refused(Revoked)`.
    - Seen failing first, in the spike's order: the work runs to completion, and `view_sizes` holds the scope with
      nothing revoked.
- **N3: the holder.**
  - **Confirmed.** `check()` keeps `(c.principal, c.scopes, c.mandate, c.resource)` (`provider_enforcement.rs:258–261`)
    and drops `GatewayCaller.via` (`src/agent/gateway_caller.rs:214`, checked equal to the frame's sender).
    - `principal` goes to `admit_after` (`:263`, `:299`), then to `reassess_arguments` (`:372`).
    - `assess_digests` refuses `m.holder != caller` (`src/agent/gateway_authority.rs:705`).
  - **Resolution: the slot decides the holder rule.**
    - Slot 2 is a new envelope field, `cm`: a `PresentedMandate` with its checkpoint. It is read into
      `GatewayCaller.call_mandate`, an additive field, since the struct is `#[non_exhaustive]`.
    - In `assess_call` the holder must be `node:{via}`, or `node:{sender}` on an unframed member's call, and
      `established_by` must equal it (D-6).
    - `assess_digests` reads a `call:` scope in slot 1 as `Unknown("a call: mandate is not a caller's")`. A client
      replaying a gateway's `call:` mandate as its own gains nothing.
    - A `call:` possession proof is accepted over the RFC 8785 digest only: the kind is new, so it needs no I3 window.
  - **Tests:**
    - (a) A minted `call:` mandate in slot 2 is `Established` and registered.
    - (b) The same mandate in an envelope from another gateway is `Unknown`.
    - (c) The same mandate in slot 1 through its own gateway is `Unknown`.
    - (d) An `established_by` other than the holder is `Unknown`.
    - Seen failing first: on the spike, which compared the holder with the caller in one slot.
- **N4: both slots registered.**
  - **Confirmed.** These are all single today:
    - `AuthorizedWork.mandate` is one `Option<Mandate>` (`src/mandate/authority.rs:422–430`). It is public and not
      `#[non_exhaustive]`.
    - `Admission.work` is one `Option<WorkGuard>` (`provider_enforcement.rs:64–76`), and `run` selects on one guard
      (`:80–92`).
  - **Resolution: two `begin`s.**
    - `Admission` gains `call_work: Option<WorkGuard>`, and `run` selects on the handler and on both guards.
    - The sweep's grant arm (`gateway_authority.rs:459`) becomes `m.is_grant() || m.is_call()`.
    - Each slot that is `Established` is registered, and under a cancellable rule slot 2 must be (D-2).
    - When the handler future drops, both guards drop. Only a cancelled guard writes a stop record, so the record names
      the mandate whose lapse stopped the work.
    - The public API is unchanged and no lock is added. Row 48 is taken twice, flat, and its entry says so when the
      build lands.
    - `running_count` counts registrations, so a call under both slots counts 2. Exits 1 and 14 assert that.
    - **The other serve paths (#766's review H3)** read only `Admission::work()` today:
      - **`RpcRequest::authority_lapsed()`** (`src/agent/rpc.rs:66–77`), the cancel signal for in-process serve
        loops such as `skill.invoke`. It awaits **either** guard, and stays pending only when neither exists.
      - **The SDK-served call** (`gw_rpc_serve`, `src/agent/http/mesh.rs:279`). Today its admission is parked
        (`park`, `provider_enforcement.rs:154`, lock-order row 46) only when a cohort budget is attached, and is
        otherwise dropped at stream time, deregistering its work. The row parks an admission holding either guard
        whether or not a budget is attached, still under row 46 and with no new lock.
      - **On a parked call's cancel**, the stream sends the SDK a `cancel` event naming the request, and the requester
        is answered `cancelled: the call's authority lapsed while it ran`. A later `rpc/respond` for it is discarded.
      - **What runs in the SDK process is outside the provider's confirmed stop.** The stop record says so, and the
        drain class for that path is `Unbounded` unless the SDK acknowledges the event.
  - **Test:** a call under a client grant and a `call:` mandate is run twice.
    - Revoking the grant stops it within bound 1, with a stop record naming the grant.
    - Cancelling the `call:` term stops it, with a stop record naming the term.
    - Seen failing first: with one registration, the unregistered mandate's revocation stops nothing.
- **N5: the restart, and retention.**
  - **Nothing collects these records today.** `grant_retention_secs` and `max_drain_secs` do not exist, and no code
    tombstones `grant/`. *"Kept at least until"* therefore holds trivially until a collector is built. The work is the
    collector and its floor (D-5).
  - **A premise the row had not named: the start rule.**
    - `mark_started` makes the view `RevocationView::started_at` (`gateway_authority.rs:505–507`).
    - Only `grant:` is exempt from `IssuedBeforeStart` (`src/mandate/authority.rs:281–287`).
    - A revocation still counts after a restart, because the revoked set is extended before that check (`:271`).
    - But a non-revoked `call:` checkpoint issued before the restart would never become the view's newest, and its call
      would read `Unknown`.
    - **The exemption extends to `call:`**, for a grant's reason: the standing reads no freshness, and the window bounds
      its life.
  - **Resolution:**
    - The window table is not persisted (D-4). N2's read re-creates the window at the next admission, and running work
      does not survive a restart.
    - `call:` gets its own owned key family, `call/{gateway segment}/{term}/checkpoint`, protected at the KV routes. That
      check is at the routes, not a Layer-I guard.
    - The term is derived from the envelope's HLC id. It is not an RNG draw, so it needs no new `sim_seam` row.
    - The first and the revoking checkpoint are written with `write_record_durable` (`src/agent/http/grants.rs:909`).
    - **The collector** runs on `sim_seam::sleep_ms` beside the `authority/sweep` loop (`src/agent/mod.rs:2005–2014`),
      reading `hlc.decision_now_ms()`.
      - Past D-5's floor, the issuing gateway tombstones its own keys (`kv_delete`). The floor is read from the
        `call/…/window` record, and without a verified record it falls back to the cap-based floor (*Engineering
        defaults*).
      - Any other node collects with `kv_delete_held` at the stamp it observed (`mycelium-core/src/ops.rs:522`, K2's
        residue precedent), so a departed issuer's records are still collected.
      - A record resurrected after the tombstone's GC (`propagation_window_secs`) is harmless: past its window the
        mandate is refused `OutOfWindow`, whatever its checkpoint says.
  - **Tests:**
    - (a) Revoke, flush the WAL, restart WAL-only with no snapshot, and re-present inside the window:
      `Refused(Revoked)`.
    - (b) The same with a non-revoked checkpoint issued before the restart: `Established`. Seen failing first: under
      the `grant:`-only exemption it is `Unknown`.
    - (c) Under the sim clock, a `call:` key is present at the floor − ε and tombstoned at + ε. This holds at the issuer
      and, with the issuer stopped, at a non-issuer.
    - (d) The same pair for `grant_retention_secs`.

**I7 (the developer's identity) does not interact.** A consent key signs grant decisions (`consent:{issuer}/{name}`),
never a `call:` mandate or its checkpoints, and I4 adds nothing to the decision route.

**A dependency on I2 (CA succession)**, tracked as §9 **O8** until I2's row revision recorded it on I2's side. Closed
(rev 0.18): I2's exit 4 states both halves. A provider does not narrow while a gateway is unanchored, unless the
operator accepts that gateway (the maintainer's decision, 2026-11-12).
- **The constraint.** A `call:` mandate and its checkpoints are verified against the gateway's node key
  (`gateway_member_keys`). Once the providers narrow to the successor root, a cancel signed by a gateway still anchored
  only under the old CA cannot be verified. The work then runs to its window: open, but bounded by the window.
- **What I2 states, in its exit 4** (rev 0.18):
  - every gateway is anchored under the successor before any provider narrows. This is enforced, and the operator's
    audited acceptance of a named gateway is the one exception;
  - a succession window is longer than `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs`, so every `call:` window is
    shorter.
- **I2's re-judging** of cached judgments drops the `call:` checkpoints held from an old-root signer. The sweep stops
  work only on `Revoked` or past the window, never on `Unknown`, so this re-judging stops nothing by itself.

**Wave 1a's released behaviour.**
- **I3 grants:** slot 1 is unchanged, except that a `call:` mandate in it reads `Unknown`. D-5's floor keeps a `grant/` record, and so
  the grant's use marker, as long as the grant is inside its window.
- **I5 `ot`:** the `call:` holder is the gateway's node key, the key the exchanged token is DPoP-bound to. The envelope
  cap stays at 8 KiB (`gateway_caller.rs:175`), and an OIDC call carries:
  - `ot` with its DPoP proof;
  - the client's grant with `cs`/`cn`;
  - the `call:` mandate with its checkpoint.

  That whole envelope has never been measured, and a producer past the cap returns `None`, so the call fails (exit 18).
  The checkpoint's signature is carried as base64.

**Exit.** Each item is a test or a run. Every D2 decision has an item or is marked *not built*.
1. **Establishment.** A `call:` mandate minted at the gateway's admission is established at a provider that holds no
   checkpoint for it, and the work is registered (`running_count`, which counts registrations: N4). The same call with
   the checkpoint, or the whole of slot 2, stripped is not registered under a rule that is not cancellable. Under a
   cancellable rule it is refused -32031 `call_mandate_not_established` (D-2). Seen failing first:
   before the row, the stripped form is the only form.
2. **The holder and the second slot** (N3, D-1). A client's call carries the `call:` mandate in slot 2 (`cm`), beside
   the client's own grant in slot 1, and both are assessed: slot 1 against the client principal, slot 2 against
   `node:{via}`. A `call:` mandate from another gateway's envelope is `Unknown`, and so is one in slot 1. A `call:`
   mandate alone does not meet a rule's `requires_mandate`, and its binding is not in `ActionEnvelope.mandate`.
3. **Entitlement, negatively** (D-6). A `call:` mandate is established only when its `established_by` and its `holder`
   are both `node:{via}` of the envelope carrying it, and only a gateway with minting turned on mints one. A `call:`
   mandate signed by another member node is not established, with `entitle_grants_from_fleet` on.
4. **A cancel stops admitted work within bound 1.** Revoking at the gateway ends a running cancellable call at the
   provider within gossip + *F* / 20 + the class's `drain_bound`, asserted against the configured *F*. The stop record
   is in `stop_records`. Bound 1 is counted from the moment the gateway's cancel path starts (`cancel_call`'s entry, or
   `cancel_at_door`'s), not from when a caller's task was spawned; that wait is the caller's scheduling, measured apart
   (2026-12-03, the mints test, #883; whether a gateway saturated by its own work answers for it is #868, open). The
   soak's start point, the revoking checkpoint's `issued_at_ms` (set inside `begin_revoke`), is the equivalent one.
5. **The race** (bound 1; N1, N2):
   - A call framed before the revocation and admitted before the revocation reaches the provider is stopped when the
     revoking checkpoint arrives.
   - One whose revocation is already in the provider's KV at `admit_after` is refused there.
   - A revocation written between the window's insert and the KV read, or just after the read, is offered and stops the
     work within one sweep.
   - **A cancelled call cannot be made to run by presenting it again** *(reworded by the maintainer's decision of
     2026-11-13; it read "re-presenting the call afterwards is refused `Revoked`")*. Three mechanisms, in sequence:
     - while the provider stays up, the envelope's id is admitted once (the replay window), and a replay is
       **dropped unanswered**: the re-presenter sees a timeout, not a refusal;
     - after a provider restart inside the envelope's 300 s (`CALLER_CONTEXT_MAX_AGE_MS`; the window is in memory),
       the envelope is admitted again and its term reads `Revoked` from the KV record — the door's `Revoked`, and
       exit 11's case;
     - after that, the envelope is `Stale`.
     - A `call:` mandate fits only its own envelope (Q9), so the same `cm` in any other envelope is not
       established. A gateway's **retry is a new envelope and a new term**, which is not revoked: a cancel is per
       dispatch.
     - A restarted gateway whose clock stepped back could reuse an envelope id inside a mandate's window; a swap
       would then also need an identical call.
6. **Refused before the handler** (D-3). A revoked term reads `Refused(Revoked)` at `admit_after`, the one point slot
   2 is assessed. The handler does not run, and the record says `Execution::None`. Rev 0.10 said *"at the gateway's
   preflight and at the provider"*. Slot 2 is no longer assessed at the preflight.
7. **The cancel doors revoke.** A2A `tasks/cancel` revokes the call's term **before** it removes the task (the
   revocation spawned, since `handle_tasks_cancel` is sync, and stated). MCP `notifications/cancelled` revokes through
   a bounded id → term table, where a full table refuses a new entry and is counted. The cancel-forward RPC kind reaches
   the provider. Each is shown stopping a running call.
   - **A different principal's cancel is refused at each door.**
     - At MCP, another principal's `notifications/cancelled` for the same id finds nothing and is counted.
     - At A2A, `tasks/cancel` by a principal that does not own the task is refused.
     - A cancel-forward from a node other than the term's issuing gateway is refused `cancel_not_from_issuer`
       (changed by the maintainer's decision of 2026-11-12; the agreed text read `protected_kind`).
     - In each case the call keeps running.
8. **The unbounded classes** (bound 2): a cancel of work whose class is `Unbounded` answers with a receipt naming that
   class, or `DeliveryUnknown`, never a stop it cannot confirm.
9. **Reclamation with the feeder running.** A node that admitted none of 10³ calls whose `call:` checkpoints are in its
   KV holds none of them (view sizes zero). A node that admitted them returns to zero one sweep past the last window,
   and stays at zero when the feeder is woken again. A revoked call's term stays refused at the authority inside
   its window, however it is presented *(reworded 2026-11-13 with exit 5: at the door a re-presentation is a
   replay, a restart's `Revoked`, or stale)*.
   While the 10³ are held, the memory per admitted call is within the counted bound (checkpoint + revoked-set entry +
   window, about 675 B per call in S5). *(Amended by the maintainer's decision of 2026-11-20, on #816: **the memory per
   held scope is counted and bounded — measured at 1 377 B per held scope in the provider's view**, at the 64-byte term
   cap, about 345 MiB at `MAX_CALL_WINDOWS`; beside it, a call's two KV records about 1 780 B at each node and the
   gateway's issued entry about 331 B ([ledger](../operations/what-is-proven.md#call-window-memory)). 675 B was the
   spike's figure, in one configuration.)*
10. **The sweep's hold.** No sweep reclaims more than its per-sweep cap. Row 43's entry in
    [`lock-order.md`](../wiki/dev/concurrency/lock-order.md) states the `call:` windows it now holds, the one KV read
    `assess_call` makes under the hold (N2), and the hold bound, from a measurement on the shipped code. Row 48's entry
    states that a call under both slots takes it twice, flat (N4). D2's *"a lock-order row"* is met by those entries: the
    windows live inside `AuthorityState`, so no new lock is added.
11. **Durability** (N5, D-4).
    - The first and the revoking checkpoint are on disk (`write_record_durable`) before the call is admitted or the
      cancel acknowledged, and the fsync's added admission latency is measured.
    - After a WAL-only restart, a revoked `call:` re-presented inside its window is refused.
    - A non-revoked `call:` whose checkpoint was issued before the restart is established, because `call:` is exempt
      from the start rule as `grant:` is (`src/mandate/authority.rs:281–287`).
    - No window table is persisted.
12. **Retention.**
    - `max_drain_secs` caps how long a cancelled `call:`'s records are kept past its stop, and the sweep ceiling applies
      to `call:` work. *(The sweep ceiling is the 5 s clamp on the sweep interval: the maintainer's reading,
      2026-11-12. The text is unchanged.)*
    - `grant_retention_secs` (default 7 days) collects `grant/` records past it.
    - Neither collects below D-5's floor: `valid_until_ms` + 2·skew (+ `max_drain_secs` for `call:`). `validate()`
      refuses a `grant_retention_secs` below `GRANT_TTL_CAP_SECS`.
    - A non-issuer reads `valid_until_ms` from the `call/…/window` record. With the record absent or forged, it keeps
      the pair until the cap-based floor (H1).
    - The issuer collects with `kv_delete`, and any other node with `kv_delete_held`.
    - A test for each shows the records gone after the setting, and kept before it. One case runs with the issuer
      stopped.
13. **The issuer down.** With the admitting gateway stopped, a running `call:`'s work ends at its mandate's window,
    `call_mandate_ttl_secs` after the mint. The sweep ends it past `not_after_ms`, and the term then reads expired. The
    test runs at the default (300 s, under the sim clock) and at a configured value. `validate()` refuses a value above
    `GRANT_TTL_CAP_SECS`.
14. **The soak.** 10⁵ cancellable calls over a two-node fleet, half of them cancelled while running.
    - Every cancelled call ends inside bound 1, and `running_count` is asserted as registrations (two per call under
      both slots).
    - No call ends without a stop record or its own completion.
    - Both nodes' views return to zero after the last window.
15. **Compatibility.**
    - `PresentedMandate` and its six literals are unchanged. `PresentedCallMandate` is new, and `Decision.cancellable`
      is additive (`#[non_exhaustive]`).
    - Neither SDK changes type: neither produces `cm`.
    - `validate()` refuses `requires_mandate = "call:*"` by name.
    - The upgrade facts in §5 each have a `deprecations.md` entry.
    - A 2.38 reader refuses a `cancellable` key by name.
    - The ≤ 2.37 reader, which reads a `cancellable` key as a plain allowance, is **not built as a test**: no 2.37
      binary runs in CI. The upgrade note says to declare it only on an upgraded fleet.
16. **The incremental feeder.** The `call:` feeder offers only the checkpoint whose key was written, not a rescan of
    the key family. Its cost per write is measured independent of how many `call:` checkpoints the KV holds (10², 10⁴).
    Today's grant feeder rescans `grant/` on every write (`feed_grant_checkpoints`), and the spike kept that shape. The
    wake is a coalescing watch (`mycelium-core/src/kv_handle.rs:425`), so the feeder does not take the written key from
    it. It reads each held window's key, or it falls back to a rescan when a keyed channel lags (N2).
17. **The serve paths stop** (H3). Cancelling the `call:` term:
    - stops a `skill.invoke` in-process serve loop racing `RpcRequest::authority_lapsed()`;
    - stops an SDK-served call. The requester is answered within bound 1, the SDK stream carries the `cancel` event,
      and a late `rpc/respond` is discarded.

    Each runs with and without a cohort budget. Seen failing first: with `authority_lapsed()` reading `work()` only,
    and with the admission parked only under a budget.
18. **The measurement.** S-cancel's figures are re-run on I4's shipped code and dated on
    [`what-is-proven.md`](../operations/what-is-proven.md) (§6.4). That covers the provider's `assess`, the gateway's
    mint with its durable write, the bytes, and bound 1 with its n. The bytes include the **worst-case envelope**:
    `ot` with its DPoP proof, a client grant with `cs`/`cn`, and the `call:` mandate with its base64 checkpoint, against
    the 8 KiB cap (`gateway_caller.rs:175`). A producer past the cap is shown refusing by name. The spike's row there
    is replaced by the shipped one. *(Amended by the maintainer's decision of 2026-11-20, on #816, after a check of
    I5's design: **no DPoP proof travels in the envelope, by design.** The exchange's DPoP proof goes to the IdP; the
    exchanged token is DPoP-bound to the gateway's node key (`cnf.jkt`), and the proof of possession at the provider is
    the envelope's own gateway signature, made per call by that key — S-exchange's note, [§ The provider's
    check](spikes/2026-11-11-s-exchange.md#the-providers-check): *"No DPoP proof travels to the provider"*; the
    verifier requires `cnf.jkt` to be the thumbprint of the key that signed this envelope
    (`src/agent/exchanged_token.rs`, its step 7, *sender binding*). The worst-case envelope is therefore `ot` under the
    gateway's `so`, a client grant with `cs`/`cn`, the resource claim and the `call:` mandate with its base64
    checkpoint.)*

**The build (opened 2026-11-12).** Four PRs, the first cut in two (1a, 1b) as agreed should it pass about 1 500
changed lines. Each is opened after the one before it merges. The row closes, promise by promise, in the fourth.

| PR | What it builds | Exits |
|---|---|---|
| 1a · the authority | the `call:` scope and `check_call_mandate` (D-6); `PresentedCallMandate`; `ExecutionAuthority::assess_call` under one hold of row 43; the windows, their caps, their reclamation and the feeder; the KV copy verified at read, with its detectors (H1); the start-rule exemption; `MandateRefusal::Revoked`; a `call:` mandate in slot 1 `Unknown`; `NamedStop` (Q1); the `call/` family owned at the raw KV routes | the authority's half of 1, 2, 3, 5, 6 and 11; 9; 10; 16 |
| 1b · the provider's admission | `cm` in the envelope and `GatewayCaller.call_mandate`; `Decision.cancellable`, the rule's key, `validate()`; `admit_after` under both guards; `run` and `authority_lapsed()` | the rest of 1, 2, 5 and 6; N1's and N4's tests at a live call; 15's types; 17's in-process half |
| 2 · the gateway | the settings; the mint in framing; the `call/` family's writes, with its `window` record; the revoke; the gateway re-asserting its checkpoint when it sees a value at its key that it did not write (H1); the collector, which also collects CR2's signed markers and releases | 3's positive half, 4, 11's durable writes and WAL restart, 12, 13, 18's cap refusal |
| 3 · the cancel doors | the cancel-forward kind — the primary cancel path, which does not go through the KV (H1), off `is_protected_kind`, refusing a wrong sender `cancel_not_from_issuer` — A2A `tasks/cancel`, MCP `notifications/cancelled`; the parked admission (H3) and the SDK stream's `cancel`; `CancelReceipt` (Q2). **Split in two at the build (2026-11-16), as 1a/1b were; stated in §8:** **3a** the cancel-forward, `CancelReceipt` and the two cancel doors; **3b** the stop at the bridged MCP loop and the SDK serve stream (H3), which waits on the maintainer's decision put by 3a (§8) | 3a: 7, 8; 3b: 17's SDK half |
| 4 · evidence | the soak; the figures on `what-is-proven.md`; this row closed. **Built 2026-11-20, short of the last:** the soak passes over a gateway with no `[persistence]` and fails over one with it (§9 O10), so exit 14 is open and the row is not closed. **After §9 O10's fix (2026-11-21):** the soak passes over a durable gateway under the default `sync_mode` and still fails under `flush` (§9 O11), so the row stays open. **After §9 O11's PR 2 (2026-12-10):** it passes under `flush` too; the row is closed | 18; 14 |

**Delivered by PR 1a (the authority).** Each promise beside what delivers it; the tests are in
`src/agent/gateway_authority.rs` (`call_tests`) and `src/agent/call_mandate_tests.rs`.
- *Exit 1, "established at a provider that holds no checkpoint for it, and the work is registered"*:
  `a_call_mandate_is_established_from_its_carried_checkpoint_and_registered`. The stripped forms and the -32031
  refusal are the admission's: **not built** here (PR 1b).
- *Exit 2, "one in slot 1 [is `Unknown`]"*: `a_call_mandate_in_the_first_slot_is_not_a_callers`. Both slots assessed
  for one call, and the binding's absence from `ActionEnvelope.mandate`: **not built** here (PR 1b).
- *Exit 3, "established only when its `established_by` and its `holder` are both `node:{via}` … signed by another
  member node is not established, with `entitle_grants_from_fleet` on"*:
  `a_call_mandate_counts_only_from_the_gateway_that_issued_and_holds_it`. *"Only a gateway with minting turned on
  mints one"*: **not built** here (PR 2).
- *Exit 5*: the revocation already in the KV, the one that arrives after admission, and re-presentation, in
  `a_revoked_term_is_refused_and_running_work_is_stopped_when_the_revocation_arrives`; the two writes during
  admission (N2), with the feeder and the sweep running, in
  `a_revocation_written_during_admission_is_read_or_fed_never_missed`.
- *Exit 6, "`Refused(Revoked)` at … the one point slot 2 is assessed"*: the same first test, at `assess_call`. The
  handler not running and `Execution::None`: **not built** here (PR 1b).
- *Exit 9*: `a_call_scope_is_held_for_its_window_and_only_where_it_was_admitted` and, with the feeder running and
  2 500 calls (more than two holds' worth), `a_node_holds_only_the_calls_it_admitted_and_only_for_their_windows`.
  What a node holds is asserted as counts — one checkpoint, one revoked-set entry and one window per admitted call —
  and bounded by the caps (`the_windows_held_are_capped_and_a_term_is_one_short_segment`). *"The memory per admitted
  call is within the counted bound … about 675 B per call in S5"*: **not built.** S5's 675 B is one configuration
  (short scopes, one gateway). No test here measures memory, and exit 18's "bytes" are wire bytes. It is to be
  measured in PR 4 under **exit 14, the soak**, as resident memory per held window on both nodes, at the 64-byte
  term cap, and dated on `what-is-proven.md`.
- *Exit 10*: `a_hold_reclaims_at_most_its_cap_and_a_sweep_reclaims_everything_expired` (one hold, one cap; one sweep,
  everything expired; a sustained 2 500 a round). Row 43's entry states the `call:` windows, the one KV read under
  the hold, every function that takes it, and the hold measured at the caps by `row_43s_hold_is_measured_at_the_caps`
  (release). Row 48's *"twice, flat"* is asserted at the authority
  (`a_call_under_both_slots_is_registered_twice_and_each_record_names_its_mandate`) and its entry updated; the call
  that takes it twice is PR 1b's.
- *Exit 11, "a non-revoked `call:` whose checkpoint was issued before the restart is established"* and *"no window
  table is persisted"*: `a_call_minted_before_a_restart_is_established_after_it_and_a_revoked_one_refused`, at the
  view. The durable writes, the fsync's latency and the WAL-only restart: **not built** here (PR 2).
- *Exit 16*: `the_call_feeder_reads_only_the_key_that_changed_and_only_for_a_window_it_holds`, at 10² and 10⁴ other
  checkpoints written: no read; one read for the one key of this node's that changed; and the overflow fallback, one
  read per held window, once. The cost is **counted where the KV is read** (a test counter in the read itself, not a
  number the feeder returns), not timed.
- *The 2026-11-12 rule on KV records, and the maintainer's H1* — the one record this PR reads from the KV,
  `call/{gateway}/{term}/checkpoint`:
  `a_forged_misplaced_replayed_or_tombstoned_copy_of_a_calls_checkpoint_does_not_move_the_reader`. It writes each
  copy as another member would — forged at a new sequence, forged at the held sequence, misplaced, unparsed, a
  tombstone, the genuine first checkpoint over the revoking one — and shows the reader unmoved and each counter
  moved. Its last two steps pin what the detectors do not see: a first read after the replay is established,
  uncounted, and a provider already running the call keeps running it, uncounted.
- *#775's L2, L5 and L7*: `a_call_mandate_enumerates_one_operation_ends_at_its_window_and_is_entitled_by_no_table`.
- *One node is one gateway* (#775's confirm round): `a_gateway_is_the_canonical_name_of_its_node`.
- *N4, "a stop record naming the grant / the term"* (Q1): the both-slots test above, through `named_stop_records`.
- *N5 and §5, "protected at the KV routes … `403 protected_key`"*: `"call/"` in `OWNED_KV_PREFIXES`
  (`src/agent/http/authz.rs`), asserted at `POST /gateway/kv` in
  `issuing_is_an_action_the_evaluator_decides_and_the_namespace_is_route_owned`'s raw-route step
  (`src/agent/http/grant_tests.rs`); the four raw doors share the one check (`refuse_protected_key`). It came early
  because `every_namespace_in_the_table_is_classified_for_the_raw_kv_routes` refuses a table row without a
  decision.

**Delivered by PR 1b (the provider's admission).** The tests are in `src/agent/call_admission_tests.rs` unless
named otherwise; each runs through the node's real serve loops, the envelope framed with the node's key and a
test-only mint (the gateway's is PR 2).
- *Exit 1, "the same call with the checkpoint, or the whole of slot 2, stripped is not registered under a rule that
  is not cancellable. Under a cancellable rule it is refused -32031 `call_mandate_not_established`"*, and the work
  registered: `a_cancellable_call_runs_only_registered_under_its_call_mandate_and_a_cancel_stops_it`. It also shows
  the first half of exit 4 — the gateway's cancel ends the running call within the sweep's bound, with its stop
  record — written here by the test, not by a gateway: the revoke and its durable write are **not built** (PR 2).
- *Exit 2, "both are assessed: slot 1 against the client principal, slot 2 against `node:{via}` … A `call:` mandate
  alone does not meet a rule's `requires_mandate`, and its binding is not in `ActionEnvelope.mandate`"*, and N4's
  test: `a_call_under_a_grant_and_a_call_mandate_is_registered_under_both_and_either_stops_it` (`running_count` 2;
  each stop record names its mandate). The binding never enters the envelope the evaluator sees: `cm` is read in
  `admit_after` only (`assess_call_slot`, `src/agent/provider_enforcement.rs`). *"From another gateway's envelope"*
  at the door is the verified `via`, in its canonical spelling:
  `a_call_mandate_lifted_from_another_envelope_of_the_same_gateway_is_not_established` (its alias step).
- *Exits 5 and 6, N1 (D-3), "refused there … the handler does not run, and the record says `Execution::None` … the
  same holds with both slots present, under a rule that requires the grant"*:
  `a_call_cancelled_between_the_preflight_and_the_registration_is_refused`, held at the `PAUSE` hook.
- *Exit 15*: `Decision.cancellable` (`requiring_call_mandate` for an adapter), `Rule::cancellable`, the unit file's
  `cancellable` key, and `validate()` refusing `requires_mandate = "call:…"` by name:
  `a_cancellable_allowances_permit_says_so_and_no_constructor_does` (`src/agent/action_evaluator.rs`) and
  `a_cancellable_rule_and_a_rule_that_would_require_a_call_mandate` (`src/capability_config.rs`). *"A 2.38 reader
  refuses a `cancellable` key by name"* is the existing unknown-key refusal; no older binary is run.
- *Exit 17, "stops a `skill.invoke` in-process serve loop racing `RpcRequest::authority_lapsed()`"*:
  `a_cancel_reaches_an_in_process_serve_loop_through_authority_lapsed`. *"With and without a cohort budget"* and the
  SDK-served half: **not built** here (PR 3).
- *Every door that carries no `call:` mandate* (the gateway's `/mcp`, a member's own call, an unframed call):
  `a_cancellable_rule_refuses_a_call_from_every_door_that_carries_no_call_mandate`. Until a gateway mints (PR 2), a
  cancellable rule therefore refuses every call at an enforcing provider — stated in §104.
- **Not built here, stated:** the bridged MCP loop and the SDK serve stream reach the same `check` and so the same
  refusal, but neither stops a cancelled call — the bridged call's work is registered and its forward not raced, and
  an SDK-served admission is only parked, under a cohort budget, with nothing awaiting its lapse (H3, PR 3). The
  built-in `llm.invoke` door did not reach `check` at all when PR 1b merged (F1, below); it does since F1's fix.
  `/a2a` and the companions' kinds reach the provider through the same `check`; they are not run end to end here.

**Decided 2026-11-13 (the maintainer, on the three points PR 1b raised).**
1. **Re-presentation: accepted, and exits 5 and 9 are reworded** (above). The property — a cancelled call cannot be
   made to run by presenting it again — holds by three mechanisms in sequence: the replay window while the provider
   is up, `Revoked` from the KV record after a provider restart inside the envelope's 300 s, `Stale` after that. A
   replay is dropped unanswered (a timeout, not a refusal). A gateway's retry is a new envelope and a new term, so a
   cancel is per dispatch. A restarted gateway whose clock stepped back could reuse an id.
2. **A revoked term refuses the call under any rule** (D-2 is widened to say so). The limit: under a rule that is
   not cancellable, a relay that strips `cm` makes the same call run.
3. **One refusal detail, `call_mandate_not_established`, with a stable `data.cause` beside `data.found`.** A caller,
   and PR 3's `CancelReceipt`, read `data.cause`, never the sentence. The causes: `revoked` (final: the gateway
   cancelled the call), `no_envelope`, `no_call_mandate`, `unsigned_envelope`, `no_authority`, `malformed`,
   `no_envelope_id`, `other_envelope`, `refused`, `not_verified`. The counter
   `mycelium_provider_call_mandate_refusals_total` is labelled by cause, so a cancellation is not counted with a
   misconfiguration. No second detail name.

**From #781's review, in PR 1b.**
- **F1, built in its own PR (2026-11-13): the built-in `llm.invoke` provider calls the provider check.** When PR 1b
  merged, `handle_llm_invoke` (`src/agent/llm.rs`) verified the caller context and went to the backend, so at an
  enforcing provider no rule on `llm.invoke` — cancellable or not — was applied at that door; #781 pinned the gap
  with a test and wrote it *not built*. Each promise of the fix, next to what delivers it
  ([ledger](../operations/what-is-proven.md#llm-door-checked-at-provider); `deprecations.md` §105; tests in
  `src/agent/llm_door_tests.rs` unless named otherwise, each seen failing first):
  - *"calls `provider_enforcement::check` after `verify_received` and before anything touches a backend or the
    skill registry"*: the check is the first thing after the caller context, ahead of the parse, the registry
    lookup, the egress gate and the template read. `a_rule_on_llm_invoke_is_applied_at_the_built_in_provider` (a
    prohibited skill and one with no rule are refused, the backend's own counter at 0; a permitted one runs; the
    provider's journal holds each decision).
  - *"Fail closed: with enforcement on and no evaluator, the door refuses (`no_evaluator`), as `rpc_rx` does"*: the
    pin test turned round, `the_built_in_llm_provider_fails_closed_with_no_evaluator_like_every_other_door`
    (`src/lib_tests.rs`), and `an_enforcing_llm_provider_with_no_evaluator_refuses`.
  - *"With enforcement off, behaviour is unchanged"*: `with_enforcement_off_llm_invoke_is_unchanged` — the
    prohibited skill answers, the reply has its three fields and no other, `parse_error` is still the door's, and
    the provider's journal is empty.
  - *"a cancellable rule with no `call:` mandate refuses with the backend not called"*:
    `a_cancellable_rule_refuses_llm_invoke_without_a_call_mandate` (`no_call_mandate`, nothing registered, the
    journal's `execution: none`); with an honest `cm` the call is admitted and registered
    (`a_cancellable_llm_invoke_runs_under_its_call_mandate_and_a_cancel_stops_it`).
  - *"a revoked term refuses under any rule"*: `a_revoked_call_term_refuses_llm_invoke_under_any_rule` (the
    cancellable rule and the plain one, at the `PAUSE` hook).
  - *"the admission is held across the backend call and raced against `lapsed()` … a lapse mid-call stops it"*,
    under each registration: `a_mandate_that_lapses_stops_a_running_llm_invoke` (the caller's mandate, revoked
    while the backend runs) and `a_cancellable_llm_invoke_runs_under_its_call_mandate_and_a_cancel_stops_it` (the
    gateway's cancel). In both the backend's future is dropped (began 1, ended 0), the caller is answered
    `cancelled`, and the stop record names the term. **Not stopped, stated:** a model endpoint that has begun
    (dropping `OpenAiBackend`'s future abandons the request and closes the connection; the model may finish and
    bill), and a task a custom `LlmBackend` spawned for itself. The gateway's `/gateway/llm/stream` buffers the
    whole reply over one RPC (v1), so there is no partial stream to cut.
  - *"an `llm.invoke` row [in] the C7 bypass matrix if a feature line can build it; otherwise its own test under
    `tls`+`llm`"*: **not in the matrix** — it runs on CI's strict `compliance,a2a` lib line, a prompt skill needs
    `llm`, and none of the four lib lines builds `compliance` with `llm`. Its own tests ask the matrix's question:
    `a_revoked_mandate_runs_no_llm_backend` (`tls` + `llm`: the plant — a client's valid `depot` mandate reaches
    the backend — then the revocation, then the backend's counter does not move) and
    `a_revoked_mandate_runs_no_llm_backend_through_the_gateway_or_a_direct_call` (the same through
    `/gateway/llm/call` for a client named by a gateway token).
  - **Where CI runs them, and the step this added.** Eight of the eleven tests need `tls` + `llm` and run on the
    `tls,metrics,a2a,llm,test-frame-filter` lib line. The three that present a `call:` mandate or a gateway token
    need `compliance` as well — a node's key is verified only through the member-key view `compliance` builds
    (`gateway_member_keys`) — so the `test` job gained one filtered step, strict as the `compliance,a2a` line is,
    `CI_RETEST_STRICT=1 … --lib --features compliance,llm llm_door_tests`, as `otel,tls span_export` has; without it they would compile in the universe and run
    nowhere, and `test-coverage` would fail.
  - *The refusal's shape*: the door's own `{error, detail}` — `error` the stable reason, `detail` the sentence —
    with `code` and `data` beside them (`data.detail` `call_mandate_not_established` and `data.cause` as at every
    door). The gateway answers it `403` (`429` for `at_capacity`) on `/gateway/llm/call` and as an error event on
    `/gateway/llm/stream`, which until now sent `done` with an empty output for any error reply:
    `the_gateways_llm_doors_answer_a_providers_refusal_as_a_refusal`. **No gateway give-back was added:** the gateway's
    give-back is `release_grant_claim_after`, and `git grep -n release_grant_claim_after -- src` names its
    definition (`http/authz.rs`), `/mcp` (`http/mcp_bridge.rs`) and the A2A doors (`a2a.rs`) — not
    `http/llm_bridge.rs`.
  - **What the check decides on, which the row did not say:** `derive` gained an `llm.invoke` arm — operation
    `llm.invoke`, resource `prompt:{ns}/{name}@{self}` **read from the payload**, arguments `{"input", "context"}`
    — because under the generic arm the resource was the envelope's claim (a caller could claim a permitted skill
    and run another; a member's own call, which names none, was `resource_unnamed`) and the arguments were
    `{"payload_b64"}`, which no mandate presented at the gateway's LLM doors could match. It is the kind's
    derivation, so an application's own `rpc_rx` server of `llm.invoke` is decided the same way (§105).
  - **From #785's review (2026-11-14), fixed in the PR:** the gateway answers a stopped call (`data.reason`
    `cancelled`) **409**, not 403 — a stop after admission is not a refusal of authority — and the provider's
    caller-context refusal at this door, which carries no `data`, is still 502
    (`a_providers_reply_is_answered_by_its_reason`, `src/agent/http/gateway_caller_tests.rs`); `429` for a full
    cohort and a cohort budget counting `llm.invoke` with enforcement off are tested
    (`a_cohort_budget_counts_llm_invoke_with_enforcement_off_and_a_full_pool_is_429`); `[authority]` qualifies a
    bare `prompt:{ns}/{name}` to its node (`a_bare_prompt_resource_is_qualified_to_this_node`,
    `src/agent/declared_authority_tests.rs`; §105); the `compliance,llm` step is strict and the pair is linted.
  - **From the same review — three receivers where no decision was made**, none of them this row's
    door, each a dated row on the ledger: (1) a hosted capability's `cap.invoke/{ns}/{name}`, served through
    `rpc_rx` where `check` was inert because the kind was not protected — a member's direct call at an enforcing
    stem ran the component undecided while `/mcp` decided it. **Closed 2026-11-14, in its own PR** (the
    maintainer's decision the same day; `deprecations.md` §108): the family is protected at an enforcing provider
    (`provider_enforcement::protected_here`), decided on what the kind names — `tools/call` on `tool:{name}@{node}`
    for the `tool` namespace, `cap.invoke` on `cap:{ns}/{name}@{node}` for any other — and the wasm host's MCP
    bridge reaches its component in process, so `/mcp` is decided once, as the client
    (`src/agent/hosted_capability_door_tests.rs`, `mycelium-wasm-host/tests/hosted_capability_enforcement.rs`).
    **The two lists now agree on this family, and are still two lists:** row I5 (M2) counts it an action for `ot`
    (`exchanged_token::needs_exchanged_token`, *it runs code*) and the provider counts it protected work
    (`protected_here`); both add the `cap.invoke/` prefix to `is_protected_kind`, which itself stays the
    exact-kind list the gateway's routes and a component's `mesh.emit` ask. They differ only where they did
    before this review: `ot` also counts the companion families' write kinds (`blackboard.`, `tuple.`, `wiki.`), which are not
    protected work at a provider unless the operator lists them. (2) `bulk_serve`,
    no caller context and no check, even for a kind in `protected_rpc_kinds`; (3) a raw `signal_rx` +
    `RpcRequest::from` receiver, which has no public way to run the check. (2) and (3) are open and undecided.
  - **Not built: the door's waiting checks are unbounded.** A `Checked::Waiting` check is awaited on the call's
    own task; the other four doors hold at most `MAX_DEFERRED_CHECKS` (64). Reusing `DeferredChecks` means
    deciding in the dispatch loop, not in the per-call task — a change to the door's shape, not made here.
  - **Not built:** `mycelium-reason`'s router reads a provider's refusal as a failed attempt and answers
    `exhausted` (502) when every provider refuses; a class or locality rule never permits at a provider; Rust's
    `call_prompt_skill` reports a refusal as `PromptSkillError::LlmError` naming the reason, with no variant of its
    own.
- **F2:** the revoked term under a rule that is not cancellable (`plain`) is in
  `a_call_cancelled_between_the_preflight_and_the_registration_is_refused`.
- **F3:** `an_unframed_call_from_a_sender_that_promises_no_envelope_is_refused_under_a_cancellable_rule` (a legacy
  sender's bare call, `no_envelope`), `a_provider_with_no_execution_authority_refuses_a_cancellable_call`
  (`no_authority`), `a_cm_that_is_json_and_not_a_mandate_is_not_established` (`malformed`). The "every door" test's
  unframed step now asserts what it meets: `-32022 missing`, at the caller context, before any rule.
- **F7:** `a_call_mandate_in_an_unsigned_envelope_is_not_established` — the slot is assessed only for an envelope
  its gateway signed, which is what authenticates the id the term names (`unsigned_envelope`, on a node with no TLS
  identity).
- **F4, as narrowed by the confirm round (N1; the maintainer's call, 2026-11-13): the grant is given back at the
  provider and stays spent at the gateway that claimed it.**
  - The provider releases its own claim when it refuses (`release_unspent_grant_claim` in `admit_after`): local,
    before any handler, trusting no reply. `a_call_refused_for_its_call_mandate_gives_the_grant_back`.
  - **The gateway does not release its claim on this answer**, at `/mcp` or the A2A doors:
    `the_gateway_gives_no_grant_back_on_call_mandate_not_established_or_any_authority_refusal`. Honouring it was
    built and removed: a provider at 2.40 or before that bridges an MCP server forwards the server's reply in this
    shape unrewritten (2.40's `as_tool_answer` rewrites only -32022), so a server that ran its effect could have the
    grant run again — the mixed-version replay.
  - The bridged loop's rewrite of that shape is kept
    (`a_bridged_servers_reply_shaped_like_call_mandate_not_established_gives_nothing_back`), so a later release can
    honour the answer.
  - What remains opens no replay: the provider's release is made by the node that refused, before any handler ran.
    At the A2A doors too the provider gives its own claim back and the retry is refused at the gateway's door.
- **The causes, pinned:** `the_causes_of_a_call_mandate_refusal_are_a_closed_list` holds the ten names, which are
  also the counter's labels. Nine are reached by a test (`refused` by
  `a_call_mandate_out_of_its_window_is_refused_by_its_cause`). **`no_envelope_id` is reached by none:** a signed
  envelope with no id comes only from a gateway older than the envelope id (2.35), and the framer here draws the id
  before it mints, so a test would have to forge and re-sign an envelope by hand. Held by reading.
- **F8, `requires_mandate` patterns that would cover a `call:` scope** (`"call*"`, `"c*"`, `"*"`) are **not
  refused**, and are harmless: slot 2 never enters `ActionEnvelope.mandate`, so no `call:` mandate can meet any
  `requires_mandate`, whatever its pattern. Refusing `"*"` would break rules that mean *any mandate*.

**Entry conditions for PR 2 (the gateway's mint), from #781's review.** Once a gateway mints, a cancellable call
served through the **bridged MCP loop** or **`rpc/serve`** carries a valid `cm`, is admitted, and runs where no
cancel stops it: the bridged call's work is registered and its forward is not raced, and an SDK-served admission is
only parked (nothing awaits its lapse). Before PR 2 this cannot happen. PR 2 either refuses a cancellable call at
those two doors until PR 3 builds their stop, or states the gap as live; that is the maintainer's to choose when
PR 2 lands. **The built-in `llm.invoke` door is no longer one of them** (F1's fix, 2026-11-13): it runs the check
and races the backend call against the admission's lapse, so a cancellable `llm.invoke` call carrying a valid `cm`
is admitted, registered and stopped by a cancel
(`a_cancellable_llm_invoke_runs_under_its_call_mandate_and_a_cancel_stops_it`) — to the limit stated
under F1: a model endpoint that has begun is not stopped by dropping the call. PR 2's mint must bind what this door
derives: operation `llm.invoke`, resource `prompt:{ns}/{name}@{provider}`, arguments `{"input", "context"}`.
**And `cancelled` must be terminal at `mycelium-reason`'s router** (#785's review): it treats any error reply as a
failed attempt and tries the next provider (`mycelium-reason/src/route.rs`, the reply's `error` arm), each attempt a
new envelope — so once a gateway mints, a call the gateway cancelled would be sent again under a new term, which is
not revoked. Before PR 2's mint is on by default the router stops on `data.reason` `cancelled`.

**And for honouring `call_mandate_not_established` at the gateway** (N1): a gateway may give its claim back on that
answer only once every provider that bridges an MCP server is at a version that rewrites a server's reply in that
shape (2.41 on). Until a release states that floor, a grant refused this way stays spent at the gateway.

**Decided 2026-11-15 (the maintainer, on PR 2's first entry condition).** Until PR 3 lands, the two doors that
cannot stop a running call — the **bridged MCP loop** and the **SDK `rpc/serve` stream** — **refuse a call under a
cancellable rule**, by a stable name, so a cancel never claims to stop work it cannot. Every other door that serves
protected work was to be enumerated and the same refusal given to any that cannot stop a call, or the reason stated.
*Built in PR 2, below.*

**Delivered by PR 2 (the gateway).** Each promise of the build table's row — *"the settings; the mint in framing;
the `call/` family's writes, with its `window` record; the revoke; the gateway re-asserting its checkpoint when it
sees a value at its key that it did not write (H1); the collector, which also collects CR2's signed markers and
releases"*, exits *"3's positive half, 4, 11's durable writes and WAL restart, 12, 13, 18's cap refusal"* — and of
the engineering defaults it builds, beside what delivers it. Tests are in `src/agent/call_mint_tests.rs` unless
named otherwise; each was seen failing first with the plant its doc comment names (the plants restored by copying
a snapshot back and touching the file).
- *The settings* — *"`call_mandate_ttl_secs` (new) … default 300 s … `validate()` refuses a value above
  `GRANT_TTL_CAP_SECS` = 3600 s"*, *"`gateway_mint_call_mandates` (new, default `false`)"*, *"`validate()` refuses
  `gateway_mint_call_mandates` under `gateway_caller_profile = legacy` by name"*, *"`validate()` also refuses a
  `grant_retention_secs` below `GRANT_TTL_CAP_SECS`"*, D2's *"`max_drain_secs` (new)"* (default 300 s, Q3) and
  *"`grant_retention_secs` (new, default 7 days)"*: `mycelium-core/src/config.rs`, with their environment variables;
  `the_call_mandate_settings_refuse_what_cannot_hold` (`mycelium-core`). `GRANT_TTL_CAP_SECS` now has one
  definition, in `mycelium_core::config`, which `mandate::grant` re-exports.
- *The mint in framing* — *"the gateway's preflight decides first … the mint then happens inside framing
  (`frame_envelope_at`) … the term is `c{n}`, from the envelope's id … drawn before the envelope is serialised …
  the first checkpoint and the window record are written durably … only then is the envelope sent"*:
  `gateway_caller::frame_minting` and `gateway_rpc_call_with_mandate`, the one dispatch path of every gateway door;
  the mint is `call_issuer::mint`. The operation, resource and arguments are the provider's own derivation
  (`provider_enforcement::derive_call`, `derive` less the provider's advertised-skill check), as PR 1a's *"the
  gateway's mint must therefore derive the operation, resource and arguments exactly as the provider's `derive`
  does"* asks — including `llm.invoke`'s, which the entry conditions name. *"Mint only for a protected kind (Q5),
  whatever the gateway's own decision says about `cancellable`"*: `call_issuer::mints_for` (the provider's
  `protected_here`). *"Only a gateway with minting turned on mints one"* (exit 3's positive half):
  `only_a_gateway_with_minting_on_mints_a_call_mandate`. A gateway mints nothing it cannot — no identity, an operation it cannot derive, or `MAX_ISSUED_CALLS` (262 144, the provider's window cap) held — and counts the last two (a gateway with no TLS identity is excluded by `mints_for` before the mint, uncounted; *not built:* a count or a `validate()` refusal for minting with no identity)
  (`call_mints_refused`); the call then goes without `cm` and the provider decides.
- *Exit 4, "revoking at the gateway ends a running cancellable call at the provider within gossip + F / 20 + the
  class's `drain_bound`, asserted against the configured F. The stop record is in `stop_records`"*:
  `a_clients_call_through_the_gateway_is_minted_admitted_and_stopped_by_a_cancel` — a client's call through one
  node's `/mcp` to another node's 30 s tool, minted, admitted and registered, both records reaching the provider
  and the window verified there; `call_issuer::revoke_call` at the gateway; the client answered `cancelled` in under
  *F* = 2 s — 82 ms on one run (the bound itself is gossip + 100 ms + an immediate drop; the test asserts the looser *F*), the tool
  never finishing, the stop record naming the term, a second revoke idempotent. *The revoke* is
  `call_issuer::revoke_call`: sequence 2 naming the term, held as issued **before** it is written (so the
  re-assertion never writes the first checkpoint back over it), offered to this node's own authority with a sweep,
  written durably. **No door calls it yet** (PR 3); it is `pub(crate)`. *#794's review, K1:* it answers that the
  checkpoint is on record only from this process's own record of its durable writes (`Issued::durable_seq`), never
  from the KV, which the re-assertion writes without an fsync — the reviewer's
  `rev794_a_revoke_is_not_acknowledged_while_the_disk_is_gone_whatever_the_re_assertion_wrote`, seen failing on
  `8e56186a` and with the KV shortcut planted back; after a restart the revoke writes the checkpoint again.
- *Exit 11, "the first and the revoking checkpoint are on disk (`write_record_durable`) before the call is admitted
  or the cancel acknowledged, and the fsync's added admission latency is measured"*:
  `the_mints_records_are_on_disk_before_the_call_is_sent_or_nothing_is_sent` — both records on the WAL's
  required-sync write, and with the writer poisoned the call refused `call_mandate_not_durable` (-32025; the new
  `GatewayDispatchError::CallNotDurable`), nothing sent, written or held; the revoke on the same write, answered only
  once it is on disk. **Measured** (loopback, Apple M2 Max, `SyncMode::Flush`, n = 20, debug build, two runs on a
  loaded machine): both writes **15.7 / 25.2 ms p50, 31.5 / 34.2 ms p95**, printed by the test and dated on
  [`what-is-proven.md`](../operations/what-is-proven.md#call-mint-durable-cost). *"After a WAL-only restart, a revoked
  `call:` re-presented inside its window is refused"* and *"a non-revoked `call:` whose checkpoint was issued before
  the restart is established"*: `a_cancelled_call_presented_again_after_a_wal_only_restart_is_refused_and_another_runs`
  (`revoked`, read from the KV record the WAL brought back; the other envelope runs). *"No window table is
  persisted"*: the same test, `view_sizes().2 == 0` and nothing held as issued after the restart.
- *Two records per call, "`window`: `CallWindow { v: 1, scope, term, valid_until_ms }`, signed by the issuer's node
  key under the domain tag `mycelium:call-window:v1\n`"*, *"a record verifies only when its signature is under the
  node key of the principal its key's `{gateway segment}` names … and its body's `scope` and `term` equal the
  key's"*, *"the signed message's encoding is pinned in a golden"*: `call_issuer::{CallWindow, window_message,
  verified_window, verified_checkpoint}`; `the_window_records_signed_message_is_pinned` (since 3.0.0
  `a_window_records_payload_is_the_vectors`, the record signed as `call/window` and naming its gateway) and
  `a_call_key_names_its_gateway_and_term_and_nothing_else_does` (`src/agent/call_issuer.rs`).
- *The gateway re-asserting its checkpoint (H1)* and the ledger's *"each with a test that rewrites the key as
  another member would and shows the call still cancelled within bound 1"*: `call_issuer::reassert` and
  `start_reassertion` (a bounded queue fed by the KV's prefix watch over `call/{self}/…/checkpoint`, a re-read of
  every held call on overflow), writing past the stamp of the value it replaces;
  `a_first_checkpoint_written_back_over_the_cancel_is_re_asserted_and_the_call_still_stops` — the case #775's H1
  named the common one: the provider running the call sees, after the replay, only bytes it has verified, and the
  cancel loses last-writer-wins there; the gateway's re-assertion wins and the call stops. A forged checkpoint and a
  tombstone at the key are re-asserted too
  (`a_forged_or_missing_record_at_a_calls_keys_moves_neither_the_gateway_nor_its_collector`). **Not built:** what
  the gateway holds as issued is in memory, so after a gateway restart it re-asserts nothing for the calls it minted
  before (D-4); the cancel-forward (PR 3) stays the primary path.
- *Exit 12* — *"`max_drain_secs` caps how long a cancelled `call:`'s records are kept past its stop"*, *"neither
  collects below D-5's floor"*, *"a non-issuer reads `valid_until_ms` from the `call/…/window` record. With the record
  absent or forged, it keeps the pair until the cap-based floor"*, *"the issuer collects with `kv_delete`, and any other
  node with `kv_delete_held`"*, *"a test for each shows the records gone after the setting, and kept before it. One
  case runs with the issuer stopped"*: `call_issuer::collect`, run each minute by a node with the new
  `collect_expired_records` on (`start_collector`; off by default since #794's review, K3). **Changed by the
  maintainer's decision of 2026-11-15 (owner-only, above): "any other node with `kv_delete_held`" is withdrawn** — no
  node deletes another agent's record, so with the issuer stopped its records stay at the provider.
  `a_calls_records_are_collected_past_their_floor_by_their_issuer_and_by_no_other_node` (kept at the floor, collected
  1 ms past it by the issuer; at the provider, with the issuer stopped, never) and the forged-record test (a forged,
  misplaced or missing window keeps the pair to the cap-based floor, and is itself neither trusted nor deleted; a pair
  neither of whose records verifies is never collected, counted `call_records_unverifiable`). The records are collected at the
  first collection past the floor, so `max_drain_secs` caps their life to the floor plus one interval (60 s).
  *"The sweep ceiling applies to `call:` work"*: PR 1a's 5 s clamp (`sweep_interval_ms`), unchanged.
  *"`grant_retention_secs` (default 7 days) collects `grant/` records past it"*, with D-5's *"for `grant/`, until
  `valid_until_ms` + 2·skew"* and rev 0.19's note *"the collector this row builds must also collect the signed use
  markers and signed releases that CR2's first PR writes under `grant/…/used/` … under the same retention floor"*:
  `each_owner_collects_only_its_own_grant_records_and_the_holder_reads_expired` — owner-only: the issuer's own signed
  `issued` and `checkpoint` past the later of the window + 2·skew and the issue + the retention; the door's own signed
  markers and releases past their time + the retention; nothing another agent wrote, nothing unsigned, nothing of a
  grant this node did not issue; and the holder's status route answering `expired`. **Not built, stated:** unsigned
  records (the request, `consumed`, `revoked`, `refused`) are never collected; and **CR2's
  node-local use journal** (`grants/uses.journal`), which the note asks *"whichever of the two lands second"* to state
  — this PR lands second: the journal is still read whole at every start and never compacted; its compaction is not
  built, and its retention is the node's disk ([ledger](../operations/what-is-proven.md#grant-use-journal-not-compacted)).
- *Exit 13, "with the admitting gateway stopped, a running `call:`'s work ends at its mandate's window,
  `call_mandate_ttl_secs` after the mint … at the default (300 s, under the sim clock) and at a configured value"*:
  `with_the_issuer_down_a_running_call_ends_at_its_mandates_window` (2 s configured, the gateway shut down, the work
  ended at the window, the stop record naming the term) and `at_the_default_window_a_running_call_ends_300_s_after_its_mint`
  (the minted window 300 s from the mint; the sweep at one millisecond past it stops the call — the sweep's clock
  argument stands in for the sim clock). *"`validate()` refuses a value above `GRANT_TTL_CAP_SECS`"*: the settings test.
- *Exit 18's cap refusal, "a producer past the cap is shown refusing by name"*:
  `an_envelope_past_the_cap_with_its_call_mandate_is_refused_by_name_and_writes_nothing` — an envelope that fits
  without its `call:` mandate and not with it is refused `caller_context_too_large`, and nothing the mint made is
  written or held. The worst-case envelope's bytes are PR 4's.
- *The owner-signed rule over the records PR 2 writes* (`call/…/checkpoint`, `call/…/window`): each is signed by
  its owner and verified at read; a failed record reads as absent, and its absence fails toward keeping the record
  (the collector) or re-asserting it (the gateway); the forged-record test is
  `a_forged_or_missing_record_at_a_calls_keys_moves_neither_the_gateway_nor_its_collector`. The collector also reads
  `grant/…/issued` the same way (verified under its issuing node's key, its holder and term against the key).

**Decided 2026-11-15 (the maintainer, on #794's review): each agent's retention is a promise about its own
records.** The collector deletes only records its own agent wrote. A gateway collects its own `call/` records and its
own grant issue records, signed under its key; a door collects the CR2 use markers and releases it signed, after the
same `grant_retention_secs` (the use is a statement about the same grant, and a retention of at least the longest
window keeps it while the grant can be presented, so no reason was found to differ); no node deletes a record whose
signer is another agent, and a record that does not verify under the key its path names is left alone and counted.
A holder's request expires on its gateway's schedule (`expires_at_ms`), and after its grant's records go the status
route answers it `expired` (200, `"state": "expired"`), never `unknown_request`. Each collector runs only where it is
turned on (`collect_expired_records`, off by default). *Built in PR 2*: `call_issuer::collect`,
`grant_use::own_record_at`; tests `a_calls_records_are_collected_past_their_floor_by_their_issuer_and_by_no_other_node`,
`each_owner_collects_only_its_own_grant_records_and_the_holder_reads_expired`, and the forged-record test's window
step. **What is kept to answer `expired` is the request record itself**: request records are unsigned, so by the same
rule no node may delete them — signing them, so their writer can collect them and keep only a signed expiry stub, is
**not built** and is put to the maintainer.

**From #794's round-2 review (2026-11-15).** C2: a door keeps its marker until the grant's own window ends (+ 2·skew),
whatever `grant_retention_secs` — the door's own promise about its own record; `GrantVerifier` is not given a cap on
`grant:` windows, which would change what an issuer may promise. The door's signed marker body carries the window
(`UseRecord::until_ms`, additive; round 3, D3: the collector reads it there, needing neither the ledger nor the
journal — `rev794c_a_journal_less_doors_marker_is_collected_after_a_later_use_prunes_its_use`, the reviewer's test, seen
failing on `62467e7c`; a body without it kept and counted, until 3.0.0, where every record states it), and
so does its journal entry (format pinned, `the_grant_use_journal_format_is_pinned_by_a_golden_file`).
`a_doors_marker_is_kept_to_its_grants_window_whatever_the_retention`. C3: the mint implies
collecting the gateway's own `call/` records (`the_collector_runs_only_where_it_is_turned_on`). C4:
`a_genuine_grant_another_member_issued_is_not_collected_here`. Never collected, stated: unsigned `grant/` records,
legacy markers, records whose owner does not run the collector, a departed gateway's `call/` pairs.

**PR 2's entry conditions, as PR 2 meets them.**
- *"PR 2 either refuses a cancellable call at those two doors until PR 3 builds their stop, or states the gap as
  live"*: refused (the maintainer's decision above). `provider_enforcement::Door` names the door at each `check`; a
  call under a cancellable rule at a door that cannot stop it is refused in `admit_after`, before its second slot is
  assessed, `authority_not_established` (-32031), `data.detail` `door_cannot_stop`, the door in `data.door`, the
  execution record `none`, a claimed grant given back at the provider:
  `the_doors_that_cannot_stop_a_call_refuse_one_under_a_cancellable_rule_by_name` (`src/agent/call_admission_tests.rs`);
  §108's `a_cancellable_rule_refuses_a_members_direct_call_of_a_hosted_capability` now meets the door's refusal
  first (`hosted_capability`), and asserts it.
  **Every door that serves protected work, enumerated** (`git grep -n "provider_enforcement::check(\|check(&ctx, &req"
  -- src mycelium-*/src`, and the receivers the provider module's doc lists):

  | Door | Can a cancel stop a running call? | PR 2 |
  |---|---|---|
  | `rpc_rx` (an application's receiver) | only if its loop races `RpcRequest::authority_lapsed()` — which only the receiver can promise | **served if the receiver declared it stops** (`stops_when_authority_lapses`), **refused `rpc_rx` otherwise** — the maintainer's second decision of 2026-11-15, below |
  | the native MCP tool loop | yes — the handler's future is dropped (`run`) | admitted |
  | a tool registered with `register_mcp_tool_unstoppable` (new; the wasm host's bridge) | no — a begun guest call is never interrupted (#788) | refused, `unstoppable_mcp_tool` |
  | the bridged MCP loop | no — nothing races the forward | refused, `bridged_mcp` |
  | the SDK serve stream (`rpc/serve`) | no — the admission is only parked | refused, `sdk_serve` |
  | the built-in `llm.invoke` provider | yes — the backend call is raced against the lapse (F1), to the limit F1 states | admitted |
  | a hosted capability's kind through `rpc_rx` (the wasm host's serve loop) | no — a begun guest call is never interrupted | refused, `hosted_capability` |
  | `bulk_serve`, a raw `signal_rx` receiver | no check runs at all (#785's review, open) | unchanged — the ledger rows stand |

- **Decided 2026-11-15 (the maintainer, on the `rpc_rx` question PR 2 raised), in promise-theory terms: an agent
  promises only its own behaviour.** A receiver on `rpc_rx` declares that it stops when its call's authority lapses;
  the node makes only its own promise — it serves a cancellable call to a receiver that has declared and refuses one
  to a receiver that has not, by name — and assesses the receiver's promise without enforcing it. Built:
  *"a receiver registered on `rpc_rx` can declare that it stops"*: `RpcRequestRx::stops_when_authority_lapses()`
  (additive; `rpc_rx` callers unchanged). *"Refuses one to an undeclared receiver by name (-32031, `data.detail =
  door_cannot_stop`, `data.door = "rpc_rx"`)"* and *"served under a non-cancellable one"*:
  `an_undeclared_rpc_rx_receiver_is_refused_a_cancellable_call_and_served_a_plain_one`. *"Declared receiver served
  and stopped by the revoke; declared receiver that ignores the lapse is counted, and one that answers within the
  grace is not"*: `a_declared_rpc_rx_receiver_is_served_and_stopped_and_one_that_ignores_the_lapse_is_counted`.
  *"Count a declared receiver that still answers after its call's authority lapsed, past a stated grace"*:
  `provider_enforcement::assess_answer` at `rpc_respond`, grace `LAPSE_ANSWER_GRACE_MS` = 1 000 ms from the sweep's
  request to stop; `GET /stats` `rpc_rx_answered_after_lapse` and `mycelium_rpc_rx_answered_after_lapse_total{kind}`;
  no refusal follows. It does not show that the work went on, nor see a declared receiver that never answers.
  *"PR 1b's in-process skill loop (and any other in-tree receiver that does race `authority_lapsed()`) declares
  itself"*: `git grep -n "rpc_rx(" -- 'src/*.rs' 'mycelium-*/src' 'examples'` and `git grep -n authority_lapsed`
  — the only receivers that race it are two test loops (`call_admission_tests.rs`'s skill loop and
  `lib_tests.rs`'s C10 skill loop), and both declare (seen failing first: with the skill loop's declaration taken
  out, `a_cancel_reaches_an_in_process_serve_loop_through_authority_lapsed` was refused at the door and never ran). **Undeclared, because they do not race it:** the examples'
  and `skillrunner`'s `skill.invoke` loops; the companions' receivers (`mycelium-blackboard`, `mycelium-tuple-space`,
  `mycelium-guardrails`, `mycelium-reason`'s blob server, `mycelium-wiki`); the wasm host's serve loop
  (`hosted_capability`) and artifact-source loops; and `replica_sync`'s receiver. Making them stop is later work.
- *"`cancelled` must be terminal at `mycelium-reason`'s router … before PR 2's mint is on by default the router
  stops on `data.reason` `cancelled`"*: built now, though the mint is off by default — `route::is_cancelled` and
  `RouteError::Cancelled` (`409` at the façades); it also stops on `call_mandate_not_established` with `data.cause`
  `revoked` (cancelled before it ran). **`mycelium-reason` needs 0.12.0 at release**: `RouteError` gains a variant and
  is not `#[non_exhaustive]`. `a_cancelled_reply_is_final_and_no_other_refusal_is` (unit) and
  `a_cancelled_call_is_not_retried_on_the_next_provider` (`mycelium-reason/tests/reason.rs`, two providers, the
  second never asked).
- *"A gateway may give its claim back on that answer only once every provider that bridges an MCP server is at a
  version that rewrites a server's reply in that shape (2.41 on). Until a release states that floor, a grant refused
  this way stays spent at the gateway"*: **unchanged** — PR 2 does not honour `call_mandate_not_established` at the
  gateway; no release has stated the floor. `the_gateway_gives_no_grant_back_on_call_mandate_not_established_or_any_authority_refusal`
  still holds. A grant claimed for a call refused `call_mandate_not_durable` is given back: the gateway refused
  before it sent anything.

**PR 3, split in two (2026-11-16; the split is stated in §8, as I1's and I2's are).** **3a** (this PR) builds what
no agent's promise about another depends on: the cancel-forward, `CancelReceipt` and the two cancel doors. **3b** is
the stop at the bridged MCP loop and the SDK serve stream (H3, exit 17's SDK half), which the maintainer's decision
of 2026-11-15 refuses until a *real* stop is built there. Neither door can build one the agent doing the work has
promised — an external MCP server and an SDK process are other agents — so lifting the refusal is a decision about
whose promise would stand in for theirs, put to the maintainer with 3a (§8's I4 row, *Decision put*). 3b is built
only once it is taken. Until then `bridged_mcp` and `sdk_serve` keep refusing a call under a cancellable rule.

**Decided 2026-11-16 (the maintainer, on 3b): option (C). 3b's design, as promises; built after #799 merges (no
stacked PRs).**
- **The node's own stop, at both doors.** When a call's authority lapses, the node promises only its own behaviour:
  it stops waiting for the forwarded or streamed call, answers the requester `cancelled`, tells the bridged server
  (`notifications/cancelled`) or the SDK stream (a `cancel` event) that the call is cancelled, and discards a late
  reply. It promises nothing about the work in the other agent.
- **The bridged MCP loop keeps refusing a call under a cancellable rule** (`door_cannot_stop`, `bridged_mcp`). The
  bridged server cannot promise through the node, and a configuration flag would be the operator promising for it.
- **The SDK serve stream serves a cancellable call only to a subscriber that declares it stops on a `cancel` event**
  — the subscriber's own promise, as `rpc_rx`'s `stops_when_authority_lapses` is the receiver's. An undeclared
  subscriber is still refused (`door_cannot_stop`, `sdk_serve`). A declared subscriber's answer past the grace
  (`LAPSE_ANSWER_GRACE_MS`) is counted: assessment, not enforcement; nothing is refused for it.
- **A call admitted under any other rule** at either door, and stopped by the node's own stop, is recorded as an
  unconfirmed stop (`WorkGuard::unconfirmed`; the receipt's class `Unbounded`), since the agent doing the work made
  no promise the node can confirm.

**Delivered by PR 3a (the cancel-forward, the receipt, the cancel doors).** Each promise beside what delivers it.
Tests are in `src/agent/call_cancel_tests.rs` unless named otherwise, over two nodes (`call_mint_tests`' gateway and
provider). Each was seen failing first against the plant its doc comment names, each plant restored by copying a
snapshot back and touching the file.
- *"The cancel-forward RPC (PR 3) is the primary cancel path … does not go through the KV, so a member that rewrites
  the key does not stop it"*: `call_cancel::forward` sends the revoking checkpoint to the provider the call went to
  (the mint's `target`, now held on `call_issuer::Issued`), kind `sys.call-cancel.v1` (`CANCEL_RPC_KIND`), served by
  every node from `start()` (`call_cancel::serve`). `a_cancel_forward_stops_a_running_call_without_the_kv`: the
  revoking checkpoint is signed and sent, **written nowhere**; the provider's KV still holds the first checkpoint
  (sequence 1, as a member's replay would leave it) when the call stops, the tool's future dropped, the stop record
  naming the term.
- *"Off `is_protected_kind` … blocked at the raw routes by its own list"*: the kind is a substrate kind, in
  `SUBSTRATE_KINDS` and `substrate_kind_tests`' `CLASSIFIED` as refused, so every gateway's raw routes refuse it
  sent, served and observed (`every_kind_constant_is_classified_for_the_gateways_doors`, which fails until a new
  `sys.` constant is listed). No `ae_decide`, no exchanged token.
- *"A provider accepts it only from the term's issuing gateway, where the frame's verified sender is
  `established_by` … refused `cancel_not_from_issuer`"*: `call_cancel::admit` — the request in an envelope its
  sender signed as itself (`CallerAttestation::Signed`, principal `node:{via}`), the checkpoint's authority that
  sender. `a_cancel_forward_from_another_node_is_refused_and_the_call_keeps_running` (exit 7's fourth bullet): the
  gateway's genuine checkpoint relayed by another node is refused by name, counted
  (`call_cancel_forwards_refused.cancel_not_from_issuer`), and the call keeps running; the gateway's own forward then
  stops it.
- *Q2, "a `CancelReceipt { term, class | DeliveryUnknown }` from the cancel-forward's reply or its timeout, exposed
  through a library call and a `/stats` counter"*: `CancelReceipt`, `CancelClass` (`Stopped`, `StopRequested`,
  `Unbounded`, `NotRunning`, `NotRegistered`, `NotHeld`, `Refused`, `DeliveryUnknown`, `NotForwarded`), `GossipAgent::cancel_call`;
  `GET /stats` `call_cancel_receipts` by class and `mycelium_gateway_call_cancel_receipts_total{class}`.
  `cancel_call_returns_the_providers_receipt_and_counts_it` (`Stopped`; a second cancel of the stopped term `Stopped`
  again, from the provider's stop record — the case #799's first CI run met, where the KV's revocation stopped the
  call before the forward arrived and the answer was `NotRunning`, fixed by `ExecutionAuthority::call_stop_recorded`;
  an unknown term refused; the `/stats` counts). *"The A2A answer carries only what is known when it answers. A receipt
  on the A2A or MCP wire is not built"*: unchanged — not built, by Q2.
- *Exit 8, "a cancel of work whose class is `Unbounded` answers with a receipt naming that class, or
  `DeliveryUnknown`, never a stop it cannot confirm"*: the provider counts the registrations under the term,
  confirmed and not (`ExecutionAuthority::call_registrations`; a `WorkGuard` made `unconfirmed` marks its
  registration), and answers `Stopped` only when every one was at a door whose agent promised to stop and has ended
  within `CANCEL_CONFIRM_WAIT_MS` (1 000 ms, the lapse grace), `StopRequested` when it has not, `Unbounded` when any
  was not. `a_cancel_of_work_whose_agent_made_no_promise_to_stop_is_unbounded` (a plain rule, a tool registered
  unstoppable: `Unbounded`); `no_answer_is_delivery_unknown_and_the_kv_still_stops_the_call` (no answer:
  `DeliveryUnknown`, and the KV path still stops the call within *F*). `a_providers_answer_reads_as_its_class_and_nothing_else_as_a_negative`
  (`src/agent/call_cancel.rs`): an answer that is not one is `DeliveryUnknown`, never a negative. **The drain class's
  bound is not carried in the receipt:** `StopContract` is the gate's, per resource class, and no registration
  records one — the receipt names the rung (confirmed, asked, unconfirmable), not a number of milliseconds.
- *A cancel-forward that arrives before the call* (not in the row; the forward made it possible):
  `ExecutionAuthority::hold_call_revocation` holds the revocation for a scope this node has no window for yet, until
  the checkpoint's issue + `GRANT_TTL_CAP_SECS` (every `call:` mandate of the term was minted before it and is at most
  that long), under one hold of row 43, inside a budget of its own (below); a checkpoint that does not verify takes
  back what it planted. `a_call_arriving_after_its_cancel_forward_is_refused_revoked` (`NotRegistered`, then the
  envelope refused `call_mandate_not_established` / `revoked`, nothing run), and — with the KV holding only the first
  checkpoint, so the hold alone refuses — `the_hold_alone_refuses_a_call_that_arrives_after_its_cancel`.
- *Exit 7, "A2A `tasks/cancel` revokes the call's term **before** it removes the task (the revocation spawned, since
  `handle_tasks_cancel` is sync, and stated)"*: **changed, stated:** `handle_tasks_cancel` is made `async`, and the
  revoke and its durable write are **awaited** before the task is removed and `canceled` answered — so the answer
  means the gateway recorded the cancel, the one rung it can promise; only the forward is spawned. A revoke the disk
  refuses is answered `-32603` and the task kept. The task holds its call's handle (`A2aTask::call`, a
  `call_cancel::CallSink` the dispatch fills with its term), and a cancelled task stays cancelled
  (`TaskReservation::complete` writes only over its own reservation). *"`tasks/cancel` by a principal that does not
  own the task is refused … the call keeps running"*, *"shown stopping a running call"*:
  `tasks_cancel_revokes_before_it_removes_and_only_for_the_tasks_owner` (needs `a2a`: CI's strict
  `compliance,a2a` line).
- *Exit 7, "MCP `notifications/cancelled` revokes through a bounded id → term table, where a full table refuses a new
  entry and is counted … another principal's `notifications/cancelled` for the same id finds nothing and is
  counted"*, with the defaults *"keyed by `(principal, MCP session id or request id)`"*, *"at most 65 536 entries …
  eviction by age past `call_mandate_ttl_secs` … a papaya map"*, Q4's *"`Mcp-Session-Id` … else empty … a colliding
  `(principal, session, id)` is not registered and is counted"*: `call_cancel::{register_mcp_call, cancel_mcp_call}`
  and `/mcp`'s new `notifications/cancelled` arm (`202`, no body); `MAX_MCP_CANCEL_ENTRIES`; `GET /stats`
  `mcp_cancels` (`cancelled`, `unmatched`, `table_full`, `collisions`). The key is the principal, the session header
  and the request id together. `notifications_cancelled_cancels_the_callers_own_call_and_no_one_elses`,
  `the_mcp_cancel_table_is_bounded_and_counts_what_it_refuses`. No lock-order row: papaya, retry-free inserts
  (`try_insert`), and a removal only of the registration's own entry (`remove_if` on the handle's pointer).
- *A cancel that lands before the mint* (not in the row): the door's handle is flagged, and the dispatch — which
  reads it once the mint's records are on disk — revokes the term and sends nothing
  (`GatewayDispatchError::CancelledBeforeSent`, `cancelled_before_sent`, -32026, HTTP 409, the grant given back):
  `a_cancel_before_the_mint_sends_nothing_and_revokes_the_term`.
- *Lock order*: no new lock. Row 43 gains `hold_call_revocation` (one hold, no KV read); row 48 gains
  `call_registrations` and `WorkGuard::unconfirmed`'s flat acquisition. `ExecutionAuthority::ended` is a
  `tokio::sync::Notify`, notified after rows 48 and 49 are released.
- *The owner-signed rule:* PR 3a adds no KV record. The cancel-forward carries the gateway's signed checkpoint, verified
  under the gateway's node key as every offered checkpoint is.
- **Not built, stated.** A cancel at a door other than `/mcp` and `/a2a`: `/gateway/llm/call` and
  `/gateway/llm/stream`, the raw `rpc/call`, a companion's route — none has a cancel verb, and a client there cannot
  learn the term; `GossipAgent::cancel_call` serves an application that holds the term. No SDK sends
  `notifications/cancelled` or calls a cancel (the A2A clients' `cancel` sends `tasks/cancel`, which now revokes). A
  re-send under an existing legacy task id carries no handle. On a gateway that does not mint, `tasks/cancel` ends
  the task's record and stops no work, and `notifications/cancelled` cancels nothing, as before. After a gateway restart a cancel is `NotForwarded`
  (D-4). **The CI flake suspected in `call_mint_tests`** — a fire-and-forget `emit_signal` while the writer dials —
  sits on this path too: the forward is an `rpc_call`, and a lost frame is a `DeliveryUnknown` receipt after 5 s, with
  the KV still carrying the cancel; nothing here retries it.

**From #799's review (2026-11-16), fixed in the PR.** Each fix beside the test that shows it, seen failing first
against the plant its doc comment names (722ead12's behaviour put back, or the fix taken out; four plant builds,
each plant restored by copying a snapshot back and touching the file). L4 is wording; L5's reservation has no
fail-first test of its own (a race between the cap's two steps), and the bounded-table test covers its counts.
- **H1 (on `main` since #794): `call_issuer::collect`'s `papaya::HashMap::retain` decided on garbage.** papaya
  0.1.9's `retain` reads entries through their tagged pointer, so after an incremental resize its closure sees bytes
  4 off the entry. Replaced by `iter` + `remove`; `collect_keeps_the_live_issued_calls_and_drops_the_dead_past_a_resize`
  (4 000 terms, half dead; with the `retain` put back the test binary aborts, `misaligned pointer dereference`).
  `git grep -n "\.retain("` over the workspace — `src/`, `mycelium-core/src`, every `mycelium-*/src`, `examples/` —
  and every `let x = ….pin(); … x.retain(` site: it was the only papaya `retain`; every other is on a `std`
  collection. Rule 3 of `lock-free-and-atomics.md`. **Banned by clippy** (the maintainer's addition): the new
  workspace `clippy.toml` lists `papaya::{HashMap, HashMapRef, HashSet, HashSetRef}::retain` under
  `disallowed-methods`, with the reason; seen firing on a planted `retain` in `src/agent/call_issuer.rs` and in
  `mycelium-core/src/removal.rs`. **Not done here, its own plan row:** papaya 0.2.x fixes `retain` upstream; the
  workspace stays on 0.1.
- **M1 (check 9): a provider that cannot see the work answers `NotRegistered`, never `NotRunning`.** With provider
  enforcement off it registers nothing and holds nothing; a window records whether a call was registered under it
  (`CallWindow::registered`, set where `assess_call` establishes the mandate), and only such a scope can be
  `NotRunning`. `an_unenforcing_provider_answers_not_registered_never_not_running` (the reviewer's probe A) and
  `a_plain_rules_call_with_no_call_mandate_is_not_registered`; §114 and `provider-enforcement.md` corrected.
- **M2: a pre-0.2 re-send of a pending A2A task starts no second call.** It is answered the pending task
  (`Unclaimable::InFlight`; `tasks/sendSubscribe` refused `-32004` for it), so the task's one call is the one its cancel
  revokes, and a cancelled task cannot be written back. `a_resent_pending_task_runs_no_second_call_and_its_cancel_stays`
  (the reviewer's probe D).
- **M3: holds from cancel-forwards have a budget of their own.** `MAX_CALL_HOLDS` = 16 384 at a provider and
  `MAX_CALL_HOLDS_PER_GATEWAY` = 1 024 per sender, counted apart from the windows of admitted calls (which stay at
  `MAX_CALL_WINDOWS` = 262 144, 65 536 per gateway): no set of senders can take an admitted call's room. Past it,
  `NotHeld`, counted `call_holds_refused`. `holds_from_cancel_forwards_have_a_per_sender_budget_apart_from_admitted_calls`
  (`src/agent/gateway_authority.rs`). The bound is stated in §114.
- **L1: stop records name their gateway.** `NamedStop::established_by` (additive, `#[non_exhaustive]`), and
  `call_stop_recorded` matches the gateway, the scope and the term:
  `a_stop_record_answers_only_for_its_own_gateways_term` (`src/agent/gateway_authority.rs`).
- **L2:** `an_unconfirmed_release_recorded_before_the_forward_is_unbounded` — the `Some(false)` arm.
- **L3:** `the_hold_alone_refuses_a_call_that_arrives_after_its_cancel` (the reviewer's probe B).
- **L4: `Stopped` is worded "the work promised to stop and has ended"**, not "the stop ended it": a `WorkGuard`
  dropped after its cancel is recorded the same way whether the work stopped or finished, so the requester may
  still get its result. Stated on `CancelClass::Stopped` and in §114; not changed in the record.
- **L5:** the gateway issues no `Mcp-Session-Id`, so clients sharing a token can cancel each other's calls — stated on
  `mcp-tools.md` and in §114. The table's cap is now a reservation (an atomic count taken before the insert, given
  back on a miss), and a full table scans for stale entries at most once a second.
- **From the confirm round (2026-11-16, comment 6918209958).** *L5:* the eviction removes an entry only if it is
  still the one its scan saw (`remove_if` on the handle's pointer), so a fresh call registered at a stale key in
  between keeps its handle: `the_mcp_tables_eviction_leaves_a_fresh_call_registered_at_a_stale_key`, seen failing
  with the removal by key alone. *M1:* the early return that makes a provider without enforcement hold nothing is not
  redundant — without it the class is the same (`NotRegistered`) but a window is held that refuses nothing; pinned in
  `an_unenforcing_provider_answers_not_registered_never_not_running` (`view_sizes().2 == 0`), seen failing with the
  check taken out.

**Delivered by PR 3b (the node's own stop at the bridged MCP loop and the SDK serve stream; the maintainer's decision
(C) of 2026-11-16).** Each promise of *Decided 2026-11-16, on 3b* beside what delivers it. Tests are in
`src/agent/call_admission_tests.rs` (one node, gateway and provider, the cancel sent as the cancel-forward or written
to the KV) unless named otherwise; each was seen failing first against the plant its doc comment names, each plant
restored by copying a snapshot back and touching the file. **Enumerated** (rule 1): the serve and bridge paths —
`git grep -n "Door::SdkServe\|Door::BridgedMcp\|forward_bridged(\|answer_served_rpc(\|record_served_rpc(\|served_call::" -- src`
— are `run_mcp_client_task`'s two dispatches (inline and deferred) into `forward_bridged` (`src/agent/mcp.rs`),
`serve_stream_loop`'s one streaming point for both its inline and deferred checks, and `gw_rpc_respond`
(`src/agent/http/mesh.rs`); the clients of the two routes — `git grep -n "rpc/serve\|rpc/respond" -- ':!docs' ':!*.md'`
— are the two SDKs only (no companion, example or binary opens a serve stream).
- *"The node's own stop, at both doors … it stops waiting for the forwarded or streamed call, answers the requester
  `cancelled`, tells the bridged server (`notifications/cancelled`) or the SDK stream (a `cancel` event) that the call
  is cancelled, and discards a late reply. It promises nothing about the work in the other agent"*:
  - **the bridged loop:** `forward_bridged` races the forward against `Admission::stop_asked` (a lapse wait that
    records no acknowledgement — the node's seeing the request is not the server's), drops the request's future (its
    reply is never read), answers `-32603` with `data.reason` `cancelled`, `data.door` `bridged_mcp`, and sends
    `notifications/cancelled` for the request's id on a task of its own (5 s timeout).
    `the_bridged_loop_stops_waiting_tells_the_server_and_promises_nothing_about_its_work` (a server that answers after
    20 s: answered `cancelled` within 5 s, never its reply; the server told with `requestId` 1; the receipt `unbounded`;
    the stop record neither confirmed nor acknowledged; `door_stops.bridged_mcp` 1);
  - **the SDK stream:** a watcher task per streamed call that holds anything (`src/agent/http/served_call.rs`) owns its
    admission and, on the lapse, answers the requester `cancelled` (`data.door` `sdk_serve`) unless the subscriber's
    answer got there first (`answer_served_rpc` arbitrates), sends the `cancel` event to a stream whose subscriber said
    it reads them, and `rpc/respond` then discards the subscriber's answer (`{"ok": true, "cancelled": true}`, nothing
    sent): `a_declared_subscriber_is_served_a_cancellable_call_and_its_confirmation_is_the_stop`,
    `a_declared_subscribers_result_after_the_cancel_is_discarded_and_not_a_confirmed_stop`,
    `an_undeclared_subscribers_plain_call_is_stopped_by_the_node_and_recorded_unconfirmed`. Counted `GET /stats`
    `door_stops` by door.
  - **Changed, stated: who hears a `cancel` event.** A stream opened with neither parameter — every SDK before this
    PR — is sent none, since an older client reads every event as a request (`hears_cancel`); both SDKs now open every
    stream with `cancel_events=true`. So "tells the SDK stream" holds for a stream that said it can hear it; the
    node's other three acts hold for every stream (the undeclared test runs with and without the parameter).
  - **Exit 17's "with and without a cohort budget"**: the declared test runs both (`Opts::budget`). The admission is
    held by the watcher whether or not a budget is attached — exit 17's *"parks an admission holding either guard
    whether or not a budget is attached"* — **but not under row 46**: row 46 (`ProviderBudget::parked`) is retired,
    replaced by the watcher and a papaya table (`HttpCtx::served_calls`), so no lock is added. A call cancelled while
    it waits in the stream's queue, never handed out, is answered `cancelled` there and not streamed (**no fail-first
    test**: it needs a checked request with no ask open).
- *"The bridged MCP loop keeps refusing a call under a cancellable rule (`door_cannot_stop`, `bridged_mcp`)"*:
  unchanged; `the_doors_that_cannot_stop_a_call_refuse_one_under_a_cancellable_rule_by_name` still asserts it.
- *"The SDK serve stream serves a cancellable call only to a subscriber that declares it stops on a `cancel` event … An
  undeclared subscriber is still refused (`door_cannot_stop`, `sdk_serve`)"*: `GET /gateway/rpc/serve/{kind}?stops_on_cancel=true`
  (additive), `Door::SdkServe { stops }`. Declared, served: `a_declared_subscriber_is_served_a_cancellable_call_and_its_confirmation_is_the_stop`
  (seen failing with `SdkServe { stops: true }` answering as undeclared: refused, never streamed); undeclared, refused:
  `the_doors_that_cannot_stop_…_by_name`'s stream, which sends no parameter.
- *"A declared subscriber's answer past the grace (`LAPSE_ANSWER_GRACE_MS`) is counted: assessment, not enforcement;
  nothing is refused for it"*: `ServedCall::assess` through `provider_enforcement::answered_late` (the measure
  `assess_answer` uses for `rpc_rx`, from the sweep's request to stop); `GET /stats` `rpc_serve_answered_after_lapse`
  by kind, `mycelium_rpc_serve_answered_after_lapse_total{kind}`.
  `a_declared_subscribers_answer_past_the_grace_is_counted_and_nothing_is_refused` (1.6 s: counted once, answered
  `200`); inside the grace not counted (the result and confirmation tests); an undeclared subscriber's never
  assessed. A late confirmation is counted too, as an answer.
- *"A call admitted under any other rule at either door, and stopped by the node's own stop, is recorded as an
  unconfirmed stop (`WorkGuard::unconfirmed`; the receipt's class `Unbounded`)"*: both doors' guards were made
  unconfirmed by PR 2 (`unstoppable_at`); a declared subscriber's are confirming, and every end of its cancelled call
  but its own confirmation goes through `Admission::release_unconfirmed`. The receipt: the bridged and undeclared
  tests above (`unbounded`). **Changed in PR 3a's receipt, stated:** its wait counted only the confirming
  registrations, so a declared subscriber that answered a result inside the wait read `stopped`; the wait now reads
  the stop record once they reach zero (`call_cancel::answer`), seen failing with PR 3a's loop put back
  (`a_declared_subscribers_result_after_the_cancel_is_discarded_and_not_a_confirmed_stop`: `stopped`).
- **The reviewer's note, settled: what ends a declared subscriber's registration, and when the receipt says
  `Stopped`.** The first of: the subscriber's ordinary answer (`rpc/respond` with a result); after the node's own stop,
  the subscriber's **confirmation** (`rpc/respond` with `"stopped": true`, additive), its result, or neither by
  `PARKED_TTL_MS` (300 s after it was streamed, the window `rpc/respond` answers in at all). **Only the confirmation
  is a confirmed stop**, so the receipt is `Stopped` only on the subscriber's own word — within
  `CANCEL_CONFIRM_WAIT_MS` (1 s) for the cancel-forward's own answer (`StopRequested` until then), and from the stop
  record for any later cancel of the term. Every other end is recorded unconfirmed (`Unbounded`). A `stopped` for a
  call the node did not cancel, or one not streamed to the caller's principal, is refused `409 not_cancelled` and
  moves nothing — an uncancelled call's: `an_undeclared_subscribers_plain_call_…`'s first half; another principal's:
  `an_enveloped_call_reaches_one_stream_and_only_its_word_confirms` (#806's review, M5, corrected citation). A stream that closes does not end a
  registration: the subscriber may still answer over `rpc/respond`, as before.
- **The SDKs** (`mycelium-py`, `mycelium-ts`; **both bump at release**): the declaration on subscribe
  (`rpc_serve(kind, stops_on_cancel=True)`, `rpcServe(kind, { stopsOnCancel: true })`; every stream sends
  `cancel_events=true`); the `cancel` event (`RpcRequest.cancelled`, an `asyncio.Event`; `RpcRequest.signal`, an
  `AbortSignal` — set on the request it names, never yielded as a request); the confirmation (`rpc_confirm_stopped`,
  `rpcConfirmStopped`, `False`/`false` on `409`). A declaring stream is read beside the caller (a pump into a queue),
  so a cancel reaches a request still being worked on; an undeclared one reads as the caller asks, as before. Tests:
  `mycelium-py/tests/test_serve_cancel.py` and `mycelium-ts/tests/serve_cancel.test.ts` (four each, against a stub
  node: the parameters, the cancel reaching a held request, an undeclared subscriber seeing it on its next ask, the
  confirmation's body and `409`), and in both live suites a declaring stream served by a real node with a stray
  confirmation refused (`mycelium-py/tests/live/test_gateway.py`, `mycelium-ts/tests/live/gateway.test.ts`). The
  TypeScript live test found what the stub could not: leaving a declaring stream hung, its `return` queued behind the
  reader's open read; the reader is now aborted (seen failing first against a node, the 5 s test timeout). **What
  the SDK does not do, stated:** it does not stop the caller's work — the declaration is the application's promise,
  made through the SDK, as `stops_when_authority_lapses` is a Rust receiver's.
- *Lock order*: no new lock; row 46 retired (above); row 55 gains `served_rpc_answered` and the watcher's
  `answer_served_rpc`, each alone. *The owner-signed rule*: no KV record added. *Sim seams*: the watcher's timer is
  `sim_seam::sleep_ms`.
- **Not built, stated.** A bridged server's own stop, and any promise for it: by the decision. The bridged loop's
  `notifications/cancelled` is not retried and its answer not read. The cancel's grace for a declared subscriber is
  the receipt's 1 s; a slower honest subscriber's confirmation is `StopRequested` at the forward and `Stopped` only on
  a later cancel of the term. (Corrected, #806's review M3: this line said a replicated serve loop shares one watcher entry, "so one replica's
  confirmation ends every replica's registration". In fact only one stream ever held a registration — the envelope
  replay window hands an enveloped call to one stream — and since the maintainer's decision of 2026-11-17, below,
  each stream's word ends only its own.) The watcher table is capped at `SERVED_RPC_CAP`
  (65 536): past it a call that needs a watcher is refused `-32004` `served_calls_full` before it is streamed (no
  fail-first test).

**Decided 2026-11-17 (the maintainer, on #806's two questions), as promises; built in #806.**
- **Each serve stream confirms only its own stop.** A replica's `"stopped": true` never speaks for a sibling's work:
  that would be one agent promising another's behaviour. The node names each stream at subscribe (the
  `Mycelium-Serve-Stream` response header, and `stream` in every request and `cancel` event it carries, additive); the
  SDKs send that name back on `rpc/respond` (`stream`, additive); the watcher keys what it waits for by stream
  (`served_call::Words`), so a confirmation, or an answer after the cancel, ends only its own stream's registration.
  A `stopped` naming no stream is refused `stream_required`, one naming a stream that was not handed the call (or that
  another principal opened, or for a call never streamed to the caller's principal) `not_your_stream`, an undeclared
  stream's `not_declared` (#806's review, L2), and one for a call the node did not cancel `not_cancelled`; nothing
  moves. Every stream handed the call is told on its own stream (`cancel` carries `stream`; #806's review, M3).
  **Tests, and what end-to-end cannot show:** an enveloped call reaches one stream at a node today — the envelope
  replay window drops a second stream's copy — so two declaring streams never both hold a registration of one call;
  `an_enveloped_call_reaches_one_stream_and_only_its_word_confirms` pins that reliance and the refusals by name
  (another principal's `stopped` among them, #806's M5, seen failing with both principal checks taken out — `rpc/respond`'s and the watcher's, either alone refuses it).
  The per-stream rule itself is shown at the watcher: `a_streams_confirmation_ends_only_its_own_registration`
  (`src/agent/http/served_call.rs`: two declaring streams of one principal on one call — one confirms, the other's
  stands until it confirms or answers), seen failing with `Words::ends` keyed by call. An answer *before* any cancel is
  still the call's one answer, whichever stream sent it, as before.
- **The SDK never claims a stop it was not asked for.** `rpc_confirm_stopped` / `rpcConfirmStopped` refuse on the
  client side — `CancelNotReceivedError`, nothing sent — unless that request's own stream received a `cancel` event
  for it (a `cancel` naming another stream does not count; a request built by hand, or whose `cancelled` / `signal`
  the caller set, is refused). This also closes the older-node case: an older node sends no `cancel` event, so it is
  never sent a `"stopped": true` it would deliver as an empty answer. Tests:
  `test_the_sdk_never_confirms_a_stop_it_was_not_asked_for` (`mycelium-py/tests/test_serve_cancel.py`) and
  `the SDK never confirms a stop it was not asked for` (`mycelium-ts/tests/serve_cancel.test.ts`), each seen failing
  with the check taken out; the confirmation's body names its stream (seen failing with `stream` dropped), and so
  does an answer (likewise). Both live suites now expect the client-side refusal.

**From #806's review (2026-11-17), fixed in the PR.** Each beside its test, seen failing first against the plant its
doc comment names (restored by copying a snapshot back and touching the file).
- **M1, check 9: the bridge's notice names its own id.** `forward_bridged` forwards each call under an id the bridge
  mints (`mint_forward_id`, `mycelium-bridge-{n}`), answers the requester under the requester's id, and names only its
  own id in `notifications/cancelled` — two requesters numbering from 1 no longer share an id at the server.
  `the_bridged_loop_stops_waiting_tells_the_server_and_promises_nothing_about_its_work` (a second requester with id 1
  while the server holds the first: two ids, the notice names the first's, the second answered under id 1), seen
  failing with the requester's id forwarded.
- **M2: a declaring stream holds at most 256 requests** (`read_ahead`, `readAhead`; the node's channel depth), so a
  busy worker's backlog still fills the channel admission reads. First built as a bound in the SDKs; **replaced in the
  confirm round (C1, below) by the node's own window**, since the SDK's bound stopped it reading `cancel` events. §116.
- **M3:** per-stream confirmation (the maintainer's decision 1, above); the `cancel` to every stream handed the call;
  the replay-window reliance stated and pinned; the "Not built" sentence corrected.
- **M4: a call without an envelope held a cohort place at each stream it reached** — first kept and stated;
  **reversed by the maintainer's decision of 2026-11-17** (the confirm round, below): one place per call.
- **M5:** another principal's `stopped` refused (`not_your_stream`), tested; the citation corrected.
- **L1:** every end but the stream's own confirmation goes through `release_unconfirmed`, including an answer before
  any stop, so no sweep between a read and a drop can record a confirmation (no fail-first test: a µs race).
- **L2:** an undeclared stream's `stopped` is refused `not_declared` (`an_undeclared_subscribers_plain_call_…`), and the
  SDKs return `False`/`false` on any `409`.
- **L3:** the maintainer's decision 2, above.
- **L4:** the Python example awaits the cancelled task before it confirms.
- **L5: a watcher keeps no payload** (`slim`): `a_watcher_keeps_the_nonce_and_not_the_payload`, seen failing with a clone.
- **L6: the watcher is placed before the event is sent** (`served_call::place`, then `start` or `withdraw`), so an
  answer that comes at once finds it (no fail-first test: the race has no await to widen).
- **L7: a call cancelled in the stream's queue is the node's own confirmed stop**, whatever the stream declared
  (`Admission::release_confirmed_by_node`): `a_call_cancelled_in_the_streams_queue_is_the_nodes_confirmed_stop`, with a
  test hook holding the loop's queue, seen failing with the admission dropped as it was.

**From #806's confirm round (2026-11-17), fixed in the PR.** Each seen failing first against its plant.
- **C1: a `cancel` is never held behind requests, and the bound is the node's.** Both SDKs stopped reading a
  declaring stream while their read-ahead queue was full, and so stopped reading `cancel` events. They now read
  without pause; the node hands a declaring stream at most `read_ahead` (1–256) requests the stream has not ended —
  by `rpc/respond` naming the stream, or 300 s — and leaves the rest in the stream's channel, whose fill admission
  reads (`SERVE_WINDOW`, `HttpCtx::serve_streams`, a papaya map: no lock).
  `a_declaring_stream_holds_no_more_than_its_window_and_a_cancel_is_not_held_back` (read-ahead 1; plant: the window
  never full); in each SDK, a cancel for the request in hand with two requests queued behind it and read-ahead 1
  (plant: the pause put back). **Stated:** a declaring worker that never answers what it takes stalls at its window
  until the requests expire.
- **C2: the bridge's ids are its task's alone**: `mycelium-bridge-{node}-{token}-{n}`, the token drawn through the sim
  seam (`rng_u64_from`) when the task starts. Asserted in the bridged test (plant: the node and token left out).
- **C3: a stream's name is 128 random bits**, drawn through the sim seam as an external input
  (`sim_seam::input("rpc-serve/stream-id", …)`: recorded, not redrawn, under a replay) from the operating system's
  generator — the seam's own `fastrand` streams are not unguessable. Asserted in
  `an_enveloped_call_reaches_one_stream_and_only_its_word_confirms`, which now names the sibling's real stream and
  is refused (plant: a counter).
- **C4: an answer ends only its own stream's registration.** A named stream counts only if the answering principal
  opened it; an answer naming none (an older SDK) ends that principal's streams and no other's.
  `an_answer_ends_only_its_own_streams_registration` (plant: any named stream taken, an unnamed answer ending all).
- **L7's gap:** a call cancelled in the queue of a stream that then closes is the node's confirmed stop too:
  `a_call_cancelled_in_the_queue_of_a_stream_that_closes_is_the_nodes_confirmed_stop` (plant: the old drain).
- **M4, decided 2026-11-17 (the maintainer): one cohort place per call, not one per stream.** A caller's budget is
  the caller's, and how many streams a server opens must not multiply what a caller is charged. The call's place is
  kept on its entry (`Words::place`, the first stream's; a later stream's is given back when it is handed the
  call) and released, explicitly, when the call's last stream registration ends (`served_call::leave`; not left to
  the entry's drop, which the papaya table's reclamation defers — the first build did, and the test held a place). Per-stream confirmation is
  unchanged: each stream still answers only for its own stop.
  `a_call_holds_one_cohort_place_however_many_streams_it_reaches` (a call without an envelope reaching two streams
  of one server: one place while both hold it, none once both have ended), seen failing with each watcher keeping
  its own admission's place (two). **Stated:** between a later stream's check and its handing the call out, that
  stream's own place is held too, briefly; and the test's two registrations end together (on the call's answer) —
  an unenveloped call carries no work registration, so nothing ends one stream's before the other's but the 300 s.

**From #806's second confirm round (2026-11-17), fixed in the PR, each as small as it could be made.** Each seen
failing first against its plant, but D3.
- **D1: a refused `rpc/respond` opens no window slot.** The release is sent only where the respond is taken — the first
  answer, an answer discarded after a cancel, an accepted confirmation.
  `a_refused_respond_does_not_open_the_window_and_a_bad_read_ahead_is_refused` (plant: the release before the respond
  is judged).
- **D2: `read_ahead` is validated**: a declaring stream's 0, a value above 256 or a non-number is refused `400
  invalid_read_ahead` in the route's JSON shape; an undeclared stream's is ignored. The same test (plant: the clamp).
- **D3: a cancelled call waiting in the stream's queue is answered on the loop's next turn**, whether or not the window has room (corrected in the third confirm round from "at once"; below):
  the lapsed check is now a pass over the queue ahead of the hand-out loop, not inside it. **No test drives the case
  itself** — a call can be in the queue while the window is full only when its check settled a seat claim beside the
  loop, which no fixture here produces; the pass is the one path the two queue tests
  (`a_call_cancelled_in_the_streams_queue_…`, `…_of_a_stream_that_closes_…`) already exercise.
- **D5: leaving and closing an entry are one step.** `ServedCall::depart` closes the entry in the update that removes
  its last stream, and `join` refuses a closed entry, so `place` takes a fresh one (a retry loop over
  `get_or_insert` and `remove_if` on the pointer).
  `the_last_stream_to_leave_closes_the_entry_and_releases_the_calls_one_place` (plant: `join` ignoring `closed`).
- **M4, staggered ends pinned** in the same test: with two streams on a call, the first to leave releases nothing and
  the caller's one place goes with the last (plant: the place given back at any departure). End to end the two
  cannot be staggered — a call without an envelope has no registration to cancel — so this is shown at the watcher.
- **D4:** §116 states the window's ceiling, the dropped request's 300 s, the raw client that never echoes `stream`,
  and M4's excess (at most one place per stream that stops reading).
- **D6:** no replay recording opens a serve stream (`tests/`, `mycelium-sim/`), so that the stream-id input is
  recorded and not redrawn under a replay is **established by reading only**. `scripts/check-sim-seams.sh` now knows
  `OsRng`, with a case in `scripts/test-check-sim-seams.sh` (seen failing against the old gate: counted 0). It counts
  the routed draw in `mesh.rs` (baseline 1) and **found four unrouted draws that predate this PR, in
  `mycelium-core/src/tls.rs`** (the CA's fleet number, its temporary files' tag, key generation): baselined in the
  open (23 → 27) with a row in the inventory's §2.2, not fixed here.

**From #806's third confirm round (2026-11-18): the window made simpler, not given another case.**
- **N1: one release rule, in one place.** *Every `rpc/respond` the node answers in the 2xx class, naming a stream its
  own principal opened, ends that request on that stream; any other answer ends nothing.* `gw_rpc_respond` judges
  the respond (`respond`) and applies the rule once, after the status is decided; the three per-branch releases are
  gone. It fixes the reviewer's case — a replica that lost the answer race was told `duplicate` and kept its slot for
  300 s — and keeps D1 (a refusal is not 2xx).
  `a_losing_replicas_duplicate_answer_frees_its_window_slot_too` (the reviewer's probe; seen failing on the head
  before the change: the losing stream was not handed the second call).
- **The promise check, and a hole it found.** A slot's release is the subscriber's word about its own stream. Before
  this change a respond that named **another principal's** stream released that stream's slot, if both had been handed
  the call and the name had leaked. The rule's "its own principal opened" closes it in the same place
  (`HttpCtx::serve_streams` keeps each stream's opener). `a_respond_naming_another_principals_stream_frees_nothing_there`
  (seen failing on the head before the change: the other principal's stream was handed the next call).
- **D3: the queue pass is a function, tested as itself; where it is called is established by reading.** `take_lapsed`
  takes lapsed calls out of the queue (`the_queue_pass_takes_the_lapsed_calls_and_leaves_the_rest`,
  `src/agent/http/mesh.rs`). **Corrected in the fourth confirm round (2026-11-18):** the function first took the
  window's state as an argument it ignored, and its test asserted only that; the argument and the claim are dropped.
  **That the loop runs the pass whatever the window — the call sits ahead of the hand-out loop, outside its `!full`
  condition — no test shows**: a plant gating the call on `!full` fails nothing. Driving it needs a checked call in
  the queue while the window is full, which happens only when a deferred seat-claim check lands after the window
  filled; the fixture that defers a check (`fleet_history_tests`) has no mint and no cancel, and joining the two is
  not done here ([ledger](../operations/what-is-proven.md#serve-queue-pass-runs-whatever-the-window)). **"At once"
  corrected** (§116, the comments): the pass runs on the loop's next turn —
  within a second with a full window (its timer turns the loop); with room in the window and a stream that is not
  asking, when the stream next asks or closes. **Stated, not fixed:** in that last case a cancelled, never-handed-out
  call's requester waits for the subscriber's next read; nothing turns the loop for a lapse. It was so before this
  PR's window; closing it needs the loop to wake on a queued call's lapse, a new mechanism not added here.
- **The inventory row** says three draws and one `use` line for `tls.rs`'s `OsRng`, not four sites.
- **Not built, a follow-up (the fourth confirm round): a bound on the window's release channel.** A subscriber that
  replays a respond the node already took is answered `duplicate` (2xx) each time, and each adds one entry to its own
  stream's release channel, which is unbounded; the loop drains one a turn. It is bounded in practice by the request
  rate (each replay is one inline check), and only the sender's own stream is affected. The hardening: a bounded
  channel of about twice `SERVE_WINDOW` with `try_send`, dropping on full, the 300 s sweep covering a dropped release.

**PR 4 (evidence), 2026-11-20: the soak ran, found a defect, and the row is not closed.** The build table's row —
*"the soak; the figures on `what-is-proven.md`; this row closed"*, exits 14 and 18 — each promise beside what it got.
Tests are in `src/agent/call_soak_tests.rs`. Every figure: Apple M2 Max (12 cores, 64 GB), macOS 26.6, release build
unless it says debug, two in-process nodes on loopback, one run, 2026-11-20, other builds running on the machine.

- **Enumerated** (rule 1), with what the soak drives and what it does not:
  - *where a provider decides a call* — `git grep -n "provider_enforcement::check(" -- src ':!src/**/*_tests.rs'`:
    `rpc_rx` (`rpc.rs`, **driven**: the skill both A2A and the gateway's dispatch reach), the registered-tool loop
    (`mcp.rs:196`, **driven**), the bridged MCP loop (`mcp.rs:521`, not driven), the SDK serve stream
    (`http/mesh.rs`, not driven); the built-in `llm.invoke` door (`llm.rs`, not driven);
  - *where a gateway dispatches* — `git grep -n "gateway_rpc_call_with_mandate(\|gateway_rpc_call(" -- src`: A2A's
    unary send (`a2a.rs:986`, **driven**), `/mcp` `tools/call` (`http/mcp_bridge.rs`, **driven**), and the function
    itself called by the test with a grant in slot 1 (**driven**: the both-slots lane); not driven: A2A's streaming
    send, the two LLM routes, `rpc/call`, the overlay route, `ServiceHandle`'s gateway call;
  - *where a cancel enters* — `git grep -n "cancel_at_door(\|cancel_mcp_call(\|fn cancel_call" -- src`: A2A
    `tasks/cancel`, `/mcp` `notifications/cancelled`, `GossipAgent::cancel_call` — **all three driven**.
  - **Not driven, stated:** a cancel that travels only by the KV (the forward is never suppressed), a cancel before
    the mint, another principal's cancel, an OIDC caller, a restart of either node, a network. Each has its own test
    in PRs 1a–3b; none at this count.
- *Exit 14, "10⁵ cancellable calls over a two-node fleet, half of them cancelled while running"* — **delivered over a
  gateway with no `[persistence]`; not delivered over one with it, where the soak fails (the finding, below).**
  `a_hundred_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` (`#[ignore]`, run once):
  100 000 calls in 24 min 10 s over a gateway with no `[persistence]`, 50 000 cancelled while running, 20 000 under both slots, every one reconciled. Six calls in ten come through `/a2a` (`tasks/send`, cancelled by `tasks/cancel`), two through `/mcp`
  (`tools/call`, cancelled by `notifications/cancelled`), two through the gateway's dispatch with a grant in slot 1
  (cancelled by `cancel_call`). In CI: `a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile`, 10³
  calls in batches of 20, on the strict `compliance,a2a` line (the module needs `a2a`).
  - *"Every cancelled call ends inside bound 1"*: for each cancelled call, the time from the gateway's revocation
    (the revoking checkpoint's `issued_at_ms`, sequence 2, read from the gateway's record) to the provider's
    **confirmed** stop (its stop record) is asserted under *F* = 2 s: n = 50 000, 4 ms p50, 13 ms p95, 16 ms p99, 27 ms max. What the caller waits, from the
    cancel it sent to its answer, is reported beside it and **not asserted**: 88 ms p50, 284 ms p95, 613 ms p99, 1.64 s max — the stop is reached in milliseconds and the answer then waits on each node's evidence journal (through `cancel_call`, whose answer is the provider's receipt, 7 ms p50 and 29 ms max).
  - *"`running_count` is asserted as registrations (two per call under both slots)"*: in every batch, once every
    call's handler has started and before anything ends one, the provider's `running_count` equals the batch plus
    one for each both-slots call, and the gateway's own is 0.
  - *"No call ends without a stop record or its own completion"*: the provider's stop records name exactly the
    cancelled calls' terms — scope `call:{term}`, issued by the gateway, each a confirmed stop — and none of a
    completed call; the handlers that finished are exactly the calls that were not cancelled; every answer says
    which (`stopped:{i}` or `cancelled`, against `done:{i}`).
  - *"Both nodes' views return to zero after the last window"*: the gateway's views are `(0, 0, 0)` and it holds
    nothing as issued; the provider's `call:` windows are 0; and once the gateway's collector has run past D-5's
    floor neither node's KV holds a `call/` record (two collected per call). **Not zero, pinned:** the provider's
    checkpoints and revoked sets still hold one `grant:` scope for each both-slots call — an authority forgets a
    `call:` scope with its window and **never forgets a `grant:` scope** (`RevocationView::forget` has the one
    caller). That is the grant path's (X3, I3), found here, and a ledger row
    ([ledger](../operations/what-is-proven.md#authority-grant-scopes-not-reclaimed)).
  - *The counters reconcile*: one mint a call, none refused; no window, checkpoint or hold refused at either
    authority; no cancel unmatched, the `/mcp` table neither full nor colliding and empty at the end; no
    cancel-forward refused; every `cancel_call` receipt a stop or `delivery_unknown`, counted.
- **The finding: over a gateway with `[persistence]` under `sync_mode = "flush"` (what every durable run here
  used) the soak fails, at the collector's pass — and the defect is wider than the collector (§9 O10, as #816's
  review corrected it).** Every run over a
  durable gateway that was long enough to meet a collector pass with a backlog (two release, five debug) first
  stalled between calls 1 100 and 2 600, 60 to 130 s in, and failed there or at a later pass, each a different way: a call answered `tool invocation timed out` after the gateway's 30 s; a batch that outlived its 30 s windows,
  all 50 of its cancel-forwards unanswered; 35 of 100 calls not minted in 60 s. With batches of 50 and of 200 it
  failed at the same clock time, not the same count; with the gateway's persistence off it passed. The cause, by
  reading and by a test that isolates it:
  - `start_collector` runs `call_issuer::collect` each minute, and a pass deletes every record past its floor in one
    go — at the soak's 20 calls a second, some 2 400 records;
  - each delete is a WAL append (`kv_delete` → `append_try`), and under `SyncMode::Flush` the WAL's writer syncs
    each record it is handed, one at a time (measured: 9 ms a durable pair's write here, so a sync is about 4.5 ms);
  - a revoke is a required-sync write (`kv_set_requiring_sync`), and that write is **durable first — nothing is
    applied, gossiped or forwarded until its own sync returns**. So a cancel asked for during the pass waits for
    every delete queued ahead of it, and the mint of a new call waits the same way.
  - `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog` (`#[ignore]`: **it fails today** — at the time; un-ignored and passing since §9 O11 PR 1 (#824)):
    500 calls minted and past their floor, the collector's pass, then a cancel — on disk after 13.7 s (release; 4.3 s on a debug run an hour earlier — the disk's sync time on a machine other builds were writing to), against
    8 ms with the WAL quiet. A minute's records at the soak's rate are more than twice that backlog; the
    soak's windows are 30 s, so calls cancelled then ran to their windows. **It measures the revocation reaching
    disk**, which O10's chosen fix does not change — only O11's group commit would pass it — so it is O11's test
    (#816's confirm round, R2).
  - **Not fixed here.** The PR first named three fixes, all about retention or the WAL; #816's review added a fourth,
    forwarding the cancel beside the durable write (with 20 calls in flight the mint's two writes took 250 ms p50 and
    with 50, 600 ms, in debug runs, each waiting its turn). None is small and local. **Decided 2026-11-20 (below):**
    the fourth, in its own PR; WAL group commit its own row (§9 O10, O11;
    [ledger](../operations/what-is-proven.md#call-cancel-behind-collector)). **The CI soak
    therefore runs without `[persistence]`**, stated in its doc comment: with it, a 10³ run would pass or fail by
    whether its runner was still minting at the minute.
- *Exit 18, "S-cancel's figures are re-run on I4's shipped code and dated … the provider's `assess`, the gateway's
  mint with its durable write, the bytes, and bound 1 with its n"* — **delivered; met on the exit as amended
  2026-11-20** (no DPoP proof travels in the envelope, by I5's design; the exit's text records it):
  `the_call_mandates_costs_are_measured_on_the_shipped_code` (`#[ignore]`, release): `assess_call` of a `call:`
  mandate with its carried checkpoint 117.5 µs mean / 114.8 p50 / 157.2 p99 against a `grant:` mandate whose
  checkpoint the view holds 78.5 / 76.8 / 107.1 µs (20 000 of each, interleaved, three repetitions within 1 µs of
  each other on the mean); framing with the mint 88.7 µs against 26.1 µs without (four signatures: the mandate, its
  possession proof, its first checkpoint, the window record); its two durable writes 9.14 ms mean / 9.27 p50 / 11.82
  p99 (n = 500, one at a time, `SyncMode::Flush`); bound 1's n is the soak's. *"The bytes include the worst-case
  envelope: `ot` with its DPoP proof, a client grant with `cs`/`cn`, and the `call:` mandate with its base64
  checkpoint, against the 8 KiB cap"*: `the_worst_case_envelope_fits_the_cap_and_its_bytes_are_stated` (CI) —
  `cm` 945 B as JSON on the frame measured, 239 B of it the checkpoint; the worst-case envelope — an exchanged token `ot` (712 B, RS256) under the gateway's `so` (90 B), a client's grant bound to its resource and policy revision (825 B) with `cs` (149 B) and `cn` (57 B), the resource claim (27 B), and `cm` — **at most 3 293 B of the 8 192 B cap**, computed with every byte of its two array-encoded signatures at three digits (3 037 B at the least; the frame measured was 3 239 B); an `ot` of up to **5 609 B** fits beside the rest whatever the signatures, and one of 5 866 B never does (each checked on 20 frames a run, and the test run 100 times without a failure).
  **Stated:** the envelope carries no DPoP proof — the proof goes to the IdP with the exchange; the token is
  DPoP-bound (`cnf.jkt`) and carried under the gateway's `so`. *"A producer past the cap is shown refusing by
  name"*: PR 2's `an_envelope_past_the_cap_with_its_call_mandate_is_refused_by_name_and_writes_nothing`. *"The
  spike's row there is replaced by the shipped one"*:
  [ledger](../operations/what-is-proven.md#call-mandate-carried-checkpoint-cost).
- *PR 1a's "to be measured in PR 4 under exit 14, the soak, as resident memory per held window on both nodes, at the
  64-byte term cap"* — **delivered, apart from the soak** (the soak's terms are the gateway's own `c{n}`, 20 bytes;
  the cap needs hand-made terms): `the_memory_a_held_call_window_takes_is_measured_on_each_node` (`#[ignore]`,
  release), 60 000 calls with 64-byte terms, the process's resident set read after each of three steps: a call's two
  records in a node's KV **1 780 B** (926 B of keys and values), the gateway's issued entry **331 B**, a provider's
  authority view **1 377 B**. So a gateway holds about 2.1 KiB per call it minted, a provider about 3.2 KiB per window
  it admitted. S5's 675 B was the view counted by structure at short scopes; resident, at the cap, it is twice that —
  and `MAX_CALL_WINDOWS`' doc comment, which said *"under 1 KiB, so the cap is under 256 MiB"*, is corrected to the
  measurement (about 345 MiB for the view at the cap). During the soak the whole process — both nodes — went from
  32 MiB to 833 MiB resident. **Attributed by #816's reviewer** (10⁴ calls, live heap by allocation site): mostly the
  compliance audit chain (2.6 `sys/audit/` records a cancellable call, held by every node until an operator prunes —
  pre-existing, a ledger row of its own), then `call/` tombstones (two a call a node for 50 minutes), grant use
  markers (7 days) and the never-forgotten `grant:` scopes (about 430 B each); the harness under 4%; **not a leak in
  I4's structures** (the heap fell to 9.4 MB once both nodes were dropped). The 10⁵ figure is scaled from that run,
  not attributed itself; resident set was the wrong instrument for "did it fall"
  ([ledger](../operations/what-is-proven.md#call-window-memory)).
- **From #816's review (2026-11-20), fixed in the PR.** Each code fix beside the test that shows it, seen failing first.
  - **A stopped call could be answered `not_running`** (a race since PR 3a). A cancelled work guard's drop removed its
    registration under row 48 and pushed its stop record under row 49 afterwards; the provider's answer to a
    cancel-forward reads the registrations and then the record (`call_cancel::answer`), and between the two steps
    found neither. **Fixed:** the record is kept first, the registration removed second — three flat acquisitions.
    `a_stopped_calls_registration_is_removed_only_after_its_stop_record_is_kept` (`gateway_authority.rs`): a hook
    between the steps reads as the answer does — still registered, the stop on record; seen failing with the old order
    planted back (at the hook the registration was already gone, `(0, 0)`). **Enumerated** (`git grep -n "running.lock()\|stops.lock()"
    -- src/agent/gateway_authority.rs`, and `git grep -n "call_registrations(\|call_stop_recorded(\|work_ended()"
    -- src`): the registrations are read by the sweep (it cancels what is registered; a registration that outlives
    its record by an instant is already cancelled and is not cancelled twice), `running_count`, the guard's own
    `unconfirmed` and `confirmed_by_node`, and `call_registrations`; the records by `stop_records`,
    `named_stop_records` and `call_stop_recorded`. The one reader of both is `call_cancel::answer`, at its first look
    and in its wait: in the new order it sees the registration and waits for `ended` (notified after both steps), or
    sees none and finds the record. **The soak now asserts the receipt's class on every lane** — a stop, or no answer
    in time — where it asserted `cancel_call`'s alone.
  - **R1, from the confirm round — a window the reorder opened, closed here.** With the flag read before the
    registration was removed, a sweep landing between the two (the one `call_cancel::answer` runs among them) could
    cancel work already ending on its own; it was then removed with no record, and a forward answered `stopped` for a
    call it never stopped. The flag is set only by `sweep`, under row 48, so the drop now reads it and, if clear,
    removes the registration **in that one hold**. When a cancel and a completion race, whoever takes row 48 first
    decides: the guard — the call completed, no record, a forward answers `not_running`; or the sweep — the stop was
    asked before the work ended, a record, `stopped` (the rung `CancelClass::Stopped` already names, *"the work
    promised to stop and has ended"*, #799's L4). `a_sweep_never_cancels_ended_work_and_a_cancelled_guard_always_leaves_a_record`
    (`gateway_authority.rs`): a sweep at the drop's start cancels the still-registered work, and the record is there;
    seen failing with the previous shape planted back (no record). The readers enumerated above re-checked: the sweep
    can no longer find an uncancelled guard that has begun to end; `answer` reads a registration, or a record, or
    neither only for a call that completed.
  - **The envelope test was flaky by construction** (17 of the reviewer's 40 runs): it searched for the largest `ot`
    over frames whose size is not repeatable. It now computes the envelope at its most and at its least and asserts
    against those.
  - **The CI soak could overlap the node's own collector pass** and count a key twice: it asserts the KV, and the
    counter as a floor. **A failing soak left its CA directory behind:** removed by a guard on every path. **The
    pinned defect test could pass unfixed** on a fast disk: it asserts the cancel's latency against the quiet write's.
- **What decision 7 leaves untested** (the both-slots lane hands each grant's first checkpoint to the provider's
  authority): the `grant/` records and their durable writes at the gateway; the grant feeder, which rescans all of
  `grant/` on every write and would be quadratic at this count; a grant's revocation at scale; the collection of
  grant records. **The 49 frames dropped at the gateway** in the dated run are not explained and were not reproduced.
- **Decided 2026-11-20 (the maintainer, on #816).**
  1. **O10's fix is the fourth candidate:** the gateway forwards the cancel at once and holds only the caller's
     acknowledgement for the durable write. It reverses the rule that a revocation the disk refused *"stands in this
     process only, and is not forwarded"* (`CancelRefusal::NotDurable`): under the new rule, if the durable write then
     fails, the call has still been stopped, and the caller is told the cancel was not durable. **Built as its own PR
     after #816 merges, not here.** After it, exit 14's soak is re-run over a durable gateway under `sync_mode =
     "flush"` and under the default, and the row closes only after that. **WAL group commit** becomes its own row
     (§9 O11), before the wave 1b release. The collector-only fixes ((a), (b)) are not taken.
  2. **Exit 9 is amended to the measured figure** (1 377 B per held scope in the provider's view), and met on that
     wording.
  3. **Exit 18 is amended to the envelope as shipped,** after the check the decision asked for: I5's design
     deliberately carries no DPoP proof to the provider (S-exchange, § The provider's check; the verifier's sender
     binding in `src/agent/exchanged_token.rs`). Met on that wording; the room left for `ot` under the cap is 5 609 B.
  4. **Recorded 2026-11-21 (the maintainer's decisions on §9 O11):** WAL group commit is two PRs. **O11-1**, group
     commit in the writer, is delivered (#824): `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog`
     passes un-ignored. **O11-2**, the inbound reader stops awaiting a per-record sync under `flush`, is next; exit 14's
     `flush` soak waits on it, so this row stays open until O11-2 and that soak (O10's PR, #821, has merged). The journals' writers are
     §9 O12, not this row.
  5. **Recorded 2026-12-10: O11-2 delivered, the `flush` soak passed, the row closed.** The reader under `flush` queues
     each received record and does not await its sync (§9 O11, *PR 2, closed on evidence*); the 10⁵ soak over a durable
     gateway under `flush` then passes on that tree (below, exit 14). No exit is amended.
- *"This row closed"* — **closed 2026-12-10**, by §9 O11's PR 2: exit 14 is met over a gateway that keeps exit 11's
  promise, under the default `sync_mode` and under `flush` (exit 14, below). Each of the other seventeen exits is
  quoted beside its evidence below, checked against this tree for the closure (every test named below found by `git
  grep -n "fn {name}"`; the three `#[ignore]`d measurements of exits 9, 10 and 18 re-run on it in release, 2026-12-10, and passing); the *Not built* items
  inside them are stated, and stay stated, as each exit's wording allows (exits 5, 8, 15 and 17), not hidden by the
  closure. The closure is to be checked by someone who did not write the PR (policy rule 2).

**The row's exits beside their evidence (2026-11-20; exit 14 completed and the index re-checked 2026-12-10 — the row's closure).** Each promise is quoted in
the *Delivered by* blocks above; this is the index, checked against the tree (`git grep -n "fn {name}"` finds each).
1. *Establishment* — `a_call_mandate_is_established_from_its_carried_checkpoint_and_registered` (`gateway_authority.rs`);
   the stripped forms and -32031: `a_cancellable_call_runs_only_registered_under_its_call_mandate_and_a_cancel_stops_it`
   (`call_admission_tests.rs`).
2. *The holder and the second slot* — `a_call_under_a_grant_and_a_call_mandate_is_registered_under_both_and_either_stops_it`,
   `a_call_mandate_lifted_from_another_envelope_of_the_same_gateway_is_not_established` (`call_admission_tests.rs`);
   `a_call_mandate_in_the_first_slot_is_not_a_callers` (`gateway_authority.rs`).
3. *Entitlement, negatively* — `a_call_mandate_counts_only_from_the_gateway_that_issued_and_holds_it`
   (`gateway_authority.rs`); `only_a_gateway_with_minting_on_mints_a_call_mandate` (`call_mint_tests.rs`).
4. *A cancel stops admitted work within bound 1* — `a_clients_call_through_the_gateway_is_minted_admitted_and_stopped_by_a_cancel`
   (`call_mint_tests.rs`), and the soak's n.
5. *The race* — `a_revoked_term_is_refused_and_running_work_is_stopped_when_the_revocation_arrives` (`gateway_authority.rs`),
   `a_revocation_written_during_admission_is_read_or_fed_never_missed` (`call_mandate_tests.rs`),
   `a_call_cancelled_between_the_preflight_and_the_registration_is_refused` (`call_admission_tests.rs`); presented
   again: `rpc_rx_drops_a_replay_unanswered` and `the_mcp_tool_loop_drops_a_replay_unanswered` (`gateway_caller.rs`),
   `a_cancelled_call_presented_again_after_a_wal_only_restart_is_refused_and_another_runs` (`call_mint_tests.rs`).
   **Not built as a test:** `Stale` past the envelope's 300 s for a cancelled call, and the stepped-back clock.
6. *Refused before the handler* — `a_call_cancelled_between_the_preflight_and_the_registration_is_refused`.
7. *The cancel doors revoke* — `tasks_cancel_revokes_before_it_removes_and_only_for_the_tasks_owner`,
   `notifications_cancelled_cancels_the_callers_own_call_and_no_one_elses`,
   `the_mcp_cancel_table_is_bounded_and_counts_what_it_refuses`, `a_cancel_forward_stops_a_running_call_without_the_kv`,
   `a_cancel_forward_from_another_node_is_refused_and_the_call_keeps_running` (`call_cancel_tests.rs`). **Changed,
   stated in PR 3a:** the A2A revoke is awaited, not spawned.
8. *The unbounded classes* — `a_cancel_of_work_whose_agent_made_no_promise_to_stop_is_unbounded`,
   `no_answer_is_delivery_unknown_and_the_kv_still_stops_the_call` (`call_cancel_tests.rs`). **Not built:** the drain
   class's bound in the receipt.
9. *Reclamation with the feeder running* — `a_call_scope_is_held_for_its_window_and_only_where_it_was_admitted`
   (`gateway_authority.rs`), `a_node_holds_only_the_calls_it_admitted_and_only_for_their_windows`
   (`call_mandate_tests.rs`); the memory, **met on the exit as amended 2026-11-20** (1 377 B per held scope, measured):
   `the_memory_a_held_call_window_takes_is_measured_on_each_node` (`call_soak_tests.rs`, `#[ignore]`, release).
10. *The sweep's hold* — `a_hold_reclaims_at_most_its_cap_and_a_sweep_reclaims_everything_expired`,
    `row_43s_hold_is_measured_at_the_caps` (`gateway_authority.rs`, `#[ignore]`); lock-order rows 43 and 48.
11. *Durability* — `the_mints_records_are_on_disk_before_the_call_is_sent_or_nothing_is_sent`,
    `a_cancelled_call_presented_again_after_a_wal_only_restart_is_refused_and_another_runs` (`call_mint_tests.rs`),
    `a_call_minted_before_a_restart_is_established_after_it_and_a_revoked_one_refused` (`gateway_authority.rs`). **What
    this promise costs under load is the finding above.**
12. *Retention* — `a_calls_records_are_collected_past_their_floor_by_their_issuer_and_by_no_other_node`,
    `each_owner_collects_only_its_own_grant_records_and_the_holder_reads_expired`,
    `a_forged_or_missing_record_at_a_calls_keys_moves_neither_the_gateway_nor_its_collector` (`call_mint_tests.rs`).
    **Changed by decision (2026-11-15):** no node deletes another agent's record (`kv_delete_held` withdrawn).
13. *The issuer down* — `with_the_issuer_down_a_running_call_ends_at_its_mandates_window`,
    `at_the_default_window_a_running_call_ends_300_s_after_its_mint` (`call_mint_tests.rs`);
    `the_call_mandate_settings_refuse_what_cannot_hold` (`mycelium-core/src/config.rs`).
14. *The soak* — **met** (2026-12-10; until §9 O11's PR 2 it was open in part — after §9 O10's fix): under the default
    `sync_mode` it passed on 2026-11-21 (`I4_SOAK_PERSIST=async`, 10⁵ calls in 43 min 42 s, bound 1 n = 50 000 at 4 ms
    p50 / 35 ms max, every forward `stopped`); under `flush` it failed then at batch 4 000 (3 min 36 s in): the batch
    outlived its 30 s windows with every call running only after 14.2 s (the mints waited at the WAL) and the cancelled
    calls' answers 17.2 s late (the gateway's connection reader waited on the WAL for each inbound record), bound 1
    holding up to there — both §9 O11's. **The row closes (the maintainer, 2026-11-20) only once the soak passes under
    both.** **Met under both, after §9 O11's two PRs, on the tree of O11's PR 2** (release, Apple M2 Max, macOS 26.6.2,
    two in-process nodes on loopback, one run each, other builds running;
    [ledger](../operations/what-is-proven.md#call-soak)): `I4_SOAK_PERSIST=flush` (2026-12-10, on the head with the bounded inbound lead), 10⁵ calls in 32 min 45 s,
    50 000 cancelled while running, 20 000 under both slots, every one reconciled; bound 1 n = 50 000 at 4 ms p50 / 8 ms
    p95 / 11 ms p99 / 16 ms max, asserted under *F* for each; every forward `stopped` (50 000), none unanswered; no frame
    or signal dropped on either node; the mint's two writes 41.3 ms p50 / 753 ms max; the bounded inbound lead never bound it: the soak's gateway sets `snapshot_wal_threshold` to 10⁶, so its lead was 2 000 000 records, and its readers waited at it 0 times, no append dropped. **The bound at the default threshold was not exercised by the soak**: its gateway sets `snapshot_wal_threshold` to 10⁶ (a lead of 2 000 000), and the 10³ `flush` shape re-run on the head with the peak logged (2026-12-10, 51 s, bound 1 max 13 ms, every forward `stopped`, nothing dropped) peaked at **27 units in use against the shipped default lead of 20 000**, 0 waits; the bound itself is shown by the unit tests (`connection.rs`, the lead tests). Under the default, `I4_SOAK_PERSIST=async` (2026-12-10, on the head before the lead, which changes nothing under `async`): 10⁵ calls in 27 min 55 s, bound 1 at 4 ms p50 / 7 ms p95 / 9 ms p99 / 16 ms max, every forward `stopped`, nothing dropped. The 10³ shape (2026-12-09, the head before the lead) under `flush`, `async` and no `[persistence]`: 51 s, 48 s and 48 s, each passing with every forward `stopped` and nothing dropped (bound 1 max 6, 8 and 11 ms). **Exit 14
    is met; with it the row.**
15. *Compatibility* — `a_cancellable_allowances_permit_says_so_and_no_constructor_does` (`action_evaluator.rs`),
    `a_cancellable_rule_and_a_rule_that_would_require_a_call_mandate` (`capability_config.rs`). **Not built:** a test
    against a ≤ 2.37 reader.
16. *The incremental feeder* — `the_call_feeder_reads_only_the_key_that_changed_and_only_for_a_window_it_holds`
    (`call_mandate_tests.rs`), counted where the KV is read, not timed.
17. *The serve paths stop* — `a_cancel_reaches_an_in_process_serve_loop_through_authority_lapsed`,
    `a_declared_subscriber_is_served_a_cancellable_call_and_its_confirmation_is_the_stop`,
    `a_declared_subscribers_result_after_the_cancel_is_discarded_and_not_a_confirmed_stop`,
    `an_undeclared_subscribers_plain_call_is_stopped_by_the_node_and_recorded_unconfirmed`,
    `the_bridged_loop_stops_waiting_tells_the_server_and_promises_nothing_about_its_work` (`call_admission_tests.rs`).
    **Established by reading, not gated:** the queue pass's position
    ([ledger](../operations/what-is-proven.md#serve-queue-pass-runs-whatever-the-window)). **Not built:** a bound on
    the serve window's release channel.
18. *The measurement* — **met on the exit as amended 2026-11-20** (no DPoP proof in the envelope, by I5's design):
    `the_call_mandates_costs_are_measured_on_the_shipped_code` (`#[ignore]`, release) and
    `the_worst_case_envelope_fits_the_cap_and_its_bytes_are_stated` (CI), `call_soak_tests.rs`; the room left for `ot`
    under the 8 KiB cap beside everything else, whatever the signatures' bytes: **5 609 B**.

#### I4a · Sign the grant request, `consumed` and `refused` records, then let each owner collect its own — *follow-up of I4, agreed with the maintainer 2026-11-15 — **not buildable until written***

*Why:* I4's collector is owner-only (the maintainer's decision of 2026-11-15: each agent's retention is a promise about
its own records), so it deletes only what its owner signed. Three `grant/` records are unsigned, and so nothing
collects them today; the [owner-signed inventory](../wiki/dev/owner-signed-records.md#grants-mandates-and-cancellation)
records each as *Does not hold* (the request, `consumed`), or *Outside: availability* (`refused`).

*Delivered of this row (2026-12-27, #1167):* **`revoked` is signed by the issuing node**, the grant's checkpoint at sequence 2 at a key of its own, kept there
by that node, and shown to nobody on another's word; anything else there refuses at the doors. Its collector removes it with the grant's other
records. Evidence in the inventory's row. **`refused` is signed by the node that answered** (#1222, `grant/refusal`), read by the
owner-signed rule at every reader, and collected by its owner; with no window for unsigned ones, since 3.0 reads no 2.x data. *Not
delivered:* the request and `consumed` are unsigned as before, and
[what a member can do with each](../features/grants.md#what-it-guarantees-and-what-it-does-not) is on the feature page. A member
who removes or writes over `issued` prevents no revocation at a node that remembers issuing the grant (#1219).

What nothing collects today, the C3 bound of #794's round-2 review, as `deprecations.md` §110 states it: unsigned
`grant/` records, legacy markers, records whose owner does not run the collector, and a departed gateway's `call/`
pairs.

The row's promises, to be written into a buildable row:
1. **Each record is signed by the agent that wrote it, under the writer's key** (the path names the holder, not the
   writer): the request, by its writer —
   the agent's own node for a node holder (`state_machine.rs`, `transition_invoking`), the gateway that received
   `POST /gateway/grants/request` for a client holder (`gw_grant_request`); `consumed`, by the agent that commits the
   grant (`state_machine.rs`, the commit that writes it); `refused`, by the issuing gateway
   (`decide_grant`). Read by the owner-signed rule: verified at read, a failed record
   read as absent and counted, absence failing closed, and a forged-record test.
2. **Once signed, each owner's collector deletes its own expired records.** The holder's `expired` answer then needs
   only the minimal record this row names, not the whole request.
3. **Legacy unsigned records are read for one release behind a counter, then refused**, as §9's O3, O5 and O6 do.

#### I2 · CA succession by a pre-committed successor — *written from S-succeed ([note](spikes/2026-11-07-s-succeed.md), 2026-11-07; evidence at tag `spike/s-succeed-2026-11-07-r2`) — **buildable: R1–R4 resolved, decided 2026-11-12***

*The release rule (the maintainer's decision of 2026-12-04, narrowing decision (e) of 2026-11-15):* a release is no
longer blocked while `CA_GENERATION_OID_IS_PROVISIONAL` is `true`; it is blocked when a release build enables
`provisional-ca-generation`, which compiles only with `--cfg mycelium_unstable_provisional_oids`
(`scripts/check-release-blockers.sh`, `scripts/check-provisional-oid-cfg.sh`, `RELEASING.md` § 2, `deprecations.md`
§185). The constant is reported as a warning naming it. A shipped node still makes and reads no `caGeneration` root
until the registered arc replaces the OID. **The registered arc (rev 0.39; released in v2.42.0):** the OID is
`1.3.6.1.4.1.67762.2.1`, `CA_GENERATION_OID_IS_PROVISIONAL` is `false`, and a shipped node makes and reads a
`caGeneration` root and runs `tls commit`; a CA or a committed successor under the retired arc `1.3.6.1.4.1.32473.2.1`
reads `CaGenerationError::Retired`, never generation 0 (`deprecations.md` §196; §8's row "PEN 67762"). The rule above
stands for any OID set provisional again; `provisional-ca-generation` is kept as a test switch only.

*Build (2026-11-15):* **PR 1 of 3** — one root in `ca_cert_pem`, the distinct subject, the reload path and the roots
generation over the two certificate caches; the split, each promise's evidence, and a finding on the row's `2.25` OID
choice (rcgen writes `u64` arcs only) are in §8's row "I2 (PR 1 of 3)". **PR 2 is split in two** (2026-11-16): **PR 2a**,
standing under changed roots (`caGeneration` under a provisional PEN arc, `legacy_closed`, the kept anchors,
`RaisedWithCert`, the review's must-address 6–8), and **PR 2b**, the succession protocol; §8's row "I2 (PR 2a of 4)".
**PR 2b is split in four** (2026-11-17, so each can be reviewed whole): **2b-1**, the old CA's commitment
(`ca-commit.pem`, `tls commit`), a node's pin of it, the KV copies for detection, and the anchor journal's compaction;
**2b-2**, the successor-signed record, its gateway door and the Widened phase under `succession/` (its phases read a successor only from a pin that verified at this start: #812's C4 — and `CommitmentState::pinned_for` returns a commitment **without** its `active` flag today, so that accessor must change, or gain a verified-only sibling, for the rule to be enforced rather than remembered); **2b-3**, cutover and
narrow with their counters, the window floor, `fleet_ca_path`; **2b-4**, the acceptance record, exit 4's gateway hold,
`id.ca_succession_committed` and the profile revisions. §8's row "I2 (PR 2b-1 of 7)" states what each holds.

**The maintainer's decision of 2026-11-17, as a promise: the kept-anchor budget counts the anchors a node keeps now.**
It replaces decision (4) of 2026-11-16 ("32 per node life … a compaction … is a later follow-up row, not built") and
answers the must-address item below. A node promises, about its own journal: (i) the cap of 32 kept certificates per
peer (65,536 in all) applies to the anchors it **currently keeps**, not to every one it ever kept; (ii) the identity
journal is **compacted crash-safely** — the live set written to a new file, that file fsynced, renamed over the
journal, the directory fsynced, the order the persistence invariants require — so dropped anchors stop counting and
`anchors_durable_for(kept_certs())` can answer `true` again on a long-lived node; (iii) a node keeping more than 32
anchors of one peer **at once** is still refused by name; (iv) both crash windows are tested, a crash before the rename
and one after it; (v) the on-disk format gains nothing (the same frames, fewer of them; the temporary is
`revocations.journal.compact`, removed at the next open), so no golden fixture is added. Built in PR 2b-1 (§8).

**The maintainer's decisions of 2026-11-18 on PR 2b-1 (#812), as promises.**
- **A pin is per predecessor CA (the review's F3).** A pin is the node's own promise: "I accept no other successor
  from this CA". The successor's own commitment to *its* successor is a different promiser speaking about its own
  succession, and does not contradict it. So a node keeps its CA0→CA1 pin, and once it trusts CA1 — CA1 is a root it
  trusts — it may pin **one** commitment from CA1, from the operator-placed file only, exactly as the first. A second
  commitment from the **same** predecessor is still refused and counted (the stolen-key case). There is no in-band
  supersession of a pin: an operator changes a pin by removing it. The KV stays detection only: a copy is compared
  with the pin held for **that copy's** predecessor, and a verifiable copy from a predecessor the node holds no pin
  for is not a conflict. **The layout:** one file per committing CA under the node's own
  `{auto_cert_dir}/succession/`, `pin-{predecessor}.pem`, `{predecessor}` the 64 hex digits of the SHA-256 of the
  committing CA's certificate; removing the pin for one CA is removing that one file, and touches no other. A pin
  stands when its committing CA is a root the node trusts, or its successor is, or its successor is the committing
  CA of another pin that stands; one that does not refuses the start naming that file and the remedy. Built in PR
  2b-1 (§8).
- **The five choices PR 2b-1 raised, all accepted:**
  1. **`id.ca_succession_committed`, its page and the profile revisions are held** for PR 2b-4 and the PEN
     registration: no shipped build can make a commitment, so requiring one would refuse every secure-profile start.
     *(Rev 0.39: the PEN half is met — a shipped build makes a commitment since the registered arc — and the guarantee
     stays held for PR 2b-4, which defines it.)*
     **For 2b-4:** `CommitmentState::committed()` is "a pin whose committing CA is still trusted", which is `false`
     after narrowing and on a node first started on the successor's files; the guarantee must be defined so that
     neither a completed succession nor such a node fails the profile.
  2. **Each pinning node republishes its own copy**, under its own key, with the scan's bounds (4 KiB a copy, 1,024
     copies a scan, the skipped gauge).
  3. **An unassessable pin refuses the start**; the refusal names the way out, and warns that `succession/` holds
     phase memory from PR 2b-2, so the remedy is to remove the one pin file, never the directory.
  4. **No in-band supersession; the operator removes the pin** — per predecessor, as above.
  5. **Narrowed when a kept anchor is not journaled is PR 2b-3's**, and the row states now: **a `false` answer from
     `anchors_durable_for` does not persist Narrowed** — the node stays widened and counts it — because narrowing
     with an un-journaled anchor and then restarting loses that peer's standing.
- **The maintainer's decision of 2026-11-20, on the operator's file beside a pin (#812's confirm round, C1):** the
  difference stays as built. A node that **holds a pin** and is given a commitment from a CA it does not trust yet
  starts — the file is reported (`ca_commitment_file_untrusted_ca`), nothing is pinned, and it is read again at the
  next start; a node with **no pin** refuses the start on the same file. `EARLY_COMMITMENT_BESIDE_A_PIN_STARTS`
  stays `true`. Every other file a node cannot assess refuses the start in both cases. Whether a pin file should
  carry its committing CA's certificate, so that a spent pin can be verified at a start (C4), is PR 2b-2's.

*Note (rev 0.19, 2026-11-12):* **CR5f** of the [critique plan](external-critique-2026-11-12.md) — the *Partly*
conditions of `sys/identity-signed/`, `sys/identity-cert/`, `sys/revocation/` and `sys/client-cert/` — is written
as a row with this one, because these are the records succession touches.

Decided (D4): `ca-commit.pem`, `tls commit`, `tls succeed`, the successor-signed record with its window end, act-once
and persist, a **gateway door** *(new)* that publishes the record (as I1's does), the shadow counted, the offline node
cut off and counted, the next revision of each profile (`secure-single-domain`, `secure-multi-domain`) requiring `id.ca_succession_committed`.

**From the spike:** a node on `cert_pem` with no CA key **re-roots live, without a restart**. Two live nodes (A, B)
stayed up through widen, cut over and narrow. A fresh node holding a successor certificate joined live A, and A, once
cut over, presented its own successor certificate on a socket to a node that trusts only the successor. Building the
material took 0.97–1.14 ms, `activate` 23–26 µs and the whole call 1.23–1.40 ms, and an existing session carried the next
write in 25–29 ms.
A new node's first write reached A in the same time as a control join. Measured: that time tracks
`health_check_interval_secs` and not `handshake_timeout_ms`. Inferred, not measured: the mechanism is the anti-entropy pull
on a tick, and whose tick it is has not been attributed. The note gives each figure with its run.

`main` has no such path:
- `cert_verifier` and `fleet_server_verifier` are fixed for the node's life;
- `RotationMaterial` comes only from `generate_rotation_after`, which needs `ca-key.pem`;
- `build_rustls_configs` builds a store of one root;
- `pem_cert_to_der` reads only the first certificate of `ca_cert_pem`.

The re-root does **not** survive a restart. The node's identity key after succession is its **current** key, re-issued
under the successor; `rotate_identity` still cannot run on the off-node posture.

**What:**
- **The reload path.** `cert_verifier` and `fleet_server_verifier` become swappable, and `activate` swaps them when the
  material carries new ones; a same-CA rotation carries none and behaves as today. Rotation material can be built from
  a pre-issued certificate and key over a **set** of roots (the spike's `reroot_material` and
  `build_rustls_configs_roots`), with no CA key.
- **Every cached judgment of a certificate is re-judged when the roots change.** Three readers judge a certificate record
  against the roots, and only one does so afresh:
  - the KV arm's `certificate_record_proves_itself` (`connection.rs`) calls `verify_member_cert` each time;
  - the revocation fold's `cert_facts` (`revocation.rs`) caches each verdict by the certificate's hash, cleared only at
    4,096 entries;
  - `merge_anchors_seen` keeps every anchor it has merged for good.

  Under today's code a change of roots therefore leaves a long-running node judging by the old roots while a restarted
  one judges by the new, and the KV arm can disagree with the fold on the same node. Concretely: a node that judged a
  successor-issued record before it widened keeps it unanchored, and one that judged an old-CA record before it
  narrowed keeps it anchored. I2 re-judges by the roots each reader now has (R4, below):
  - **A roots generation.** `NodeTls` carries an `AtomicU64` that `activate` bumps when the material changes the roots.
    `cert_facts` and I1's client-certificate `cert_cache` tag each verdict with the generation read **before** the
    verifier is loaded, and a verdict of an older generation is a miss. Clearing the caches is not enough: a fold
    running across `activate` would insert an old-roots verdict after the clear.
  - **Kept certificates.** Each anchor keeps its certificate, not its digest, and on every change of roots each kept
    certificate is re-judged against the current roots. An anchor is removed only when its kept certificate fails them,
    never because its record left the store.
  - **Every node re-folded** after the change, and I1's client principals with them.

  A long-running node then judges as a restarted one does. Until that is built, the disagreement is the stated state.
- **The cutover order is the protocol: widen, cut over, narrow.** Every node widens its trust to the old and successor
  roots before **any** node presents a successor certificate. A node that cuts over early loses new handshakes with
  every peer still on the old root, in both directions, while its existing sessions hide that until the next reconnect
  (note, step 1). `tls succeed` acts on the successor-signed record once per phase:
  - **Widen:** at once, on reading the record. The node persists the widened phase and its trust set **before** it
    publishes that it has widened (D4's shadow), so a node that says it has widened does so after a restart too.
  - **Cut over:** at the record's window start, whether or not every node has reported widening. Holding would let one
    offline node stall the fleet; proceeding cuts it off. A member not reported widened by then is counted and named. A
    node with **no successor certificate** in `succession/` when the window starts does not cut over and does not
    narrow. It stays widened, presenting its old-root certificate, is counted (`ca_succession_uncut`) and named, and is
    cut off by its peers when they narrow.
  - **Narrow:** at the window's end, once every gateway is anchored under the successor or accepted by the operator
    (exit 4; the maintainer's decision, 2026-11-12). Until then the node stays widened. A node still on the old root is cut off and counted, which is D4's offline node. A
    node that was offline through widening and returns inside the window widens on reading the record at start; one
    that returns after the window's end stays cut off and is counted. **The operator's recovery for it:**
    1. On the issuer's host, issue the node a certificate under the successor (`mycelium tls issue` against the
       successor's directory).
    2. Point its `cert_pem`, `key_pem` and `ca_cert_pem` at the successor's files, and remove its `succession/`
       directory.
    3. Restart it. It starts on the successor alone, as a node issued after the succession would.
- **Where the successor certificate lives, and the trust set.** The node never writes the operator's `cert_pem`,
  `key_pem` or `ca_cert_pem`: they may be on a read-only mount, and configuration is not state. Succession state lives
  in the node's own directory (`auto_cert_dir`, `succession/`): the phase, the successor's root, and the successor-issued
  certificate. The certificate reaches the node **by operator copy only**: the issuer's host writes it, and the
  operator copies it into the node's `succession/`. D4's gateway door publishes the successor-signed **record**, not
  certificates. The node reads the copied file and records it, with its directory synced (R6's `sync_parent_dir`) before the cutover is
  recorded. At start, the persisted phase decides:
  - **Widened:** the roots are `ca_cert_pem` and the successor.
  - **Cut over:** the same roots, presenting the successor certificate.
  - **Narrowed:** the successor's root only, presenting the successor certificate.

  A node restarted in any phase comes back in that phase. **End state:** after narrowing, the operator replaces
  `cert_pem` and `ca_cert_pem` with the successor's files at leisure. Until they match, the node warns at start naming
  both files and still starts on the persisted state.
- **No silent root drop.** A `ca_cert_pem` holding more than one certificate is refused by name, because
  `pem_cert_to_der` silently keeps only the first today. The refusal applies to `ca_cert_pem` only, not `cert_pem` (a
  chain) and not the on-node CA's `ca-cert.pem`. It is a behaviour change with an upgrade note (§5 and `deprecations.md`):
  no deployment can rely on a second certificate there today, since it was ignored.
- **A distinct successor subject.** `tls ca` mints a CA whose subject names the fleet and its generation, and
  `generate_node_cert` issues under **that** subject. Today it rebuilds the signing CA from fixed parameters, which
  carry rcgen's default subject, so a node certificate's issuer name always reads the default. Its comment says rustls
  chains by the SubjectKeyIdentifier; the spike's refusals say otherwise. Across two same-named CAs the refusal reads
  `BadSignature`, not `UnknownIssuer`, because the issuer is found by **name** and only then fails its signature (note,
  finding 3). The comment is corrected with the change. A CA already deployed keeps its name.
- **The re-issue of the current key, and of every unrevoked earlier one.** On the issuer's host, `tls succeed`
  re-issues each node's **current** public key under the successor, issued after that node's newest issuance (row Q's
  floor), and every unrevoked earlier key in its history (the decision below), each from its public key. The successor record is written at the
  same path as the old one, `cert_record_key(node, key)`, and replaces it under LWW. Each re-issued certificate carries
  the key's original first issuance in the `firstIssuedMs` extension (R2), and the issuer learns which keys are
  revoked from the identity inventory (R3). The node's identity history, revocation standing and `anchors_seen` rank are
  therefore unchanged by the overwrite. Exit 8 measures this.
- **Old-CA records after the window narrows: decided, loss of standing.** Once a node trusts only the successor,
  certificate records issued under the old CA no longer verify, and the anchors they gave are removed (above).
  - **Why not the retired-roots rule.** Bounded safely, it needs the set of records merged before narrowing, identical
    on every node and persisted: `anchors_seen` is in memory only (`revocation.rs`, "kept for the process's life"), so a
    restarted node would hold a different set from a long-running one, and exits 2 and 9 could not both pass. Unbounded,
    a holder of the old CA's key can mint a record backdated to before the window's end.
  - **Why loss of standing holds.** It fails closed. A revoked old key that loses its anchor is refused at the
    handshake, because no node trusts the old root, and at every signature check, because the key is not anchored.
  - **What it costs, and the answer.** Signatures made earlier by a key anchored only by an old-CA record would stop
    verifying. So `tls succeed` re-issues under the successor **every unrevoked key** in the node's history, not only
    its current one, from their public keys on the issuer's host. A revoked key is not re-issued, and it stays refused.
  - **Client certificates lose standing too** (I1; decided 2026-11-12). Today a client principal's mark keeps a key
    `Current` whether or not its record still verifies (`client_key_standing`, `src/agent/client_cert.rs:380`). The
    mark is in memory and journaled, and nothing re-judges it when the roots change. So:
    - the mark keeps its certificate, and is re-judged on a change of roots;
    - a mark whose certificate fails the new roots reads `Unknown`, never `Current`;
    - `tls succeed` re-issues each principal's **current** client key under the successor, from the inventory (R3).
      The serial is later than the principal's mark and the key is the same, so the mark rises and the client keeps its
      standing.

    A client certificate the issuer did not re-issue stops working at narrowing. This is the node rule, applied to
    clients.
  - **Consent certificates follow the same rule** (I7's `consent:{issuer}/{name}`, SAN `mycelium-consent://`, a P-256
    key; decided 2026-11-12).
    - A consent certificate issued under the old CA loses standing at narrowing.
    - `tls succeed` re-issues each consent principal's current certificate under the successor over its **public key
      alone**: the P-256 point read from the old certificate, I7's `--public-key` flow. The CA re-certifies the public
      point. The private key stays where it is, in the Enclave or in the software file, and never reaches the issuer's
      host.
    - The re-issue **carries the grade extension over** unchanged, `os_presence(macos, unbound)`, `tty` or
      `recording`. A certificate with no grade, or with one outside the set, is not re-issued and never counts (I7).
    - Its serial is later than the consent principal's mark, so I1's supersession within that principal (I7's P6)
      raises the mark over the same key.
    - The re-issue changes nothing across the `token:` and `consent:` principals (I7's H1).
    - The developer copies the new certificate back and `dev` publishes it through I1's door, as at enrolment.
    - The inventory (R3) carries consent certificates with the other `sys/client-cert/` records.

**Resolved (round-3 review's questions; decided by the maintainer 2026-11-12).** For each question: what was asked,
what the code at v2.40.0 shows, **the decision**, and the **engineering choices** made to build it. The engineering
choices are labelled as such, as I4's row labels its defaults: they are not decisions, and the build PR may change one
by saying so. The exits named are below.

- **R1 (high): a node left with no anchor becomes legacy, and its revoked keys verify again.**
  - **What the code shows.** Partly right. The legacy fallback is real:
    - `refresh_once` sets `anchored = None` when the fold finds no anchor (`src/agent/revocation.rs:723`);
    - `CoreCtx::trusted_keys` then answers from `peer_keys` (`mycelium-core/src/context.rs:277-285`);
    - no new revocation counts without an anchor (`revocation.rs:610`).

    So after narrowing, a node whose every record lost standing has **every** key in `peer_keys` trusted again, not
    only its revoked ones. A revocation counted before narrowing does stay counted: through `counted_ever` and the
    journal (`revocation.rs:714-719`), and because `KeyStanding::is_distrusted` reads `revoked` whatever `anchored`
    says (`mycelium-core/src/removal.rs:153-156`). Without `[persistence]`, a restart loses both. The rebuilt fold then
    counts nothing whose trailer holds only old-CA certificates, and a revoked key in `peer_keys` verifies again.
  - **Decision (the maintainer, 2026-11-12): a node that trusts only successor roots has no legacy class.** The rule
    covers a narrowed node, a node recovered by the procedure above, and a node first started on the successor's
    files. It does not reach a fleet that has never succeeded: closing `deprecations.md` §39's window across the
    secure profile is its own decision.
  - **Where the rule comes from (#768's H2).** The rule is derived from the **roots**, not from `succession/`. The
    recovery procedure deletes `succession/`, and a node installed after the succession never had it, so a flag kept
    there would reopen R1 on exactly those nodes.
    - Every CA certificate carries a **generation**. `tls ca` mints generation 0. `tls commit` mints the successor at
      its predecessor's generation plus one. A CA certificate without the extension, which covers every pre-I2 CA, is
      generation 0.
    - `KeyStanding`'s `legacy_closed` is computed whenever the root set is built, at start and at each `activate`:
      true when **every** root the node trusts is generation 1 or later.
    - **The phases.** A node widened in a fleet's **first** succession trusts generations 0 and 1, so it is not
      closed. A node widened in a **later** succession trusts generations n and n+1 with n ≥ 1, so it **stays closed**:
      "widened" does not mean "open" (#768's confirm round). A narrowed node, a recovered node and a node started on
      the successor's files trust generation n+1 alone, so they are closed. Nothing has to survive in `succession/`.
    - **The generation is checked at widen.** A node refuses a succession record whose successor root is not a higher
      generation than every root it trusts, and refuses a root whose `caGeneration` is present but malformed, rather
      than reading it as 0. Otherwise a successor minted at generation 0 would narrow the fleet with legacy open.
  - **Where the rule lives (#768's M1).** In exactly three places:
    - `CoreCtx::trusted_keys` (`context.rs:277`): with the flag set, a node with no standing or with `anchored: None`
      has no trusted key;
    - `KeyStanding::is_distrusted` (`removal.rs:153`): true for a node with no standing;
    - `retain_trusted`'s `is_empty()` fast path (`context.rs:319`): it also reads the flag.

    The readers of those three follow them: the identity-frame check (`connection.rs:329`), the KV arm
    (`connection.rs:1189`), and `knowledge_keys.rs:69`. **Two key collectors keep their full sets**, because they
    gather keys rather than judge them: `membership_ops.rs:47`, a removal names every key a member held, and
    `http/grants.rs:900`, `own_keys`. `history_keys`, which only verifies, keeps its rule. **The own-key exception
    survives** (`context.rs:321-324`): a node always trusts its own current key for itself.
  - **The transient refusal, stated.** Between a node's closing and its re-fold of a peer whose successor record it has
    not yet judged, that peer's signatures are refused. This lasts from narrowing until the record is judged, or from
    start until the first fold. The record proves itself (`certificate_record_proves_itself`, `connection.rs:358`), and
    its owner publishes it at start and republishes it, so the refusal ends when the record arrives. It fails closed.
  - **Engineering choices.**
    - The generation is a non-critical extension on the CA certificate, `caGeneration` (a DER `INTEGER`), under a
      **`2.25` UUID OID** (ITU-T X.667). The build PR draws the UUID once and pins it in a golden with the encoding, as
      I7 pins its grade (#768's L2). It is read by the same DER extension reader in `cert_identity` that I7 adds.
    - The flag is an `AtomicBool` on `KeyStanding`. It needs no lock-order row.
  - **Exit 15.**
- **R2 (high): the re-issued serials must keep the original order.**
  - **What the code shows.** Confirmed. Rank is a key's lowest `issued_ms` (`merge_anchors_seen`,
    `revocation.rs:494-509`), and authority is `s_at > p_at` (`:621`). `issued_ms` is the serial: `cert_identity`
    reads it (`mycelium-core/src/tls.rs:266-277`) and `generate_node_cert` writes it (`tls.rs:987`; rev 0.9's
    `:916` had drifted).

    Ordering the serials is not enough. The successor record replaces the old one at the same path. Mid-propagation,
    or with a record hidden, a node can see an old key S's successor record next to the current key P's old record.
    Every successor serial is later than every old one, so S then outranks P, and a thief's revocation of P counts and
    stays counted. Serial order also cannot meet exit 8: after narrowing, a key's rank would become its successor
    serial.
  - **Decision (the maintainer, 2026-11-12): the rank is carried in the certificate.** Each successor certificate
    carries its key's original first issuance, `firstIssuedMs`, signed by the successor and trusted as far as the
    successor is.
    - `cert_identity` parses it into a new public field, `CertIdentity.first_issued_ms`.
    - `judge_cert` and `cert_facts` rank by `first_issued_ms.unwrap_or(issued)`, read only from a certificate that
      `verify_member_cert` has passed.
    - A certificate whose `first_issued_ms` is later than its serial is refused.
  - **Its dependence on the inventory, stated (#768's L1).** `firstIssuedMs` is the lowest issuance **in the
    inventory** (R3). An old certificate missing from every inventory gives a rank later than the true one. That is
    a key ranked too high, the same completeness the revocation source rests on.
    - **What catches it.** A widened node holds both records and keeps the lower rank. A node that holds a verified
      old certificate issued earlier than a successor certificate's `firstIssuedMs` for the same key counts it
      (`ca_succession_rank_mismatch`) and names the key. That is detection, not prevention.
    - **After narrowing** the carried rank stands.
  - **Engineering choices.**
    - The extension is non-critical, a DER `INTEGER` of milliseconds, under its own **`2.25` UUID OID**. The OID and
      encoding are pinned in a golden (#768's L2) and written with rcgen's `CustomExtension`.
    - `generate_node_cert` and the re-issue take `firstIssuedMs` as an optional argument.
    - **The serial base (#768's L3).** It is `issuance_after(newest)` (`tls.rs:166-168`), which takes the
      **larger** of the issuer's wall clock and the node's newest issuance plus one. So the order wins, and "no later
      than now" is not a rule. Each key's serial is the base plus its order index, so the serials keep the order as a
      second safeguard. `tls succeed` refuses, naming the node, when the last serial would exceed the issuer's clock
      plus the skew bound, because a receiver ignores a certificate that far in the future (`judge_cert`). The
      operator reruns it later.
    - Keys issued in one millisecond get one `firstIssuedMs` and stay siblings. `own_newest_issuance`
      (`revocation.rs:827`) still reads the serial, so a later rotation outranks every key.
    - `tls succeed` refuses, naming the node, when the current key is not the strict maximum rank.
  - **Exit 16.**
- **R3 (medium-high): two sources go missing.**
  - **What the code shows.** The first source is confirmed missing:
    - `mycelium tls` has `issue`, `ca` and `pin` and reads no node state (`src/main.rs:730-865`);
    - the gateway has no read of identity records, only `/identity/revoke` and `/identity/client-cert`
      (`src/agent/http/mod.rs:454,457`);
    - `/gateway/transparency` (`:449`) gives heads and inclusion proofs. Those cannot show a key is **not** revoked,
      and they are computed from the fold's `counted`, not the journal (`src/agent/transparency.rs:120`).

    The second is narrower than stated. The fold anchors a revoker from the store's records (stratum 1a,
    `revocation.rs:530-537`), not only from a record's trailer. So once the revoker's successor record is present and
    R2's rank holds, an old revocation still counts after narrowing. A revoked key that is not re-issued is
    unanchored: its revocation counts provisionally (`:600-628`), and the key is distrusted anyway.
  - **Decision (the maintainer, 2026-11-12): a gateway inventory, judged offline by the issuer.**
    - **The route.** A new route, `GET /gateway/identity/inventory`, under a new scope, `identity:read`. It returns raw
      bytes, never a verdict.
    - **The issuer's run.** `mycelium tls succeed --inventory …` re-judges the union of inventories against the old
      CA with the fold's own rule. It re-issues each key no inventory shows revoked, and each client and consent
      principal's current key.
    - **Trusted for completeness only, stated.** A revocation hidden from every inventory gets its key re-issued.
      That key's revocation record still counts wherever it is held, under R2's preserved rank, and every node's
      journal still counts it.
  - **Decision (the maintainer, 2026-11-12): revocations survive succession (M2).**
    - A counted revocation stays counted, through the journal and `counted_ever`.
    - One not yet counted, including one first seen after narrowing, is judged by today's rule against the successor
      anchors. Its trailer's old-CA certificates give nothing. It counts when its signer has a successor anchor that
      outranks the revoked key, or provisionally when the revoked key is unanchored.
  - **Engineering choices.**
    - The route is `compliance`-gated.
    - **Its contents, per node:** the certificate records, the kept anchors (R4), the revocation records from the
      store and the journal, and the `sys/client-cert/` records, consent principals included.
    - **The judging function.** The issuer's judgement is a pure function extracted from `fold_node`, over
      certificates, revocations, roots and time, with no `TaskCtx`. The node's fold and the issuer's are one code
      path.
    - **Bounds and paging (#768's L9).**
      - A page holds at most 64 nodes or 4 MiB, whichever comes first, and carries a `next` cursor: the last node id,
        and the last record path when one node's records span pages.
      - The route does **not** apply the fold's per-node caps, because the inventory must be complete. It returns what
        the store and the journal hold.
      - `tls succeed` follows every cursor. It refuses an inventory that ends on a truncated page or whose pages
        disagree on a node, naming the node.
  - **Exit 17.**
- **R4 (medium): pruning `anchors_seen` by what the store now holds reopens demotion by hiding.**
  - **What the code shows.** Confirmed, and it applies to rev 0.9's own text. `anchors_seen` keeps a key and a rank,
    with no certificate, in memory only (`revocation.rs:263-266`). The prune rev 0.9 described removed an anchor
    "whose only record no longer verifies". That is a lookup in the store, so hiding the record demotes the node.
    **Keeping a digest is not enough** (rev 0.9 offered "its certificate or the certificate's digest"): a digest cannot
    be re-judged against new roots once the record is gone. A digest-only anchor would either survive narrowing, which
    breaks loss of standing, or drop when its record is hidden, which is R4 itself. A cache clear has a race of its
    own: a fold across `activate` inserts an old-roots verdict after the clear (`cache.clear()`, `revocation.rs:418`;
    `client_cert.rs:344`).
  - **Decision (the maintainer, 2026-11-12): kept certificates, journaled, with a roots-generation cache.** An anchor
    keeps its certificate. It is removed only when that certificate fails the current roots, never because its record
    left the store.
  - **The generation guard covers `anchors_seen` (#768's M3).**
    - **The ordering.** `activate` swaps the verifiers **before** it bumps the roots generation, a `Release` store. A
      reader loads the generation with `Acquire` **before** it loads a verifier. A reader that sees the new generation
      therefore sees the new verifier, and a reader that sees the old one tags what it judged with the old generation.
    - **The fold.** The re-judge of kept certificates runs **inside** the single-flight fold (`refresh`'s `running` /
      `again`, `revocation.rs:662-681`). Each fold reads the generation when it starts. A fold that finds it moved at
      its end **merges nothing** and runs again. `activate` sets `again`, so a fold already running re-runs.
    - **Every kept certificate carries the generation it was judged under.** A fold re-judges every kept certificate
      tagged with an older generation, so a merge that slipped past the check is re-judged by the next fold rather than
      kept.
    - The same applies to `cert_facts`, to I1's `cert_cache` and to the client marks.
  - **Engineering choices.**
    - `anchors_seen` holds, per key, its rank and at most two certificates, one per issuer. It is capped at
      `MAX_CERTS_PER_NODE` keys per node, newest first, the fold's own truncation.
    - On a change of roots, a certificate that fails is dropped, a key with none left is dropped, and the rank is
      recomputed from what remains. A node's entry stays when it is empty.
    - A kept certificate is journaled in the identity journal as `JournalEntry::Anchor { node, der }`, on its own
      budget line (I1's pattern). It is held in memory first and then handed to the journal, the "store, then WAL"
      order. The append is awaited before the Narrowed phase is persisted.
    - Lock-free: papaya, `ArcSwap` and atomics, so no lock-order row. A build that puts the succession phase or the
      swappable verifiers behind a `Mutex` adds a row to `docs/wiki/dev/concurrency/lock-order.md`. The phase is an
      `AtomicU8`, made act-once by `compare_exchange`.
  - **Exit 18.**
- **I1's client marks (#768's M4): the journal record gains the certificate.** `client_cert.rs`'s `JournalEntry::Raised`
  holds the mark (an issuance and a key) and no certificate, so a mark restored at start could not be re-judged
  against new roots.
  - **The choice.** A new variant, `JournalEntry::RaisedWithCert { principal, mark, der }`, is appended in place of
    `Raised` from this release on.
  - **Why not read a restored mark without a certificate as `Unknown`.** That would drop every client principal's
    standing on every restart, outside any succession, until its record was read again. That is a behaviour change to
    I1 for a case only a succession needs. It would also let a hidden record turn a restart into a lost standing,
    which is the demotion by hiding R4 refuses.
  - **Why a new variant and not a field on `Raised`.** A field on `Raised` would change its encoding, so every existing
    entry would fail to decode and be skipped ("an entry did not decode"), losing the marks. Old `Raised` entries still
    decode under the new binary.
  - **Old entries at a change of roots.** A mark restored from an old `Raised` entry, with no certificate, is kept as
    today until the first change of roots. It is then re-established from a verifying record in the store, or reads
    `Unknown`.
  - **Downgrade, stated.** A downgraded binary skips `RaisedWithCert` with its warning, and so loses the marks written
    after the upgrade.

  An upgrade note says so in §5. Exit 19.

**Depends on:**
- S-succeed (done);
- the gateway door after I1's;
- **the sim-seams gate fix PR (in flight).** `scripts/check-sim-seams.sh` does not see `mycelium-core/src/tls.rs`'s
  filesystem I/O: the calls go through a grouped `use std::{fs, …}` (`tls.rs:354`), which the gate's pattern does not
  match. The `succession/` reads and writes I2 adds sit beside those calls, so the gate must count them before I2
  lands. Each one is routed or baselined in the open.
- **Every clock read goes through the seam (#768's L4).** These all read `mycelium_core::sim_seam::wall_now_ms` and
  add no baseline line:
  - the cutover at the window's start and the narrow at its end;
  - the wait for unanchored gateways, which ticks through the timer seam;
  - act-once's comparisons and the window floor;
  - `tls succeed`'s issuance time (`issuance_after`) and its future bound.

  A `sim` replay of a succession then decides as the recording did.

**Enumerate:**
- `grep -n "cert_verifier\|fleet_server_verifier\|fn activate\|fn build_rustls_configs\|fn pem_cert_to_der\|fn load_ca_cert_only\|fn generate_ca\|fn generate_node_cert\|fn verify_member_cert" mycelium-core/src/tls.rs`;
- every reader of a certificate record and its caches: `grep -rn "verify_member_cert\|fn cert_facts\|cert_cache\|merge_anchors_seen\|anchors_seen" --include='*.rs' src mycelium-core/src`, covering the KV arm in `connection.rs` and the folds, the cache and the anchors in `revocation.rs`, **and I1's client-certificate cache** (`cert_cache` in `src/agent/client_cert.rs`, keyed by digest, holding the chain verdict) — a root change must clear it, or a certificate the old root issued stays admitted until the cache churns;
- `fleet_server_verifier()` (the bulk fetch, `src/agent/bulk.rs`);
- the accept side (`tls_accept`, `src/agent/tasks.rs`) and the dial side (`mycelium-core/src/writer.rs`);
- the guarantee report's `id.*` descriptors;
- `mycelium tls` in `src/main.rs`;
- every reader of a node's standing, for R1's `legacy_closed`:
  `grep -rn "\.anchored\|fn trusted_keys\|fn retain_trusted\|fn is_distrusted" --include='*.rs' src mycelium-core/src`;
- the client-certificate mark and its readers: `grep -n "fn client_key_standing\|fn raise\|fn mark" src/agent/client_cert.rs`;
- `CertIdentity`'s constructors and readers, for `first_issued_ms`: `grep -rn "CertIdentity\|cert_identity(" --include='*.rs' src mycelium-core/src`;
- the transparency log's heads (`src/agent/transparency.rs`), whose roots change at narrowing.

**Exit:**
1. **Live, no restart.** A live node on `cert_pem` with no `ca-key.pem` widens, cuts over and narrows, with a KV write
   crossing the mesh as proof of each session (the spike's steps, as a CI test). At each phase, a handshake is shown in
   each direction. Two refusals are included:
   - after narrowing, a peer that **trusts both roots but holds an old-root certificate** is refused by the narrowed
     node's accept side, and that node, dialling, refuses it (spike M2);
   - the narrowed node presents its own successor certificate on a socket to a peer that trusts only the successor.
2. **Restart in each phase.** A node restarted in each phase comes back in it, from `succession/`. The operator's
   `cert_pem` and `ca_cert_pem` are unwritten: on a read-only mount the start still succeeds, and a mismatch is warned
   by name.
3. **Widening reported.** A node reports widening only after persisting it. A fault injected between the persist and
   the report restarts the node widened, and it then reports. A fault injected before the persist reports nothing,
   and the node restarts unwidened.
4. **The cutover proceeds** at the window start with a member unreported, which is counted and named. A node with no
   successor certificate at the window start stays widened, presenting its old-root certificate, is counted
   (`ca_succession_uncut`), and is cut off when its peers narrow.

   **I4's constraint (§9 O8, closed by this row; decided 2026-11-12).** A `call:` mandate and its checkpoints verify
   against the issuing gateway's node key (`gateway_member_keys`), so a provider that has narrowed cannot verify a
   cancel from a gateway anchored only under the old CA. I2 therefore states, and tests, two things:
   - **Every gateway is anchored under the successor before any provider narrows. This is required, with an operator
     override** (the maintainer's decision, 2026-11-12; it replaces rev 0.18's first draft, which narrowed anyway).
     - **The normal path.** `tls succeed` re-issues every member, gateways included, and their records are published
       and judged while the fleet is widened.
     - **The check.** At the window's end a provider checks every gateway it has seen sign a `call:` mandate or a
       decision. It **does not narrow** while any of them lacks a successor anchor. It stays widened, and it counts
       and names each gateway it waits on (`ca_succession_gateway_unanchored{gateway}`).
     - **What ends the wait.** A gateway stops holding the narrow when it is anchored, when it is removed
       (`sys/membership/removed/`), or when the operator accepts it.
     - **The override.** On the issuer's host, `mycelium tls succeed --narrow --accept-unanchored <node>[,<node>…]`
       writes a successor-signed **acceptance record** naming the gateways. D4's gateway door publishes it, as it
       publishes the succession record, and audits the publish (the bearer, the record's digest, each named gateway).
       Each node acts on it once, records it in its audit chain, and narrows past exactly the gateways it names.
     - **Refusals.** An acceptance record not signed by the committed successor is refused. So is a stale or replayed
       one (act-once). One naming no gateway is refused by name.
     - **What acceptance costs, stated.** A cancel from an accepted gateway fails to verify at a narrowed provider, so
       the work fails open, for **at most its `call:` window**. That is `call_mandate_ttl_secs`, at most
       `GRANT_TTL_CAP_SECS` (3600 s). It is counted.
     - **Without the override,** an offline gateway holds the succession at the widened state until it returns, is
       removed or is accepted. The fleet keeps both roots for that time, and a holder of the old CA key keeps its reach
       for that time too, which is stated.
   - **A `call:` window is shorter than the succession window.** `call_mandate_ttl_secs` (default 300 s) is capped at
     `GRANT_TTL_CAP_SECS` (3600 s).
     - **The floor (#768's M2).** It is I4's D-5 formula: `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs`, where skew is
       the drift bound (`skew_ms`: `max_clock_drift_ms`, or 300 s when that is 0).
     - **Where it is refused.** `tls succeed` refuses to write a succession record whose window, from its start to its
       end, is not longer than the floor. A node refuses such a record by name (`succession_window_too_short`),
       computing the floor from its own settings.
     - **What it buys.** Whatever a node sets, every `call:` mandate minted before the window started has expired, and
       its work has drained, before any provider narrows. This holds on every clock within the drift bound.

   The exit:
   - **Held.** A gateway's re-issued record is withheld from a provider until past the window's end. The provider does
     not narrow: it is still widened, still accepts an old-root certificate, and counts and names that gateway. Seen
     failing first with the check removed: the provider narrows.
   - **Each way out.** Release the record and the provider narrows. Remove the gateway instead and it narrows. Accept
     the gateway with `tls succeed --narrow --accept-unanchored` and it narrows past that gateway only: a second
     unanchored gateway, not named, still holds it.
     - Seen failing first with acceptance applied fleet-wide rather than per named gateway: the second gateway no
       longer holds the narrow.
   - **The acceptance record.** It is in the publishing gateway's audit and in each acting node's audit chain. One not
     signed by the successor is refused, and so is a replayed one and one naming no gateway.
     - Seen failing first with each refusal removed in turn, one build each: the record is acted on.
   - **The cost after acceptance.** A cancel from the accepted gateway fails to verify, and the work runs no longer than
     its `call:` window, measured.
     - Seen failing first with the provider's sweep given no window: the work outlives it.
   - **With the record present,** a cancel signed by the gateway after narrowing verifies and stops the work.
     - Seen failing first with the gateway's successor record not judged: the cancel is refused and the work runs on.
   - **The window floor.** A succession record whose window is not longer than `GRANT_TTL_CAP_SECS` + 2·skew +
     `max_drain_secs` is refused, both by `tls succeed` and at a node, and one second longer is accepted.
     - Seen failing first with the floor set to `GRANT_TTL_CAP_SECS` alone: a record inside the skew and drain margin
       is accepted.
5. **Offline nodes.** A node offline through widening that returns inside the window widens. One that returns after it
   is cut off and counted, and the operator's recovery (re-issue under the successor, the files pointed at the
   successor, `succession/` removed, a restart) brings it back.
6. **The record.** A succession record not signed by the committed successor is refused. A stale or replayed record is
   refused by act-once. The gateway door publishes the record, refuses a malformed one, and accepts no certificate.
7. **Distinct subject.** Two CAs minted by `tls ca` have distinct subjects. A node certificate's issuer name is its CA's,
   and a refusal across the two CAs reads `UnknownIssuer`.
8. **The re-issued certificates.** The node's current key is re-issued after its newest issuance, every unrevoked
   earlier key is re-issued, and no revoked key is. After the
   overwrite of `cert_record_key(node, key)`, the identity history, the revocation standing and the `anchors_seen` rank
   are as before, which is measured: the rank is the one `firstIssuedMs` carries. `rotate_identity` is still refused
   on the off-node posture.
9. **Caches re-judged.** After each change of roots, a long-running node and a freshly restarted one agree on every
   node's anchors and revocation count, and the KV arm agrees with the fold.
10. **Old-CA records lose standing.** Before narrowing, an old-CA record verifies. After it, the record no longer
    verifies and its anchor is gone, on a long-running node and a restarted one alike. A revoked old key is refused at
    the handshake and at a signature check. A signature by an unrevoked earlier key still verifies, through its
    re-issued record.
11. **The other verifiers.** The bulk fetch and the node-certificate gateway work under the successor after cutover.
12. **Removal and revocation.** A removed member and a revoked key are refused under either root during the window.
13. **The profile.** Under the secure profile, `id.ca_succession_committed` is reported, with the next revision of each
    profile. A node under that revision of `secure-single-domain` with no commitment (`ca-commit.pem`) refuses to start, naming
    `id.ca_succession_committed`.
14. **No silent drop.** A multi-certificate `ca_cert_pem` is refused by name, with its upgrade note; a chain in
    `cert_pem` is unaffected.
15. **No legacy after narrowing (R1).** Withhold the re-issued records of a node N from a narrowed node, both a live one
    and one restarted without `[persistence]`. `trusted_keys(N)` is empty. A KV write signed by N's revoked key is
    refused, and so is one signed by a key in `peer_keys` that has no certificate. N's old certificate is refused at
    the handshake. Seen failing first with `legacy_closed` ignored: `trusted_keys` answers from `peer_keys` and the
    write is admitted.
    - **The same holds on two nodes with no `succession/` (#768's H2):**
      - a node brought back by the operator's recovery procedure (exit 5), which removes `succession/`;
      - a node first started on the successor's files, after the succession.
    - On both, `legacy_closed` is set from the root's generation alone, and the refusals above hold. Seen failing first
      with the flag read from `succession/`: both nodes answer from `peer_keys`.
    - **The flag stays clear on a node widened in the first succession,** which trusts generations 0 and 1, and on a
      node of a fleet that has never succeeded, whose root is generation 0. **It stays set on a node widened in a later
      succession** (generations 1 and 2). A succession record whose successor is not a higher generation, and a root
      with a malformed `caGeneration`, are each refused; seen failing first with the check removed. There a legacy node is judged as today (`deprecations.md` §39).
    - **Two collectors keep their full sets** (#768's M1). A removal still names every key the member held
      (`membership_ops.rs:47`), and `own_keys` (`http/grants.rs:900`) is unchanged.
    - **The node's own key.** It keeps trusting its own current key for itself before its own record is judged
      (`context.rs:321-324`).
    - **The transient refusal.** A peer whose successor record has not yet been judged is refused until it is, then
      admitted.
16. **The rank is carried (R2).** For every pair of a node's keys the rank is the same whether a node sees the old
    record, the successor record or a mix of the two, before narrowing and after, on a long-running node and a restarted
    one. Siblings stay siblings. In a mixed view, with S's successor record beside P's old one, S's signed revocation of
    P does not count. A `firstIssuedMs` in a certificate the CA did not sign changes nothing (a plant beside
    `a_planted_key_pattern_in_the_serial_does_not_fool_the_structural_read`). A `firstIssuedMs` later than its serial
    is refused. Seen failing first with the extension ignored: the mixed-view revocation counts.
17. **The inventory (R3).** A key revoked in only one of two inventories is not re-issued, and an unrevoked one is.
    The inventory route answers 403 without `identity:read` and returns bytes, never verdicts. A revocation counted
    before narrowing is still counted after it, on a long-running node with the journal and on a restarted node without
    `[persistence]`. A revocation first seen after narrowing counts when its signer outranks the revoked key, and does
    not count when the signer is older. Seen failing first with the extracted judgement ignoring revocations: the
    revoked key is re-issued.
18. **Kept anchors (R4).** After narrowing, a node's re-issued record is overwritten or tombstoned, and its anchor
    remains on a live node and a restarted one. An old-CA kept certificate is dropped at narrowing. Run the fold
    concurrently with `activate` in a loop: no old-roots verdict survives, in `cert_facts` or in I1's `cert_cache`.
    Seen failing first with rev 0.9's prune from the store, where the anchor is gone after hiding, and with a plain
    `clear()`, where the race test fails.
    - **The same race on `anchors_seen` (#768's M3).** A fold that judged a certificate under generation g and
      reaches its merge after `activate` bumped to g+1 merges nothing and runs again. A kept certificate tagged g is
      re-judged by the next fold.
    - **The test** runs a fold with a plant that pauses it between judging and merging, during which `activate` narrows
      the roots. No old-CA anchor is left after the fold completes, on any interleaving the loop reaches.
    - **Seen failing first** two ways:
      - with the generation check removed from the merge: the old-CA anchor survives;
      - with `activate` bumping the generation before it swaps the verifier: a fold reads the new generation and the
        old verifier, and tags an old-roots verdict as new.
19. **Client certificates (I1).** After narrowing, a client whose current key was re-issued keeps `Current`. A client
    whose key was not re-issued reads `Unknown`, on a long-running node and, under `[persistence]`, a restarted one.
    The re-issued serial is later than the principal's mark. Seen failing first with the mark left un-judged: the old
    key stays `Current`.
    - **The journal record (#768's M4).** A mark journaled as `RaisedWithCert` is re-judged after a restart across a
      change of roots, with the store's record hidden: it reads `Unknown` when its certificate fails the new roots,
      and `Current` when it passes.
    - **A pre-upgrade `Raised` entry** still decodes. Its mark holds as today until the first change of roots.
    - **A restart outside any succession** keeps every client's standing. Seen failing first with a restored mark
      without a certificate read as `Unknown`: every client loses standing on restart.
20. **Consent certificates (I7).** After narrowing:
    - a consent principal re-issued over its public key keeps its standing;
    - a decision it signs with the **unchanged** private key verifies and records the same grade;
    - the re-issued certificate's grade extension is byte-identical to the old one's;
    - the issuer's host held no private key: the re-issue ran from the public key alone, and `--out` holds no key file;
    - a consent certificate that was not re-issued counts for nothing, on a long-running node and, under
      `[persistence]`, a restarted one;
    - the re-issue supersedes nothing under the matching `token:` principal.

    Seen failing first two ways: with the grade left off the re-issue, the decision is refused; with consent marks left
    un-judged, the old certificate keeps counting.

**Not built, stated:**
- a successor issued as an intermediate under the old root;
- a mixed-version fleet mid-succession: every member is upgraded before `tls commit`, because an old binary cannot widen
  live;
- a `[gateway_tls]` gateway on its own certificate, which is outside the fleet CA and unchanged;
- rotation in place on the off-node posture.

#### I7 · The developer's identity — *written from S-presence ([note](spikes/2026-11-07-s-presence.md), 2026-11-07; its recorded run at tag `spike/s-presence-2026-11-07`, the positive Touch ID path in the note's maintainer's run of 2026-11-09) — **buildable (the maintainer's decisions of 2026-11-12: P1–P7, H1, H2, A)*** (D7)

**Decided before the spike** (D7 and the stub this row replaces):
- The consent primitive is **an OS user-presence check whose result the repository verifies, graded on the record**.
- D7's mechanics: a Secure Enclave key (`kSecAttrTokenIDSecureEnclave`), a negative probe (`interactionNotAllowed` must
  fail), the enrolled public key compared on every use, `biometryCurrentSet`, and a fresh `LAContext` per approval.
- D7's grades: `os_presence(macos)` · `tty` (Linux, Windows) · `recording` (a `sim` test build). Windows grades no
  higher than `tty` until shown otherwise.
- From the stub: the key never touches the worktree; `signed_with` *(new)* graded on the record; the prompt renders
  from the fleet's record by id; a bounded request queue (`busy`).
- D1 left the developer's key out of the fleet-certificate decision: "it is I7's question, settled by spike".

N4's identity half and N7 wait on this row; N4's fleet and wiring halves do not.

**From the spike** ([S-presence's note](spikes/2026-11-07-s-presence.md)). **The evidence is split.**
- **The tag `spike/s-presence-2026-11-07`** (`0aaa51f6`, never merged) holds `probe.swift`, `blob.swift`, the
  `verify/` crate, `keys.sh` and `run.sh.out`, the recorded run. That run raised no prompt.
- **The positive path is in the note only.** The maintainer ran it on 2026-11-09 from a worktree of the tag, and the
  note quotes its output. Nothing at the tag records it.

The machine: macOS 26.6.2, Apple M2 Max, Touch ID enrolled. It has no code-signing identity and no provisioning
profile (`0 valid identities found`), and both probes are `adhoc,linker-signed`. "No `cargo build` binary touched the
Secure Enclave."

The stub left the spike **three questions**: the signer, the signed bundle and Windows's grade. `signed_with` was
already decided; the spike bears on what a grade can rest on.

1. **The signer.**
   - **The fleet CA can certify an Enclave key, with nothing new in the tree.** "`rcgen` 0.13's public
     `PublicKeyData` trait, implemented over the bare point with `PKCS_ECDSA_P256_SHA256`, lets an **Ed25519** CA issue
     a client-auth leaf over the Enclave key without its private half" (row 6). The maintainer's run shows the same:
     `webpki.chain_ed25519_ca_to_p256_leaf Ok("ok")` and `webpki.verify_se_signature Ok("ok")`.
   - **`ring` can verify it.** `ring::signature::ECDSA_P256_SHA256_ASN1` is already a direct dependency of
     `mycelium-core` under `tls` (row 5).
   - **It can never be a mesh identity.** Row 7 reads this from the code; it was not run.
     - Both mesh verifiers call `refuse_if_removed` **before** the client-scheme check (`refuse_if_client`), at
       `mycelium-core/src/tls.rs:1357–1358` (client side) and `:1402–1403` (server side).
     - `refuse_if_removed` fails closed on a certificate without an Ed25519 key: "a mesh certificate must carry an
       Ed25519 identity key" (`:1264`).
     - So a P-256 client certificate is refused for its key, and never reaches the scheme refusal.
   - **What a second algorithm through every verifier would cost.** Row 8 counted tree `64fb5096`, before I1. The same
     `keys.sh` at `d974fc76` gives:
     - 73 fn parameters typed `&[u8; 32]` or `&[[u8; 32]]`, 37 of them a parameter whose **name** is `key`, `keys`,
       `verifying_key(s)` or `pub_key_bytes`;
     - 1 parameter typed `[u8; 64]` and 22 `[u8; 64]` mentions;
     - 11 `VerifyingKey::from_bytes`, and 11 `Signature::from_bytes` or `from_slice`.

     These count `file:line`s, not uses: a line holding two counts once, and a parameter list spanning lines is missed.
2. **A signed bundle: no, as the pipeline stands.** "The `macos` job runs `cargo build --release` and tars the
   binaries. It has no `codesign`, no notarization, no `.app` wrapper … and no signing secret" (row 9).
   - **D7's premise that a bundle is needed holds only for a key stored in the keychain.** Both keychains refused the
     store with `-34018` (`errSecMissingEntitlement`, row 3).
   - **An ad-hoc binary reached the Enclave regardless.** Rows 1 and 2 used an **ephemeral** key, never stored:
     created, signed, then refused `-1004` without interaction.
   - **Only row 4 is the blob.** CryptoKit's `dataRepresentation` was written to a file. It restored in a new process,
     where signing still needed presence.
   - **The bridge is missing.** "`dataRepresentation` exists only in CryptoKit, which is Swift-only." A Rust `dev`
     therefore needs a Swift shim, which is not built.
3. **Windows's grade: the spike did not run Windows.** D7's `tty` stands.

**What a grade can rest on.** "A verifier holding only the public key cannot tell what kind of key signed." A
`biometryCurrentSet` Enclave key, an Enclave key with no presence flag and a software P-256 key verify alike. So "an
`os_presence(...)` grade on a record is **self-asserted by whatever enrolled the key**". No attestation of a key's
access control is open to an unmanaged ad-hoc binary.

**The positive path** (the note's maintainer's run of 2026-11-09, not at the tag):
- `blob sign-interactive` raised the Touch ID prompt, and "only then was `out.txt` written"; `ring.verify` returned
  `Ok("ok")` and the tampered message `Err(Unspecified)`.
- A second approval in a **second process** signed and verified.
- A dismissed prompt yielded no signature (`Code=-2 "Canceled by user."`).
- The prompt offered no "Use Password…".
- "The binary has no way to record that a prompt was shown."

**Where the evidence and D7 disagree, and what the maintainer decided (2026-11-12).** D7's text in §2 is unchanged.
This row records the decisions that depart from it, and §2's D7 *Revised from* cell points here.
- **D7's bundle premise.** The evidence: true of keychain keys only. **Decided (P3): the CryptoKit blob path**, with
  no Apple Developer team. The signed bundle is not built.
- **D7's rule, "whose result the repository verifies".** The evidence: the presence flag cannot be verified.
  **Decided (P1): the macOS grade is `os_presence(macos, unbound)`, an enrolment claim**, documented as one that no
  verifier can check. The rule is met for what is verified: the signature, the consent key's fleet certificate and its
  standing. It is not met for presence, and the record and the feature page say so.
- **D7's mechanics on the blob path.**
  - `kSecAttrTokenIDSecureEnclave` and its read-back are the Security framework's. The blob path creates the key
    through `SecureEnclave.P256.Signing.PrivateKey(accessControl:)`, which is Enclave-only.
  - The negative probe ran on the ephemeral key (row 2) and on the restored blob (row 4). The keychain-side probe
    "never ran", and it is moot on this path.
  - "No probe compared a stored public key on use": the row builds the comparison (exit 3).
  - A fresh `LAContext` per approval was "exercised for **one** approval" only: exit 4 runs two in one process.

**Decided by the maintainer (2026-11-12):**
- **P1:** `os_presence(macos, unbound)`, recorded as an enrolment claim and stated as unverifiable by a verifier.
- **P2 = (a):** a **fleet-certified P-256 consent key**, read by **one P-256 verifier where a consent record is
  checked** (`grant_decision::verify`). Its reach is under *What*.
- **P3:** the CryptoKit blob path. No Apple team, no signed bundle.
- **P4, revised by H2 (#764's confirm round):** the grade goes **on the consent record**, and **comes from the consent
  certificate**.
  - The fleet CA writes the grade into the certificate at enrolment. The signed consent body carries the same grade,
    or it is refused.
  - **The grade set** is `os_presence(macos, unbound)` · `tty` · `recording` · `service`. That is D7's three, with P1's
    revision of the first, plus `service` (E1's), which is this row's addition and not a D7 grade.
  - **Why it was revised:** P4 as first recorded let the key's kind separate the grades. P7 makes software and Enclave
    consent keys one kind, so only the enrolment can tell them apart.
- **P5:** a **residual**, stated. A same-user process can read the blob and ask the Enclave for a signature. "It
  cannot produce one without the user's finger", but "it chooses the prompt text (`localizedReason`, under its own
  process name), so the presence proves a person was there, not what they were shown." The blob is written 0600 in a
  0700 directory, which narrows the readers to the user's own processes and does not close the gap. User binding
  across macOS users was not tested.
- **P6:** re-enrolment is **I1's supersession within the consent principal**: a newer consent certificate for
  `consent:{issuer}/{name}` raises that principal's mark, and nothing else (H1).
  - **The mixed-version caveat:** an un-upgraded node's fold reads Ed25519 keys only, so it never sees a consent
    certificate. It cannot judge a consent decision, and its publication door refuses the certificate.
  - So **every node is upgraded before a consent certificate is published**, as I2's line requires every member
    upgraded before `tls commit`.
- **P7:** on Linux and Windows a `tty` consent is signed by a **fleet-certified P-256 consent key held in software**,
  graded `tty`. So there is one consent-key kind and one verifier on every platform, as P2 requires.
  - **The `tty` residual (#764's second confirm round, B), stated.** The key is a same-user file, 0600 in a 0700
    directory, so any process running as the user can sign with it and no terminal is needed at all.
  - That includes the coding agent N4 runs, and an Orca plugin through `terminal:send`.
  - **A `tty` decision may therefore have been made by the agent whose request it approves.** The grade says where
    the key lives, not that a person typed.
  - This is why consent has its own authority (A, below): an operator can grant `grant:issue` to a person's consent
    and not to the service, or the reverse, and a policy can refuse `tty` where it needs more.
  - The residual is stated in the row, on the feature page (beside P1's) and on N7's card.
- **A (the maintainer, 2026-11-12): consent has its own authority.** A consent principal's scopes come from their
  own table, `gateway_consent_principals` *(new)*, never from a named token's (below).
- **Decided by the maintainer (2026-11-17), on #810's review and PR 2's open choices.** Each is stated as a promise:
  who makes it, and about whose behaviour.
  - **G (finding 1): the grade is bound outside the KV.** Each `gateway_consent_principals` entry names the one
    consent grade its gateway accepts for the principal (`signed_with`, required; `validate()` refuses an entry
    without it or naming anything but a consent grade).
    - *The gateway's operator promises*, about their own gateway: this gateway admits this principal's decisions at
      this grade and no other.
    - *The addressed node promises*, about its own check: it admits a consent decision only when the grade the signed
      body names, the grade of the certificate it read and the entry's grade agree; otherwise it refuses by name
      (`decision_grade_not_accepted`), counts it and shows it on `/stats`.
    - So **a node never relies on which certificate reached it first**: an older genuine certificate written back,
      at a freshly joined node with an empty persistence directory, gives the key no grade the entry does not name.
    - Re-certifying a key at another grade is the operator's deliberate act twice: at the CA, and in the table.
    - What it does not promise: it binds the grade, not the key. The key's supersession residual at a node that
      never read the newer certificate stays as `sys/client-cert/` states it.
    - **A follow-up row candidate, not built** (#810's confirm round, 2026-11-17; with the maintainer): pin the
      consent **key** itself on the `gateway_consent_principals` entry — a fingerprint of the P-256 point — so a
      gateway admits a consent principal's decisions under the key its operator wrote down and no other. That would
      close the supersession residual outside the KV for consent principals, as `signed_with` closes the grade; it
      makes every re-enrolment an edit at each gateway. Nothing of it is built here.
      - **Notes for whoever decides it** (PR 3a and #813's review, 2026-11-18; still undecided).
        - *One fingerprint or two.* With one, every rotation is a flag day at each gateway: decisions are refused
          between publishing the new certificate and editing each entry. With a list of one or two (`validate()`
          refusing a third), the operator adds the new pin, the developer enrols, and the operator removes the old.
          The old key does not stay live at nodes that read the newer certificate, since the mark supersedes it.
        - *One string, printed in three places.* `dev consent key` already prints `sha256:` over the 65-byte X9.63
          point, which is the id the fold knows a consent key by. `tls issue --consent` and the publication door
          would print exactly that string, so the developer, the CA's holder and the gateway's operator can compare
          the three by eye.
        - *When a key changes:* a lost device, `dev consent key --force`, and the move from a software key to the
          Enclave key in PR 3b.
  - **The six choices PR 2 made are accepted as made:**
    1. *Consent needs the table in every build.* A gateway without `compliance` admits no consent decider its
       operator did not list, though every service decider holds `grant:issue` there.
    2. *`start()` refuses a non-empty table in a shipped build* (one that reads no consent certificate), by name.
    3. *The grade is read from the newest certificate at the principal's mark*, at the stated availability cost: a
       node holding the newer mark refuses while an older certificate sits at the path, and any member can cause
       that. G stands alongside it.
    4. *`grade_source: "certificate_scheme"` for a service key.* The node read `service` from the kind of certificate
       the key is in; `operator` stays the source of every consent grade.
    5. *A consent signature is DER ECDSA over SHA-256, and the key the 65-byte uncompressed point.*
    6. *An unsigned decision is in no grade set*: a rule naming `signed_with` does not apply to it.
- **H1 (#764's confirm round): a consent key lives under its own principal.**
  - **The defect:** the design before it put a P-256 consent certificate under the service's `token:{issuer}/{name}`.
    It superseded the service's Ed25519 key there, but `feed_client_keys` feeds no P-256 mark and withdraws nothing.
    So `TrustedExternalIssuers.clients` kept the old Ed25519 key, and `verify_client` (`knowledge/issuer.rs:275`) went
    on accepting a superseded key's possession proof at `GrantVerifier::check`, the preflight and
    `reassess_arguments`.
  - **The fix:** a consent key lives under its **own principal**, `consent:{issuer}/{name}`, beside the service's
    `token:{issuer}/{name}`. Nothing supersedes across the two, and a developer may hold both.
  - **The service key is not a consent key.** An Ed25519 key presented as a consent key is refused (exit 5).

**Decided by the maintainer (2026-11-18), on the three points PR 3a raised and on #813's review.** Each is stated
as a promise: who makes it, and about whose behaviour.
- **S: the approver signs what it saw — option (b) now, with (a) when I4a is built, so (c) overall.** Row I7-S,
  below. It is its own PR after PR 3a merges, not stacked on it and not in it, and it **blocks the wave 1b release**
  beside the grade OID (`CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN`, read by
  `scripts/check-release-blockers.sh --release`). *Since 2026-12-04 by itself:* the grade OID became a warning, and
  this constant did not, since it is behind neither provisional feature and the replay it marks reaches a service
  decider's decision in every release build.
  - *What was found* (#813's review, F1; at the node since #754 and #810, newly load-bearing because a person is now
    shown the record). The signed message names the request's id, its holder and the decision's terms; it names no
    tool, resource or digest. The addressed node issues the grant from its own copy of the request record, which is
    unsigned. With `dev`'s second read in place, a member who rewrites the record after the person typed `approve`
    changes the tool, the digest, the resource and the expiry the approval is applied to (run: `200`, a grant for
    `payments.transfer` under an approval shown `weather.forecast`). The evaluator is asked about the record's
    `resource` while the grant permits the record's `tool`, so leaving the resource alone carries any tool past the
    decider's rule. And a member who tombstones `…/issued` has the same signed body admitted again for another
    rewritten record, within the freshness window of 300 s plus drift (run: two `grant.issue` records from one
    signature).
  - *The device promises* what it showed and what was answered. Today nobody can assess that promise, because the
    signature does not carry it. Under (b) the signature carries it, and *the addressed node*, the promisee, assesses
    it against its own record and refuses on a difference.
  - *The requester promises* only what it asks for. (a), the signed request record, lets the node assess that. It
    does not replace (b): a holder can sign two records under one id, and the holder is the party a consent prompt
    exists to check.
- **A software `tty` key on macOS: accepted for now.** The grade is true of the key, and each gateway's entry names
  the grade it accepts. **A question for PR 3b, not decided:** once the shim exists, whether a software key on a
  Mac becomes an explicit choice (the reviewer suggests `dev consent key --software`), so that a Mac user does not
  get the weaker key by default.
  - *What `tty` claims on macOS* is what `dev` checks: the owner, the mode bits, the link count, the real path and
    the directories above it up to the home. **It does not read an ACL** (#813's review, F5), and the feature page
    says so.
- **Windows refused by name: accepted.** `dev` keeps no key there (`consent_key_platform_not_built`), and P7's
  sentence in *What* is edited below. The refusal's `cfg(not(unix))` arms are compiled by no CI job: **not built,
  and the refusal not run**.
- **The key pin stays a candidate, undecided** (G's follow-up, above). The reviewer's notes are recorded there.

**Decided by the maintainer (2026-11-20), on #813's confirm round.** No code follows from these.
- **The macOS ACL residual is accepted for the software key.** No `unsafe` FFI call is added to read an ACL. *The
  device promises* the owner, the mode bits, the link count and the real path, and says in its own output and
  refusals that it does not read an ACL. The stated gap stands until the Touch ID signer (PR 3b).
- **I7-S covers service deciders too**, not only a developer's approval: every decider signs what it saw.
- **Released versions (service deciders exposed since v2.40.0): no advisory.** The `what-is-proven.md` row stands,
  and the CHANGELOG entry of the PR that ships I7-S carries the note for released versions. That requirement is
  written into row I7-S.

**Decided by the maintainer (2026-11-20), on I7-S's scope** (the scoping report's D1–D6; recorded in row I7-S, where
each is built). *The decider promises* "I decided on these facts"; *the addressed node*, its promisee, assesses that
promise against its own record — so it is the only verifier, and the provider, which holds neither the decider's
standing nor the gateway's consent table, keeps trusting the issuer for the decider's half.
- **D1 — what the signature names:** the tool (always, since a tool segment may hold `@`), the resource, the
  arguments digest (the record's string, compared byte for byte) and the request's `expires_at_ms`, in one block
  after the grade (`"shown/1"`, length-prefixed fields, a `u64`), a block requiring a grade. A decision with no block
  keeps its bytes. Only the addressed node verifies; it refuses a consent decision without the block, checks the
  record against itself for every decision, and refuses a difference by name, counted. Gateways upgrade before
  signers; wire v12 unchanged.
- **D2 — a service decision naming nothing is refused by default**, with a one-release opt-out
  (`gateway_accept_unnamed_decisions`, counted while used), removed the release after (`deprecations.md` §123).
- **D3 — the spent-decision memory** is PR 2's, not PR 1's.
- **D4 — a bearer's unsigned decision** carries the same block unsigned, compared the same way; one naming none
  follows D2.
- **D5 — the split:** PR 1 is the block in Rust, `dev`, both SDKs and the vector, the record's self-checks, D2 and
  D4; the SDK verbs take the pending record, the id-only form kept, deprecated. PR 2 is the memory and the start
  fence, and sets `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` `false`; **PR 1 leaves it `true`**.
- Folded in: `dev` signs the record's own digest string after checking it (so the §93 legacy form verifies), and the
  replay window is stated as up to 900 s of node time at the default drift. The revoke door (the report's C1) is
  its own PR.

**Nothing is left open.** What remains is build work, not questions:
- the Swift shim;
- the software consent key on Linux and, until the shim, on macOS (Windows: refused by name, decided 2026-11-18);
- the consent issue flow and its grade extension;
- the consent principal's fold and verifier;
- the release's `macos` job building the shim.

**What:**
- **The consent key, by platform.** One kind everywhere: P-256, certified by the fleet CA, never in the worktree.
  The directories, `generate_pkcs8` and the Windows ACL are **this row's choices**, and the build PR may change them in
  the open.
  - **macOS (P3):** the shim creates the key in the Secure Enclave and stores its CryptoKit blob under
    `~/Library/Application Support/mycelium/consent/`. Its certificate carries `os_presence(macos, unbound)`.
  - **Linux (P7):** `dev` generates the key in software with `ring` (`EcdsaKeyPair::generate_pkcs8` with
    `ECDSA_P256_SHA256_ASN1_SIGNING`) and writes it as PKCS#8 under `$XDG_DATA_HOME/mycelium/consent/`, which
    defaults to `~/.local/share/mycelium/consent/`. Its certificate carries `tty`, and the approval is typed at `dev`'s
    terminal.
  - **Windows (P7): no key is kept** (the maintainer, 2026-11-18, accepting PR 3a's refusal). `dev` refuses by
    name, `consent_key_platform_not_built`: Windows has no POSIX modes, the user-only ACL that would stand for
    0600/0700 is not built, and a key the device cannot say is guarded is not kept. The refusing `cfg(not(unix))`
    arms are compiled by no CI job. *(As first written: the same generation under `%LOCALAPPDATA%\mycelium\consent\`
    with an ACL the build PR would state, certified `tty`.)*
  - **macOS, until the shim (PR 3a, accepted 2026-11-18):** a software key as on Linux, under the macOS directory
    above, certified `tty`.

  On macOS and Linux the file is written 0600 in a 0700 directory, as v2.38.2 and #699 require of private keys.
  `dev` refuses a consent key file that anyone other than the user can read: by the owner and the mode bits. An ACL
  is not read (#813's review, F5).
- **The consent principal (H1).** A consent certificate's SAN is `mycelium-consent://<issuer>/<name>` *(new scheme)*,
  and its principal is `consent:{issuer}/{name}` *(new)*.
  - **The fold.** I1's client-certificate fold reads it under its own principal, at
    `sys/client-cert/{principal-hex}/{key-hex}`, since the principal differs. It keeps its own mark, so no consent
    certificate supersedes a `token:` key and no `token:` certificate supersedes a consent key.
  - **The scheme is bound to the key kind.** These have no facts and never count:
    - a `mycelium-consent://` certificate over an Ed25519 key;
    - a `mycelium-client://` one over a P-256 key;
    - a certificate naming **both** `mycelium-client://` and `mycelium-consent://`, which counts as neither, as
      `client_identity` already refuses a certificate naming both a client and a node URI.
  - **The key's hex in the record path.** A P-256 key's `{key-hex}` in `sys/client-cert/{principal-hex}/{key-hex}` is
    the **uncompressed X9.63 point**, 65 bytes and so 130 hex digits. That is the form the spike printed
    (`pub_x963_hex`), and its length tells it from an Ed25519 key's 64 digits. `parse_hex32` is widened by kind, and
    the encoding is pinned in a golden (exit 1).
  - **The mesh.** Both mesh verifiers refuse it in `refuse_if_removed` (no Ed25519 key). `refuse_if_client` is widened
    to the new scheme too, so the scheme refusal does not rest on the key alone.
  - **Who may decide (A).** `decider_holds_grant_issue` (`http/grants.rs:200`) today matches a `token:` decider
    against the named-token table. A `consent:` decider is matched against a **consent table**,
    `gateway_consent_principals` *(new `GossipConfig` field)*. Each entry is `{ name, scopes }`, with the scopes
    limited to `grant:issue` (`validate()` refuses any other by name).
    - **Why a table rather than a `consent_scopes` field on the named-token entry:** a named-token entry requires a
      bearer `token`, and a consent principal never presents a bearer. A field there would mint a bearer secret for a
      person who only decides.
    - With the table, an operator grants `grant:issue` to a person's consent without the service, or to the service
      without the consent, and revokes either alone by editing one entry.
    - `GOSSIP_GATEWAY_NAMED_TOKENS`'s format is unchanged.
  - **The grade at the evaluator (included).** The `ActionEnvelope` the decision routes evaluate
    (`ae_preflight` at `ENFORCEMENT_POINT_GRANT_ISSUE`, `http/grants.rs:350`) gains `signed_with` *(new field;
    additive, the type is `#[non_exhaustive]`)*.
    - A policy can then require a grade for an action, as **a set of accepted grades** rather than a minimum. The
      grades are not ordered: `tty` and `service` are both a same-user file, and `recording` exists only in `sim`.
    - An unsigned decision's envelope carries none.
  - **The upgrade note.** An existing evaluator policy keyed on `token:` principals does **not** match a `consent:`
    decider, so a deployment that admits developers' decisions by their `token:` principal adds rules for their
    `consent:` principals. The reference evaluator, the Cedar adapter's re-pin and `deprecations.md` say so.
    - An older binary ignores `gateway_consent_principals` silently: `GossipConfig` refuses no unknown key. It admits
      no consent decider either way, since its fold has no consent principal.
  - **The record.** `grant_decision::verify` names the consent principal as the decider. I3's decision record and its
    evidence name it as the actor (the `DecisionActor`'s principal), with `signed_with` beside it.
  - **Never possession.** `feed_client_keys` feeds `token:` principals only, so a consent principal's key never reaches
    `TrustedExternalIssuers.clients`, and the possession proof never sees it.
- **The grade in the certificate (H2).**
  - **Revised by the maintainer (2026-11-15): the arc.** rcgen's `CustomExtension::from_oid_content` takes `u64` arcs
    and cannot write a `2.25` UUID arc (128 bits; found in I2's PR 1, §8). Such identifiers go under a **registered
    IANA Private Enterprise Number arc**, which the maintainer will request. Until it arrives the OID is one named
    constant, `CONSENT_GRADE_OID`, marked provisional (`CONSENT_GRADE_OID_IS_PROVISIONAL`), under the documentation
    PEN 32473 (RFC 5612); no shipped binary writes or reads it (outside a test build the issuer refuses and the
    reader reads none); the tests use it.
    **Revised by the maintainer (2026-12-04): a release may carry I7's code with the OID provisional, off.** What
    blocks a release is a release build, or a published crate's default, that enables `provisional-consent-grade`,
    which compiles only with `--cfg mycelium_unstable_provisional_oids` (`scripts/check-release-blockers.sh`,
    `RELEASING.md` § 2, `deprecations.md` §185); `CONSENT_GRADE_OID_IS_PROVISIONAL` is reported as a warning naming it.
    A shipped build that issues or reads a consent certificate still waits for the registered arc. (Until 2026-12-04
    a release carrying I7 was blocked on the arc, decision (e).) The `2.25` text below is superseded on this point.
    **The registered arc (rev 0.39; released in v2.42.0):** the OID is `1.3.6.1.4.1.67762.7.1` under the project's IANA PEN
    67762 (`docs/reference/oid-arcs.md`), `CONSENT_GRADE_OID_IS_PROVISIONAL` is `false`, and every build issues and
    reads consent certificates; one whose grade sits under the retired `1.3.6.1.4.1.32473.7.1` is no consent identity
    in any build, refused at the door by name and counted at the fold (`deprecations.md` §196; §8's row "PEN 67762").
  - **The extension.** The fleet CA writes the grade as a non-critical X.509 extension under a **`2.25` UUID OID**
    (ITU-T X.667: `2.25.` followed by a UUID's decimal value). That needs no IANA PEN.
    - The build PR draws the UUID once and pins the OID in a golden, with the grade's DER encoding: an `UTF8String`
      holding the grade's exact text (exit 1).
    - It is written with `rcgen`'s `CustomExtension`.
    - Reading it needs a **new DER extension reader in `cert_identity`**: webpki exposes no extension accessor, and
      `cert_identity` already walks the `TBSCertificate` by hand for the serial and the SANs.
  - **Who decides the grade.** The issuer's host decides it at issue (`--grade`, below); the developer does not choose
    it per decision.
  - **No grade, no consent.** A consent certificate with no grade extension, or with one outside the set, never
    counts.
- **The consent issue flow, over a public key alone, with the CA off-node** (L7, M-new-1):
  1. **The developer's side.** `dev` creates the key (the shim's Enclave key on macOS, `ring`'s elsewhere) and exports
     the public key as **SPKI PEM** (`-----BEGIN PUBLIC KEY-----`, the P-256 `id-ecPublicKey` form). CryptoKit's
     `pemRepresentation` gives it, and so does `ring`'s uncompressed point under the fixed SPKI header. Raw X9.63 is
     not accepted, so the input names its own algorithm.
  2. **The issuer's side.** `mycelium tls issue --client <name> --consent --public-key <spki.pem> --grade <grade>
     --ca-dir <dir> --issuer <issuer> --out <dir> [--force]` *(new flags: `--consent`, `--public-key`, `--grade`)*.
     - `--ca-dir`, `--issuer` and `--out` are required as for today's `--client`.
     - `--public-key` and `--grade` are required with `--consent`.
     - It refuses an SPKI that is not P-256, and a grade outside `os_presence(macos, unbound)`, `tty` or `recording`.
       `service` is never a consent grade.
     - It writes `consent-{issuer}-{name}.cert.pem` under `--out`, and **no key file**.
     - **The `--force` guard is keyed on that `.cert.pem`.** If the file exists, the issue is refused unless `--force`
       is passed, because once published the new certificate supersedes the old consent key. This mirrors
       `tls_issue_client`'s guard on the service key (`src/main.rs:815`).
     - It issues over the public key without its private half, as row 6 did with `rcgen`'s `PublicKeyData`.
  3. **Back to the developer.** The certificate is copied back, and `dev` publishes it through I1's door.

  No private key ever reaches the issuer's host, and the CA key never reaches the developer's machine.
- **(a)'s reach, exactly.** The P-256 key widens these:
  - **I1's door and fold.** The key read (`cert_identity` and `client_identity` read Ed25519 only, through
    `ed25519_key_from_cert_der`), `client_cert::facts`/`judge`, `publish`, and the record path `client_cert_key`. The
    fold also gains the consent scheme and the grade.
  - **Supersession.** The fold's `Mark` and the journal's entries, within the consent principal.
  - **`client_key_standing`**, including the public `GossipAgent::client_key_standing`.
  - **One P-256 verifier at `grant_decision::verify`** (and `SignedDecision::verify_signature`). The key is decoded
    by its kind and verified with `ring`.
  - **`issue_client_cert`**, through the consent flow.

  It does **not** widen these, by decision:
  - `client_sig` (`check_bound`, the call's `cs`, and its replay window): a consent key decides; it does not call.
  - The possession proof (`verify_client` at `GrantVerifier::check`, fed by `feed_client_keys`): a consent principal is
    never fed (H1).
  - The provider's checks, which see `cs` and possession only.

  A consent key presented at any of them is refused or ignored: exit 8.
- **`signed_with` on the consent record.** The signed decision body carries the grade inside the signature, so a relay
  cannot alter it. Today the body carries the key `k` but neither its kind nor a grade (`SignedDecision`,
  `src/agent/grant_decision.rs`).
  - **A consent decider's grade.** `grant_decision::verify` refuses a body whose grade differs from its certificate's.
    The gateway records the certificate's grade beside the decider on I3's decision record.
  - **A service decider's grade.** A `token:` decider signing with its Ed25519 key records `service`. A body from it
    naming no grade (today's body, from a pre-I7 SDK) is recorded `service`, and one claiming any other grade is
    refused.
  - **A consent decider's body with no grade is refused**, by name, before the signature is checked against a
    certificate grade.
  - **The signed message.** The grade is appended to `grant_decision_message` **after `t`** (the `u64` LE
    `issued_at_ms`), only when present: a `u32` little-endian length, then the grade's bytes.
    - An empty grade, a length of 0, is refused.
    - So today's message, and every signature over it, is unchanged.
    - `tests/fixtures/decision/vector.json` pins both forms, with a grade and without, in all three languages.
  - **`recording`** is accepted only in a `sim` build.
- **The residual (H2, consistent with P1).** The grade is what enrolment attested: the issuer's host was told which
  kind of key it certified, and no verifier can check that.
  - A software key enrolled as `os_presence(macos, unbound)` would carry that grade.
  - What the certificate adds is that the grade is the **issuer's** statement, signed by the fleet CA, and not the
    signer's per-decision claim.
- **The shim.** A Swift helper, built by the release's `macos` job, does the following:
  - creates the key with `[.privateKeyUsage, .biometryCurrentSet]` and no `.devicePasscode`;
  - writes its `dataRepresentation` 0600 in a 0700 directory under the user's home, never the worktree;
  - exports the SPKI PEM;
  - signs under a fresh `LAContext` per approval;
  - compares the restored key's public point with the enrolled certificate's before signing.
- **The prompt.** `dev`'s prompt renders from the fleet's record, looked up by request id (the request, the tool and
  the arguments' digest), never from text the caller passes. A bounded request queue answers `busy` when full.
- **`recording`.** A `sim` build signs under the `recording` grade, so E6's walk runs in CI without a person.

**API changes** (each with a `deprecations.md` entry, or stated unchanged):
- **Widened under (a):**
  - `mycelium_core::tls::CertIdentity.key` and `ClientIdentity.key` (`[u8; 32]`), which also gain the scheme and the
    grade;
  - `issue_client_cert(ca_dir, issuer, name, out_dir)` (`tls.rs:1061`), which today generates an Ed25519 key and
    writes it. It gains a sibling that takes a public key and a grade and writes no key, or a variant argument; the
    build PR chooses which, with its entry;
  - `client_cert_key(principal, &[u8; 32])`;
  - `ClientCertPublished.key` (`client_cert::Published`);
  - `ClientKeyStanding`'s argument at `GossipAgent::client_key_standing(&str, &[u8; 32])`;
  - `SignedDecision`, which gains the grade, and `grant_decision_message`, which appends it (a published format);
  - `GossipConfig`, which gains `gateway_consent_principals` (an exhaustive literal breaks);
  - `ActionEnvelope`, which gains `signed_with` (additive, `#[non_exhaustive]`).
- **Unchanged by decision:**
  - `ClientSigned.key`, and `ClientSigner::new(ed25519_dalek::SigningKey, …)` (`client_sig.rs:304`): a consent key
    never signs a `cs`;
  - `TrustedExternalIssuers::set_client_key`: no consent principal is fed;
  - lock-order row 76 (`ClientReplayWindows`, keyed by `[u8; 32]`).

  The build PR keeps each one unchanged, or adds its entry.

**Depends on:** S-presence (done); I1 and I3 (released in v2.40.0), for the client-certificate door, fold and
supersession, and the signed decision this row grades; the maintainer's decisions of 2026-11-12 (P1–P7, H1, H2, A).

**Enumerate:** every place a client key is read, verified, fed or issued today, found by these greps:
- `grep -n "fn verify_bytes\|fn ed25519_key_from_cert_der\|fn cert_identity\|fn client_identity\|fn issue_client_cert\|fn refuse_if_removed\|refuse_if_client(" mycelium-core/src/tls.rs`;
- `grep -rn "client_key_standing\|fn check_bound\|fn check_at_door\|client_sig::check\|grant_decision::verify\|gd::verify\|fn verify_signature\|verify_client\|set_client_key\|fn feed_client_keys\|fn judge\|fn facts\|type PrincipalWindow\|fn client_cert_key\|fn parse_hex32\|fn decider_holds_grant_issue\|ENFORCEMENT_POINT_GRANT_ISSUE" --include='*.rs' src | grep -v _tests.rs`;
- `grep -n "class ClientSigner" mycelium-py/src/mycelium/client_sig.py mycelium-ts/src/client_sig.ts`.

The signature checks (`verify_bytes`, `check_bound`, `grant_decision::verify`, `verify_client`) take an Ed25519 key
of 32 bytes and a signature of 64. The rest handle the key by its 32-byte type without verifying: standing, the record
path, feeding, issuing. Each entry is marked **reached** (widened under (a)) or **not reached** (refuses or ignores a
consent key):
- **The primitive.** `mycelium_core::tls::verify_bytes(&[u8; 32], …)` (`tls.rs:1480`): Ed25519 `verify_strict`,
  called by every signature check below. It is **unchanged**, and the P-256 verifier sits beside it.
- **The key read from a certificate** (**reached**). `cert_identity` (`tls.rs:252`) reads its key through
  `ed25519_key_from_cert_der` (`tls.rs:1104`), which returns `None` for any other SPKI. It reads the serial and the
  SANs by its own DER walk, and reading the grade needs a **new extension reader** there, since webpki exposes none. So `client_identity`
  (`tls.rs:229`) returns `None` for a P-256 leaf, and `client_cert::facts` (`client_cert.rs:331`) and `judge` (`:308`)
  never count it. Today a P-256 client certificate is **ignored by the fold and refused by the publication door**
  (`client_cert::publish`, `POST /gateway/identity/client-cert`), and silently so at an older node (§5).
- **The key's standing** (**reached**, no signature). `client_cert::client_key_standing` (`client_cert.rs:376`) over
  the fold's `Mark { key: [u8; 32] }`; the record path `client_cert_key` (`:99`) and `parse_hex32` (`:87`); the
  journal's entries; and `GossipAgent::client_key_standing` (`src/agent/mod.rs:2434`).
- **`grant_decision::verify`** (**reached**: the one P-256 verifier). `grant_decision.rs:184` decodes a 32-byte key
  and a 64-byte signature, then checks `client_key_standing` at `:206`. It is called from the decision routes
  (`http/grants.rs:155`), and `decider_holds_grant_issue` (`:200`) follows it. Beside it is the public
  `SignedDecision::verify_signature` (`:71`).
- **`client_sig`** (**not reached**). `check_bound` (`client_sig.rs:478`) is reached through `check` at the provider's
  receive boundary (`gateway_caller.rs:1298`), and through `check_at_door` at `/mcp` (`http/mcp_bridge.rs:146`) and at
  both A2A doors (`a2a.rs:864`, `a2a.rs:1255`). Its replay window, `PrincipalWindow` (`:534`), is lock-order row 76.
- **The possession proof** (**not reached**). `TrustedExternalIssuers::set_client_key`, `client_key` and
  `verify_client` (`knowledge/issuer.rs:255`, `:269`, `:275`; `clients`, `:220`), with `SharedExternalIssuers`'s setter
  (`:312`). They are fed by `client_cert::feed_client_keys` (`client_cert.rs:560`, which feeds without verifying, and
  under H1 feeds `token:` principals only) and read at `GrantVerifier::check` (`mandate/grant.rs:312`).
- **The provider's checks** (**not reached**). The possession proof is checked again at the gateway's preflight
  (`gateway_authority.rs:742`) and at the provider's re-assessment in `admit_after` (`provider_enforcement.rs:353`,
  `reassess_arguments`); the provider's `cs` check is at `gateway_caller.rs:1298`.
- **The signers, the issuer and the vectors.**
  - `ClientSigner` in Rust (`client_sig.rs:286`; `new` at `:304`, taking an `ed25519_dalek::SigningKey`): unchanged.
  - Python (`client_sig.py:219`) and TypeScript (`client_sig.ts:193`), each refusing a non-Ed25519 key: unchanged.
  - `issue_client_cert` (`tls.rs:1061`, which issues and does not verify): **reached**, through the consent flow.
  - The `cs` vectors under `tests/fixtures/cs/`: unchanged. A decision vector carrying the grade is new.
- **Never reached.**
  - The mesh: `refuse_if_removed` (`tls.rs:1255`), which refuses for the key before `refuse_if_client` runs.
  - `verify_signed_by`'s member and configured-issuer arms (`knowledge/issuer.rs:349`: "a client key is never an
    issuer's").
  - The removal authority (`src/membership.rs`: "never entitles a client").
  - `ProviderBudget`'s set (`provider_enforcement.rs:98`, its `external` at `:104`: "Not fed client keys").

**Exit** (each item a test or a run; the ones a person runs are dated on
[`what-is-proven.md`](../operations/what-is-proven.md)):
1. **The issue flow.** On a host holding the CA key and no private consent key, a consent certificate is issued over a
   P-256 SPKI PEM alone, with its grade.
   - `webpki` verifies the chain. The certificate carries the `mycelium-consent://` SAN and the grade extension, and
     the door publishes it. The fold reads it under `consent:{issuer}/{name}`, and `client_key_standing` answers
     `Current`.
   - The flow refuses a non-P-256 SPKI, raw X9.63, a missing `--grade`, a grade of `service`, and an existing
     `.cert.pem` without `--force`. Each is refused by name.
   - **Goldens:**
     - the grade extension's OID (the chosen `2.25` UUID OID) and each grade's DER encoding, read back by the new
       extension reader in `cert_identity`;
     - the record path's `{key-hex}` for a P-256 key (the 130-digit X9.63 point).
   - A certificate naming both `mycelium-client://` and `mycelium-consent://` counts as neither, for either
     principal.
2. **A signature only after the prompt** (a person's run). The shim is the one the release's `macos` job built,
   obtained by downloading the release tarball through a browser, as an adopter would.
   - `dev` signs a grant decision only after Touch ID is approved, and a dismissed prompt yields no signature and no
     decision.
   - The decision verifies at `grant_decision::verify` and is recorded with the consent principal as decider and
     `signed_with = os_presence(macos, unbound)`.
   - **Gatekeeper on the quarantined, ad-hoc tarball** is run here and recorded: does the shim launch, and with what
     prompt or refusal? If the run cannot be made, it is stated *not run* on `what-is-proven.md` with the reason, and
     the row says how an adopter clears quarantine.
3. **The negative probe and the key on use.** Signing without interaction fails (`-1004`) on the blob as `dev` stores
   it. A blob whose restored public point differs from the enrolled certificate's is refused by name before any prompt.
4. **A fresh `LAContext` per approval** (a person's run). Two approvals in one `dev` process each raise their own
   prompt, and the second is not satisfied by the first. If the run cannot be made, it is stated *not run* on
   `what-is-proven.md`, and the row does not close.
5. **The grade.**
   - **A body whose grade differs from its certificate's is refused**: each grade against each other grade.
   - A relay altering the grade breaks the signature.
   - A `token:` decider's body claiming any grade but `service` is refused, and one naming no grade is recorded
     `service` (a pre-I7 vector verifies unchanged).
   - A `sim` build records `recording`, and a non-`sim` build refuses it.
   - **An Ed25519 service key presented as a consent key is refused** at every point it could be presented:
     - as a consent decider: its `mycelium-client://` certificate gives no consent principal;
     - under a consent principal: a `mycelium-consent://` certificate over an Ed25519 key never counts.
6. **A `tty` consent (P7).** This runs on Linux, and on Windows where CI has a runner (otherwise *not run*, stated).
   - `dev` generates the software consent key and stores it as *What* says, and its certificate is issued with
     `--grade tty` (exit 1).
   - A grant decision approved at the terminal and signed by that key verifies at `grant_decision::verify`, and is
     recorded with its decider and `signed_with = tty`.
7. **Separate principals (H1).** One person holds an Ed25519 service certificate (`token:{issuer}/{name}`) and a
   P-256 consent certificate (`consent:{issuer}/{name}`). Each issue order is tested: both keys stay `Current`, and
   neither supersedes the other.
   - The service key still proves possession at `GrantVerifier::check`, the preflight and `reassess_arguments`.
   - The consent key is never fed to `TrustedExternalIssuers`.
   - Re-issuing the service key supersedes the old service key and only it: the old key's possession proof is refused
     at all three. The consent key is unaffected.
   - Seen failing first, with the consent certificate published under the `token:` principal.
8. **Not reached, by test.** A consent key is refused or ignored as a `cs` signer, as a possession proof, as a
   provider's caller, as a configured issuer, as a removal's authority, and by `ProviderBudget`. At the mesh it is
   refused with the reason **"a mesh certificate must carry an Ed25519 identity key"** (`refuse_if_removed`), and an
   Ed25519 certificate carrying the consent scheme is refused by the widened `refuse_if_client`. Each is seen failing
   first where the row widens a type.
9. **The prompt from the record.** `dev`'s prompt names the request, the tool and the arguments' digest read from the
   fleet's record by id. A request whose record is absent prompts nothing, and the queue answers `busy` past its bound.
10. **The key off the worktree.** The blob (macOS) and the software key (Linux) are outside the worktree, written
    0600 in a 0700 directory. The Windows file carries the user-only ACL. A wider file is refused by name.
11. **Re-enrolment (P6).**
    - A newer consent certificate supersedes the older consent key, which is then refused at
      `grant_decision::verify`, including after a restart under `[persistence]`.
    - **Mixed versions**, shown against the previous binary: an un-upgraded node ignores the consent certificate, and
      its door refuses it. That is why every node is upgraded first (§5).
12. **A blob across shim builds.** A blob created by one shim build signs under an upgraded build of the shim. If the
    build PR cannot produce two release builds, this is stated *not run*, and a re-enrolment (exit 11) is the
    documented recovery.
13. **The measurement.** The probe's results are re-run on the shipped shim and dated on `what-is-proven.md` (§6.4).
14. **Consent's own authority (A).**
    - A `consent:` decider with `grant:issue` in `gateway_consent_principals` decides, while the same person's
      `token:` principal, holding no `grant:issue`, is refused `decider_lacks_scope`.
    - The reverse holds too: the `token:` decider has it and the consent principal has none.
    - Removing either entry revokes that principal alone.
    - `validate()` refuses a consent entry with any scope but `grant:issue`.
    - A policy keyed on `token:{issuer}/{name}` does not admit the `consent:` decider: the upgrade note, shown.
15. **The grade at the evaluator.** A policy accepting only `os_presence(macos, unbound)` for an action refuses the
    same decision signed at `tty` and at `service`, and admits it at `os_presence(macos, unbound)`. The evidence record
    names the grade it decided with.

**Not built, stated:**
- A team-signed bundle, a keychain-stored key, notarization (P3).
- Attestation of a key's access control: none is open to an unmanaged binary, so the grade is the enrolment's (H2's
  residual).
- A Windows presence grade, and Linux presence beyond `tty`: both out of scope by §7.
- A consent key as a `cs` signer, a grant holder or a mesh identity.
- M-of-N.
- **The `tty` residual (B):** a same-user process can sign a `tty` consent with no terminal. It is stated, not closed.
- Not run, and kept so unless a build run makes it: the added-fingerprint leg; a passcode reaching the key by another
  route; user binding across macOS users; device binding.

#### I7-S · The approver signs what it saw — *decided 2026-11-18, scoped 2026-11-20; **PR 1 and PR 2 delivered, released in v2.41.0** (PR 2, the memory, 2026-12-04); the constant `false`, so it no longer blocks the wave 1b release* (D7)

**Why.** #813's review, F1, and the maintainer's decision S in I7's row: a consent decision's signature does not name
the tool, the resource or the digest the approver was shown, so one approval can be applied to another call and
replayed. No release carries this replay until this row is built — for a service decider's decisions too, which
every release build can admit; consent decisions are, besides, off in every release build while the grade OID is
provisional (`provisional-consent-grade` is never enabled in one). The blocker is mechanical:
`mycelium_core::tls::CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `true`, and
`scripts/check-release-blockers.sh --release` refuses a tag while it is. The PR that builds this row sets it `false`.
The narrowing of 2026-12-04 (a provisional OID constant became a warning; a release build enabling a provisional OID
path became the blocker) left this constant a blocker by itself: it is behind neither provisional feature, and the
replay reaches a service decider's decision in every release build.
**That PR also corrects two wordings** (#813's second confirm round, 2026-11-20): the constant's doc and the
blocker's message say *consent decisions*, while this row covers every decider, service and consent alike. The
constant keeps its name until then.

**What (option (b)).**
- The signed message gains what the approver was shown: the arguments' digest and the resource, and the tool if the
  resource does not determine it. It is a trailing field of `grant_decision_message_graded`, present only when
  named, as the grade is, so a decision naming none has the bytes it has today.
- **Every decider, service and consent alike** (the maintainer, 2026-11-20): a service's signed decision names what
  it saw as a developer's does. Required of a consent decider from the start, since all of consent is behind the
  provisional gate and no deployed signer exists to migrate; how a deployed service signer and SDK are brought to
  it (a window, a counter, then a refusal) is that PR's to state.
- **The note for released versions is that PR's CHANGELOG entry** (the maintainer, 2026-11-20: no advisory).
  Service deciders have been exposed to the rewrite and the replay since v2.40.0; the entry says so, names the
  releases, and says what an operator does meanwhile. `what-is-proven.md#signed-decision-moved-and-replayed` stands
  until then.
- The addressed node compares what the decision names with **its own record** and refuses on a difference, by name
  and counted. A rewrite then costs availability and nothing else, and a replay can only re-issue what was approved.
- `dev` signs the digest it recomputed from the arguments it showed (PR 3a's check), and the three-language vector
  gains the field.
- `decide_grant` refuses a record whose `resource` is not `tool:{tool}@{node}`, so the evaluator and the grant are
  about one thing.

**A design point for the maintainer, in that PR and not designed here: the replay.** "A replay finds the request
already answered" rests on `…/issued`, a KV record any member can tombstone. Closing it needs a spent-decision
memory that is **not a deletable KV record**: for instance a node-local journal of `(decider, request, t)` kept for
the freshness window, or `…/issued` made owner-signed with absence failing closed. Which one is a trust choice.

**With (a), when I4a is built:** the request record is signed by its owner, so the node issues only for a record the
holder signed. (b) stays: a holder can sign two records under one id.

**Depends on:** I7's PRs 2 and 3a. **Exit:** the rewrite and the replay of #813's review, each refused by name at
the node and seen admitted first without the change; the vector in three languages; the constant `false`.

**As scoped and built (the maintainer's decisions of 2026-11-20, D1–D5 in I7's row).** Two PRs:
- **PR 1 (delivered, released in v2.41.0): the rewrite.** The block (`Shown`: tool, resource, the record's digest string,
  the request's expiry), signed after the grade by every decider — `dev`, the Rust signers, both SDKs — or sent
  beside a bearer's body (D4); the node's record checked against itself for every decision; the block compared with
  it field by field (`decision_names_another_request`, counted); a service's or a bearer's decision naming nothing
  refused by default (D2, `gateway_accept_unnamed_decisions` for one release); the vector's `shown` section in three
  languages. The plan's wording "the tool if the resource does not determine it" became *always* (D1), and "`dev`
  signs the digest it recomputed" became *the record's digest string, after checking it* — the recomputed RFC 8785
  digest would refuse an honest approval of a request recorded in the §93 form. **The constant stays `true`.**
- **PR 2 (delivered 2026-12-04, released in v2.41.0; closed on evidence in §8): the replay.** A spent-decision memory at the addressed node that is not a deletable KV record,
  with a start fence where it cannot remember; the constant set `false`, its doc and the blocker's message corrected
  to *every decider*; the CHANGELOG note for released versions. Its window to cover: the signature's admission span,
  up to 900 s of node time at the default drift (`CALLER_CONTEXT_MAX_AGE_MS` plus the drift behind, the drift
  ahead), bounded further by the signed expiry. **Also PR 2's** (#819's review): `checkpoint_seq_held`
  (`http/grants.rs`) reads `seq` from `…/checkpoint` unverified, so a member's forged sequence ≥ 2 blocks an issue
  as `already_revoked`; with the presence-only `already_answered`, the node's answer then rests on its own journal,
  not on member-writable records. Not fixed in PR 1. The revoke door (the scoping report's C1) is #819's, which PR 1
  does not touch.
- **PR 2 as built.** The memory is a node-local journal (`src/agent/grant_spent.rs`, `grants/decisions.journal`,
  never gossiped) — the row's first candidate, which "a start fence where it cannot remember" and "rests on its own
  journal" name — keyed by the request (`grant/{holder}/{request}`), holding the node's newest answer to it (issued,
  refused, revoked), appended and fsynced before the answer's KV record, folded at start; read under the route's claim
  before the KV, at both decision routes. The fence stands where the node cannot remember: no journal (no
  `[persistence]`), or an entry that did not decode. **Engineering defaults this PR chose, each inside the row:** (i)
  keyed by request, not by signature digest, so a request is answered once at this node whoever decides — which also
  — an issue or refusal of a request this node revoked is `already_answered` from the journal; `already_revoked` rests on the verified checkpoint (an issue) and on `…/revoked` (a revoke, which the memory never blocks, round 1 below); (ii) held for the **latest** of the admission span, the request's
  expiry and, for an issue or a revocation, the grant's `valid_until` — the row's window is a minimum, and the grant's
  bound keeps a re-issue from lowering a live grant's revocation checkpoint; at most an hour; (iii) the fence's bound
  is the start plus the drift bound ahead (`t < start + ahead`), the exact set an earlier process could have
  admitted, and only signed issues are fenced (refusals and revocations are idempotent or on the denial side — #886's
  review, D-b), and a memory never marked fences every signed issue; (iv) an answer whose KV write fails is withdrawn
  in this process, so the retry the route asks for is admitted, and from the journal only when the write cannot have
  reached the disk; (v) `checkpoint_seq_held` verifies the checkpoint (this node's key, its authority, this
  request's scope) and reads anything else as absent, counted — beside the journal, so a genuine checkpoint whose
  answer the journal has pruned still refuses; (vi) pruned and compacted when the map doubles. **Review round 1
  (#886, the coordinator's decisions D-a and D-b of 2026-12-04):** a journal that did not exist before the start
  remembers nothing (a first start, or one deleted with the WAL kept, pays one fence window); `mark_started` runs on
  every start and the replay corpus `y2-schedule-run` is re-recorded; the memory never blocks a revocation (one whose
  `…/revoked` was removed is re-stated; the journal write follows the offer and the sweep — and, after the confirm
  round, is best-effort, a failure counted and the records written all the same); an answer is held one
  millisecond past the admission span and the signature re-checked fresh under the claim; every bound is capped at an
  hour after the answer.

### Wave 2 — the developer surface (one MINOR)

#### N3 · `--format json` for `explain`, `declare`, `tls`

`mycelium.<cmd>/1` *(new)* for the three; `explain --closure`'s `mycelium.closure/1` kept; goldens under
`tests/fixtures/cli/` *(new)*. **Exit:** every subcommand's JSON parsed against its golden.

#### N5 · The agent guide the binary serves

`mycelium skills get fleet` *(new)*; a root `AGENTS.md` *(new, ≤ 2 KB; distinct from `docs/wiki/AGENTS.md`)* for Codex,
Cursor and Orca's workers; **the `CLAUDE.md` line is load-bearing** (Claude Code reads a root `AGENTS.md` only without a
`CLAUDE.md`). **Exit:** the guide's commands are the `one-hour` job's, by test; the size gated.

#### N4 · `mycelium dev --isolate <name>` — the fleet and the worktree's wiring now; the identity after I7

**Fleet:** N nodes from a declaration directory, kept up, re-declaring on change; an injective isolate encoding;
the banner names the `CARGO_TARGET_DIR`; `[authority]` built for the fleet with `gateway_identity_issuer = "dev-<isolate>"`.
**Wiring:** `dev` writes `.mcp.json` (Claude Code; project-scoped approval remembered and resettable), `.cursor/mcp.json`
(Cursor; Auto-review by default) and `.codex/config.toml` `[mcp_servers.mycelium]` (Codex; trusted projects only), each
with a **separate low-scope bearer** (`mcp:invoke`, `grant:read`, `grant:relay`); an existing file merged, an existing
`mycelium` entry refused by name. Orca writes a starter `.mcp.json` only on a click in its settings and never
overwrites; it writes no project Codex or Cursor file. **Identity:** after I7 — until then `dev` issues no developer
certificate, and a decision in a dev fleet is made by a service principal (I1) the developer runs. **Exit (now):** two
fleets on one host isolated; colliding names refused; re-declare without restart; a Claude Code worker lists the tools
after its approval; the low-scope bearer signs nothing. **Not built, stated:** a fleet across hosts; the developer
identity (I7).

#### N1 · `mycelium mcp`

A stdio MCP server over the gateway routes (`doctor`, `explain`, `wire_check`, `declare`, `grants_pending`,
`grant_decide`, `grant_revoke`, and `cancel_call` after I4) with the low-scope bearer; decision tools relay a signed
body. **Depends on:** N3, I1, I3. **Exit:** a decision relayed with the supervisor's signed body, the journal naming the
supervisor; a fabricated body refused; CI against a node.

#### N6 · `mycelium watch --format json`

One stream: grants, `declare --watch` findings, `doctor` changes. **Depends on:** N3, N4. **Exit:** the three kinds
in a node-free test.

#### N7 · The Orca plugin — *after I7 (its P1, P3 and P7)*

A view over routes, holding no key: `workspace.created`/`removed` (the current names) to offer `dev` via
`terminal:send` — a command channel, which is why consent is not a terminal; a card per `grant_request` from `watch`;
the decision requested from `dev`, consent at the OS (I7), the record's `signed_with` grade shown; `explain` in the
panel. Orca facts at `981ad63b`: capabilities `workspace:read`, `agent:read`, `terminal:send`, `notifications:show`,
`storage:own`, `secrets:own`, `settings:own` (`storage`, `secrets`, `events:subscribe` are aliases); **no network
capability**, so the plugin's HTTP is ungated and stated; **plugin notifications reach phones through the push
gateway**; a manifest declares `engines.orca` as a **floor**, not a pin, so the plugin names the floor it was tested at
and the exact release of its recorded run; the catalog label for a non-official plugin is "Unverified" or
"`<catalog> · <owner>`". **Exit:** on the recorded release, a workspace gets a dev fleet from the offer; a card within
the stream's latency; approval only after the OS prompt with `os_presence(macos, unbound)` on the record (I7's P1 and P3: the blob
path, so the terminal cannot satisfy it on macOS), `tty` elsewhere and said so on the card, with what `unbound` means and the `tty` residual's text (I7, B): "on this platform the consent key is a file any process running as you can use; this decision may have been made without you"; a plugin typing into `dev`'s terminal produces no signature on macOS; the Orca half *run when
supplied*.

### Examples and documentation (no new mechanism)

| Id | Item | Depends on | Exit |
|---|---|---|---|
| **E1** | **The Eve supervisor** — an Eve agent on Slack/Teams cards consuming N1's tools, signing with its own client certificate (I1; `signed_with = service`) | I1, I3, N1, Y6 | the flow against a local Eve channel in CI; the card *run when supplied* |
| **E2** | Re-pin Y6 to Eve 1.0.0 | Eve 1.0.0 | `eve-fleet` green |
| **E3** | Y12's *not built* names Eve's position | — | the sentence |
| **E4** | The wiki comparison record and the plan's five reviews — recorded in #715's thread, this plan's status paragraph and the *Revised from* column, nowhere else today — as a dated example of rule 4 applied to a plan, with D8 as the lesson | — | the dated entry |
| **E5** | An Orca plugin — N7 | — | — |
| **E6** | `examples/orca_worktree/` — the walk in a `--features sim` test build with the consent recorded (after I7; before it, with a service principal deciding), the Orca run recorded | N1, N4, N7 | the `sim` walk green in CI |

## 4 · Sequence and release shape

```
Wave 1a (identity for services, one MINOR):  I0 ──> I1 ──> I3 ──> S-exchange ──> I5
Wave 1b (spikes, in parallel with 1a's PRs):  S-cancel ──> I4 · S-succeed ──> I2 · S-presence ──> I7   (one MINOR)
  with it, from the critique plan (D11):       CR2's first PR (the use marker) · CR13's counter · CR12
  before its tag, from security-operations:     SO2 (SDK audits) (not built at the wave 1b tag) · SO3 (attested release assets; no MINOR of their own)
Wave 2 (developer surface, one MINOR):        N3, N5 ──> N4 (fleet, wiring) ──> N6 ──> N1 ──> E1
                                               I7 ──> N4 (identity) ──> N7 ──> E6
  with it, from security-operations (D11):      SO1-1 ──> SO1-2 · SO1-3 (SIEM export; after wave 1b's release)
Any time:                                      E2, E3, E4
```

## 5 · Upgrade windows and behaviour changes

- **I0:** none without `[authority]`; with it, doors that enforced nothing now refuse; a build without `compliance`
  refuses the start by name; **an older binary ignores the table silently** — upgrade before relying on it.
- **I1:** `cs`/`cn` optional under `v: 1`, safe both ways; a certificate-holding principal's unsigned action counted then
  refused (counted, as built: at the `/mcp` `tools/call` door, both `/a2a` doors and the provider of an `mcp.invoke` or
  `skill.invoke`; the KV routes, the raw RPC routes and `ServiceHandle::gateway_rpc_call` count nothing); **key-less principals lose action scopes at the refusal release** (`oidc:`, `anonymous`, the legacy token;
  `/mcp`, KV, `/a2a`); `identity:write` is an existing scope, so a token holding it for `/gateway/identity/revoke` gains the client-cert
  door at the upgrade — reissue narrower tokens first; `ExecutionAuthority::new` takes the shared `TrustedExternalIssuers`
  handle (a caller breaks); `sys/client-cert/` ignored by an un-upgraded node (shown); a
  `mycelium-client://` certificate refused at the mesh from this release; pre-row-Q node certificates unaffected.
- **I3:** an unsigned decision body counted then refused; `grant:relay` inert at an un-upgraded gateway.
- **I5:** `ot` optional; the provider's egress list must admit the issuer; a provider without `compliance` refuses a call
  carrying `ot` as `not_in_build`; an envelope past 8 KiB is refused `caller_context_too_large`, as today. A gateway
  that exchanges needs the token endpoint, its client id and the secret's environment variable, each refused by name at
  start when unset; a provider verifying `ot` needs its own `[oidc]` table with `exchange_audience` (rev 0.11) and
  `exchange_client_id` (the `azp` it accepts), and still fills today's required `audience`. Nothing changes for an
  `[oidc]` table without `exchange_audience`. At a verifying provider an `oidc:` action without an `ot` is refused, so
  upgrade the gateways and set their exchange before the providers set `exchange_audience`.
  - **An older binary ignores `exchange_audience` silently** (#757's confirm round): `OidcConfig` accepts unknown keys
    (it has no `deny_unknown_fields`). So a provider configured to verify before it is upgraded **enforces nothing**:
    it admits an `oidc:` action as today, without an `ot`. Upgrade the provider's binary before relying on its setting.
  - **A provider-only `[oidc]` table opens that node's own gateway door to the IdP's users.** Any `[oidc]` table counts
    as a credential model (`gateway_credential_model`, `src/agent/guarantee.rs`), so a provider node with an HTTP gateway
    then admits the IdP's users there with the table's `group_scopes`. Its issuer and JWKS hosts are checked against
    `egress.allow_hosts` at start (`src/agent/lifecycle.rs`). Give a provider-only table no `group_scopes`, or no gateway
    port, if that door should stay shut.
- **I2:** a `ca_cert_pem` holding more than one certificate is refused by name at start. **Before upgrading, an operator
  whose `ca_cert_pem` holds an extra certificate removes it**, keeping only the fleet CA's: the extra certificate was
  ignored before, so removing it changes nothing. Only `ca_cert_pem` is affected, not `cert_pem` or the on-node CA, and
  the upgrade note says so (`deprecations.md`). The successor-issued certificate and the phase live under
  `auto_cert_dir/succession/`, and the operator's files are never written. Every member is upgraded before `tls commit`.
  Also (rev 0.18):
  - **`CertIdentity` gains a public field, `first_issued_ms`.** An exhaustive struct literal or destructure breaks.
  - **A new route, `GET /gateway/identity/inventory`, under a new scope, `identity:read`** (`compliance`-gated). An
    older gateway answers 404. Issue the issuer's token with the scope.
  - **The transparency log's roots change at narrowing.** A node's head is recomputed from the revocations its fold
    counts against the successor anchors. An exporter comparing roots across the window sees the change and should not
    read it as tampering.
  - **Client certificates are re-issued.** `tls succeed` re-issues each client principal's current key under the
    successor. A service needs its new certificate before narrowing, and one left on an old-CA certificate reads
    `Unknown` after it.
  - **Consent certificates are re-issued too.** `tls succeed` re-issues each I7 consent principal over its public key,
    carrying its grade. The developer publishes the new certificate before narrowing, and the private key does not
    move.
  - **A provider does not narrow while a gateway it has seen sign is unanchored under the successor.** It stays
    widened until the gateway is anchored, removed or accepted (`tls succeed --narrow --accept-unanchored`, audited).
  - **A succession window must be longer than `GRANT_TTL_CAP_SECS` + 2·skew + `max_drain_secs`.** A shorter one is
    refused by `tls succeed` and at a node (`succession_window_too_short`).
  - **CA certificates carry a generation** (`caGeneration`). `tls ca` mints generation 0, and `tls commit` mints the
    successor at generation n+1. A CA without the extension is generation 0, so nothing changes for a fleet that never
    succeeds.
  - **The client-certificate journal gains a record type, `RaisedWithCert`.** Old `Raised` entries still decode. A
    downgraded binary skips the new ones with a warning, and so loses the marks written after the upgrade.
  - **The inventory route is paged:** at most 64 nodes or 4 MiB per page, with a `next` cursor.
  - **After narrowing no node is legacy.** A node with no successor-issued record has no trusted key.
- **I4:**
  - **`cancellable` and the fleet.** A 2.38-or-later reader refuses a `cancellable` key by name, and a ≤ 2.37 reader
    reads it as a plain allowance. Declare it only once every node is upgraded.
  - **A `call:` mandate is enforced only at an upgraded, enforcing provider.** An un-upgraded provider parks `cm` in
    `x`, and a provider without provider enforcement never assesses it. Either runs the call uncancellable (M2).
  - **A foreign evaluator** treats no rule as cancellable until it maps `Decision.cancellable` (§6 item 5).
  - **New settings:** `gateway_mint_call_mandates` (default `false`), `call_mandate_ttl_secs` (default 300, at most
    `GRANT_TTL_CAP_SECS` = 3600), `max_drain_secs`, and `grant_retention_secs` (default 7 days).
  - **Behaviour change:** `grant/` records are now collected past `grant_retention_secs`, never below D-5's floor.
    Until this release nothing collected them.
  - **New refusals at `validate()`:** a `call_mandate_ttl_secs` above the cap, a `grant_retention_secs` below it, and
    `requires_mandate = "call:*"`.
  - **The `call/` key family is owned.** The raw KV routes answer it `403 protected_key`.
  - **An SDK-served call** may receive a `cancel` event on its serve stream. An SDK that ignores the event keeps
    running locally, and its reply is discarded.
  - **The API is additive:** `Decision.cancellable`, `PresentedCallMandate`, `MandateRefusal::Revoked { term }`
    (`#[non_exhaustive]`), and `GatewayCaller.call_mandate`.
  - Wire v12 is unchanged: `cm` is a payload field.
- **I7:** **no release carries consent decisions before row I7-S is built** (the maintainer, 2026-11-18): the
  approver signs what it saw. The release workflow refuses the tag meanwhile, as it does for the provisional OID.
- **I7:** **every node is upgraded before a P-256 consent certificate is published** (P6).
  - An un-upgraded node's client-certificate fold reads an Ed25519 key only (`ed25519_key_from_cert_der`), so it
    ignores a consent certificate silently, cannot judge a consent decision, and its publication door refuses one.
  - A consent key lives under its own principal, `consent:{issuer}/{name}` (H1), so no node, upgraded or not, sees it
    supersede a service's `token:` key.
  - At the mesh, a consent certificate is refused by `refuse_if_removed` before the client-scheme check runs, because
    it carries no Ed25519 key. That holds on every version I1 runs on.
  - A pre-I7 SDK's signed decision, naming no grade, verifies unchanged and records `service`.
  - **An evaluator policy keyed on `token:` principals does not match a `consent:` decider**: add rules for the
    `consent:` principals, and their entries in `gateway_consent_principals`, before developers decide.
  - `SignedDecision` gains the grade, and `issue_client_cert` a public-key form. These and the other API types (a)'s
    reach widens are listed in I7's row, each with a `deprecations.md` entry.
- **N4:** three configuration files written into the worktree, merged.
- Wire **v12** unchanged throughout: every field is payload (`cs`, `cn`, `ot` park in `x` at an older provider).

## 6 · Verification

1. **Wave 1a goes to the independent review as a buildable document**; the reviewer is asked whether any premise of
   I0, I1, I3 or I5 fails against the code, and whether the one-of-two scope shape, the client-cert fold's
   judgment by signature and issuance, and the signature vector are specified enough to build.
2. **Wave 1b's rows are not reviewed until their spike's note exists**; the note is reviewed with the row.
3. Every row: the fail-first test, the enumeration, the review before merge, the feature page and registry entry, the
   CHANGELOG and upgrade note.
4. Measurements that are run, not asserted, dated on [`what-is-proven.md`](../operations/what-is-proven.md): I1's
   handshake refusal; S-cancel's latency; S-succeed's live re-root; S-presence's probe.
5. The private Cedar adapter re-pins on I3 (§9 O7, delivered at v2.40.0, private #34) and, later, I4. At I4's re-pin it
   maps a rule's `cancellable` onto `Decision.cancellable`. Until then, D-2's requirement does not apply under it.

## 7 · Not in scope, by decision

- A model-in-the-loop approval (Eve's `auto()`); Orca as a runtime dependency; Eve as a compatibility promise (D24).
- M-of-N approvals; keyed federation principals; Linux and Windows user presence beyond `tty`; a fleet-wide rule set.
- A task API in the substrate (I4 is narrower, §2).
- A decision signed by an OIDC assertion; a forwarded OIDC bearer.

## 8 · Evidence

Filled as rows close: each promise quoted beside the code and the test that deliver it, or *not built*.

| Row | Promises, and what delivers each | PR |
|---|---|---|
| I0 | *"`[authority]` (new config table): the declaration directory, `unit` … the evidence journal's path, the tier, the freshness bound and the entitlement rule"*: `AuthorityConfig` in [`mycelium-core/src/config.rs`](../../mycelium-core/src/config.rs) — `declarations`, `unit`, `journal`, `tier`, `freshness_ms`, `entitle_grants` (`node` · `fleet`), `scope`, and **`skew_ms`**, which the row did not name: the strict gate's clock model needs a skew, and the node's `max_clock_drift_ms` (300 s) made every freshness bound under 20 minutes unbuildable; `deny_unknown_fields` (`an_unknown_key_in_the_table_is_refused_at_load`). *"builds the reference evaluator from that unit's `[[rule]]`s only … keeps the bare form for this unit and loads no other unit's rules"*: `plan` in [`src/agent/declared_authority.rs`](../../src/agent/declared_authority.rs) — each rule as written, a bare `tool:x` also at `tool:x@<node>`, a grant-requiring rule on the unit's own principal also for `node:<id>`; a second unit's rule admitting the refused call admits nothing (`the_gateway_door_decides_by_this_units_rules_and_records_each_decision`). *"the operation map covering every door the binary serves (an unmapped door refuses the start by name)"*: `evaluated_doors` ([`src/agent/http/mod.rs`](../../src/agent/http/mod.rs)) and the provider's protected kinds (`doors`), checked by `check_doors` (`a_door_the_evaluator_leaves_unmapped_is_named`); the take, claim and emit doors are not listed — they ask only when an exposure rule selects, and the table attaches no exposure policy. *"constructs the authority and attaches all three with `with_action_evaluator`, `with_execution_authority`, `with_provider_enforcement` and `with_evidence_journal`"*: `attach`, called by `start()` after `preflight()` and before the lifecycle boundary ([`src/agent/lifecycle.rs`](../../src/agent/lifecycle.rs)), the journal first. *"A build that cannot enforce the table (no `compliance`) refuses the start by name"*: `preflight()`; `an_authority_table_without_compliance_refuses_the_start_by_name` (the default-feature lib run). *"an older binary ignores the table silently and the upgrade note says so"*: `deprecations.md` §83. *"`doctor` reports `ae.*`, `prov.enforcement` and the journal"*: the doctor attaches the plan without opening the journal, and `ae.recorded_before_dispatch` reads the declared journal as enforced on a node never started (`the_doctor_reports_what_authority_would_attach_and_opens_no_journal`, which also shows no journal file created). **Exit:** *a call no rule permits refused at its gateway door … journaled* — the capital-ledger call, refused before the tool runs and recorded *indeterminate* (no allowance matches; the reference evaluator denies only under a prohibition, and indeterminate is never a permit); *a call under a revoked grant at its provider door, journaled* — `the_provider_door_refuses_a_call_under_a_revoked_grant`, the refusal recorded at `provider` with the grant's hash; *`no_evaluator` never appears* — asserted on every answer and record of both; *a second unit's rule … does not admit* — above; *an unmapped door, an empty directory, an undeclared unit, and a build without `compliance` each refuse the start by name* — `a_door_the_evaluator_leaves_unmapped_is_named`, `each_unbuildable_declaration_refuses_the_start_by_name` (also: a missing directory, two units with one principal, an exposure rule, a gate the strict profile refuses, an evaluator already attached in code, a journal that does not open, the advisory tier), and the no-`compliance` test. Seen failing first: with `attach` planted to attach nothing, the capital-ledger call ran, the grant door answered `no_evaluator`, the doctor read `ae.*` as not configured, and an unopenable journal started. **Found on the way:** the reference evaluator selected no arguments, so a `requires_values` rule never decided at a live door (CHANGELOG *Fixed*). **The scaffold:** `governed-call`'s `node.toml` now fixes its gateway issuer (`gateway_identity_issuer = "governed-call"`) and its unit names the treasurer `token:governed-call/treasurer` with a `grant.revoke` rule — the revoked-grant test runs over the scaffold's unit unchanged (seen failing on the scaffold as it was: the issue refused at the grant door), and `the_scaffolds_node_toml_with_an_authority_table_loads_and_decides_through_the_config_path` loads its `node.toml` through `GossipConfig::load_from_file` and `validate()`. *"the binary over the `governed-call` scaffold"*: CI's scaffold job builds the binary with `cli,tls,compliance,llm`, runs `mycelium doctor` over the scaffold's `node.toml` with `[persistence]` and `[authority]` appended, and starts the binary over it, checking it logs the attach and opens the journal; the doors' decisions over the binary are **not built** — the bare binary serves no tool of its own, so a call reaches no handler, and the door refusals are shown by the lib tests over the same unit and configuration path. **#733's review, round 1 (each seen failing first under a plant, one build, one variable per plant):** one source of authority on every `preflight` — an evaluator, an execution authority or a journal attached in code refuses (`an_authority_attached_in_code_beside_the_table_refuses_the_start`; a second `preflight` reads the table's own as its own, `a_second_preflight_reads_the_tables_attachments_as_its_own`); durable epochs under `<persistence>/<node>/authority/`, and `secure-single-domain` met from the table (`the_table_meets_the_secure_profiles_authority_requirements`); `[persistence]` required; the doctor checks the journal's path and sets the plan in memory without opening, spawning or `mark_started`; a bare `skill:` qualified to this node (`a_bare_skill_resource_is_qualified_to_this_node`) and the node scope stated; the second-unit rule on `*`, so the test fails if another unit's rules load; `skew_ms` = 0 refused and the bound *s* ≤ *F*/6 stated with its assumption; a prohibition's named value decided as written — present and equal denies, absent is `Indeterminate`, present and different leaves the allowances to decide (the round's first reading, a different value refusing, made every `over_ceiling = true` deny rule refuse every order — the co-op's `procurement_authority` demo in CI — and was corrected; `a_prohibition_whose_value_is_present_and_equal_denies`, `…_is_absent_is_indeterminate`, `…_is_present_and_different_does_not_apply`). **Not built, stated:** the doors' decisions over the binary itself (above); the epoch floor on a table-only node — no route or configuration installs a newer epoch, so its gate stays at epoch 1 and the durable epochs hold only that floor (an embedder installs one with `install_epoch_durably`); other units' rules; the Cedar evaluator from configuration (private); a gate spanning more than one `ResourceAuthority`; exposure rules (refused at start); mandate authorities' keys (`TrustedExternalIssuers` empty until I1); tools and skills on another node. | #733 |
| I1 (first half) | *"`mycelium tls issue --client <name>`: an Ed25519 certificate with SAN `mycelium-client://<issuer>/<name>`"*: `issue_client_cert` / `generate_client_cert` in [`mycelium-core/src/tls.rs`](../../mycelium-core/src/tls.rs), reached by `mycelium tls issue --ca-dir <dir> --client <name> --issuer <issuer> --out <dir> [--force]` ([`src/main.rs`](../../src/main.rs) `tls_issue_client`) — **a departure:** the row's flag alone cannot write the SAN, which names the issuer, so `--issuer` is required beside it; the serial is the issuance in ms (`issuance_after`), the SAN holds the client URI only, and a segment is 1–128 of `A-Za-z0-9-_.` (`valid_client_segment`; `a_client_identity_is_read_exactly_and_bad_segments_are_refused_at_issue`); replacing a key file needs `--force`. *"Both mTLS verifiers refuse the scheme (seen failing first)"*: `refuse_if_client` after the chain and removal checks in `RemovalAwareClientVerifier::verify_client_cert` and `RemovalAwareServerVerifier::verify_server_cert`; `a_client_certificate_is_refused_at_the_mesh_both_ways` — seen failing first with both calls planted out (*"ADMITTED: a client certificate dialled the mesh: Ok(())"*); the serving case uses a CA-minted client certificate that also names an IP, because an issued one already fails the name check. The bulk verifier inherits the refusal: a `General` error is final there, never re-tried against `bulk_ca_pem_path`. *"a pre-row-Q node certificate naming no URI stays admitted"*: the same test, both a node certificate and `legacy_cert` admitted. *"`verify_member_cert` … must not apply the scheme refusal"*: unchanged, asserted in the same test. Measured against the binary: [`what-is-proven.md`](../operations/what-is-proven.md#client-certificate-refused-at-mesh). *"`POST /gateway/identity/client-cert` … under `identity:write` … `compliance`-gated"*: `gw_identity_client_cert` ([`src/agent/http/compliance.rs`](../../src/agent/http/compliance.rs)), the scope map in `authz.rs`, audited by `audit_govern`; `the_client_cert_door_is_identity_write_and_publishes_what_it_judged` (403 without the scope, 422 `not_a_client_certificate` for a node certificate, 200 and sealed). The door refuses a certificate from another CA (`not_issued_by_the_fleet_ca`), one issued past the clock plus the skew bound, and one older than the principal's newest already read (`409 superseded`) — `the_publish_refuses_a_node_certificate_a_foreign_ca_and_a_superseded_key`. *"`sys/client-cert/{principal-hex}/{key-hex}` (new namespace, absent from `SELF_OWNED_SYS_PREFIXES`)"*: `CLIENT_CERT_PREFIX` / `client_cert_key` ([`src/agent/client_cert.rs`](../../src/agent/client_cert.rs)); the raw KV routes already refuse it under `sys/` and now name this door. *"the fold judges by … the certificate's CA issuance — `judge_cert`'s shape — never by KV LWW time"*: `judge` — `client_identity` for exactly the path's principal and key, `verify_member_cert`, issuance no later than wall clock + `max_clock_drift_ms` (300 s when 0), counted in `future`. *"a high-water mark of the newest verified issuance … in memory and in the node-local journal … a certificate at or below the mark is refused for good"*: `ClientCertLedger` (papaya `compute`, retry-safe, the mark only rises; ties on the greater key, `Mark`'s order); the journal `identity/client-certs.journal` opened at start under `[persistence]` (a journal that does not open refuses the start), budget `JOURNAL_PER_PRINCIPAL` 64 / `JOURNAL_TOTAL` 65 536 records — 64 supersessions at a reading node, about 32 at the publishing gateway, which journals `Raised` and `Published` for each — a saturated principal recorded and warned. The fold runs on arrival (`kv_subscribe_prefix` on the prefix, `refresh`), at start, at publish and at every query. *"a superseded client key refused once the newer record is read, and still refused after that record is overwritten and, under `[persistence]`, after a restart"*: `a_newer_certificate_supersedes_the_older_key_and_an_overwrite_cannot_lower_it` (overwrite with garbage, then tombstone), `a_record_written_by_a_member_supersedes_on_arrival_before_anyone_asks`, `a_supersession_survives_a_restart_under_persistence_with_the_newer_record_gone` (plant inside: the journal removed brings the older key back). Seen failing first: with the mark allowed to fall, all three failed (*"SUPERSESSION LOWERED"*, *"RESTORED"*); with the journal not opened, the restart test failed. A tombstone of the newest record does not retire its key — only a newer certificate does (stated). Every record of a principal is judged, uncapped: `junk_records_sorted_ahead_cannot_hide_a_newer_certificate` (seen failing first with a 64-record cap, which let a member's junk sorted ahead of the newer record keep it from ever being judged); junk is refused before the chain check, and a genuine record exists once per issued certificate. **Not built in this PR, the row's second half:** `TrustedExternalIssuers` shared at the three holders and `ExecutionAuthority::new`'s new signature, with its lock-order row; `gateway_actions_unsigned{kind}` and the refusal of a certificate-holding principal's unsigned action; refusing a client's call at a gateway without `gateway_identity_issuer`; `cs`/`cn` (D1′) in `frame_with_context_at` and `verify`, and the `tests/fixtures/cs/` vector in Rust, jest and pytest; the `grant/` key change for client holders and every reader of it, `revoke_grant`'s `tool:{tool}@{provider}`, `POST /gateway/grants/request`; the SDK `tools/call` clients and `cs`/`cn` in both A2A clients; the exit's three-node fleet of published binaries; and the exit's *an un-upgraded node's reading of `sys/client-cert/` (shown against the previous binary)* — not shown, and #741's review found that a 2.39 node admits a client certificate at the mesh as a URI-less certificate, so `deprecations.md` §86 says to upgrade every node before issuing one. **#741's review, round 1:** a certificate with no readable issuance (a serial over 8 bytes, as `openssl` writes; read before as issuance 0) is refused by name at the door (`no_readable_issuance`) and ignored as a record — `a_client_certificate_with_no_readable_issuance_is_refused_by_name`, seen failing first; the issuing host's clock orders certificates, so a host whose clock runs behind can issue one that orders below its predecessor (stated). `refresh` makes one store scan grouped by principal and checks each distinct certificate's chain once, cached by digest (`cert_facts`' shape, bounded, cleared when full), single-flight as the revocation fold is — `many_junk_principals_cost_one_scan_and_one_chain_check_per_certificate`, seen failing first (151 scans; 150 chain checks again). The publishing gateway republishes its records (in memory, and journaled under `[persistence]`), as `revocation.rs` republishes a node's own — `a_node_joining_later_reads_a_tombstoned_newer_record_back`, seen failing first; a record whose publisher is gone for good and which every node has lost is not restored (stated). `IssuedInTheFuture` is covered by `a_certificate_issued_in_the_future_is_refused_at_the_door_and_ignored_as_a_record`. The page says the issuer must be set explicitly (the default node id holds a `:`). **Follow-up, recorded:** the revocation fold's `nodes_with_records` / `fold_node` rescans the store per node, the same cost shape as `refresh` had; not changed here. **Residual, stated:** the cache holds 4 096 certificates, so past that many crafted certificates it churns and each `refresh` re-checks every chain — the cost is bounded by the store, not by the cache; and `refresh` still runs inside the identity watcher's loop, so a large client-cert fold delays the revocation fold behind it — moving it to its own task is a follow-up. A cached admit outlives the certificate's `notAfter` until the cache churns, the same gap as `revocation::cert_facts` (this tree issues to 2099). **#741's confirm round:** a `Published` journal entry is appended only when the held record changes, inside the same 64 / 65 536 budget as `Raised` (`repeated_identical_publishes_leave_the_journal_bounded`, seen failing first: 557 → 24 507 bytes); the publisher leaves alone a stored certificate for the same key that the CA issued at or after its own, so two gateways holding the key's two certificates do not rewrite each other (`a_later_certificate_for_the_same_key_is_not_rewritten_by_the_publisher`, seen failing first); on load the journal keeps the newest published record by (issuance, key), not the last appended (`the_journal_keeps_the_newest_published_record_whatever_the_append_order`, seen failing first). **#741's final confirm:** the publisher's skip test is the fold's `judge`, skew bound included, so a far-future same-key certificate planted at the path is rewritten (`a_far_future_certificate_for_the_same_key_is_rewritten_by_the_publisher`, seen failing first). **Questions for the second half (#741's review, item 7):** the door does not check the certificate's issuer against this gateway's `gateway_identity_issuer`; any `identity:write` bearer can publish for any principal; the audit record names the principal, not the bearer who published; a client named `legacy` would collide with the legacy token's principal; journal appends are fire-and-forget, so a crash right after a supersession can lose its record. The fold answers *current*/*superseded*/*unknown*; nothing consults it at a call yet, because no call carries a client key until `cs` exists. | this PR |
| I1 (second half, PR 1 of 3) | **The split, stated:** PR 1 (this) is the client's own signature end to end; PR 2 is the SDK `tools/call` clients and `cs`/`cn` in both A2A clients, grants held by a client principal (the `grant/` key and every reader, `revoke_grant` evaluating `tool:{tool}@{provider}`, `POST /gateway/grants/request`), and `TrustedExternalIssuers` shared at the three holders with `ExecutionAuthority::new`'s signature and its lock-order row; PR 3 is the three-node published-binary exit run. *"`cs`/`cn` (D1′): `frame_with_context_at` writes them"*: the envelope gained `cs` and `cn` beside `m`, outside the gateway's signature (they authenticate themselves), written by `frame_with_client_signature_at` ([`src/agent/gateway_caller.rs`](../../src/agent/gateway_caller.rs)), which `frame_with_context_at` now calls; the `/mcp` `tools/call` door and both `/a2a` doors (send and stream) read `params._meta.cs`/`cn` (`client_sig::at_door`) and carry them; the LLM doors bind none. *"`cs` covers the operation, the resource, the arguments' digest over the canonical form … the client's `issued_at` and `cn`"*: `client_signature_message` ([`src/agent/client_sig.rs`](../../src/agent/client_sig.rs)) — the tag `mycelium.gateway/client-signature/1`, then the **principal** (not in the row: without it a signature could be presented under another bearer), the operation, the resource before `@`, the digest, `t`, `instance`, `counter`; a `tools/call` signs `("tools/call", "tool:{name}", digest(arguments))`, an A2A send `("skill.invoke", "skill:{id}", digest({"text": …}))` — the operations the preflight already uses. *"one new vector pins the signature"*: `tests/fixtures/cs/vector.json`, checked by `the_client_signature_vector_is_the_same_in_every_language` (Rust), `client_sig.test.ts` (jest) and `test_client_sig.py` (pytest, with the new optional `cryptography` extra `[sign]`, installed in CI's pytest jobs); Ed25519 is deterministic, so the signature is pinned as well as the message. *"`verify` checks `cs` before the cache"*: in `verify`, after the gateway's signature and freshness and before `verify_received`'s windows — the binding read from the request (`binding_of`: a `tools/call` payload's name and arguments, checked against the envelope's resource claim; a skill's text and the claim's skill; any other kind refuses a signature, `client_signature_unbound`), the signature (`client_signature_invalid`), the key the principal's **current** client key by `client_key_standing` (`client_key_unknown`, retriable, for a key with no certificate here; `client_key_superseded`, final), then the client's issue time on the envelope's window (`stale`). *"`instance` a random 64-bit id the process draws once … the Rust client draws `instance` through the seam, the SDKs from `os.urandom` / `crypto.randomBytes`"*: `ClientSigner::new` draws through `sim_seam::rng_u64_from`; `mycelium.ClientSigner` and the TypeScript `ClientSigner` from those two. *"a new window type keyed per (principal, certificate key) … eviction-only floor per instance"*: `ClientReplayWindows` — keyed principal → key → instance, each instance its own `(t, c)` set and floor, 65 536 per instance; a new instance past 1 024 per key is refused, answered and counted (`client_instances_exhausted`, round 1) — **a bound the row did not state**, since only the key's holder can mint instances; lock-order row 76. *Exit:* *"a foreign-key `cs` refused"*, superseded and tampered too — `the_provider_checks_the_client_signature_binding_signature_and_key_standing`; *"a replayed `cn` refused and a reordered honest pair admitted; two processes under one certificate not colliding"* — `a_replayed_cn_is_dropped_and_reordered_and_concurrent_honest_calls_are_admitted` (a replay dropped unanswered, as an envelope replay is); *"the cross-language vector green in all three suites"* — above. *"A `token:` principal with a certificate on record and no `cs`: counted (`gateway_actions_unsigned{kind}`), then refused"*: counted at the `/mcp` and `/a2a` doors (`UnsignedActions`, `mycelium_gateway_actions_unsigned_total{kind}` under `metrics`); **the refusal is not built** — §5 says counted, then refused, so it waits for the refusal release (`deprecations.md` §87 announces it). *"A client's call at a gateway without `gateway_identity_issuer` is refused by name at call time"*: `at_door`, `-32602` `gateway_identity_issuer_unset`, before dispatch. The `/mcp` door end to end, a signed call reaching the tool with its verified signature (`GatewayCaller::client_signed`): `the_mcp_door_carries_a_client_signature_counts_an_unsigned_one_and_needs_an_issuer`. Seen failing first, one build per plant: the standing check out (*"FORGED"*), the signature check out (*"TAMPERED"*), a generic binding for every kind (*"UNBOUND"*), the window keyed across instances (*"COLLIDED"*), the window skipped (*"REPLAYED"*), the door's issuer check out — the call was dispatched and refused **at the provider** as `client_signature_invalid`, since the principal no longer matched the signed one (*"DISPATCHED"*), the count out (*"UNCOUNTED"*). **#741's questions for this half:** (1) the door now publishes only its own issuer's certificates — `409 gateway_identity_issuer_unset`, `422 issuer_mismatch` (`the_client_cert_door_checks_its_issuer_and_audits_the_bearer`, seen failing first: the foreign certificate was published); (2) any `identity:write` bearer may still publish for any principal of its issuer — stated, by design: the record's authority is the fleet CA's signature, and `identity:write` is an operator's scope; a per-principal publishing scope is not built; (3) the audit record now names the bearer (`by`) — the same test, seen failing with the field planted out; (4) a client named `legacy` is refused at issue and read as no client (`RESERVED_CLIENT_NAMES`, `a_client_named_legacy_is_refused_at_issue_and_read_as_no_client`, seen failing first) — a **named token** called `legacy` collides with the legacy token's principal the same way, which predates I1 and is not changed here (stated); (5) journal appends stay fire-and-forget, as the revocation ledger's are — a crash between a supersession and its append loses the journal record, which matters only if the newer certificate's record is also gone from the store by then (the store's own WAL replays it otherwise); stated, not changed. **#742's review, round 1:** (1) the arguments' digest a client signs is **RFC 8785 (JCS)** — `canonical_json` in Rust, `canonical_json` in Python, the existing `canonicalJson` in TypeScript (already JCS: ECMAScript numbers, UTF-16 key order) — because `serde_json` writes `1e-5`/`1e16`, Python `1e-05`/`1e+16`, JavaScript `1e+21`, so an honest Python call with a float was refused; the vector gained seven `canonical_cases` (exponent-form floats `0.00001`, `1e16`, `1e21`, `1e-7`, the largest double, non-ASCII and control text, keys sorted by UTF-16 code units at depth), checked by `the_canonical_arguments_are_the_same_in_every_language` in Rust, jest and pytest — seen failing first in Python (`1e-05`) and with Rust's digest planted back to `serde_json`. **The client digest is not shared** with the mandate/grant `arguments_digest`, which is unchanged; its readers, enumerated (`grep -rn "arguments_digest\|argumentsDigest\|args_digest"`): `gateway_authority::arguments_digest` (the possession request and a grant's binding check), `provider_enforcement` (the provider's possession check), `state_machine` and `http/grants.rs` / `http/authz.rs` (a grant's bound digest), `action_evaluator` (the envelope's digest, recorded as evidence), and the SDKs' `a2a.arguments_digest` / `agent.py` (Python's `json.dumps`) and `argumentsDigest` / `agent.ts` (JCS). **That digest has the same cross-language float defect** — Python and TypeScript disagree with the gateway on exponent-form floats — **recorded, not changed here**: fixing it changes what a grant's bound digest means on the wire, so it needs its own row and window. (2) The 1 025th instance is refused **with an answer**, `client_instances_exhausted`, and counted; `client_signatures_replayed` and `client_instances_refused` are on `/stats` (`the_instance_cap_is_answered_and_the_eviction_floor_refuses_at_or_below_it`, seen failing first with the cap mapped to a replay; the floor tested in the same test). (3) **One signature at N providers, stated as a limit:** the signature names the resource before `@` and each provider keeps its own window, so a signed call presented to every provider of a tool runs once at each — binding the provider would need the client to know which one the gateway resolves, which it does not; on the page. (4) An unsigned call for a certificate holder is also counted **at the provider** that runs an `mcp.invoke` or `skill.invoke` (`provider_actions_unsigned`, `an_unsigned_call_for_a_certificate_holder_is_counted_at_the_provider`, seen failing first); the LLM doors **refuse** a signature (`400` / an error event `client_signature_unbound`, `the_llm_doors_refuse_a_client_signature_rather_than_drop_it`, seen failing first: the call went on to `404 no_provider`); §87 now names the doors as built — the KV routes, the raw RPC routes and `ServiceHandle::gateway_rpc_call` count nothing. (5) Both `/a2a` doors with `cs`, the `skill.invoke` binding and the stream's refusal: `both_a2a_doors_carry_a_client_signature_and_the_skill_sees_it`, seen failing first with `None` planted at each door. (6) `_meta.cs`/`cn` are reserved, a client using them otherwise refused `-32602` — in §87. (7) The `cn` window is **memory only** (a capture replays once across a provider restart, inside the freshness window — stated); `client_key_not_current` is split into `client_key_unknown` (retriable while the record travels) and `client_key_superseded` (final); the window is keyed by principal, and an admission drops the principal's keys that are neither the signer nor current, so it holds one key's windows and a racing predecessor's (`a_principals_superseded_key_windows_are_dropped_when_its_successor_signs`, seen failing first); lock-order row 76 updated. **#742's confirm round:** (1) an integer outside ±(2^53 − 1) is refused at both ends — RFC 8785 writes it as the nearest double, so `9007199254740993` and `9007199254740992` digested alike while the tool received the exact integer, and a relay could swap a large id for its neighbour: `door_binding_mcp` / `mcp_binding` / `mcpBinding` and the three signers' `sign_tools_call` refuse it (`UnsafeInteger`, `ValueError`, a thrown `Error`), and the provider's `binding_of` refuses the call `client_signature_unsafe_integer`; any number whose magnitude is 2^53 or more counts, float or not (`1e16`, `6.022e23`), because every double of that magnitude is an integer and JavaScript cannot tell `1e16` from `10000000000000000`; the vector's `unsafe_integer_cases` / `safe_integer_cases` are raw JSON each language parses itself; `an_integer_beyond_2_53_is_refused_at_the_signer_and_at_the_provider` (Rust), `test_an_integer_beyond_2_53_is_refused_by_the_signer`, the jest case — each seen failing first; large ids go as strings (page, §87); (2) the window's wording above corrected; (3) the mandate/grant digest's defect has a tracked home, §9 **O1**. **Not built in this PR:** PR 2's and PR 3's rows above; the refusal of an unsigned call (the refusal release). | this PR |
| I1 (second half, PR 2 of 4) | **The split, restated:** PR 1 (merged, #742) was the client's own signature; this PR is client-held grants and the shared issuer set; **PR 3** is the SDK `tools/call` clients, `cs`/`cn` in both A2A clients and the SDKs' grant-request verbs with a possession-proof vector; **PR 4** is the three-node published-binary exit run. The SDK half moved out of this PR because its possession proof needs the mandate's canonical bytes in Python and TypeScript, with a vector of its own. *"`TrustedExternalIssuers` shared at `ExecutionAuthority`, `ProviderBudget`, `MembershipAuthorities` … the shared handle changes `ExecutionAuthority::new`'s signature (§5); a lock-order row"*: `SharedExternalIssuers` ([`src/knowledge/issuer.rs`](../../src/knowledge/issuer.rs)), a clone the same set; the three take `impl Into<SharedExternalIssuers>`, so a caller passing a `TrustedExternalIssuers` still compiles (the signature changed, the call sites did not); every reader snapshots the set before its own lock — lock-order row 77. *"(the last never entitles a client)"*: no removal verifies under a client key (`verify_signed_by` reads configured keys only, since review item 4 below) — `a_client_key_in_a_shared_set_never_entitles_a_removal`, seen failing first with the full set read. **Client keys reach a holder** by the client-certificate fold: `TrustedExternalIssuers` gained a per-principal current client key (`set_client_key`, replaced only by a newer issuance), and `feed_client_keys` writes each mark into every attached execution authority's set (`client_key_sinks`, registered by `with_execution_authority`) — after every fold and at attach. **A departure stated:** the provider's cohort budget shares the type but is not fed client keys — its authorities are the operator's. *"`grant/` keys: `node:` literal, client principals hex, readers decode by prefix"*: `grant_holder_segment` / `grant_holder_from_segment` ([`src/agent/gateway_authority.rs`](../../src/agent/gateway_authority.rs)); the readers, enumerated (`grep -rn '"grant/\|grant_checkpoint_key\|is_member_agent\|unreadable_grant'`): `grant_checkpoint_key` and the `…/used/{door}` marker in `authz.rs` now write the segment (both wrote the raw holder, which for a client would have split the key); `decide_grant` decodes the path segment, and a client holder needs a certificate on record (`not_a_member` otherwise); `revoke_grant` as below; `pending()`, the stream's `rsplit`, the state machine's `grant_key` and the faults reader see a segment and are unchanged (a node segment is unchanged, a hex one holds no `/`); `is_member_agent` is reached only for a node segment. *"a pre-upgrade `grant/node:…` record read unchanged"*: a node segment is written and read as before — `a_grant_holder_segment_round_trips_and_is_unambiguous`, and every existing grant test passes unchanged. *"`revoke_grant` on a client holder evaluating `tool:{tool}@{provider}` … resolved from the `tools/` scan as `/mcp` does"*: the provider is resolved from `tools/` (`tool_provider`) **when the request is written**, and the issue signs the resource it evaluated into the grant (`bound:resource:`, `Mandate::grant_resource`); the revocation evaluates that, never a live re-scan — a departure from the row's wording, made in review (below). *"A client request door `POST /gateway/grants/request` under `mcp:invoke`"*: `gw_grant_request` ([`src/agent/http/grants.rs`](../../src/agent/http/grants.rs)) — the caller must hold a client certificate on record (`409 not_a_client_holder`), the tool's provider is resolved, the record is the state machine's shape, written on disk or `503 not_durable`; **added beside it**, `GET /gateway/grants/request/{request}` (`mcp:invoke`), the caller's own request and answer, so a client need not read the `grant/` namespace. **Review round 1 (#743, independent):** (1) the revocation re-scanned `tools/`, so a departed provider left the grant standing and a member's `tools/` record could change the resource — it evaluates the signed resource, and refuses an `…/issued` this node did not sign (`a_client_grant_is_revoked_against_its_issued_resource_with_the_provider_gone`, two nodes, the provider gone; seen failing with the re-scan restored: `409 no_provider`); (2) the SDKs' `grant_decide(row.agent, …)` sent the principal, which the doors refused — the doors accept the principal as well as the segment (`grant_holder_from_path`; chosen over a `holder` field in the record because it changes two door functions and no reader, where the field changes both SDKs and the record writer), exercised through the SDKs' percent-encoded URL shape in the end-to-end test (seen failing segment-only: `400`); (3) concurrent feeds could write a superseded key back — a client key carries its issuance and is replaced only by a newer one, decided under the write lock (`a_client_key_proves_possession_only_and_a_superseded_one_never_returns`, the out-of-order feed planted; `a_possession_proof_by_a_superseded_client_key_is_refused` end to end); (4) the cohort budget read client keys, and the question whether a client key should verify a mandate authority's checkpoint is answered **no**: a client key verifies a possession proof and nothing else — `verify_signed_by` reads configured keys only and `GrantVerifier::check`'s possession step alone reads `verify_client`, so the budget, checkpoints, mandates, heads, records and removals are closed by one rule rather than a `configured_only()` per reader (seen failing with `verify_signed_by` reading client keys: a client-signed checkpoint accepted, and the membership test's removal verified); (5) the request door reuses a standing request for the same tool and digest, refuses past `MAX_PENDING_GRANT_REQUESTS_PER_CLIENT` (16) with `429 too_many_pending`, and seals each request into the audit chain under `compliance` (`the_request_door_reuses_a_standing_request_bounds_them_and_withholds_a_classified_rendering`, reuse and bound each planted); (6) a request id names its writer (`{hlc}-{node}`, planted); (7) one record builder for both doors (`grant_request_record`, `count_grant_requested`): the data-class rendering, the 16 KiB cap, the withheld shape, the policy revision and the counter — a client declares `arguments_class` and, having no agent policy, renders no class (planted); (8) the evaluator sees the holder's principal, a client's as a node's — not separately tested, the arguments being the evaluator's input and no shipped rule reading `agent`; (9) a sink is registered only for the authority attached (`a_second_execution_authority_registers_no_client_key_sink`, planted). **Round 2:** the signature check item 1 added read only the current key, so a grant issued before a `rotate_identity` could not be revoked — it reads every key the node has held (current, its identity record's history, its anchored keys), still refusing bytes none of them signed (`a_grant_issued_before_a_rotation_is_revoked_by_its_issuer`; seen failing with the current key only: `409 unreadable_grant`); the per-principal bound of item 5 is **soft**, stated on the constant and the page (the scan and the write are separate, and two gateways meet only by gossip, so a lock would not close it). *Exit:* a grant held by `token:fleet/forecaster` requested, issued at the supervisor's door, read back, presented at `/mcp` with a possession proof signed by the client key, run once, and a second grant revoked before use refused when presented — `a_grant_held_by_a_client_principal_is_requested_issued_presented_and_revoked`, on a node whose authority is its declaration; a principal without a certificate neither asks nor is issued — `a_principal_without_a_client_certificate_neither_asks_for_nor_is_issued_a_grant`. Seen failing first, one build per plant: the client keys not fed (the presented grant was refused), the holder written raw (the request never reached the pending list), the old node-only revocation (`unreadable_grant`), the decision's certificate check removed (`unknown_request` instead of `not_a_member`), the request door's certificate check removed (the request was written), and membership reading the full set (a client-signed removal verified). **Not built in this PR:** PR 3's and PR 4's items above; the refusal of an unsigned call (the refusal release); the mandate digest's cross-language defect (§9 O1) — a client-held grant binds the same digest, so a Python or TypeScript client with an exponent-form float in its arguments is refused until O1 lands. | #743 |
| I1 (second half, PR 3 of 4) | The SDK half of the split PR 2 stated. **Enumerated** (`grep -rn -e '/mcp' -e '/a2a' -e 'tools/call' -e 'tasks/send' -e 'message/send'` over both SDKs and the two companions): the invoking doors are `A2aClient.send` / `stream` in each SDK (`tasks/send`, `tasks/sendSubscribe`, `params._meta`); `get_task` / `cancel` invoke nothing and bind no signature; neither SDK had a `tools/call` client (`eve.ts`'s `tools/call` is a server's); the companions call neither door. *"SDKs: a `tools/call` client (new in both) … carry `cs`/`cn`"*: `McpClient` ([`mycelium-py/src/mycelium/mcp.py`](../../mycelium-py/src/mycelium/mcp.py), [`mycelium-ts/src/mcp.ts`](../../mycelium-ts/src/mcp.ts)) — `call_tool` / `callTool`, `list_tools` / `listTools`; with a `signer` each call carries `params._meta.cs`/`cn` (`mcp_binding`, so an unsafe integer raises before anything is sent); the evaluator's three refusals raise `ActionRefusedError`, any other JSON-RPC error `McpError`. *"and the A2A client carry `cs`/`cn`"*: `A2aClient(…, signer=…)` / `new A2aClient(url, { signer })`, every `send` and `stream` signed over `a2a_binding(skill, message)`. **The grant verbs** (from PR 2's door): `request_grant` / `requestGrant`, `grant_status` / `grantStatus` (the request id one percent-encoded segment — it holds the writer's `:`), and `wait_for_grant` / `waitForGrant`, which raise `GrantNotIssuedError` naming the state. **The possession proof**: `mandate_canonical_bytes` / `mandateCanonicalBytes`, `mandate_digest`, `possession_message` and `ClientSigner.prove_possession` / `provePossession`, refusing a grant another principal holds; `call_tool(…, grant=…)` proves and presents. **The cross-language vector** `tests/fixtures/possession/vector.json` — a grant as the gateway serves it (a non-ASCII issuer in its purpose, four operations including `bound:resource:`) and a proof for one `tools/call` — was written by the Python implementation and is checked by the gateway's own code (`the_possession_vector_is_the_gateways`: canonical bytes, digest, request bytes over the gateway's arguments digest, possession message, both signatures, and `GrantVerifier::check` → `Valid` with the holder's key fed as a client key), by jest and by pytest. Tests: `mycelium-py/tests/test_possession.py` and `mycelium-ts/tests/possession.test.ts`, six each — the vector rebuilt; the proof the vector's and refused for another holder; a `tools/call` signed and its grant presented, each signature verified as the provider would; an unsigned client sends no `_meta`, an unsafe integer and a grant without a signer refused before sending; the grant verbs' bodies and paths; an A2A send and stream signed. Seen failing first, one run per plant, in each SDK: the canonical bytes without the operation count, the `tools/call` unsigned, the possession proof over other arguments, the A2A send unsigned, the wait returning a refusal. **Review round 1 (#744, independent; the reviewer ran both SDKs' clients against a live gateway, and the wire shape held):** (1) TypeScript's possession proof digested the arguments with the JCS form the client signature uses — members by UTF-16 code units — where the gateway's mandate digest is `serde_json`'s, by UTF-8 bytes, so a key outside the BMP beside one in U+E000–U+FFFF was refused; and an `undefined` member was digested though `JSON.stringify` drops it from the body. The proof now binds `mandateArgumentsDigest` (members by UTF-8 bytes, what the body omits omitted); `argumentsDigest` stays JCS for `cs`. Python's `arguments_digest` was checked and already matched: code-point order is UTF-8 byte order, and `json.dumps(ensure_ascii=False)` escapes the short forms and other controls as `\u00xx` lowercase, as `serde_json` does, leaving DEL and U+2028 raw. The vector gained `mandate_digest_cases` — non-BMP beside U+E000–U+FFFF keys, non-ASCII, control characters, nesting — checked by the gateway's own `serde_json::to_string` and `arguments_digest` in Rust, by jest and by pytest. Seen failing first: the proof over the JCS digest, members by UTF-16, `undefined` kept (jest), and members by UTF-16 in Python (pytest; Python needed no fix). (2) The Python counter is taken under a lock (`two_threads_never_sign_with_one_counter`; under the GIL the race does not show, so this test was not seen failing). (3) Both READMEs say how refusals reach the caller and which to retry. (4) **Stated, not changed:** a possession proof that does not verify is `WrongHolder` whether the key or the digest differs — the gateway sees only the proof, so naming the O1 case would need the client's arguments rendered both ways at the verifier. (5) `wait_for_grant` / `waitForGrant` bound each read and pause by the time left (`a wait ends within its timeout even when a read is slow`, seen failing with the read unbounded, in each SDK). (6) `a_signed_call_presenting_a_client_grant_runs_at_mcp`: `cs`/`cn` and a client grant in one `_meta`, as the SDKs send them, run once; a second grant with a signature over other arguments is refused `client_signature_invalid` and does not run (seen failing with a signed call refused at the door). **Found by that test, stated:** the gateway claims a grant's use at its preflight, before the provider checks `cs`, so a call refused for its signature has spent the grant at the gateway. **Review round 2 (#744):** live, `{"！":1,"😀":2}`, escapes and nesting are admitted; a TypeScript call whose arguments held an `undefined` member was refused `client_signature_invalid` (and spent its grant) because the `cs` digest's `canonicalJson` wrote `"gone":undefined` where the body drops it — both TypeScript digests now share one serialiser that sends only what `JSON.stringify` sends (`undefined`, function and symbol members dropped, `null` in an array, `toJSON` honoured), JCS order kept for `cs`; `canonicalJson`'s one caller is `argumentsDigest` (through `mcpBinding`, `a2aBinding` — a string — and the vector tests), none relying on the old form. Jest: the digest of the arguments equals the digest of the round-tripped body for a top-level, a nested and an in-array `undefined` and a `toJSON`, and the client's `cs` verifies over the body's arguments; seen failing first with the old `canonicalJson`. **Added to PR 4's list:** the gateway verifies `cs` before it claims a grant's use — the signature only, by `client_key_standing` and `door_binding_mcp`, leaving `cn` to the provider — with a test that a refused signature leaves the grant unspent. **Not built in this PR:** the SDK clients against a live node (a recording stub and the vector stand in; the live suites run a node with no client certificate or authority); PR 4's three-node exit run; §9 O1 — the mandate digest the proof binds is the gateway's `serde_json` form, so a float in exponent form is refused, stated on the signer and in both READMEs. | #744 |
| I1 (second half, PR 4 of 4) — **I1 closed** | **The door's own `cs` check** (from #744's review). **Enumerated** (`grep -rn "client_sig::at_door" src`): three doors read `cs` — `/mcp` (`http/mcp_bridge.rs`) and the A2A unary send and stream (`a2a.rs`); each ran `at_door` and then `ae_preflight`, which claims a grant's use. Each now runs `client_sig::check_at_door` between the two: the signature over the door's own binding (`door_binding_mcp`, `door_binding_a2a`) and `client_key_standing`, sharing `check`'s code (`check_bound`); `cn` is left to the provider, which checks everything again; an unauthenticated caller is left to the provider. `a_signed_call_presenting_a_client_grant_runs_at_mcp`: a call with a signature over other arguments is refused `client_signature_invalid` at the gateway, and the honest call under the **same** grant then runs — seen failing first with the `/mcp` check removed (the honest call refused: the grant already used at the gateway); `both_a2a_doors_carry_a_client_signature_and_the_skill_sees_it`: a tampered send and a tampered stream refused by name and never reaching the skill — seen failing first with each A2A door's check removed, one build each. **The exit run:** `examples/eve_weather/run_client_grant.mjs`, the release builds, three runs, dated on [`what-is-proven.md`](../operations/what-is-proven.md#client-grant-three-node-fleet); CI's `eve-fleet` job runs it on debug builds. **Closing I1, promise by promise, across #741–#744 and this PR:** *"`mycelium tls issue --client <name>`: an Ed25519 certificate with SAN `mycelium-client://<issuer>/<name>`"* — `issue_client_cert`, `tls_issue_client`; `a_client_identity_is_read_exactly_and_bad_segments_are_refused_at_issue` (#741). *"the key held by the service's process"* — the key file `mycelium tls issue` writes owner-only; the SDKs' `ClientSigner` reads its PEM (#741, #744). *"Both mTLS verifiers refuse the scheme (seen failing first)"* — `a_client_certificate_is_refused_at_the_mesh_both_ways`; the ledger's [mesh row](../operations/what-is-proven.md#client-certificate-refused-at-mesh) against the release binary (#741). *"Revocation of a client key is its re-issue, by supersession … a high-water mark … in memory and in the node-local journal … a certificate at or below the mark is refused for good … its own line in that budget … two certificates in one millisecond tie-break on the greater key"* — the fold's `Mark`; `a_newer_certificate_supersedes_the_older_key_and_an_overwrite_cannot_lower_it`, `a_record_written_by_a_member_supersedes_on_arrival_before_anyone_asks`, `a_supersession_survives_a_restart_under_persistence_with_the_newer_record_gone`, `repeated_identical_publishes_leave_the_journal_bounded` (#741); on the fleet, the older key refused `client_key_superseded` after a newer certificate (this PR's run). The `sys/revocation/` client arm the row offered as the maintainer's alternative was not taken. *"`POST /gateway/identity/client-cert` … under `identity:write` … `compliance`-gated … publishes `sys/client-cert/{principal-hex}/{key-hex}` … the fold judges by the record's signature and the certificate's CA issuance, never by KV LWW time"* — `gw_identity_client_cert`; `the_client_cert_door_is_identity_write_and_publishes_what_it_judged`, `the_client_cert_door_checks_its_issuer_and_audits_the_bearer`, `the_publish_refuses_a_node_certificate_a_foreign_ca_and_a_superseded_key`, `junk_records_sorted_ahead_cannot_hide_a_newer_certificate` (#741, #742). *"`TrustedExternalIssuers` shared at `ExecutionAuthority`, `ProviderBudget`, `MembershipAuthorities` (the last never entitles a client) … a lock-order row"* — `SharedExternalIssuers`, lock-order row 77; narrowed in #743's review: a client key verifies a possession proof and nothing else (`a_client_key_proves_possession_only_and_a_superseded_one_never_returns`, `a_client_key_in_a_shared_set_never_entitles_a_removal`) (#743). *"A `token:` principal with a certificate on record and no `cs`: counted (`gateway_actions_unsigned{kind}`), then refused"* — **counted**: `the_mcp_door_carries_a_client_signature_counts_an_unsigned_one_and_needs_an_issuer`, `an_unsigned_call_for_a_certificate_holder_is_counted_at_the_provider` (#742); **refused: not built** — it waits a release with the counter visible, so an operator sees who would be refused before anyone is; §9 **O3**. *"a key-less principal: D6's window"* — I5's, unchanged. *"A client's call at a gateway without `gateway_identity_issuer` is refused by name at call time"* — `gateway_identity_issuer_unset` at all three doors (#742). *"`cs`/`cn` (D1′): `frame_with_context_at` writes them; `verify` checks `cs` before the cache; the signature vector … checked by Rust, jest and pytest"* — `frame_with_client_signature_at`, `the_provider_checks_the_client_signature_binding_signature_and_key_standing`, `the_client_signature_vector_is_the_same_in_every_language`, `the_canonical_arguments_are_the_same_in_every_language` (#742); the gateway now also checks the signature before its preflight (this PR). *"`grant/` keys: `node:` literal, client principals hex, readers decode by prefix"* — `grant_holder_segment`, `grant_holder_from_segment`, `grant_holder_from_path` (#743, the SDKs' URL shape in #743's review). *"The resource a client-held grant's decisions evaluate against … the provider node of the tool, resolved from the `tools/` scan as `/mcp` does"* — resolved when the request is written, signed into the grant (`bound:resource:`), evaluated at revocation without a live provider — a departure made in #743's review, `a_client_grant_is_revoked_against_its_issued_resource_with_the_provider_gone`. *"A client request door `POST /gateway/grants/request` under `mcp:invoke`"* — `gw_grant_request`, with `GET /gateway/grants/request/{request}` beside it (#743). *"SDKs: a `tools/call` client (new in both) and the A2A client carry `cs`/`cn`; `mycelium-ts` via `node:crypto`, `mycelium-py` via `cryptography`"* — `McpClient`, `A2aClient(signer)`, the grant verbs and the possession proof, `mycelium-py[sign]` (#744). *Exit:* *"a client certificate at the mesh refused by both verifiers; a pre-row-Q node certificate still admitted"* — `a_client_certificate_is_refused_at_the_mesh_both_ways` and the mesh row (#741). *"Y6's weather tool called through `/mcp` under a grant held by the example's `token:fleet/forecaster` on a three-node fleet of published binaries (I0) with `gateway_identity_issuer = "fleet"`, refused without one, surviving a restart"* — this PR's run: the gateway and a member are the `mycelium` binary **built locally in release mode** with the release's `NODE_FEATURES` (not the published artifacts; CI runs debug builds of the same features), the gateway with `[authority]` (I0); refused without a grant, run under one, a grant issued before the gateway's graceful restart run after it. **A departure, stated:** the third node is `eve_fleet_node`, not the binary, because the binary hosts no tool of its own (I0's row says so) and Eve's tool is served by bridging the loader's MCP server; and the restart is the gateway's, graceful. *"a foreign-key `cs` refused"* — `the_provider_checks_the_client_signature_binding_signature_and_key_standing` (#742) and the fleet run (`client_key_unknown`, this PR). *"a replayed `cn` refused and a reordered honest pair admitted; two processes under one certificate not colliding"* — `a_replayed_cn_is_dropped_and_reordered_and_concurrent_honest_calls_are_admitted` (#742), in process; not on the fleet, where a replay of a granted call is refused first by the grant's use marker. *"the cross-language vector green in all three suites"* — the `cs` vector (#742) and the possession vector with its digest cases (#744). *"a superseded client key refused once the newer record is read, still refused after the record is overwritten and, under `[persistence]`, after a restart"* — the #741 tests above; on the fleet only the first of the three, the older key refused once the newer record is read. *"`revoke_grant` on a client holder evaluating `tool:{tool}@{provider}`"* — the two-node revoke test (#743) and the fleet run's revoked grant. *"a pre-upgrade `grant/node:…` record read unchanged"* — `a_grant_holder_segment_round_trips_and_is_unambiguous` and every grant test unchanged (#743). **Not built, stated (the row's own, unchanged):** OIDC (I5); the developer's keystore key (I7); M-of-N (beyond I3, stated there). *"an un-upgraded node's reading of `sys/client-cert/` (shown against the previous binary)"* — **shown** in #745's review round: the exit run with the v2.39.0 `mycelium` (the previous release, built locally from its tag) as the member node passed `CLIENT GRANT OK`, and the old node logged no warning about the records it carried. That shows it carries and relays them; what it does with them is nothing, since it has no fold. **Moved:** the refusal of an unsigned call → §9 O3; the mandate digest across languages → I3 (§9 O1, the maintainer's decision). **Found by the exit run:** §9 O2 — after the gateway's restart its first calls to the provider time out until the provider writes towards it; the run waits for a write each way. **Found by the A2A stream plant:** §9 O4 — a provider's refusal reached `/a2a` as a `completed` task (fixed in the review round below). **Review round 1 (#745, independent):** (1) the gateway's fold of client certificates leads the provider's, so a grant was spent on a provider's `client_key_unknown` — a provider's pre-execution refusal (`client_key_*`, `client_signature_*`, `stale`) now tombstones the gateway's `…/used/{door}` marker and releases its claim (`release_grant_claim_after`; the claim carried on the permit as `grant_claim`); the claim's readers enumerated (`grep -rn "claim_grant_use\|release_grant_use\|/used/" src`): the preflight's claim and R3's release, nothing else; sound against R2 since the marker guards work that may have run and none did, a crash before the tombstone leaving the grant spent; the provider's answer is trusted, stated; `a_grant_the_provider_refused_before_running_is_given_back`, seen failing first with the release doing nothing; the exit run's `sleep(2_000)`s are gone — it retries `client_key_unknown` under the same grant; (2) the door checks `cn.t` on the provider's window (`client_issue_time_fresh`, shared), `stale`; (3) the un-upgraded node shown (above); (4) O2 on the feature page; (5) O2 measured and rewritten (§9); (6) O4 fixed at both A2A doors, the journal recording `failed`; a tool's `-32022` refusal now carries `data.reason` (`a_providers_refusal_reaches_an_mcp_client_as_json_rpc_with_its_reason`); (7) a name holding `@` binds — the claim read up to its last `@` (`a_tool_whose_name_holds_an_at_sign_binds_its_signature`), the signed message's first-`@` cut stated on the page; (8) the exit driver asserts each refusal's reason; (9) CI's `eve-fleet` builds the release's `NODE_FEATURES`; (10) the closure's wording (local release builds; the fleet shows the first supersession refusal only); (11) a gateway with `tls` and no `[tls]` answers `client_signature_unverifiable`, and the door's `unsafe_integer` is tested (`the_door_refuses_a_stale_an_unsafe_and_an_unverifiable_signature_by_name`). Each fix seen failing first, one build per plant. **Confirm round (#745):** (1) **only the node authors a releasable refusal** — the paths by which tool- or skill-authored bytes reach a reply, enumerated: a native tool's answer (`Ok` wrapped in `result`, `Err` answered `-32603`: neither is the node's shape); a bridged MCP server's reply (forwarded verbatim — the hole: a tool that ran and answered `-32022`/`stale` had its grant given back) now rewritten into a tool error (`mcp::as_tool_answer`), `a_bridged_tool_answering_like_a_refusal_after_running_leaves_the_grant_spent`, seen failing first with the reply forwarded verbatim; the SDK serve stream refuses `mcp.invoke` and `skill.invoke` (protected kinds), so no SDK provider answers `/mcp`; skills answer raw output, and the A2A doors give nothing back; an embedder's own `rpc_rx("mcp.invoke")` is the node's code; and the release is taken off the embedder door (`gateway_record_execution`), whose kinds can be any provider's. `pre_execution_refusal` accepts the serve loop's `-32022` with the `caller context refused` message only; (2) the client signature binds the bare resource whole in all three languages — the first-`@` cut removed, the cs vector regenerated with an `at_case`, seen failing first in each suite with the cut restored; (3) the page scopes the release to `/mcp` and says A2A spends the grant; (4) a released grant stays counted against history limits, stated; (5) `provider_refusal` reads the node's two refusal bodies exactly (`only_the_nodes_refusal_bodies_read_as_refusals`, seen failing first with the loose reading); (6) O2's default-fleet window marked inferred. | this PR |
| I3 (PR 1 of 3) — §9 O1 | **The split, stated:** PR 1 (this) is §9 O1, the mandate/grant arguments digest across languages, which the maintainer placed in I3 and which shares no code with the signed decisions; **PR 2** is the signed decision routes (D3, D5) — a body signed by a certificate-holding principal, `not_addressed_here`, `not_the_decider`, `grant:relay` beside `grant:issue`, the journal naming the signer, the SDK verbs signing; **PR 3** is the private Cedar re-pin with a refusal case and I3's closure. **Enumerated** (`git grep -n "arguments_digest\|possession_request\|mandateArgumentsDigest\|mandate_request_bytes"` over `src`, the companions, both SDKs and the examples — §9 O1's reader list, confirmed): `gateway_authority::arguments_digest` (public; the request door in `http/grants.rs`, the agent's `await_grant` in `state_machine.rs`, three examples), the preflight's envelope digest (`http/authz.rs`), the provider's re-assessment (`provider_enforcement.rs`), `ExecutionAuthority::assess`'s binding and possession checks, the faults class (through `arguments_digest`), Python's `a2a.arguments_digest` (`prove_possession`, the Strands example) and TypeScript's `mandateArgumentsDigest` (`provePossession`); the companions compute none. *"the mandate/grant `arguments_digest` moves to RFC 8785 (JCS) in Rust, Python and TypeScript — every reader §9 O1 lists"*: `arguments_digest` is the client signature's `client_arguments_digest` in Rust; Python's `arguments_digest` is `client_arguments_digest` (`canonical_json`); TypeScript's `mandateArgumentsDigest` is `argumentsDigest` — the possession request, a grant's `bound:args:` at the request door and the agent's door, the preflight's evidence digest and both assessments now read it. *"a window for grants already issued … the row chooses and states which"*: **chosen: accept either for one release, and say which matched** — `ExecutionAuthority::assess_arguments` tries the RFC 8785 digest, then the pre-I3 `serde_json` digest (`legacy_arguments_digest`) where it differs, against the grant's binding and the possession proof; a legacy match is counted (`legacy_digest_matches`), the binding marked (`MandateBinding::legacy_digest`) and the evidence's `checked` names it (`LEGACY_DIGEST_CHECKED`); the release after refuses the older form (`deprecations.md` §93) — `a_grant_binds_the_jcs_digest_and_a_pre_i3_grant_is_honoured_for_one_release` (two grants, one per form, on keys the two forms order differently), `a_mandate_on_the_legacy_digest_is_named_on_its_record`; the provider's re-assessment does not count again (`reassess_arguments`). *"the large-integer rule (an integer outside ±(2^53 − 1) refused where the digest is taken)"*: any number of magnitude 2^53 or more, as I1's signature rule reads it, refused where a mandate or grant binds it — `MandateRefusal::UnsafeInteger` (new) at the gateway's and the provider's assessment, `400 unsafe_integer` at the request door (`the_request_door_refuses_an_unsafe_integer_and_accepts_an_exponent_form_float`), `GrantRefused` at the agent's door, the SDK digests raising; **a departure, stated:** a call presenting no mandate is not refused — its evidence records the RFC 8785 digest, as the policy may evaluate it without a binding. *Exit (O1):* *"an exponent-form float (`1e-5`, `1e21`) in a grant's arguments admitted from Python and TypeScript"* — `1e-5` and `1e-7`: the possession vector's `float_grant`, a grant bound to them with the holder's proof, made by the Python implementation and reproduced by jest and pytest, accepted by the gateway's `GrantVerifier`; **`1e21` is refused, not admitted, by decision** (the maintainer accepted the departure, 2026-11-09). The large-integer rule this row adopts counts it: a double of magnitude 2^53 or more is an integer, and JavaScript cannot tell `1e21` from its integer form. So the two halves of the exit cannot both hold, and the rule wins. **How this differs from plain RFC 8785:** RFC 8785 serialises any finite double, `1e21` included, writing it `1e+21`. This digest refuses such a number before serialising, wherever a mandate binds it. It binds only numbers every language reads back to the same value, so a large number travels as a string; *"the cross-language vector carrying such cases in all three suites"* — `digest_cases` (floats in exponent form, a key outside the BMP beside U+FF01, integers to 2^53 − 1), `unsafe_cases` and `float_grant`, checked by `the_possession_vector_is_the_gateways` (Rust), `possession.test.ts` and `test_possession.py`; the old `mandate_digest_cases` kept as `legacy_digest_cases`, reproduced by `legacy_arguments_digest`; *"a grant issued before the change honoured or refused as the window states"* — honoured, counted and named (above); *"an integer outside ±(2^53 − 1) refused by name"* — above. Seen failing first, one build or run per plant: listed in the PR. **Not built in this PR:** PR 2's and PR 3's items; the refusal of the older form, the release after this one (§9 **O5**). **Review round 1 (#750, independent):** (1) **number ties** — Rust's digits came from `{:e}`, which rounds a tie up, where ECMAScript and Python round to even: 1 220 of 299 896 sampled doubles differed (`1658206780088562.2` written `…562.3`), in the client signature's `cs` and the mandate digest alike, since both are `canonical_json`. The digits now come from `ryu` (already in the tree through `serde_json`, Apache-2.0 OR BSL-1.0; `ryu-js` is its fork for the layout, which `es_number` already writes). `tests/fixtures/cs/es_numbers.json` holds 606 doubles as Node writes them: 300 of the mismatches, a random sample and edges. `rfc_8785_writes_every_sampled_double_as_ecmascript_does` checks it in Rust, jest (through `argumentsDigest`) and pytest. A tie case is in both vectors. Seen failing first with `{:e}` restored: 302 of 606 differ, and the vector test fails too; (2) **the counter** — on `/stats` (`legacy_digest_matches`, `provider_legacy_digest_matches`) and `mycelium_legacy_digest_matches_total{point}`, in memory, the evidence `checked` named as the durable record; (6, the double count) — a node with provider enforcement assessed one call at the door and again at the provider into one counter, so it is now one counter per point; (3) **upgrade order** in §93 — verifiers before binders, and what an un-upgraded verifier refuses; (4) **standing requests** — the request door's and the agent's wait's reuse match either form (`recorded_digest_matches`), the wait verifies from the arguments (`reassess_arguments`), and a grant's binding and its proof may each be in either form (both are computed from the call's own arguments). Without that last change, a reused pre-I3 request's grant (bound to the legacy digest) could not be proved by an upgraded client. `a_request_asked_before_i3_is_reused_and_its_grant_runs_counted_on_stats`, `the_agents_wait_reuses_a_request_asked_before_i3`, seen failing first: plants listed in the PR; (5) **evidence without a mandate** — the precision loss and the cross-upgrade digest change stated in §93, the legacy form not recorded; (6) the doors' refusal names (`unsafe_integer` the request door's only) in §93, the feature page and both READMEs, and the X3 test's doc comment moved back above its test; (7) §9 O5. **Review round 2 (#750, at 0b7263e8; all seven confirmed):** (1) the fixture gained 1e21, the doubles below it (1e21·(1−2⁻⁵²) and the next down), 1e-6 (the literal `9.999999999999999e-7` is the same double), the double below it, and 1e-7. Checked in Rust and pytest; jest compares Node with Node; (2) the agent's wait counts a legacy match at its own point (`agent_legacy_digest_matches`, `CountAt::Agent`). A node-held grant goes to its provider directly, and a provider without provider enforcement never assessed it, so a legacy grant could run with every counter and `checked` at zero. Seen failing first with the counter in place and nothing incrementing it (`(0, 1, 0)`); §93 and O5's watch list name it; (3) §93 states the integer/float twin a pre-I3 grant admits. | this PR |
| I3 (PR 2 of 3) — D3, D5 | **Enumerated** (`git grep -n "gw_grant_decide\|gw_grant_revoke\|decide_grant\|revoke_grant\|grant:issue"` over `src`, both SDKs and the docs): the two decision routes (`http/grants.rs`), their scope rows (`required_scope` in `http/authz.rs`), the route-free `decide_grant` and `revoke_grant` (the `grant` fault class, `faults/grant.rs`), the SDK verbs `grant_decide` / `grantDecide` and `grant_revoke` / `grantRevoke`, `rbac.md`'s table and the feature page. *"the decision routes take a body signed by a certificate-holding principal; the gateway verifies it"* — `SignedDecision` over `grant_decision_message` (`src/agent/grant_decision.rs`), verified under the key it carries, that key the decider's **current** client key here (`client_key_standing`). *"checks the signer's `grant:issue`"* — a named token of this gateway's issuer whose principal the decider is (`decider_holds_grant_issue`), else `403 decider_lacks_scope`; the evaluator then decides with the decider as the actor. *"checks the addressed node is itself (`not_addressed_here`)"* — `409 not_addressed_here`. *"and records the signer"* — the evidence record's `subject` is the decider; the grant's `purpose` and the refusal and revocation records name the decider and `relayed_by`. *"the route admits `grant:issue` on the bearer **or** `grant:relay` … one-of-two for these routes"* — `alternative_scope`; the scope granted is the one that admitted the request, and a token holding neither is refused naming both (`or_scope`). *"SDK verbs sign"* — `signer=` / `{ signer }` on the decide and revoke verbs, the node read from `GET /health`; `ClientSigner.sign_grant_decision` / `signGrantDecision`; `tests/fixtures/decision/vector.json` checked in Rust, jest and pytest. *Exit:* *"`not_the_decider` on a foreign signature"* — a key that is not the named decider's, and a body whose terms differ from the signed ones; *"`not_addressed_here` on misdelivery"*; *"a relay with only `grant:relay` reaching the route and succeeding with the signer as actor, refused unsigned"* — `decision_unsigned`; *"a re-targeted body refused"* — `decision_retargeted`; *"the journal names the signer"* — every one in `a_signed_decision_relayed_under_grant_relay_is_the_signers`. **From the upgrade notes:** *"an unsigned decision body counted then refused"* — **counted** (`/stats` `grant_decisions_unsigned`); **refused: not built**, it waits a release with the counter visible (§9 **O6**). *"`grant:relay` inert at an un-upgraded gateway"* — an older gateway refuses the scope at the route; not shown against the previous binary. **Not built, stated (the row's):** M-of-N; an `oidc:` decider; a relay at an un-upgraded gateway. **Also not built:** a decider whose scopes come from OIDC groups or positional tokens; a nonce cache (a replayed decision finds the request answered or the grant revoked). Seen failing first, one build per plant: listed in the PR. **Review round 1 (#754, independent):** (1) **concurrent replays** — sixteen concurrent copies of one decision were each answered `200`, each a separately signed grant with its own evidence record; a decision now takes a claim on its request at this node (a papaya set on `TaskCtx`, no lock, no lock-order row) before it reads the request and holds it until the answer is written, so the rest answer `decision_in_flight` and then `already_answered` / `already_revoked`, signed or not (`concurrent_copies_of_one_decision_are_answered_once`); **the open question** — yes, before the claim a stale concurrent issue could write the first checkpoint after a revocation's second, and the KV keeps the later write; with the claim no route reaches that order, and an issue now refuses to write below a later checkpoint (`an_issue_never_lowers_a_later_checkpoint`); two gateways answering one request at once are not serialised, stated; (2) **the window** — 300 s plus `max_clock_drift_ms` into the past, `max_clock_drift_ms` into the future, stated in §95 and on the page, both edges tested (`a_signed_decision_is_fresh_inside_its_window_and_refused_stale_or_malformed_outside`); (3) **the counter** counts an answered decision only, with `mycelium_gateway_decisions_unsigned_total{decision}`, and O6's watch reads it; (4) **the evidence kept** — the evidence record's new `signed_decision` holds the body, the terms and `relayed_by`, the refusal and revocation records hold the body, and `SignedDecision::verify_signature` re-checks it (`a_signed_refusal_and_replays_one_at_a_time_are_answered_once_and_the_evidence_kept`); (5) `409 gateway_identity_issuer_unset` (`a_signed_decision_at_a_gateway_without_an_identity_issuer_is_refused_by_name`); (6) `21-mandates.md`, the page's route list and the CHANGELOG; (7) tests for `decision_signature_malformed`, `decision_unverifiable` (`a_node_without_an_identity_cannot_verify_a_signed_decision`), sequential replay, a superseded key (`a_decision_signed_with_a_superseded_key_is_not_the_deciders`) and a signed refusal. | this PR |
| I3 (PR 3 of 3) — **I3 closed on evidence, one promise moved** | **Closing I3, promise by promise, across #750, #754 and this PR.** *What:* *"the decision routes take a body signed by a certificate-holding principal; the gateway verifies it"* — `SignedDecision` over `grant_decision_message`, `grant_decision::verify`: the signature under its key, that key the decider's current client key here (`client_key_standing`) (#754). *"checks the signer's `grant:issue`"* — `decider_holds_grant_issue`, `403 decider_lacks_scope` (#754). *"checks the addressed node is itself (`not_addressed_here`)"* — `409 not_addressed_here` (#754). *"and records the signer"* — the evidence record's `subject` and `signed_decision` (the body, the terms, `relayed_by`), the answer records' `signed` and `relayed_by` (#754 and its review). *"the route admits `grant:issue` on the bearer **or** `grant:relay` … one-of-two"* — `authz::alternative_scope` (#754). *"SDK verbs sign"* — `signer=` / `{ signer }` on the decide and revoke verbs, `sign_grant_decision` / `signGrantDecision`, the decision vector in three suites (#754); their docstrings list every refusal the two routes answer, door and policy, `decision_in_flight` and `gateway_identity_issuer_unset` included (this PR and its review). *"O1 … RFC 8785 … a window … the large-integer rule"* — #750 and its two review rounds, row above. *"Depends on: I1"* — closed (#745). *Exit:* *"`not_the_decider` on a foreign signature; `not_addressed_here` on misdelivery; a relay with only `grant:relay` reaching the route and succeeding with the signer as actor, refused unsigned; a re-targeted body refused; the journal names the signer"* — `a_signed_decision_relayed_under_grant_relay_is_the_signers` (#754), with the edges the review added: concurrent copies answered once (`concurrent_copies_of_one_decision_are_answered_once`), the freshness window both ways, a malformed signature, an unverifying node, a superseded decider key, a signed refusal, replays one at a time, the evidence kept and re-verifiable (#754's review). *"the Cedar re-pin with a refusal case"* — **not built: moved to §9 O7.** The private adapter pins the substrate by **release tag** only (its `check-pin.py` refuses `rev`, `branch`, `path` and `[patch]` by name), and no tag carries I3: the newest is v2.39.0, which predates #750. The re-pin waits for the release that carries I3, and cutting that release is the maintainer's. *"for O1, …"* — #750's row. *Not built, stated (the row's):* M-of-N; an `oidc:` decider; a relay at an un-upgraded gateway — argued from v2.39.0's code in #754's review (the route requires the one scope; the old body ignores `signed`), not shown against a binary. *Upgrade notes (§5):* *"an unsigned decision body counted then refused"* — counted once answered (`grant_decisions_unsigned`, `mycelium_gateway_decisions_unsigned_total`); refused: §9 O6. *"`grant:relay` inert at an un-upgraded gateway"* — as above. **This PR, the residuals of #754's confirm round:** (a) the SDK decide and revoke docstrings name `decision_in_flight` and `gateway_identity_issuer_unset`; (b) the issue path's later-checkpoint guard records the refused decision's execution — `None` since #756's review (M1, L5): the guard now stands before the checkpoint is offered or written, so nothing ran — `an_issue_never_lowers_a_later_checkpoint`, tied to that decision's `operation_id`, seen failing first twice (no execution, then `Failed`); (c) the feature page says a re-verifier of `signed` compares the signed `request`, `agent` and `node` with the record it reads, since `verify_signature` checks the signature only. **Moved:** the Cedar re-pin → §9 O7. **Review round 1 (#756, independent):** (M1, L5) the guard moved above `offer_checkpoint`, recording `Execution::None` as the enum defines it and as the provider's refusals after a permit do; (M2) `a_relayed_signed_decision_the_policy_refuses_is_refused_with_the_decider_as_subject` — a decider with `grant:issue` and no rule, relayed, refused by policy and recorded `Decided` with the decider as subject — `Indeterminate`, not `Deny`: a unit's rules are allowances, so an actor no rule names has no authority established, which is never a permit, and the unit format has no prohibiting rule to yield a deny — the substrate half of O7's refusal case, seen failing first with the relay as the actor; (L1) every return after a permit records an execution — `None` where nothing ran or was written (`no_identity`, `unreadable_request`, the checkpoint's serialisation), `Failed` where the checkpoint was already on disk (the grant's serialisation) or the revocation already stood in memory (its checkpoint's serialisation) — `an_issue_the_node_cannot_sign_records_that_nothing_ran`, seen failing first; (L2) the docstrings list every refusal; (L3) the re-verifier compares the decider with the record's actor and passes the record's own decision and terms; (L4) this row's header marker and §6 item 5 name O7. | this PR |
| I5 (PR 1 of 2) — the provider's verifier | **The split, agreed 2026-11-11:** PR 1 (#759) is the provider's verifier and refusals; PR 2 is the gateway's exchange, its settings and start-time refusals, the DPoP proof, doctor's `id.oidc_exchange`, the Keycloak live suite and I5's closure. **Enumerated** (`git grep -n "MAX_ENVELOPE_BYTES\|ContextTooLarge\|frame_with_client_signature_at\|fn verify(\|fn verify_received\|OidcVerifier\|OidcConfig {"` over `src` and `mycelium-core/src`): the envelope and its one producer (`frame_with_client_signature_at`, now through `frame_envelope_at`) and its cap; the provider's `verify` and `verify_received`, every receive boundary's path to them; the gateway's `OidcVerifier` and its cache; `OidcConfig` and its six literals; `validate()`; `start()`. *"the provider validates it against the issuer's JWKS from its own `[oidc]` table"* — `exchanged_token::check`, the keys through `OidcVerifier::keys_now`, set at `start()` when `exchange_audience` is set. *"the verifier is `#[cfg(feature = "compliance")]` … refuses a call carrying `ot` at call time as `not_in_build`"* — `exchanged_token_at`'s other arm, `a_build_without_compliance_refuses_an_exchanged_token`. *"`aud` contains `exchange_audience`; `azp` equals `exchange_client_id` (`ot_wrong_client`)"*, *"`cnf.jkt` is present (`ot_unbound`), and equals the RFC 7638 thumbprint … (`ot_bound_to_another_key`)"*, *"`p` equals `oidc:{iss}/{sub}` (`ot_subject_mismatch`)"*, *"`exp`, `iat` and `nbf` … `ot_lifetime_too_long`"*, *"a token without `jti` is refused (`ot_without_jti`)"* — each case of `each_check_refuses_an_exchanged_token_by_name`. *"admitted once at this provider"* — `OtReplayWindows::admit` in `verify_received`, `an_honest_exchanged_token_is_verified_and_admitted_once`. *"At most 65 536 entries per gateway, and at most 16 384 per principal … refuses … (`ot_principal_window_full`, `ot_window_full`, both counted)"* — `the_exchanged_token_window_is_bounded_per_principal_and_per_gateway`, lock-order row 78. *"An `oidc:` principal's action needs an `ot`"*, with N4's kinds — `needs_exchanged_token`, `an_oidc_action_without_an_exchanged_token_is_refused`, `the_kinds_an_oidc_action_needs_an_exchanged_token_for`. *"Signed with the envelope … `so` … under the domain tag `mycelium:gateway-caller-ot:v1\n`"* — `ot_signed_message`, `sign_ot`, `the_gateways_signature_over_the_token_is_required`. *"The envelope cap stays at `MAX_ENVELOPE_BYTES`"* — `an_envelope_too_large_with_its_exchanged_token_is_refused_by_the_producer`. *"A provider with `exchange_audience` … needs `exchange_client_id` too"* — `validate()`, `the_exchange_settings_are_refused_by_name_when_incomplete`. *"A provider that does not verify behaves as today"* — `a_provider_without_an_exchange_audience_reads_no_exchanged_token`. **Decided and built here:** keys before the first fetch, `ot_keys_unavailable` (`a_token_arriving_before_any_key_is_held_is_refused_retriably`); `ot_wrong_audience`. **Not built in this PR:** everything the split gives PR 2, including the exit's OIDC user's call against Keycloak. Seen failing first, one build per plant: listed in the PR. **#759's review (2026-11-11), fixed here:** M1 the clocks at the receive boundary's one instant (`a_token_is_read_against_the_instant_its_window_prunes_at`; the gateway's bearer `exp` through the seam, `a_bearers_expiry_is_read_at_the_given_instant`); M2 one verifier per node (`a_node_that_is_gateway_and_provider_fetches_its_keys_once`); M3 `OidcConfig: Default` (`an_oidc_literal_with_default_is_the_minimal_table`), `sso.md` and `ROADMAP.md` corrected, §96 restated; L1 a warning at start and `oidc_exchange_needs_tls`; L2 and Q2 one window across gateways, an expiry queue, `ot_provider_window_full` (`the_window_is_one_across_gateways_and_frees_a_departed_ones`); L3 the order restated and pinned, the names corrected (`the_first_failing_check_names_the_refusal`); L4 no panic off a runtime (`a_verify_off_a_runtime_refuses_rather_than_panics`), lock-order row 17; L5 the RFC 8037 vector and the untested paths; Q1 `cap.invoke/` (the maintainer's decision); Q3 `typ` and `oidc_exchange_audience_is_gateway_audience`. **Its confirm round:** N1 the provider-wide ceiling and the cross-gateway denial stated, not scaled; N2 the keys fetched in `start()`, not `preflight()`, so doctor fetches nothing (`preflight_builds_the_verifier_and_fetches_nothing`); N3 the media-type prefix compared in any case, and the order pinned across header, keys, signature and issuer. | #759 |
| I5 (PR 2 of 2) — **I5 closed on evidence** | **The gateway's exchange, and I5 closed promise by promise across #757 (the spike), #759 (the provider) and this PR.** **Enumerated** (`git grep -n "gateway_rpc_call_with_mandate\|ResolvedPrincipal {\|frame_envelope_at\|OidcConfig {\|MATRIX_ROWS"` over `src` and `mycelium-core/src`, and — after #760's review found the second site — `grep -n "resolve_bearer(" src/agent/http`): the one dispatch path and its envelope producer, every `ResolvedPrincipal` literal (ten), the **two** places a bearer resolves to an `oidc:` principal (`gateway_auth` and `a2a_optional_auth`, `http/authz.rs`; `subject_token` set at both since the review's H1 — the PR as opened set it at the first only, so `/a2a` refused every OIDC skill call), `OidcConfig` and its `Default`, `start()`, the guarantee catalogue and doctor's matrix. *What:* *"RFC 8693 exchange at the IdP by the gateway, under its own client credential"* — `OidcExchanger::exchange` (`src/agent/oidc_exchange.rs`), the form checked field by field in `an_oidc_users_call_is_exchanged_at_the_gateway_and_verified_at_the_provider`; *"`exchange_token_endpoint`, `exchange_client_id`, the secret from `exchange_client_secret_env` (default `MYCELIUM_OIDC_EXCHANGE_SECRET`)"* — `OidcConfig`, `OidcExchanger::load`; *"a DPoP proof signed with its Ed25519 node identity key (`alg: EdDSA`)"* — `dpop_proof`, `the_dpop_proof_is_an_eddsa_jws_under_the_node_key`, and the mock IdP binding to the proof's key; *"sender-bound … and verified at the provider"* — #759's `exchanged_token::check`. *"The node key signs a JWS … three shapes"* — #757's note and its confirm rounds (the argument, not code). *"Clients do not change. A gateway-audience token is never forwarded"* — no SDK file changes in this PR; the user's token is the exchange's `subject_token` only. *"The exchanged assertion travels in `ot`, once per call"* — `exchanged_token_for` → `frame_envelope_at`. *"The trigger …"* — restated by the maintainer on 2026-11-11 (#760's review, M1): **exchanges iff `exchange_token_endpoint`, verifies iff `exchange_audience`** — `the_exchange_settings_are_refused_by_name_at_start` (`unchanged`, `verifies_only`, a node without an HTTP port exchanging), `a_node_verifies_without_exchanging_when_no_endpoint_is_set` (the two guarantees apart). **The maintainer's decisions, each recorded on the row (2026-11-11):** the gateway's own client credential, `exchange_audience` read at both ends, the 8 KiB cap (`an_envelope_too_large_with_its_exchanged_token_is_refused_by_the_producer`), sender binding by DPoP (#757), keys at `start()` and `ot_keys_unavailable` (`a_token_arriving_before_any_key_is_held_is_refused_retriably`, `preflight_builds_the_verifier_and_fetches_nothing`), `ot_wrong_audience` for a gateway-audience token, **exchange only for an action** (`only_an_oidc_users_action_is_exchanged_for`), and `cap.invoke/` an action (`the_kinds_an_oidc_action_needs_an_exchanged_token_for`). *"`doctor` reports `id.oidc_exchange`"* — `guarantee.rs`, `MATRIX_ROWS`, the guarantee catalogue regenerated. **Exit:** *"an OIDC user's call verified at the provider"* — against Keycloak 26.8.2 pinned by digest (`sha256:723b1d6e…`), `oidc_exchange_live_an_oidc_users_call_is_verified_at_the_provider` in CI's `oidc-exchange-live` job under `MYCELIUM_OIDC_EXCHANGE_LIVE_REQUIRED`; **run locally on 2026-11-11** (passed: two `/mcp` calls, each exchanged and admitted once at the provider; seen failing first with the exchange switched off — `ot_required`); in process against a mock IdP, `an_oidc_users_call_is_exchanged_at_the_gateway_and_verified_at_the_provider`. *"the same exchanged token presented twice refused, by its `jti`"* — `an_honest_exchanged_token_is_verified_and_admitted_once`, `the_window_is_one_across_gateways_and_frees_a_departed_ones`. *"a token lifted into another node's envelope refused `ot_bound_to_another_key`, and a token without `cnf` refused `ot_unbound`"*, *"a token whose subject is not the envelope's principal refused"*, *"a token whose `azp` is not the gateway's client refused"*, *"a gateway-audience token refused by name"*, *"a member's forged `ot` refused by the JWKS"* — the cases of `each_check_refuses_an_exchanged_token_by_name`, ordered by `the_first_failing_check_names_the_refusal`. *"a provider without `compliance` refusing `ot` as `not_in_build`"* — `a_build_without_compliance_refuses_an_exchanged_token`. *"an oversized envelope refused `caller_context_too_large`"* — above. *"the exchange's settings refused by name at start when unset, and an existing `[oidc]` gateway without `exchange_audience` unchanged"* — `the_exchange_settings_are_refused_by_name_at_start` (endpoint, client, secret unset and empty, the egress denial; a provider-only node and an unchanged gateway start). *"an `oidc:` action without an `ot` refused at a verifying provider"* — `an_oidc_action_without_an_exchanged_token_is_refused`. **Built beyond the row, from this PR:** an exchange that yields no token refuses the call and runs nothing (`oidc_exchange_unreachable`, `oidc_exchange_refused`, `oidc_exchange_too_large`, `oidc_exchange_malformed`, `oidc_exchange_no_subject_token`, `oidc_exchange_no_identity`; `an_exchange_that_yields_no_token_is_refused_by_name`, and the refused case above), JSON-RPC `-32024`, HTTP 502. **#760's review, fixed here:** H1 `/a2a` send and stream exchange (`an_oidc_users_a2a_call_is_exchanged_on_send_and_stream`); M1 above; M2 a grant's use given back on the gateway's own refusals before sending, at `/mcp` and — after its confirm round — at both `/a2a` doors (`a_grant_is_given_back_when_the_gateway_refused_before_sending`, `a2a_a_grant_is_given_back_when_the_gateway_refused_before_sending`; an `oidc:` principal holds no grant today, possession needing a key it lacks, so the A2A test refuses before sending by `provider_without_caller_context`, the same arm); M3 no redirect followed, L1 the answer bounded at 64 KiB and the JWKS and discovery at 1 MiB, L3 one `use_dpop_nonce` challenge answered (`the_exchange_follows_no_redirect_bounds_its_answer_and_answers_one_nonce_challenge`, `a_jwks_past_its_bound_is_a_failed_fetch`); L2 `oidc_exchange_endpoint_insecure`; L3 `htu` without query and fragment, the Basic credential form-urlencoded (`the_dpop_htu_and_the_client_credential_are_encoded_as_the_rfcs_say`); L4 and L5 stated in §97; L6 legacy not demanded, `id.oidc_exchange` not applicable; L7 the live step requires exactly one test passed; L8 stated: **the exit is one node**, the gateway its own provider — the two-node hop is the caller envelope's, tested apart, and a two-node run against Keycloak is not shown. **Not built, stated (the row's list, unchanged):** an IdP without exchange; a decision signed by an assertion; a token bound to its call; the exchanging gateway reusing its own token until `exp` (refused once per provider); the gateway as attacker; the mTLS route; an IdP other than Keycloak, and Entra's `uti`; the provider deriving scopes from the token; and from #759's confirm round, the provider-wide window's cross-gateway denial (rate limits are the bound). Seen failing first, each refusal: listed in the PR. | this PR |
| I2 (PR 1 of 3) — the root set, the subject, the reload path | **The split, stated (this PR; the row defines none):** **PR 1** (this) is what every later phase stands on and needs no record: *no silent root drop*, *a distinct successor subject*, *the reload path* and the roots generation over the two certificate caches. **PR 2** is the succession protocol: `ca-commit.pem`, `tls commit`, the successor-signed record and its gateway door, the phases persisted under `succession/` with act-once, the window floor, the cutover and narrow with their counters, the acceptance record and exit 4's gateway hold, the profile revisions (exit 13), `caGeneration` and `legacy_closed` (R1), the kept anchors with `JournalEntry::Anchor` (R4) and `RaisedWithCert` (M4). **PR 3** is the re-issue: `tls succeed`, `firstIssuedMs` (R2), the inventory route (R3) and the client and consent re-issue. **A finding for PRs 2 and 3 (and I7), not decided here:** the row's engineering choice of a `2.25` UUID OID for `caGeneration` and `firstIssuedMs` (and I7's grade) **cannot be written with rcgen**: `CustomExtension::from_oid_content` takes `&[u64]` arcs in 0.13.2 and in 0.14.10 alike, and a UUID arc is 128 bits. The OID is permanent once a certificate carries it, so the choice goes to the maintainer before PR 2 (options: a registered PEN arc, which fits `u64`; or a hand-built extension, re-signing the TBS). **Enumerated** (rule 1): `grep -rn "verify_member_cert\|fn cert_facts\|cert_cache\|merge_anchors_seen\|anchors_seen\|fleet_server_verifier\|ca_cert_pem\|pem_cert_to_der\|load_ca_cert_only" --include='*.rs' src mycelium-core/src mycelium-*/src` and `grep -rn "ca-cert.pem\|mint_ca\|issue_node_cert\|issue_client_cert\|load_or_generate(" --include='*.rs' src mycelium-*/src`. The readers of the roots and how this PR reaches each: the **mesh accept and dial** configs (`tls_accept`, `writer.rs`, read per connection) — swapped by `activate`, test `a_cert_pem_node_widens_cuts_over_and_narrows_live_through_activate` and, on live agents, `live_cert_pem_nodes_widen_cut_over_and_narrow_without_a_restart`; **`verify_member_cert`**, behind the KV arm (`connection.rs:364`, judges afresh), the revocation fold's `cert_facts` and I1's client-certificate `facts` — the chain check swapped, the two caches tagged with the roots generation, tests `an_old_roots_verdict_cached_across_a_change_of_roots_is_re_judged` (both caches, deterministic: the plant between judging and caching), `judging_concurrently_with_activate_leaves_no_old_roots_verdict` (the fold's cache; it does not catch a client-cache defect, #796's review finding 4) and `a_verdict_tagged_with_the_new_generation_was_reached_by_the_new_verifier`; **a same-CA rotation** (`rotate_identity` → `NodeTls::rotation_after`) — built over the current roots, and `activate` (now serialized by `activate_lock`, lock-order row 81, and returning `Result`) refuses rotation material built over other roots, tests `a_rotation_after_a_change_of_roots_builds_over_the_current_roots` and `rotation_material_built_over_other_roots_is_refused` (#796's review, finding 2; seen failing first with the rotation over the file's root and the check removed: the handshake refused a CA2 peer `verify_member_cert` accepted); **the bulk fetch** (`install_bulk_trust`, `bulk.rs:716`, built once at start) — `fleet_server_verifier()` now delegates, test `the_bulk_fetch_client_built_at_start_follows_a_change_of_roots`; **the node-certificate gateway** (`gateway_server_config`, one resolver over `gateway_key`) — presents the successor certificate, asserted in the TLS-layer test; **the fleet root file at load** (`load_ca_cert_only`, `load_or_create_ca`, `load_existing_ca`) — `ca_cert_pem`, or `auto_cert_dir/ca-cert.pem` beside a pre-issued `cert_pem` (#796's review, finding 1), refused when it holds two, test `a_multi_certificate_ca_cert_pem_is_refused_by_name_and_a_cert_pem_chain_is_not`; **the issuers** (`tls ca`, `tls issue`, `tls issue --client`, a node with its CA key) — the subject written and read, tests `two_minted_cas_have_distinct_subjects_and_a_cross_ca_refusal_reads_unknown_issuer` and `a_default_subject_ca_keeps_its_name_and_an_unreproducible_subject_is_refused`; **not reached by this PR, stated:** `merge_anchors_seen`/`anchors_seen` (kept for the process's life; PR 2's R4), the client marks (PR 2's M4), `bulk.rs`'s start-time check of the gateway certificate against the configured CA file (`fleet_ca_path`; PR 2 reads the persisted roots), doctor's `id.*` descriptors (`guarantee.rs:986`, which names the CA file only; PR 2 adds `id.ca_succession_committed`), `mycelium tls pin` (reads a gateway certificate, no root), the stem (`mycelium-wasm-host`, which starts a node through `load_or_generate` and so takes the refusal, and holds no reload of its own), and the transparency heads (unchanged until roots change in a fleet, PR 2). **Promises:** *"`cert_verifier` and `fleet_server_verifier` become swappable, and `activate` swaps them when the material carries new ones; a same-CA rotation carries none and behaves as today"* — `NodeTls::activate`, `RotationMaterial.roots` (`mycelium-core/src/tls.rs`); test `a_same_ca_rotation_leaves_the_roots_and_their_generation`. *"Rotation material can be built from a pre-issued certificate and key over a set of roots, with no CA key"* — `NodeTls::reroot_material` over the **current** key (refusing no roots, another key, or a certificate its own new roots refuse), `build_rustls_configs` over a slice; test `a_change_of_roots_is_refused_without_roots_for_another_key_or_unverified`. *"A roots generation … `activate` bumps when the material changes the roots. `cert_facts` and I1's client-certificate `cert_cache` tag each verdict with the generation read before the verifier is loaded, and a verdict of an older generation is a miss"* — `verify_member_cert_tagged`, `revocation.rs` `cert_facts_with`, `client_cert.rs` `facts_with`; seen failing first with the generation check removed from the lookup (the old-roots verdict, inserted after a clear, was served). *"`activate` swaps the verifiers before it bumps the roots generation, a `Release` store. A reader loads the generation with `Acquire` before it loads a verifier"* — delivered; the writer's half seen failing first with the bump moved before the swap (the plant read generation 1 and the old verifier), the reader's half by `a_change_of_roots_between_the_readers_two_loads_tags_the_old_generation`, seen failing first with the reader's two loads swapped (#796's review, finding 3). *"Every kept certificate carries the generation … the same applies to … the client marks"*, *"Kept certificates"* and *"Every node re-folded"* — **not built** (PR 2). *Exit 1* — **partly**: widen, cut over and narrow on live agents with a KV write per phase, handshakes each way, the M2 refusals both sides, and the successor certificate on a socket; driven by the test, not the record (PR 2). *Exit 7* — delivered: distinct subjects, the issuer name its CA's, the cross-CA refusal `UnknownIssuer`; seen failing first with `tls ca` minting the default subject (the two CAs shared a name); the comment that claimed SubjectKeyIdentifier chaining is corrected (`signing_ca`). *Exit 11* — delivered at the TLS layer and the bulk client; seen failing first for the bulk client with `fleet_server_verifier()` returning the check of the moment. *Exit 14* — delivered, with its upgrade note (`deprecations.md` §111), on both postures that read the operator's root; seen failing first with the count check removed (the two-root file started) and, for `cert_pem` with `ca_cert_pem` unset, with the refusal keyed on `ca_cert_pem` alone. *Exit 18* — **partly**: the two caches and the ordering; `anchors_seen` and the client marks are PR 2. Exits 2–6, 8–10, 12, 13, 15–17, 19, 20 — **not built** (PRs 2 and 3). **Must-address for PR 2 (from #796's review):** (6) `peer_anchor_keys` (`src/agent/lifecycle.rs:720-726`, `src/agent/helpers.rs:329`) are chain verdicts reached at the handshake with no roots-generation tag — a reader of the roots this PR does not reach; PR 2 tags or re-judges them on a change of roots. An **established session** with an old-root peer outlives a narrow (no verifier runs on it): PR 2 drops such sessions at narrowing or states the bound. (7) `KeyStanding::is_distrusted` reads `anchored = None` as permissive (`mycelium-core/src/removal.rs:155`); removing anchors that takes a node from anchored to unanchored would fail open, so PR 2's anchor removal fails closed (with R1's `legacy_closed`). (8) **A refused rotation has already published its new key** (#796's confirm round, comment 6898378650): `rotation_over` saves the new key to `{auto_cert_dir}/{node}.key` while building the material (`mycelium-core/src/tls.rs:839-841`), and `rotate_identity` publishes the certificate record, the identity history and the sealed record, then sleeps, all before `activate` (`src/agent/mod.rs:2676-2720`). If the roots change in that sleep, `activate` refuses: the node stays on its old key while the fleet anchors a key it does not use and the disk holds it, so a restart switches keys silently; a retry mints a third key, overwrites the second's private half and leaves an anchored key nobody holds, counted against the anchor cap. PR 2 either rebuilds the configs for the **same** new key over the current roots when the refusal fires, or checks the generation before publishing and holds the roots steady across the window — with **one owner** over rotation and change of roots. **The design of PRs 2 and 3, stated as promises (the maintainer's decisions, 2026-11-15):** (a) **The old CA promises its successor**: it signs `ca-commit.pem`, naming the successor; a node assesses it against the old root it trusts, **pins the first commitment it sees, persists it, and refuses and counts a conflicting one**. Narrowing is always each node's own act — no record narrows a node. (b) **`firstIssuedMs` is the successor's own attestation**; each node checks it against its own `anchors_seen`, and PR 2 states what a node with no history does. (c) **The acceptance record is the successor's statement** (it accepts the cost of narrowing without the named gateways), and each provider's own choice to narrow past them; a gateway G can observe when its cancels stop verifying at narrowed providers. (d) **The consent grade stands as I7's H2 decided**: carried from the predecessor certificate as provenance, not re-attested. (e) **The extension identifiers go under a registered IANA Private Enterprise Number arc**, which the maintainer will request; until it is assigned the OID is **one named constant, marked provisional, and no certificate carrying it ships**. This answers the finding above. **In promise terms** (the maintainer's request of 2026-11-15: an agent promises only its own behaviour, the promisee assesses). *This PR:* every step is a node's promise about itself or a CA's about its own issuance. A node changes only **its own** trust (`reroot_material`, `activate`), refuses to present a certificate for a key that is not its own or that its own new roots refuse, and refuses a `ca_cert_pem` it cannot read unambiguously. A CA's certificate promises its name; an issuer now writes that name as the issuer instead of a name the CA never claimed (the default subject). `issue_node_cert_for_key` is the CA's promise that a public key is a node's: the node promises nothing by it. Each reader assesses for itself: a verdict cached under other roots is a miss and is judged again, never inherited, and a certificate it cannot verify is absent (fails closed). Nothing here has one agent assert another's trust or withdraw another's promise. *The rest of the row, for PRs 2 and 3, checked before they are built — four points the maintainer should settle first:* (1) **who promises the succession.** The row does not say who signs `ca-commit.pem`. If today's CA signs it, naming its successor and binding itself to the successor's window, then the successor's record that later retires the old root carries out the old CA's own promise, and each node assesses it against the old root it already trusts. If it is an operator file that no one signs, then the successor (an agent with no authority yet) ends another agent's (the old CA's) standing. That is one agent revoking another's promise, and it fails the test. Binding: the commitment would bind when a node first verifies it under the old root, and the successor's record would bind when a node verifies it against the commitment. A node that cannot assess either (unsigned, signed by another key, stale or replayed, or its window under the floor) stays in its current phase, which fails closed for the new root: the row's exits 6 and 4. (2) **`firstIssuedMs`.** The successor certifies a fact about the **old** CA's past issuance, a key's first rank. That is a promise about another agent's history, and it is trusted only as far as the successor is (R2). The row's detector (`ca_succession_rank_mismatch`) is the promisee's assessment. As written this is a claim, not an imposition, but it should be framed as the successor's own attestation. (3) **The acceptance record** (`--accept-unanchored`). It names gateways that are not party to it, and after it a gateway's cancels (its own `call:` promises) stop verifying at narrowed providers. To pass, it must read as the **successor's own** promise ("I accept the cost of narrowing without G"), with each provider deciding for itself to narrow. Read as a statement of G's standing, it imposes on G's promisees. (4) **The re-issue of client and consent certificates over the public key alone.** This is the CA's own promise about a binding, which is ordinary. For consent, though, the carried grade is a claim about the developer's device presence, which the CA cannot assess. I7's H2 already decided that the CA writes the grade, so this is noted, not re-decided. No part of PR 1 depends on these points. **Mixed versions:** the row's *Not built* stands (every member upgraded before `tls commit`). This PR adds two version facts, both tested: an older node verifies everything this release issues (the issuer name under an existing CA is unchanged); an older **issuer** under a CA minted by this release writes the default issuer name and its certificate chains to no root (asserted in the subject test). | this PR |
| I2 (PR 2a of 4) — standing under changed roots | **The split, stated (PR 1's row named PR 2 as one PR; it is two, so each can be reviewed whole):** **PR 2a** (this) is everything a change of roots does to what a node trusts, driven by `GossipAgent::change_roots` and needing no record: `caGeneration` and `legacy_closed` (R1), the kept anchors with `JournalEntry::Anchor` (R4, #768's M3), `RaisedWithCert` (M4), and the review's must-address items 6, 7 and 8. **PR 2b** is the protocol that decides when a node changes its roots: `ca-commit.pem` and `tls commit` (decision (a)), the successor-signed record and its gateway door with its owner-signed inventory row, the phases under `succession/` with act-once, the window floor, the cutover and narrow with their counters, the acceptance record and exit 4's gateway hold (decision (c)), the profile revisions and `id.ca_succession_committed` (exit 13, rule 5's registry entry). **PR 3** is unchanged (`tls succeed`, `firstIssuedMs`, the inventory, the client and consent re-issue). **Enumerated** (rule 1) — the readers of roots, anchors, standing and client marks, and how this PR reaches each: `grep -rn "\.anchored\|fn trusted_keys\|fn retain_trusted\|fn is_distrusted\|is_distrusted(\|retain_trusted(\|\.trusted_keys(" --include='*.rs' src mycelium-core/src` — every judging reader routes through `trusted_keys`, `retain_trusted` or `is_distrusted` (the KV arm `connection.rs`, the identity-frame check `connection.rs`, `knowledge_keys.rs`, `known_verifying_keys`, `gateway_caller::verifying_keys_for`, consensus `consensus.rs`, `fleet_history.rs`, `GossipAgent::trusted_identity_keys`), which carry R1; the two collectors keep their full sets as decided (`membership_ops.rs`, a removal names every key; `http/grants.rs` `own_keys`) and `history_keys` keeps its rule; `grep -rn "anchors_seen\|merge_anchors_seen\|judge_cert(" src` — only `revocation.rs` (`merge_anchors_seen`, `nodes_with_records`, `own_history`, `adopt_own_revocations`, `own_key_revoked`), all reached; `grep -rn "client_certs.mark(\|\.marks\.pin\|fn current_mark" src` — the readers of a client's standing move to `current_mark` (the replay window's current key `gateway_caller.rs`, the grant doors `http/grants.rs` ×2, `feed_client_keys`, which now withdraws a key whose mark no longer stands); the floor readers stay on `mark()` by design (supersession order in `publish` and `republish_own`, and the two unsigned-call counters `client_sig.rs`, `gateway_caller.rs`); `grep -rn "peer_anchor_keys\|record_anchor" --include='*.rs' src mycelium-core/src` — the writer's harvest is tagged, the map cleared at a change of roots; its readers (`connection.rs` identity chaining, `identity_resync`, the `membership_ops.rs` collector) then see only anchors judged under the current roots; `grep -rn "ca_cert_to_der\|reroot_material\|fn load_or_generate" mycelium-core/src/tls.rs` — every root read passes `root_generation_readable`; the mesh sessions (`connection.rs` `handle_connection`, `writer.rs` `run_peer_writer`). **Promises:** *"Every CA certificate carries a generation. `tls ca` mints generation 0 … A CA certificate without the extension … is generation 0"* — `ca_generation` (`mycelium-core/src/tls.rs`); `tls ca` writes no extension at 0 (the successor's mint, `mint_ca_at`, is PR 2b's `tls commit` primitive); test `a_ca_generation_is_read_and_a_malformed_one_is_never_zero`. *"refuses a root whose `caGeneration` is present but malformed, rather than reading it as 0"* — `root_generation_readable` at `ca_cert_to_der` and `reroot_material`; same test, seen failing first with a malformed value read as 0 (the negative and the twice cases read `Ok(0)`). *"A node refuses a succession record whose successor root is not a higher generation"* — **not built** (PR 2b: the record). *"`legacy_closed` is computed whenever the root set is built, at start and at each `activate`: true when every root … is generation 1 or later"* — `roots_close_legacy`, set in `load_or_generate` and in `activate` (before the verifier swap when closing); test `legacy_closes_only_when_every_root_is_generation_one_or_later`, seen failing first with the flag set only at `activate`: the node started on the successor's root read open. *"In exactly three places"* — `CoreCtx::trusted_keys` (own key kept for itself), `KeyStanding::is_distrusted`, `retain_trusted`'s fast path; tests `with_legacy_closed_a_node_without_standing_has_no_trusted_key` (`removal.rs`; seen failing first with the flag ignored in `is_distrusted`) and `after_narrowing_a_node_without_a_judged_successor_record_has_no_trusted_key` (seen failing first with `legacy_closed` reading false everywhere: the narrowed node did not close). *Exit 15* — **partly**: the narrowed live node, a node started on the successor's files with no `succession/` and without `[persistence]`, the own-key exception, the transient refusal ending when the successor record is judged, the flag clear on a first-succession widened node and set on a later one's (`roots_close_legacy`), and the malformed root refused; the KV write and the handshake are shown through `trusted_keys`, the KV arm's own reader, and PR 1's narrowed handshake refusal — a live signed frame refused is **not built** here (PR 2b's live exit); the record-generation refusal is PR 2b. *Must-address 7, "removing anchors must fail closed"* — a node whose kept anchors are all dropped keeps its empty entry and stands `anchored: Some(∅)` (`refresh_once`); test `removing_every_anchor_of_a_node_fails_closed_with_legacy_open` (two generation-0 roots, legacy open), seen failing first with `anchored: None`: N answered from `peer_keys`. *R4: "An anchor keeps its certificate … removed only when that certificate fails the current roots, never because its record left the store"; "at most two certificates, one per issuer … capped at `MAX_CERTS_PER_NODE` keys"; "a certificate that fails is dropped, a key with none left is dropped … A node's entry stays when it is empty"; "journaled … `JournalEntry::Anchor { node, der }`, on its own budget line … held in memory first and then handed to the journal"* — `KeptAnchor`, `merge_anchors_seen`, `journal_anchor` (`revocation.rs`); test `a_kept_anchor_survives_its_record_hidden_and_an_old_ca_one_is_dropped_at_narrowing` (live and restarted under `[persistence]` on the successor's files), seen failing first with rev 0.9's prune from the store (a kept certificate dropped when no store record offers it): the old-CA certificate was gone as soon as the successor record overwrote its record, before any narrowing. *"The append is awaited before the Narrowed phase is persisted"* — `IdentityLedger::anchors_durable_for` built and tested; its caller is PR 2b's phase. *#768's M3: "Each fold reads the generation when it starts. A fold that finds it moved … merges nothing and runs again"; "Every kept certificate carries the generation it was judged under. A fold re-judges every kept certificate tagged with an older generation"* — `refresh_once`'s `g0`, `merge_anchors_seen`'s check, `rejudge_kept`; test `a_fold_whose_merge_meets_a_change_of_roots_merges_nothing`, seen failing first with the generation check removed from the merge: the old-CA certificate was kept. The ordering half (bump after swap) is PR 1's test. *Exit 18* — delivered for `anchors_seen` and the client marks (PR 1 delivered the two caches). *M4: "`JournalEntry::RaisedWithCert { principal, mark, der }` … in place of `Raised`"; "Old `Raised` entries still decode"; "A mark restored from an old `Raised` entry … kept as today until the first change of roots … then re-established from a verifying record … or reads `Unknown`"; I1: "the mark keeps its certificate, and is re-judged on a change of roots; a mark whose certificate fails the new roots reads `Unknown`, never `Current`"* — `HeldMark`, `mark_stands`, `current_mark` (`client_cert.rs`); test `client_marks_are_re_judged_at_a_change_of_roots`, seen failing first with the mark left un-judged: D stayed `Current`. *Exit 19* — delivered but for the re-issue tool (PR 3): the test re-issues with the `issue_client_cert_for_key` primitive. *Exit 20* — **not built** (PR 3), though a consent mark is judged by the same `mark_stands`. *Must-address 6: "`peer_anchor_keys` … PR 2 tags or re-judges them on a change of roots"; "drops such sessions at narrowing or states the bound"* — the writer tags each handshake with the generation read before its config, `record_anchor` discards an old one, and `change_roots` clears the map; each session re-judges its peer's certificate before its next frame after a change of roots and closes when refused (inbound counted, `sessions_closed_by_roots`); tests `an_anchor_from_a_handshake_judged_under_old_roots_is_not_recorded` (seen failing first with the tag ignored) and `an_established_session_to_an_old_root_peer_is_dropped_at_narrowing` (seen failing first with the writer's re-judgment removed: A's write crossed the old session). **The bound, stated:** an idle session is closed at its next frame, not at the change; until then it carries nothing. *Must-address 8: "one owner over rotation and the change of roots"* — `IdentityLedger::identity_owner` (lock-order row 82), held by `rotate_identity` across its wait and by `change_roots`; test `a_rotation_and_a_change_of_roots_have_one_owner`, seen failing first with `change_roots` not taking it: the rotation's `activate` was refused. The stray key a refused **free** `generate_rotation_after` leaves is outside the owner (no agent path calls it), stated. *Decision (e)* — `CA_GENERATION_OID` = `1.3.6.1.4.1.32473.2.1` (I7 took `32473.7`), `CA_GENERATION_OID_IS_PROVISIONAL`, the feature `provisional-ca-generation` gating mint and read, `scripts/check-release-blockers.sh` checking both constants (self-test 5 cases), and the shipped binary's refusal by name (`scripts/check-shipped-ca-generation-refusal.sh`, CI's Eve job); tests `the_provisional_ca_generation_oid_and_its_encoding_are_pinned`, `a_closed_provisional_gate_reads_no_ca_generation_and_mints_none` (seen failing first with the gate ignored by the reader). *Decision (b), what a node with no history does* — a PR 3 question (`firstIssuedMs`); PR 2a needs only `anchors_seen`, which it builds. **Promise Theory (check 9):** every step is one agent's promise about itself. A node changes only its own trust and its own sessions (`change_roots`, the session re-judgment), keeps the evidence it judged (kept certificates, its own journal), and re-assesses it against roots it chose; it never deletes or rewrites another node's record (a kept certificate stays when the record leaves the store; a dropped one is only this node's verdict). A CA's certificate promises its generation, and the node assesses it (refusing what it cannot read). A client's standing is the CA's promise in a certificate, re-assessed by each reader; withdrawing a key from the external-issuer set is the node's own judgment, not a statement of the client's. Nothing here has one agent promise another's trust. Deprecations §117. **The maintainer's decisions of 2026-11-16 on PR 2a's points, as promises:** (1) **the split is accepted**: PR 2a (#805) and PR 2b as stated. (2) **A node pins a commitment only from the operator-placed `ca-commit.pem`** (2b's design): the operator is the one courier of the old CA's promise. The KV may carry commitments **for detection only**: a node that sees, through the KV, a commitment conflicting with its pinned one refuses it and counts it, which surfaces a stolen-old-key attempt; a KV copy never becomes the source of a pin. (3) **§117's fail-closed change is accepted**: a node whose journaled kept certificate no longer verifies at start trusts nothing for that peer until the peer's current record is judged, never falling back to legacy. (4) **The kept-anchor journal budget of 32 per node life is accepted**; past it an anchor is kept in memory only. A compaction of the anchor journal is a later follow-up row, **not built**. *Superseded by the decision of 2026-11-17: built in PR 2b-1 (next row).* **#805's review, fixed (2026-11-16):** F2 — each kept-anchor append has its own number and result, `change_roots` waits for its own (`anchor_mark`, `anchors_durable_since`; replaced in the confirm round by `kept_certs`, `anchors_durable_for`, N1), a certificate is marked journaled only once durable, and a failed or never-handed append is counted and tried again by the next fold; tests `a_later_anchor_append_finishing_first_does_not_satisfy_the_wait` (seen failing first with the wait counting finished appends) and `one_failed_anchor_append_poisons_no_later_wait_and_is_tried_again` (seen failing first with one failure answering every wait). F3 — a cached verdict carries its certificate's `notAfter` and a kept certificate is re-judged once expired, in-process as at a restart, client marks included; tests `an_expired_kept_anchor_is_dropped_while_the_node_runs` and `an_expired_client_certificate_loses_standing_while_the_node_runs` (each seen failing first with its expiry check removed). F5 — `retain_trusted_with_an_empty_standing_and_legacy_closed_keeps_nothing` (seen failing first with the fast path reverted). F6 — the identity journals pinned in `tests/fixtures/persistence/identity-journal-v1/` (`the_identity_journal_entries_are_pinned`, `the_client_cert_journal_entries_are_pinned`; seen failing first with a variant moved). F7 — `identity_anchors_dropped`, `identity_anchor_journal_refused`, `identity_anchor_append_failed` on `GET /stats`. F10 — `sessions_closed_by_roots` by side and by why; the reconnect burst stated in §117. F1 and F4 stated in §117 (`history_keys` the stated exception); F8 lock-order rows 82 and 77; F9 `change_roots` is `pub(crate)`; F11 assigned in the I2 row. **#805's confirm round, fixed (2026-11-17):** N1 — durability is per certificate: `change_roots` waits until every certificate it keeps is settled (journaled, or known not to be), whichever fold started its append (`kept_certs`, `anchors_durable_for`); test `a_kept_anchor_in_flight_before_the_wait_is_waited_for` (the reviewer's probe; seen failing first with an in-flight append treated as settled). N2 — `a_failed_anchor_append_is_retried_by_a_later_fold` (seen failing first with the merge offering only new certificates). N3 — a failed append backs off (1 s, doubling, at most 64 s; `a_failed_anchor_append_is_retried_only_after_its_backoff`, seen failing first without the backoff), a certificate past the budget is counted once (`a_certificate_past_the_anchor_budget_is_counted_once`, seen failing first counting every offer), the per-append results map is gone (one entry per kept certificate, bounded by the anchors' caps), stated in §117. N4 — the KV golden replay excludes `identity-journal-*` by name (seen failing first: with the `wal.bin` filter a stray directory was skipped silently; now it fails). N5 — stated in §117. **The last item (2026-11-17):** an append task that panics or is dropped settles its certificate as failed (`SettleAppend`'s drop guard; test `a_panicking_anchor_append_settles_as_failed`, seen failing first with the guard's `Drop` removed: the wait never answered); the retry and refusal bookkeeping is pruned when a certificate stops being kept (`a_dropped_anchor_takes_its_retry_bookkeeping_with_it`, seen failing first with the pruning removed). | this PR |
| I2 (PR 2b-1 of 7) — the commitment, the pin, the compaction | **The split, stated (PR 2a's row named PR 2b as one PR; it is four, so each can be reviewed whole — the row's count is now seven: PRs 1, 2a, 2b-1 to 2b-4 and 3):** **PR 2b-1** (this) is what the phases stand on and changes nothing a node trusts: the old CA's commitment (`ca-commit.pem`, `tls commit`; decision (a)), a node's pin of it from the operator's file only and persisted (the decision of 2026-11-16), the KV copies for detection with their owner-signed inventory row, the refusal without `[persistence]` for the commitment (#805's F1), the provisional-OID gate on the new shipped path (decision (e)), and the anchor journal's compaction (the decision of 2026-11-17, with `change_roots` using it). **PR 2b-2:** the successor-signed record assessed against the pinned commitment — **read only from a pin that verified against the node's roots at this start, never from a spent pin, whose signature is not checked (#812's confirm round C4)** — its gateway door and inventory row, act-once, and the Widened phase persisted under `succession/` (exits 3, 6; the record's generation refusal; the first real caller of `change_roots`). **PR 2b-3:** cut over and narrow with their counters (`ca_succession_uncut`, the unreported member), the window floor (`succession_window_too_short`), restart in each phase and the offline node (exits 1's record-driven form, 2, 4's floor, 5), the `fleet_ca_path` check reading the persisted roots, the live refused frame of exit 15, and the phases' refusal without `[persistence]`. **PR 2b-4:** the acceptance record and exit 4's gateway hold (decision (c)), `id.ca_succession_committed` with its registry entry and page, and the profile revisions (exit 13) — **held, by the maintainer's decision of 2026-11-18 (choice 1 in the I2 row), for the PEN registration**; that row also records, for 2b-3, that a `false` answer from `anchors_durable_for` does not persist Narrowed (choice 5), and, for 2b-4, what `committed()` means after narrowing (choice 1). **PR 3** is unchanged. **Enumerated** (rule 1) — every reader of the commitment, the pin and succession state, and of the compaction: `grep -rn "ca_commitment\b\|ca_commitment\.\|CommitmentState\|pin_ca_commitment\|CaCommitment\|CA_COMMIT_\|SUCCESSION_DIR\|ca_commit::" --include='*.rs' src mycelium-core/src mycelium-*/src` — the **commitment** is made in one place (`commit_successor`, `mycelium-core/src/tls.rs`, behind `tls_commit` in `src/main.rs`) and assessed in one (`CaCommitment::verify`), which has three callers: `CaCommitment::sign` (the issuer checks what it made), `pin_ca_commitment` (the operator's file, and the pin read back) and `ca_commit::scan` (a KV copy); the **pin** is written in one place (`pin_ca_commitment`, called only by `ca_commit::at_start` from `lifecycle.rs`'s TLS init — the one path a node, the stem and an embedder start through) and read by `CommitmentState::pinned` / `committed`, whose readers are `ca_commit::publish`, `ca_commit::scan` and `GET /stats` (`http/node.rs`); **nothing else reads it yet** — no reader of roots, standing or phases consults the pin in this PR, which is why it changes no trust; `grep -rn "succession/\|\"succession\"" --include='*.rs' src mycelium-core/src mycelium-*/src` — the directory is named by `SUCCESSION_DIR` alone and holds only the pin files, `pin-{predecessor}.pem`; the other hits are comments (`removal.rs`, `tls.rs`: `legacy_closed` is never read from it, #768's H2, unchanged); `grep -rn "sys/ca-commit\|CA_COMMIT_PREFIX" --include='*.rs' src mycelium-core/src mycelium-*/src` — written by `ca_commit::publish` (and re-asserted by `revocation::republish_own`), read by `ca_commit::scan` (the maintenance tick and the identity watcher's new subscription), listed under `sys/` by the gateway's owned-prefix table (`http/authz.rs`: raw KV routes refuse a write; the value is a public certificate and a signature); `grep -rn "compact_anchor_journal\|\.rewrite(\|Msg::Rewrite\|dead_journaled\|spawn_compaction" --include='*.rs' src mycelium-core/src` — `Journal::rewrite` has one caller (`revocation.rs` `compact`), reached from the budget (`journal_anchor` → `spawn_compaction`) and from `change_roots` (`compact_anchor_journal`); the evidence journal, the client-certificate journal and the rights ledger never call it; `grep -rn "anchors_durable_for\|kept_certs()\|change_roots(" --include='*.rs' src` — `anchors_durable_for(kept_certs())` is asked only by `change_roots`, and `change_roots` still has **no caller outside the tests**. **Promises:** *Decision (a): "The old CA signs `ca-commit.pem`, naming the successor"* — `CaCommitment` (the SHA-256 of the old CA's certificate, the successor's certificate, the old CA's Ed25519 signature over a domain tag and both digests), `commit_successor`; test `a_commitment_is_the_old_cas_signature_over_its_successor_and_every_other_is_refused_by_name` (`mycelium-core/src/tls.rs`), seen failing first with the signature check removed (a successor swapped under the signature verified, and so did the forged commitment) and, in a second build, with the generation check removed (a generation-2 successor verified). *"`tls commit` mints the successor at its predecessor's generation plus one"* (R1) — `commit_successor` → `mint_ca_at(successor, fleet, generation + 1)`, the same fleet id; asserted in that test (`ca_generation` reads 1, the fleet ids equal, the subjects distinct). *"A node refuses … a successor root [that] is not a higher generation"* — **partly**: a commitment whose successor is not exactly the committing CA's generation plus one is refused (`WrongGeneration`, same test); the refusal of a succession **record** is **not built** (PR 2b-2). *A CA commits once (this PR's own promise, from "pins the first commitment it sees … refuses and counts a conflicting one": the issuer does not make a second)* — `commit_successor` refuses an existing `ca-commit.pem` and publishes by hard link; test `tls_commit_commits_once_and_a_second_run_changes_nothing`, seen failing first with the check removed and the file published by a plain write (the second run replaced the commitment). *A commitment document carries no key* — `from_pem`; test `a_malformed_commitment_document_is_refused_and_one_carrying_a_key_too`, seen failing first with the private-key refusal removed. *2026-11-16: "A node pins a commitment only from the operator-placed `ca-commit.pem`"; decision (a): "pins the first commitment it sees, persists it, and refuses and counts a conflicting one"; "The pin is persisted"* — `pin_ca_commitment` (the operator's `{auto_cert_dir}/ca-commit.pem` assessed against the node's roots, then written to `{auto_cert_dir}/succession/pin-{predecessor}.pem` (one file per committing CA, the decision of 2026-11-18): a temporary, fsynced, renamed, the directory fsynced, before the node goes on; the operator's file never written), `ca_commit::at_start` (the refused commitment counted, `ca_commitment_conflict`, and named with both digests; the pin stands and the start goes on); tests `a_node_pins_the_operators_commitment_persists_it_and_refuses_another` (core; seen failing first with the operator's file read as the commitment at every start: the second commitment — one the old CA's key did sign — was the answer) and `a_node_pins_from_the_operators_file_publishes_it_and_keeps_the_pin_across_restarts` (a live node, three starts). **The pin's durability order (bytes, then name, then directory) is read from the code, not witnessed by a trace: not shown.** *A pin this node can no longer assess (this PR's rule, fail closed)* — spent when the node trusts only the successor it named; otherwise the start is refused naming the pin and the operator's way out; test `a_spent_pin_is_kept_and_an_unassessable_one_refuses_the_start_until_that_pin_is_removed`, seen failing first with an unassessable pin read as no commitment. *2026-11-16: "The KV may carry commitments for detection only: a node that sees a commitment conflicting with its pinned one refuses it and counts it. A KV copy never becomes the source of a pin"* — `sys/ca-commit/{node}` (each node republishes what it pinned, under its own key; `ca_commit::publish`, `scan`), `ca_commitment_conflict` and `ca_commitment_unverified` on `GET /stats`; the forged-record test `a_kv_copy_of_a_commitment_is_compared_with_the_pin_and_never_becomes_one` (`src/agent/ca_commit_tests.rs`: a copy another key signed and a non-commitment are read as absent and counted once; a second commitment the CA's key did sign is refused and counted once; the pin is unchanged; a node with no pin reads a valid copy and pins nothing, in memory, on disk and after a restart), seen failing first, one build each, with a verified copy adopted by a node with no pin, with the copy's signature not assessed (the forged copy counted as a conflict), and with the comparison removed (no conflict counted); the inventory row is in `docs/wiki/dev/owner-signed-records.md` (signed by the old CA, the authority the reader trusts; no path binding and no currency, neither relied on; absence fails closed because a copy is never a source of trust). The node's own copy, overwritten by another member, is republished (`a_node_pins_…`, seen failing first with the copy published and not registered as the node's own record). *#805's F1: "`tls commit` and the succession phases refuse to start on a node without `[persistence]`, by name"* — **for the commitment**: a node holding `ca-commit.pem` or a pin and no `[persistence]` refuses to start naming `[persistence]` and the file (`ca_commit::at_start`); test `a_node_holding_a_commitment_without_persistence_refuses_to_start_by_name`, seen failing first with the check removed (the node started and pinned). The phases' refusal is **not built** (PRs 2b-2, 2b-3; they stand behind this one, since a phase needs a pin). **Read as:** `tls commit` runs on the issuer's host, where there is no node and no `[persistence]`; the promise is kept at the node that is given what `tls commit` made. *Decision (e): "Nothing new may ship under a provisional OID; extend the release blocker and the shipped-refusal script for any new shipped path"* — `commit_successor` asks `ca_generation_oid_open()` before it writes anything, and a node reads the successor's generation through `ca_generation`, which refuses the provisional OID by name; test `a_closed_provisional_gate_refuses_tls_commit_and_a_commitment_and_writes_nothing` (seen failing first with `tls commit`'s own check removed: the refusal came from the mint, after the successor's directory was made) and, in the binary as it ships, `tls_commit_is_refused_by_the_binary_as_it_ships_and_writes_nothing` (`src/main.rs`, run by CI's `--bins` line); `scripts/check-release-blockers.sh` now fails, in either mode, a `commit_successor` that does not ask the gate while the constant is `true` (self-test 7 cases; seen failing on a copy of `tls.rs` with the check replaced by `if false`), and `scripts/check-shipped-ca-generation-refusal.sh` runs `tls commit` against the release's binary (refused by name, no successor directory, no `ca-commit.pem`). *2026-11-17: "The cap of 32 applies to the anchors a node currently keeps, not to everything it ever kept"; "write the live set to a new file, fsync it, rename it, fsync the directory"; "Dropped anchors then stop counting, and `anchors_durable_for(kept_certs())` can answer true again on a long-lived node"* — `Journal::rewrite` (`src/agent/journal.rs`: the choice made inside the writer, after every acknowledged append and before any queued one; `<journal>.compact` written and `sync_all`ed, renamed over the journal, the parent directory fsynced, the writer's handle reopened; a failure before the rename changes nothing, one after it poisons the writer), `IdentityLedger::compact_anchor_journal` and the budget's `spawn_compaction` (`revocation.rs`: an `Anchor` record is kept while this node keeps its certificate; `Counted`, `Saturated` and undecodable records are kept as they are; a record leaves the journaled set **before** its frame is left out, so the node may re-append a certificate that is still on disk and never believes one durable that is not), and `change_roots` (compacts when a kept certificate is not journaled, re-folds, asks again); tests `the_anchor_budget_counts_the_anchors_kept_now` and `an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget` (forty rotations of one peer on a live node, a restart reading back the sixteen newest keys), each seen failing first with the budget refusing whenever the journal is full; `a_change_of_roots_compacts_the_anchor_journal_before_it_answers` (the budget's own compaction held off), seen failing first with the compaction removed from `change_roots`; `a_rewrite_keeps_the_chosen_records_and_later_appends_land_in_the_new_file`, seen failing first without the reopen (the later append was acknowledged into the replaced file and no reader returned it); `a_compaction_syncs_the_new_file_renames_it_and_syncs_the_directory` (the order, from the journal's trace), seen failing first with the temporary's `sync_all` removed and, in a second build, with the directory sync removed. *"A node keeping more than 32 anchors at once is still refused by name"* — `journal_anchor` refuses once per certificate when no journaled record is dead; test `a_certificate_past_the_anchor_budget_is_counted_once` (rewritten: the 32 are kept), seen failing first with every full journal treated as compactable (nothing refused). *"Test the crash windows: a crash before the rename, and a crash after it"* — `a_crash_before_the_compactions_rename_leaves_the_journal_as_it_was` (the journal byte for byte, the failure counted, the temporary removed at the next open; seen failing first with the live set written over the journal's own name) and `a_crash_after_the_compactions_rename_leaves_the_compacted_journal_whole` (the compacted journal, whole; the stopped writer refuses the next append; seen failing first with the writer left unpoisoned: the append was acknowledged and lost); `an_open_removes_the_temporary_of_a_compaction_that_stopped_before_its_rename` (seen failing first with the removal taken out of `open`). *A compaction that fails before its rename (this PR's own promise: the node's count of what its journal holds stays true)* — `RewriteOutcome::Unchanged`: the writer goes on, and the records the choice took off the journaled set are put back; tests `a_rewrite_that_fails_before_its_rename_leaves_the_journal_and_its_writer_as_they_were` (seen failing first with a failure before the rename poisoning the writer) and `a_compaction_that_changes_nothing_leaves_the_journaled_set_as_it_was` (seen failing first without the records put back: the count said two while the file held four, and the next compaction removed nothing). **The plants were run in four builds of the library and seven of the core, each test failing on its own assertion; where one plant broke a second test the row names the first (without the reopen, the two budget tests also lost their later appends).** **Stated:** the crashes are stops injected in-process at the two points; a power loss is not simulated (the journal's syncs go through `std::fs`, outside the sim seam, as before). *"Add a golden fixture if the on-disk format gains anything"* — it gains nothing: the same frames in the same encoding (`tests/fixtures/persistence/identity-journal-v1/` and its pin test are unchanged), and `revocations.journal.compact` is a transient name no reader opens. *"Record the decision, dated, in the plan"* — the I2 row, above. *PR 2a's must-address ("PR 2b must decide what its Narrowed phase does with that answer")* — **answered by the compaction for the lifetime budget**; what remains is a node keeping more than the budget **at once**, which the anchors' own caps (16 keys of 2 certificates per peer) leave reachable only through the 65,536 total: what Narrowed does then is PR 2b-3's, **not built**. **Not built, stated:** the successor-signed record, its door and act-once; the phases and the real caller of `change_roots` (still `pub(crate)`, called only by tests) and of `anchors_durable_for`'s answer; the window floor; cutover and narrow with their counters; the acceptance record and exit 4's hold; `fleet_ca_path`; `id.ca_succession_committed`, its registry entry, its page, and the profile revisions (exit 13); a JSON golden for `tls commit` (the binary the golden test runs refuses it). Exits 1–6, 13 and 15's live frame are unchanged by this PR. **Rule 5:** the feature's page is `docs/features/node-identity.md`, updated; its registry entry holds the same ids (this PR adds a CLI verb, an operator file and a KV namespace, none of them one of the gate's seven id sources, so the reviewer is the check). **Sim seam:** `mycelium-core/src/tls.rs` 27 → 40 on main as of #806, whose gate also counts `OsRng` (thirteen sites: the commitment's and the pins' file I/O, and the `OsRng` draw that names `tls commit`'s temporary; before #806 the same code counted 23 → 35) and `src/agent/journal.rs` 5 → 12 in `scripts/sim-seams-baseline.txt`, in the open: the issuer's and the node's commitment I/O sits beside the TLS identity I/O it extends (start-time, before any recording), and the compaction's beside the journal's own `std::fs`; no clock or RNG site is added (`wall_now_ms` for the compaction's backoff). **Locks:** none added — the pin is an `ArcSwapOption`, the counters atomics and papaya, the compaction serialized by the journal's writer; `identity_owner` (row 82) is held by `change_roots` across its compaction, as across its fold. **Wire:** v12, unchanged. **Promise Theory (check 9):** each guarantee, its promiser and whose behaviour it is about. (1) *"This CA is succeeded by that one"* — promised by the **old CA** about **its own** succession, signed with its own key; the successor promises nothing by it and no node is named. Assessed by each node against a root it already trusts; a node that cannot assess it (another signer, a wrong generation, an unreadable successor) refuses it by name and holds no commitment. (2) *"I hold this commitment and will accept no other"* — promised by **each node** about **its own** trust decisions, kept in its own directory; assessed by its operator (`ca_commitment_pinned`, the log line, the refusal at start). The operator is the courier of (1), and the node chooses what to pin: no agent pins on a node's behalf, and nothing in the KV can. (3) *"This is what I pinned"* (`sys/ca-commit/{node}`) — each node's statement about itself, at its own key; a reader treats it as evidence of what the **CA's key** signed, never as an instruction, and its own count of conflicts is its own assessment. A node that republishes its copy after another member overwrote it restores **its own** record; it never deletes or rewrites another node's copy, including a conflicting one, which stays where it is and stays counted. (4) *"A CA commits once"* — the issuer's promise about its own tool's behaviour in its own directory; it cannot bind a holder of a stolen key, which is why the node's pin (2), not this, is what refuses a second commitment. (5) *"An anchor record I no longer need leaves my journal; one I keep is durable before I say so"* — a node about its own journal; assessed by the node itself (`anchors_durable_for`) and its operator (the counters). The compaction removes only records this node wrote about its own trust; it touches no other node's record and no record of a counted revocation. **What no agent here promises:** that the fleet has one commitment (each node holds its own pin; the counters are how a divergence is seen, and seeing it does not repair it — an operator compares the files), or that a pinned successor will be trusted (no phase exists yet). **Nothing here has one agent promise another's behaviour.** Deprecations §120. **#812's review, fixed (2026-11-18; one build per plant, each restored by copying a snapshot back and touching the file):** **F1** — a compaction no longer erases the memory that a peer was anchored. **Enumerated** (rule 1), every fact rebuilt from an `Anchor` record: `grep -n "JournalEntry::Anchor" src/agent/revocation.rs` — read in one place, `open_journal` → `restore_anchor`, which rebuilds (1) the peer's **entry** in `anchors_seen`, (2) the kept certificate with its rank and expiry, unjudged, (3) the journaled set; `grep -n "anchors_seen" src/agent/revocation.rs` — the entry's existence is read by `refresh_once` (`contains_key`: an entry with no anchor trusts nothing, no entry is legacy) and `nodes_with_records` (which nodes are folded at all); the certificates by `rejudge_kept`, `merge_anchors_seen` and `kept_certs`; the journaled set by the budget and `anchors_durable_for`; **and this node's own entry** by `own_history` and `adopt_own_revocations` (the keys it can show it held). A dead record carries nothing of (2) that an in-process node still has (the rank is already recomputed from what remains when a certificate is dropped), and (3) is what is compacted; it can carry (1), so **the first dead record of a peer with no kept certificate on disk is kept** (`compact`, `anchored_on_disk`, `dead_journaled`), and leaves once a kept certificate of the peer is journaled; tests `a_compaction_then_a_restart_leaves_a_fail_closed_peer_fail_closed` (the reviewer's, adopted: control and compacted, a restart, legacy open) and `a_compaction_keeps_the_last_record_of_a_peer_with_nothing_kept`, both seen failing first with every dead record removable. **One fact does change, stated:** after a compaction, a restart no longer shows this node its own dead certificates in the window before its first fold (`own_history` then omits a key whose certificate no longer verifies, unless its sealed record carries it) — which is what a long-running node already reads; no test holds the old window. **F2** — the invariant "never believes one durable that is not" is argued interleaving by interleaving in `compact`'s doc: the choice keeps a record whose append is in flight, and looks, takes the record off the journaled set, **looks again**, and only then leaves the frame out; `dead_journaled` no longer counts an in-flight record; tests `an_append_settling_after_a_compaction_is_on_disk_when_it_is_believed_durable` (the reviewer's sequence with a kept certificate beside it; seen failing first with the in-flight set not consulted: the compaction removed X's frame with D's while X's append went on to settle) and `a_certificate_kept_again_while_the_compaction_decides_keeps_its_record` (a plant between the two looks; seen failing first without the second look). **F3 (a)** — beside a pin the operator's file is assessed before it is named (`OfferedCommitment`): unverifiable → `ca_commitment_unverified`, the start goes on; (revised in C1: only an untrusted CA's commitment lets the start go on) only a second commitment the pinned CA's key signed is a conflict; tests `beside_a_pin_an_unverifiable_operator_file_is_not_a_conflict` (core; the reviewer's) and `an_unsigned_operator_file_beside_a_pin_is_counted_unverified_not_as_a_conflict` (a live node), each seen failing first. *Superseded by C1: replaced by `beside_a_pin_a_file_no_ca_signed_refuses_the_start_and_an_early_one_has_its_own_signal`; an unverifiable file beside a pin now refuses the start.* **F3 (b) — decided 2026-11-18, a pin is per predecessor CA, and built here.** *"once it trusts CA1 … it may pin ONE commitment from CA1, from the operator-placed file only, exactly as the first"* — `pin_ca_commitment` (`mycelium-core/src/tls.rs`): a verifying commitment from a CA the node holds no pin for is pinned; tests `the_successors_own_commitment_is_pinned_beside_a_spent_pin_and_a_second_from_it_is_refused` (core) and `a_node_pins_one_commitment_per_committing_ca_and_keeps_both_across_restarts` (a live node, restarted on the successor's files, then again with two pins), each seen failing first with one pin for the node (CA1's commitment was not pinned). *"A second commitment from the SAME predecessor is still refused and counted"* — `OfferedCommitment::Conflict`; the same two tests and `a_node_pins_the_operators_commitment_persists_it_and_refuses_another`, seen failing first with a second commitment from a pinned CA not refused. *"a CA2 commitment offered while CA1 is not yet trusted is refused by name (unknown predecessor) and pins nothing"* — `a_commitment_from_a_ca_the_node_does_not_trust_yet_is_refused_by_name_and_pins_nothing`, seen failing first with a commitment pinned whenever the node holds no pin for its CA, assessed or not. **The smallest choice made, flagged:** on a node that holds a pin, that refusal is reported (`Unverified(UnknownPredecessor)`, counted `ca_commitment_unverified`, warned by name; as revised in C1: `OfferedCommitment::UntrustedCa`, counted `ca_commitment_file_untrusted_ca`) and the start goes on, as F3 (a) has it for any unassessable file; on a node with no pin it refuses the start, as before. *"the persisted form keyed by the predecessor"* — `succession/pin-{predecessor}.pem` (`ca_commit_pin_file`), one file per committing CA; removing one pin is removing its file; test `a_spent_pin_is_kept_and_an_unassessable_one_refuses_the_start_until_that_pin_is_removed` (one pin removed, the other untouched). **No migration:** the single `commit.pin.pem` of this PR's first commit never shipped. *"the unassessable-pin start refusal applying per pin with the remedy named"* — a pin stands when its committing CA is a trusted root, or its successor is, or its successor committed in another pin that stands (so a node two successions on keeps its first pin); the refusal names the one file and says to remove it, not the directory; same test, seen failing first with an unplaceable pin read as none and, in a second build, without the chain rule (the first pin refused the start after the second succession); `a_pin_under_another_cas_name_and_a_damaged_pin_refuse_the_start_naming_the_file`, seen failing first with the name not compared and, in a second build, with the remedy left out. *"`scan` compares a copy with the pin held for THAT copy's predecessor; a verifiable copy from a predecessor the node holds no pin for is not a conflict"*, *"a forged copy in the KV naming CA1 never pins"* — `ca_commit::scan`; test `a_kv_copy_is_compared_with_the_pin_for_its_own_ca_and_never_pins`, seen failing first, one build each, with a verified copy from a CA the node holds no pin for pinned from the KV, and with a copy compared with every pin instead of its own CA's. **Enumerated** (rule 1), every reader of the pins: `grep -rn "pin_ca_commitment\|ca_commit_pin_file\|CA_COMMIT_PIN_\|held_ca_commitment\|pin_files(" --include='*.rs' src mycelium-core/src mycelium-*/src` — the pin files are written by `pin_ca_commitment` alone and read by it and by `held_ca_commitment` (the `[persistence]` refusal), both called only from `ca_commit::at_start`; `grep -rn "\.pinned()\|pinned_for(\|\.committed()\|ca_commitment\.pins" --include='*.rs' src` — in memory the pins are read by `ca_commit::publish` (one key per pin whose CA is trusted, `sys/ca-commit/{node}/{predecessor}`), `ca_commit::scan`, and `GET /stats` (`ca_commitment_pinned`, `ca_commitment_pins`); `pinned_for` and `committed` have no reader outside the tests yet (the phases are 2b-2's). **Check 9 on it:** a pin is each node's promise about its own acceptance from **one** CA; the successor's commitment is the successor's promise about its own succession, and pinning it is the node's second promise about a second promiser — neither speaks for the other, and the first pin is kept, not replaced. The node pins CA1's commitment only once CA1 is a root **it** trusts: no commitment makes a node trust its signer. Removing a pin is the operator's act on the node they own. No agent promises another's behaviour. **F4** — the scan is bounded (4 KiB per copy before hashing, 1,024 copies per scan in key order, `ca_commitment_scan_skipped` a gauge) and the noted sets are never cleared, so nothing is counted twice; past 1,024 distinct unverified copies or 64 conflicts a further one is not counted; **stated:** a flood past the per-scan bound can keep a genuine copy unread, and the gauge shows it; tests `a_flooded_prefix_is_counted_once_and_never_again` (the reviewer's), `a_scan_reads_a_bounded_number_of_copies_and_reports_the_rest`, `a_value_too_large_to_be_a_commitment_is_skipped_unread`, one plant each (the noted set cleared when full: the count passed its bound; no per-scan bound: nothing reported skipped; no size bound: the oversize value was read and counted). **F5** — `tls commit` syncs the successor's files and directory, the commitment's bytes, then its name, then its directory; an empty or damaged `ca-commit.pem` is refused as an interrupted run with what to do; test `an_empty_commitment_file_is_named_as_an_interrupted_run_not_as_a_commitment` (seen failing first, two plants: the file read as a commitment made; the pin's refusal without its way out). **The sync order is not witnessed by a test** (read from the code, as the pin's). **F6** — the gated-writer check drops comments, requires `if !…ca_generation_oid_open()` ahead of the first mint or write, and matches any visibility; three self-test cases (10 in all), each passed by the script before the change; the script states what it cannot see. **F7** — `PredecessorGeneration` (`an_unreadable_predecessor_generation_is_named_as_the_predecessors`); an `Anchor` this binary would not restore is kept (`a_compaction_keeps_an_anchor_record_this_binary_would_not_restore`); `at_start`'s existence check is `held_ca_commitment`, in `tls.rs`, counted by the gate (the baseline's final count is in the row's *Sim seam* line); the five choices, decided 2026-11-18, are in the I2 row; the inventory row's status is **Outside: no decision** with its sites; the operations page says how a commitment made by mistake is replaced and what stays counted. **#812's confirm round, fixed (2026-11-20; one build per plant):** **C1** — beside a pin, a file the node cannot read as a commitment (malformed, empty, carrying a key) or one a trusted CA did not sign **refuses the start**, as with no pin; only a commitment from a CA the node does not trust (yet) lets the start go on, reported as `OfferedCommitment::UntrustedCa` with its own signal (`ca_commitment_file_untrusted_ca`, apart from the KV's `ca_commitment_unverified`). **The with-pin / no-pin difference is one constant, `EARLY_COMMITMENT_BESIDE_A_PIN_STARTS`, read in one place (`cannot_assess`). Decided by the maintainer on 2026-11-20: it stays as built** — beside a pin an early commitment from a not-yet-trusted CA lets the start go on (counted, read again at the next start); with no pin it refuses the start; the constant stays `true`. **The pin file gaining its committing CA's certificate (C4) stays for PR 2b-2.** Tests `beside_a_pin_an_unverifiable_operator_file_is_not_a_conflict` (core: four refused files, the early one, the conflict; seen failing first with every unassessable file passed over beside a pin, and, in a second build, with a differing file called a conflict unassessed) and `beside_a_pin_a_file_no_ca_signed_refuses_the_start_and_an_early_one_has_its_own_signal` (a live node). **F2's durable claim** — the window-1 test asserts the claim before the removed count, and the reviewer's concurrent run is adopted (`keeping_dropping_and_compacting_at_once_never_believes_what_is_not_on_disk`: 400 rounds, 40 s bound), both seen failing first with the in-flight set not consulted. **C2** — one refusal names every pin that does not stand, and the text says what is true: removing a pin leaves later CAs' pins untouched and makes earlier ones that stood only through it unplaceable; test `removing_a_middle_pin_refuses_the_start_naming_every_pin_that_no_longer_stands` (four successions; seen failing first with the first such pin named alone). **C3** — each scan starts where the last stopped (a cursor, deterministic, no clock or RNG), so every copy is read within `ceil(n / 1,024)` scans; test `a_conflict_behind_a_flood_of_keys_is_counted_within_a_bounded_number_of_scans` (the reviewer's; seen failing first with every scan starting at the first key). **C4** — **stated, not built:** a pin file does not carry its committing CA's certificate, so only an active pin's signature is checked at a start; a spent pin is the node's own record and nothing reads a successor from it (`pinned_for` has no non-test caller). **For PR 2b-2, recorded here as its rule: the phases read a successor only from a pin that verified against the node's roots at this start** (or the pin file gains the committing CA's certificate, with a fixture). The inventory row says so. **C5** — the stale cites and the leftovers of `sys/ca-commit/{node}` and `commit.pin.pem` are fixed (`grep -rn "commit\.pin\.pem" docs src mycelium-core/src CHANGELOG.md` and `grep -rnE "sys/ca-commit/\{node\}([^/]|$)" …` — what remains is this row's history and the dated wiki log of 2026-11-17). **C6** — `tls commit` syncs the successor directory's entry in its parent; after the hard link, a failed directory sync says the commitment is made and nothing is to be removed; the pin is published by hard link, so "the first from this CA" is the file system's; "per CA" is per CA certificate digest, and a CA re-issued under the same key fails closed (stated in §120 and the code). **Not witnessed by a test:** C6's syncs, its error text, and the hard link's exclusivity (no test can make two starts race here). **#812's second confirm round (2026-11-20):** D3 — a differing commitment naming a CA the node pinned from and has moved past is `OfferedCommitment::DiffersFromSpentPin`, said as that and not as "placed early" (`describe`; test `a_second_commitment_naming_a_ca_the_node_moved_past_is_not_described_as_early`, seen failing first with the case reported as an untrusted CA's); the pin's link error tells an existing pin from a file system without hard links, and the operations page states the requirement (the error's two texts are not tested). C6 — the sync order of `tls commit` is now witnessed from the steps it reports (`tls_commit_syncs_the_successor_and_the_commitment_before_it_links_the_name`, seen failing first with the commitment's file sync removed); the failed final sync and the link race stay stated. With the witness, `commit_successor` hands to `commit_successor_observed`, which holds the gate; `scripts/check-release-blockers.sh` lists both, lets a listed writer delegate to another before it writes, and checks each (self-test 12 cases; `make check` failed on the wrapper until it did); *narrowed 2026-11-20 after an independent review of #812 showed that rule passing four planted shapes — a wrapper that delegates and then mints, an ungated delegate or wrapper that names the other only in a string, two writers handing to each other:* only `commit_successor` delegates, only to `commit_successor_observed`, only when it writes nothing itself, and only when every definition of the delegate holds the gate on its own; a name in a comment or a string is neither a call nor a gate; every definition is checked, an attribute on its line or a space before its `(` notwithstanding; a file without `commit_successor` fails while the constant is `true` (self-test 30 cases, the new ones seen passing wrongly first; the script's header says what the tripwire does and does not see). D2 — the scan's bound is for a key set that stands still. D4 — the inventory row lists the thirteen lines. D1 — answered on the PR: the pinned commitment with other signature bytes reads as the pin (the identifying digest leaves the signature out; the same successor, nothing at stake). | this PR |
| I7 (PR 1 of 3) — the consent certificate and its principal | **The split, stated (the row defines none; I1's and I2's precedent):** **PR 1** (this) is what every later phase stands on and needs no person at a device: the consent certificate (its scheme, its key kind, its grade extension and the reader for it), the issue flow over a public key alone, the consent principal's fold, standing and supersession, the door publishing it, and the refusals at the mesh, at `cs` and at possession. **PR 2** is the decision: one P-256 verifier at `grant_decision::verify` and `SignedDecision::verify_signature`, the grade in `grant_decision_message` and the three-language vectors, `gateway_consent_principals` and `decider_holds_grant_issue` (A), `signed_with` on I3's record and on the `ActionEnvelope` (exits 5, 14, 15, the decision half of 11, the rest of 8). **PR 3** is `dev`'s side: the software key on Linux and Windows (P7), the Swift shim and the release's `macos` job building it (P3), the prompt from the record and its `busy` queue, the key off the worktree (exits 2, 3, 4, 6, 9, 10, 12, 13; 2, 4 and 13 a person's runs). **N4 and N7:** N4's identity half needs `dev` to create a key and have it certified, which is PR 3 over this PR's issue flow; N7 needs P1's and P7's grade on the record (PR 2) and P3's shim (PR 3). This PR delivers to both only what they stand on: the certificate, `tls issue --client <name> --consent`, `consent:{issuer}/{name}` and its standing. Neither can be built on this PR alone. **The extension's identifier (the maintainer, 2026-11-15):** the row's `2.25` UUID OID cannot be written with rcgen (`u64` arcs; I2's PR 1 finding); such identifiers go under a registered IANA PEN arc, requested and not held. Until it arrives: one named constant, `CONSENT_GRADE_OID` (`1.3.6.1.4.1.32473.7.1`, under PEN 32473, which RFC 5612 reserves for documentation), marked provisional by `CONSENT_GRADE_OID_IS_PROVISIONAL`; the issuer refuses, and the reader reads none, outside a test build (`cfg(test)` or the test-only feature `provisional-consent-grade`; it was `test-support` until #800's review), so no shipped binary writes or honours a certificate carrying it; the tests use it. **A release carrying I7 was blocked on the registered arc** (until the maintainer's decision of 2026-12-04, row I7's H2: the provisional OID is now a warning, and a release build or published default enabling `provisional-consent-grade` is the blocker), and replacing the constant changes the golden. **Engineering choices, in the open:** `CertIdentity` and `ClientIdentity` are **unchanged** (the row lists them as widened): a consent key is read by a sibling, `ConsentIdentity` (`consent_identity`), so the mesh's and `cs`'s readers stay Ed25519-only and no reader of `key: [u8; 32]` was touched; `issue_client_cert` is unchanged and `issue_consent_cert` is its sibling (the row left the choice to the build); inside the fold a consent key is known by the SHA-256 of its point, so `Mark` and the journal keep their 32-byte form and an older binary decodes the journal unchanged — the record path still names the 130-digit point, as the row pins. **Enumerated** (rule 1): the row's three greps, run at `542df4ae`, and `grep -rn "CLIENT_CERT_PREFIX\|sys/client-cert" --include='*.rs' src mycelium-*/src` and `grep -rn "client_identity\|CLIENT_URI_SCHEME\|cert_identity(" --include='*.rs' src mycelium-*/src` for the readers of the namespace and the identity readers. How this PR reaches each: **the key read** — `consent_identity` beside `cert_identity`/`client_identity`, over `p256_point_from_cert_der` beside `ed25519_key_from_cert_der`, and one shared walk (`tbs_walk`) reading the serial, the SANs and the grade extension (a duplicate grade refused); `client_identity` now refuses a certificate naming the consent scheme. **The fold** (`client_cert::facts`/`judge`/`fold`/`refresh_once`/`republish_own`/`published_mark`) — every certificate read through `named`, which takes either identity; every path parsed by `parse_path_key`, by the principal's kind. **`client_key_standing`** (and `GossipAgent::client_key_standing`) — `Unknown` for a `consent:` principal; **`consent_key_standing`** is new beside it. **`publish`** and the door `gw_identity_client_cert` (`http/compliance.rs`) — publish either; the door's issuer rule reads either identity; it answers `key` as the record path's segment and `grade`. **`feed_client_keys`** — `token:` principals only. **The mesh** — `refuse_if_removed` unchanged (refuses for the key); `refuse_if_client` widened to the consent scheme. **`issue_checked`** — generalised over the public key (`issue_checked_over`), node and client issuance unchanged. **The CLI** (`tls_cli`) — `--consent`, `--public-key`, `--grade`, `tls_issue_consent`, and `mycelium.tls/1`'s `kind: "consent"`. **Not reached by this PR, stated:** `grant_decision::verify`, `SignedDecision`, `decider_holds_grant_issue`, `ae_preflight`'s envelope (PR 2); `client_sig::check_bound`, `check_at_door`, `verify_client`, `set_client_key`, `gateway_authority.rs`'s preflight and `provider_enforcement.rs`'s `reassess_arguments` — unchanged, and a consent key cannot reach them: `check_bound` asks `client_key_standing` (now `Unknown` for `consent:`), and the possession set is fed `token:` principals only; `connection.rs`'s `certificate_record_proves_itself`, `revocation.rs`, `bulk.rs:647` and `guarantee.rs:1008` read `cert_identity`, which is Ed25519-only, so a consent certificate is no node's there; `authz.rs`'s raw-KV refusal already covers the prefix. **Promises:** *"a consent certificate is issued over a P-256 SPKI PEM alone, with its grade … `webpki` verifies the chain … carries the `mycelium-consent://` SAN and the grade extension"*: `issue_consent_cert`, test `a_consent_certificate_is_issued_over_a_p256_spki_alone_and_reads_back_its_principal_and_grade` (each grade; no key file written; `verify_member_cert` over the Ed25519 CA → P-256 leaf; seen failing first with the extension not written). *"the door publishes it. The fold reads it under `consent:{issuer}/{name}`, and `client_key_standing` answers `Current`"*: read as `consent_key_standing` (the row's `client_key_standing` takes an Ed25519 key; the consent sibling takes the point), test `a_consent_certificate_is_published_and_read_under_its_own_principal_at_its_points_path` (the mark cleared and read back from the store; seen failing first with the path parser taking 64 digits only, `Unknown`) and, at the HTTP door, `the_door_publishes_a_consent_certificate_for_its_own_issuer_only` (seen failing first: the door read the issuer through `client_identity` alone and published a foreign issuer's consent certificate). *"refuses a non-P-256 SPKI, raw X9.63, a missing `--grade`, a grade of `service`, and an existing `.cert.pem` without `--force`. Each is refused by name"*: `the_consent_issuer_refuses_a_key_that_is_not_a_p256_spki_by_name` (Ed25519, P-384, compressed, raw hex, raw base64, two blocks, each by its `not_p256`/`not_spki_pem` reason; seen failing first with no header check, P-384 read as a point) and `the_consent_issue_flow_refuses_by_name_and_needs_force_over_an_existing_certificate` (`src/main.rs`: missing `--grade` and `--public-key`, `service`, a near grade, Ed25519, raw X9.63, `--grade` without `--consent`, the `.cert.pem` guard and `--force`; the CLI's refusals are by exit code and a stderr line naming the flag, which the test does not capture — the reasons are the library's, tested above). *"Goldens: the grade extension's OID … and each grade's DER encoding, read back by the new extension reader"*: `the_grade_extensions_oid_and_each_grades_der_are_pinned` (the OID's DER `2b06010401 81fd59 0701` checked against rcgen's bytes; each grade's `UTF8String`; seen failing with the OID's last arc changed). *"the record path's `{key-hex}` for a P-256 key (the 130-digit X9.63 point)"*: the golden in `a_consent_certificate_is_published_and_read_under_its_own_principal_at_its_points_path`. *"A certificate naming both `mycelium-client://` and `mycelium-consent://` counts as neither"*, *"The scheme is bound to the key kind"* and *"No grade, no consent"*: `the_consent_scheme_is_bound_to_a_p256_key_and_a_certificate_without_a_grade_counts_as_neither` (twelve mints, including a grade twice, `service`, a near miss, not an `UTF8String`, trailing bytes; seen failing first with `client_identity` ignoring the consent scheme). **Exit 7** *"each issue order … both keys stay `Current` … the service key still proves possession … the consent key is never fed … re-issuing the service key supersedes the old service key and only it … Seen failing first, with the consent certificate published under the `token:` principal"*: `a_service_key_and_a_consent_key_under_one_name_never_supersede_each_other` (both orders; possession checked by `verify_client` on the fed set — the one reader `GrantVerifier::check`, the preflight and `reassess_arguments` use; those three doors are **not driven separately** here; seen failing with `ConsentIdentity::principal` returning `token:` and, separately, with `feed_client_keys` unfiltered). **Exit 8, the parts this PR reaches:** the mesh, *"refused with the reason 'a mesh certificate must carry an Ed25519 identity key' … an Ed25519 certificate carrying the consent scheme is refused by the widened `refuse_if_client`"*: `a_consent_certificate_is_refused_at_the_mesh_for_its_key_and_for_its_scheme` (the key refusal by `refuse_if_removed` called directly — a P-256 client key cannot be loaded into this tree's rustls configs; the scheme refusal at a real handshake; seen failing with the consent arm removed from `refuse_if_client`); *as a `cs` signer and a possession proof*: `client_key_standing` answers `Unknown` for `consent:` (in the publish test; seen failing with the guard removed) and the possession set is never fed (exit 7's test). *As a provider's caller, a configured issuer, a removal's authority, `ProviderBudget`*: **not built by test** in this PR (no consent key reaches their inputs: each takes Ed25519 keys from sources this PR does not feed; PR 2 adds the tests with the verifier). **Exit 11, the fold's half:** *"a newer consent certificate supersedes the older consent key … including after a restart under `[persistence]`"*: `a_newer_consent_certificate_supersedes_the_older_consent_key_across_a_restart` (the newer record tombstoned; the plant, the journal removed, brings the older back; seen failing with the consent path not parsed at the start-up fold). *"refused at `grant_decision::verify`"*: **not built** (PR 2). *"Mixed versions, shown against the previous binary"*: **not run** — read from the code at v2.40.0 (`client_identity` is Ed25519-only, so its fold ignores a consent certificate and `publish` refuses it `not_a_client_certificate`), stated in `deprecations.md` §112. **No shipped binary writes the provisional OID:** `a_provisional_grade_oid_is_written_only_by_a_test_build` (the rule; seen failing with it returning `true`), and a run of `cargo build --bin mycelium --features tls` (no dev-dependencies, so no `test-support`) at this PR's head, 2026-11-16: `tls ca`, then `tls issue --client richard --consent --public-key pub.pem --grade tty` over an `openssl`-made P-256 SPKI, answered *"TLS: consent certificates are not issued by this build: the grade extension's OID is provisional until the registered IANA Private Enterprise Number arc arrives (identity-and-lifecycle I7)"*, exit 2, no `--out` directory created. **The grade's meaning (H2, P1, P5, B)** is stated on `ConsentGrade`'s doc and the feature page, not tested: nothing reads it yet. **Lock-order:** no new lock (the fold is papaya and atomics). **Owner-signed rule:** `sys/client-cert/` records are judged by the certificate they hold (the fleet CA's signature, the path's principal and key, the issuance bound), as I1's are; a consent record is the same. **Sim seams:** no new site (`tls_issue_consent` reads the key through `read_cert_file`; the issuer writes through `write_public`). **Not built (this PR):** exits 2–6, 9, 10, 12–15, the decision half of 11, the rest of 8 (PRs 2 and 3). **#800's review (2026-11-16), fixed here, each with a test seen failing first:** **1** (Medium) the provisional OID could be honoured by a shipped node and nothing blocked a release — (a) the reader is gated like the issuer: `consent_identity` is `None` where `consent_grade_oid_open()` is false, the fold counts such a record (`ClientCertLedger::provisional_grade`) and the door refuses it `422 consent_grade_oid_provisional`; tests `a_closed_provisional_gate_reads_no_consent_certificate_and_issues_none` (core; seen failing with `consent_identity` ungated) and `with_the_provisional_gate_closed_the_door_refuses_and_the_fold_counts_a_consent_certificate` (seen failing the same way); the gate is closed per thread by `with_provisional_consent_grade_closed`, present only in a build that has it open; (b) `scripts/check-release-blockers.sh`: `--release` fails while `CONSENT_GRADE_OID_IS_PROVISIONAL` is `true` (until 2026-12-04; since then a warning, and `--release` fails on a release build that enables `provisional-consent-grade`); the release workflow's `version` job runs it on a tag push (a dry run warns), `make check` and CI run it and its `--self-test` (four planted cases; seen failing with the `true` arm never blocking); `RELEASING.md` § 2 states it. **2** the gate is no longer `test-support`: `cfg(test)` or the dedicated, non-default features `mycelium-core/provisional-consent-grade` and `mycelium/provisional-consent-grade`, enabled only by CI's lib, compliance, `--test '*'` and `--bins` lines and one clippy line. `cargo tree -i mycelium-core -e features,…` counts the feature 0 times for `-p mycelium --features cli,tls,compliance,a2a,llm,metrics` (the release's NODE_FEATURES), for `-p mycelium` with dev-dependencies (examples and their Docker images; `test-support` 1, the control), for `-p mycelium-wasm-host --all-features` and for `--workspace` with dev-dependencies, and 5 times with the feature asked for (the control); no file under `docker/`, `examples/` or `release.yml` names it. The shipped refusal is now a CI step, `scripts/check-shipped-consent-refusal.sh` in the Eve fleet job, over the NODE_FEATURES binary; run locally at this fix's head (`cargo build --bin mycelium --features cli,tls,compliance,a2a,llm,metrics`): *"refused by name, exit 2, nothing written: … TLS: consent certificates are not issued by this build: the grade extension's OID is provisional until the registered IANA Private Enterprise Number arc arrives (identity-and-lifecycle I7)"*. **3** `tls issue --node … --consent` (and `--consent` without `--client`) is refused before anything is written: `consent_flags_are_refused_outside_client_before_anything_is_written` (seen failing: exit 0, a node key written). **4** a point must lie on P-256, at issue and at read (RustCrypto `p256` 0.14, arithmetic only, `PublicKey::from_sec1_bytes`; 15 new lockfile entries under `tls`, its elliptic-curve stack; 0.13 was refused by CI's `cargo audit`, RUSTSEC-2026-0387 in crypto-bigint 0.5, and 0.14 audits clean): `a_point_off_the_curve_is_refused_at_issue_and_at_read` (`04 ‖ 0^64`, `y` off by one; seen failing with the `04` prefix check only). **5** the `sys/client-cert/` row of `owner-signed-records.md` names the consent path; `forged_consent_records_at_the_wrong_path_or_principal_are_uncounted` pins the reviewer's probe (seen failing with `parse_path_key` accepting upper-case hex). **6** the grade is worded as the operator's statement at the CLI (usage, refusals, success line) and answered beside `grade_source: "operator"` by the door, its audit record and `mycelium.tls/1` (additive); `ConsentGrade::Recording`'s doc reworded. **7** `publish_client_cert`'s doc and `Published.key`'s say that for consent `key` is the SHA-256 of the point; §112 states it, the new refusal and the downgrade note; `tls_issue_consent_as_json_matches_its_golden_and_names_no_key` (`tests/cli_json.rs`, golden `tests/fixtures/cli/tls-issue-consent.json`; seen failing with the golden expecting `grade_source` before the binary printed it). | — |
| I7 (PR 2 of 3) — the grade in signed decisions | **Scope** (the split PR 1 stated): one P-256 verifier at `grant_decision::verify` and `SignedDecision::verify_signature`, the grade in the signed message and the three-language vectors, `gateway_consent_principals` and `decider_holds_grant_issue` (A), `signed_with` on I3's record and on the `ActionEnvelope` (exits 5, 14, 15, the decision half of 11, the rest of 8). **Everything stays behind the provisional gate:** a build that reads no consent certificate verifies no consent signature (`verify_consent_p256` is `false` there — the tree holds no ungated P-256 verification), refuses a consent decider's decision `422 consent_grade_oid_provisional` before it reads a key, and refuses to start with the table. **Enumerated** (rule 1), at this PR's head. *Every reader of a decision's signer*: `grep -rn "signed\.k\b\|DeciderKey::\|signed\.decider\|verify_signature(" --include='*.rs' src \| grep -v _tests.rs` — `grant_decision.rs` (`DeciderKey::decode`, `verify`, `SignedDecision::verify_signature`, `message`) and `http/grants.rs` (`decision_actor`: `decider_holds_grant_issue(&signed.decider)` and the actor it builds); nothing else decodes `k`. *Every door a decision enters*: `grep -rn "decision_actor(\|gd::verify\|decide_grant(\|revoke_grant(\|ENFORCEMENT_POINT_GRANT_ISSUE" --include='*.rs' src \| grep -v _tests.rs` — `gw_grant_decide` and `gw_grant_revoke` (both through `decision_actor`, the one caller of `gd::verify`); `decide_grant` / `revoke_grant` are also called by `faults/grant.rs` with no signed body (unsigned, `relayed = None`, so no `signed_with`); `ae_preflight` at `gateway:grants/issue` is reached from those two functions only, and `authz.rs` reads `signed_with` from `params` at that enforcement point alone. *The key sets a consent key must not reach*: the row's second grep, re-run — `client_sig::check_bound` (asks `client_key_standing`, `Unknown` for `consent:`), `verify_client` / `set_client_key` / `feed_client_keys` (`token:` only), `verify_signed_by`, `MembershipAuthorities::verify`, `ProviderBudget::offer`: each still takes a 32-byte Ed25519 key, and this PR widens none. **Engineering choices, in the open:** (1) `grant_decision_message` is **unchanged** and is the no-grade form; `grant_decision_message_graded` is its sibling (the row says the function "appends it"; a sibling keeps every caller compiling) — likewise `sign_grant_decision_graded`. (2) The body field is `signed.grade`; `SignedDecision` refuses unknown fields, so an older node refuses a body carrying it and the SDKs name none unless asked. (3) A consent signature is **ASN.1 DER** (`ring`'s `ECDSA_P256_SHA256_ASN1`, the spike's row 5; CryptoKit's `derRepresentation`), `k` the 65-byte point; ECDSA is malleable in `s`, and nothing keys on a decision's signature bytes. (4) The grade compared is that of **the certificate at the principal's mark** (`client_cert::consent_key_grade`), not of whatever verified certificate sits at the key's path: one key can hold two certificates with different grades at one path (a re-issue over the same public key), and a member can write the older back. (5) A consent decider needs the table **in every build**, including one without `compliance` where every service decider holds `grant:issue` — the stricter reading of A. (6) `start()` refuses a non-empty table in a build that reads no consent certificate (v2.18.1's class). (7) `signed_with` is `{key, grade, grade_source}` and the certificate the grade was read from; `grade_source` is `operator` for a consent grade (#800's wording) and `certificate_scheme` for `service`. (8) A rule's `signed_with` is a set; an envelope with none (an unsigned decision) is not a member, so the rule does not apply — the decision is then *not established*, as for any uncovered action. (9) The unit file gains `signed_with` on `[[rule]]`, so a `mycelium` binary under `[authority]` can state it. **Promises.** *"One P-256 verifier at `grant_decision::verify` (and `SignedDecision::verify_signature`). The key is decoded by its kind and verified with `ring`"*: `DeciderKey`, `mycelium_core::tls::verify_consent_p256`; tests `the_p256_verifier_verifies_a_consent_signature_and_nothing_with_the_gate_closed` (core; another message, another key, a truncated signature, no point; seen failing with the gate check removed) and `a_consent_decision_is_verified_and_recorded_with_the_grade_its_certificate_carries` (a relayed consent issue and revocation at the HTTP door; the body re-verifies from the evidence record alone). *"`grant_decision::verify` names the consent principal as the decider. I3's decision record and its evidence name it as the actor … with `signed_with` beside it"* and *"The gateway records the certificate's grade beside the decider"*: the same test — the evidence record's subject is `consent:fleet/richard`, its `signed_decision.signed_with` is `{p256, tty, operator}`, the revocation record carries the same (seen failing with `Relayed::mark` not writing it: `REVOCATION RECORD … Null`; and with the route recording `service` for every decision it verified: `SIGNED_WITH … "grade": "service"`). **Exit 5.** *"A body whose grade differs from its certificate's is refused: each grade against each other grade"*: `a_decision_names_the_grade_its_certificate_carries_and_a_relay_cannot_alter_it` — three principals, one per grade, each body grade and `service` against each (`decision_grade_mismatch`); seen failing with the comparison removed (ten lines, e.g. *certified tty, named os_presence(macos, unbound): Ok(…)*). *"A relay altering the grade breaks the signature"*: the same test (signed naming one grade, the field rewritten to the certificate's: `not_the_decider`) and the vectors' altered-grade loop; seen failing with the message written without the grade (`ALTERED: … Ok`). *"A consent decider's body with no grade is refused, by name, before the signature is checked"*: `decision_grade_missing`, same test. *"An empty grade, a length of 0, is refused"*: `decision_grade_empty`. *"A `token:` decider's body claiming any grade but `service` is refused, and one naming no grade is recorded `service` (a pre-I7 vector verifies unchanged)"*: the same test (each consent grade from the treasurer: `decision_grade_mismatch`; no grade and `service`: `SignedWith::service()`), and `the_decision_vector_is_the_same_in_every_language`, unchanged, over the unchanged first five cases of the fixture. *"A `sim` build records `recording`, and a non-`sim` build refuses it"*: the rule `recording_grade_accepted_when` and the matrix's `recording` line, asserted by `cfg!(feature = "sim")`; seen failing in this (non-`sim`) build with the rule returning `true`. **The `sim` arm is not run:** no `--features sim` lib line ran here. *"An Ed25519 service key presented as a consent key is refused … as a consent decider … under a consent principal"*: the same test — one person's current service key signing as `consent:fleet/dana`, refused `not_the_decider` *never a consent key*; seen failing with the kind check removed, **on the detail only**: PR 1's `client_key_standing` (`Unknown` for `consent:`) still refused it, so two checks stand. The certificate half (a `mycelium-consent://` certificate over Ed25519 never counts) is PR 1's test. *"`tests/fixtures/decision/vector.json` pins both forms, with a grade and without, in all three languages"*: the fixture's `graded` section, generated once (ring, 2026-11-17) and pinned beside the unchanged ungraded cases — three `service` cases (Ed25519, reproduced exactly) and three consent cases, one per grade (ECDSA is randomised, so each language recomputes the message and verifies the pinned signature, and checks it fails under every other grade and none); read from the one file by `the_graded_decision_vector_is_the_same_in_every_language` (Rust), `test_the_graded_decision_vector_is_the_same_in_every_language` (pytest) and *the graded decision vector is the same in every language* (jest). Each seen failing with its language's message written without the grade. **Exit 14.** *"A `consent:` decider with `grant:issue` in `gateway_consent_principals` decides, while the same person's `token:` principal, holding no `grant:issue`, is refused `decider_lacks_scope`. The reverse holds too … Removing either entry revokes that principal alone"*: `a_consent_principal_decides_by_its_own_table_and_never_by_a_named_tokens` — four configurations (the table or not, the token's scope or not), each principal admitted exactly when its own table grants it; seen failing with the consent decider also matched against the named tokens (*consent table false, token true: the CONSENT decider answered 200*). *"`validate()` refuses a consent entry with any scope but `grant:issue`"*: `a_consent_principal_holds_grant_issue_or_nothing` (core; `*`, a family wildcard, `grant:relay`, others, a blank and a repeated name, a `token` key; seen failing with the scope check removed). *"A policy keyed on `token:{issuer}/{name}` does not admit the `consent:` decider: the upgrade note, shown"*: `a_rule_for_the_service_principal_does_not_admit_the_consent_principal` (refused by the evaluator, the consent principal the record's subject; admitted once its own rule exists; seen failing with a `token:` rule matching the `consent:` actor of the same name). **Exit 15.** *"A policy accepting only `os_presence(macos, unbound)` for an action refuses the same decision signed at `tty` and at `service`, and admits it at `os_presence(macos, unbound)`. The evidence record names the grade it decided with"*: `a_policy_accepting_one_grade_refuses_the_same_decision_at_any_other` (a unit file's `signed_with`, at the HTTP door; each record's `signed_with.grade`; the permit's `checked` holds `signed_with grade=… key=p256 source=operator`), `a_rule_accepts_a_set_of_grades_and_never_an_unsigned_decision` (the evaluator) and `a_rule_naming_the_grades_it_accepts` (the unit file; an unknown grade refused by name); seen failing with `matches` not reading the clause, and with the unknown-grade refusal removed. **Exit 11, the decision half.** *"A newer consent certificate supersedes the older consent key, which is then refused at `grant_decision::verify`, including after a restart under `[persistence]`"*: `a_superseded_consent_key_decides_nothing_before_or_after_a_restart` (K1 refused *held before a newer certificate* before and after the restart; K2, its record tombstoned, refused after the restart — its grade unread, counted — and deciding again once republished). **Two checks hold this**, the key's standing and the mark's certificate: seen failing only with both removed (K1 admitted); with the mark check alone removed this test still passed — the forged-record test below is the one that check fails — stated. *"Mixed versions, shown against the previous binary"*: **not run**, as in PR 1. **Exit 8, the rest.** *"refused or ignored as a `cs` signer, as a possession proof, as a provider's caller, as a configured issuer, as a removal's authority, and by `ProviderBudget`"*: `a_consent_key_is_refused_or_ignored_wherever_an_ed25519_key_is_read` — `client_sig::check` (the door's and the provider's caller check) with the point and with the fold's 32-byte id; `verify_client`; `verify_signed_by`; `MembershipAuthorities::verify` over a removal the consent key signed; `ProviderBudget::offer` over a cohort declaration it signed. *"Each is seen failing first where the row widens a type"*: this PR widens none of them, so one plant reaches them — `feed_client_keys` feeding every principal (`FED: … Some([…])`); the rest hold by their types, stated. **The provisional gate** (the maintainer's instruction for this PR; #800's review, finding 1, at the decision): `with_the_provisional_gate_closed_a_consent_decision_is_refused_by_name_and_nothing_verifies` (the door's function, the re-verifier and `start()`'s preflight on a closed gate; seen failing with each of the three checks removed: *JUDGED … not_the_decider*, *RE-VERIFIED*, *ACCEPTED*); the Rust vector test asserts, in a build without the feature, that the pinned genuine consent signatures verify under nothing; and `scripts/check-shipped-consent-refusal.sh`, extended, runs the NODE_FEATURES binary: `mycelium doctor` over a configuration naming the table (refused by name) and a running node answering a consent decision `422 consent_grade_oid_provisional` (the run, at this PR's head on 2026-11-17, is quoted in the PR; each new step was seen failing against that binary rebuilt with its check planted out — the preflight's refusal: *would start with a gateway_consent_principals table*; `verify`'s gate checks: *HTTP 403 … decision_unverifiable*). **The owner-signed rule** (`sys/client-cert/`'s grade): `an_older_certificate_written_back_does_not_change_a_consent_keys_grade` — one key certified `os_presence(macos, unbound)` and re-certified `tty`; the older, genuine certificate written back at the key's path gives neither grade a decision (refused, `grade_unread` counted twice), and the newer written again restores `tty`; seen failing with the grade read from whatever verified certificate sits at the path (the decision naming the old grade admitted). The inventory row names it. **The grade's meaning (P1, H2, P5, B)** is carried, not tested as a property: `signed_with.grade_source` is `operator` wherever a consent grade is recorded or reported (the records, the evidence, the envelope, the permit's `checked` clause), asserted by the tests above; the feature page, `SignedWith`'s doc and `rbac.md` say what it means. **Lock-order:** no new lock (`grade_unread` is an atomic). **Sim seams:** no new production site; the test-build signer `sign_consent_p256_in_test_build` uses `ring`'s system RNG and exists only under `cfg(test)` or `provisional-consent-grade`. **Not built (this PR), stated:** `dev`'s signer, so no consent decision is signed outside a test (PR 3); the `sim` arm of `recording`; mixed versions against the previous binary; an environment form of `gateway_consent_principals`; `mycelium test --faults grant` under a rule naming `signed_with` (it drives an unsigned decision), and `test --faults replay` carrying a recorded decision's grade into its re-decision (a rule naming `signed_with` is read there as not applying); two certificates for one key issued in the same millisecond with different grades (the mark is the issuance in ms and the key, so it cannot tell them apart; `tls issue` issues one per call); the Cedar adapter's re-pin (the adapter is outside this repository; `deprecations.md` §118 carries the note); the stem binary run against the shipped-refusal script (the script drives the node binary's subcommands; the stem's refusal rests on its resolved features, which #810's review listed with `cargo tree`). Exits 2–4, 6, 9, 10, 12, 13 are PR 3's. **#810's review (2026-11-17), every finding fixed here, each with a test seen failing first.** **1 (Medium), by the maintainer's decision of 2026-11-17 (G, in the row): the grade is bound outside the KV.** The finding: a node that never read the newer certificate has the older one as its mark, so an older, genuine certificate written back at the key's path gave the key its old grade there (the reviewer ran it: a second node, empty persistence, `Ok(SignedWith { p256, os_presence(macos, unbound), operator })`). The fix: `GatewayConsentPrincipal` gains `signed_with`, required — the unit file's word, here one grade — and `decision_actor` admits a consent decision only when the body's grade, the certificate's and the entry's agree (`consent_grade_accepted`; `403 decision_grade_not_accepted`; `grade_not_accepted`, on `/stats` as `consent_grades_not_accepted`). *"a node never relies on which certificate reached it first … an older genuine certificate written back, and a freshly joined node with an empty persistence directory"*: `a_node_that_never_read_the_newer_certificate_does_not_take_the_older_ones_grade` — a fresh node holding no mark, the older certificate alone at the path, the table at the re-certified grade: the decision naming the replayed grade is refused by name, no grant written, counted and read on `/stats`; the re-certified grade is a mismatch until the newer certificate arrives, then admitted; and an entry not updated after a re-certification refuses by the same name. Seen failing first with the door's comparison removed, which is this PR's code before the decision (`200`, a grant written). *"`validate()` refuses an entry without a grade, or with an unknown one"*: `a_consent_principal_holds_grant_issue_or_nothing` (each consent grade passes; none, `service`, near misses refused by name; seen failing with the check removed). *"Choice 3 stands alongside"*: `an_older_certificate_written_back_does_not_change_a_consent_keys_grade`, unchanged. *"Extend the shipped-refusal check if the table's shape changes what a shipped build refuses"*: the script's table now names its grade, so the refusal it reads is still the build's and not `validate()`'s. **Stated, not closed:** G binds the grade, not the key — a node that never read a newer certificate for a different key at the accepted grade still takes the older key (the inventory row's *Partly*). **#810's confirm round (2026-11-17), four low items and a nit, fixed:** (A) `GatewayConsentPrincipal` has its `compile_fail` twin (seen failing — the literal compiling — with `#[non_exhaustive]` removed); (B) §118 and the feature page give the two acts of a re-certification in the right order — the entry at each gateway first, then the certificate — and state the window when they are done the other way round: a node that never read the new certificate still admits the old grade until the entry is updated; (C) the `sys/client-cert/` row and `client-certificates.md` state the supersession residual for a node that joins late with `[persistence]`, with what its holder gets and needs, when it ends, and the operator's action meanwhile (remove or rename the entry), which §118 and the consent page carry too; (D) `Relayed`'s fields are private to `http/grants.rs`, so *built in one place* holds by the types. A follow-up candidate, pinning the consent key on the entry, is recorded in the row as not built. The maintainer accepted the six choices as made; they are recorded in the row. **2** `signed_with` on a `grant/…/refused` or `…/revoked` record is an **unsigned copy** in a member-writable record that the status route serves; nothing decides on it. §118, the feature page, `grants.md`, `rbac.md` and the two inventory rows now say so and point the *Check:* at the node-local evidence journal. The evidence record now names **which certificate the grade was read from** (`certificate_issued_ms`, and for a consent key `certificate_sha256`: the mark's certificate), so the node's statement can be assessed after a re-issue over the same key: `a_consent_decision_is_verified_and_recorded_with_the_grade_its_certificate_carries` (seen failing with `verify` not naming the certificate). **3** an issue's record is the signed grant and carries no `signed_with`; the `CHANGELOG` said "the answer's record" and is corrected. **4** `grade_unread` and `provisional_grade` are on `GET /stats` as `consent_grades_unread` and `consent_certificates_provisional`: `a_superseded_consent_key_decides_nothing_before_or_after_a_restart` reads the first over HTTP (seen failing with the line removed: `STATS … null`). **5** the verified decision reaches the preflight in a typed argument, `VerifiedDecision`, whose fields are private to `http/grants.rs` and which is built in one place from a decision `verify` admitted; `authz.rs` no longer reads `signed_with` or `signed_decision` from `params` or compares the enforcement point's name (the second predates this PR and is fixed the same way). `a_door_naming_the_grant_point_cannot_put_a_grade_on_the_envelope` drives the public `gateway_preflight` under the grant routes' own point name with a client's `_meta.signed_decision` claiming `os_presence(macos, unbound)`: refused, nothing recorded as a signed decision (seen failing with the old read restored: both calls proceeded). `scripts/check-causal-doors.py` names the new preflight entry (`ae_preflight_grant_decision`), so the two grant doors keep their registry rows — the check failed without it (*row without a door: … decide_grant*). **6** `SignedDecision`, `Rule` and `RuleDecl` are `#[non_exhaustive]`, each with a constructor (`SignedDecision::from_parts`, `Rule::new`, `RuleDecl::new`) and a `compile_fail` twin in its doc (seen failing — the literal compiling — with the attribute removed); no literal of any exists outside the crate. **7** *"in every build"* has a test that runs without `compliance`: `a_consent_decider_holds_grant_issue_only_through_its_table_in_every_build` (`http/grants.rs`; seen failing in a build without `compliance` with the consent arm removed); the mixed-version sentences in §118 now say they were read from the v2.40.0 tag; `what-is-proven.md` has an entry for the decision half and one for what is not shown. **8** the one-line TOML snippets are written as TOML; `Rule::accepting_grades` returns `Err` for a grade that does not exist (`KNOWN_GRADES`), as the unit file does; a decision for a request under a `consent:` holder is refused `409 consent_holder` (`a_grant_is_never_issued_to_a_consent_principal`; seen failing with the refusal removed: `404 unknown_request`); `validate()` refuses a consent entry whose name no certificate can carry (`valid_client_segment`, the reserved names; seen failing with the blank-only check it had); `tests/fixtures/decision/README.md` says the pinned keys are test keys. | — |
| I7 (PR 3a of 4) — `dev`'s software key, its prompt and its signer | **The split, stated (PR 1's row named PR 3 as one PR; it is two, so each can be reviewed whole):** **PR 3a** (this) is everything on `dev`'s side that needs no Apple hardware: the software consent key (P7), the key kept off the worktree, the prompt from the record, the `busy` queue, and `dev`'s signer, so a consent decision is signed outside a test fixture (exits 6, 9, 10, and for the software key exit 2's dismissed leg and exit 3's key-on-use leg). **PR 3b** is the Swift shim, the release's `macos` job building it, and the `os_presence(macos, unbound)` signer (P3; exits 2, 3, 4, 12, 13 — 2, 4 and 13 a person's runs). I7 is therefore four PRs: 1, 2, 3a, 3b. **Everything stays behind the provisional gate:** in a build that reads no consent certificate every `mycelium dev consent` verb refuses `consent_grade_oid_provisional`, exit 2, before a directory is resolved, and the key store itself (`mycelium_core::consent_key`) creates, stores, loads and signs with nothing. **What this PR adds:** `mycelium dev consent key \| enrol \| approve` (`src/main.rs` `dev_cli`), `mycelium::dev_consent` (`src/dev_consent.rs`), `mycelium_core::consent_key` (`SoftwareConsentKey`). **Enumerated** (rule 1), at this PR's head. *Every place a consent key's private half is made, read or used*: `grep -rn "sign_consent_p256_in_test_build\|SoftwareConsentKey::\|EcdsaKeyPair::" --include='*.rs' src mycelium-*/src \| grep -v _tests.rs` — `consent_key.rs` (`generate`, `parse`, `sign`: the three `EcdsaKeyPair` sites), `dev_consent.rs` (`Store::create_key` → `generate`; `Store::key` → `load`; the grade constant), and PR 2's test-build fixture `sign_consent_p256_in_test_build` in `tls.rs`, unchanged and still `cfg(test)`-or-feature only. *Every writer of a private key file*: `grep -rn "write_private(" --include='*.rs' mycelium-core/src src \| grep -v _tests.rs` — `consent_key.rs` `store` is the one new caller; the rest are `tls.rs`'s CA and node keys. *Every reader of the gate*: `grep -rn "consent_grade_oid_open()" --include='*.rs' src mycelium-core/src \| grep -v _tests.rs` — new: `dev_consent.rs` `gate` (called by `consent_dir`, `Store::at` and so `Store::open`, `Enrolment::check`) and `consent_key.rs` `gate` (called by `generate`, `sign`, `store`, `load`, `store_public`, `load_public`); the rest are PRs 1 and 2's. *Every door `dev` calls*: `grep -n '"/health"\|/gateway/grants\|/gateway/identity/client-cert' src/dev_consent.rs` — `GET /health` (the addressed node's id), `GET /gateway/grants/pending` (`grant:read`), `POST /gateway/grants/{segment}/{request}` (`grant:relay`), `POST /gateway/identity/client-cert` (`identity:write`); no door is added or changed, so `scripts/check-causal-doors.py` is untouched. *Everything `dev` prints*: `grep -n "tracing::\|println!\|eprintln!" src/dev_consent.rs mycelium-core/src/consent_key.rs` — none; the binary's `dev_consent_cli` prints paths, the public point's fingerprint, refusals and `Answer::line`. *The binary's subcommands*: `Some("dev")` in `main`'s dispatch, the usage line and the agent guide's table, held as one set by `agent_guide::tests::the_guides_subcommands_are_the_binarys` (it failed until the guide and the usage named `dev`), and `mycelium.dev.consent/1` in `cli-json.md` by `the_guides_schema_ids_are_the_references_and_the_binarys`. **Engineering choices, in the open** (the row left the directories, `generate_pkcs8` and the ACL to the build PR): (1) the key file is `consent+{issuer}+{name}.key.p8`, raw PKCS#8 DER, with `.pub.pem` and `.cert.pem` beside it — one key per principal (`+` cannot occur in an issuer or a name, so two principals never share a file; it was `-` until #813's review). (2) **A wider file is refused, not narrowed**, and so is a wider *directory* and a symbolic link in place of either (the row asks for the file; a directory others can write, or a link, puts the key somewhere `dev` did not make). Since #813's review the key is read from a descriptor opened `O_NOFOLLOW` and checked with `fstat` — a regular file, **owned by this user**, with **one link** — created `O_EXCL` and replaced by rename, and no directory above it up to the home may be writable by group or others. **An ACL is not read** (macOS): stated on the feature page. (3) *Off the worktree* is read as: the consent directory is under `HOME` (never relative, never the current directory), and the directory's **real path** — every symbolic link resolved, since #813's review; it was the path as written, which a linked ancestor defeated — has no `.git` at or above it. That refuses a home directory with a `.git` in it; **it does not detect** a home tracked by a repository whose `.git` is elsewhere (a bare dotfiles repository), and §121 says so. (4) **`dev` signs with a software key only under a certificate graded `tty`** (`grade_not_this_keys`): the row has the issuer's host decide the grade; this adds the device's own refusal to sign under a grade it does not make true. (5) A software `tty` key is kept on **macOS** too (the row's P7 names Linux and Windows); raised in the row for the maintainer. (6) **Windows is not built**: `store` and `load` refuse `consent_key_platform_not_built` off unix; raised in the row. (7) The answer is the whole word `approve` or `refuse`, read from `/dev/tty` opened by name; standard input is never an answer. **Whatever was typed before a prompt was shown is discarded, entered or not** (entered lines are read non-blocking and counted, then the terminal's input is flushed with `tcflush` — the flush since #813's review: text typed and not yet entered used to answer a bare return): a second `approve` typed while the first request was being answered is not the next request's answer. **The residual:** a process that can type at the terminal types after the prompt and is signed; the flush protects a person from their own keystrokes. `refuse` sends a signed refusal with the fixed reason *refused at the developer's terminal*. (8) The queue is a bounded channel of ids (`QUEUE_BOUND` = 8 waiting); ids arrive on the command line or, with `-`, one per line on a piped standard input while prompts are up. **Ids on a command line are all queued before the first prompt**, so of more than eight the rest are `busy` with nothing at the prompt — decided so, and stated; `-` is refused when standard input is the terminal; a line is at most 256 bytes and a gateway's answer 4 MiB; `busy` is told to `dev`'s caller only, so the requesting agent learns it by lapse; any member can make a request `ambiguous_request`; two `dev` processes on one terminal are not serialised (a stated limit, for N7). Another transport for a running `dev` (N4, N7) is not built. (9) `dev` reads the record a second time after the answer and signs nothing if it changed (`record_changed`) — not in the row; it narrows the gap raised in the row and does not close it. (10) `dev` does not judge its certificate's chain; the nodes do. (11) Output is one `mycelium.dev.consent/1` JSON line per request; `signed` means `dev` signed and sent, with the gateway's status and answer quoted beside it. **Promises.** *"`dev` generates the software consent key and stores it as* What *says, and its certificate is issued with `--grade tty`"* (exit 6): `SoftwareConsentKey::generate` / `store`, `Store::create_key`, `dev consent key`; tests `a_software_consent_key_signs_what_the_one_verifier_reads` (core: its signature verifies under `verify_consent_p256`, its SPKI PEM is the point the issuer reads; seen failing with the signature made over another message) and, at the binary, `an_answer_typed_at_the_terminal_is_what_dev_signs_and_the_key_stays_off_the_worktree` (`dev consent key`, then `tls issue --consent --grade tty` over the file it wrote, then `dev consent enrol`). *"A grant decision approved at the terminal and signed by that key verifies at `grant_decision::verify`, and is recorded with its decider and `signed_with = tty`"* (exit 6) — **delivered in two halves that meet at the signed body, not in one run:** (i) against a node, `a_decision_typed_at_devs_prompt_is_signed_by_its_software_key_and_recorded_tty` (`src/agent/dev_consent_tests.rs`): `dev`'s own code creates the key, enrols, reads the record over HTTP under the relay's bearer, and signs; the node answers `200`, the evidence record's subject is `consent:fleet/alex`, its `signed_with` is `p256`, `tty`, `operator`, and the body re-verifies from the record — **the approver is scripted, not a terminal** (seen failing with `Enrolment::sign` naming no grade: `("issue", 403)`, `decision_grade_missing`); (ii) at a terminal, the binary under a pseudo-terminal against a stub gateway, same test as above: `approve` typed at `/dev/tty` produces a body whose `signed` names `tty`, the enrolled key and the gateway's node, and verifies (`SignedDecision::verify_signature`). **Not built: one run with the binary, a terminal and a real node** (stated on `what-is-proven.md`). *"This runs on Linux, and on Windows where CI has a runner"*: CI's lines are Linux; these runs were on macOS (the software key is kept there too); **Windows: not built** (no runner, and no ACL; the refusing `cfg(not(unix))` arms are compiled by no CI job, so the refusal is not built and not run either — accepted by the maintainer, 2026-11-18). *"a dismissed prompt yields no signature and no decision"* (exit 2, for this key): the same two tests — a dismissed request is answered `dismissed`, stays open, no record names it, and at the binary an empty line posts nothing (seen failing with a dismissed prompt signed as an issue: two issue records where one was expected). And `only_approve_and_refuse_typed_whole_are_an_answer` (seen failing with `y` accepted). **`dev`'s signer signs only what was typed at the terminal:** `without_a_terminal_dev_signs_nothing_and_standard_input_is_not_an_answer` (the binary in a new session with no controlling terminal and `approve` on its standard input: `no_terminal`, nothing posted; with `-`, a line is an id; seen failing with the approver falling back to standard input: `("r1", "signed")`); and `a_line_entered_before_a_prompt_was_shown_is_discarded` (two lines entered at the first prompt: the second is discarded before the next prompt, which is then answered by an empty line — one decision posted; seen failing with nothing discarded: the second request was approved by the line typed before its prompt, two decisions posted). *"`dev`'s prompt names the request, the tool and the arguments' digest read from the fleet's record by id"* and *"never from text the caller passes"* (exit 9): `PromptRecord::find`, `Prompt::render`; `a_prompt_is_rendered_from_the_record_alone_and_its_text_is_escaped` (as first built; see #813's review below for what replaced it) (each field; a caller's text is no id; an escape sequence, a bidirectional override, a zero-width character and a forged `holder` line each shown as `\u{…}`; seen failing with the escaping removed: the raw `\u{1b}[2J` and a second `holder` line reached the prompt), and against a node the first test above compares each prompt with the gateway's own row. *"A request whose record is absent prompts nothing, and the queue answers `busy` past its bound"* (exit 9): `a_request_with_no_record_prompts_nothing_and_the_queue_answers_busy_past_its_bound` (against a node: the unknown id never reaches the approver; a third id behind two is `busy` at once, is prompted when offered again with room, and a fourth stays open at the gateway; seen failing with an unknown id falling back to the first open request — the unknown id raised the first prompt, `[Ok, Busy, Busy]` — and, separately, with the queue larger than its bound) and `the_queue_answers_busy_past_its_bound` (seen failing the same way: `Ok(())` where `Err(Busy)`). *"outside the worktree, written 0600 in a 0700 directory … A wider file is refused by name"* and *"`dev` refuses a consent key file that anyone other than the user can read"* (exit 10): `a_consent_key_is_stored_private_and_a_wider_file_is_refused_by_name` (core: seven wider file modes, five wider directory modes, a link for the file, a link for the directory, each by name and naming the mode; seen failing with the file's mode unchecked), `a_stored_consent_key_is_replaced_only_when_asked` (seen failing with the guard removed), `the_consent_directory_is_under_the_users_home_and_never_relative` (seen failing with the directory resolved against the current directory: `…/i7-pr3/Library/Application Support/mycelium/consent`), `a_consent_directory_inside_a_worktree_is_refused_and_nothing_is_created` (a repository, a directory deep inside one, a linked worktree's `.git` file, a home that becomes a repository; seen failing with the refusal removed), and at the binary the first CLI test: run from inside a worktree, the key is `0600` in a `0700` directory under the home, the worktree's file list is unchanged, and the key widened to `0644` is refused `consent_key_too_open` before any prompt. *"The Windows file carries the user-only ACL"*: **not built**. *"nothing writes a private key into the repository or a log"* (this PR's instruction): `a_consent_keys_debug_and_refusals_print_no_private_byte` (core; seen failing with `Debug` printing the PKCS#8); the node test above (no 16-byte run of the private half, nor its base64, in any prompt, answer line, `Debug`, or the node's evidence journal); the CLI test (none in anything the binary printed across `key`, `enrol` and `approve`, in anything posted, or in any file of the worktree; seen failing with `key` printing the PKCS#8: *PRIVATE KEY: a run of it was printed or posted*). *"A blob whose restored public point differs from the enrolled certificate's is refused by name before any prompt"* (exit 3, **for the software key only**; the blob is PR 3b's) and **the grade `dev` will sign under**: `dev_signs_only_under_a_certificate_that_names_its_key_its_principal_and_tty` (at enrolment and again on use: a certificate over another key `enrolled_key_mismatch`; a software key certified `os_presence(macos, unbound)` or `recording` `grade_not_this_keys`; another principal's; a service's client certificate; a refused certificate is not stored; after `key --force` the old certificate is refused on use; seen failing with the grade check and the key comparison removed — *certified as an OS-presence key: ENROLLED*, *issued over another key: ENROLLED*) and `the_binary_refuses_a_presence_grade_for_its_software_key` (seen failing: enrolled, exit 0). **`dev` signs nothing when the record changed under the prompt** (choice 9): `dev_signs_nothing_when_the_record_changed_under_the_prompt` (a member rewrites the request's digest while the prompt is up: `record_changed`, nothing sent; seen failing with the second read removed — **the node answered `200` and issued a grant for the rewritten record**, which is the gap the row raises, shown). *"Back to the developer. The certificate is copied back, and `dev` publishes it through I1's door"* (the issue flow, step 3): `Gateway::publish`, `dev consent enrol --gateway`; `dev_publishes_its_certificate_through_the_door_and_signed_is_not_admitted` (against a node, `compliance`: before publication `dev`'s decision is *signed* and the node refuses it — `signed` is not `admitted`; the relay's bearer is answered `403`; under `identity:write` the door answers the consent principal, `tty` and `grade_source: operator`; the next decision is admitted; seen failing with the certificate posted under another field name: `400 missing cert_pem`). The function is run; **the binary's `enrol --gateway` is not**. **The provisional gate** (the maintainer's instruction: a shipped build refuses by name): `with_the_provisional_gate_closed_no_consent_key_is_made_stored_loaded_or_used` (core; seen failing with the key store's gate open) and `with_the_provisional_gate_closed_dev_consent_refuses_by_name_before_touching_anything` (seen failing with `dev`'s gate open: the directory was resolved); `with_the_gate_closed_no_certificate_is_checked_and_nothing_is_signed` (seen failing with `Enrolment::check` ungated: `not_a_consent_certificate` where the name was expected); the core test's `store_public` and `load_public` lines, each seen failing with its own gate removed. And **the shipped binary**: `scripts/check-shipped-consent-refusal.sh`, extended with a fourth step — `dev consent key`, `enrol` and `approve`, each given a home that must stay absent — run at this PR's head on 2026-11-18 over `cargo build --bin mycelium --features cli,tls,compliance,a2a,llm,metrics` (the release's NODE_FEATURES): *"dev consent key, enrol and approve refused by name, exit 2, nothing written: dev consent approve: refused (consent_grade_oid_provisional): consent keys are not created or used by this build: the grade extension's OID is provisional until the registered IANA Private Enterprise Number arc arrives (identity-and-lifecycle I7)"*; seen failing against that binary rebuilt with the key store's gate and `dev`'s gate both planted out (*a shipped-configuration binary ran `dev consent key`, or did not refuse it by name (exit 0)*). The two gates are layered — every verb reaches the key store, which refuses on its own — so the script fails only with both removed, and each gate alone is held by its unit test. The script started one node per run (pids 23790 and 23997, on 127.0.0.1:19461) and stopped each by its pid; both were confirmed gone. **Every plant was restored by copying a snapshot back and touching the file**, and each restored file compared equal to its snapshot. **Not built in CI, with what a person would run.** No test here has a person or a real terminal session: the library tests answer through a scripted approver, and the binary's through a helper typing at a pseudo-terminal. **A person's run, not run** (it would date exit 6 on `what-is-proven.md`): in a build with `--features tls,compliance,a2a,provisional-consent-grade`, on a dev fleet whose gateway lists `[[gateway_consent_principals]] name = "<name>"`, `scopes = ["grant:issue"]`, `signed_with = "tty"`, whose policy has a `grant.issue` rule for `consent:<issuer>/<name>`, and where a grant request `R` is pending: (1) `mycelium dev consent key --issuer <issuer> --name <name>` and `ls -l` the directory it names (`-rw-------` in `drwx------`); (2) on the CA's host, the `tls issue … --grade tty` line it prints; (3) `mycelium dev consent enrol --issuer <issuer> --name <name> --cert <cert.pem> --gateway <url> --token <a bearer holding identity:write>`; (4) in a terminal, `mycelium dev consent approve --issuer <issuer> --name <name> --gateway <url> --token <a bearer holding grant:read and grant:relay> R`, read the prompt against `GET /gateway/grants/pending`, type `approve`; (5) the printed line reads `"answer":"signed"` with `"gateway_status":200`, and the node's evidence journal holds a `Decided` `grant.issue` record whose subject is the consent principal and whose `signed_decision.signed_with.grade` is `tty`; (6) repeat (4) on another request and press return on an empty line: `dismissed`, and the request is still pending. Steps (1)–(3) and the binary's part of (4) are what `tests/dev_consent_cli.rs` runs, with a program typing; step (3)'s `--gateway`, and (4)–(5) with the binary against a real node, **were run once, by #813's reviewer, on macOS, with a program typing** (`rev813_the_binary_at_a_pty_against_a_real_node`, not in the tree: `403` under the relay's bearer, published under `identity:write`, `signed/issue 200`, `dismissed`, `signed/refuse 200`, the journal naming the consent principal at `tty`) — and by no person. **Check 9 — who promises what.** *The developer's device* (`dev`) promises how its key is guarded — the file's and directory's modes, off the worktree, the certificate naming this key and `tty`, read and checked again **before every prompt** (once per run until #813's review) — and it assesses that itself on each use, refusing by name; nobody else can assess it, and nothing here says they can. *The grade* stays the issuing operator's statement (`grade_source: operator`, unchanged); what `dev` adds is its own statement to the operator (`key` prints *the grade that describes it is `tty`*) and its refusal to sign under any other. `dev` claims no OS-presence grade anywhere: the prompt, the body and the tests name `tty`. *The prompt*: `dev` promises what it showed — the record a gateway served, escaped — and that only a typed `approve` or `refuse` is signed; it approves nothing on the person's behalf (no flag, no default, no standard-input answer). *What `dev` does not promise, and says so*: that a person typed (a pseudo-terminal types as well; the tests are the demonstration); that the decision was admitted (`signed` quotes the gateway's answer as the gateway's); and **what the grant binds** — the signed decision names the request's id and terms, not the tool or digest, and the addressed node issues from its own copy of an unsigned record. That last one is a promise no single agent keeps today; it is raised in the row for the maintainer with its options, and stated on the feature page. *The queue's `busy`* is `dev`'s answer about its own queue. **Lock-order:** no new lock (the queue is a `tokio::sync::mpsc` channel; the binary counts `busy` answers in an atomic). **Dependencies:** `rustix` becomes a unix dependency of `mycelium` (`tcflush`, the open flags) and, under `tls`, of `mycelium-core` (this process's uid): safe wrappers, since both crates deny `unsafe`. It was already in a node's tree through `reqwest`; `Cargo.lock` gains the two dependency lines and no crate. **papaya:** none used. **Sim seams:** two new baseline rows, admitted in the inventory — `mycelium-core/src/consent_key.rs` (13: the descriptor opens, the directory and ancestor checks, the real path, the rename) and `src/dev_consent.rs` (4: `/dev/tty`, opened once to ask and once to count typed-ahead input); the randomness is `ring`'s system generator (not a pattern the gate matches; recorded in the inventory). `dev` starts no node and no recording contains it; the decision's `t` is `sim_seam::wall_now_ms`. **Owner-signed rule:** no new KV record. The `grant/{agent}/{request}` row of the inventory now says a person is shown that record. **Not built (this PR), stated:** exits 2 (Touch ID), 3 (the blob's negative probe), 4, 12, 13 and the `macos` job (PR 3b); Windows; a `recording` signer for a `sim` build (E6's — PR 2's *the `sim` arm is not run* stands); `dev` verifying its certificate's chain; a check of the key file's owner (built by #813's review, F5); a transport for a running `dev` other than standard input; the binary driven against a real node by a test in the tree (the reviewer's run above is the only one); **the four node-backed tests are `compliance`-only** (`client_grant_tests` is `cfg(feature = "compliance")`), so the `tls,…,provisional-consent-grade` lib line never builds them and only the `compliance,a2a,provisional-consent-grade` line runs them; mixed versions, as in PRs 1 and 2.  **#813's review (2026-11-19), every finding fixed here or stated, each fix with a test seen failing first, one build per plant** (the review's report, its tests and tools are kept outside the tree; the maintainer's decisions of 2026-11-18 on it are in the row). **F1 (High; at the node since #754 and #810, stated and not fixed here):** a signed decision names no tool, resource or digest, so one approval was moved to another tool and digest by rewriting the unsigned request record — with `dev`'s second read in place — and admitted twice after `…/issued` was tombstoned; the evaluator is asked about the record's `resource` while the grant permits its `tool`. Closed by row **I7-S**, its own PR, which blocks the release: `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` in `scripts/check-release-blockers.sh` (its self-test gained a case, seen failing with the constant left out of the loop). Every sentence it made untrue is corrected: `grant_decision.rs`'s and `grants.md`'s "a replay finds the request already answered", `dev_consent.rs`'s and the feature page's "a rewrite after that read … is not caught", "the digest names the whole" and `PromptRecord::arguments_digest`'s "the grant would bind"; a dated row is on `what-is-proven.md` (`#signed-decision-moved-and-replayed`), and the inventory's `grant/{agent}/{request}` and `…/issued` rows say it. **F2 (High):** `dev` shows a record only when its arguments hash to its digest — the RFC 8785 digest, or the pre-I3 form while the nodes still honour it (`recorded_digest_matches`, §93) — and its resource is its tool at its node; withheld, cut or absent arguments are **refused, not shown with a caveat** (the row promises a prompt of "the request, the tool and the arguments' digest", so a digest `dev` cannot relate to anything shown is not shown): `a_record_whose_arguments_do_not_hash_to_its_digest_prompts_nothing` (seen failing with the digest comparison removed: *another call's digest: SHOWN*, and the withheld and cut records with it; and with the resource comparison removed: *a resource naming another tool: SHOWN*). **F3 (Medium-high):** the lines an approval is about are the last thing shown, below the arguments; arguments cut to 400 characters and each identifier to 96, with a marker; free text shows printable ASCII, letters and digits and escapes the rest (an allow-list over `char::is_alphanumeric`, plus four blank-rendering fillers), identifiers show printable ASCII only. **What a confusable letter still can do:** in the arguments it is shown as itself. `the_lines_an_approval_is_about_are_the_last_thing_shown_whatever_the_record_holds` (the reviewer's 1 933-character request; seen failing with the arguments rendered below the digest: *the arguments are shown before the lines an approval is about*; with the arguments' bound raised: *the arguments are cut to the bound, and say so: 1959 characters*; with the identifiers' bound raised: *211 rows* from the request line to the question) and `everything_that_is_not_printable_ascii_is_an_escape_and_so_is_a_space_after_a_space` (first `every_character_that_is_not_ascii_a_letter_or_a_digit_is_an_escape`, over an allow-list of letters and digits that the confirm round replaced) (seen failing with the earlier list of code points: *U+061C reached the terminal in free text*, and U+2028, U+2029 and the tag character with it). The earlier `a_prompt_is_rendered_from_the_record_alone_and_its_text_is_escaped` is now `a_prompt_is_rendered_from_the_record_alone`; its escape assertions moved to the test just named. **F4 (Medium):** the directory is judged by its real path (`consent_key::real_path`), asked again after it is created and on every use (`consent_dir_moved`); a key with a second name is refused: `the_consent_directory_is_refused_by_its_real_path` (seen failing with the links not resolved: *HOME a link into a repository: a key was created at …/linked-home/…*) and core's `a_consent_key_is_read_only_from_a_file_and_directory_this_user_owns_with_one_name` (seen failing with the link count unread: *a key with two names* loaded). A bare dotfiles repository is not detected; §121 now claims only what is checked. **F5 (Medium):** the file's and the directory's owner must be this user (the same core test; seen failing with the file's owner unchecked, and, in another build, the directory's), and no directory above up to the home — the stated bound — may be writable by group or others (`a_writable_directory_above_the_key_is_refused_up_to_the_base`; seen failing with the check removed). **A macOS ACL is not read: not built, stated** on the feature page, in §121 and in `consent_key`'s doc — reading one needs a call into the platform's C library, which `rustix` does not wrap and both crates' no-`unsafe` rule keeps out; raised for the maintainer. **F6 (Medium):** the key is opened `O_NOFOLLOW` and checked and read through that descriptor; created `O_EXCL`; `--force` writes a new file and renames it over the old (`a_replacement_is_a_new_file_renamed_over_the_old_and_nothing_is_created_through_a_link`; seen failing with the replacement written in place — the same inode — and, in another build, with `O_EXCL` dropped; the existing link test seen failing with `O_NOFOLLOW` dropped: the link was followed). The directory is still checked by path. **F7 (Medium-low):** `tcflush(TCIFLUSH)` before each prompt: `text_typed_before_the_prompt_and_not_entered_is_not_the_answer` (seen failing with the flush removed: *`approve` typed before the prompt was signed on a bare return*). The residual is stated: a process that can type at the terminal types after the prompt. **F8:** the key and certificate are read and checked before every prompt (`serve` takes the store): `the_key_and_its_certificate_are_checked_again_before_every_prompt` (seen failing with the enrolment read once: *the second request was signed*). **F9–F11 (Low):** `approve -` is refused when standard input is the terminal (`approve_from_standard_input_is_refused_when_standard_input_is_the_terminal`; seen failing with the refusal removed: the binary read ids from the terminal until the helper's bound, exit 124); two `dev` processes on one terminal: **a stated limit, no lock built**; ids on a command line are all queued first, **decided and stated**; a line of standard input and a gateway's answer are bounded (`a_gateways_answer_and_a_line_of_standard_input_are_bounded`; seen failing with the answer read whole: *an answer over the bound was read: signed*; and with the line read whole: the 3 MiB line returned as ids); the requester learns `busy` only by lapse and any member can make a request ambiguous: stated. **F12 (Low):** the fixture subject in every line this PR adds is `alex` (the merged fixtures of #800 and #810 in `tls.rs`, `consent_decision_tests.rs` and `main.rs`'s issue-flow test keep the name they had); `not_enrolled` quotes commands that run as written (`the_not_enrolled_refusal_quotes_commands_that_run`; seen failing with the earlier wording: the quoted `tls issue` printed its usage); an expired certificate is refused (`a_certificate_that_is_not_valid_now_is_refused_at_enrolment_and_on_use` (first named `an_expired_certificate_is_refused_at_enrolment_and_on_use`); seen failing with the validity unread: *an expired certificate was enrolled*; `issue_consent_cert` now takes its `notAfter` as node and client certificates do, 2099 unless a test build overrides it); `enrol` keeps the certificate alone, re-encoded (`enrol_keeps_the_certificate_alone`; seen failing with the file kept as given: *the kept file holds what was beside the certificate*); the files are `consent+{issuer}+{name}` (`two_principals_never_share_a_file`; seen failing with `-`: *the two principals share …/consent-a-b-c.key.p8*); the prompt says `approve` *signs a decision*, the node issues; `consent_key`'s doc says which copies of the key are not zeroed. **Run on macOS only; the plants' restores each compared equal to their snapshot.** **#813's confirm round (2026-11-20), nine low items in the review round's new surface, each code fix with a test seen failing first, one build per plant; the maintainer's decisions of 2026-11-20 are in the row.** **C1:** the key's read takes the checked descriptor and no path (`read_checked`): `the_keys_bytes_come_from_the_descriptor_that_was_checked` — another key renamed over the path after the check; the first key is what is read (seen failing with the bytes read through the path again: the second key's point). **C2:** `dev` refuses arguments holding a number of magnitude 2^53 or more (`holds_unsafe_integer`, as the request and call doors do), `arguments_unverified`: the F2 test's two new cases (seen failing with the refusal removed: *an integer beyond 2^53, under its neighbour's digest: SHOWN*). **C3:** in the arguments as in the identifiers, **printable ASCII is shown as itself and everything else as an escape** — chosen over a narrower allow-list because it is the one rule whose claim (nothing reorders, hides, stacks on or passes for other text) holds without a list of scripts; the price, stated on the page, in §121 and in the doc, is that arguments in another script are shown as escapes. **C4:** a space after a space is an escape, so arguments cannot be padded into rows that copy the prompt's block. Both: `everything_that_is_not_printable_ascii_is_an_escape_and_so_is_a_space_after_a_space` (seen failing with letters and digits beyond ASCII shown raw: *U+05D0 reached the terminal in free text*, with the filler, the marks and the full-width forms; and, in another build, with a run of spaces shown as it is). **C5: stated, no mechanism** — the terminal's width is not read; *the lines an approval is about are the last on the screen* holds for a terminal at least 80 columns wide, and the page, §121, the module doc, `Prompt::render`'s doc and the test now say so. **C6:** the files are `consent+{issuer}+{name}+{16 hex of the principal's SHA-256}`, so two principals differing only in case are two files on a case-insensitive filesystem: `two_principals_never_share_a_file` (seen failing with the digest left out: *consent:Fleet/x and consent:fleet/x share a file on a case-insensitive filesystem*). "Never share" now means: unless 64 bits of SHA-256 collide. **C7:** the quoted public-key path is single-quoted for a POSIX shell (`sh_quoted`), and `the_not_enrolled_refusal_quotes_commands_that_run` runs each printed line through `sh -c` (seen failing with the path unquoted: `tls issue` printed its usage, on macOS where the path holds a space). **C8:** `rustix` is optional and under `tls` in `mycelium` as in `mycelium-core`; `cargo tree -p mycelium --no-default-features -e normal -i rustix` prints nothing, and with `gateway` alone it is reqwest's only. **C9:** a file created and not written whole is removed (`a_file_that_could_not_be_written_whole_is_not_left_behind`; seen failing with the cleanup removed: *the half-written file was left*); `Enrolment::check` reads both validity bounds through `cert_validity_ms` and refuses one it cannot read (the validity test; seen failing with `notBefore` not compared: *a certificate not valid yet was enrolled*; and with an unreadable bound accepted: *a certificate whose validity cannot be read was enrolled*); the blocker script's self-test has the *third constant missing* case (seen failing with the script skipping a missing third constant); `arguments_unverified` and `record_unreadable` are in the stated list of ways a member can keep a request from a prompt; the stale *Linux and Windows* line in the row is corrected. **The ACL wording:** `KeyTooOpen`'s and `DirTooOpen`'s texts say *mode bits* and that an ACL is not read, and `dev consent key` says on macOS that the mode is all it checks and how to look for an ACL — no FFI added; the residual accepted by the maintainer (2026-11-20) until PR 3b. **Each restore compared equal to its snapshot; run on macOS.** **#813's second confirm round (2026-11-20), three small items.** **N1 (wording):** the module doc, the feature page and §121 no longer say a record cannot lay out a copy of the decisive lines — arguments cannot be padded *with blanks* into such rows; filled with a visible character they still can line them up, plainly filled, inside the arguments and above the real block, which is always last. **N2:** §121 and the page say a key made by an earlier, unreleased build under a file name without the digest is not found (`no_consent_key`) and is created again; no release used those names. **N3:** the shell-quoting test's scratch home holds a space and a single quote, so the unquoted command fails on every platform and not only where the consent path has a space of its own (seen failing with the quoting planted out, on macOS: `sh` split the path and `tls issue` printed its usage; Linux not run here). The wording of the release-blocker constant is noted in row I7-S for the PR that builds it. | — |
| N3 | **Enumerated** (`grep -n "format\|json" src/main.rs`; `grep -n "println!\|print!" src/declare.rs`; `grep -n "pub fn chain\|pub fn closure\|pub fn explain" src/closure.rs mycelium-core/src/decision.rs`): `explain` prints from three paths — `decision::explain` (a trace), `Corpus::chain` (`--correlation`), `Corpus::closure_for` (`--closure`); `declare` from one, `declare::run`'s loop — a tick's `Declared`, `Refused`, `Rejected` or `Err`, a lost heartbeat, the retraction at Ctrl-C (an unchanged tick prints nothing); `tls` from four — `tls_ca`, `tls_cli`'s node issue, `tls_issue_client`, `tls_pin`. A usage error or a file that does not load is on stderr and stays there; `declare`'s `refused`, `rejected`, `error` and failed `retracted` are events on stdout with exit 1, as its text form printed them. *"`mycelium.<cmd>/1` (new) for the three"*: `decision::EXPLAIN_SCHEMA` (`mycelium.explain/1`, `explain_json`), `declare::DECLARE_SCHEMA` (`mycelium.declare/1`, `event_json`, one line per event), `TLS_SCHEMA` in [`src/main.rs`](../../src/main.rs) (`mycelium.tls/1`, paths and SPKI fingerprints only). *"`explain --closure`'s `mycelium.closure/1` kept"*: `Corpus::closure_json` and `chain_json` carry `closure::SCHEMA` with `view` `closure` or `chain` — `--correlation` shares it because the text form already heads both renderings with it. *"goldens under `tests/fixtures/cli/` (new)"*: fifteen golden documents and three inputs there. *"**Exit:** every subcommand's JSON parsed against its golden"*: [`tests/cli_json.rs`](../../tests/cli_json.rs) runs the built binary for each — `explain_a_trace_as_json_matches_its_golden`, `explain_a_correlation_and_a_closure_as_json_match_their_goldens`, `declare_as_json_matches_its_goldens_once_refused_and_watched` (once, refused, `--watch` to SIGINT), `each_tls_subcommand_as_json_matches_its_golden_and_carries_no_secret` (`ca`, `issue --node`, `issue --client`, `pin`; no PEM block and no line of a written file in the output); `the_golden_matcher_refuses_a_shape_change` shows the comparison can fail. The shapes: [`docs/reference/cli-json.md`](../reference/cli-json.md). **#767's review, fixed here:** M1 a retraction says its outcome (`retracting`, then `retracted` with `failed`; `drop_handle` surfaces the DELETE's error), M2 `complete` counts distinct nodes (`journal_nodes`), L1 `declare`'s stdout exception stated, L2 `--client` warns, L3 the client's fingerprint is its pin and no key's hex form is printed, L4 the goldens name the run's own paths, L5 the Ctrl-C handler installed before the first tick; `inputs_dropped` added. **Decided (maintainer, 2026-11-12):** every `mycelium.*/N` document is additive-stable — `docs/reference/cli-json.md`. **Not built:** a JSON Schema document for the new four (the row asks for goldens; `wire-check`'s is the only one), and a JSON error document — a refusal prints none. | — |
| N5 | **Enumerated** — the surfaces the guide describes, each held by a test in `src/agent_guide.rs`: the walk's commands (`grep -n "mycelium \|pip install\|MYCELIUM_BIN" .github/workflows/one-hour.yml`; seven, in order), what each step prints and the two tables steps 4 and 5 add to `node.toml` (`grep -n "grep -q\|printf" .github/workflows/one-hour.yml`; each table a row of `docs/reference/configuration.md`), the subcommands (`grep -n 'Some("' src/main.rs` between `fn main` and `parse_args`, and `print_usage`; ten with `skills`), the schema ids (`grep -o 'mycelium\.[a-z/-]*/[0-9]' docs/reference/cli-json.md \| sort -u`; nine). The guide names no route and no other configuration key. *"`mycelium skills get fleet` (new)"*: `skills_cli` (`src/main.rs`) over `agent_guide::SKILLS`, the text embedded from `docs/reference/agent-skills/fleet.md` with the release tag filled in; `skills list`; `--format json` as `mycelium.skills/1` under N3's contract, goldens `tests/fixtures/cli/skills-list.json` and `skills-get.json` (`tests/cli_json.rs` `skills_as_json_match_their_goldens_and_the_text_form_is_the_guide`, `skills_refuses_on_stderr_with_nothing_on_stdout`). *"a root `AGENTS.md` (new, ≤ 2 KB; distinct from `docs/wiki/AGENTS.md`)"*: `AGENTS.md`, which names the wiki's schema as a different file. *"the `CLAUDE.md` line is load-bearing"*: the row in `CLAUDE.md`'s *Where to read what*, required to name the command and `AGENTS.md` on one line (`the_root_agents_file_and_the_claude_line_name_the_guide`). *"**Exit:** the guide's commands are the `one-hour` job's, by test"*: `the_guides_commands_are_the_one_hour_jobs` — the guide's fenced `sh` lines equal the workflow's invocations, in order, apart from three lines the test names (the guide's virtual-environment line, the one stated difference; the workflow's `python3 --version` and `pip show`); the extraction fails closed on a line it cannot classify (`the_workflow_extraction_refuses_what_it_cannot_classify`) and `the_workflow_extraction_sees_each_form_of_a_command` pins each form; planted, each seen failing (#770); a command reached through a variable, a script, a local action or an `env:` entry fails by name rather than being read (`a_command_reached_indirectly_fails_the_comparison`). *"the size gated"*: `the_sizes_are_bounded` (`AGENTS.md` ≤ 2048 bytes, a guide ≤ 6144). **Beyond the row:** the subcommand table held to the binary (`the_guides_subcommands_are_the_binarys`), the schema ids to the reference (`the_guides_schema_ids_are_the_references_and_the_binarys`), no machine path or credential in what is served (`nothing_served_names_a_machine_or_a_secret`). **Read as:** the exit's *commands* are the walk's; the subcommand table lists names, not invocations. **Not gated:** a subcommand's sub-verbs and flags. **Not built:** a guide over a route or an MCP resource (N1); an `AGENTS.md` written by `init` into a scaffold; a test that runs the six steps from a checkout (the job runs them against a published release). |
| I4 (PR 3a of 3a/3b) — the cancel doors | **The split, stated (the row's build table names PR 3 whole):** **3a** (this PR) is the cancel-forward (`sys.call-cancel.v1`), `CancelReceipt` and `GossipAgent::cancel_call`, A2A `tasks/cancel` and MCP `notifications/cancelled`; **3b** is H3 — the stop at the bridged MCP loop and the SDK serve stream, exit 17's SDK half — which waits on the decision below. **Enumerated** — the doors that dispatch a call a gateway mints for (`git grep -n "gateway_rpc_call_with_mandate(\|gateway_rpc_call(" -- src mycelium-*/src`): `/a2a`'s unary send and stream (`a2a.rs`), `/gateway/llm/call` and `/stream` (`http/llm_bridge.rs`), `/mcp` (`http/mcp_bridge.rs`), the raw `rpc/call` and scatter (`http/mesh.rs`), `overlay/emit_reliable` (`http/overlay.rs`), and `ServiceHandle::gateway_rpc_call` (`service_handle.rs`); of these only `/mcp` and `/a2a` speak a cancel (`notifications/cancelled`, `tasks/cancel`), and they are the two doors 3a gives a handle (`CALL_SINK`); the rest have none, stated in the row. The cancel's receivers (`git grep -n "revoke_call\|call_issuer::revoke(\|cancel_at_door\|cancel_mcp_call\|CANCEL_RPC_KIND" -- src`): `call_cancel::{cancel, cancel_at_door, cancel_mcp_call, serve}` and nothing else. Each promise beside its evidence: **the row, *Delivered by PR 3a*.** **Decision put (H3; check 9):** at the bridged loop the work runs in an external MCP server, and at the SDK stream in an SDK process — agents the node does not control. The node can stop *its own* part (stop awaiting, answer the requester `cancelled`, send the server `notifications/cancelled` or the stream a `cancel` event, discard a late reply), but a stop it records there is unconfirmed (`Unbounded`). Options: (A) keep refusing a call under a cancellable rule at both doors (today); (B) build the node's own stop, keep the refusal under a cancellable rule, and record the stop unconfirmed for a call admitted under any other rule; (C) as (B), and serve a cancellable call to an SDK subscriber that declares it stops on a `cancel` event — `rpc_rx`'s precedent, the SDK making its own promise — with no such door for a bridged server, since no agent there can promise for it (an operator's configuration flag would be the operator promising the server's behaviour); (D) lift the refusal at both and answer `Unbounded`. **Decided 2026-11-16, the maintainer: (C)** — 3b's design, stated as promises in the row (*Decided 2026-11-16, on 3b*): the node's own stop at both doors (stop waiting, answer `cancelled`, notify the server or the stream, discard a late reply); the bridged loop keeps `door_cannot_stop` under a cancellable rule; the SDK stream serves one only to a subscriber that declares it stops on `cancel`, an undeclared one refused, a declared one's answer past the grace counted, not refused; any other rule's stop recorded unconfirmed. Built after #799 merges. | this PR |
| I4 (PR 3b of 3a/3b) — the node's own stop at the bridged MCP loop and the SDK serve stream | **The maintainer's decision (C) of 2026-11-16, built as promises, each beside its evidence in the row (*Delivered by PR 3b*).** **Enumerated** (`git grep -n "Door::SdkServe\|Door::BridgedMcp\|forward_bridged(\|answer_served_rpc(\|record_served_rpc(\|served_call::" -- src`; the routes' clients, `git grep -n "rpc/serve\|rpc/respond" -- ':!docs' ':!*.md'`): the bridged loop's two dispatches into `forward_bridged`, the serve loop's one streaming point, `gw_rpc_respond`, and the two SDKs. **Delivered:** the node's own stop at both doors (stop waiting, answer `cancelled`, `notifications/cancelled` or a `cancel` event, a late reply discarded); the bridged loop's refusal under a cancellable rule unchanged; `rpc/serve?stops_on_cancel=true` the subscriber's declaration, served a cancellable call, an undeclared one refused; a declared subscriber's late answers counted (`rpc_serve_answered_after_lapse`); every other stop unconfirmed (`Unbounded`). **The reviewer's note, settled:** a declared subscriber's registration ends on its answer, its confirmation (`rpc/respond` `"stopped": true`) or 300 s; `Stopped` only on the confirmation. **Changed, stated:** no `cancel` event to a stream that did not say it reads them (an older SDK would read it as a request); row 46 retired for a watcher task and a papaya table (no lock); PR 3a's receipt wait reads the stop record. **Both SDKs bump at release.** **Decided 2026-11-17, the maintainer, on #806's questions (built here, in the row):** each serve stream confirms only its own stop (the stream named at subscribe and on `rpc/respond`; `stream_required`, `not_your_stream` refused by name; `an_enveloped_call_reaches_one_stream_and_only_its_word_confirms`, `a_streams_confirmation_ends_only_its_own_registration`); the SDK never claims a stop it was not asked for (`CancelNotReceivedError` unless its stream received the `cancel` event; which also closes the older-node case). **Decided 2026-11-17, the maintainer, on #806's M4:** a call holds one cohort place however many streams it reaches — a caller's budget is the caller's — released when its last stream registration ends (`a_call_holds_one_cohort_place_however_many_streams_it_reaches`). **From the confirm round, fixed (in the row):** a `cancel` never held behind requests, the stream's window the node's own (C1); bridge ids the task's alone (C2); stream names 128 random bits (C3); an answer ends only its own stream's registration (C4). **Not built, stated:** in the row. | this PR |
| I4 (PR 4 of 4) — the soak, the figures; **the row not closed: the soak found a defect** | **Enumerated** (`git grep -n "provider_enforcement::check("`, `"gateway_rpc_call_with_mandate(\|gateway_rpc_call("`, `"cancel_at_door(\|cancel_mcp_call(\|fn cancel_call"` over `src`): the soak drives `rpc_rx` and the registered-tool loop, the `/a2a` and `/mcp` doors and the gateway's dispatch with a grant in slot 1, and all three cancel entries; it does not drive the SDK serve stream, the bridged loop, `llm.invoke`, a KV-only cancel, a cancel before the mint, an OIDC caller, a restart or a network. **Delivered:** 100 000 calls in 24 min 10 s over a gateway with no `[persistence]`, 50 000 cancelled while running, 20 000 under both slots, every one reconciled. — exit 14's four assertions each as the row quotes them, with bound 1 timed from the gateway's revocation to the provider's confirmed stop; 10³ in CI; exit 18's figures on the shipped code (`assess` 117.5 µs against the grant path's 78.5 µs, the mint 63 µs, its two durable writes 9.14 ms, the worst-case envelope at most 3 293 B of 8 192, computed, with 5 609 B of room for `ot` whatever its signatures), the spike's ledger row replaced; the memory per held window at the 64-byte term cap (a gateway 2.1 KiB a call, a provider 3.2 KiB a window: twice the counted bound, and `MAX_CALL_WINDOWS`' doc comment corrected). **Found, not fixed (§9 O10):** a cancel waits its turn at the gateway's WAL — one sync per synced append, in arrival order — and is not forwarded until it is on disk; over a `flush` gateway the soak fails at the collector's minute pass, and under any mode a cancel queues behind the mints in flight (the scope as #816's review corrected it); pinned by a test that fails today, ignored (at the time; un-ignored and passing since §9 O11 PR 1, #824). Four candidate fixes; **decided 2026-11-20:** (d), forwarding the cancel at once and holding only the acknowledgement for the disk, in its own PR after this one, then the soak re-run over a durable gateway under `flush` and the default before the row closes; WAL group commit its own row (§9 O11) before wave 1b. **Fixed, from the review:** a stopped call answered `not_running` (the guard's drop keeps the stop record before it removes the registration); the envelope test computed, not sampled. **Exits 9 and 18 amended by the maintainer, 2026-11-20,** to the measured 1 377 B and to the envelope as shipped (no DPoP proof travels to the provider, by I5's design), and met on that wording. **Found, a ledger row:** an authority never forgets a `grant:` scope. **Not built:** the row's closure — exit 14 is open; the row's other seventeen exits are indexed beside their evidence (*The row's exits beside their evidence*). **Decisions for the maintainer:** the fix for O10; whether exit 14 is re-run over a durable gateway before the row closes (this PR assumes yes); the CI soak running without `[persistence]` until then. |
| I7-S (PR 1 of 2) — a decision names what its decider saw | **The split, the maintainer's (D5, 2026-11-20):** PR 1 (this) is the rewrite; PR 2 is the replay (the spent-decision memory and its start fence), **not built**, and sets `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` `false` — **this PR leaves it `true`**, so a release stays blocked (PR 2 since built, next row). **Enumerated** (the scoping report's greps, re-run on `origin/main` 908a8d40: `git grep -n "decide_grant(\|revoke_grant(\|decision_actor(\|verify_signature(" -- src`; `git grep -n -i "sign_grant_decision\|signGrantDecision\|grant_decision_message\|grantDecisionMessage\|SignedDecision::from_parts" -- src mycelium-py/src mycelium-ts/src`; `git grep -n "GrantDecision::\|GrantDecisionBody\|gw_grant_decide" -- src`): the one decision route (`gw_grant_decide` → `decision_actor` → `grant_decision::verify` → `decide_grant`), the revoke route (block refused, `decision_shown_on_revoke`; its door is the separate revoke-binding PR), the `grant` fault class (`decide_grant` with no block: the self-checks apply, D2 does not — it is no route), and the signers: `sign_grant_decision(_graded)`, `ClientSigner::sign_grant_decision`, `SignedDecision::from_parts`, `Enrolment::sign`, both SDKs' message, signer and verbs. **Promises, each beside its test** (each seen failing first, one plant per promise, listed in the PR): *"the signature covers tool, resource, arguments_digest and the request's `expires_at_ms`, in one trailing block after the grade (`shown/1`, length-prefixed fields, a u64)"* — `grant_decision_message_shown`; `the_shown_decision_vector_is_the_same_in_every_language` in Rust, pytest and jest (one field altered or the block removed fails the pinned consent signature); *"a decision with no block keeps today's bytes"* — the vector's earlier cases unchanged (`git diff` of the fixture adds only the `shown` section) and still pass; *"`SignedDecision` gains an optional `shown` and a builder; `from_parts` keeps its signature"* — `.naming()`, its doc test; *"only the addressed node verifies; it refuses a consent-key decision without the block (`decision_shown_missing`)"* — `dev_names_what_it_showed_and_a_rewrite_after_its_second_read_is_refused`; *"`decide_grant` checks the record against itself for every decision, signed or not"* — `a_record_that_disagrees_with_itself_is_refused_signed_or_not`; *"compares the signed block field by field, byte-equal on the digest string, refusing `decision_names_another_request` with the field named, and counted"* — `a_record_another_member_rewrote_after_the_decider_read_it_is_refused_naming_the_field` (**a second member rewrites each field over gossip**; the evaluator never asked; `/stats` `grant_decisions_naming_another` = 5); *"a service decision that names nothing is refused by default, with the one-release opt-out, counted while used"* and *D4, a bearer's unsigned block compared the same way, one naming none following D2* — `a_decision_naming_nothing_is_refused_by_default_and_admitted_counted_under_the_opt_out` and the bearer case of the gossip test; *"`dev` signs the record's own digest string after checking it, so the §93 legacy form verifies"* (C2) — `dev_approves_a_request_recorded_under_the_legacy_digest`; *"the SDK verbs take the pending record and name its four fields; the id-only form kept, deprecated"* — `test_grants.py` (every deprecated call shape still posting, #820's review L1) and `grants.test.ts` (the record form, the deprecated ids-only form naming nothing, a record lacking a field refused before it is sent); an honest re-send of an answered decision after the request's window is `already_answered`, never `expired` (#820's review, M1) — `an_answered_decision_re_sent_after_the_window_is_told_it_was_answered`; *"the provider is unchanged; the feature page says why"* — `docs/features/grants.md`; *"the replay window is up to 900 s at default drift"* (C5) — stated on the grants page, `what-is-proven.md` and `deprecations.md` §123. **Not built:** the memory and the start fence (PR 2); a live SDK suite exercising a decision against a node (both live suites hold no grant test; the node-free stubs and the vector carry the SDK side); `grant_revoke` / `grantRevoke` taking a record (a revocation names no block, so nothing would be compared); the provider re-checking the decider (the provider trusts the issuer for the decider's half, by decision). **Mixed versions** read from the code (`deny_unknown_fields` on a v2.40.0 node), not run. |
| I7-S (PR 2 of 2) — the addressed node remembers the answers it gave | **Enumerated** (re-run on `origin/main` 6a622bb9): `git grep -n "decide_grant(\|revoke_grant(\|decision_actor(\|grant_decision::verify\|gd::verify(" -- src` — the decision route `gw_grant_decide` → `decision_actor` → `grant_decision::verify` → `decide_grant` (the gateway is the addressed node: `verify` refuses `not_addressed_here`; service deciders `token:` and consent deciders `consent:` share it), the revoke route `gw_grant_revoke` → `decision_actor` → `revoke_grant`, and the `grant` fault class calling `decide_grant` directly (`src/faults/grant.rs`, unsigned); `git grep -n '/issued"\|/refused"\|/revoked"' -- src` — the only writers of an answer are `decide_grant` and `revoke_grant` (the rest read: the pending lists, the stream, the status route, the agent's wait, the A2A watch, the collector); the restart: `GossipAgent::start`'s persistence block (`lifecycle.rs`), which folds the journal before any route serves, and the WAL replay of the KV (the answers come back, and the journal decides first). **Promises, each beside its test** (each seen failing first, one plant per promise, listed in the PR): *"a spent-decision memory at the addressed node that is not a deletable KV record"* — `a_decision_replayed_after_a_member_tombstones_its_answer_is_refused_and_counted` (**a second member tombstones each answer over gossip** — a signed issue's, a signed refusal's, a signed revocation's, a bearer's issue's; the issue, refusal and bearer-issue bodies re-sent are refused `already_answered`, nothing re-written; the revocation is re-stated (`…/revoked` written again, round 1 below); the evaluator asked once per answer and once for the re-stated revocation; `/stats` `grant_decision_memory.answered_off_record` = 3, `revocations_restated` = 1); *the memory survives a restart* — `the_memory_survives_a_restart_and_the_start_fence_holds_where_it_cannot_remember` (its first half: the replay after a restart over the journal refused, `remembers` true); *"with a start fence where it cannot remember"* — the same test's second half (a journal entry that does not decode: a signature from before the start refused `decision_predates_start`, counted; a fresh one after the fence admitted; the journal's answers still refusing) and `the_start_fence_stands_only_where_the_memory_cannot_remember` (no journal: fenced below `start + ahead`, not at it); *"its window to cover: the signature's admission span … bounded further by the signed expiry"*, the memory bounded and pruned — `held_until` (`http/grants.rs`) and `the_memory_is_bounded_and_pruned_past_its_window` (an answer not held at its bound; pruned at the doubling; the journal compacted, a reopen folding only what is held); *"`checkpoint_seq_held` reads `seq` … unverified, so a member's forged sequence ≥ 2 blocks an issue … the node's answer then rests on its own journal"* — `an_issue_reads_a_checkpoint_only_as_this_nodes_for_this_request` (a copied and a forged checkpoint read as absent, counted 2, the issue admitted; this node's own for the request's scope still `already_revoked`) and `an_issue_never_lowers_a_later_checkpoint` (re-posed with a checkpoint for its own scope); an answer whose KV write fails withdrawn, the retry admitted — `an_answer_the_disk_will_not_take_is_refused_and_the_request_stays_pending` and `a_revocation_the_disk_will_not_take_is_refused_and_the_retried_one_survives_a_wal_only_restart` (`src/agent/http/grant_tests.rs`, unchanged; they fail with the withdrawal planted out); *"the constant set `false`, its doc and the blocker's message corrected to every decider"* — `mycelium-core/src/tls.rs`, `scripts/check-release-blockers.sh` (its `--self-test` passes; `--release` no longer names it); *"the CHANGELOG note for released versions"* — `CHANGELOG.md` `[2.41.0]` § Security, naming v2.40.0 and v2.40.1 and what an operator does meanwhile; `deprecations.md` §186 (§185 held by #885). **Not built:** two gateways answering one request each remember only their own answer (the claim serialises one node's); a journal entry corrupted inside a complete frame is skipped and raises the fence; a node without `[persistence]` refuses signed decisions for up to `max_clock_drift_ms` after each start (the fence's cost, stated). A copy, garbage or a tombstone at `…/issued` still denies a revoke of that request (#819's residual; the journal holds no grant body); the grant lapses at its `valid_until` — stated in CHANGELOG [2.41.0] § Security, not closed by this row. **Review round 1 (#886), each beside its test, seen failing first:** *a journal that did not exist before the start remembers nothing* — `a_journal_deleted_with_the_wal_kept_remembers_nothing_and_the_fence_holds` (the reviewer's probe: the replay was `200`); *an unmarked memory fences everything* and *a journal created now does not remember* — `the_start_fence_stands_only_where_the_memory_cannot_remember`; *a withdrawal journaled only when the write cannot have reached the disk* — `an_answer_whose_durability_was_not_established_stays_on_the_journal_across_a_restart`; *a revocation never blocked by the memory* — `a_decision_replayed_after_a_member_tombstones_its_answer_is_refused_and_counted` (the revocation re-stated, `revocations_restated` = 1); *every bound capped at an hour* — `the_memory_is_bounded_and_pruned_past_its_window` (`CAPPED`); *held past `t + behind` and re-checked fresh under the claim* (finding 4) — `a_signature_at_the_edge_of_its_window_is_held_past_it_and_rechecked_under_the_claim` (`http/grants.rs`). **Confirm round (#886):** *a revocation is journaled best-effort, a failure counted and its records written* — `a_revocation_the_journal_will_not_take_is_written_all_the_same` (round 1 answered `503` with nothing written); *a gateway's first start fences signed issues* — `a_gateways_first_start_fences_signed_issues`; *the cap never below the admission span* — the prune test's `CAP` assertion; the replay corpus re-recorded to differ from `main`'s by the one wall read (re-records on this machine vary run to run — #887). |
| PEN 67762 — the registered arc (I7 and I2; no row closed) | **Enumerated** on `origin/main` 92bc6898: `git grep -n -E '32473\|CONSENT_GRADE_OID\|CA_GENERATION_OID\|_IS_PROVISIONAL\|provisional-consent-grade\|provisional-ca-generation\|mycelium_unstable_provisional_oids'` — 45 files: the constants and every reader and writer in `mycelium-core/src/tls.rs` (`tbs_walk`, `ca_generation`, `consent_identity`, `consent_identity_closed_by_provisional_oid`, `generate_ca`, `commit_successor`, `consent_cert_under`, `ca_cert_to_der`, and `CaCommitment::verify` — new since the original commit 20de632c, which predates PR 2b-1), the gate's callers in `src/` (`grant_decision.rs`, `lifecycle.rs`, `client_cert.rs`, `dev_consent.rs`) and `consent_key.rs`, the feature-gated tests (`succession_tests.rs`, `revocation.rs`, `ca_commit.rs`, `client_*_tests.rs`, `consent_decision_tests.rs`, `dev_consent_tests.rs`, `src/main.rs`, `tests/cli_json.rs`, `tests/dev_consent_cli.rs`), mycelium-core's `compile_error!`s, both `Cargo.toml`s, the `Makefile`, `ci.yml`, `release.yml`, the five scripts, and the docs; no companion, SDK or golden fixture names either arc. **The promises, beside what keeps each.** *"When the arc arrives, replace each OID, set its constant to `false`, and update its golden … in one PR"* (`RELEASING.md` § 2): `CONSENT_GRADE_OID` = `1.3.6.1.4.1.67762.7.1`, `CA_GENERATION_OID` = `1.3.6.1.4.1.67762.2.1`, both `…_IS_PROVISIONAL` `false` (`mycelium-core/src/tls.rs`); goldens `the_grade_extensions_oid_and_each_grades_der_are_pinned`, `the_registered_ca_generation_oid_and_its_encoding_are_pinned`. *"A shipped build that issues or reads a consent certificate still waits for the registered arc"* (I7, H2): met — `scripts/check-shipped-consent-refusal.sh` runs the release's binary and shows exactly four things: `tls issue --consent` exits 0 and the certificate carries `1.3.6.1.4.1.67762.7.1` and no `32473`; `doctor` over a configuration holding a `gateway_consent_principals` table exits 0 and prints `start(): would start`; the decision door answers a filler consent decision `403 not_the_decider` — the P-256 key read and the signature checked, which a closed gate (`422 consent_grade_oid_provisional`) never reaches; `dev consent key` exits 0 and writes under the home it was given (CI's Eve fleet job; **not run locally**, by rule). It does not show a consent decision admitted end to end by the shipped binary — that is the node-backed tests' (`src/agent/dev_consent_tests.rs`, now built without the feature). *"A shipped node still makes and reads no `caGeneration` root until the registered arc replaces the OID"* (I2's release rule): met — `tls_commit_in_the_binary_as_it_ships_commits_under_the_registered_arc` (`src/main.rs`, built without the feature), `tls_commit_as_json_matches_its_golden_and_carries_no_secret` (`tests/cli_json.rs`, the golden the N3 row left for this) and `scripts/check-shipped-ca-generation-refusal.sh` (CI only). *"No shipped binary writes or reads [the provisional OID]"* (H2), kept after the move as **the retired arcs fail closed in every build, whatever the features**: `a_consent_certificate_under_the_retired_arc_is_not_read_as_a_grade`, `a_ca_under_the_retired_arc_is_not_read_as_a_generation`, `a_commitment_to_a_successor_under_the_retired_arc_is_refused_by_name` (new: PR 2b-1's surface) in `mycelium-core/src/tls.rs`; after #919's review, a retired grade **beside** a registered one is refused and named too (never reinterpreted), two retired grades are named retired, a malformed grade under either arc is no consent certificate, and `consent_certificates_provisional` counts only a certificate whose chain verifies to the fleet CA, at the door and at the fold (`a_retired_arc_consent_certificate_is_counted_only_when_the_fleet_ca_issued_it`, `src/agent/client_cert_tests.rs`); `CaGenerationError` and `CaCommitError` are `#[non_exhaustive]`; tests that need no test switch (`succession_tests.rs`, `ca_commit_tests`, the consent module of `client_cert_tests.rs`, `dev_consent_tests.rs`' key tests, `tests/dev_consent_cli.rs`, the consent CLI tests) are built without the features; `RETIRED_CONSENT_GRADE_OID`, `RETIRED_CA_GENERATION_OID`, `CaGenerationError::Retired`. *"A release is blocked when a published artifact enables a provisional OID path"* (rev 0.36): kept unchanged; `scripts/check-release-blockers.sh --self-test` now also reads the tree and requires `--release` to print `no blocker` with no constant named. *"`id.ca_succession_committed` … held for PR 2b-4 and the PEN registration"*: the PEN half met, **not built** — PR 2b-4's. **Mixed versions (#919's review):** a v2.41.0 node reads a `67762.2.1` successor as generation 0, so every node must run v2.42.0 before a successor enters any node's roots or a `ca-commit.pem` is copied — stated in `deprecations.md` §196 and the CHANGELOG, and printed by `tls commit`; nothing enforces it. **Not decided, left to the maintainer:** whether `provisional-consent-grade`, `provisional-ca-generation` and `--cfg mycelium_unstable_provisional_oids` retire now that no OID is provisional; kept as test switches (the conservative choice), since they still expose the gate-closing switches and the consent test signer. **Fail-first:** each plant copied in, run, copied back and touched, run again (green): `CONSENT_GRADE_OID_IS_PROVISIONAL = true` — the grade golden and the blockers self-test (the tree warns) fail; `CA_GENERATION_OID_IS_PROVISIONAL = true` — the generation golden, the self-test and `tls_commit_in_the_binary_as_it_ships_commits_under_the_registered_arc` (refused) fail; `CONSENT_GRADE_OID` back at `32473.7.1` — the grade golden and the retired consent test fail; `CA_GENERATION_OID` back at `32473.2.1` — the generation golden, the retired CA test, the retired commitment test and the binary's commit test fail; `ca_generation`'s retired check removed — the retired CA test and the retired commitment test (read as generation 0: `WrongGeneration`) fail; `consent_identity_closed_by_provisional_oid`'s retired check removed — the retired consent test fails. The `tls commit` golden was not planted (new; it passed in both builds). **After #919's review:** the reader as committed at 59cd1114 with the new test — fails at *"READ: the registered grade beside a retired one"*; two retired grades not named — fails at *"two retired grades are named retired"*; a malformed registered grade named retired — fails at *"a malformed grade is not named retired"*; the door's count ahead of its chain check — fails with `ProvisionalConsentGrade` where `NotIssuedByTheFleetCa` was expected; the fold's count ahead of its chain check — fails at *"COUNTED: a self-signed certificate at the fold"* (1, want 0); each green once restored | #919 |
| §9 O11 (PR 1 of 2) — group commit in the KV WAL's writer | **Enumerated** (`git grep -n "append_sync\|append_acked\|append_inbound\|\.append(\|append_try\|wal.*\.sync()\|trigger_snapshot()\|poison_for_test\|hold_ownership\|\.shutdown().await"` over `mycelium-core/src`, `src`, `mycelium-*/src`): every producer and waiter, before and after, in #824's body; no caller changed. Each promise of the maintainer's decisions 1 and 2 of 2026-11-21 is quoted beside its code and test in §9 O11 (*PR 1, closed on evidence*). Fail-first: `concurrent_append_syncs_share_one_sync_and_none_is_acknowledged_before_it` (65 syncs on the writer before it, 2 after), `a_failed_sync_poisons_the_writer_until_a_snapshot_repairs_it`, `a_write_torn_inside_a_batch_fails_every_member_and_nothing_lands_behind_it`, `a_failed_sync_fails_and_counts_every_append_in_its_batch`, and `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog` (5.92 s, 399 times its 14.8 ms quiet write, before, 22.3 ms behind the pass against 18.0 ms quiet, release, 2026-11-21 after). No `floor_*` pin and no golden fixture changed. **Not built:** PR 2 (the reader under `flush`), O12. | #824 |
| §9 O11 (PR 2 of 2) — the inbound reader under `flush` stops awaiting a per-record sync; **row I4 closed** | **Enumerated** (`git grep -n "append_inbound(\|\.append_queued(\|wal\.append(\|\.append(sync_entry\|append_try(\|append_sync(\|append_acked(\|\.sync()\.await\|trigger_snapshot()"` and `"\.wal\.get()\|task_ctx\.wal\|ctx\.wal\b"` over `mycelium-core/src`, `src`, `mycelium-*/src`): the reader's appends — queued within a bounded lead shared by every reader since round 1 of the review, which found an unbounded lead could fill the channel and drop the node's own `append_try` writes — are `apply_inbound_then_append` (the `Data`, `SignedData` and anti-entropy arms) and the quorum-evidence write (inline for other kinds, changed; spawned for control kinds and `rpc.result` since B1's M4, unchanged); everything else, off the reader, unchanged with its reason, in §9 O11 (*PR 2, closed on evidence*) and the PR's body. Decision 3 of 2026-11-21 quoted beside its code and test there. Fail-first, with main's reader (dc3f3af0) planted back: `under_flush_the_reader_takes_another_origins_frame_while_a_burst_waits_for_its_sync` (and with each half alone), `under_flush_every_record_the_reader_applied_is_on_disk_after_its_batchs_sync`, `under_flush_a_writer_held_at_its_sync_holds_the_reader_at_its_bounded_lead_and_leaves_room_for_local_appends` (and against a non-blocking plant), `the_inbound_window_closes_at_enqueue_not_at_the_flush_ack` (updated). **Found by the enumeration, fixed:** quorum evidence the store refused at its cap was appended and gossiped (`quorum_evidence_the_store_refuses_at_its_cap_is_not_appended_or_gossiped`, seen failing first). No `floor_*` pin and no golden fixture changed; `deprecations.md` §207. **Exit 14 met under `flush`:** the 10⁵ soak, 32 min 45 s, bound 1 at 4 ms p50 and 16 ms max, every forward `stopped`, nothing dropped (2026-12-10, with the bounded lead); so **I4 is closed** (its exit index re-checked against the tree). **Not built:** O12; the stall default's re-measurement; PR 1's fault sweep through the writer. | #948 |

## 9 · Open items, tracked

Items found while building a row that the row does not own. Each names its home, what it changes, and why it waits.

- **O1 · The mandate/grant `arguments_digest` across languages** *(delivered in I3's PR 1; placed in I3 by the
  maintainer, 2026-11-09; found by #742's review, 2026-11-08)*. The digest a
  holder's possession proof and a grant's bound digest use is `serde_json`'s encoding in Rust
  (`gateway_authority::arguments_digest`), `json.dumps(sort_keys=True)` in Python (`a2a.arguments_digest`, `agent.py`) and
  JCS in TypeScript (`argumentsDigest`, `agent.ts`; since #744 `mandateArgumentsDigest`, the gateway's form but for
  floats). They disagree on exponent-form floats (`1e-5` / `1e-05` /
  `0.00001`, `1e16`, `1e21`). The failure is **closed**: a Python or TypeScript holder whose arguments carry such a float
  is refused (`BoundToOtherArguments` or a possession that does not verify); nothing is admitted that should not be.
  **Readers that change when it moves to RFC 8785**: the possession request and a grant's binding check
  (`gateway_authority`), the provider's possession check (`provider_enforcement`), a grant's bound digest where it is
  issued and listed (`state_machine`, `http/grants.rs`, `http/authz.rs`), the evidence envelope's digest
  (`action_evaluator`), and both SDKs. **Two points travel with it:** the large-integer rule I1's client signature
  adopted (an integer outside ±(2^53 − 1) refused, since JCS cannot bind it exactly), and a window — a grant issued
  before the change binds the old digest, so the change needs a release that accepts both or re-issues. **Home: I3**
  (decided by the maintainer, 2026-11-09), whose row lists it among its promises with the window and the large-integer
  rule. No code for it lands in I1.

- **O2 · A reply to a peer that restarted is lost until the sender notices** *(**closed on evidence 2026-12-26, below**; a
  transport defect found by I1's exit run, 2026-11-09; measured the same day)*. After the gateway's graceful restart, the
  provider's first reply to it
  is lost, so the `tools/call` times out at the gateway's 30 s bound, although `/stats` reports both peers and a write
  at the gateway reaches the provider.
  - **The window:** with the run's back-probe dropped, a call made 1 s after the forward probe timed out, and calls
    made after 2, 3, 5 and 10 s ran (`CLIENT_GRANT_SETTLE_MS`, local release builds, one run each). That is about the
    provider noticing the dead connection on its health tick (1 s on `eve_fleet_node`). The default
    `health_check_interval_secs` is 10 s, so a default fleet's window is inferred to be longer; not measured.
  - **Not the writer's idle bound** (the review's hypothesis): the provider's `writer_idle_timeout_secs = 5` changed
    nothing (two runs each way). Its health pings keep that writer busy, so the bound never fires.
  - **Consistent with:** the writer's own `Write to … failed; 1 frame(s) will be dropped during backoff`. A frame
    written into the connection to the peer's previous process is dropped, and an RPC reply is not resent.
  - **Reach:** this is the transport, not I1. Every reply a node sends to a peer that restarted, before it notices,
    is lost. The caller sees a timeout, which the substrate reads as delivery unknown. Whether the tool ran is not
    established here.
  - **Cost under a grant:** a timed-out call has spent the grant's use at the gateway, because a timeout is not one of
    the refusals that give it back.
  - **Home:** [issue #746](https://github.com/RichardTathata/mycelium/issues/746), filed by the maintainer, the
    transport's. Until it is fixed, `run_client_grant.mjs` probes a write each way before calling; the probe from the
    provider surfaces the dead connection. The probes narrow the window and do not close it: in the twelve release runs of
    2026-11-09, five first calls after the restart timed out after them (idle and loaded alike). The driver therefore
    holds a second grant issued before the restart, presented when the first call times out, and counts each such
    timeout (`o2_timeouts`).
  - **Stopgap:** #834 (2026-11-23) makes `a_gateway_crash_between_the_forward_and_the_sync_…` prove a write each way
    and ask for the sync again after the provider's restart, instead of betting on the first anti-entropy reply. It
    is a workaround, not a fix: the transport fix (after B1) reverts it.
  - **Closed on evidence (2026-12-26).** Three causes, each reproduced in process and seen failing first, and each fixed
    where it was: (1) a writer never read its socket, so the first frame after a restart went into the old connection and
    counted as written — it now watches for the peer's close; (2) a dial refused while the peer was down started a backoff
    of up to 7.5 s in which every frame was dropped — a frame addressed to the peer now dials again after about 100 ms, then
    at gaps that grow to a second; (3) a node that had just restarted, or a seed, had no route to its caller and dropped the
    reply — it now holds its own `Individual` frame up to 10 s for one, a request only while its caller waits. Measured at
    default settings: a call was lost for 1.8 to 7.8 s after a restart, and is now answered at once (twenty restarts each
    side). The first call to and from the restarted node is answered in fleets of two, three, four and six, with the others
    still holding connections to its old process or all backing off (`the_first_call_after_a_restart_is_answered_at_every_fleet_size`,
    `…_when_every_writer_backs_off`), and so under TLS, with its first signed write and across a rotation it missed
    (`src/restarted_tls_tests.rs`). A frame already written is never sent again
    (`a_request_the_old_process_ran_is_not_sent_to_the_new_one`), and one the relays have
    been given is not queued for the peer as well (`a_request_a_relay_delivered_is_not_run_again_when_the_road_heals`,
    `no_request_runs_in_two_processes_of_a_node_that_keeps_restarting`). #834's stopgap is reverted,
    and `run_client_grant.mjs` makes one call after the restart, under one grant, answered in six runs of six (2026-12-26,
    debug builds). **Not covered:** a frame written before the peer's close arrives, and one written to a host that lost
    power, which closes nothing: the caller times out, and neither frame is counted, since a node cannot tell what its peer
    read. The first call to a peer whose *host* was away, when every node's dials timed out: each leaves the frame to the
    others (`left_to_relays`) until one connects. And a peer that turns away only this node (#1198): one whose port refuses it,
    or that closes its connections, as at `max_connections` or `max_connections_per_source`. This node's calls to it, which went by
    relay in 2.x, fail for half a minute and more before they do (29 to 37 s measured with a health tick of 10 s, longer with a longer one, by how often they come); the time can start again when the writer is replaced. Under TLS too;
    only a peer that cuts the handshake off, as at its cap, costs one dial. And, under TLS in a fleet of four, the first
    call to a node back behind a port that stayed open while it was away (a proxy that accepts and closes), which #1198 is to mend. Beside it: the first
    call to a peer outside the forwarding set that has just restarted ends as `CalleeRestarted`, though nothing ran it, because the writer is given the frame
    under the last name it may have to go to relays with. A mend: give the writer the frame unnamed and the name beside it, written in only when it goes
    to relays. In a fleet larger than the forwarding set (eight at that size) a call to a peer in no node's
    set went by relay and was lost, half of the first calls to nodes that had just joined; it goes straight since #1194, but not with
    `group_aware_forwarding = false`. The evidence, with its bounds:
    [what-is-proven](../operations/what-is-proven.md#requests-and-replies-reach-a-restarted-peer).
- **O3 · Refusing an unsigned call from a certificate holder** *(**built 2026-12-20, closed on evidence below**, scheduled by the maintainer for v2.44.0; I1's "then refused"; `deprecations.md` §87, closed by §242)*. A `token:` principal with
  a client certificate on record calling without `cs` is counted (`gateway_actions_unsigned`, `provider_actions_unsigned`)
  and not refused (`deprecations.md` §87). The refusal waits a release in which the counters are visible, so an
  operator sees who would be refused before anyone is. **Home:** the release after I1's ships, as its own row; the
  maintainer's to schedule.
  - **Closed on evidence, promise by promise.** **Enumerated** (`grep -rn "client_sig::at_door" src` and, for the
    provider, `grep -rn "verify_received(\|note_at_provider" src`; then, for every door a `token:` principal acts
    through, `grep -rn "ae_preflight(\|gateway_preflight(\|decide_raw(\|gateway_rpc_call\(_with_mandate\)\?(\|call_as(" src`
    and the cancel and request doors, from #1063's review, S1): three doors read `cs` — `/mcp` `tools/call`
    (`http/mcp_bridge.rs`) and the A2A unary send and stream (`a2a.rs`), each through `at_door`; the provider's one
    place an unsigned call for a certificate holder was counted is `verify_received` (`gateway_caller.rs`), the receive
    boundary every request of the two kinds passes — the native tool loop (`mcp.rs`), the bridged MCP loop, `rpc_rx`
    (the A2A skills and every serve loop on it); the other `verify_received` callers (`llm.rs`, `emergent.rs`,
    `http/mesh.rs`) take neither kind. The LLM doors already refuse a signature (`client_signature_unbound`).
    - *"A `token:` principal with a certificate on record and no `cs`: counted … then refused"* — **refused** at each
      door before its preflight, `client_signature_required` (`CLIENT_SIGNATURE_REQUIRED`, `at_door`), so nothing is
      dispatched and no grant use is claimed (`the_mcp_door_carries_a_client_signature_refuses_an_unsigned_one_and_needs_an_issuer`;
      both A2A doors in `both_a2a_doors_carry_a_client_signature_and_the_skill_sees_it`); and at the provider, answered
      (not a replay), for `mcp.invoke` and `skill.invoke` (`an_unsigned_call_for_a_certificate_holder_is_refused_at_the_provider`).
      Each seen failing first on the window's code (the unsigned calls served; the skill reached by both), then passing.
      The first two were `…_counts_an_unsigned_one_and_needs_an_issuer` and `…_is_counted_at_the_provider`, the
      names §8's I1 rows cite.
    - *"on the evidence record where the door writes one"* (the maintainer's brief) — the doors write none for this
      refusal: it comes before the preflight, which writes the decision's record, as for the doors' other
      client-signature refusals (`client_signature_invalid`, `gateway_identity_issuer_unset`). Stated in §242.
    - *"A principal without a certificate on record is unchanged"* — the key-less control in both tests (an unsigned
      call from a named token that published no certificate runs; one for `token:fleet/auditor` admitted at the
      provider); a signed call and a request of another kind are admitted.
    - *The counters* — the precedent of §40 (row F's window counters kept "at zero, so a 2.x dashboard does not break
      on a missing key"), as O5 follows it: `gateway_actions_unsigned` and `provider_actions_unsigned` stay on `/stats`
      reading 0; the refusals are counted on `gateway_actions_unsigned_refused{kind}` and
      `provider_actions_unsigned_refused` (`mycelium_…_unsigned_refused_total{kind}`); the two `…_unsigned_total`
      metrics are no longer emitted.
    - *Callers:* the SDKs' `McpClient` and `A2aClient` sign every call when given a signer, and the shipped smoke that
      calls as a certificate holder (`examples/eve_weather/run_client_grant.mjs`) signs every call; the lib tests that
      called unsigned as one (`client_grant_tests.rs`) now sign as the SDKs do.
    - **Not built: the doors that do not read `cs`** (the maintainer's lead, #1063's review, S1: named, not extended in
      this row). A certificate holder still acts unsigned, uncounted, through the LLM doors (`/gateway/llm/call`,
      `/gateway/llm/stream`, which refuse a signature, `client_signature_unbound`, so a holder cannot sign there),
      `/gateway/federation/call` (`call_as`, no client signature; the partner holds no certificate for the principal),
      the cancel doors (`notifications/cancelled`, `tasks/cancel`), the grant request door, the KV, signal and raw RPC
      routes (`/gateway/rpc/call`, `/gateway/scatter`, `/gateway/overlay/emit_reliable`, `/gateway/mailbox/deliver`,
      `/gateway/shard/emit` refuse the two invoke kinds), a companion route calling `gateway_preflight`, **and every
      other gateway route** — none reads `cs`: among them the overlay, govern and consensus routes (lock, elect,
      `cross_group_propose`), `/gateway/schedules/*`, `/gateway/mcp/provide`, `/gateway/rpc/serve` and
      `/gateway/rpc/respond`, `/gateway/prompts`, `/gateway/capability/*`, and the companions' routers (tuple-space,
      blackboard) (#1063's review round 2, N1). Listed as *not refused* in §242 and on the feature page.
    - **Stated, not changed (S2):** "on record" is `ClientCertLedger::mark`, a floor only ever raised — enrolment is
      one-way; a node without `[persistence]` restarting while the record is hidden serves unsigned until anti-entropy
      (fails open, uncounted); a client not re-issued at a CA narrowing is locked out (fails closed). §242, the feature
      page and `docs/wiki/dev/owner-signed-records.md` say so.
    - D6's key-less principals (I1's *"a key-less principal: D6's window"*) are I5's, not this row. Independent review:
      #1063's.
- **O4 · A provider's refusal reached `/a2a` as a completed task** *(fixed in I1's PR 4, #745's review; found
  2026-11-09)*. Both `tasks/send` and the stream answered a provider's refusal `completed`, with the refusal's body as
  the artifact. The evidence journal recorded `Execution::Completed`. Both doors now read the provider's refusal body
  (`provider_refusal` in `a2a.rs`): a JSON-RPC error and a failed task, each naming the reason, recorded `failed`
  (`a_providers_refusal_is_a_failed_task_at_both_a2a_doors_and_on_the_record`).
- **O5 · Refusing the pre-I3 arguments digest** *(**built 2026-12-20, closed on evidence below** — the closure sits inside this item, not as a row of its own; scheduled by the maintainer on 2026-12-20 for v2.44.0; I3's window, `deprecations.md` §93, closed by §241; from #750's review)*. For
  one release a mandate bound to, or proved over, the older `serde_json` digest is honoured, and a standing request
  recorded with it is reused. Each match is counted, in memory, on `GET /stats`: `legacy_digest_matches`,
  `provider_legacy_digest_matches` and `agent_legacy_digest_matches`. A match at a gateway door or a provider is also
  named on its evidence record's `checked`. The release after
  removes the legacy form:
  - `legacy_arguments_digest`'s use in `digest_forms` and `recorded_digest_matches`;
  - `DigestForm::Legacy`;
  - the counters.

  A mandate on the older form is then refused `BoundToOtherArguments` or as a possession mismatch.
  **Home:** the release after the one that carries I3's PR 1, as its own row. The maintainer schedules it. It outlives
  I3's closure. **Watch before it lands:** all three counters (gateway, provider and agent) at zero on every node,
  and no `checked` match in the evidence journals. The counters reset on restart; the agent's wait writes no evidence
  record, so read its counter over a period longer than a grant's window, with no restart in it.
  - **Closed on evidence, promise by promise** (the enumeration: `git grep -n "legacy_arguments_digest\|DigestForm\|legacy_digest\|digest_forms\|recorded_digest_matches\|LEGACY_DIGEST"` over `src`, `mycelium-*`, both
    SDKs, `tests` and `docs`; the SDKs compute no legacy digest, so neither changes. The readers: `digest_forms`,
    through `assess_arguments_at` — every gateway door's preflight (`http/authz.rs`, so `/mcp`, `/a2a`, the LLM doors
    and the federation call), the provider (`Provider` point there, and `reassess_arguments` in
    `provider_enforcement.rs`), the agent's wait (`state_machine.rs`); `recorded_digest_matches` — the request door's
    reuse (`http/grants.rs`), the agent's wait's reuse (`state_machine.rs`) and `dev`'s `PromptRecord::find`
    (`dev_consent.rs`, which said it would drop the form when the nodes did); and the issue door
    (`http/grants.rs`), which compared the record's digest byte for byte and never recomputed it, so it still issued a
    grant on a pre-I3 request — a grant that could only be refused at use)):
    - *"`legacy_arguments_digest`'s use in `digest_forms` and `recorded_digest_matches`"* — removed: both hold the
      RFC 8785 digest only (`src/agent/gateway_authority.rs`). `legacy_arguments_digest` itself stays, called by no
      verifier, for the possession vector's `legacy_digest_cases` and an exporter joining records across 2.40.0.
    - *"`DigestForm::Legacy`"* — **retired in place, not removed:** `#[deprecated(since = "2.44.0")]` and never
      produced. On the 2.x line a public type does not change shape (`deprecations.md`, the one compatibility rule);
      §59's `PolicyViolation::ApprovalTimedOut` is the precedent. On the `3.0.0` ledger.
    - *"the counters"* — the three atomics, every increment and `mycelium_legacy_digest_matches_total` removed; the
      evidence record's `checked` no longer names a match (`no_record_names_a_match_on_the_legacy_digest`). **Kept for
      one release, reading 0:** the `/stats` fields `legacy_digest_matches`, `provider_legacy_digest_matches`,
      `agent_legacy_digest_matches` and the three `ExecutionAuthority` methods (`#[deprecated]`, returning 0) — the
      precedent of §40, where row F's window counters stayed "at zero, so a 2.x dashboard does not break on a missing
      key". `MandateBinding::with_legacy_digest` is `#[deprecated]`; the crate-private `LEGACY_DIGEST_CHECKED` is removed.
    - *"A mandate on the older form is then refused `BoundToOtherArguments` or as a possession mismatch"* — at a
      gateway door and a provider, bound to the older form (proved over either) `BoundToOtherArguments`, bound to RFC
      8785 and proved over the older form not established
      (`a_grant_binds_the_jcs_digest_and_a_pre_i3_grant_is_refused`); at `/mcp`, end to end, a grant bound to the older
      form refused and nothing run, and a request recorded with it not reused
      (`a_request_asked_before_i3_is_not_reused_and_its_grant_is_refused_at_the_door`); the agent's wait writes a new
      request rather than reuse the old one, and a grant bound to the older form is refused at the provider
      (`the_agents_wait_does_not_reuse_a_request_asked_before_i3`, asserting the refusal names the binding); `dev` refuses the record
      (`dev_refuses_a_request_recorded_under_the_legacy_digest`,
      `a_record_whose_arguments_do_not_hash_to_its_digest_prompts_nothing`). Each seen failing on the window's code,
      then passing.
    - **Added in review (the lead's decision, 2026-12-20, #1066 round 1):** the issue door refuses an issue on a record
      whose shown arguments hash to no RFC 8785 digest it names, `409 arguments_unverified` — the name `dev` uses — so a
      person does not approve a grant that can only be refused at use; withheld or cut arguments are not checked there.
      Counted (round 2, the lead's): `/stats` `grant_issues_arguments_unverified`,
      `mycelium_gateway_issues_arguments_unverified_total`, a warning — asserted by the door test, seen failing first
      with the field absent.
      Both end-to-end tests assert it, each seen failing first on the round's first head (`200`). With the pre-I3
      request no longer issued, their door and provider refusals are driven by the wait's own grant re-bound to the
      legacy digest and re-signed by the node's key — a grant as this node issued it in the window.
    - **Not built:** nothing of the row. The `/stats` fields and the deprecated items leave at a later release or 3.0.
      Independent review: the PR's.
- **O6 · Refusing an unsigned grant decision** *(built 2026-12-25, #1068 PR 3, #1166, released in v2.46.0; I3's "an unsigned decision body
  counted then refused", `deprecations.md` §95, §259)*. A decision or revocation without `signed` is refused `403
  decision_unsigned`, whichever scope the bearer holds, at the one check both routes share (`decision_actor`,
  `src/agent/http/grants.rs`), before the request is read; counted under its code as every refusal on authority is, and
  recorded in the evidence journal where an action evaluator is attached. *Tests:*
  `a_signed_decision_relayed_under_grant_relay_is_the_signers` (an unsigned issue, refusal and revocation each refused
  and counted, nothing written) and `src/agent/grant_refusal_evidence_tests.rs` (the record). `grant_decisions_unsigned` stays on `/stats` at zero, and
  `mycelium_gateway_decisions_unsigned_total` is no longer emitted (§40's precedent). It was counted from v2.40.0.
  - *Surfaces:* `gw_grant_decide` and `gw_grant_revoke`. The `grant` fault class calls `decide_grant` directly, with
    no gateway and no signature, and is unchanged.
  - *Who it stops:* a supervisor known only through OIDC or a positional token, and any supervisor at a gateway without
    `[tls]` or `gateway_identity_issuer`. Each needs a client or consent certificate.
  - **The fence first (#1068 PR 1, built, released in v2.45.0; `deprecations.md` §249).** With every decision signed, the start
    fence would have stopped every issue for the drift bound after each start of a gateway that cannot remember. A
    signed issue on a request this process minted after its start, under this start's tag, naming exactly what was
    minted, is now admitted past the fence and counted (`fence_lifted_minted_here`). **Not built:** a request created
    on another node (an agent on a member, decided at a gateway elsewhere) stays fenced for the drift bound after the
    gateway's start where it cannot remember; closing it needs the requesting node to sign its request. The
    eve-fleet smoke signs its treasurer's decisions and revocation, and fails if the gateway counts one unsigned
    (PR 2, 2026-12-25). The refusal is PR 3, above.
- **O7 · The private Cedar adapter's re-pin on I3** *(delivered 2026-11-12, private #34, merge `7491e61`, head
  `56b7798d`; I3's exit "the Cedar re-pin with a refusal case", moved when I3 closed)*. The private adapter pins the
  substrate by release tag only; v2.40.0 is the first tag carrying I3. Its three promises:
  - *"moves the pin"* — both `mycelium` and `mycelium-core` at `tag = "v2.40.0"`, the lockfile resolving to
    `d974fc76`, `check-pin.py` passing.
  - *"runs the adapter's `ae_contract` suite at it"* — `the_shipped_cedar_adapter_meets_the_contract`: every case,
    two refused at load (the public suite's `accepts_refusal_at_load` cases, `fleet_limit_past_the_seat_cap` and
    `fleet_window_past_the_horizon`, whose bounds the adapter shares with the substrate), none declined. The
    agreement test with the reference evaluator accepts a refusal at load on exactly those cases, asserting the
    adapter's `BuildError::FleetCounter`.
  - *"adds a refusal case: a signed grant decision whose decider the Cedar policy does not permit, refused with the
    decider, not the relay, as the actor"* — `o7_a_signed_decision_the_policy_does_not_permit_is_refused_as_the_deciders`,
    a real node with the Cedar adapter through the grant decision route: a decision signed by a decider the policy
    does not name, carried by a `grant:relay`-only bearer, answers `403 authority_not_established`; its evidence
    record's subject is the decider and its `relayed_by` the relay; the permitted decider's relayed decision is
    admitted under its own name, and no record names the relay. The policy also permits the relay, so a substrate
    keyed on the relay fails three ways. **Seen failing first** by editing the pinned substrate checkout so the
    route's actor was the relay — the adapter never sees the relay, so it cannot be planted there.

  Found on the way: the private lockfile had carried `rustls-webpki` 0.103.15 (RUSTSEC-2026-0382) since the v2.36.0
  re-pin and `rustix` 1.1.4 (RUSTSEC-2026-0486); both bumped to the public v2.40.0 lockfile's versions. The private
  repository's scheduled audit had failed on every run since 2026-09-27 (the action could not open its issue, and later runs failed on a Search validation error), so
  the advisory, reported daily from 2026-10-21, read as that permanent red. Replaced in #34 by `cargo audit --deny
  warnings` over every tracked lockfile, as this repository's `audit` job runs it. The public release was not
  affected.
- **O8 · I4's constraint on I2's succession** *(**closed 2026-11-12** by I2's row revision, rev 0.18, now that exit 4
  **enforces** both statements on I2's side; from #766's review M7, 2026-11-12)*.
  - **The first is enforced.** A provider does not narrow while any gateway it has seen sign is unanchored under the
    successor. It waits, widened, and names each one (the maintainer's decision, 2026-11-12).
  - **The one exception** is the operator's audited acceptance of named gateways (`tls succeed --narrow
    --accept-unanchored`). An accepted gateway's cancels fail open for at most its `call:` window, as stated.
  - **The second is enforced too.** A succession window not longer than `GRANT_TTL_CAP_SECS` + 2·skew +
    `max_drain_secs` is refused.
  A `call:` mandate and its checkpoints are verified against the issuing gateway's node key. A cancel from a gateway
  still anchored only under the old CA cannot be verified at a provider that has narrowed, so the work runs to its
  `call_mandate_ttl_secs` window. I2's row must state two things:
  - every gateway is anchored under the successor before any provider narrows;
  - `call_mandate_ttl_secs` (at most `GRANT_TTL_CAP_SECS`) is shorter than the succession window.

  **Closes** when I2's row records both, on I2's side.

- **O9 · The provider decides on a unit principal the node can prove it speaks for** *(**not built; not buildable
  until the maintainer decides it**; recorded 2026-11-18 when `wire-check` learned the hosted-capability shape, where
  the maintainer chose the check's side (A) for this release and this row (B) as a follow-up)*.
  - **Today.** A provider with enforcement on decides a member's direct call — a hosted capability's
    `cap.invoke/{ns}/{name}`, or any protected kind sent unframed — for the actor `node:{sender}`
    (`provider_enforcement::check`), and a member's own mandate travels in an envelope that names `node:{self}`
    (`rpc_call_with_mandate`). A unit file's `principal` is not that actor: a `[[rule]]` whose actor is a unit's
    principal admits nothing at that door, and `wire-check` says so (`node-decided edge`, an **error** by the
    maintainer's decision of 2026-11-20, a warning from 2026-11-18 until then;
    `docs/operations/what-is-proven.md#wire-check-reads-a-hosted-edge-as-its-provider-decides`). So a hosted
    capability can be opened to a node or to every member, and not to "the worker unit, wherever it runs".
  - **Who promises what (Promise Theory).** Today the calling node promises its own identity — its key signs its
    frames and its certificate names it — and the provider assesses that promise itself. A unit principal on a
    member's call would be a statement about *another* agent: which declared unit the node runs. A provider that
    took the node's word for it would be trusting a claim, not assessing a promise, and any member could make it.
    (B) therefore needs the node to **prove** that it speaks for the unit — a binding the unit's authority signed
    and the provider verifies for itself (who signs it, what it binds to the node's key, how it lapses and is
    revoked, and what a provider does when it cannot assess it: fail closed) — rather than the provider trusting
    what a node says about a unit.
  - **Decisions it needs before it is buildable:** who may bind a unit principal to a node key (the CA at issue,
    an operator's signed record under the owner-signed rule, or a grant), where the binding lives and how a
    provider learns its revocation, whether a rule may then name a unit principal at every provider door or at the
    hosted-capability door alone, and what `[authority]` and `wire-check` read once it exists. None is made.
  - **Does not:** change what a node's identity is, or let a rule name a unit on the strength of a declaration.
  - **Home:** this plan, after wave 1b; it meets I7 (the developer's identity) and CR29 (a gateway door for a
    hosted capability outside the `tool` namespace), which decide the same call for other callers.
- **O10 · A cancel waits its turn at the WAL: one sync per synced append, served in arrival order** *(**closed
  2026-11-21 for the provider's stop** by the maintainer's chosen fix (d), in §9 O10's own PR — evidence below, under
  *Closed on evidence*; the disk half stays open as O11; found by I4's soak, 2026-11-20, as "a cancel waits behind the
  gateway's collector"; its scope corrected by #816's review the same day)*.
  - **The mechanism** (by reading; the reviewer confirmed it). The WAL's writer takes one record at a time and syncs
    it when the append asks (`append_sync`, any mode) or, under `sync_mode = "flush"`, for every append. A revoke and
    a mint are required-sync writes (`kv_set_requiring_sync`): durable first — no store entry, no frame — and
    `call_cancel::cancel` and `cancel_at_door` await the revoke before they forward. **The provider's stop is
    therefore held, not only the gateway's acknowledgement.** The one exception: the revoke offers the checkpoint to
    the gateway's own authority and sweeps before the write, so work admitted on the gateway node itself stops at once.
  - **Its scope — not the collector, and not every durable gateway.** Under `flush`, any burst of WAL appends holds a
    cancel: the collector's minute pass (which deletes everything past its floor at once — how the soak met it), an
    application's writes, inbound gossip (`append_inbound` awaits an ack a record). Under any mode, required-sync
    writes queue behind each other. `SyncMode` defaults to `Async`, under which the collector does not hold a cancel.
    This PR first wrote "a gateway with `[persistence]`" and "the collector" everywhere: too broad and too narrow.
  - **Measured** (#816's reviewer's runs — release, the same machine and day, load average 6 to 100, one run each, not this PR's author's): ahead of one revoke: nothing, 4.2 ms; the collector's 1 000 deletes, 5.5 s under `flush` and 15 ms under `async`; 1 000 plain owned writes, 5.9 s and 4.5 ms; 100 concurrent mints, 0.64 s under `flush`; 300 concurrent mints, 1.72 s under `flush` (the mints themselves 2.5 s p50) and 1.25 s under `async` (1.9 s p50). A 4 000-call durable soak under `async` passed across two collector passes, with
    bound 1 at 224 ms p50 and 653 ms max (4 ms and 27 ms with no persistence) and a mint's two writes at 1.17 s p50.
    This PR's own runs were all under `flush`: the pinned test (8 ms quiet, 13.7 s behind 1 000 deletes in release,
    4.3 s in debug) and the soak's failures.
  - **Exposure already released in v2.40.0** (read at the tag by the reviewer, **not run**): no collector and no mint
    there, but the same queue serves a grant's revocation (`{key}/checkpoint` then `{key}/revoked`, `write_record_durable`), grant issue and refusal records, the single-use `consumed` marker and the door's use marker, `KvHandle`'s required-sync writes, and consensus's accepted, committed and lease appends. On a `flush` node each waits behind any burst; on any node, behind
    each other.
  - **What no run met:** the writer's inline threshold snapshot (10 000 appends by default; the soak sets 1 000 000),
    and the collector's own cost — a synchronous pass on a runtime worker checking about three signatures a pair for
    every own `call/` record each minute.
  - **The candidates — each with what it closes** (the reviewer's table; the choice, below):

    | Fix | Closes | Leaves open | Touches |
    |---|---|---|---|
    | (a) pace the collector in bounded batches | the collector's stall, if a batch waits for the WAL to drain and not for a timer | every other burst under `flush`; mints behind mints; a sync a record still, about 45% of the disk at the soak's rate | exit 12's *"collected at the first collection past the floor"* |
    | (b) the collector's deletes are not synced one by one | the collector's stall under `flush`; a lost tombstone is collected again | as (a) | `flush` comes to mean every *acknowledged* append; no ack changes meaning |
    | (c) group commit in the WAL's writer | the family: the collector, inbound bursts, concurrent mints and revokes, consensus appends — a cancel waits a sync period or two | the inline snapshot; the evidence journal's writer, which has the same shape; the collector's CPU | *"a WAL ack is a durability claim"* holds only if each ack of a batch follows that batch's sync and a failed sync fails all of them; `Sync`, `TriggerSnapshot` and `Shutdown` end a batch; recorded sim traces re-recorded |
    | (d) forward the cancel beside the durable write, hold only the acknowledgement for the disk | the provider-side delay, for every burst, without touching the WAL | the acknowledgement's own wait; the mint's | reverses a stated decision — `CancelRefusal::NotDurable`, *"stands in this process only, and is not forwarded"*; exit 11 promises the disk before the cancel is *acknowledged*, not before it is forwarded |

    The reviewer's view, recorded as a view: (c) is the fix, (b) a stopgap that would leave O10 open, and (d) the
    only one that separates the provider's promise from the gateway's disk.
  - **Who promises what.** The gateway promises that an acknowledged cancel is on disk (exit 11) and that its own
    records are collected (exit 12). The provider promises to stop on a revocation it holds. Today the gateway's
    first promise is kept in a way that withholds from the provider what its own promise needs: the revocation waits
    for the disk before it is sent at all. (d) asks whether the gateway may tell the provider what it has decided
    before it can prove it kept the record — a statement about its own decision, which is the gateway's to make.
  - *Evidence in the tree:* the soak's failures over a `flush` gateway
    ([ledger](../operations/what-is-proven.md#call-cancel-behind-collector)). The pinned
    `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog` measures the revocation reaching disk,
    which (d) does not change: it is **O11's** test (#816's confirm round, R2).
  - **Decided 2026-11-20 (the maintainer): (d).** The gateway forwards the cancel at once and holds only the caller's
    acknowledgement for the durable write; if the write then fails, the call has still been stopped and the caller is
    told the cancel was not durable (the rule *"stands in this process only, and is not forwarded"* is reversed). Its
    own PR, after #816; then exit 14's soak re-run over a durable gateway under `flush` and under the default, and
    only then is I4 closed. (a) and (b) are not taken. (c) is O11. *Home:* that PR.
  - **What that PR must add, test first** (#816's confirm round, R2): during a `flush` burst ahead of the revoke (the
    collector's pass, or plain owned writes), **the provider's stop arrives inside bound 1 while the caller's
    acknowledgement still waits for the disk** — the test that (d) passes and today's code fails. The disk-latency
    test pinned here is O11's, not its.
  - **The crash bound that PR must state and test** (#816's confirm round): under (d) the forwarded revocation is not
    yet in the gateway's KV — the required-sync write applies it only after its sync — so a gateway that crashes
    before the sync has no record of the revocation after its restart; the provider holds it only in memory (the hold
    and the window, D-4: nothing persisted); and after a **provider** restart, a call re-presented inside its window
    is admitted again and is not refused `revoked`, since no KV record exists to read. The bound: such a cancel lasts
    as long as the provider process that holds it, and at most to the call's window. The caller is told the cancel
    was not durable, so the bound is announced, not silent; the PR's test crashes the gateway between the forward and
    the sync, restarts the provider, and shows the re-presented call admitted, as stated.
  - **Closed on evidence (2026-11-21, §9 O10's PR; `deprecations.md` §124).** Each promise recorded above, beside what
    delivers it; every test in `src/agent/call_cancel_tests.rs`, CI (the strict `compliance,a2a` line).
    - *"The gateway forwards the cancel at once and holds only the caller's acknowledgement for the durable write"* —
      `call_issuer::begin_revoke` (no await: signed, held as issued, offered to the gateway's own authority and swept)
      and `finish_revoke` (the required-sync write); `call_cancel::cancel` joins the forward and the write and answers
      once both are done; `cancel_at_door` spawns the forward first and awaits the write. **Enumerated** (`git grep -n
      "call_issuer::revoke\|begin_revoke(\|finish_revoke(\|revoke_call(\|cancel_at_door(\|cancel_mcp_call(\|fn
      cancel_call\|forward(&\|cancelled_before_sent(" -- src`): `cancel_call` → `cancel`; A2A `tasks/cancel` and MCP
      `notifications/cancelled` (via `cancel_mcp_call`) → `cancel_at_door`; `cancelled_before_sent` (the dispatch, for a
      call never sent: nothing to forward, both steps at once); `revoke_call` (the tests' entry). No other path reaches
      `forward`. A grant's revocation (`http/grants.rs`) is a different record and is not forwarded; unchanged.
      `the_forward_goes_out_while_the_durable_write_is_held_at_every_door`: with the revoke's write held at a gate, the
      call stops at the provider through each of the three doors while the cancel is unanswered and the gateway's KV
      holds the first checkpoint; released, each answers and the record is the revoking checkpoint. Seen failing with
      the old order planted back (`running_count 1 (wanted 0)`).
    - *"During a `flush` burst ahead of the revoke, the provider's stop arrives inside bound 1 while the caller's
      acknowledgement still waits for the disk"* — `under_flush_the_providers_stop_beats_the_acknowledgement_behind_a_burst_of_writes` (as built in #821; renamed by #824 to `under_flush_the_providers_stop_beats_the_acknowledgement_while_the_revoke_write_is_held`)
      and, under the default mode behind concurrent mints, `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`
      (since #824, one test per mode with the revoke's write held at its gate — `under_flush_…` and
      `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_while_the_revoke_write_is_held` — group
      commit drains a burst in a sync or two, so a burst no longer holds the disk; §9 O11's review, S1):
      each burst sized from a calibration of the disk to about 3·*F*; asserted by structure — the stop inside *F*, the
      acknowledgement not yet given when it is seen (a 3x ratio, first asserted, was dropped by #821's CI: on a loaded runner it failed with the promise kept). **Seen failing first on main at
      7e9486f7:** the stop 2.89 s after the cancel behind 271 writes (the same instant as the acknowledgement), and
      behind 200 mints after the acknowledgement. Figures on the [ledger](../operations/what-is-proven.md#call-cancel-behind-collector).
    - *"If the write then fails, the call has still been stopped and the caller is told the cancel was not durable"* —
      `a_cancel_the_disk_refuses_still_stops_the_call_and_cancel_call_says_not_durable` (`Err(NotDurable)`, the call
      stopped, the provider's `stopped` counted, the gateway's KV at the first checkpoint),
      `a_notifications_cancelled_the_disk_refuses_still_stops_the_call` (`202`, stopped),
      `a_tasks_cancel_the_disk_refuses_is_refused_keeps_the_task_and_still_stops_the_skill` (`-32603`, the task kept,
      stopped). All three seen failing first on main (the call ran on).
    - *The crash bound* — `a_gateway_crash_between_the_forward_and_the_sync_leaves_no_record_and_a_restarted_provider_admits_the_call_again`:
      the forward sent and the write held, the call stops; the cancel's task is dropped before its write (its caller
      gets **no answer at all**) and the gateway shut down with its exit snapshot sabotaged, so only its WAL survives;
      after its restart its KV holds the first checkpoint, not the revoking one; the provider restarts, and the
      envelope presented again inside its window is admitted and runs; a cancel asked again is written durably
      (`NotForwarded`) and the KV stops the call. Seen failing with the old order planted back.
    - **Found in the build, fixed:** at `/a2a` the stop's own answer could complete the task before the cancel removed
      it, so the cancel answered *"task already completed"*. **Corrected by #821's review (F1):** the first fix left
      every answer during the cancel unrecorded, so a call that *completed on its own* in that window was answered
      `canceled` and its result lost. Now `TaskReservation::complete` parks the answer on the call's handle and the
      cancel decides by the provider's answer to the forward (`CallSink::forwarded_class`), **three ways (#821's
      confirm round, which found the two-way rule calling a stop whose answer was lost a completion)**: `Stopped` —
      the stop's, the task cancelled; `NotRunning` — completed, its result recorded, the cancel `-32002`; anything
      else, a lost answer among them — **unknown**: the answer recorded as the task's result, the cancel `-32603`,
      neither *canceled* nor *completed*. `a_stop_whose_forward_answer_is_lost_is_answered_unknown_never_completed`
      (the reviewer's probe 1: the forward delivered, its answer lost, the write held), seen failing on 3276b116
      (`-32002`).
      `a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept` (the reviewer's
      probe: write held, forward suppressed, the skill completing in 2 s), seen failing with the first fix planted
      back (`canceled`, `tasks/get` `-32001`); the stop's-answer case stays pinned by the door and NotDurable tests.
    - **Found by #821's CI (2026-11-21), not O10's and not fixed — the forward's place on the connection:** a cancel-forward travels on the same connection as the gateway's gossip and is delivered in order behind it. Behind a burst of *gossiped* writes the provider's stop waits for the frames ahead of it to be received and applied: on the CI's Linux runner (debug) 15 718 plain writes held it 24 s; here, with the burst gossiped, the stop came 2.04 s after the cancel, as the provider had applied 12 550 of the 15 718 burst keys, and with the same burst on the gateway's WAL alone, in 13 ms. The provider in that test has no `[persistence]`, so this is connection order, not a WAL sync. O10's tests therefore load the gateway's WAL alone; the collector's tombstones and an application's writes are gossiped, so the end-to-end stop behind such a burst also waits on the connection. A candidate row of its own for the maintainer (a forward ahead of queued gossip, or on its own path); not built here. **It became §9 O13** (below; decided 2026-11-22, where #824's run showed the forward not only delayed but dropped). *Checked after §9 O11's PR 2 (2026-12-10): still accurate.* It was measured on a provider with no `[persistence]`, which that PR does not touch; on a `flush` provider the reader no longer adds a sync per frame to the wait, so what remains is this connection order (and, past a full WAL queue, its backpressure).
    - **Found in the build, fixed by §9 O11's PR 2 (2026-12-10, `deprecations.md` §207):** under `flush` the gateway's
      connection reader awaited the WAL for each inbound record (`apply_inbound_then_append`), so the provider's answer
      to the forward could wait behind the same burst: in the `flush` run the receipt was `DeliveryUnknown` though the
      call stopped in 160 ms. The reader now queues the record and goes on. The `flush` O10 test, since #824's review a
      test with the gateway's revoke write held at its gate rather than a burst, still accepts `Stopped` or
      `DeliveryUnknown` (a loaded machine can miss the forward's window; never a negative).
    - **From #821's review, F2 and F3:** `cancel_call` refuses a cancel the disk will not take with a new
      `CancelRefusal::NotDurableForwarded { class, error }` carrying the provider's answer (asserted in
      `a_cancel_the_disk_refuses_still_stops_the_call_and_cancel_call_says_not_durable`, seen failing with `NotDurable`
      planted back); its forward runs on a task of its own, so a dropped future stops neither the forward nor its count
      (`a_dropped_cancel_call_still_forwards_and_counts_the_providers_answer`, seen failing with the forward joined to
      the future), and what dropping does to the durable write is stated on `cancel`. `cancelled_before_sent` keeps both
      steps together (it has nothing to forward). The A2A door's `-32603` keeps the task so it can be cancelled again;
      it reads as working in `tasks/get` until `A2A_TASK_TTL` (300 s).
- **O11 · WAL group commit** *(both PRs delivered — PR 1 #824, released in v2.41.0; PR 2 #948, released in v2.43.0; **closed on evidence 2026-12-10**; a row of its own by the maintainer's
  decision of 2026-11-20, from O10; **before the wave 1b release**)*. The WAL's writer commits what is queued under one sync, so no synced append waits for a
  sync per record ahead of it — the cause O10's (d) works around for a cancel, and what still holds a mint, a grant's
  revocation, the use markers, `KvHandle`'s required-sync writes and consensus's appends behind each other (and, under
  `flush`, behind any burst). **The invariants it must keep** (#816's reviewer): every acknowledgement in a batch is
  sent only after that batch's sync; a failed sync fails, and counts, every append in its batch; `Sync`,
  `TriggerSnapshot` and `Shutdown` end a batch, so *"everything before this is durable"* still holds; recorded sim
  traces are re-recorded. Unchanged: the on-disk format, and *"apply, then hand to the WAL"*. Not covered by it: the
  writer's inline threshold snapshot, and the evidence journal's writer, which syncs one record at a time the same
  way (`src/agent/journal.rs`). *Evidence it must pass:* `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog`
  (`src/agent/call_soak_tests.rs`, `#[ignore]`: it fails today (at the time; un-ignored and passing since §9 O11 PR 1, #824) — a revocation on disk at about 700 times the quiet
  write behind 1 000 deletes), un-ignored. *Home:* this item, in two PRs (below).
  - **Scoped 2026-11-21, and corrected against the record.** Two statements above do not hold, by reading: *"recorded
    sim traces are re-recorded"* — none needs it (`scenario-a-wal-snapshot` drives `wal_append` and `do_snapshot`
    directly, and the `x9` and `y2` corpora hold no WAL effect, their fleets' writers being outside the kernel); a
    recorded **choice** is needed instead, for how many messages the writer drained. And O10's candidate (c) does
    not *"close … inbound bursts"*: the connection reader awaits each record's ack under `flush`
    (`connection.rs` `apply_inbound_then_append`, and the quorum-evidence write), a serial producer that group commit
    does not batch. Two gaps the record did not list: a failed `WalMsg::Sync` neither poisoned the writer nor went
    through the sim seam (a bare `sync_data()`).
  - **Decided 2026-11-21 (the maintainer), each as recommended:**
    1. **PR 1 (O11-1): group commit in the writer, with no batching window.** The writer drains what is queued
       (capped at 4 096 records or about 4 MiB), writes the batch in **one** write, syncs once, then acks every
       record; a failed write or sync fails and counts every record in the batch and poisons the writer; `Sync`,
       `TriggerSnapshot`, `Shutdown` and the test poison end a batch; the threshold snapshot runs at the end of a
       batch. Callers still apply first and then enqueue, so the apply-to-append window is not widened — which is
       why #602's caller-side batching was removed and why this, behind the channel, differs.
    2. **A failed `WalMsg::Sync` poisons the writer** and goes through the seam: a behaviour change,
       `deprecations.md` §170.
    3. **PR 2 (O11-2): the inbound reader stops awaiting a per-record sync under `flush`**, the quorum-evidence write
       (`connection.rs`, the `append` beside `apply_and_notify` for a quorum-evidence record) included — the next PR.
       Only it, with the 10⁵ soak re-run under `flush`, closes I4's exit 14.
    4. **The journals' one-fsync-per-record writers become their own row, O12** (below), in wave 1b; not built here.
    5. The engineering defaults (the caps; the snapshot at a batch's end; no window setting) are accepted.
  - **Follow-up, not built:** `PEER_WRITE_STALL_DEFAULT_MS` (1 140 s, `config.rs`) is 1.5 × the worst chunk's apply
    at one fsync per entry under `flush`; after O11-2 that figure falls, so it is to be **re-measured and decided
    in its own PR** (a default change, the maintainer's) — **now §9 O18**, buildable (2026-12-17). Unchanged by PR 1, whose reader still syncs a record at a time.
  - **PR 1, closed on evidence (#824).** Each promise of decision 1 and 2, beside what delivers it (all in
    `mycelium-core/src/persistence.rs` unless named):
    - *"drains what is queued (capped at about 4 096 records or 4 MiB)"* — `wal_writer_task` through
      `sim_seam::chan_drain`, `BATCH_MAX_RECORDS`, `BATCH_MAX_BYTES` (keys and values); `a_batch_stops_at_its_record_and_byte_caps`.
    - *"writes the batch in one write"* — `write_batch`, one `fs_write_all` of the concatenated frames;
      `a_drain_is_a_recorded_choice_and_a_lone_append_records_none` (five appends, one `write_all` in the trace).
    - *"syncs once, then acks every record"* / *"no ack is sent before its batch's sync"* — `commit_batch`;
      `concurrent_append_syncs_share_one_sync_and_none_is_acknowledged_before_it` (65 required-sync appends, two
      syncs — **65 on the writer before it**, seen failing first; the second sync held at a gate, no answer sent).
    - *"no ack changes meaning; the on-disk bytes are unchanged"* — `a_batch_writes_the_same_bytes_as_its_records_written_one_by_one`;
      the `floor_*` tests and `golden_fixture_replays_every_released_on_disk_format` pass with no pin changed.
    - *"a lone write produces the same bytes and the same trace"* — `a_drain_is_a_recorded_choice_and_a_lone_append_records_none`
      (one `write_all`, one `sync_data`, no drain choice).
    - *"a failed write or sync fails and counts every record in the batch and poisons the writer"* —
      `a_failed_sync_fails_and_counts_every_append_in_its_batch` (seen failing first: the writer before it had
      written one of the five), `a_write_torn_inside_a_batch_fails_every_member_and_nothing_lands_behind_it` (seen
      failing first: the tear fell in the first record, `["t/first"]` on disk).
    - *"`Sync`, `TriggerSnapshot`, `Shutdown` and `PoisonForTest` each end a batch"* — the `Boundary` arms;
      `each_boundary_message_ends_a_batch` (cannot fail on the writer before it, which took one message at a time).
    - *"the threshold snapshot runs at the end of a batch"* — the loop's check after `commit_batch`;
      `probe_concurrent_append_sync_across_threshold_snapshots_loses_nothing` and
      `regression_writer_threshold_snapshot_right_after_ack_keeps_write` unchanged and passing.
    - *"callers still apply first and then enqueue"* — no caller changed (the rule-1 table in #824's body);
      `the_inbound_window_closes_on_every_exit_and_an_abandoned_one_is_a_dropped_append` unchanged.
    - *"a failed `Sync` poisons the writer … route it through the seam"* — `write_batch`'s sync is `fs_sync_data`
      for a `Sync` too; `a_failed_sync_poisons_the_writer_until_a_snapshot_repairs_it` (seen failing first: the
      writer carried on and the next `Sync` and append succeeded).
    - *"a recorded choice for how many messages the writer drained"* — `chan wal/drain`;
      `a_replay_that_drains_a_different_batch_diverges`; the inventory row (`replay-nondeterminism-inventory.md` §2.3).
    - *Evidence it must pass:* `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog`, un-ignored
      and passing (22.3 ms behind the pass against 18.0 ms quiet, release, 2026-11-21; 5.92 s, 399 times its 14.8 ms quiet write, on the writer before it, the same machine and day).
    - The bursts re-measured, `the_wal_bursts_ahead_of_a_revoke_are_measured`: on
      [the ledger](../operations/what-is-proven.md#call-cancel-behind-collector).
    - **Not built here:** O11-2 (the reader), so I4's exit 14 stays open; O12; and the scoping note's §5.3 item —
      the storage fault sweep (`a_fault_at_any_storage_effect_leaves_the_acknowledged_record_recoverable`) extended
      to a run **through the writer** with a multi-record batch (it still drives `wal_append` and `do_snapshot`
      directly).
    - **Found by #824's CI (2026-11-21), decided 2026-11-22: group commit lets a gateway flood its own gossip queues.** Before it each mint waited for its own sync, so its records were gossiped one at a time; now thousands of concurrent mints finish together. Measured (debug, `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`, probes removed afterwards): 11 295–13 030 mints finished within about 1 s, and the gateway dropped 15 741–17 936 gossip frames on its own full queues (932–2 089 of them before the cancel's forward was emitted; the provider dropped none, no outbound stall). The forward was queued every time, but in 4 runs of 9 it went unanswered — receipt `DeliveryUnknown`, acknowledged at the forward's 5 s timeout — and the provider applied nothing for about 22 s, then caught up at once and stopped at 24–25 s: the revocation reached it by anti-entropy (30 s by default). Which hop lost the queued forward is not established. **Not a WAL defect; the cancel's answer is the maintainer's option A (2026-11-22):** the gateway retries the cancel's forward until it is answered or the call's window ends — its own PR, merged before #824. **Option A was not enough** (#826's review, §9 O13, `#call-cancel-forward-resent`): on this PR rebased over it (2026-11-30, debug, Apple M2 Max, the machine shared with other builds, load 5 to 76) the test passed 14 runs of 30, the stop 0.11 to 7.4 s after the cancel and about 1 s in most passing runs; with #838 (B1 PR 2, the cancel-forward on the control lane) merged on top, 20 of 20 (load 14 to 70), the stop 13 to 583 ms after it, every round conclusive; on `origin/main` (no group commit), 10 of 10 (load 5 to 8; this PR at that load passed 8 of 10, its stops 0.28 to 3.5 s), about 11 ms behind 494 to 737 mints. **Since #824's review (S1) that the forward does not wait for the disk is tested with the gateway's revoke write held at its gate, in both modes** (`under_{flush,the_default_mode}_the_providers_stop_beats_the_acknowledgement_while_the_revoke_write_is_held`); the mints test is kept as §9 O13's flood test (B1's T1b, the forward on the control lane, #838): on #824 rebased over #838 (2026-11-30, debug, Apple M2 Max, load about 6) it passed 10 runs of 10, each round 0 conclusive, the stop 229 to 453 ms after the cancel behind 10 358 to 12 678 mints, the lane sending the forward once. **The consequence, open (§9 O13; #824's review):** group commit turns N concurrent required-sync writes into one outbound gossip burst — before it, each was gossiped once its own sync returned — and that burst can fill the gateway's outbound shards and peer-writer channels, delaying or dropping best-effort signals and gossip frames generally (dropped gossip is repaired only by anti-entropy). #838 moves only the cancel-forward and its reply to the control lane; every other best-effort Individual signal still shares the path. Not fixed here. The same flood drops other gossip, repaired by anti-entropy as designed. The `flush` O10 test no longer holds the disk with a WAL-only burst (group commit drains it in a sync or two): it holds the gateway's revoke write at the `hold_revoke_writes` gate.
    - **From #824's review (2026-11-21):** *(the timing pin below is superseded by the second review's sync count,
      next bullet)* the pinned test's quiet write is now the least of five (one sample was a
      758 ms spike, which made the allowance 7.6 s against the 3.6 s the reviewer's planted-out writer measured) —
      with group commit planted out (`BATCH_MAX_RECORDS = 1`) it fails, 4.13 s against 3.9 ms (1 057×), and restored
      it passes three runs in three (6.9 to 9.3 ms against 3.7 to 4.6 ms; release, 2026-11-21);
      `gossip_wal_append_failures_total` counts members, not batches; the byte cap's wording made exact; the
      reviewer's five witnesses adopted (`async_acked_members_wait_for_a_later_members_sync`,
      `a_sync_ending_a_failed_batch_is_err_with_every_member_and_poisons`, `a_record_over_the_byte_cap_is_a_batch_of_one`,
      `exactly_the_record_cap_queued_makes_one_batch`, `appends_queued_after_a_shutdown_are_never_acknowledged_ok`).
    - **From #824's second review (2026-11-30):** S1, the default-mode O10 test ran behind a 10⁴-mint gossip flood
      rather than the disk; the disk half is now a test per mode with the revoke's write held at its gate (seen
      failing with the old order planted; ten runs of ten each, restored), and the mints test stays as §9 O13's
      flood test, passing on the control lane once #838 merged (10 of 10 on the rebased head). M1, a poisoned writer's empty drain was unrecorded and
      its refusal records no file effect, so the replay read the next batch's drain count as its own and hung; a
      poisoned writer now records every drain (`a_poisoned_batch_that_drained_nothing_replays_without_a_later_batchs_drain`,
      seen failing first: the replay timed out). M2, `gossip_wal_syncs_total`'s reading holds under `flush` only. A
      first record over the byte cap now reports its batch ended by the cap (test telemetry). And the pinned test,
      `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog`, failed the strict `compliance`
      line once on a loaded machine (635 ms behind the pass against 9 ms quiet; reproduced in 6 of 12 copies run at
      once, 350 to 545 ms, then not in 24 more): its one timed sample against the least of five quiet ones measured
      the disk's stalls. It now counts the syncs the cancel waited behind (`WalHandle::syncs_run`, test builds only)
      and allows three: 1 or 2 in 34 runs, loaded and not; 850 with group commit planted out (`BATCH_MAX_RECORDS =
      1`). Inferred, not shown in a failing run: the stall was the disk's latency on one or two syncs.
  - **PR 2 (2026-12-10), how it builds decision 3.** Under `flush` the connection reader (`apply_inbound_then_append`)
    and the quorum-evidence write in the signal arm **queue the record to the WAL writer with a blocking send, keeping
    backpressure, and do not await its per-record acknowledgement** — whose result was already discarded. Apply, then
    WAL, unchanged; no receipt changes. The variant d2 — await the last record of each frame, so the reader runs at most
    one frame ahead of the disk — is **not taken, decided 2026-12-10** (the coordinator, under delegated authority):
    `Data` and `SignedData` frames carry one record each, so d2 would behave as main did for gossip bursts, which are
    O11's actual failure. The cautious variant chosen instead is the **bounded lead** (below). The evidence of a
    control kind or of `rpc.result` stays on B1's M4 path (its `append` spawned off the reader), unchanged.
  - **PR 2, closed on evidence.** Each promise of decision 3 and of the build above, beside what delivers it:
    - *"stops awaiting a per-record sync under `flush`"* / *"queue the record … with a blocking send"* —
      `WalHandle::append_queued` (`mycelium-core/src/persistence.rs`; under `flush` `tx.send(Append { ack: None, .. })
      .await`, under `async`/`os` exactly `append`), called by `append_inbound` (the `Data`, `SignedData` and
      anti-entropy arms through `connection::apply_inbound_then_append`) and by the quorum-evidence write
      (`connection.rs`, the signal arm). `under_flush_the_reader_takes_another_origins_frame_while_a_burst_waits_for_its_sync`
      (`src/lib_tests.rs`: a test stands in for the writer and answers nothing; a signal, 64 records and another
      origin's record on one connection all reach it, in apply order, **none carrying an ack**, and the last is
      applied) — seen failing first with main's reader (dc3f3af0) planted back, both appends awaited: *"poll_until timed out after 10000ms"*.
    - *"the quorum-evidence write … included"* — the same test, with each half planted back alone: the inbound append awaiting its ack alone, and the evidence append awaited alone, each *"poll_until timed out after 10000ms"*.
    - *"do not await its per-record ack"* — `under_flush_every_record_the_reader_applied_is_on_disk_after_its_batchs_sync`
      (`connection.rs`: with the writer held at a sync, the reader applies and queues all 200 records; released, they
      are one batch under **one** sync, two syncs in all, and a replay of the directory holds every one) — seen failing first with main's reader planted back (*"the reader waited for a sync: 1 of 200 applied while the writer was held"*);
      `the_inbound_window_closes_at_enqueue_not_at_the_flush_ack`, updated (the record carries no ack, the append
      returns unanswered) — seen failing first (*"under flush the inbound append no longer waits for an ack"*: the record carried one).
    - *"keeping backpressure"*, **within a bounded lead** (round 1 of #948's review) —
      `under_flush_a_writer_held_at_its_sync_holds_the_reader_at_its_bounded_lead_and_leaves_room_for_local_appends`
      (`connection.rs`: the writer held at a sync, the reader takes the lead's 512 records of a 1 024 channel and the
      one it cannot yet queue, its window open, and no more; a local `append_try` then finds room and nothing is
      dropped; released, all 1 300 reach the disk) — seen failing first with the lead planted out, the send unbounded
      as at #948's first head (*"a local append was dropped behind the readers' un-synced records: 1025 applied,
      dropped_appends 1"*), with main's reader planted back (*"1 of 1300 applied"*: held at its ack, by the disk) and
      against a plant that queues without blocking (`append_try`: *"1300 of 1300 applied … dropped 276"*);
      `the_inbound_lead_is_given_back_after_the_sync_and_when_the_writer_is_gone` (the reader resumes once the batch
      syncs, observed by structure; a gone writer's dropped messages give the lead back, so a waiting reader is
      answered, not stranded).
    - *The bounded lead's promise* (the coordinator's decision of 2026-12-10, round 1): every reader takes one unit of
      `WalHandle`'s inbound lead — a `tokio::sync::Semaphore`, not a lock, so no lock-order row — before its blocking
      send; the unit travels with the record (`WalMsg::Append::lead`) and the writer drops it with the batch's member
      only after that batch's sync, its failure or its refusal while poisoned, or with the channel if the writer is gone.
      Sized to half the writer's channel, so the readers' un-synced records cannot fill it and the node's own
      `append_try` writes — `kv_set`, the mailbox, the state machine, `http/kv`, the overlay, `kv_persist` and
      consensus's ballot and release records — keep their room; before it, one reader could fill the channel behind a
      stalled writer, each such write was dropped, and `dropped_appends`, which never resets, left `replica_sync::answer`
      `Failed` for the life of the process. The node's promise to its local writers is that headroom; its reader's
      promise to its peers becomes *synced within a bounded lead*. A reader that reaches the lead waits, counted
      (`inbound_lead_waits`, `gossip_wal_inbound_lead_waits_total`). The test hook `hold_appends_under` now holds this
      path too, so the `flush` lane storm's held evidence still holds the provider's reader as its doc says.
    - *"apply, then WAL"* — no caller's order changed: `apply_inbound` before `append_inbound`, and the evidence's apply
      before its append, as before; the window still closes at the enqueue.
    - *"every applied inbound record is synced"* — the writer's `commit_batch` syncs any `flush` batch holding an
      append before it answers a member, and counts and poisons on a failure for every member, ack or none (PR 1's
      `a_failed_sync_fails_and_counts_every_append_in_its_batch` holds two fire-and-forget members); the on-disk test
      above.
    - *"no receipt changes"* — no `floor_*` pin and no golden fixture changed; nobody read the reader's ack. **Nothing
      read the pause as durability** (checked): the quorum evidence is read from the store (`quorum_persistent`,
      `warm_quorum_from_layer1`), and a replica-sync claim is made only by `sync()` on the same channel behind the
      record (`replica_sync::answer`).
    - *Evidence it must pass:* the 10⁵ soak over a `flush` gateway — **passes** (2026-12-10, with the bounded lead: 10⁵ calls in 32 min 45 s, bound 1 at 4 ms p50 and 16 ms max, every forward `stopped`, nothing dropped; the lead never reached, the soak's being 2 000 000) (I4, exit 14).
    - **Rule 1, the enumeration** (`git grep -n "append_inbound(\|\.append_queued(\|wal\.append(\|\.append(sync_entry\|append_try(\|append_sync(\|append_acked(\|\.sync()\.await\|trigger_snapshot()"`
      and `"\.wal\.get()\|task_ctx\.wal\|ctx\.wal\b"` over `mycelium-core/src`, `src`, `mycelium-*/src`, tests
      excluded): the reader's own appends are `apply_inbound_then_append` (three arms) and the evidence write (two
      paths: inline for other kinds, changed; spawned for control kinds and `rpc.result`, unchanged); every other
      inbound effect on the store is off the reader — signal handlers' deliveries are `try_send`s, and consensus
      (`append_sync`), replica-sync (`sync()`), the gateway's HTTP writes, the receipt verbs (`append_acked`,
      `kv_set_requiring_sync`) and the snapshot (`trigger_snapshot`, the writer's own threshold and timer) run on their
      own tasks or in the writer, unchanged; `kv_persist`'s and `ops`' local writes are `append_try` or awaited by their
      own callers, unchanged. The control lane's connections are read by the same `handle_connection`. The
      `mycelium-blackboard` and `mycelium-tuple-space` WALs are their own and not on this path. Under `async`/`os`
      `append_queued` is `append`, so nothing changes there.
    - **Found by the enumeration, fixed here:** the evidence write applied with `apply_and_notify` and then appended and
      gossiped whatever the store answered, so evidence refused at the live-entry cap was on the WAL (a restart replayed
      it) and gossiped as this node's write — the sibling of ER43's S1(b), which the reader's other arms already kept.
      Now neither; `quorum_evidence_the_store_refuses_at_its_cap_is_not_appended_or_gossiped` (`src/lib_tests.rs`) —
      seen failing first with the evidence written whatever the store answered (*"evidence the store refused reached the WAL: ["o11/fill", "sys/quorum/o11.capped/127.0.0.1:9103", "o11/fill"]"*).
    - **What `flush` now means on the receive path:** every applied inbound record is synced, by the writer's batch;
      the reader no longer pauses for each, so a `flush` node may apply and forward frames before the records ahead of
      them on that connection are on its disk, within a **bounded lead** shared by every reader — half the writer's
      channel, 20 000 records by default, each held until its batch has synced — so the other half stays free for the
      node's own `append_try` writes (`deprecations.md` §207; round 1 of #948's review).
    - **Not built here:** O12; `PEER_WRITE_STALL_DEFAULT_MS`'s re-measurement (its follow-up, above); PR 1's not-built
      item (the fault sweep through the writer).
- **O12 · The evidence and identity journals sync one record at a time, on a runtime worker** *(a row of its
  own by the maintainer's decision of 2026-11-21, from O11's scoping; **both halves built**: the disk off the runtime's workers
  (#1160), and one sync for what waits together (2026-12-27, `gather` and `Writer::append_all` in `src/agent/journal.rs`;
  measured on [what-is-proven](../operations/what-is-proven.md#journal-group-commit)). **Open:** isolating the answer tail, and
  exit 17's bound)*. As it was found: `src/agent/journal.rs`'s
  writer — the evidence journal, the identity journals (`identity/client-certs`, `identity/revocations`), the
  grant-use ledger, the rights ledger, the effects ledger, `knowledge/durable.rs` and the mandate epochs — writes
  and `fdatasync`s each record before the next, with blocking `std::fs` calls inside `tokio::spawn`, so every sync
  also holds a runtime worker for its length. #816 measured I4's answer phase (the stop confirmed to the caller
  answered) at 81 ms p50 and 1.63 s max on a gateway with **no** `[persistence]` — not the KV WAL — and attributed it to
  the journals without isolating it. Exit 17 (*"the requester is answered within bound 1"*) is not asserted.
  - **The row, in order:** isolate the answer tail (is it the journal's sync, and which journal); then group commit
    in the journal's writer — the drain-and-sync shape of O11, with `Rewrite` ending a batch as `TriggerSnapshot`
    does, sequence numbers still assigned in order inside the writer so the evidence hash chain is unaffected, and
    `ACK_TIMEOUT` (5 s → `DeliveryUnknown`) and `QUEUE_DEPTH` (1 024 → `Saturated`) re-read against it — with the
    I/O moved to a dedicated thread or `spawn_blocking`; then, if the maintainer wants it, exit 17's requester bound
    asserted. It does not block O11. *Home:* this item.
- **O13 · A cancel-forward lost on the gateway's own outbound queues** *(**open**: option A built 2026-11-22 and shown
  to remove the anti-entropy tail but not to keep bound 1 behind the gateway's own flood (#826's review); option B decided 2026-11-22 and built as B1 (#832, #838: the cancel-forward and its reply on the control lane), T1b 10 of 10 on #824 over #838; open on bound 1 under load in CI (#883, #868) and for every other best-effort signal behind the gateway's own flood (`gateway-own-flood.md`, PR 1 #865 built); O10's candidate row *"a cancel queued behind gossip on one
  connection"*, found by #821's CI, becomes this item)*.
  - **The consequence, open (§9 O13; #824's review):** group commit turns N concurrent required-sync writes into one outbound gossip burst — before it, each was gossiped once its own sync returned — and that burst can fill the gateway's outbound shards and peer-writer channels, delaying or dropping best-effort signals and gossip frames generally (dropped gossip is repaired only by anti-entropy). #838 moves only the cancel-forward and its reply to the control lane; every other best-effort Individual signal still shares the path. Not fixed here. **A client's call request lost this way, found by #864 (2026-12-01):** the mints test's `running_count 0 (wanted 1)` in a round started behind the previous round's flood was the call's `mcp.invoke` request dropped at the gateway's shard hand-off to its full writer to the provider, never retried, the client told `timeout` (unknown) 30 s later — pinned by a probe, 3 of 8 runs under load. **Decided 2026-12-01 (the maintainer), [`docs/design/gateway-own-flood.md`](../design/gateway-own-flood.md):** option (C) — first the gateway learns its own drop (B-ii: a node's own RPC request waits for room at the target's writer up to its timeout, else `not_sent`, `-32028`; PR 1, closing #864), then it paces its own flood (A1, `control-lane.md` Appendix A's row, after O11-2). The provider's replies (PR 2) and every other best-effort signal on the path stay open until A1.
  - **Measured on #824** (WAL group commit, which makes the mints fast enough to flood the gateway's gossip): the test
    `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints` failed 4 runs of 9;
    behind about 12 000 concurrent mints the provider's stop came about 25 s after the cancel, the receipt
    `DeliveryUnknown`. The gateway's own outbound queues drop frames when full, by design: 932 to 2 089 dropped when
    the forward was emitted, up to about 18 000 by the end; the provider dropped none. The forward is an ordinary
    best-effort Individual signal on that path (`emit_signal` returned `true`), and the provider got the revocation
    only when anti-entropy repaired the dropped records (about 25 s; its interval 30 s).
  - **The hop, pinned by one probe** (2026-11-22, #824's head `a7b64223`, five runs, debug, Apple M2 Max; printing
    at `dispatch_gossip_try_send`, the shard's dequeue, `run_gossip_shard`'s hand-off to the peer writer, the writer's
    backoff drop and the provider's `rpc_rx`): in the one failing run (15 851 mints; the stop 26.1 s after the
    cancel) the shard queue took the forward and **the shard's hand-off to the peer writer dropped it — the writer's
    channel full** (`ChanVerdict::Full` in `send_to_peer!`, `src/agent/tasks.rs`). In the four passing runs the
    hand-off took it and the provider received it 0.82 to 1.09 s later, behind the gossip already queued on the
    connection (the stop 0.99 to 1.32 s after the cancel): delayed, not lost. No drop at the shard queue or in the
    writer's reconnect backoff.
  - **The options:** (A) the gateway re-sends the signed revocation on a short bounded interval until the provider
    answers or the call's window ends, and counts the re-sends; (B) a lane of its own for control signals (a priority
    queue, or a path past the gossip shards); (C) state the anti-entropy bound as the promise.
  - **Decided 2026-11-22 (the maintainer): (A).** The gateway keeps its promise — the provider hears of the cancel
    within bound 1 — by its own effort. (B) is deferred, to be decided later on evidence from the re-send counters.
    (C) is not taken.
  - **Changed by §9 O14 (2026-12-01), in the open:** the schedule below is now 500 ms doubling to 30 s — **three
    attempts inside *F* = 2 s, not four**, four while the receipt waits, not ten — and `MAX_CANCEL_FORWARD_ATTEMPTS` is
    16, not 24; a re-send is the same signed envelope, which a provider that verified it answers from its own answer.
    The text of this bullet is O13's as built.
  - **Built (this row's PR):** `call_cancel::forward` sends an attempt at once and again every
    `CANCEL_FORWARD_RETRY_MS` (500 ms: four attempts inside *F* = 2 s, ten while the receipt waits) until any attempt is
    answered; each attempt waits `CANCEL_FORWARD_TIMEOUT_MS` (5 s) for its own answer, so the attempts overlap and a
    provider still waiting up to 1 s for its work to end is not cut off. Once the receipt is settled the gap doubles
    from 1 s to `CANCEL_FORWARD_RETRY_CAP_MS` (30 s, the anti-entropy interval's order); `MAX_CANCEL_FORWARD_ATTEMPTS`
    = 24 reaches about 305 s, past the default 300 s window. No attempt after the first is sent once the gateway reads
    the call's window as ended (`valid_until_ms` + 2·skew, `reassert`'s test), and the forward stops at once, its
    attempts dropped, when the node begins to shut down. Timers through `sim_seam` (`sleep_ms`, `mono_instant`).
    **The caller's promise is unchanged:** the receipt is the first answer within 5 s, else `DeliveryUnknown`, never a
    negative; an answer after that is counted (`answered_after_receipt`) and the receipt stands. Counted: `GET /stats`
    `call_cancel_forwards` (`attempts`, `retries`, `answered_first`, `answered_on_retry`, `answered_after_receipt`,
    `unanswered`); `mycelium_gateway_call_cancel_forward_attempts_total{attempt}`,
    `mycelium_gateway_call_cancel_forwards_total{outcome}`. **Enumerated** (`git grep -n "CANCEL_RPC_KIND\|forward(&\|cancel_at_door(\|call_cancel::cancel(\|fn cancel_call\|revoke_call(\|cancel_mcp_call(\|call_issuer::revoke(" -- src`): `forward` has two callers, `cancel` (`GossipAgent::cancel_call`) and `cancel_at_door` (A2A `tasks/cancel`; MCP `notifications/cancelled` through `cancel_mcp_call`), both on the retry; `cancelled_before_sent`, `call_issuer::revoke` and `revoke_call` send nothing. The test helper `forward_from` sends the kind directly, once.
  - **Replays are harmless:** a repeat is the same signed checkpoint; `hold_call_revocation` finds the window held
    (`registered` unchanged), the offer is idempotent, and the answer is read from what the provider holds (the stop
    record: `stopped`). `a_repeated_cancel_forward_is_answered_from_what_the_provider_holds_and_changes_nothing`.
  - **What it does not change:** a forward that is delayed, not dropped — queued in order behind the connection's
    gossip (the four passing probe runs, about 1 s; #821's CI, 24 s behind 15 718 gossiped writes) — is not made
    faster: a re-send queues behind the same frames. Only (B) would. The re-send counters say how often each happens:
    `answered_on_retry` and `answered_after_receipt` count forwards whose first attempt (or its answer) was lost or
    slower; a provider that waits for its work to end draws re-sends with nothing lost, so `retries` alone overstates.
  - **Evidence** (`src/agent/call_cancel_tests.rs`, CI's strict `compliance,a2a` line):
    `a_cancel_forward_whose_first_sends_are_dropped_is_sent_again_and_stops_the_call_inside_bound_1`,
    `a_repeated_cancel_forward_is_answered_from_what_the_provider_holds_and_changes_nothing`,
    `no_cancel_forward_is_sent_past_the_calls_window_or_after_shutdown`, and the schedule's unit test
    `the_resend_schedule_fits_bound_1_and_ends_past_the_default_window` (`src/agent/call_cancel.rs`). **Seen failing
    first:** with `MAX_CANCEL_FORWARD_ATTEMPTS` planted to 1 (one send, as main does), the dropped-sends test (*"the
    call stopped at the provider while the revoke write was held"*: one attempt, unanswered) and the repeat test (the
    receipt `DeliveryUnknown`); with the window test planted out of `forward`, the bound test (14 attempts, the forward
    never ending); with the shutdown arms planted out, the bound test (*"3 attempts sent while the gateway shut
    down"*). Restored by copy and `touch`; all four pass, and `agent::call_cancel` passed five runs of five (32 tests).
  - **#826's review (2026-11-22), measured:** ten bounded runs of the mints test on #824's head `52f5559f` with this
    row's code (debug, 14 057 to 15 696 mints): every receipt `Stopped`, none waited for anti-entropy (4 of 9 did
    before), and the provider's stop at 0.011 to 3.42 s — inside *F* in 5 of 10, the test passing 4 of 10; the PR's own
    CI failed it too. A re-send takes the first send's path, through the shard's queue behind every frame already
    there and into the same writer channel: under a sustained flood it has the first send's odds of being dropped,
    and once taken waits about 1 s behind the queue. **The re-send turns lost into late; late is often more than
    *F*.** Bound 1 behind the gateway's own flood needs option B (or a re-send that bypasses the shard and the
    writer's queue): put to the maintainer, not built here.
  - **Fixed from that review:** **F1** — re-sends took the provider's confirm-wait permits (64), and a re-send without
    one was answered `stop_requested` at once and could settle the receipt ahead of the first attempt's waited
    `stopped`; the provider now joins a repeat to the answer in progress for the same `(issuer, scope)`
    (`call_cancel::serve`, `provider_joined`), so a repeat is answered what the first attempt is and takes no
    permit. Chosen over the gateway holding back a re-send's `stop_requested`: the provider is the agent whose answer
    it is, and one question gets one wait whoever asks it how often; the gateway would have to guess whether its
    first attempt arrived. **F2** — forwards were not deduplicated per term; now one runs per term
    (`call_cancel::forward_once`): a cancel while the term's forward still waits for its receipt joins it
    (`joined`), one after the receipt replaces a forward still re-sending (`superseded`). **The edges, stated:** the
    first attempt is exempt from the window test; a re-send reaching a provider that no longer keeps the stop record
    (newest 1 024, `STOP_RECORDS_KEPT`) is answered `not_running` — at `/a2a`, *completed*; a re-send reaching a
    **restarted** provider while unanswered plants its hold, so a call re-presented there later is refused
    `revoked` — better than O10's crash bound while the gateway lives; a gateway crash between the forward and the
    sync is bounded as O10 states. **The mints test's ordering assertion** (the acknowledgement not given when the
    stop was seen) raced the test's poll whenever the forward's answer, not the disk, released the acknowledgement
    (CI: the stop seen 2 ms after it, receipt `Stopped`). **Its first replacement was a weakening** (#826's confirm
    round): with only the receipt's rung asserted, a round whose calibration overshot the disk — the CI run's 510
    mints, predicted at 6 s, acknowledged at 461 ms; any run where writes are committed in groups — passed though a
    forward that waited for the disk would have passed too. Now each round reads the gateway's record just after the
    stop is seen: the first checkpoint there proves the revocation's write still pending (the revoking one enters the
    KV only once synced), and only such a round counts; otherwise the burst is doubled and the round run again, three
    rounds at most, and three inconclusive rounds fail. The rung check stays beside it. **Guards:** the provider's
    join entry and the gateway's `forward_once` entry are removed by a drop guard, so a panic in `answer` or
    `forward` leaves nothing for a repeat to wait on (a joiner of a dead answer answers on its own at once; one of a
    dead forward reads `DeliveryUnknown`).
    Tests: `a_resent_forward_joins_the_providers_wait_and_does_not_overtake_its_answer`,
    `repeated_cancels_of_one_term_run_one_forward`, `a_panic_in_the_providers_answer_leaves_nothing_for_a_repeat_to_wait_on`,
    `a_panic_in_the_gateways_forward_leaves_nothing_for_a_later_cancel_to_join`.
  - **To close it:** option B is built (B1, #838); the mints test passing on main's CI as often as it is run (#868);
    the figures on the [ledger](../operations/what-is-proven.md#call-cancel-forward-resent).
- **O14 · A gateway's re-sends crowd a slow provider's cancel channel** *(**built 2026-12-01, closed on evidence
  below**, reviewed in #869 (rounds 1 and 2) and merged; direction decided 2026-11-30; the build's option, 1b, chosen 2026-12-01 under the
  maintainer's delegation; found 2026-11-30 by B1 PR 2's CI, #838; the re-send schedule was #826's, O13's option A)*. The gateway re-sends an unanswered cancel-forward every 500 ms while its receipt waits, whether the
  provider dropped it or is only slow. Under a storm at a reachable but slow provider the re-sends are about 4× the
  requests, and they overflow the provider's 256-deep `sys.call-cancel.v1` subscriber channel. The re-sends of
  attempts still queued there then push other terms' first attempts out.
  - **Measured** (T4c, `a_storm_of_cancels_is_bounded_by_the_lane_async`: 256 cancels at once, the gateway's lane held,
    debug, 12 cores under 120 busy loops, 2026-11-30): 780 to 1 460 re-sends; `handler_drops` 497 to 1 081 at the
    provider; 6 to 85 receipts `DeliveryUnknown`, every one answered afterwards (`answered_after_receipt`), none
    `unanswered`. Idle, all 256 are answered in about 270 ms with no re-send. PR #838's CI showed 52 of 256.
  - **What holds today:** the loss is bounded and counted (`handler_drops`, `call_cancel_forwards`), the receipt
    never says a negative, and the KV carries the revocation. **What it costs:** load multiplied at the moment the
    provider is slowest, and receipts that could have been answers. Also seen: the provider's serve loop verifies
    each request's envelope twice, once at `rpc_rx` and again in `admit`, one request at a time.
  - **The question:** whether a gateway should stop re-sending while the provider is reachable but slow. For example,
    it could pause re-sends while any attempt to that provider is still unanswered and the connection is live. Or the
    provider could drop a repeat of a term it already holds before verifying it. Either trades some of O13's cover
    for a dropped first send.
  - **Decided (maintainer, 2026-11-30): each agent governs only its own behaviour.** A gateway promises to keep
    offering a cancel until it is answered; a provider promises to act on and answer each distinct cancel it
    accepts, and what it accepts is its own decision. So:
    - **The provider drops an exact repeat before verifying it** — matched by a hash of the whole signed envelope
      against envelopes it has already *verified* and still holds, so a repeat costs a lookup, not a signature check.
      It is never matched by term id alone before verification: a forger could then send a copy first and have the
      genuine cancel discarded as its repeat. Identical bytes carry the identical signature, so a match is the
      genuine envelope; anything else is verified as now. This protects the provider's intake from any sender, not
      only a well-behaved gateway.
    - **The gateway backs off its own re-sends** (500 ms, then doubling to a cap) instead of re-sending at a flat
      500 ms. It does **not** stop re-sending on a belief about the provider ("an attempt is outstanding on a live
      connection"): that is the assumption O2 showed false, and the re-sends are O13's cover for it.
    - Rejected: pausing the gateway's re-sends while an attempt is unanswered on a live connection — it gives up the
      gateway's own promise for a guess about another agent, and helps only when every sender is polite.
    - One small PR after #838, fail-first: a storm at a slow provider whose `handler_drops` falls, with T4c's
      assertions unchanged, and a forged same-term copy sent first that does not suppress the genuine cancel.
  - **Found when the build began (2026-12-01): the decision's premise did not hold in the code.** Every attempt was
    framed afresh — `frame_envelope_at` draws `id = hlc.tick()` and signs again — so no gateway re-send was
    byte-identical to an envelope the provider had verified, and a re-send of the same envelope would have been dropped
    unanswered by the replay window (`verify_received`). Put as three options; **chosen (1b), checked against the
    architecture and Promise Theory:** the gateway signs once and so makes its own repeats recognisable; the provider
    declines to re-process what it verified and answers only from its own answer; only a verified frame enters the set,
    so a forged copy never suppresses a genuine cancel; O13's cover for a lost answer is kept.
  - **Enumerated** (`git grep -n "CANCEL_RPC_KIND\|rpc_call_ctx_control(\|emit_signal_control(\|retry_delay_ms(\|fn forward(\|forward_once(\|rpc_rx(CANCEL\|frame_self(" -- src mycelium-core/src`):
    the re-send is `call_cancel::forward` (one caller, `forward_once`, from `cancel` and `cancel_at_door`), each attempt
    by `attempt` on the shared path and the lane (`emit_signal_control`); the other lane sender is the reply
    (`rpc_respond_control`). The provider receives at `call_cancel::serve` → `rpc_rx(CANCEL_RPC_KIND)` →
    `RpcRequestRx::recv` (`verify_received`, `provider_enforcement::check`) → `admit` (`verify` again) →
    `hold_call_revocation`; a send's lane twin is dropped by the node-wide seen-set, or late at the replay window. The
    test helpers `forward_from` and `send_framed` send the kind directly.
  - **Built, each promise beside what delivers it:**
    - *"The gateway backs off its own re-sends (500 ms, then doubling to a cap)"* — `retry_delay_ms`: 500 ms doubling to
      `CANCEL_FORWARD_RETRY_CAP_MS` (30 s); attempts at 0, 0.5, 1.5, 3.5 s — **three inside *F* = 2 s, not four** (O13's
      text changed in the open), four while the receipt waits, not ten; `MAX_CANCEL_FORWARD_ATTEMPTS` **16, not 24**
      (the sixteenth at about 301.5 s, past the default window). Test:
      `the_resend_schedule_fits_bound_1_and_ends_past_the_default_window` (grows, never shrinks, bounded).
    - *"It does not stop re-sending on a belief about the provider"* — `forward`'s loop reads only its own schedule,
      the window, the attempt bound and shutdown; unchanged.
    - **Sign once** — `forward` frames once (`rpc::frame_own`) and re-sends those bytes (`rpc_call_framed_control`),
      only the correlation nonce new; it signs again at `CANCEL_FORWARD_RESIGN_AFTER_MS` = 270 s: the provider's 300 s
      freshness bound less one 30 s cap gap, so no attempt carries an envelope older than 270 s and each stays fresh
      through its own 5 s wait with 25 s for transit and a provider clock ahead; a forward re-signs at most once per cap
      gap. Counted `resigned`. Tests: `a_forward_signs_again_one_cap_gap_before_the_envelope_goes_stale`,
      `a_forward_re_sends_its_signed_bytes_and_signs_again_near_max_age`.
    - *"The provider drops an exact repeat before verifying it — matched by a hash of the whole signed envelope against
      envelopes it has already verified and still holds"* — `exact_repeats::ExactRepeats`, enabled on the cancel kind's
      receiver only (`RpcRequestRx::answers_exact_repeats`, from `serve`): the SHA-256 of the whole frame after the
      correlation nonce, looked up before `verify_received`, remembered after it and only for a signed verified frame;
      a match does no verify and no new work and is answered by the shared path from the answer the provider gave
      (`rpc::respond` records the first reply to a remembered request, `Held`'s second slot) or joins the one in
      progress. Answered to the envelope's `via` only; a removed member, another sender, or more than eight waiters on
      one answer are dropped unanswered and counted; a send's late lane twin stays a `control_late_duplicates`. Bounded
      at 16 384 entries, each expiring with the replay window (issue time + 300 s + drift). No lock: papaya, atomics,
      `OnceLock`. Tests: `an_exact_repeat_is_answered_from_the_providers_answer_without_a_verify`,
      `a_replayed_captured_envelope_gets_only_the_cached_answer_never_new_work`.
    - *"It is never matched by term id alone before verification … anything else is verified as now"* —
      `a_frame_with_the_same_id_that_is_not_byte_identical_takes_the_full_path` (refused `bad_signature` at the boundary),
      `a_forged_copy_arriving_first_does_not_suppress_the_genuine_cancel`.
    - *"A storm at a slow provider whose `handler_drops` falls, with T4c's assertions unchanged"* —
      `a_storm_at_a_slow_provider_sends_fewer_attempts_and_drops_fewer`, measured structurally (the provider's serve loop
      held, `HOLD_SERVE`, so its channel fills): 64 cancels send at most four attempts each by their receipts and the
      channel loses at most 64; released, every forward is answered and the provider serves exactly one frame per
      forward. T4c (`a_storm_of_cancels_is_bounded_by_the_lane_async`) unchanged and passing.
    - **Counters** on `GET /stats` `call_cancel_forwards`: `resigned`, `provider_exact_repeats`,
      `provider_exact_repeats_unanswered`, `provider_exact_repeats_not_held`; metric
      `mycelium_provider_call_cancel_exact_repeats_total{outcome}`.
  - **Seen failing first** (plants applied by script, restored by copy and `touch`, compared byte for byte): with the
    lookup planted off — the exact-repeat, replay, re-sign and storm tests (the storm: no forward answered in 60 s, the
    re-sends of the signed-once frame dropped at the replay window) and #826's F1 join test; with the key planted to the
    envelope's bytes alone — the not-identical test (answered the cached `not_registered`); with that key and refused
    frames remembered — the forged-first test (the genuine cancel answered `bad_signature`); with the `via` check out —
    the replay test; with `needs_resign` planted `false` — both re-sign tests; with main's gateway planted back (flat
    schedule, each attempt framed afresh) — the schedule test (`(500, 1000, 1500)`), the re-sign test (three distinct
    frames) and the storm test (640 attempts by the receipts).
  - **Consequences, stated:** bound 1 has three attempts inside *F*, not four; 24 → 16 attempts
    (`deprecations.md` §180); **the lookup runs after the 256-deep subscriber channel** — it drains it
    faster, it does not widen it; the back-off is what sends fewer. **Mixed fleets:** an older provider drops a re-send
    of the same bytes at its replay window, so against it a re-send covers a lost send but not a lost answer (the
    receipt `DeliveryUnknown`, never a negative; the KV carries the revocation) — upgrade providers with or before
    their gateways. Not changed: the provider's double verify of a *first* frame (`rpc_rx`, then `admit`).
  - **#869's review, round 1 (2026-12-02), fixed fail-first:**
    - **S1** — a lead whose answer never came (its task panicked) left an entry every same-bytes re-send joined, waited
      2 s on and was dropped from, for about 270 s, until a re-sign. The lead now carries a guard (`exact_repeats::Lead`
      in `rpc::Held`): its last copy dropped unanswered abandons the entry and wakes its waiters, and the next copy is
      **promoted** — yielded to the serve loop past the receive boundary, since the replay window has already admitted
      those bytes and the full path would drop them — so it is processed and answered at once (counted
      `provider_exact_repeats_promoted`). `a_panic_in_the_providers_answer_leaves_nothing_for_a_repeat_to_wait_on` now
      takes the gateway's real path (the same bytes).
    - **M1** — the frame was remembered before `admit`, so a member's signed junk filled the set and could force the
      cap. Now only a frame `admit` accepted is remembered (`call_cancel::serve` → `ExactRepeats::remember`). At the
      cap the provider behaves as an older one: a lost answer becomes `DeliveryUnknown`, safe since the KV carries the
      revocation (stated in the module doc, the CHANGELOG and §180). `a_frame_the_cancel_check_refuses_does_not_occupy_the_set`.
    - **M2** — past 32 nonces a new nonce was not recorded and so was answered, and answered again: unbounded replies
      without a verify. Now an unseen nonce past the cap is dropped unanswered and counted, and no nonce is answered
      twice. `an_entry_answers_no_nonce_twice_and_no_more_than_its_cap`.
    - **M3** — the sender check now precedes the twin check, so a foreign or removed sender's replay counts as
      `provider_exact_repeats_unanswered`, not `control_late_duplicates`.
      `a_foreign_senders_replay_is_dropped_before_it_is_read_as_a_twin`.
    - **N1** — the repeated-cancels test's bound follows the back-off; **N2** a blank line; **N3** the docs say a repeat
      is answered the first answer even if state has since moved on — it matters only where that answer was lost.
  - **#869's review, round 2 (2026-12-02):** a promoted copy returned before `provider_enforcement::check`, so with
    the cancel kind listed in `protected_rpc_kinds` it would have run without a C3 decision or a C4 slot; it now takes
    the lead's path (`RpcRequestRx::enforce`), seen failing first with the old return planted back (checked 0, served
    without an admission). The metric gains `outcome="promoted"`; the promotion branch's comment says what the code
    does (a copy that lost the swap to an expiry sweep is dropped unanswered and counted).
- **O15 · A starved observer declares a live peer `Dead` and closes the links that carry its own promises** *(**built
  2026-12-07** (#936, merged 2026-12-08 as `580dcb50`), **closed 2026-12-08 on the evidence in "Closure" below**; design
  agreed with the maintainer 2026-12-07; found by #868's root cause, 2026-12-06; the test half of #868, the provider on
  its own runtime, is #931, merged 2026-12-07 as `7362289b`)*.
  - **The defect.** Under CPU starvation SWIM falsely declares a healthy peer `Dead`. In a two-node cluster there are no
    relays (`relay_candidates` excludes the target, `probe_indirect` returns false on none), so a single direct ack not
    read within 300 ms makes the peer `Suspect`, and 4 s later it is `Dead` (`promote_expired_suspects`). `BecameDead`
    then evicts the data writer and the control lane (`SwimState::apply_effect`), the lane's copies are dropped
    (`control_lane_dropped`, not `connect_failed`), and no lane reopens while the data writer is down. In #868's CI jobs
    the cancel's stop missed bound 1 (12.8 s against *F* = 2 s, lane `dropped 3`, `connect_failed 0`) or the client's
    `cancelled` reply had no route. Both jobs showed starvation (the cancel's task first polled 2.92 s and 1.31 s after
    its spawn, 4–10× the probe timeout); locally under load every run had 80–146 suspicions, and one declared the
    provider `Dead` mid-test. A gateway saturated by its own flood is a production case, not only a test artefact.
  - **Why this design (Promise Theory).** "X is dead" is the observer's assessment, not a promise X made; X's promise is
    to answer probes and to refute a rumour about itself. An observer can promise only what it saw, and an observer whose
    scheduler is impaired sees less than happened. Acting on that evidence by tearing down the writer and the lane breaks
    the observer's *own* promises to X (a cancel's forward, a reply). So the observer discounts its own evidence by what
    it measures of itself, and counts every other evidence of life it holds — X's frames on any of X's connections are X
    keeping its promises. Nothing is taken away from the promises others rely on: eviction stays whole when the
    assessment is made.
  - **What was built** (`mycelium-core/src/swim_health.rs`, `swim.rs`, `swim_membership.rs`, `connection.rs`):
    - **(a) Local health** — Lifeguard's local health multiplier. A score from 0 to 3 (`LOCAL_HEALTH_MAX_SCORE`),
      settled once a protocol period by the prober (`SwimHealth::settle_round`): up one when the round saw this node, or
      its path to a peer, run slow — its tick fired more than half a probe timeout after it was due, a probe's timeout
      fired that late, an answer arrived for a probe that had already timed out (once per probe: a duplicate or a `seq`
      never sent does not count), or it refuted a rumour about itself — and down one otherwise. The probe timeout and the
      suspicion timeout are multiplied by `1 + score`, so at most 4×. The prober measures its own tick **first**, before
      any promotion; a round whose tick was late promotes only a suspicion older than the cap's window (`4·T_s`), after
      yielding once to the read loops (#936's review, finding 1). Every clock read in the SWIM production code this row
      touches goes through `mycelium_core::sim_seam` (`mono_instant`, `mono_elapsed`, `mono_before`, `mono_span`) —
      `merge_gossip`, `observe_alive` and `refresh` included; what stays in `scripts/sim-seams-baseline.txt` for
      `swim.rs` (4 sites, was 10) is the `std::time::Instant` import, the probe's `tokio::time::timeout` and the two
      `fastrand` draws, all older than this row. The promotion visits suspects in node-id order, so a replay meets its
      seam reads in the recorded order.
    - **(b) Liveness from traffic.** Every member held `Alive` or `Suspect` here is watched (`SwimHealth::sync_watch`,
      under the membership mutex, whenever the table changes — the prober's suspicion, gossip, a member learned alive).
      The one TCP read loop (`handle_connection`, which serves data connections and lanes alike;
      `grep -rn "read_frame(" mycelium-core/src src`) stamps the read time of each frame it **accepts** from a watched
      origin, on each arm's accept path (`stamp_alive`): `Ping` after its removal checks, `StateRequest` after its
      known-peer check, `Signal` after the seen-set, `Data` and `SignedData` just before they are applied — after the
      frame filter, removal, dedup and the signer and signature checks. A frame it drops stamps no one (#936's review,
      finding 2: a `SignedData` naming a member but signed by another used to stamp it), nor does a `StateResponse`
      (others' old writes, no origin) or a removed member's frame. The stamps are `AtomicU64`s raised with `fetch_max`,
      so no closure retries a seam read. A suspect is not promoted to `Dead` while a frame
      from it was read after the suspicion began and within the (stretched) suspicion timeout
      (`SwimMembership::promote_expired_suspects_unless`). Traffic holds the promotion back; it does not clear the
      suspicion, which only the suspect can refute, as SWIM says.
    - **(c) Another member's `Dead` is its assessment** (#936's review, the coordinator's decision, finding 3). Before
      it, a gossiped `Dead` was applied whatever this node was reading from the member, so a starved node C could make a
      healthy gateway G evict P while G was reading P's frames — #868 at G on C's evidence. In promise terms: "P is dead"
      is C's assessment of P; G's data writer and lane are G's own promises to P; and G holds first-hand evidence that P
      keeps its promises. G may not act on C's assessment against its own evidence, so: when a `Dead` for X is gossiped
      to a node that has accepted a frame from X within its own stretched suspicion timeout, the node takes it as
      `Suspect` at the gossiped incarnation (starting, or keeping, its own suspicion clock), keeps the watch, applies no
      `BecameDead`, gossips no `Dead` for X on its own account, and promotes on its own evidence under the same bound.
      With no recent first-hand frame the `Dead` is applied as before. **Incarnation and refutation:** X refuting at a
      higher incarnation overrides the held `Suspect` as it overrides any fact, everywhere; a node that holds `Suspect`
      at incarnation *i* while others hold `Dead` at *i* converges on `Dead` when its own suspicion expires (its
      `Suspect` at *i* never overrides their `Dead` at *i*). Removal (C5) is a separate path: a removed member's `Dead` is
      never held. Counted: `SystemStats::swim_gossiped_dead_held`, `gossip_swim_gossiped_dead_held_total`.
    - **Counters:** `SystemStats::swim_local_health_multiplier` (gauge `gossip_swim_local_health_multiplier`),
      `swim_suspicions_held_by_traffic` (counter `gossip_swim_suspicions_held_by_traffic_total`, once per suspicion) and
      `swim_gossiped_dead_held`. The only lock touched is `SwimState::pending`'s, which now also holds the last 64
      timed-out `seq`s (one mutex for both, flat), so the lock-order table gains no row; the score is an atomic, the watch
      a `papaya` map of atomics.
  - **The bound.** A suspect is promoted at the first prober round at which both the suspicion and the last frame read
    from it are at least `T_s × multiplier` old. With the multiplier capped at 4, a peer that is really gone is declared
    `Dead` within **`4·T_s + P + 8·T_p`** of the later of the suspicion's start and its last frame
    (`SwimHealth::worst_case_detection`; `T_s` the suspicion timeout, `P` the probe interval, `T_p` the probe timeout;
    the last two terms are the round that notices it — its tick, a direct probe and an indirect one, stretched):
    **18.9 s at the defaults**, against 5.1 s at a multiplier of 1. A node whose rounds run on time has a score of 0 and
    detects exactly as before. **Assumed:** the observer's timers run at all; a round that is itself starved is late by
    however long the starvation lasts.
  - **Lifeguard's three components, and what was taken.**
    - *Local health multiplier* — taken, with two changes. Its inputs are this node's own timers (tick and timeout
      lateness), late acks and self-refutation; **a failed probe alone is not an input** (Lifeguard's is): a failed probe
      is ambiguous between the target and the observer, and in a two-node cluster with a peer really gone every probe
      fails, so it would always push detection to the cap — this node can measure its own scheduler directly instead.
      The cap is 3, not Lifeguard's 8, to keep the bound above; it is a constant, not a setting.
    - *Local health aware suspicion* (a timeout that starts high and shrinks as independent members confirm the
      suspicion) — **left out**: it needs each suspicion to carry its suspector's identity on the wire (a SWIM datagram
      v3) and in a two-node cluster, #868's case, there is no one to confirm, so it reduces to its maximum. The fixed
      `swim_suspicion_timeout_ms` times the multiplier stands in for it.
    - *Buddy system* (a probe of a suspect carries the suspicion, so the suspect hears it and refutes at once) — **already
      present** since #798 (`gossip_sample_for`, and a suspect stays in the probe rotation).
  - **Design forks decided in the build** (the brief left them open; each chosen for the architecture and the promise
    reading above):
    - A probe that timed out on a late timer still suspects. Discounting it entirely would let a node starved for good
      never detect a peer that is really gone; stretching the window under a cap keeps the bound.
    - Traffic is attributed by the frame's origin, not by the connection: a relayed frame is still its origin's recent
      act, and the read loop knows no peer identity on an inbound connection under SWIM (no TCP pings). An admitted
      member could forge an origin to hold a dead peer at `Suspect` here — no more than it can already do by gossiping a
      higher incarnation of that peer over unauthenticated SWIM datagrams (crash-fault model, `config.rs`'s SWIM note).
      The same holds for (c): on TLS an admitted member can name X as the sender of an unsigned `Signal` (signals are not
      signed) and so hold off another member's `Dead` for X at this node — again no more than forging `Alive@inc+1`
      over UDP (#936's review, round 3).
    - **Consequence of (b) and (c), accepted:** membership views can disagree for as long as frames flow. A member whose
      UDP is blocked one way but whose TCP is up stays `Suspect` at a node that keeps accepting its frames while the
      others hold it `Dead`; the node declares it `Dead` one window after its frames stop. Each node's view is its own
      promise about what it saw; SWIM never promised a single view, only that a member really gone is declared everywhere
      within a bound, which still holds.
    - *(Superseded by (c), #936's review.)* At first a `Dead` gossiped by another member was applied unchanged.
    - The probe interval is not stretched (Lifeguard stretches it): the period is the replay seam's timer stream, its
      lateness is one of the sensors, and stretching it would add periods to the bound.
    - A relay's probe on another member's behalf keeps the configured probe timeout; the prober's direct, indirect and
      rejoin probes are stretched.
  - **Promises, each with its test** (`mycelium-core/src/swim.rs` and `swim_health.rs` unless named):
    1. A starved observer does not declare a live peer `Dead` at the unstretched timeout, and the peer's refutation
       clears the suspicion — `a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence`.
    2. A peer that is really gone is declared `Dead` within the stated bound with local health at its cap, and its links
       are closed; a healthy observer detects at the unstretched timeout —
       `a_peer_that_is_gone_is_declared_dead_within_the_stated_bound`, `the_stated_bound_at_the_defaults`.
    3. A peer whose acks are lost but whose frames arrive is not promoted while frames arrive within the window, counted
       once, and is `Dead` one window after they stop — `traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead`.
    4. Both ways a member becomes `Suspect` are watched; a frame from before the suspicion is no evidence —
       `a_gossiped_suspicion_is_watched_and_a_frame_before_it_is_no_evidence`.
    5. The lateness sensors: an answer after its probe timed out counts once; an unmatched `PingReqAck`, a duplicate and
       a `seq` never sent do not —
       `an_ack_after_its_probe_timed_out_counts_toward_local_health`; the score steps once a round within its cap, a
       timer is late only past its slack — `the_score_steps_once_a_round_within_its_cap`,
       `a_lateness_noted_between_rounds_counts_once_in_the_next`, `a_timer_is_late_only_past_its_slack`.
    6. The read loop stamps a suspect's frames and only a suspect's — `a_suspects_frames_are_stamped_as_evidence_of_life`
       (`src/lib_tests.rs`); the watch is bounded by the suspects and never moves backwards —
       `only_a_watched_origin_is_stamped_and_never_backwards`, `heard_within_needs_a_frame_after_the_suspicion_and_inside_the_window`.
    7. A round that wakes from a long stall promotes nothing on that round's evidence, and a late round that empties the
       table still reports its lateness — `a_long_stall_does_not_promote_in_the_round_that_wakes_from_it` (the reviewer's
       probe), `a_late_round_that_empties_the_table_still_reports_its_lateness`. The bound by real prober rounds against
       a member that never answers — `real_rounds_declare_a_gone_peer_dead_within_the_stated_bound`.
    8. Only accepted frames stamp: a refused `SignedData`, a replayed duplicate, a removed member's frame and an
       anti-entropy reply stamp no one — `a_refused_frame_naming_a_member_stamps_it_not`,
       `a_replayed_duplicate_stamps_no_one`, `a_removed_members_frame_stamps_no_one`, `an_anti_entropy_reply_stamps_no_one`
       (`src/lib_tests.rs`).
    9. A gossiped `Dead` of a member this node hears is its own suspicion (links kept, refutation wins); one it has not
       heard is applied; a member really gone is still declared here within the bound; a removed member's is never held —
       `a_gossiped_death_of_a_peer_this_node_hears_is_its_own_suspicion`,
       `a_gossiped_death_of_a_peer_this_node_has_not_heard_is_applied`,
       `a_held_gossiped_death_of_a_peer_really_gone_is_declared_within_the_bound`,
       `a_removed_members_gossiped_death_is_never_held`.
    The tests are deterministic except promise 7's real-round test, which runs the prober against a socket that never
    answers and polls for the `Dead` (no fixed sleep): elsewhere no listener or prober loop runs, rounds are settled by
    hand as the prober settles them, and each suspicion tick is given its instant. **Not tested end to end:** a real starved runtime driving the tick and
    timeout sensors (that needs a starved scheduler, i.e. a sleep or a busy loop); the sensors are tested as functions.
  - **Out of scope, by decision.** A dedicated SWIM runtime or thread: Mycelium is an embedded library and runs on its
    embedder's runtime, and isolating the detector would hide the starvation that the data path, on the same runtime,
    still suffers. A control-lane carve-out: B1's M3 ("every site that stops writing to a peer closes both connections")
    and C5's eviction stay whole; nothing here keeps a lane open past a `Dead`.
  - **Upgrade:** `deprecations.md` §203 — the behaviour (detection up to 4× slower on a node that measures itself late;
    a suspect with traffic held; another member's `Dead` held as a suspicion while this node hears the member),
    `SystemStats` and `CoreCtx` gain fields (a struct literal breaks), three metrics, `SwimState::with_health`.
  - **#936's review (2026-12-08), each fixed fail-first:** (1) a long stall promoted on the pre-stall multiplier before
    the round measured itself — lateness now measured first, a late round promotes only past the cap's window, and the
    early return keeps it; (2) refused frames stamped liveness — stamps moved to each arm's accept path; (3) the design
    decision above; (4) the bound test's `window <= bound` was a tautology — replaced by real rounds, and the removal and
    anti-entropy cases tested; (5) the late-answer sensor no longer counts a duplicate or an unknown `seq`, and the
    operator docs say "this node, or its path to a peer, is slow"; (6) no seam read inside a `papaya` closure, suspects
    promoted in node-id order, the remaining `Instant::now` reads in `swim.rs` routed through the seam; (7) the local
    health is a constructor argument (`SwimState::with_health`), so a SWIM task cannot run on another (`set_health`,
    never released, is gone).
  - **#936's review, round 3 (2026-12-08):** the lock-order row for `SwimState::pending` names the expired ring; §203
    cites `tick_suspicion_in` and `prober_round`; the disagreeing views and the forged-origin note for (c) are stated
    above; the bound test runs in round time (`prober_round` takes a clock; production passes `sim_seam::mono_instant`),
    failing first at 3× past the cap ("round 4, 2.64 s of round time, past the bound 2.12 s"); `merge_gossip` re-syncs
    the watch only when an update moves a node into or out of the membership (an "effects only" trigger misses a member
    first heard of as `Suspect`, which gives no effect — `the_watch_follows_membership_changes_from_gossip` failed
    first under it); a frame stamp is rewritten only when it is over 1 ms old (a relaxed load first). The per-frame
    `mono_instant` read stays: the stamp needs the time, and a coarse cached clock would need its own ticking task.
    **Fixed beside it, older than this row (C5):** the `StateRequest` arm had no removal check, so a removed member still
    in `peers` was sent the store; it is now refused by origin, as the other arms' frames are
    (`a_removed_members_state_request_gets_no_reply`, failing first on 75ceec8b).
  - **To close it:** the mints test (`under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`)
    on main's CI as often as it is run, with no `Dead` of a live peer in its logs (`control_lane_dropped` with
    `connect_failed 0`), beside the test half of #868; an independent review of this row's promises against the code.
  - **Closure (2026-12-08), each promise next to what delivers it** (verification policy rule 2; checked by an agent that
    wrote neither #931 nor #936). Line numbers are at `580dcb50`. CI runs cited are on `RichardTathata/mycelium`.
    - *The mints test on CI as often as it is run* — `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`
      (`src/agent/call_cancel_tests.rs:1037`) passed (`... ok`, in the Test job's `CI_RETEST_STRICT=1` compliance line) in
      every CI run of #936, six of six: runs 47944613206 (`afeb776f`), 47975896776 (`75ceec8b`), 47990529635
      (`590b732e`; that run failed on two `swim` tests the next commit fixed, the mints test passed in it), 47999562392
      (`cc8f6442`), 48008060641 (`79d04610`) and 48015405516 (the merged head, `30a38d86`); and on main after the merge,
      run 48023776914 (`580dcb50`), success. **Not discriminating on its own:** on main between #931 and #936 (runs 47933495682, 47983470606,
      48001756257) it passed without this row's code too — #931's provider on its own runtime is what made it pass; this
      row is what removes the cause (`BecameDead` on an observer's own late evidence), and its own tests below gate that.
    - *With no `Dead` of a live peer in its logs (`control_lane_dropped` with `connect_failed 0`)* — **not evidenced from
      CI**: libtest captures a passing test's output, so neither the test's `B1 T1b` line nor any tracing line is in a CI
      log (`grep "B1 T1b"` over the six runs' logs finds none). **Shown locally instead** (2026-12-08, the follow-up
      to #936's worktree on `580dcb50` plus the C5 counter, `--features compliance,a2a,provisional-consent-grade,provisional-ca-generation
      -- --nocapture`, a developer's macOS machine): passed in 22 s behind 11 459 mints; round 0's stop seen 122 ms after
      the cancel (F = 2 000 ms), receipt `Stopped`, and the test's own `B1 T1b` line reads `connect_failed 0, dropped 0`
      in both rounds — the gateway's lane to the provider neither failed a connect nor dropped a copy, which a `Dead` of
      the live provider (its eviction closes the lane) would have shown. (The test installs no tracing subscriber, so a
      search of its output for a `Dead` log line shows nothing either way; it is not cited.) One run, on one machine.
    - *Beside the test half of #868* — #931 (`7362289b`), merged 2026-12-07, before #936.
    - *An independent review of this row's promises against the code* — #936's adversarial review, three rounds, each
      finding fixed fail-first (recorded above: "#936's review" and "round 3"); this closure re-checked each promise below.
    - *(a) Local health* — `SwimHealth::settle_round` (`mycelium-core/src/swim_health.rs:184`), the cap
      `LOCAL_HEALTH_MAX_SCORE` (`:74`) and `LOCAL_HEALTH_MAX_MULTIPLIER` (`:80`), `multiplier` (`:161`); the prober
      measures its own tick first and a late round promotes only past the cap's window (`prober_round`,
      `mycelium-core/src/swim.rs:796`; `tick_suspicion_in`, `:406`).
    - *(b) Liveness from traffic* — the watch `SwimHealth::sync_watch` (`swim_health.rs:269`); the stamp `stamp_alive`
      (`mycelium-core/src/connection.rs:395`), called on each arm's accept path only (the `Ping`, `StateRequest`,
      `Signal`, `Data` and `SignedData` arms of `handle_connection`, never `StateResponse`); the hold
      `SwimMembership::promote_expired_suspects_unless` (`mycelium-core/src/swim_membership.rs:175`) reading
      `SwimHealth::heard_within` (`swim_health.rs:284`).
    - *(c) Another member's `Dead` is its assessment* — `merge_gossip` (`swim.rs:248`), counted by
      `count_gossiped_dead_held` (`swim.rs:271`).
    - *Counters* — `SystemStats::swim_local_health_multiplier`, `swim_suspicions_held_by_traffic`,
      `swim_gossiped_dead_held` (`src/agent/mod.rs`), with their three metrics (`docs/operations/metrics.md`).
    - *The bound* — `SwimHealth::worst_case_detection` (`swim_health.rs:199`), `the_stated_bound_at_the_defaults` (`:339`).
    - *Promises 1–9*, each test passing in run 48015405516 (#936's merged head) — 1:
      `a_starved_observer_does_not_declare_a_live_peer_dead_on_its_own_late_evidence` (`swim.rs:1361`); 2:
      `a_peer_that_is_gone_is_declared_dead_within_the_stated_bound` (`swim.rs:1390`), `the_stated_bound_at_the_defaults`;
      3: `traffic_from_a_peer_whose_acks_are_lost_keeps_it_from_dead` (`swim.rs:1422`); 4:
      `a_gossiped_suspicion_is_watched_and_a_frame_before_it_is_no_evidence` (`swim.rs:1449`); 5:
      `an_ack_after_its_probe_timed_out_counts_toward_local_health` (`swim.rs:1469`),
      `the_score_steps_once_a_round_within_its_cap` (`swim_health.rs:310`),
      `a_lateness_noted_between_rounds_counts_once_in_the_next` (`:328`), `a_timer_is_late_only_past_its_slack` (`:345`);
      6: `a_suspects_frames_are_stamped_as_evidence_of_life` (`src/lib_tests.rs`),
      `only_a_watched_origin_is_stamped_and_never_backwards` (`swim_health.rs:352`),
      `heard_within_needs_a_frame_after_the_suspicion_and_inside_the_window` (`:378`); 7:
      `a_long_stall_does_not_promote_in_the_round_that_wakes_from_it` (`swim.rs:1517`),
      `a_late_round_that_empties_the_table_still_reports_its_lateness` (`:1533`),
      `real_rounds_declare_a_gone_peer_dead_within_the_stated_bound` (`:1550`); 8:
      `a_refused_frame_naming_a_member_stamps_it_not`, `a_replayed_duplicate_stamps_no_one`,
      `a_removed_members_frame_stamps_no_one`, `an_anti_entropy_reply_stamps_no_one` (`src/lib_tests.rs`); 9:
      `a_gossiped_death_of_a_peer_this_node_hears_is_its_own_suspicion` (`swim.rs:1605`),
      `a_gossiped_death_of_a_peer_this_node_has_not_heard_is_applied` (`:1633`),
      `a_held_gossiped_death_of_a_peer_really_gone_is_declared_within_the_bound` (`:1645`),
      `a_removed_members_gossiped_death_is_never_held` (`:1663`). Round 3's
      `the_watch_follows_membership_changes_from_gossip` (`swim.rs:1588`) and the C5 fix beside it,
      `a_removed_members_state_request_gets_no_reply` (`src/lib_tests.rs`), passed in the same run.
    - **Not built:** a test of a real starved runtime driving the tick and timeout sensors end to end (stated above; the
      sensors are tested as functions); *local health aware suspicion* (left out by decision, above). The C5 refusals
      this row's review touched are counted since the follow-up to #936 (`deprecations.md` §204), not by this row.
- **O16 · Founding an electorate needs each member's own consent** *(**buildable, step 1** — the maintainer's
  decision of 2026-12-17, two steps, each its own PR; step 1 redesigned after #1025's review by **the lead's decision of
  2026-12-17, delegated, checked against Promise Theory** (H2, M1, M2, M6, L4, L5), scoped down to design after the
  confirm round found four questions in that mechanism (N1, N2, N5, N6), and **made buildable by the maintainer's
  decision of 2026-12-22**, which answers all four and moves the consent record off `grp/{g}/{self}` (below); recorded
  from [`owner-signed-records`](../wiki/dev/owner-signed-records.md)'s `grp/{group}/{node}` row, where the gap was
  listed in #874 PR 3a's work; not built)*.
  - **State (2026-12-22):** ***buildable*** **(step 1).** The maintainer accepted the 2026-12-22 decisions note's
    recommendation as written — **N1-d, N2-a, N5 and N6** (below). Step 1's promises are listed below so the row can
    close on evidence. **Step 2 stays design** until open item 2 (below) is answered. Open items 2–5 do not block
    step 1's build; each is answered in step 1's PR or before step 2, and recorded here. (State 2026-12-17: *design,
    not buildable* — the decision and its reasoning stood; the mechanism was the design, buildable once N1, N2, N5 and
    N6 were answered.)
  - **The decision of 2026-12-22 supersedes the delegated decision of 2026-12-17 on where consent sits.** On
    2026-12-17 step 1 made the node's own `grp/{g}/{self}` entry, signed under its own key, the consent record (kept
    below, *Superseded*). The confirm round showed that a signed leave cannot be a tombstone (N1), and the 2026-12-22
    note's critic showed that a separate signed KV record alone does not close N1 either: another member can tombstone
    it (`lww_wins`, `mycelium-core/src/store.rs:614`–`616`: any newer stamp wins), the sweep removes that tombstone
    (`sweep_stale_tombstones`, `store.rs:1219`; cutoff `src/agent/tasks.rs:1519`–`1526`), and the old signed join then
    inserts into the empty slot unopposed (`None => Operation::Insert`, `store.rs:957`). So **a node's own vote rests on
    its own journal; the signed KV record is for other readers.** What the 2026-12-17 decision's reasoning held is kept:
    the record is the node's own promise, durable on its own disk, and verified at read by everyone else.
  - **Today.** `genesis_acceptable` (`src/consensus.rs:3537`) votes yes on a genesis when it names this node and the
    proposer (`:3541`) and its members equal the `grp/{g}` roster this node sees (`:3542`,
    `group_members_ctx`, `mycelium-core/src/ops.rs:949`). That roster is unsigned (`join_group` writes the bare value
    `b"1"`, `mycelium-core/src/mesh_handle.rs:100`–`107`) and any admitted member can write or tombstone any entry in
    it, so a member can **conscript** a node (write `grp/{g}/{victim}`; the victim, seeing a roster that names itself,
    consents) or **exclude** one (tombstone `grp/{g}/{member}`; the genesis then omits it, and every remaining member
    sees a roster that agrees). Once adopted, the membership is fixed. A genesis is decided by **every** member it names
    (`src/consensus.rs:386`, `certificate_holds` at `:3137`), so a member's yes is already required. A node without
    `[persistence]` already refuses to answer any genesis it is named in (`persistence_required`,
    `src/agent/acceptor_guard.rs:145`–`147`, enforced at the door, `src/consensus.rs:3195`–`3197`, counted `"door"`;
    and the acceptor answers no genesis attempt without `[persistence]`, `src/consensus.rs:3440`–`3442`, reading
    `config.persistence.is_none()` and counted `"acceptor"`), so **every node that votes on a genesis has a node-local
    journal**. **No counter today counts a genesis refused on the roster** (#1025's review,
    M6): `mycelium_electorate_roster_mismatch_total` counts a roster that disagrees with an electorate already declared,
    not a genesis vote.
  - **Why this design (Promise Theory).** "I am in g and I consent to found its electorate" is a promise only the node
    can make about itself, and the node knows its own promises first-hand. A roster entry another member wrote is that
    member's claim about the node, not the node's promise; assessing its own membership from a store any member can
    write is the flaw that lets members be conscripted today. So the node's own vote rests on its own record of its own
    acts — its journal — and other nodes, which cannot see that journal, assess only the signed copy it publishes,
    reading anything else at that key as absent, which fails closed. Since founding already needs every named member's
    signed vote, a member that votes yes **only on its own journalled join** turns the certificate into the members'
    consent: no one is founded into a group it did not join. Conscription is then closed by the conscript's own refusal.
    Exclusion is not — a member left off the roster is never asked — so step 2 makes every roster reader assess the
    other members' published consent records as their promises, as the owner-signed-records rule requires for a record
    that decides admission. **The limit, stated (round 2 of #1126's review, the lead's decision):** under step 2's
    rule as designed (a member counts only when its `grp/` entry is live **and** its consent record verifies), step 2
    closes conscription at other readers but leaves **exclusion through a forged `grp/{g}/{member}` tombstone open**
    until the member rewrites its `grp/` entry itself: `grp/` is unsigned, and promise 7's republish restores only the
    `sys/grp-consent/` record, so it narrows only the consent-record path (open item 6).
  - **Where a node's own join is held today.** There is no join record only the node writes. `Boundary::groups`
    (`mycelium-core/src/signal.rs:128`–`129`) is written by the node's own joins — `MeshHandle::join_group` /
    `leave_group` (`mycelium-core/src/mesh_handle.rs:100`, `:110`), the watcher's and the membership governor's
    `emit_membership` (`src/agent/emergent_groups.rs:578`, called at `:195`, `:311` and
    `src/agent/membership_governor.rs:418`), and the gateway's join routes through `join_group`
    (`src/agent/http/govern.rs:435`, `:502`) — **and also from the KV**: the reader's push-based sync on any received
    `grp/{g}/{self}` key (`mycelium-core/src/connection.rs:1240`–`1250`), the GC tick's
    `reconcile_boundary_from_store` (`src/agent/tasks.rs:1656`; `mycelium-core/src/signal.rs:1435`) and the start-up
    rehydration (`src/agent/lifecycle.rs:1725`). A forged `grp/{g}/{victim}` therefore puts `g` in the victim's
    boundary within one frame. Two of the join paths then **skip** writing a join the KV already claims: `join_group`
    writes only when `groups.insert` returns `true` and `leave_group` only when `remove` does (`mesh_handle.rs:103`,
    `:113`), and the gateway's routes call them only when `is_member` (`govern.rs:711`, a roster read) says so
    (`:433`, `:452`, `:501`, `:701`). A record kept only in memory would be empty after a restart, and neither the
    watcher, the governor nor the gateway routes re-join on start (#1025's review, H2) — a journal under
    `[persistence]`, which every genesis voter has (above), does not have that hole. **Grep:**
    `grep -rn 'signal_boundary' src mycelium-core/src | grep groups` and
    `grep -rn 'emit_membership(\|\.join_group(\|\.leave_group(\|grp_member_key(' src mycelium-core/src mycelium-*/src`.
  - **The decisions of 2026-12-22** (the note's §1, its recommendation accepted as written):
    - **N1-d · The node's own vote reads its own journal; the signed KV record is for others.** Each explicit join or
      leave appends `{group, joined, stamp}` to a node-local journal and publishes a signed copy at a **new self-owned
      prefix, proposed `sys/grp-consent/{node}/{group}`**. `genesis_acceptable` votes yes only when the journal's newest
      entry for `g` says joined **and** the roster check passes; it does not consult the KV for its own consent. Other
      readers verify the published copy and read it as absent otherwise. `grp/{g}/{self}` stays the boundary and
      roster entry exactly as today, so no `grp/` reader and no older node sees a change. Replay, re-stamping, a forged
      tombstone followed by a sweep, and a far-future stamp can no longer touch the node's own vote; step 2's readers
      still see absence under a forgery (open item 2). Options not taken: **N1-a**, a live signed "left" value at
      `grp/{g}/{self}` (every `grp/` reader changes, older nodes read "left" as a member, close to teaching Layer I a
      higher-layer law); **N1-b**, a high-water mark in signed sequence numbers (readers that never saw the leave still
      cannot judge staleness); **N1-c**, the separate signed key alone (does not close N1: tombstone, sweep, replay,
      above; the owner tripwire only counts, `mycelium-core/src/connection.rs:118`–`133`). The N1-b restart objection
      in the brief does not apply: every genesis voter has `[persistence]` (above).
    - **N2-a · The signed stamp equals the stored entry's stamp.** The writer mints the HLC stamp, then signs over it,
      then builds the update. Today `emit_membership` mints inside `make_gossip_update`
      (`src/agent/emergent_groups.rs:583`–`586`), so the consent writer cannot use that order; it is a new writer, and
      readers need a scan that returns stamps (`scan_kv_prefix`, `mycelium-core/src/store.rs:1183`, returns only
      `(key, Bytes)`). A tie at the same stamp with greater bytes (`store.rs:621`) and a far-future stamp read as no
      consent at other readers — refusal, counted. Needed for step 2's readers, not for the node's own vote.
    - **N5 · Keys.** Other readers verify under `CoreCtx::trusted_keys` (`mycelium-core/src/context.rs:297`–`307`), the
      one key answer consensus votes are already checked under (`src/consensus.rs:1823`). Rotated keys stay anchored
      and unrevoked, so **a routine rotation needs no re-sign**. The node **re-signs only when a key of its own is
      revoked, and only from its journal**, never from KV content, which would launder a record forged with the
      compromised key. **The hook is in `revocation::revoke_key` (`src/agent/revocation.rs:1958`), after its write** —
      a correction, by the lead's decision of 2026-12-22 within the accepted decision, of the note's location
      (`rotate_identity` / activate, `src/agent/mod.rs:3159`, `:3226`): a hook there fires on every routine rotation,
      or, for `rotate_identity_on_compromise` (`:3333`), which rotates first and revokes after (`:3349`), before the
      revocation exists. `revoke_key` is the one function behind all three revocation doors: `revoke_identity_key`
      (`src/agent/mod.rs:3311`), `rotate_identity_on_compromise` (`:3349`) and `POST /gateway/identity/revoke`
      (`src/agent/http/compliance.rs:152`). Not `rotation_after` (`mycelium-core/src/tls.rs:242`) either, which only
      builds the rotation material. A node that has lost its key has no published consent others can verify until it
      joins explicitly again; its own vote still reads its journal.
    - **N6 · Automation.** An automated join never creates consent; an automated leave withdraws participation through
      the roster check. This holds by construction: the watcher and the governor write only `grp/` through
      `emit_membership`, never the journal. `join_group` / `leave_group` **stop gating their write on
      `insert` / `remove` returning true** (`mycelium-core/src/mesh_handle.rs:103`, `:113`), and the gateway's routes
      stop gating theirs on `is_member`: promise 1's skip fix. **Explicit consent survives the governor's churn:**
      after an automated leave, a re-added roster entry — automated or forged — makes the node consent again under its
      earlier explicit join, since only an explicit leave withdraws the journal's consent (stated, and on the feature
      page).
  - **Step 1, its own security PR (after a core-crate PR for the prefix, open item 4) — the record is the node's own
    journal; the signed copy is published for others.** The promises, each to be quoted next to its code or test at
    close:
    1. **Every explicit join or leave is journalled, even when the KV already shows it.** On each explicit join or
       leave the node appends `{group, joined, stamp}` to a node-local journal under `[persistence]` (named in the PR,
       beside `identity/client-certs.journal` and `grants/uses.journal`), whatever `groups.insert` / `remove` returns
       and whatever `is_member` reads, and writes `grp/{g}/{self}` as today. That closes both skips: a join written over
       a forged roster entry, and a leave over a forged absence, are journalled.
    2. **What counts as explicit** — the node's consent: `MeshHandle::join_group` / `leave_group`, and the gateway's
       authenticated join routes, `POST /gateway/mesh/group` (`gw_group_join`, `govern.rs:422`) and, for a governed
       group, which that route refuses (`refuse_governed_group`, `govern.rs:478`), `POST /gateway/govern/group`
       (`gw_govern_group_join`, `govern.rs:491`, `govern:write`), with their leave routes; and the guardrails
       companion's Tier A join (`mycelium-guardrails/src/apply.rs:30`, through `join_group`), a policy the node imposes
       on itself, so explicit by construction. **Not counted:** the
       emergent watcher's projection (it acts on the unsigned `cap-group/{g}` filter) and the membership governor's
       self-election (it acts on the unsigned `sys/govern/membership/{g}` intent and the same filter) — each writes
       `grp/` as today and never the journal (N6). **Consequence, stated in the PR and on the feature page:** a group
       whose membership the watcher or the governor manages needs each member's explicit join before its members will
       found an electorate; an automated leave withdraws participation through the roster check; and explicit consent
       survives the governor's churn — after an automated leave, a re-added roster entry, automated or forged, makes
       the node consent again under its earlier explicit join.
    3. **The vote reads the journal.** `genesis_acceptable` votes yes only when the journal's newest entry for `g` says
       joined **and** the roster comparison passes; a node with no entry for `g` refuses. No KV content — a forged
       roster entry, a forged or replayed consent record, a forged tombstone after the sweep, a far-future stamp — makes
       it consent.
    4. **Durable across a restart and bounded.** The journal is read back at start, so a node that joined still
       consents after a restart. It is bounded (the budget named in the PR, as `client_cert`'s
       `JOURNAL_PER_PRINCIPAL` / `JOURNAL_TOTAL`, `src/agent/client_cert.rs:84`, `:86`) and compacts to the newest entry
       per group; a join past the total budget still joins the boundary but records no consent, and is counted — fail
       closed, never a silent drop. **A leave is always recorded** (the lead's decision of 2026-12-22): it replaces the
       group's entry, and compaction keeps one per group, so it never needs budget room; a joined entry left standing
       would let a forged roster entry conscript the node. **A leave whose journal write fails** (the lead's decision
       of 2026-12-22, review round 2): (a) **no source break** (the lead's decision, review round 3): `MeshHandle::leave_group`
       keeps returning `()` — it is the plain signal-mesh call, used by nodes with no consent journal — and a new,
       additive `MeshHandle::try_leave_group(&self, group) -> Result<(), …>` reports an unrecorded leave, so a caller
       that needs to know the withdrawal did not persist can retry; `leave_group` becomes `try_leave_group` with the
       error logged and counted. With no consent journal (no `[persistence]`, or no electorate role) `try_leave_group`
       returns `Ok`. The core-crate method reaches the agent's journal through **a consent-journal hook on `CoreCtx`
       that the agent installs at start**, on the `InboundObserver` pattern (`mycelium-core/src/context.rs:101`,
       installed by `acceptor_guard::install`, `src/agent/acceptor_guard.rs:349`); its field name and type are open
       item 7. The gateway's leave routes (`govern.rs:454`, `:702`) call `try_leave_group` and answer an unrecorded
       leave **`503 leave_not_recorded`**. `deprecations.md` §230 notes the additive `try_leave_group` only; (b) either
       way, until a later journal write by this node succeeds, the node votes **no on every genesis**, held in memory,
       so `leave_group` stays fail-closed (counted `unrecorded`, open item 5); (c) **the residual, stated:** if the process restarts before any write succeeds, the journal still says
       joined, and the caller was told the leave failed.
    5. **A signed copy is published at `sys/grp-consent/{self}/{g}`** (the name decided by open item 4): a live value,
       never a tombstone, `{group, node, joined, stamp}` signed under this node's current key, the body's stamp equal to
       the entry's (N2-a: mint, sign, build). Its prefix joins `SELF_OWNED_SYS_PREFIXES`
       (`mycelium-core/src/connection.rs:46`, `[&str; 15]`), so a foreign write is counted at the owner (detection,
       not prevention: nothing is refused at `apply_and_notify`).
    6. **A verified read for other readers**, used by step 2 and tested in step 1: a copy is read as the node's consent
       only when it verifies under `trusted_keys(node)`, its `node` and `group` equal the path's, and its stamp equals
       the stored entry's; anything else — unsigned, signed under another key, copied to another path, re-stamped, a
       tombstone, absent — **reads as absent, counted**. After I2's legacy closure a node with no anchored key has an
       empty `trusted_keys` at its peers (`mycelium-core/src/context.rs:302`), so its published consent never verifies
       there; stated in the PR.
    7. **The owner republishes from its journal.** An inbound observer, on `acceptor_guard`'s pattern (`install`,
       `repair_own_record`, `src/agent/acceptor_guard.rs:349`, `:316`), republishes the record from the journal when a
       received write to `sys/grp-consent/{self}/{g}` disagrees with the journal's newest entry. **It does not repair a
       far-future-stamp forgery** (the key holds until the clock passes it), stated in the PR (open item 3).
    8. **Re-sign on revocation only, from the journal only** (N5): when a key of this node's is revoked, the node
       re-signs every consent record its journal shows joined under its current key, hooked in `revocation::revoke_key`
       after its write (above), so each of its three doors re-signs; never from KV content. A routine rotation re-signs
       nothing, and a record signed before it still verifies.
    9. **A new counter** (named in the PR, on `GET /stats` and `/metrics`) counts a genesis this node refused for lack
       of its own consent, apart from every other genesis refusal (its reason label: open item 5).
    10. **What needs what.** The journal and the vote gate need only `[persistence]`, which answering a genesis already
        requires; the signed copy needs `[tls]` and is not published without it. Without `[tls]` a genesis certificate
        is checked only for its shape (`certificate_holds`, `src/consensus.rs:3135`–`3136`: "Without `[tls]` nothing is
        signed, and the check is a shape"), so there the gate is no defence against a forger who forges votes, and the
        PR says so.
    - **Fail-first tests (planned)** — seen failing on today's code, then passing:
      `a_genesis_naming_a_node_that_never_joined_is_refused_by_that_node` (another member writes `grp/{g}/{victim}`
      and proposes a genesis naming the victim: adopted today; refused by the victim, not certified, and counted
      after); `a_join_over_a_forged_roster_entry_is_journalled` (`join_group`, both gateway join routes and the
      guardrails join, with the forged entry already present); `a_leave_over_a_forged_absence_is_journalled`;
      `a_forged_consent_record_does_not_make_a_node_consent` (signed under another key, and a replayed genuine one);
      `a_replayed_join_after_a_forged_tombstone_is_swept_is_no_consent` (N1); `a_watcher_or_governor_join_alone_is_no_consent`.
    - **Planted-fault tests (planned)** — the API is new, so each is seen failing with its named check planted out,
      then passing: `a_signed_join_re_stamped_past_the_leave_reads_as_absent` (N2, at another reader; plant: skip the
      stamp-equality check); `a_forged_consent_record_is_read_as_absent_and_counted` (each shape in promise 6; plants:
      skip the key check, skip the path check); `a_disagreeing_copy_of_its_consent_record_is_republished_from_the_journal`
      (plant: the observer does not republish); `a_revocation_re_signs_from_the_journal_not_the_store`, once per door
      — `revoke_identity_key`, `rotate_identity_on_compromise`, `POST /gateway/identity/revoke` — with a record forged
      under the revoked key not re-signed (plant: re-sign from the KV); `a_leave_past_the_budget_still_withdraws_consent`
      (M2: a full journal, a leave, then a forged roster entry and a genesis: refused; plant: a leave takes budget
      room); `an_unrecorded_leave_is_reported_by_try_leave_group_and_refuses_every_genesis` (a failing journal writer:
      `try_leave_group` returns the error and both gateway leave routes answer `503 leave_not_recorded`; after a plain
      `leave_group` too, every genesis is refused and counted `unrecorded` until a later write succeeds, then answered
      again; with no consent journal `try_leave_group` returns `Ok`; plants: `try_leave_group` swallows the error, a
      route answers success, the in-memory hold skipped after `leave_group`); `a_join_past_the_budget_records_no_consent_and_is_counted` (refused, counted, the boundary still joined;
      plant: the overflow records consent); `a_foreign_write_to_a_nodes_consent_record_is_counted_by_its_tripwire`
      (plant: the prefix left out of `SELF_OWNED_SYS_PREFIXES`); `without_tls_the_journal_gate_applies_and_nothing_is_published`
      (plant: the gate skipped without `[tls]`).
    - **Regression guards (planned)** — they pass today and must keep passing:
      `a_joined_node_still_consents_after_a_restart`; `a_governor_leave_withdraws_participation`;
      `a_routine_rotation_keeps_published_consent_verifiable`.
    - **Behaviour change:** a node that never joined `g` explicitly stops consenting to a genesis for `g` —
      **`deprecations.md` §230, reserved for this step** (not written until the PR).
  - **Step 2, after step 1 — every other roster reader assesses the other members' published consent.** *Design until
    open items 2 and 6 are answered.* Under N1-d step 2 verifies the members' `sys/grp-consent/` records (step 1's promise 6)
    next to the roster rather than signing `grp/` entries; the reader list below is unchanged. **Where step 2 reads
    membership from:** a reader that decides counts a member only when the unsigned `grp/{g}/{member}` roster entry
    is live **and** that member's published consent record verifies and says joined; the boundary keeps reading
    `grp/` only. A forged later write to the consent record still reads as absence there (below), narrowed by the
    owner's republish. **Under this AND rule step 2 closes conscription at other readers but leaves exclusion through
    a forged `grp/{g}/{member}` tombstone open** until the member rewrites `grp/` itself: `grp/` is unsigned, and the
    republish restores only `sys/grp-consent/` (open item 6 weighs the alternative). Each reader reads a
    record that does not verify as absent, and counts it. A mixed-version fleet publishes no consent records, so step 2
    **counts** a missing one for one release before it reads it as absent (O3's and O6's shape), with its own
    `deprecations.md` § then; and it holds under `[tls]` only. **As written on 2026-12-17, step 2 promised that "a
    forged tombstone of a signed live entry no longer removes the member"; under LWW that cannot be delivered** (open
    item 2). **The readers** (#1025's review, L5; found by `grep -rnE 'group_members_ctx|grp_prefix|"grp/"' src
    mycelium-core/src`, tests excluded; line numbers as of 2026-12-17, re-checked in step 2's PR):
    - `group_members_ctx` (`mycelium-core/src/ops.rs:949`) and its callers: `genesis_acceptable`
      (`src/consensus.rs:3542`), `electorate_door` (`:3257`), `declare_outcome`'s roster
      (`src/agent/electorate.rs:863`), the gateway's member lists and `is_member` (`src/agent/http/govern.rs:438`,
      `:505`, `:712`, `:738`), `cached_group_members_ctx` (`src/agent/helpers.rs:127`, `:142`; read by `group_propose`,
      `src/agent/consensus_handle.rs:221`), `suggest_leader_ctx` (`helpers.rs:193`),
      `suggest_leader_with_requirements` (`src/agent/capability_handle.rs:439`), `MeshHandle::group_members` and
      `group_quorum` (`mycelium-core/src/mesh_handle.rs:121`, `:387`);
    - direct prefix scans: `propose_inner`'s own-key read (`src/consensus.rs:1915`), `cross_propose_inner`
      (`:3627`), `declare_trust` (`src/agent/consensus_handle.rs:151`), the governor's `group_members`
      (`src/agent/membership_governor.rs:217`), the shard's group forwarding (`src/agent/tasks.rs:651`),
      `overlay_group_propose` (`src/agent/http/overlay.rs:75`), `membership_snapshot` (`src/agent/emergent.rs:380`),
      the capability-group watcher's own-`grp/` scan (`src/agent/lifecycle.rs:1462`, refreshed 2026-12-22);
    - the boundary's three KV readers (above), and the store's `grp/` notification (`mycelium-core/src/store.rs:1084`);
    - not deciding: the raw KV door's listing (`src/agent/http/authz.rs:2044`, `:2377`, `:2425`), which reports the
      entries as stored.
    - **Fail-first tests (planned, to be restated when step 2 is buildable):**
      `a_forged_consent_record_is_read_as_absent_by_every_roster_reader`,
      `a_forged_tombstone_of_a_consent_record_is_read_as_absent_counted_and_republished` (the `sys/grp-consent/`
      record only; a forged `grp/` tombstone is the stated limit above, pinned by
      `a_forged_grp_tombstone_still_excludes_a_member_until_it_rewrites_its_entry`, a test of the limit as stated),
      `a_missing_consent_record_is_counted_for_a_release`.
  - **Open items inside the row** (items 2–5 are the 2026-12-22 note's sub-questions 2–5, each with a recommendation;
    items 6 and 7 are from rounds 2 and 3 of #1126's review; the note's
    sub-question 1 is the decision above, and its sub-question 6, consent across a restart without `[persistence]`, is
    dropped: answering a genesis already requires `[persistence]`):
    1. *(Reserved: the note's sub-question 1, answered — consent moves off `grp/{g}/{self}`, above.)*
    2. **Step 2's reader-side mark.** Step 2's promise that "a forged tombstone no longer removes the member" cannot be
       delivered under LWW: the forged later write replaces the signed record at every reader that applies it. What
       step 2 can deliver is "read as absent, counted, plus the owner's republish" (step 1's promise 7). **Open:**
       should step 2 also keep a reader-side "last verified joined" mark per (group, member)? *The row's
       recommendation* (the note posed it as a question): decide
       before step 2 is buildable; the mark is `client_cert`'s fold again for every (group, node) pair, so weigh it
       against the republish window.
    3. **The far-future stamp.** The owner's republish does not repair a far-future-stamp forgery, which holds its key
       until the clock passes it (wiki [owner-signed-records](../wiki/dev/owner-signed-records.md), "A far-future stamp
       holds its key, at all three doors"). Under N1-d it cannot touch the node's own vote; it still makes the record
       absent at step 2's readers. *The row's recommendation* (the note posed it as a question): **yes** — `deprecations.md` §230 and
       `docs/features/consensus-electorates.md` state it, in step 1's PR.
    4. **The prefix name, against both scanners, in a core-crate PR sequenced first.** `sys/grp-consent/{node}/{group}`
       keeps the node segment first, as the tripwire's matcher requires (`names_self_owned_sys_key`,
       `mycelium-core/src/connection.rs:59`–`62`). *Recommendation:* check it against the substrate-namespace scanner
       and the KIND-named-constant scanner (`every_kind_constant_is_classified_for_the_gateways_doors`: name its
       constant `…PREFIX`, never `…KIND…`), and give it its `src/lib.rs` KV-namespace row, which
       `scripts/check-kv-namespaces.sh` requires. Seen on main at `bbd54765`: `grp-consent` appears nowhere in `src/`
       or `mycelium-core/src/`, and `SUBSTRATE_NAMESPACES` (`src/capability.rs:528`) lists capability namespaces
       (`llm-meta`, `schedule`, `prov-shed`, `artifact`, `locality`), not KV prefixes — the PR re-checks both.
    5. **The counter's reason label.** *The row's recommendation* (the note posed it as a question, with
       `unverified` / `left` / `absent` / `roster_mismatch`): under N1-d the node's own vote reads its journal, never a
       signature, so `unverified` does not arise there. The promise-9 counter carries `absent` (no journal entry for
       `g`), `left` (the newest entry is a leave) and `unrecorded` (a join past the budget, promise 4), so a node that
       stops founding electorates (no explicit join, an explicit leave, a full journal) shows why. A genesis refused on
       the roster with consent in hand is not "lack of its own consent", so promise 9 does not count it; if step 1's PR
       counts it (M6), it is a separate `roster_mismatch` label, named there. `unrecorded` also counts a genesis
       refused while a failed leave is held (promise 4 (b)).
    6. **Step 2's membership source** (round 2 of #1126's review; open, no recommendation yet). The alternative to the
       AND rule: a deciding reader takes membership from the **verified consent record alone**, `grp/` read for the
       boundary only. That narrows exclusion to the republish window (and far-future stamps, item 3), since the owner
       republishes the consent record and nothing else decides. It conflicts with automation: an automated leave
       tombstones only `grp/` and never touches the journal or the consent record (N6), so under it a node the governor
       drained would still count as a member at other readers. The trade-off is to be weighed before step 2 is
       buildable.
    7. **The consent-journal seam's name and type** (round 3 of #1126's review; for step 1's PR). The shape is decided
       (promise 4 (a): a hook on `CoreCtx` the agent installs at start, on the `InboundObserver` pattern); the field
       name, its signature and its `try_leave_group` error type are named in step 1's PR.
  - **Superseded: step 1 as decided on 2026-12-17** (kept as history, in summary — git keeps the verbatim text,
    e.g. `git show 4deb0379:docs/plans/identity-and-lifecycle.md`; replaced by the decision of 2026-12-22 above).
    Step 1 then made the node's own `grp/{g}/{self}` entry the consent record: (1) on every explicit join or leave the
    node writes that entry, or its leave (tombstone), signed under its own node key, binding the group, the node, joined
    or left, and the entry's stamp, even when the KV already shows it present or absent; (2) explicit joins as in
    promise 2 above; (3) `genesis_acceptable` votes yes only when this node's own entry verifies under this node's key
    and says joined, the roster comparison a second check; (4) durable through the WAL and verified again at read after
    a restart, a forged overwrite reading as no consent; (5) the counter; (6) holds only under `[tls]`. #1025's confirm
    round then recorded four design questions, **each answered on 2026-12-22**:
    - **N1 · A signed leave cannot be a KV tombstone** — a tombstone carries no value (`mycelium-core/src/store.rs:746`,
      `:942`) and is swept, after which an old signed join replays into the empty slot; options (a) a live signed
      "left" value, (b) a high-water mark only the node writes. *Answered:* N1-d (above).
    - **N2 · The signed stamp must equal the entry's stamp**, or a forger re-wraps old signed join bytes under a fresh
      stamp. *Answered:* N2-a (above).
    - **N5 · A re-key orphans the signed joins**, and step 2 needs a defined `NodeId` → key binding. *Answered:* N5
      (above) — `trusted_keys`, re-sign on revocation from the journal.
    - **N6 · The node's own watcher or governor overwrites its signed entry unsigned** (`emit_membership`); does that
      read as a leave or as no consent? *Answered:* N6 (above) — automation never writes the journal, and an automated
      leave withdraws participation through the roster check.
  - **Does not:** change an electorate already adopted, the electorate routes (§227 reads only a verified electorate),
    `grp/`'s shapes or any `grp/` reader in step 1, or
    [the self-certified genesis](../operations/what-is-proven.md#electorate-genesis-needs-more-than-its-own-members)
    (a record naming only its author), which is a different gap. **Pages that change with it:**
    `docs/features/consensus-electorates.md`; `docs/features/signal-mesh.md:28` (rule 5: `try_leave_group` beside
    `leave_group`); the owner-signed-records `grp/` row and a new `sys/grp-consent/` row; `src/lib.rs`'s KV-namespace
    table; `docs/guide/error-handling.md` (`503 leave_not_recorded` from the gateway's leave routes, beside the
    group-join guidance under `ConsistencyError`); and each page that shows `leave_group`, pointed at
    `try_leave_group` where a caller needs to know the leave was recorded — `docs/guide/03-signals.md:208`,
    `docs/guide/04-consensus.md:71`, `docs/guide/cookbook.md:130`, `ROADMAP.md:434` and the
    `mycelium-guardrails/src/apply.rs:51` doc comment. **Home:** this item.
- **O17 · A cancel's answer is bounded; past the bound it is `DeliveryUnknown`** *(**buildable** — the maintainer's
  decision of 2026-12-17; the wire shape, the bound's span, the doors and the apply test by **the lead's decision of
  2026-12-17, delegated, checked against Promise Theory** (#1025's review, H1, M3, M4, L1, L2); from O10's and O12's
  open tail, where only the caller's answer waits for the disk; **built 2026-12-17 (#1028, §231), not yet closed on evidence**)*.
  - **Today.** At `/a2a` `tasks/cancel` (and `CancelTask`; `handle_tasks_cancel`, `src/agent/a2a.rs:1345`) the door
    takes the task's `DecidingGuard` (`begin_deciding`, `src/agent/call_cancel.rs:767`), calls `cancel_at_door`
    (`call_cancel.rs:914`), which forwards the signed revocation on a task of its own at once (§9 O10) and then awaits
    `finish_revoke` (`src/agent/call_issuer.rs:501`) → `write_durable` (`:347`) → `kv_set_requiring_sync`
    (`mycelium-core/src/ops.rs:775`) → the WAL's `append_sync` (`mycelium-core/src/persistence.rs:631`) with **no
    bound**; where a send is parked it then waits for the forward's answer (`forwarded_class`, up to
    `CANCEL_FORWARD_TIMEOUT_MS` + 1 s). An unknown outcome is answered today as a JSON-RPC **error** `-32603`
    (`answer_from_record`, `a2a.rs:1463`). The provider's stop has already gone out; only the caller's answer waits.
  - **Why this design (Promise Theory and the receipts ADR).** The gateway promises only what it knows. When it answers
    it knows it signed and forwarded the revocation; it does not yet know the record is on disk. Under
    [`docs/design/contracts-receipts.md`](../design/contracts-receipts.md) §2, rule 3, **a timeout returns partial
    evidence or `DeliveryUnknown`, never a negative**. So past the bound the door answers what it knows — the task as it
    stands, marked delivery-unknown — and the write goes on. That answer is a result, not an error: an error reads as
    the cancel refused, which is a negative.
  - **The promises:**
    1. **A configurable bound** (name settled in the PR, a gateway setting, validated), **default 5 s**, matching the
       evidence journal's ack bound (`ACK_TIMEOUT`, `src/agent/journal.rs:93`). It covers **the whole answer, measured
       from the request's arrival** — the revoke's durable write and, where a send is parked, the forward's wait
       (`CANCEL_FORWARD_TIMEOUT_MS` + 1 s) — not each wait separately.
    2. **The wire shape past the bound:** a JSON-RPC **result** carrying the task as it stands — its current state,
       never `canceled` — with `metadata.mycelium.cancel = "delivery_unknown"` on the task (A2A's `Task.metadata`, the
       extension map this door already reads for `metadata.skillId`; the `mycelium` block as `mycelium-reason`'s
       OpenAI-shaped reply carries its own, `mycelium-reason/src/http.rs:427`), in every generation, the legacy one
       included. It is told apart from `NotDurable`'s `-32603` **error** by structure — `result` against `error`, and
       the marker — never by message text.
    3. **The guard moves with the write, and is dropped last.** The `DecidingGuard` passes to the background task, which
       in this order: (i) applies the revoking checkpoint to the gateway's KV (after its sync, as
       `kv_set_requiring_sync` applies); (ii) decides a parked send's answer (`forwarded_class`, then
       `record_parked_completion` where the provider says the work completed); (iii) writes the task's record
       (`canceled`, or the completed send's); and only then (iv) drops the guard. ER26's single-reading rule is kept: a
       send that completes meanwhile parks and waits at `TaskReservation::settle` (`src/agent/a2a.rs:445`–`458`,
       `call.decided().await`), so it reads the record the background task wrote, one way.
    4. **A repeat cancel with the same task id** (the operation's identity at this door) **joins** the write in flight —
       bounded again from its own arrival — and starts no second write; once the write has settled it returns the final
       state: `canceled`, or the `NotDurable` refusal (`-32603`). A repeat cancel **after** a `NotDurable` starts a fresh
       write, as today (`src/agent/a2a.rs:1320`–`1323`: the task is kept "so the caller can cancel again").
    5. **The write is not cancelled by the bound.** It runs on a task of its own, not under a timeout that drops it, so
       it is synced, applied and gossiped as an unbounded one is.
    6. Counted: answers given delivery-unknown at the bound (counter named in the PR).
  - **The doors, enumerated** (`grep -rn 'cancel_at_door(\|call_issuer::revoke(\|call_cancel::cancel(' src`):
    - `/a2a` `tasks/cancel` and `CancelTask` — promises 1–6.
    - `/mcp` `notifications/cancelled` (`src/agent/http/mcp_bridge.rs:109`–`121`, through `cancel_mcp_call`,
      `call_cancel.rs:1059`): its HTTP 202 now waits on `finish_revoke`. It answers **202 at once** — 202 names only
      "accepted" — and the write runs in the background with promise 5's guarantee.
    - **The dispatch-side revokes**, both bounded the same way, the write continuing in the background with promise 5's
      guarantee: `cancelled_before_sent` (`call_cancel.rs:893`), which answers a call cancelled before it was sent, and
      the `not_sent` revoke in `src/agent/gateway_caller.rs:1051` (#864). Their answers are about the send — it did
      not go — which is true whether or not the revocation is yet on disk, and the mandate never left this node.
    - **The Rust verb `cancel_call`** (`call_cancel.rs:1348`, through `cancel`, `:295`) — **out of this row.** Its
      `CancelReceipt` exists only once the revocation is on disk, so a bounded answer needs a new variant, a source
      break; and a caller that wraps it in its own timeout drops the future, which can leave the revocation synced but
      not applied — the hazard promise 5 rules out at the doors. A bounded variant is its own row.
  - **Fail-first tests (planned):**
    - `a_cancel_whose_record_is_held_past_the_bound_answers_delivery_unknown` — the revoke write held at the existing
      `before_revoke_write` gate (`call_issuer.rs`): asserts a JSON-RPC `result` (no `error`), the task's state as it
      stood (not `canceled`) and `metadata.mycelium.cancel == "delivery_unknown"`, within the bound of the request; today
      the answer waits for the gate.
    - `after_the_bound_the_released_revoke_is_applied_and_gossiped` — the same, then the gate released: the gateway's
      KV holds the revoking checkpoint (applied, not merely synced) and the provider's KV receives it. A naive timeout
      that drops the write fails it.
    - `a_parked_send_is_answered_within_the_bound`; `a_send_completing_during_the_background_write_is_decided_once`.
    - `a_repeat_cancel_after_the_write_lands_returns_canceled`; `a_repeat_cancel_while_the_write_is_held_starts_no_second_write`;
      `a_background_write_the_disk_refuses_is_answered_not_durable_on_repeat`;
      `a_repeat_cancel_after_not_durable_starts_a_fresh_write`.
    - `mcp_notifications_cancelled_answers_202_while_the_write_is_held`;
      `a_call_cancelled_before_sent_answers_within_the_bound`; `a_not_sent_dispatch_answers_within_the_bound`.
  - **Behaviour change:** a `tasks/cancel` that used to wait for the disk answers at the bound with a result marked
    delivery-unknown, and `notifications/cancelled` answers at once — **`deprecations.md` §231, reserved for this row**
    (not written until the PR).
  - **Does not:** change the forward or the provider's stop (O10), or the journals' sync (O12). **Pages that change
    with it:** `docs/features/a2a.md` and `docs/features/mandates.md` (cancelling a call) with their `registry.toml`
    entries, `docs/features/mcp-tools.md` for the 202, `docs/reference/configuration.md` for the setting. **Home:**
    this item.
- **O18 · Re-measure `PEER_WRITE_STALL_DEFAULT_MS` now that a `flush` receiver batches its syncs** *(**buildable** —
  the maintainer's decision of 2026-12-17; the floor and the test by **the lead's decision of 2026-12-17, delegated,
  checked against Promise Theory** (#1025's review, M5, L3); O11's recorded follow-up, "to be re-measured and decided
  in its own PR"; not built)*.
  - **Today.** `PEER_WRITE_STALL_DEFAULT_MS` is 1 140 000 ms (`mycelium-core/src/config.rs:1265`), 1.5 × a 760 s worst
    anti-entropy chunk apply measured 2026-10-11 when a `flush` receiver synced each entry
    (`worst_case_chunk_apply_with_an_fsync_wal`, `src/resource_bounds_tests.rs:271`, `#[ignore]`, run by hand;
    `WORST_CHUNK_APPLY` in `mycelium-core/src/stall.rs:219`). O11's two PRs removed the per-entry sync, so the default
    is stale-high: a peer that accepts and never reads parks the writer and its queue for 19 minutes
    ([what-is-proven](../operations/what-is-proven.md#write-side-against-slow-reader)).
  - **Why this design (Promise Theory).** A sender cannot know the receiver's `sync_mode` or its state, so its bound is
    a promise about **its own** resources — how long it holds a writer and its queue for one peer — derived from what
    a healthy receiver can do. There is no busy-signal coupling: the receiver promises nothing about its progress, and
    the sender does not ask it to. The floor keeps the sending side's promise no shorter than the receiving side's:
    a frame in flight may stall `peer_read_stall_timeout_ms` (60 s by default, `config.rs`) before a receiver gives up
    on it, so a sender should not give up sooner.
  - **The promises:**
    1. **Step 1, the measurement:** the worst chunk apply under today's receiver, with the same test (renamed if the PR
       finds a clearer name), the same chunk (~145 000 tombstones, `flush` and `async`) and the same build as the
       2026-10-11 figure, in **three runs**: quiet; under load (#1012's review named this bound as **the likely door**
       for a live peer's write failing under starvation, `docs/wiki/dev/.log/2026-12-15-load-flakes.md`, and a lower
       default meets that sooner); and on a **slow disk** — required if a slow volume is available, and if none is, the
       row's closure says so and the floor carries that risk. Each recorded with the platform, build, disk and commit in
       `docs/reference/configuration.md` and `docs/operations/tuning.md`.
    2. **Step 2, the default:** **max(1.5 × the worst of the three runs, 60 s)**, where 60 s is
       `peer_read_stall_timeout_ms`'s default; `WORST_CHUNK_APPLY` updated; every page that states 1 140 s or
       "stale-high" corrected — `configuration.md`, `tuning.md`, `what-is-proven.md`, `docs/design/control-lane.md`,
       `docs/threat-model.md:205`, the wiki's runtime-invariants page.
    3. `outbound_stalls` stays the operator's signal; the PR states it in the deprecations §.
    - **Fail-first test (planned), checkable rather than a pinned constant:**
      `a_peer_that_never_reads_is_cut_within_the_new_default` (`mycelium-core/src/writer.rs`, beside
      `a_stalled_write_times_out_and_the_queue_drains`, `:1500`, on a current-thread runtime with tokio's clock paused):
      the real peer writer, spawned by `get_or_spawn_writer` with `WriterTiming::from_config(&GossipConfig::default())`
      counting into a stall counter, floods a `never_reading_peer`; the test asserts the stall is counted and that the
      paused clock's elapsed time when it is counted is at most the new default plus one second. On today's 1 140 s
      default the count comes only at 1 140 s, so the test fails. Beside it,
      `the_write_stall_default_is_derived_from_the_recorded_runs`: the three recorded figures are kept as constants with
      their dates, and the default is asserted to equal max(1.5 × their maximum, the read-stall default), so a later
      re-measurement that raises a figure fails until the default follows.
    - **Behaviour change:** a lower default — **`deprecations.md` §232, reserved for this row** (not written until the
      PR).
  - **Does not:** add a rate floor or a receiver progress signal (what-is-proven's stated limit stays), or change the
    read side's bounds. **Home:** this item.
