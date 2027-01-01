# Grants

## What it is

A **grant** is approval that is default-deny: for a tool the agent's policy lists in `require_grant_for`, the agent's
`Invoking` transition waits for a grant and is refused on silence — the [grant](../guide/00-concepts.md#grant) entry.
A grant is a [scoped mandate](../guide/00-concepts.md#mandate) a supervisor issues for one call, bound to the tool,
the arguments' digest, the requesting agent's identity and the policy revision it was approved under, with an expiry.
It is verified where the action is enforced, not where a button is pressed: the agent's state machine checks it before
`Invoking`, the gateway's preflight checks it again, and a provider with `with_provider_enforcement()` checks it a
third time. The veto mode (`require_approval_for`) stays what it is and says so: *veto, not grant* — an absent
supervisor approves there.

## When to use it, and when not

- **Use it when** a tool's effect is one a human or a supervising agent must approve *per call* — a payment, a
  deployment — and a missing supervisor must mean the call does not run.
- **Not when** you need a fast path that tolerates an absent supervisor (that is the veto mode, labelled as such in
  `strength_report()`), or when the node attaches no execution authority and no identity: a grant is verified by the
  node's authority with a possession proof signed by its identity, so both are needed, and the gateway issues a grant
  only where an evaluator decides who may.

## Turn it on

This feature is turned on in code.

- [`AgentPolicy`](../../src/agent/state_machine.rs) — its `require_grant_for` lists the tools, its `grant_window` how
  long the agent waits (default 30 s, read on the wall clock).
- [`AgentStateMachine::transition_invoking`](../../src/agent/state_machine.rs) — the agent's door: writes the request
  under `grant/{agent}/{request}` (the tool, the arguments' digest and a bounded rendering, the policy revision, the
  expiry), waits for `…/issued`, verifies the grant with the node's [`ExecutionAuthority`](../../src/agent/gateway_authority.rs)
  and returns it for the call's `_meta.mandate`. A plain `transition` to a grant-required tool is refused: it carries
  no arguments to bind.
- [`gw_grants_pending`](../../src/agent/http/grants.rs), [`gw_grant_decide`](../../src/agent/http/grants.rs) and
  [`gw_grant_revoke`](../../src/agent/http/grants.rs) — the supervisor's door: `GET /gateway/grants/pending`
  (`grant:read`), `POST /gateway/grants/{agent}/{request}` (`grant:issue` or `grant:relay`) with
  `{"decision": "issue"|"refuse", "ttl_secs", "reason", "signed"}`, the decider's signature naming the block (the
  block is the request record's tool, resource, digest and expiry; a decision naming none is `403
  decision_names_nothing` by default, below), and `POST /gateway/grants/{agent}/{request}/revoke`
  (the same scopes) with `{"reason", "signed"}` at the node that issued. `GET /gateway/grants/issued/{request}` (`grant:read`,
  [`gw_grants_issued`](../../src/agent/http/grants.rs)) is what a supervisor reads before that: for each holder with this
  request, the state this node can vouch for and the grant it signed, with the arguments of the request's record. **It shows every
  holder's grants, as `pending` shows every holder's requests:** whoever holds `grant:read` reads both. A holder needs only
  `mcp:invoke`, which does not open it, and reads its own grant at `GET /gateway/grants/request/{request}`. In a build without
  `compliance` there are no scopes, and any valid bearer opens both. To read a grant is not to hold it: a call needs the
  holder's key. **A body without `signed` is refused `403
  decision_unsigned`, whichever scope the bearer holds** (signed decisions below). Issuing, refusing and revoking are actions the evaluator sees (`grant.issue` · `grant.refuse` ·
  `grant.revoke` on `tool:{tool}@{agent node}`, the caller as the actor; a `503 not_durable` on revoke means the supervisor
  owes a retry: the revocation is in force and sent, and this node's log does not have it, [below](#what-it-guarantees-and-what-it-does-not)): a client holding `grant:issue` is not thereby
  an approver of everything, and a gateway with no evaluator answers nothing. The two scopes are checked only in a build
  with `compliance` (the published node has it); without it any valid bearer reaches the routes and the evaluator
  alone decides. The revoke acts only on the grant recorded at the path's `…/issued` that this node signed (under any
  key it has held), held by the path's agent, and **answering the path's request** — its term the request, its scope
  `grant:{request}`: any other record, a genuine grant copied from another request included, is refused
  `409 unreadable_grant` and nothing is revoked. The agent's wait and `GET /gateway/grants/request/{request}` read such
  a copy as no answer. Each such **read** is counted on `/stats` as `grant_issued_refused` (`revoke` · `agent_wait` ·
  `status`); the SDKs poll every 0.5 s, so one copy counts once per poll. **A member who removes or writes over `…/issued` still
  prevents a revocation** ([#1219](https://github.com/RichardTathata/mycelium/issues/1219), *not built*): the route needs the grant's body, and refusing beats
  revoking the wrong term. A
  grant is issued for an agent on this
  node or on a fleet member this node holds the key of; the agent's node decides whether that issuer may
  ([`entitle_grants_from_fleet`](../../src/mandate/grant.rs)). [`gw_grants_stream`](../../src/agent/http/grants.rs) —
  `GET /gateway/grants/stream` (`grant:read`): the open requests as they come, `grant_request` once each (the standing
  ones first, as a backlog) and `grant_answered` when one this stream reported is issued, refused or revoked. The SDKs'
  verbs are `grants_pending` / `grant_decide` / `grant_revoke` and `grants_stream` (`grantsPending` / `grantDecide` /
  `grantRevoke` / `grantsStream`).
- [`gw_grant_request`](../../src/agent/http/grants.rs) and [`gw_grant_request_status`](../../src/agent/http/grants.rs) —
  a grant **held by a client principal** (identity-and-lifecycle I1): a service with a client certificate on record
  asks with `POST /gateway/grants/request` (`mcp:invoke`, `{"tool", "arguments", "arguments_class", "window_secs"}`)
  and reads the answer at `GET /gateway/grants/request/{request}` (`pending`, `issued` with the signed grant,
  `refused`, `revoked`, `barred`, `expired`). The request lands under `grant/{hex(principal)}/{request}` — a node principal is
  written as it is, a client's principal in hex ([`grant_holder_segment`](../../src/agent/gateway_authority.rs)) — in
  the record shape the agent's door writes ([`grant_request_record`](../../src/agent/state_machine.rs): a classified
  argument set is withheld, since a client has no policy listing renderable classes), so the supervisor's pending
  list, stream and decision door serve both; the decision and revocation doors take the row's `agent` — the
  principal, percent-encoded as the SDKs send it — or the hex segment. A request standing for the same tool and
  arguments is answered again (`"reused": true`); past `MAX_PENDING_GRANT_REQUESTS_PER_CLIENT` (16) standing requests
  the door refuses `429 too_many_pending` — a **soft** bound: the scan and the write are separate steps, so requests
  racing at one gateway, or arriving at two, can each pass it and the reuse, and the gateway's rate limits are the hard
  bound; each request written is counted (`mycelium_grants_requested_total`) and
  sealed into the audit chain where the build has one (`compliance`); its id names the gateway that wrote it. The
  client proves possession with its client-certificate key: an execution authority attached to the node is fed each
  client principal's current key, replaced only by a newer issuance
  ([`SharedExternalIssuers`](../../src/knowledge/issuer.rs)). A client key verifies a possession proof and nothing
  else — no mandate, checkpoint, cohort declaration or removal (`verify_record_by` reads configured keys only). The
  issue signs the resource it evaluated into the grant (`bound:resource:{resource}`,
  [`grant_resource`](../../src/mandate/grant.rs)), and the revocation evaluates that one — `tool:{tool}@{provider}`
  for a client, the provider resolved at request time — so revoking needs no live provider — and the issuing node revokes it after a `rotate_identity` too, since the record
  is checked against every key the node has held. The grant itself ends with the key that signed it: a rotation retires that key, a
  provider then refuses the grant (`SignedUnderRevokedKey`), and its holder asks again; the resource is carried,
  not checked against a call's. A principal without a certificate on record is refused (`not_a_client_holder`,
  `not_a_member`). From the SDKs: `McpClient.request_grant` / `requestGrant`, `grant_status` / `grantStatus`,
  `wait_for_grant` / `waitForGrant`, and `call_tool(…, grant=…)` / `callTool(…, { grant })`, which proves possession
  with the client's key ([client certificates](client-certificates.md)). The tests are in [`src/agent/client_grant_tests.rs`](../../src/agent/client_grant_tests.rs):
  `a_grant_held_by_a_client_principal_is_requested_issued_presented_and_revoked`,
  `a_client_grant_is_revoked_against_its_issued_resource_with_the_provider_gone` (two nodes),
  `a_possession_proof_by_a_superseded_client_key_is_refused`,
  `the_status_route_reads_a_grant_copied_from_another_request_as_no_answer` and
  `the_request_door_reuses_a_standing_request_bounds_them_and_withholds_a_classified_rendering`.
- **Signed decisions** (identity-and-lifecycle I3, D3 and D5): a supervisor holding a client certificate signs its
  answer — issue, refuse or revoke — and the node it is addressed to records **the signer** as the decision's actor,
  whoever carries it. The decision routes admit `grant:issue` on the bearer **or** `grant:relay`; under `grant:relay`
  the body must carry `signed` ([`SignedDecision`](../../src/agent/grant_decision.rs), over
  [`grant_decision_payload`](../../src/agent/grant_decision.rs)), and the relay decides nothing itself.
  - What is checked, in order: that it was signed for this fleet, by the id it carries as `signed.f`, else
    `403 decision_wrong_fleet`; the signature under the key it carries, for this fleet and as the kind its decider's principal says
    ([the format](../reference/signatures.md#what-a-client-and-a-supervisor-sign)), and that key the decider's current client key
    on record here, else `403 not_the_decider` (a different body's terms also fail here, since they are signed); the
    signed holder and request the route's path, else `403 decision_retargeted`; the signed node this one, else
    `409 not_addressed_here`; the decider's clock inside the caller envelope's window — at most
    `CALLER_CONTEXT_MAX_AGE_MS` (300 s) plus `max_clock_drift_ms` into the past and `max_clock_drift_ms` into the
    future (`max_clock_drift_ms` defaults to 300 s, so 600 s and 300 s; set to 0, 300 s each way) — else `403 stale`;
    the decider
    holding `grant:issue` at this gateway — a named token of the gateway's issuer whose principal it is — else
    `403 decider_lacks_scope`. An unsigned body is `403 decision_unsigned`, whichever scope the bearer holds; a token holding
    neither scope is `403 insufficient scope`, naming both (`required_scope`, `or_scope`). At a gateway without
    `gateway_identity_issuer` a signed decision is `409 gateway_identity_issuer_unset`, as I1's doors refuse a signed
    call.
  - **The grade** (identity-and-lifecycle I7): the signed bytes say whether there is a grade, and which
    ([`grant_decision_payload`](../../src/agent/grant_decision.rs)), sent as `signed.grade`. A service names
    none, or `service`; any other is `403 decision_grade_mismatch`. A
    [consent principal](consent-certificates.md) (`consent:{issuer}/{name}`, a P-256 key) names its certificate's
    grade, and holds `grant:issue` through `gateway_consent_principals`, never through a named token; the entry names
    the grade accepted for it, and a decision at another grade is `403 decision_grade_not_accepted`. The evidence
    record carries `signed_with`: the key's kind, the grade, whose statement the grade is (`grade_source`; for a
    consent key the issuing operator's, which no node can check) and which certificate it was read from. A refusal's
    record carries an unsigned copy, which a member can rewrite; an issue's and a revocation's carry none.
    A request under a `consent:` holder is answered `409 consent_holder`: a consent principal never holds a grant.
  - **One answer per request** (#754's review): a decision takes a claim on its request at this node before it reads
    the request and holds it until the answer is written, so concurrent copies of one decision — issue or
    revoke — are answered once; the rest `409 decision_in_flight` while it runs, `already_answered` or
    `already_revoked` after (`concurrent_copies_of_one_decision_are_answered_once`). An issue never writes a checkpoint
    below one already written, so a revocation's stands. **Not serialised:** two gateways answering one request at
    once — each signs its own grant, and the KV keeps the later write.
  - The evaluator then decides with the decider as the actor, as for any decision, and the evidence record's
    `subject` is the decider. The grant's `purpose` names the decider and the relay.
  - **What is kept, and what re-verifies it** (#754's review): the evidence record's `signed_decision` holds the signed
    body (the fleet's id, the decider, node, holder, request, clock, key and signature), the decision's terms and `relayed_by`. `SignedDecision::verify_signature`
    re-checks the signature from those fields and the id of the fleet the record is of; whether its key was the decider's current client key at `t` is read
    from the decider's `sys/client-cert/` records. **`verify_signature` checks the signature only**, so a re-verifier
    must also check that the signature is this record's:
    - pass `verify_signature` the id of **the fleet whose record it is**, not the body's `f`, and the record's **own** decision and terms: the decision its own `operation` names
      (`grant.issue`, `grant.refuse`, `grant.revoke`) — the record's fact, not the body's — with the `ttl_secs` and
      `reason` kept beside the body in `signed_decision`;
    - compare `signed.decider` with the record's `subject`;
    - compare the signed `request`, `agent` and `node` with the record: the request and holder its path names
      (`grant/{holder}/{request}/…`) and the node that wrote it.

    A record naming another actor, request or node than its signed body, or whose terms the signature does not cover,
    is not re-verified. The evidence journal is node-local and append-only, and the KV records
    are writable by any member, so the journal is the record to trust.
  - **Every supervisor needs a certificate to sign with** ([upgrade note](../guide/deprecations.md#259-a-grant-decision-without-its-deciders-signature-is-refused-whichever-scope-the-bearer-holds-2460-1068)): a service principal's
    [client certificate](client-certificates.md), or a person's [consent certificate](consent-certificates.md). A
    supervisor this gateway knows only through OIDC or a positional token has no key it can check, and decides nothing
    until it has one (a consent principal can issue and refuse, and no shipped tool signs its revocation: revoke as a
    service principal); so does every supervisor at a gateway without `[tls]` or `gateway_identity_issuer`. A refused
    decision is counted under `decision_unsigned` in `/stats` `grant_decisions_refused` and
    `mycelium_grant_decision_refusals_total{code}`; `/stats` `grant_decisions_unsigned` stays at zero.
  - **A decision names what its decider saw** (identity-and-lifecycle I7-S, PR 1; the maintainer's decisions of
    2026-11-20). An issue or refusal names the request record's `tool`, `resource`, `arguments_digest` and
    `expires_at_ms` inside the signature, after the grade (`signed.shown`,
    `grant_decision_payload`; a block requires a grade, so a service names `service`). The node the decision is addressed to:
    - checks **its own record against itself, for every decision**: its `request` and `agent` are the
      path's, and its `resource` is `tool:{tool}@{node}` — else `409 unreadable_request`, naming the field;
    - compares the block with that record field by field — the digest **byte for byte, as the record writes it**, never
      recomputed (a request recorded under the pre-I3 form is named in that form; such a request is refused at issue
      and its grant at use since §241) — and refuses a difference `409
      decision_names_another_request`, naming the field, counted (`/stats` `grant_decisions_naming_another`,
      `mycelium_gateway_decisions_mismatched_total{field}`), before the evaluator is asked; then an answer already
      written is `409 already_answered` — also for a re-send after the request's window — and only then is a block
      whose expiry has passed `410 expired`;
    - refuses a consent decider's issue or refusal with no block `decision_shown_missing`, a block with no grade `400
      decision_shown_ungraded`, a block on a revocation `400 decision_shown_on_revoke` (a revocation names the grant at
      its path), and a signed body with `shown` beside `signed` `400 bad_request`;
    - refuses a service's issue or refusal **naming nothing** `403 decision_names_nothing`, unless the
      gateway sets `gateway_accept_unnamed_decisions` — one release only, each one answered counted (`/stats`
      `grant_decisions_unnamed`, `mycelium_gateway_decisions_unnamed_total{decision}`; `deprecations.md` §123).

    So a member who rewrites the request record after the decider read it no longer moves the decision onto another
    tool, resource, digest or expiry (#813's review, F1, the rewrite half). **The provider is unchanged, and trusts the
    issuer for the decider's half:** it verifies a grant signed by an entitled issuer and the holder's possession
    proof, and holds neither the decider's certificate standing, nor `gateway_consent_principals`, nor the grade
    policy; the issuing node's evidence journal keeps the signed body with its block, which re-verifies from the
    record alone. The listings (`pending`, the stream, A2A's open-request watch) show a request only as the node that
    asked signed it (below).
  - **The node remembers what it answered** (identity-and-lifecycle I7-S, PR 2; #813's review, F1, the replay half).
    Before, a replay found the request answered only in the KV (`…/issued`, `…/refused`), records any
    member can tombstone — with one gone, the same signed body was admitted again inside its window, up to **900 s of
    node time** at the default drift. Now the addressed node keeps **its own record of the answers it gave**: a journal
    under `[persistence]` (`grants/decisions.journal`, stream `grant/decisions`, never gossiped), appended and fsynced
    before the answer's KV record is written, folded back at start. An issue or refusal of a request it answered is
    `409 already_answered` **whatever the KV holds**; when the KV no longer holds the answer the refusal says so and is
    counted (`/stats` `grant_decision_memory.answered_off_record`, `mycelium_grant_decision_memory_refusals_total{reason}`).
    The KV may lack it because a member tombstoned it, the collector removed it, or the node stopped between the
    journal's fsync and the KV write — then the request is answered, with no KV record, until the answer's bound. Every
    decider is covered — a service's decision and a consent decider's. The signature is
    checked fresh again under the per-request claim, at the instant the memory is read.
    - **A revocation is on the denial side, and the memory never blocks one.** `409 already_revoked` is answered only where both records
      of it stand as this node signs them today; otherwise it is **written again** (counted `revocations_restated`). A revocation is journaled **best-effort**, after it is offered
      to the execution authority and swept: a journal that will not take it is counted
      (`revocation_journal_failures`) and both records are written all the same, and kept while the process runs, the route answering
      as the KV write does — the revocation's promise is to reach the agent's node and the provider, and a re-issue is
      already refused by the issue's answer and the verified sequence-2 checkpoint.
    - **How long:** an answer is held until the latest of its signature's admission span (`t` plus 300 s plus the
      drift behind, plus 1 ms), the request's expiry, and — for an issue or a revocation — the grant's `valid_until`;
      **capped at an hour after it is recorded**, or at the signature's admission span when a large `max_clock_drift_ms`
      makes that longer (the request's expiry is the record's, which a member can rewrite).
      The memory is pruned past that, and the journal compacted, when it has doubled since its last prune.
    - **Where it cannot remember — the start fence.** A node with no `[persistence]`, a journal **that did not exist
      before this start** (a node's first start, or one deleted with the WAL kept), a journal **that is empty** (nothing
      answered since its last compaction, or the file a refused start created — #1069), or a journal holding an entry
      that did not decode, cannot vouch for an earlier process's answers. It refuses a signed **issue** an earlier process
      could have admitted (signed before this start plus the drift bound ahead) `409 decision_predates_start`, counted
      (`before_start`). A decider signs again once the fence has passed: **at most `max_clock_drift_ms` after the
      start, 300 s at the default** — so a gateway's first start under `[persistence]` pays one fence window too, and
      so may a later one: since an empty journal remembers nothing, `before_start` refusals can rise for a gateway that
      answers rarely (each restart after its answers have been compacted away pays the window). A
      refusal and a revocation are not fenced (replaying either is idempotent or on the denial side). A memory whose start was never marked fences every signed issue.
      `/stats` `grant_decision_memory.remembers` says which a node is.
    - **The fence is lifted for a request this process created** (#1068, PR 1; `deprecations.md` §249). No earlier
      process can have answered a request this one minted after its start — at `POST /gateway/grants/request` or at a
      node agent's grant-required call — so a signed issue on it is admitted at once, counted
      `fence_lifted_minted_here`, when: the request id ends with this start's tag (the start's time and 64 bits from the OS's cryptographic source drawn
      at it, so no earlier process minted that id and no member wrote one for an earlier process to answer); this
      process recorded the request when it minted it (in memory, never the KV); the decision's signed `shown` block
      names exactly what was minted, not the KV record a member can rewrite; and it was signed no earlier than the
      mint less the drift bound ahead. An unnamed signed decision (`gateway_accept_unnamed_decisions`) names nothing to
      compare and stays fenced. The memory holds at most 4 096 minted requests; past that, after the expired are
      pruned, a request is not recorded and stays fenced (`minted_unrecorded`); `minted` is its size. **Not built:** a
      request created on another node (a node agent on a member, decided at this gateway) is not this process's, and
      stays fenced for the drift bound after the gateway's start where it cannot remember — such a gateway needs
      `[persistence]` and a journal that remembers, or its supervisors wait out the window; closing it needs the
      requesting node to sign its request.
    - **An answer whose KV write fails is withdrawn** from the memory in this process, so the retry the route asks for
      is admitted. The withdrawal is journaled only when the write is known never to reach the disk (`store_full`, a
      rejected write): a write whose durability was not established may still be in the WAL and come back at a
      restart, so its answer stays on the journal and a restart remembers it.
    - **`…/checkpoint` is read only as this node's**: an issue refuses `already_revoked` on a checkpoint beside the
      request only when it is signed by a key of this node, for this request's scope; a copy of another grant's or a
      forgery is read as absent and counted (`checkpoints_unverified`; #819's review).
    - **An issue is journaled with the grant itself, and the revoke route goes by that**
      ([#1219](https://github.com/RichardTathata/mycelium/issues/1219)). A member who removes `…/issued`, or writes a copy or garbage
      there, prevents no revocation: the node ends the grant it remembers, asks the evaluator about the resource it was issued on, and
      counts a record that says otherwise (`grant_issued_refused.revoke`). A node that does not remember goes by the
      record, `404 not_issued` where there is none and `409 unreadable_grant` where it is not the node's grant for this request: one
      without `[persistence]`, or that lost its journal, after a restart. **There a member can still prevent a revocation, until the grant ends**, at most an hour
      after its issue. Give a gateway that issues grants `[persistence]`, and keep `grants/decisions.journal`
      with the rest of its directory. A provider whose clock is behind takes a grant a little past its end, by when the issuing node no longer remembers
      it: a revocation then goes by the record, too.
    - **Not built:** two gateways answering one request each remember only their own answer (the claim serialises one
      node's decisions); a journal entry corrupted inside a complete frame is skipped, counted
      (`journal_undecoded`), and raises the start fence.
  - From the SDKs: `grant_decide(record, decision, …, signer=…)` / `grantDecide(record, decision, { signer })`, the
    record as `grants_pending()` / `grantsPending()` lists it or the stream reports it, naming its block
    (`shown_from_record` / `shownFromRecord`); the ids-only form is kept for one release, deprecated (a gateway after
    I7-S refuses it by default). `grant_revoke(…, signer=…)` / `grantRevoke(…, { signer })` are unchanged: a
    revocation names no block. The node is read from `GET /health` unless given. `ClientSigner.sign_grant_decision(…,
    shown=…)` / `signGrantDecision(…, { shown })` and Rust's `ClientSigner::sign_grant_decision_naming` /
    `sign_grant_decision_naming` sign alone. `tests/fixtures/decision/vector.json` pins the message and the signature
    in Rust, jest and pytest, its `shown` section the block.
  - The tests, in [`src/agent/client_grant_tests.rs`](../../src/agent/client_grant_tests.rs):
    `a_signed_decision_relayed_under_grant_relay_is_the_signers`, `concurrent_copies_of_one_decision_are_answered_once`,
    `a_signed_decision_is_fresh_inside_its_window_and_refused_stale_or_malformed_outside`,
    `a_decision_signed_with_a_superseded_key_is_not_the_deciders`,
    `a_signed_refusal_and_replays_one_at_a_time_are_answered_once_and_the_evidence_kept`,
    `a_signed_decision_at_a_gateway_without_an_identity_issuer_is_refused_by_name`,
    `an_issue_never_lowers_a_later_checkpoint` and `a_node_without_an_identity_cannot_verify_a_signed_decision`; I7-S's
    in [`src/agent/grant_shown_tests.rs`](../../src/agent/grant_shown_tests.rs):
    `a_record_another_member_rewrote_after_the_decider_read_it_is_refused_naming_the_field` (a second member rewrites
    each field over gossip), `a_record_that_disagrees_with_itself_is_refused_whoever_carries_it` and
    `a_decision_naming_nothing_is_refused_by_default_and_admitted_counted_under_the_opt_out` and
    `an_answered_decision_re_sent_after_the_window_is_told_it_was_answered`; the vector's
    `the_shown_decision_vector_is_the_same_in_every_language`; I7-S's second PR's in
    [`src/agent/grant_spent_tests.rs`](../../src/agent/grant_spent_tests.rs):
    `a_decision_replayed_after_a_member_tombstones_its_answer_is_refused_and_counted` (a second member tombstones each
    answer over gossip), `the_memory_survives_a_restart_and_the_start_fence_holds_where_it_cannot_remember` and
    `an_issue_reads_a_checkpoint_only_as_this_nodes_for_this_request`,
    `a_journal_deleted_with_the_wal_kept_remembers_nothing_and_the_fence_holds` and
    `an_answer_whose_durability_was_not_established_stays_on_the_journal_across_a_restart`,
    `a_revocation_the_journal_will_not_take_is_written_all_the_same` and `a_gateways_first_start_fences_signed_issues`;
    in [`src/agent/http/grants.rs`](../../src/agent/http/grants.rs)
    `a_signature_at_the_edge_of_its_window_is_held_past_it_and_rechecked_under_the_claim`; and in
    [`src/agent/grant_spent.rs`](../../src/agent/grant_spent.rs) `the_memory_is_bounded_and_pruned_past_its_window` and
    `the_start_fence_stands_only_where_the_memory_cannot_remember`.
  - **Not built:** M-of-N decisions; an `oidc:` decider (key-less); a decider whose scopes come from anything but this
    gateway's named tokens (OIDC groups, positional tokens); a relay at an un-upgraded gateway, which refuses
    `grant:relay` as an insufficient scope and so admits nothing.
- [`AgentPolicy`](../../src/agent/state_machine.rs) — its `grant_arguments_class` and `grant_renderable_classes`: the
  rendering under the data-class policy. The arguments' class by name, in the operator's vocabulary (as row R's `DataClass` names it), and
  the classes whose arguments may be rendered into the gossiped request; a class not listed is **withheld** — the record
  says so, with the class and the size, never as empty — while the grant still binds the digest
  ([`render_arguments_under`](../../src/agent/state_machine.rs)). The default list is empty, so a classified argument
  set is withheld unless its class is listed; unclassified arguments are rendered under the 16 KiB cap as before.
- The A2A door: a streamed task whose serving agent is waiting for a grant reports **`input-required`** with the
  pending request's id in the status message and nothing else, then `working` once it is answered — the
  `InputRequired` step of [`Step`](../../src/agent/a2a.rs) (the design question, decided: yes).
- [`claim_grant_use`](../../src/agent/gateway_authority.rs) and [`feed_grant_checkpoint`](../../src/agent/gateway_authority.rs)
  — a grant admits **one call at each door** (the gateway's and the provider's preflight each claim their use: in
  the door's own journal, read by [`reads_used`](../../src/agent/grant_use.rs), and as the signed marker `…/used/{door}`),
  and a grant's checkpoints travel in the KV beside it, fed to every node's
  authority — at issue (standing known) and at revocation (the sweep stops work running under it).
- [`GRANT_SCOPE_PREFIX`](../../src/mandate/grant.rs), [`grant_operations`](../../src/mandate/grant.rs) and
  [`entitle_grants`](../../src/mandate/grant.rs) — the grant as a mandate: scope `grant:{request}`, its binding inside
  its signed operations, the issuing node entitled under the prefix.
- [`requiring_grant`](../../src/agent/action_evaluator.rs) — a policy rule that applies only under a grant.
- `a_grant_is_bound_to_its_arguments_and_expires_on_the_wall_clock`, in
  [`src/agent/gateway_authority.rs`](../../src/agent/gateway_authority.rs): the matching digest established, another
  refused by name, a revoked term not established, the window read on the clock passed in.
- `a_revoked_grant_is_refused_at_every_door_and_stops_admitted_work`, in
  [`src/agent/http/grant_tests.rs`](../../src/agent/http/grant_tests.rs): a slow call under a grant stopped by the
  revocation within the drain bound, a second grant revoked before use refused at the doors, a bystander's revocation
  refused by policy.
- `a_revoke_refuses_a_genuine_grant_copied_under_another_request` (two nodes) and
  `the_agents_wait_reads_a_grant_copied_from_another_request_as_absent`, in
  [`src/agent/http/grant_tests.rs`](../../src/agent/http/grant_tests.rs): a member's copy of a genuine grant under
  another request's `…/issued` is not revoked in that request's name, nor taken by the agent's wait as its answer.
- `a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call`, in
  [`src/agent/http/grant_tests.rs`](../../src/agent/http/grant_tests.rs): a call held after the provider's preflight
  while its grant is revoked is refused by name (mandate lapsed before run), and the tool does not run.

## See it work

No runnable example exists: the [example index's capability matrix](../../examples/README.md#the-capability-matrix)
has no row for this feature. The tests: in [`src/mandate/grant.rs`](../../src/mandate/grant.rs),
`a_grant_binds_in_its_signed_operations_and_two_grants_never_conflict`; in
[`src/agent/gateway_authority.rs`](../../src/agent/gateway_authority.rs),
`a_grant_is_bound_to_its_arguments_and_expires_on_the_wall_clock`; in
[`src/agent/http/grant_tests.rs`](../../src/agent/http/grant_tests.rs), the loop through the doors —
`silence_refuses_and_a_plain_transition_to_a_grant_tool_is_refused`,
`an_issued_grant_lets_the_call_run_and_binds_it_to_its_arguments`,
`issuing_is_an_action_the_evaluator_decides_and_the_namespace_is_route_owned`,
`a_grant_is_bound_to_its_policy_revision_and_consumed_by_its_commit`, and the second PR's —
`a_grant_admits_one_call_at_each_door`, `a_revoked_grant_is_refused_at_every_door_and_stops_admitted_work`,
`a_grant_is_issued_at_one_node_for_an_agent_on_another_and_revoked_there` and
`a_restarted_agent_re_waits_on_its_pending_request_and_an_expired_one_asks_again`; the third PR's —
`the_grants_stream_reports_a_request_once_and_then_its_answer`,
`a_streamed_a2a_task_waiting_for_a_grant_reports_input_required_with_the_request_id` and
`a_request_withholds_arguments_of_a_class_the_policy_does_not_render`.

## What it guarantees, and what it does not

- Silence refuses: a grant-required tool is never invoked without a grant that verified at the agent's node; the
  refusal is `GrantNotPresented`, a supervisor's refusal `GrantRefused`.
- A grant binds one call: another argument digest is refused by name (`BoundToOtherArguments`) at the agent, the
  gateway and the provider; a decision under another policy revision is refused (`BoundToOtherPolicy`); a grant past
  its window is out of window on the wall clock, however still the node's HLC stayed.
- **The digest it binds is RFC 8785 (JCS)** since identity-and-lifecycle I3: the gateway's `arguments_digest`, Python's
  `arguments_digest` and TypeScript's `mandateArgumentsDigest` agree byte for byte, so a float in exponent form binds
  from every language (`a_grant_binds_the_jcs_digest_and_a_pre_i3_grant_is_refused`; the
  possession vector's `digest_cases` and `float_grant`, checked in Rust, jest and pytest).
  - **Numbers as ECMAScript writes them, ties included:** the Rust digits come from `ryu` — the shortest that
    round-trip, a tie to the even digit — so `1000000000000000.25` is `1000000000000000.2` in all three languages
    (`rfc_8785_writes_every_sampled_double_as_ecmascript_does`, over `tests/fixtures/cs/es_numbers.json`, in Rust,
    jest and pytest). Until #750's review Rust rounded a tie up.
  - **Numbers read as every language reads them:** the gateway digests the arguments it parsed, and serde_json parses a
    number to the nearest double only with its `float_roundtrip` feature. Shipped builds have it since 2026-12-20 (test
    builds always had it, through a dev-dependency, so CI could not see the gap); before, a release build read some
    17-digit decimals one ulp low, and a grant bound by an SDK over such a float (`95728.27934372761`, a `digest_cases`
    entry in all three languages) was refused at use. `scripts/check-serde-float-roundtrip.sh` reads the shipped graph.
    An older node still parses inexactly: every node that assesses or re-reads arguments (a provider under
    `with_provider_enforcement` included) needs the fixed release.
  - **No other digest is accepted.** A grant bound to anything but the RFC 8785 digest is refused
    `BoundToOtherArguments` at a gateway door, at a provider and at the agent's wait; a possession proof made over
    another digest is a possession mismatch; a standing request recorded with one is not reused by the request door or
    the agent's wait, which write a new request; and an issue on such a record is refused `409 arguments_unverified` at
    the issue door, as `mycelium dev` refuses to show it — when the record shows its arguments and they hash to no
    digest it names (withheld or cut arguments are not checked there), counted on `/stats`
    `grant_issues_arguments_unverified` and `mycelium_gateway_issues_arguments_unverified_total`
    (`a_request_asked_before_i3_is_not_reused_and_its_grant_is_refused_at_the_door`,
    `the_agents_wait_does_not_reuse_a_request_asked_before_i3`,
    `the_agents_wait_refuses_a_grant_bound_to_other_arguments`, `dev_refuses_a_request_recorded_under_the_legacy_digest`).
  - **Large numbers:** arguments holding a number of magnitude 2^53 or more, `1e21` included, are refused where a
    mandate or grant binds them. This is deliberate (the maintainer's decision, 2026-11-09) and departs from plain RFC
    8785, which would write `1e21` as `1e+21`. Each door names the refusal differently: `400 unsafe_integer` at the request door
    (`POST /gateway/grants/request`) only; `GrantRefused` at the agent's wait; `MandateRefusal::UnsafeInteger` at the
    gateway's and the provider's assessment. The digest writes such a number as the nearest double and cannot tell it
    from its neighbour, so send it as a string. A call presenting no mandate is still evaluated; its evidence records
    the RFC 8785 digest, which for such a number identifies the arguments only up to that double.
- A grant is one appointment in its own scope, so grants never conflict with each other or with the resource
  authority's appointments. Its standing is its issuer's checkpoint for the grant's scope, not the gate's freshness
  policy: the issuing node publishes the grant's first checkpoint (nothing revoked) at issue and writes it beside the
  grant (`…/checkpoint`); a grant whose issuer's checkpoint has not reached a verifier is not established there; it is
  revoked by the next checkpoint naming its term, and revocation reaches a verifier when that checkpoint does. Between
  checkpoints a grant stands for its window — that is why the window is short (default 300 s, at most 3 600 s).
- **One grant, one commit at the agent, one call at each door.** The request a grant answered is marked consumed by
  the commit it admitted, so the same tool and arguments ask again; and each enforcement point — the gateway's
  preflight, the provider's — admits a grant **once**: the authority's claim is atomic across concurrent presentations,
  the use is in the door's own journal and the signed marker under the request (`…/used/{door}`) on the WAL, both fsynced **before the work runs** — a use the disk will not take refuses the call by name, *grant use not recorded durably*, and releases the claim, since nothing ran (external review 2026-10-31, R3; `deprecations.md` §77) — and a second presentation is **denied** `GrantUsed`
  naming the door. A grant admitted at a door is spent there whether or not the work completes, as a nonce is; the claim is made once
  per call at settling — after the permit's history and seats, before its record — so a refusal earlier in that
  settling (a full fleet counter) spends nothing, and a retry of the history view cannot meet its own marker.
- **A member cannot re-arm a used grant** (critique plan row CR2, first PR; `deprecations.md` §106). The marker's
  key is one any admitted member can write or tombstone, so a door does not trust it for *unused*:
  - **the door that admitted the call reads its own journal first** —
    `{base_path}/{node}/grants/uses.journal`, never gossiped, read back at a restart — and a use it holds reads
    used whatever the key holds;
  - **at the key, anything other than *never written* reads used**: a marker that verifies (signed by the door's
    node, its body naming the grant, the door and the use), a value that does not, a tombstone, a release made at
    another door. Each odd reading is counted: `GET /stats` `grant_use` and
    `mycelium_grant_use_reads_total{reading}` (`tombstone`, `unverifiable`, `release_elsewhere`,
    `release_forged`, `release_replayed`, `superseded`, `not_stored`);
  - **the door reads its own marker write's receipt**: a write that lost to a newer value at the key refuses the
    call, its reason ending `(grant_use_superseded)` — or `(grant_use_not_stored)` when the node's store applied
    nothing of the marker (`max_store_entries` reached) — and the grant stays used there.

  Shown by `the_door_that_made_a_use_reads_its_journal_and_only_its_own_release_gives_it_back` and
  `a_second_gateway_reads_anything_but_never_written_as_used` (`src/agent/grant_use_tests.rs`): a member's
  tombstone, a tombstone that arrives before the marker, a garbage overwrite, an earlier genuine release written
  back over a later use, a release forged under another node's key and a member's own marker-and-release pair each
  leave the grant used, at a second gateway and at the first after a restart.
- **A use that ran nothing is given back — at the door that claimed it, and nowhere else.** A gateway that refuses
  before dispatch, or is answered a caller-context refusal, and a provider that refuses
  `call_mandate_not_established`, release their use: a signed release over their own marker, and then — only once that is the key's value — in the
  journal, so a give-back that does not complete leaves the use standing there. That
  node's door then admits the grant once more. **Every other door of the class reads the release as used**, so
  **a retry must return to the same gateway node**, and after a provider's give-back to the same provider node;
  elsewhere it
  is refused *already used*. **The doors that give a use back on their own refusal before sending:** `/mcp`, both
  A2A doors, both LLM doors (`/gateway/llm/call` and its stream) and the federation call (`/gateway/federation/call`,
  for a refusal made before any request can reach the partner: a bad principal, a link not ready, an export not in a
  fresh catalogue, a full pool, a plaintext endpoint under pins — and an egress refusal or a pin mismatch only for an
  at-most-once call, since a repeatable one may meet them after failing over from a gateway that went silent;
  `deprecations.md` §181), the raw doors that decide a registered door kind (`/gateway/rpc/call`, `/gateway/overlay/emit_reliable`,
  and `/gateway/scatter` when every target was refused before sending) and `/gateway/shard/emit` with no provider, and a
  companion's door through `gateway_record_execution` when its dispatch is the gateway's own refusal before sending.
  The overlay's reliable emit of a door kind decides two doors, its own and the kind's: when the kind's door refuses,
  the use the overlay's door claimed is given back (it was burnt on every attempt). A held-claim reuse
  (`Settling::reuse_claim`) admits a second decision on the first's claim, but only when both decide the **same**
  operation and resource — possession binds both, and the overlay and the kind decide different ones, so on the
  production overlay path it never fires. The in-memory claim goes only
  with a release that took, so a second give-back for one call cannot clear a later presentation's claim. **Not
  built:** a companion's take or claim door (the tuple space's, the blackboard's) that refuses before the work —
  `TupleError::NoProvider`, backpressure — cannot give a use back: the `DoorPass` give-back helpers are `pub(crate)`.
  **Not built:** one grant covering both doors' operations — when rules require a grant at both the overlay's door and
  the kind's, the reliable emit still cannot run. A timeout, a reply, or the partner's refusal leaves the use spent. A door that did not record the use cannot tell a genuine release of the newest use
  from an older one written back, from a member's own pair, or from a release that overlapped another door's
  admission. The release in the KV is never why a grant reads unused — the releasing door's journal is; it tells
  the other doors, an auditor and a later collector who released which use.
- **The provider's give-back, for a call a gateway routes.** For a call a gateway routes, the caller does not choose the provider: `tools/call` goes to the
  first provider in scan order, so after provider P1 gives its use back a retry routed to P2 — after a membership
  change, say — is refused *already used at provider*, and the client cannot steer it. It needs a new grant.
  A release's signature decides nothing — the releasing door's journal does; it is verified so a forged one is
  counted apart — and a release is written only over the releasing door's own marker for that use.
- **What a door's journal does not survive, stated.** A node restarted **under a new address** is a new door
  with an empty journal (the journal sits under the node's id): it reads uses the old address made from the KV
  only. An entry that does not decode is skipped, logged and counted (`GET /stats`
  `grant_use_journal_undecoded`), which forgets that use; a journal with an entry of Mycelium 2.x or of a later form, or one that cannot be read, refuses the start instead
  ([§280](../guide/deprecations.md#280-a-grant-and-a-revocation-checkpoint-are-signed-for-one-fleet-and-a-2x-grant-journal-refuses-the-start-300)); a deleted
  journal file reads as empty. The journal is read whole at every start and never compacted. A build with
  `gateway` and `tls` and **without `compliance`** runs this path with no member-key view beyond the keys the
  node itself trusts (`trusted_keys`): a marker it cannot verify reads used and is counted `unverifiable`, and its
  own records verify under its own key — **untested**: the tests here are in a `compliance`-gated module.
- **What this does not do, stated.** (1) **Two doors admitting one grant at once**: two gateways that each read
  *never written* before either marker arrives both admit; a third gateway then sees whichever value won — the
  other's marker, or its release, both read used. Not prevented (critique plan D12). (2) **The tombstone horizon
  at a door that never recorded the use**: a planted tombstone is collected after 3 000 s at the defaults, the key
  then reads *never written* there, and a grant valid longer (the cap is 3 600 s) can be presented once more at a
  gateway that did not make the first use. (3) **A member can spend a grant** by writing its marker key first: a
  refusal — availability. (4) During a release of mixed versions an un-upgraded gateway releases by tombstone,
  which upgraded doors read as used. (5) The journal is not compacted. **Collection is owner-only and off by
  default** ([`collect_expired_records`](../reference/configuration.md#collect_expired_records),
  [§110](../guide/deprecations.md)): the issuer deletes its own signed `issued` and `checkpoint` past the later of
  the window + 2·skew and the issue + [`grant_retention_secs`](../reference/configuration.md#grant_retention_secs);
  each door deletes the markers and releases it signed past their time + the retention; nobody deletes another
  agent's record, a refusal goes, by the node that signed it, past its time + the retention; and the request and the unsigned `consumed` stay — so the holder's
  `GET /gateway/grants/request/{r}` still answers `expired`, never `unknown_request`. A door keeps its marker at
  least until the grant's own window ends, whatever the retention: no verifier caps a `grant:` window. An issuer collects the grants
  it signed under a key it has replaced since, too. Nothing of a grant goes while the node remembers issuing it, and no checkpoint before
  its own time says that its grant has ended.
- **Revocation.** `POST …/revoke` at the issuing node reads the tool and the agent from the **signed** grant (its one
  enumerated operation and its holder), not from the request record, and publishes the next checkpoint for the grant's scope naming the
  term, offers it to its own authority — whose sweep judges work under a grant by that standing and its window, not by
  the resource gate, and stops it within the drain bound (sweep interval plus the handler's own stop) — and writes it
  to the shared store, from which every node's authority is fed. A revoked grant is refused at every door as *not established*, the
  words `the grant is revoked` with it; one revoked between a provider's preflight and the start of the work is refused as
  `mandate_lapsed_before_run` (`deprecations.md` §84). Revoking is an action the evaluator decides (`grant.revoke`); a node that did not
  issue the grant answers `409 not_the_issuer`.
  - **A member cannot undo it** ([`is_barred`](../../src/agent/grant_revocations.rs)). The issuing node writes its signed revocation
    twice, over the grant's checkpoint and at `…/revoked`. A door refuses on either. At `…/revoked` it refuses on **anything**, a deletion
    too, and lets a new call through only where nothing was ever written, so what hides a revocation there is itself a refusal. While
    the grant stands, the issuing node writes both again when a member has changed them, after its own restart too, with no memory of it as
    soon as it finds its signed revocation at another node: at once, then after 1 s,
    2 s, 4 s and so on to every 30 s, two messages each time, whatever the member's pace (`/stats`
    `grant_decision_memory.revocations_reasserted`). A provider remembers a deletion there in its journal, for the store
    forgets one after 3,000 s at the defaults: 65,536 at a time, `/stats` `grant_endings.held` and, for those that found no room,
    `.refused`. The journal is not compacted: a member that never stops makes it grow by about 8 MB an hour, or 64 MB with the longest keys.
  - **What `200` says:** this node has ended the grant and stopped work under it here, its disk has the revocation, and the store
    held both records when it read them back. `stands` names what is at each: `signed`; for `revoked` also `deletion`, where the node's store
    is full (`max_store_entries`) and took no new value: a door refuses on that too, and the signed record follows when there is room. **It does not say that a provider knows.** The answer may take as
    long as the limits of its synced writes together ([`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms) for each); the grant is
    ended at this node before the first of them. That a provider knows takes as long as the message, and a provider that is
    away learns of it when it is back. `503 superseded` says that a member keeps writing over the records; the detail says
    whether the grant is refused all the same. `507 store_full`: the checkpoint was deleted too, and a deletion at `…/revoked` is all there
    is. New calls are refused; work under way at another node goes on until the signed record has room, which the node keeps trying.
    `503 not_durable`: the log on this node's disk did not take it. The node has ended the grant all the same and sent the revocation to the
    others. Repeat it until the disk takes it; the detail says whether the decision journal has it, without which a restart before then
    may forget it here.
  - **Work under way** is stopped by the issuing node's signature alone, not by what a member writes. A provider reads
    it as it arrives ([`read_on_arrival`](../../src/agent/grant_revocations.rs)), so a member that writes over it at once, or holds the key with a
    later stamp, or fills the provider's store, does not keep the work going. **What it still can:** fill the queue of 1,024 before its one reader, by
    sending records in the form of a revocation faster than that verifies them, about 25,000 a second, or in the moment in which a busy machine does not let it run.
    That is counted (`/stats` `kv_arrivals_missed`), and the provider then reads the signature from the store, if it still stands there, or
    when the issuing node writes it again. Where a member holds the key with a later stamp it never stands there, and without this reader nothing
    stops the work but the grant's own end.
    It reads the revocations of grants this node has heard of, by a node it takes grants from; one that comes before its grant waits in the store
    and is read there. **Not bounded:** what a node it takes grants from has revoked, and this one has read in the store, it remembers until it
    restarts, one entry a grant; where every member may issue, any member can add to that, at keys that fit. Such a node can also fill the queue. The
    reader is one task: if it ended by a defect it would not be started again before the node is, and the store alone would be read.
  - **Under such a member a revocation may also be refused late**: it travels behind what the member writes. 1.6 s after the `200` is the most
    seen, on slow cores; no limit is promised. A call that begins in that time may run.
  - **What can still hide a revocation**, until an honest answer comes or the grant ends, an hour after its issue at most. *Not built.*
    - A member deletes the record at `…/revoked` **and writes the grant's first checkpoint back**, while a provider is away. A node that comes back is
      not told of a deletion, and that checkpoint, which the issuing node did sign, says that nothing is revoked. Up, the issuing node writes both
      again. It stays hidden while that node is down, and when it is back without `[persistence]` and finds its revocation nowhere.
    - The same at an issuing node whose store is full, with no deletion by the member: the node's own deletion is not told to a provider that comes
      back, and where a member writes the first checkpoint back, it stands until the node's next turn, 30 s at most.
    - A provider starts with an empty store and is told by a dishonest member first.
    - A member undoes the revocation within 250 ms of an issuing node's return without `[persistence]`, before that node has taken it up.
    - More than 65,536 deletions in an hour at made-up keys: the provider remembers no more, and has only its store's, 3,000 s each.
    - More than 4,096 copies of a revocation under made-up holders: an issuing node that is back without `[persistence]` takes up no more.
  - **No grant is issued on a request whose id is over 256 bytes or not printable ASCII**, `400 malformed_request_id`: only a member's own record has
    one, and a provider would not remember a deletion at its key.
  - **Any member can end any grant**, by writing at its `…/revoked`. The holder is told `barred`, not `revoked`. It can also
    prevent an issue so, `409 revocation_key_taken`: a request's id holds 64 random bits that are new at each start of the node that
    makes it, so nobody knows it beforehand, but every member sees the request, and the ids of one node differ only in their
    clock value after that. An operator sees it in `/stats` `grant_decisions_refused.revocation_key_taken`; the agent asks again.
  - **Who asked for it and why, the holder is not told.** It is in the evidence journal of the node that issued the grant, as a
    `grant.revoke` record with the decider's signature and reason. Under `compliance`, `GET /gateway/audit` on that node names the
    record's hash and `GET /gateway/records/evidence/{sha256}` serves it. Both need the scope `audit:read`; a supervisor's
    `grant:issue` gets `403`.
- **A refusal is signed by the node that answered** ([`Refusal`](../../src/agent/grant_refusals.rs)), for one request, as
  [`grant/refusal`](../reference/signatures.md). Every reader goes by that: the waiting agent, the holder's `GET /gateway/grants/request/{request}`,
  the lists, the stream, an A2A task that waits, and the route that issues. What does not verify is read as absent and counted, in reads
  (`/stats` `grant_refusals_unverified`). It holds the node, who refused, why and when; the decision its decider signed, and who relayed
  it, are on that node's evidence record. **Who refused is what that node says**, and nothing in the refusal proves it. The signature says who answered, not that they had the right to: **an agent goes only by the nodes it
  takes grants from**. The key has to count today, so a refusal of a node that has replaced its key since is absent to the others.
  A node without `[tls]` refuses nothing, `403 no_identity`.
- **A request is signed by the node that asked** ([`open`](../../src/agent/grant_requests.rs)), whole, as
  [`grant/request`](../reference/signatures.md), and says so in `asked_by`. Every reader goes by that: the lists, the stream, the route that
  decides, the holder's own reading, an A2A task that waits, and the agent when it starts again. What does not verify is no request: it is
  listed to nobody, answered `404 unknown_request`, and counted, in reads (`/stats` `grant_requests_unverified`).
  - **Who may ask for whom.** For an agent, only the node it runs on. For a client, the rule of a call: a node that may
    [speak for a client](../reference/configuration.md#gateways). A gateway's `gateways` list therefore has to name the other gateways whose clients'
    requests its supervisors answer. Without the list, and without provider enforcement, any member may ask for a client,
    and `asked_by` is what a supervisor has to go by.
  - **That the client asked is the gateway's word.** The signature says which node asked, no more.
  - **The id of a request names the node that asked**, `{clock}-{node}-{random}`, and only that node's signature counts under it: no other can
    put a second request beside one under the same id, which `mycelium dev` would not choose between.
  - **The key has to count today**, as for a refusal. A request that stood when its node replaced its key is none any more: the waiting agent
    writes it again under the new key, and a client is told `404 unknown_request` and asks again.
  - **What a flood costs.** A member can fill the store with records. One without a signature costs a reader its parsing. One that carries a
    signature costs a check the first time it is read, and then none until it or its node's keys change, up to 16,384 remembered; past that
    they are checked again at each reading. A member can also ask in its own name as often as it likes, and those are listed.
- **What a member's write can still do.** `consumed` is signed by nobody (*not built*: plan row
  [I4a](../plans/identity-and-lifecycle.md)), and any record can be written over. None of it lets a call run that nobody granted.

  | A member writes | What follows |
  |---|---|
  | a `refused` it did not sign, or one of another request | nothing: it is read as absent everywhere, and counted (above) |
  | a `refused` it signs in its own name | the request can no longer be answered, the lists drop it, and the holder and the stream are told of it, with the member's node as `node`. An agent stops only if it takes grants from that node |
  | a deletion of a `refused` | the node that answered still knows it. To the other nodes the request is open again until it expires, and a supervisor there who may, can issue it. An agent that had not read the refusal waits on |
  | anything at `issued` | the request can no longer be answered, and the lists drop it. A grant that stood is revoked all the same, except at a node that does not remember issuing it (above). A waiting agent stops on what is no grant. Shown to nobody as an issue: the holder and the stream are told of a grant only where its issuer signed it |
  | anything at `revoked` | the grant ends for new calls, or its request cannot be answered with one (above) |
  | over the request of an agent | the lists drop it until the agent, which waits, writes it again: at once, then after 1 s, 2 s, 4 s and so on to 30 s if the member goes on. A decision sent in between is answered `404 unknown_request`. An agent that got no answer in its window is told how often it did |
  | over the request of a client | the lists drop it. The client is told at its next `GET /gateway/grants/request/{request}`, `404 unknown_request`, and asks again; its gateway does not write it again |
  | a tombstone over `consumed` | the agent can take the same grant once more while its request stands; each door still admits it once |
- **Across nodes.** A supervisor at any gateway issues for an agent on a member node whose key the gateway holds; the
  grant and its checkpoint travel in the KV, the agent's node feeds its authority the checkpoint before it assesses —
  and waits, not refuses, while the grant has landed and its checkpoint has not — and its entitlement table decides
  whether a member may issue. **The trust this asks for:** `entitle_grants_from_fleet` entitles **every** member whose
  key this node holds, so the issuing member's evaluator alone decides who may grant here — a member with a permissive
  evaluator or a rogue token holder can issue for any agent in the fleet; the narrower tool is `entitle_grants` per
  trusted gateway node, and a node that entitles only itself refuses the rest as *not established*. A principal no
  member's is `409 not_a_member`. Member keys need the `compliance` feature (`gateway_member_keys` is empty without it),
  as the grant mode has since the first PR. A grant's checkpoint is exempt from the revocation view's start rule — a
  grant reads no freshness, its window bounds its life — so a grant issued before a node's restart is held after it.
- **A restart re-waits.** The request reaches the WAL at the **buffered** rung at most (the state machine's write is
  `append_try`: a full queue or a poisoned writer drops the record and counts it, and the agent is not told); losing
  it to a crash fails safe — the agent asks again. The grant (`…/issued`) is written on the receipt path and the
  supervisor's answer carries its `local_durability`. The agent's `consumed` marker, the door's use (its journal and its `used/{door}` marker)
  and a revocation's checkpoint and `revoked` records are **on disk before the step they admit**, or that step is
  refused by name (R3) — a lost `consumed` would re-honour the grant, and a provider with no door has nothing else to
  remember a use by. A node without `[persistence]` writes every one of these in memory and has never claimed a disk.
  The restart gates: a graceful restart's exit snapshot is taken from the **store**, so it carries a record the WAL
  never took; the restart that keeps only the WAL
  (`a_restart_that_keeps_only_the_wal_replays_the_request_the_grant_and_the_door_marker`) is the one that proves the
  WAL path (external review 2026-10-31, R2); an agent restarted mid-wait that asks
  for the same tool and arguments finds the one request, does not ask twice, and the grant issued against it before
  the restart is honoured once after it; an expired request is not re-waited — a new one is written and silence
  refuses it.
- **Reconstructable:** a used or mis-bound grant's refusal is a **denial**, sealed into the audit chain with the
  operation it refused; `prove_denials` (mycelium-guardrails) reads exactly those records, and the evidence record the
  reference cites carries the reason. A *revoked* grant's refusal is sealed as *not established* (an error outcome),
  which `prove_denials` does not list — stated. **Found, not closed:** an indeterminate decision's record names the grant
  (its hash — an unknown standing carries the mandate's facts since this PR, as a refusal did) and the rule it could
  not satisfy, but not the standing's words (*the grant is revoked*), which reach the caller in the door's answer and
  the decision's missing facts only; the record alone does not say *why* not established.
- Refusing is an action the evaluator decides too (`grant.refuse`), recorded like issuing; the record of either says
  what the write did.
- **A decision refused on authority grounds before the evaluator runs is recorded too** (#911, `deprecations.md` §244).
  The decision and revoke routes refuse many decisions before the preflight: a signature that is not the decider's, a
  decision for another request or node, a stale one, a decider without `grant:issue` or the accepted grade, a decision
  naming nothing or naming another request than the record, an answered or revoked request, an expired one, a record
  that does not check against itself (`unreadable_request`, `unreadable_grant`), a replay the start fence refuses, a
  revocation at a node that did not issue the grant. Each is answered as before and, where an action evaluator is
  attached, leaves a `Decided` record at `gateway:grants/issue`: operation `grant.issue`, `grant.refuse` or
  `grant.revoke`; execution `none`; no policy revision; the refusal's detail, cut to 512 bytes, as `reason`; the
  request's key `grant/{holder segment}/{request}` as `resource`.
  - **Verdict** (AE0 §9), one rule: a refusal established only by unsigned KV bytes, or by the absence of a KV record
    — records any member can write or tombstone, or that have not arrived yet — is `indeterminate`; `deny` only where
    the node relies on its own journal, its own signature check, or the decision's own signed statement. The refusal
    stands either way: absence fails closed. So `indeterminate`: a record that does not check,
    `arguments_unverified`, `decision_names_another_request` (the request), `not_the_issuer` (`established_by`
    in `…/issued`), `already_answered` from `…/issued`, or from a refusal, `expired` by
    the request record's expiry — and, where the node could not establish authority at all, a body that does not
    decode or names an empty grade, a block without a grade, a build or configuration that judges no such decision, a
    consent certificate not on record, a key no certificate here names (`not_the_decider`, its record absent — which covers the ordinary forgery, a
    stranger signing with a fresh key of its own: this node cannot tell that key from a genuine one whose certificate
    has not gossiped in yet; the refusal, `403 not_the_decider`, and its count are unchanged, so an exporter should not
    read `deny` as the only sign of a forgery), a node
    without an identity, the start fence. `deny`: `already_answered` from this node's own journal, `already_revoked` from this node's own signature, `expired` by the
    decision's own block, a superseded key (this node's own mark), and every refusal of a decision's own signature,
    terms, scope or grade.
  - **`checked`** = `["refused before the evaluator: {code}"]`, then — where the refusal came after the request's
    evaluator-facing resource was established — `"evaluated resource: tool:{tool}@{node}"` (or the revoked grant's
    resource). **To join a refusal to the request's evaluator records**, match that line's resource to their
    `resource`, and the refusal's request key to their `request` argument.
  - **`signed_decision`**: a signed decision whose signature verified is kept whole, with `signed_with`, so it
    re-verifies. One that did not — a forgery, or a decision this node cannot judge yet — is `"verified": false`, kept
    whole while it and its reason serialise to at most 4 KiB (a genuine decision is under 1 KiB), so an `indeterminate`
    record re-verifies once the node can judge it; above that, the SHA-256 of the decision as re-serialised (serde
    JSON; unknown fields dropped) and its identifying fields cut to 256 bytes — never a body whose strings a caller
    chose to make long.
  - **The subject is the bearer that presented the decision, never the decider it names**. A record's subject is the actor's history at the gateway, so a relay replaying a genuine signed
    decision, or presenting forged ones, would otherwise fill the decider's history with denials.
  - Every one is **counted** by code (`/stats` `grant_decisions_refused`, `mycelium_grant_decision_refusals_total{code}`)
    and **logged**, its detail a `Debug` field so a caller's newline forges no log line; the counters that counted some
    of them before (`grant_decisions_naming_another`, `consent_grades_not_accepted`, `grant_decision_memory`,
    `grant_issued_refused`, `grant_issues_arguments_unverified`) still move.
  - **Not recorded** — facts about discovery or shape, not authority (`docs/guide/20-authorising-actions.md`, act 5):
    `bad_request` (checked first on both routes, so no record names a key of no request's shape), `unknown_request`,
    `not_issued`, `not_a_member` (a holder this node does not know; counted and logged), and `decision_in_flight` (no
    decision was made; a retry is answered); a body over the routes' 64 KiB limit (`413`, before any handler runs).
    A tool name is at most 1 KiB wherever Mycelium writes a grant request (#1089), so a decision on one never nears
    the limit: `POST /gateway/grants/request` answers `400 tool_name_too_long`, and the agent's
    `transition_invoking` refuses at once with `GrantNotPresented("…: the grant request was not written:
    tool_name_too_long — …")`, writing nothing and waiting out no window (one constant, `MAX_GRANT_TOOL_NAME_BYTES`,
    one check for both). That is what these two writers promise about their own records, not a property of every
    record under `grant/`: any admitted member can write one there, and an older binary's over-long request still
    stands until it expires;
    nor anything at a node with no action evaluator, where no enforcement point is configured.
  - **The agent's own requests it did not write** are counted by code: `/stats` `grant_requests_refused`
    (`tool_name_too_long`, `store_full`) and `mycelium_grant_request_refusals_total{code}` (#1089). The door's refusals
    are answered to its caller and not counted there. Tests: `an_agent_grant_request_for_an_over_long_tool_name_is_refused_at_once_naming_it`,
    `an_agent_grant_request_at_the_tool_name_bound_is_written_and_answerable`,
    `an_over_long_tool_name_is_refused_before_any_check_that_would_echo_it`,
    `a_grant_request_refusal_is_emitted_on_the_metric_by_code`.
  - **Not bounded:** nothing limits how many such records a caller can cause — each costs one appended evidence record
    (and, under `compliance`, a chained reference), as any evaluator refusal at `/mcp` or `/a2a` does (the general gap:
    #1079). Under `compliance` the routes admit only a bearer holding `grant:issue` or `grant:relay`, and the record
    names it.
  - Tests: `refusals_before_the_request_is_read_are_recorded_counted_and_attributed`,
    `refusals_after_the_request_is_read_are_recorded_and_the_old_counters_still_move`,
    `the_revoke_routes_refusals_before_the_preflight_are_recorded`,
    `a_decision_the_start_fence_refuses_is_recorded_indeterminate`,
    `a_revocation_at_a_node_with_no_identity_is_recorded_indeterminate`,
    `a_body_over_the_decision_routes_limit_is_refused_before_anything_is_recorded`,
    `a_forged_decisions_refusal_record_and_log_line_are_bounded`, `a_newline_in_a_forged_decider_forges_no_log_line`,
    `a_consent_decision_whose_grade_cannot_be_read_is_recorded_indeterminate`, `each_decision_refusal_carries_its_verdict`.
- The agent's own guards (budget, turn, allow and deny lists) run before it asks a supervisor; a tool in both modes
  passes the grant, then the veto window.
- The record of the decision carries the grant's hash (`mandate_digest` on the evidence record).
- The pending request is a KV record under a route-owned namespace (`grant/`), appended to the node's WAL where the
  node persists: the raw KV routes refuse it — a write, a read of its value and a listing of its names alike — a supervisor on another node sees it by gossip, and an agent that asks
  again for the same tool and digest while the request stands and is unconsumed waits on it rather than asking twice.
- **Veto, not grant:** `require_approval_for` approves on silence and is labelled so in `strength_report()`.
- **The `grant` fault class** ([`run`](../../src/faults/grant.rs); `mycelium test --faults grant <units-dir> --config
  <node.toml>`, one of the [fault classes](../guide/00-concepts.md#test-faults)) — adopter-surface X3's exit on the
  declaration's own fleet, and the one-hour job's step 4. It exercises
  [`persist.configured`](../reference/guarantee-catalogue.md#persist.configured) and [`mesh.tls`](../reference/guarantee-catalogue.md#mesh.tls) (the
  grant replayed from the WAL, the identity that signs it) and the decision point
  [`ae.preflight`](../reference/rule-catalogue.md#aepreflight) (who may issue). The first
  `[[rule]]` with `requires_grant = true` ([unit file](../reference/unit-file.md#rule)) is read as a **selector**: its
  resource names the tool the agent's policy requires a grant for (the default-deny the class shows is the state
  machine's own check, `require_grant_for`), its actor the agent's unit; the actor of a rule admitting `grant.issue` on
  it (`*` for either, a `@<node>` suffix not matched — one reading shared with `wire-check`,
  [`admits_grant_issue_for`](../../src/capability_config.rs)) is the issuer the class plays. Because only the agent's
  node can hold a grant, the class also admits the rule with the node's principal as actor and the resource at
  `tool:<name>@<node>`, the forms the request record and the doors use; a `*` issuer admits the stranger too, so that
  half of the check is stated, not run. On the agent's node — an evaluator
  built from every declared rule, a journal, an execution authority entitled to its own grants — a plain transition is
  refused and silence refuses within the window; a principal no rule names is refused the issue by the evaluator and
  the declared issuer's grant admits the waiting call once; the node is stopped before it reads an answer, the issuer
  answers the standing request, and after the restart the request and the grant are back from the WAL, the agent
  re-waits and does not ask twice, and the grant issued before the restart verifies; other arguments ask again; the
  decisions are on the record. It needs `[tls]`, `[persistence]` and a `compliance` build, and reads `not_applicable`
  naming the rule it lacks. It issues through the route's own decision ([`decide_grant`](../../src/agent/http/grants.rs)),
  not over HTTP — the fleet has no gateway port — and admits a declared `tool:<name>` also at `tool:<name>@<the agent's
  node>`, the form the request record and the doors use. Both scaffolds declare the tool and its issuer
  ([`purchaser.toml`](../../templates/governed-call-py/units/purchaser.toml)); `wire-check` warns `unissuable grant`
  for a grant-required rule nobody may issue. Tests: `the_grant_class_refuses_on_silence_issues_by_the_declared_rule_and_holds_across_a_restart`,
  `the_grant_class_needs_a_grant_rule_tls_and_persistence_and_says_so` ([`src/faults.rs`](../../src/faults.rs)).
- **The stream** reports each request once, each answer once (an issue followed by a revocation is two), and an
  expiry once (`grant_expired`, for a reported request that lapsed unanswered), by anyone at any node (the records
  gossip); it is woken by writes under `grant/` and by the soonest reported expiry, a late supervisor gets the
  standing requests as a backlog, and its task ends when the client goes. **`input-required`** is reported on the
  streaming send only (`tasks/sendSubscribe`, `message/stream`, `SendStreamingMessage`; A2A 1.0 names it
  `TASK_STATE_INPUT_REQUIRED`): a unary send answers at the end, and `tasks/get` on a waiting task says `submitted`.
  **The bound an A2A task can wait:** the streamed dispatch times out at 120 s (the unary path's bound), so a
  supervisor who answers later answers a task already reported `failed` — a `grant_window` longer than that is not
  honoured through this door. The watcher reads the serving node's requests (`grant/{node}/`, each new unexpired one
  reported once, `working` again when none it reported still stands), because the request record carries no task id:
  a task served by a node whose agent asks for a grant for another reason reports that too — the status is a request
  id, not an attribution. **The class is the policy's**, one name per agent policy, not row R's per-call `DataClass`
  (declared or principal-sourced): a first cut, stated. **Not built, by the plan row** ([`adopter-surface.md`](../plans/adopter-surface.md) X3, after the fourth
  PR): retention of `grant/` records; a per-issuer entitlement finer than `entitle_grants_from_fleet`; a per-call class
  for the rendering; the gateway and provider doors driven on a declaration's fleet (the `grant` class drives the state
  machine's door and the issuing door — the door tests drive the rest). **The doors a node-held grant reaches:** a node-held grant's holder is the agent's
  node, so it is presented on the node's own call (a member's direct call, the provider's door) — a bearer client
  presenting a node's grant at `/mcp` is refused as not the holder's. A grant **held by a client** is presented at
  `/mcp` by that client, so the gateway's claim (`used/gateway`) has its caller since identity-and-lifecycle I1
  (`a_grant_held_by_a_client_principal_is_requested_issued_presented_and_revoked`). Grant records under `grant/` are
  never reclaimed (no retention row yet). An operator UI is the adopter's.
- Metrics: `mycelium_grants_requested_total`, `_verified_total`, `_expired_total`, `_issued_total`, `_refused_total`,
  `_revoked_total` and the gauge `mycelium_grants_pending` (moved on every request and answer, not only when polled).
- **Evidence:** the ledger row [a grant is default-deny and holds across a restart](../operations/what-is-proven.md#grant-default-deny-holds-across-restart).

## Go deeper

- Guide: [mandates — a grant is a mandate for one call](../guide/21-mandates.md#a-grant-is-a-mandate-for-one-call).
- Operations: [RBAC](../operations/rbac.md) for `grant:read` / `grant:issue`.
- Design: [scoped mandates](../design/scoped-mandates.md); the plan row is the record for the grant itself.
- Code: [`src/agent/state_machine.rs`](../../src/agent/state_machine.rs), [`src/agent/http/grants.rs`](../../src/agent/http/grants.rs),
  [`src/mandate/grant.rs`](../../src/mandate/grant.rs), [`src/agent/gateway_authority.rs`](../../src/agent/gateway_authority.rs).
