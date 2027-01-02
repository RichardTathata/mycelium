# Rule catalogue

**Generated** from the `RuleDescriptor`s each crate registers (`mycelium_core::rule`); do not edit. Regenerate with `UPDATE_RULE_CATALOGUE=1 cargo test -p mycelium-wasm-host --features stem --test rule_catalogue`. A rule is a decision point the substrate already has, described: what triggers it, what it reads, how it can end and why, what it writes, which guards it passes, how it may relate to other rules, where its code and tests are, and whether the decision trace records it. A descriptor executes nothing. A relationship is a hypothesis until a trace or a test shows it. The plan is `docs/plans/guarantees-and-rule-catalogue.md`.

Schema `mycelium.rules/1` · 32 rules.

| Rule | Responsibilities | Trace | Summary |
|---|---|---|---|
| [`a2a.admission`](#a2aadmission) | Admission, Authority | catalogue only | An absent credential is anonymous and a present bearer's scopes are dropped: a bearer does not gate this route, an evaluator does. |
| [`ae.exposure`](#aeexposure) | Authority | catalogue only | Hold new work that extends an unresolved closure — its parent an unresolved effect's record, or its run that effect's — while that closure is past a threshold, its size or its oldest record's age, each on its own; work that names no unresolved effect passes; never a probe, a compensation, a protective shed or a rescue from zero; shadow under `observe`, held under the enforcing profiles, untouched under `legacy`; a closure that cannot be read is not established, never empty. |
| [`ae.preflight`](#aepreflight) | Authority | catalogue only | Permit, deny or indeterminate, recorded before the work runs; a refused mandate denies before policy runs, so a policy engine cannot launder a revocation. A history limit counts at the scope its rule names: this point, a consensus counter (exact; a seat claimed before admission) or the gossiped tally (approximate, and not established when its coverage is not); a fleet limit past 1 024 seats or a 24-hour window is not established. |
| [`cap.match`](#capmatch) | Response | catalogue only | The one matching rule, shared by the resolver and the offline check: namespace, name, schema id, typed attribute constraints. A constraint across value types never matches — `ne` included, which until revision 4 matched any value of another type. Matching does not consult opacity: a caller that wants to route around a busy provider reads its trail itself (`is_node_opaque`, `peer_load`). |
| [`cons.acceptor_memory`](#consacceptor_memory) | Response | catalogue only | An electorate member must keep its promises across a restart: no `[persistence]` is refused by name at every door, an empty store is warned once its genesis is known, and a peer's copy of this node's own record above its memory withholds the slot until the next start — detection, never prevention, and only of a copy that arrives before the next higher ballot. A node whose start set its files aside takes part in no vote at all, for good. |
| [`gateway.auth`](#gatewayauth) | Authority | catalogue only | Deny by default under `compliance`: a route needs its scope; with no credential model the gateway is open — on loopback only, since a non-loopback one refuses to start unless `gateway_allow_unauthenticated` waives it — and a table the build cannot enforce refuses to start. |
| [`host.emit_admission`](#hostemit_admission) | Admission, Authority | catalogue only | A component emits only under `comp/{namespace}/…` (a shadow-lane install's namespace is `{ns}.shadow`, rev 3; rev 2 gave it the entry's, so an unaccepted proposal emitted in the accepted incumbent's family) or a kind the host listed for it, and never — listed or not — a protected RPC kind, one of the substrate's own kinds (`consensus.*`, `sys.*`, `invoke.bulk`) or an RPC reply kind (`rpc.result`, `bulk.result`): an emit from inside the process is sent as the node, so it would reach a protected kind's handlers unframed, past the door that checks authority, the consensus acceptor and learner as a member's frame, and a waiting caller as its provider's reply (rev 2: the substrate's kinds and the reply kinds). |
| [`kv.expiry`](#kvexpiry) | Propagation | catalogue only | No entry carries a TTL. A capability or requirement advertisement its writer stopped refreshing stays in the store until it is overwritten or tombstoned; every reader skips it once it is older than three refresh intervals (or that far in the future) — revision 3, which brought the A2A routing and card, the membership governor's eligibility, the gateway's lookups, the group projection and agent facts to it. A node judges its **own** entries on staleness only, at every reader of them — the provider preflight, the group projection, its own eligibility and its agent facts (revision 4) — so a clock that reads its own stamp as ahead neither refuses its own skill, drops it from a group, judges itself ineligible nor leaves it out of its facts; a peer's entry is judged both ways. The cost: an own entry stamped far ahead and persisted before a clock correction stays live until the wall clock catches up with its stamp. A tombstone is collected by the GC sweep once it is older than `default_ttl × propagation_window_secs × 10` seconds, on the wall clock, not the seam. A stale view is possible in between. The id predates this scope — freshness at the reader plus tombstone collection — and is kept because recorded traces and fault reports name it. |
| [`kv.propagation`](#kvpropagation) | Propagation | catalogue only | Every update converges by last-writer-wins on the HLC; propagation is unconditional and never taught a higher-layer law (detection, not prevention). A TLS node refuses an unsigned KV write frame and one signed in the bare pre-2.33 form, a self-authenticating identity or certificate record excepted (`mesh.signed_writes`); anti-entropy state replies are not authenticated. |
| [`membership.governed`](#membershipgoverned) | Response | instrumented | This node rolls to join or leave a governed group against the intent's band — after spacing and settling, and (under an enforcing profile) only on a confident view. An intent whose band is inverted (`min > max`) governs nothing: it is read as absent and counted (revision 4). |
| [`prov.activation`](#provactivation) | Response | instrumented | After placement the declared command hands the blob to its local runtime — confined when the unit names a profile, which a node that cannot apply it refuses by name rather than run unconfined, as it refuses one whose egress proxy is not running; a failure is an install failure at stage `activation`, retried next round. Rev 4 (SR10): an installed `tool/{name}` component whose MCP name the node already serves is not bridged — refused `tool_name_held`, the install live and serving its `cap.invoke` kind; the bridge registers only into a vacant name. |
| [`prov.activation_egress`](#provactivation_egress) | Authority | catalogue only | An activation's command reaches another host only through its proxy: a listed host by name, a credential attached by the node's gate where its binding authorises; anything else is refused with the proxy's marker, logged and counted per activation by reason (`mycelium_activation_egress_total{activation, event}`) — not recorded in the decision trace. |
| [`prov.advertise`](#provadvertise) | Propagation | catalogue only | A completed install advertises its capability to the mesh; the advertisement's lifetime is the install's. |
| [`prov.demand_response`](#provdemand_response) | Response | instrumented | A requirement this line satisfies, attributes included, with no provider that satisfies it, as this node sees it, makes this node a candidate installer; an observed unmet requirement is not an instruction to install. A line no requirement of its name asks for is `no_matching_demand` (rev 3; rev 2 read every requirement of the name as wanting any line of it, so the first line was installed whatever edition was asked for). A line whose name ends `.shadow`, the shadow lane's, is refused `reserved_name` (rev 4; rev 3 installed it, and it blocked the proposal of the name it shadows), and so is a line whose namespace ends `.shadow`, where the shadow lane keeps its state (rev 5; rev 4 installed it, and it shared a shadow's KV subtree and signal family). One build per capability name: a line whose name another build here holds, reserved or live, waits (rev 2; rev 1 held the name for one round only). A line this node would act on whose verified signer is bound to other namespaces is refused `namespace_not_bound`, and a loadable line whose name a bound key earlier in the trusted list holds is refused `contested` (rev 6, SR5; rev 5 installed either). A line whose trusted signer no binding names is refused `namespace_not_bound` too (rev 7, #1060; rev 6 installed it, counted); a line in a substrate namespace or naming a plumbing mark is left to `prov.eligible`, which refuses it `reserved_namespace` for every publisher. A line that has expired, by this node's clock, is refused `line_expired`, and what it installed stays (rev 8). |
| [`prov.eligible`](#proveligible) | Response | instrumented | An entry providing a capability in a namespace the substrate gives a meaning — `llm-meta`, `schedule`, `prov-shed`, `artifact`, `locality` (`mycelium::capability::SUBSTRATE_NAMESPACES`) — or claiming a plumbing mark — a role the fleet elects (`{x}.primary`, `.secondary`, `.candidate`, `.curator`, and a store's state, `{x}.store`), a provisioning tier (`{ns}/loading`, `{ns}/installable`), `artifact/librarian`, `reason/blob-cache` (`mycelium::capability::is_plumbing_capability`) — is never hosted, whoever signed it (`reserved_namespace`; `llm-meta` since post-360 row R, the rest since rev 6, SR9; a store's state since rev 9); an entry of a kind outside `[hosts].kinds` is refused by name (rev 3); a wasm entry whose signed `mem_bytes` is above the host's memory cap (`[hosts].memory_limit_bytes`) is refused `memory_cap`, never installed with less than it signed for (rev 4, SR3); with a host policy attached, an entry is refused when this provisioner is looser than the policy the node reports — it requires no provenance where the policy requires signed entries, or trusts a key the policy does not list (`policy_provenance`), or would run the entry unmetered or under a larger budget than the policy names for its publisher (`policy_fuel`) (rev 5, SR3), or does not bind a publisher key to the namespaces the policy binds it to (`policy_binding`, rev 7, SR5); otherwise this node hosts the entry's kind, has install budget left, and has memory and disk headroom for it. The check has side effects (counters) and is never re-evaluated for a record. Rev 8: on a stem that fetches its artifacts, a line whose bytes are not here yet is passed over (`not_staged`), so another line may answer meanwhile. |
| [`prov.health_pass`](#provhealth_pass) | Response | instrumented | A live install whose probe fails this round is withdrawn; restart ≡ provisioning brings it back. |
| [`prov.install`](#provinstall) | Response | instrumented | Fetch, verify, place and host the artifact under an install token; a superseded token tears its install down rather than advertising it. An install still running at its deadline fails as `deadline`, and a task that panics (as tokio reports it) as `panicked`; either releases its reservation and name (rev 2; rev 1 had no deadline, so a pull that never resolved held the name until restart). |
| [`prov.loadable`](#provloadable) | Authority | catalogue only | A proposed entry loads live only once a listed reviewer has accepted it for this node's fleet, or for any fleet (rev 2); until then it may load into the shadow lane only (D20). |
| [`prov.presence_floor`](#provpresence_floor) | Response | instrumented | Fewer live providers than the declared floor, as this node sees it, makes this node a candidate installer of the cheapest loadable entry that passes provenance and eligibility; a name this node already holds answers the floor, and a line whose artifact is hosted here as another capability is passed over; a floor on a name ending `.shadow` is refused `reserved_name` (rev 5; rev 4 could install a line named for the shadow lane), and so is a floor in a namespace ending `.shadow` (rev 6; rev 5 installed a line there, which shared a shadow's KV subtree and signal family). Rev 3 started a second build of a held name; earlier revisions chose the cheapest before checking, so a cheaper bad line any member gossiped stalled the floor. Rev 7 (SR5): a candidate whose verified signer is bound to other namespaces is dropped (`namespace_not_bound` when none is left), and where a bound key holds the name only that key's lines are candidates (`contested` when none is left) — so the cheapest is chosen among one bound publisher's lines; rev 6 chose among every trusted key's on an unsigned hint. Rev 8 (#1060): a candidate whose trusted signer no binding names is dropped too (`namespace_not_bound`; rev 7 installed it, counted). Rev 9: a line that has expired, by this node's clock, is dropped too (`line_expired` when none is left). |
| [`prov.probe`](#provprobe) | Response | instrumented | The probe gates the capability: a failing initial probe is an activation error (nothing advertised); a later failure flips the health flag the next health pass withdraws on. A confined re-probe re-resolves a profile whose declared path was replaced, every check repeated, and runs under the fresh one; only a refused re-resolution (`confinement_*`), or a path that changed under every attempt (`confinement_changed`), withdraws. Recorded under the install's token; a re-probe records only a change of verdict. |
| [`prov.promotion`](#provpromotion) | Response | instrumented | A shadow install whose entry a listed reviewer has since accepted, or whose entry has left the catalogue, is withdrawn from the shadow lane (D20); it does not replace a live provider. Rev 3: a proposal a listed reviewer accepted for other fleets stays, `acceptance_not_for_this_fleet`. |
| [`prov.provenance`](#provprovenance) | Authority | catalogue only | An entry is a candidate only if a trusted publisher signed it; an empty trust list trusts everything, which the report says. Rev 3 (SR5): and, where its signer is bound, only for a namespace or name it is bound to — a described answer of this rule, not one `provenance_ok` returns: the refusal is read after it and traced `namespace_not_bound` under `prov.demand_response` and `prov.presence_floor`. Rev 4 (#1060, `deprecations.md` §243): a trusted key no binding names provides no name — its line is refused `namespace_not_bound` (counted `mycelium_artifact_publisher_unbound_total{at}`); rev 3 let it provide any name, its installs counted. Rev 5: the signature is a key pair's, Ed25519 and ML-DSA-65, and covers an expiry; a line past it, by this node's clock, is refused `line_expired` at both passes, and what it installed stays. |
| [`prov.rights_admission`](#provrights_admission) | Authority | instrumented | An install takes a right from this node's allocation first; under `EnforceAllocated` a node with none left, or whose ledger is busy at that instant, refuses and records `allocation_exhausted`; under any other profile it admits, counts what it would have refused, and records no decision. An admission is not recorded. |
| [`prov.self_election`](#provself_election) | Response | instrumented | Herd damping: a candidate acts this round with probability p, drawn after the guards so a decline costs nothing. Replay-covered since the draw went through the seam. |
| [`prov.shed`](#provshed) | Response | instrumented | More live providers than the declared ceiling withdraws the hosts ranked beyond it by the band's rendezvous order, among the providers that advertise they will act on it (`prov-shed`; rev 2; rev 1 drew per host, and every host could withdraw at once). |
| [`prov.withdraw`](#provwithdraw) | Propagation, Response | catalogue only | Withdrawal removes the install and tombstones its advertisement; restart ≡ provisioning is how it comes back. |
| [`provider.enforcement`](#providerenforcement) | Authority | catalogue only | Authority where the work happens: a protected call is checked at the provider at the five receivers the node serves protected work through — `rpc_rx`, the MCP tool loop, the bridged MCP loop, the SDK serve stream and the node's built-in `llm.invoke` provider — and not at two others (`bulk_serve`; an application's raw `signal_rx` receiver: each not built). A hosted capability's kind, `cap.invoke/{ns}/{name}`, is protected work at the provider (through `rpc_rx`): decided on what the kind names, never the envelope's claim — `tools/call` on `tool:{name}@{self}` for the `tool` namespace, as the MCP tool loop decides the same component, and `cap.invoke` on `cap:{ns}/{name}@{self}` for any other — with the payload as its arguments (as JSON, or `{payload_b64}` when it is not JSON); a kind under the prefix that names no capability, or a JSON payload that repeats an object key (the component is handed the bytes), is `malformed_call`; the wasm host's MCP bridge reaches its component in process, so a frame naming this node as its sender is decided as the node. The `llm.invoke` provider decides on the prompt skill its payload names (`prompt:{ns}/{name}@{self}`) and answers a refusal in its own `{error, detail, code, data}` shape; with enforcement on and no evaluator it is refused (`no_evaluator`); with it off no authority is checked, though an attached cohort budget still verifies the caller context and admits by cohort (`caller_context_refused`, `at_capacity`). `mandate_lapsed_before_run` is the wire `detail` of a refusal whose reason is `authority_not_established`: a permit decided on an established mandate whose re-assessment at registration no longer finds it established; where the mandate was revoked, the reason is `action_denied` and the `detail` `mandate_revoked`. `call_mandate_not_established` is the same reason's `detail` for a call a cancellable rule permitted whose gateway's `call:` mandate is not established here — absent, not this envelope's, not verifying — or whose term is already revoked (identity-and-lifecycle I4): the call is refused rather than run where no cancel could stop it. |
| [`sched.missed`](#schedmissed) | Response | instrumented | A gap is decided, not replayed: skipped, run late each under its own key (at most 64), or run once for the gap under its newest slot's key; a schedule with no recorded run starts at the slot due. |
| [`sched.run`](#schedrun) | Response | partial — every run, failure and overrun; a change to not_holder, not_eligible, warming_up, last_ahead, ignored_last_far_ahead, stood_down or declaration_mismatch, once; a tick that changes nothing records nothing | After a warm-up, the rendezvous winner among the live candidates that declare the same period and phase holds and runs the slot due, under the key `sched/{id}/{slot}`, within one period; a partition has a holder on each side, and only a destination that deduplicates makes that one effect — the voluntary singleton, not a lock. |
| [`signal.admission`](#signaladmission) | Admission | partial — refusals and sheds only; an admitted signal is the hot path and records nothing. Of those that arrived from another node, one record for each kind and scope a minute, and a count (`DecisionSink::repeats`) | Admission is scoped (Cluster · Group · Individual) and shed under load — except Individual and the boundary transitions; shedding happens before the sender is recorded. |
| [`signal.forwarding`](#signalforwarding) | Propagation | catalogue only | Forwarding is unconditional (flood fallback); only admission is scoped, and a frame addressed to this node terminates here. A received signal's hop budget is clamped to this node's own `default_ttl` before it is relayed, as a received write's is, and counted (`signal_ttl_clamped`) — revision 2 (#960); revision 1 relayed whatever budget arrived. The clamp limits reach at every scope alike; it filters none. |
| [`signal.suppression`](#signalsuppression) | Admission | catalogue only | A kind can be suppressed until a time: until then its signals are dropped at delivery, not held, while quorum counting and the last-signal time still see them. Suppression never changes forwarding. |

## `a2a.admission`

rev 1 · `mycelium::agent::a2a` · Admission, Authority · trace: catalogue only

An absent credential is anonymous and a present bearer's scopes are dropped: a bearer does not gate this route, an evaluator does.

- **Trigger:** a request on `/a2a`
- **Reads:**
  - `an optional bearer or federation credential` — scope: this request; freshness: local
- **Outcomes:**
  - Action: `identified`, `anonymous`
  - Refusal: `credential_invalid`
- **Effects:** a principal whose scopes are dropped; the AE preflight decides the rest
- **May trigger:** [`ae.preflight`](#aepreflight)
- **Code:** `http::a2a_optional_auth` · **Docs:** docs/operations/production-readiness.md · **Tests:** `a2a_is_anonymous_dispatch_whatever_bearer_is_configured`, `a2a_beyond_loopback_with_no_evaluator_refuses_to_start`

## `ae.exposure`

rev 2 · `mycelium::agent::exposure` · Authority · trace: catalogue only

Hold new work that extends an unresolved closure — its parent an unresolved effect's record, or its run that effect's — while that closure is past a threshold, its size or its oldest record's age, each on its own; work that names no unresolved effect passes; never a probe, a compensation, a protective shed or a rescue from zero; shadow under `observe`, held under the enforcing profiles, untouched under `legacy`; a closure that cannot be read is not established, never empty.

- **Trigger:** a gateway dispatch an evaluator permitted, of an actor and operation an exposure `[[rule]]` selects, under the `observe` profile or an enforcing one (adopter-surface Y5); revision 2, adopter-surface Y11 — also a tuple take, a blackboard claim and the four emit doors (`signal.emit`, `mailbox.deliver`, `overlay.emit_reliable`, `shard.emit`), by their Rust verbs and gateway routes, each decided only when a rule selects its operation and untouched otherwise
- **Reads:**
  - the request's causal fields (`_meta.parent`, `_meta.correlation`) and the unresolved effects they name — an effect whose outcome is not known (prepared and unanswered, unknown, unresolved) whose prepared record or latest execution evidence is the parent, or whose run is the correlation — counted, and the oldest one's preparation time, from the attached exposure source, the external-effect reconciler — scope: this enforcement point (`enforcement_point`, which needs a source), or this node's source if any and every node's `sys/ae-exposure/` summary (`fleet_tally`); freshness: the source read at the decision; a peer's summary as gossiped, `control_max_staleness_ms`, under the governors' confidence bound — a peer with no summary or an unreadable, stale, future-dated or truncated one, or a member out of view whose last summary lists a record the request extends, is unknown coverage
  - `the node's control profile` — scope: this node; freshness: read at the decision
- **Outcomes:**
  - Action: `clear`, `independent`, `shadow_would_hold`, `shadow_would_not_establish`
  - Refusal: `held`, `not_established`
  - NoAction: `exempt`
- **Effects:** on a hold, the evaluator's permit becomes a deny naming the threshold, recorded in the evidence journal and nothing dispatched; in shadow, the permit stands and what an enforcing profile would have done is added to what it checked · this node's `sys/ae-exposure/{node}` summary, on the tally heartbeat's tick; out-of-view nodes' unreadable, forged or past-the-horizon summaries collected
- **Guards:** Authority
- **Depends on:** [`ae.preflight`](#aepreflight)
- **Code:** `exposure::{gate, judge, sum_fleet, collect_summaries}; http::ae_decide; door::decide` · **Docs:** docs/features/exposure-policy.md · **Tests:** `every_door_holds_work_extending_an_unresolved_closure_and_admits_independent_work`, `in_shadow_every_door_admits_and_counts_what_it_would_hold`, `in_shadow_a_door_admits_what_a_default_deny_evaluator_refuses`, `a_raw_call_of_a_doors_kind_runs_that_doors_decision`, `a_door_no_rule_selects_is_untouched`, `a_compensation_is_admitted_while_a_new_dependent_call_is_held`, `independent_work_passes_while_work_extending_the_closure_is_held`, `the_shadow_profile_counts_and_holds_nothing`, `the_aged_record_threshold_fires_with_the_size_threshold_unmet`, `a_policy_denial_counts_nothing`, `an_unreadable_closure_is_not_established_on_an_enforcing_rung`, `the_reconcilers_own_work_and_a_grant_are_never_held`, `unknown_coverage_in_the_tally_is_not_established`

## `ae.preflight`

rev 5 · `mycelium::agent::http` · Authority · trace: catalogue only

Permit, deny or indeterminate, recorded before the work runs; a refused mandate denies before policy runs, so a policy engine cannot launder a revocation. A history limit counts at the scope its rule names: this point, a consensus counter (exact; a seat claimed before admission) or the gossiped tally (approximate, and not established when its coverage is not); a fleet limit past 1 024 seats or a 24-hour window is not established.

- **Trigger:** a gateway dispatch that an evaluator covers
- **Reads:**
  - `the action envelope, the presented mandate, the deployed policy revision` — scope: this request; freshness: the decision clock
  - `the actor's recent decisions, when the evaluator asks for them (post-360 row K); carried on the evidence record` — scope: this enforcement point (its evidence journal); freshness: the journal, read in the background once an evaluator that asks for history is attached (unavailable until then), and kept current by every record appended
  - `from a routing door (post-360 row R), the destination decided on with its declared locality and the request's data class; carried on the evidence record with the destinations already refused` — scope: this request; the locality is the provider's own `llm-meta` declaration; freshness: the provider's ad as gossiped; the class as classified at the door
  - a fleet counter's seats — consensus decisions under `consensus/life/`, slot `ae-seat/…` (post-360 row K2, `HistoryScope::FleetConsensus`); a permit then claims a seat by consensus before admission — scope: the fleet (the exclusive verbs' electorate); freshness: this node's replica for the hint; the claim is a consensus round, `Indeterminate` without a quorum
  - the fleet tally — every enforcement point's `sys/ae-tally/` entries and heartbeats (post-360 row K2, `HistoryScope::FleetTally`) — scope: this node and every peer whose heartbeat is fresh; freshness: as gossiped: `control_max_staleness_ms`, with this node's view under the governors' confidence bound; approximate (detection, not prevention); a member with no heartbeat, a stale one or one from the future is unknown coverage, and the tally is not established
- **Outcomes:**
  - Action: `permit`
  - Refusal: `deny`, `indeterminate`, `mandate_revoked`, `mandate_expired`, `stale_policy`
  - NoAction: `inert_no_evaluator`
- **Effects:** the evidence journal record before dispatch; the audit chain reference under `compliance` · a fleet-consensus permit: a seat decided by consensus after the per-actor gate is released, held a window from admission and then released by its holder, leased for the rule's window plus a margin as the crash fallback (row K2) · a fleet-tally permit: this node's `sys/ae-tally/` entry and heartbeat (row K2)
- **Guards:** Authority
- **Depends on:** [`gateway.auth`](#gatewayauth)
- **Code:** `http::ae_preflight / ae_record; fleet_history::{establish, claim_seat, publish_permit}` · **Docs:** docs/guide/20-authorising-actions.md · **Tests:** `an_expired_envelope_is_denied_before_the_evaluator_runs`, `test_c7_the_bypass_matrix_no_door_runs_revoked_work`, `at_most_three_posts_in_ten_minutes_counted_at_this_gateway`, `the_consensus_scope_admits_at_most_n_across_three_gateways_under_concurrent_calls`, `without_a_quorum_the_consensus_scope_is_not_established`, `the_tally_scope_converges_and_refuses_after_convergence`, `a_stale_publisher_makes_the_tally_not_established`, `a_claim_waiting_on_a_quorum_holds_up_no_other_call`, `a_seat_decided_too_late_for_its_window_is_not_admitted`, `a_peer_with_no_heartbeat_makes_the_tally_not_established`, `a_routed_call_claims_a_seat_and_carries_its_route`, `a_fleet_counter_past_the_bounds_is_not_established_at_the_enforcement_point`, `a_confidential_request_to_an_external_destination_is_denied_naming_class_and_locality`

## `cap.match`

rev 4 · `mycelium::capability` · Response · trace: catalogue only

The one matching rule, shared by the resolver and the offline check: namespace, name, schema id, typed attribute constraints. A constraint across value types never matches — `ne` included, which until revision 4 matched any value of another type. Matching does not consult opacity: a caller that wants to route around a busy provider reads its trail itself (`is_node_opaque`, `peer_load`).

- **Trigger:** a resolve, a demand, the offline check, a group filter
- **Reads:**
  - `cap/` advertisements as gossiped — scope: the fleet as this node sees it; freshness: as gossiped; every reader skips an entry older than three refresh intervals (`CapEntry::is_fresh`, rule `kv.expiry`) — revision 3
- **Outcomes:**
  - Action: `matched`
  - NoAction: `ns_or_name_differs`, `schema_id_differs`, `constraint_unmet`
- **May trigger:** [`prov.demand_response`](#provdemand_response)
- **Depends on:** [`kv.propagation`](#kvpropagation)
- **Code:** `capability::CapFilter::matches` · **Docs:** docs/guide/02-capabilities.md · **Tests:** `filter_matches_capability`, `constraint_matches_eq_ne`, `constraint_matches_ordering`, `a_ne_across_types_fails_like_every_type_cross_constraint`

## `cons.acceptor_memory`

rev 2 · `mycelium::agent::acceptor_guard` · Response · trace: catalogue only

An electorate member must keep its promises across a restart: no `[persistence]` is refused by name at every door, an empty store is warned once its genesis is known, and a peer's copy of this node's own record above its memory withholds the slot until the next start — detection, never prevention, and only of a copy that arrives before the next higher ballot. A node whose start set its files aside takes part in no vote at all, for good.

- **Trigger:** an electorate adoption, declaration or genesis answer; a committed genesis found at start or arriving by gossip; an inbound copy of this node's own acceptor record; every prepare and proposal for a slot
- **Reads:**
  - `[persistence]` in the node's configuration — scope: this node; freshness: fixed at start
  - the acceptor memory (`TaskCtx::consensus_accepted`), restored once at start — scope: this node; freshness: local, atomic
  - a peer's copy of `sys/consensus-accepted/{me}/{slot}` and `consensus/committed/electorate/…`, as they arrive — scope: one inbound update; freshness: as gossiped; may be stale or forged
  - the mark `votes-withheld` in the node's KV directory (`persistence::votes_withheld`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Refusal: `persistence_required`, `slot_withheld`, `votes_withheld`
  - Action: `memory_empty_warned`, `promise_forgotten_withheld`
  - NoAction: `not_a_member`, `copy_at_or_below_memory`, `genesis_not_decided`
- **Effects:** `TaskCtx::acceptor_withheld` (cleared only by a restart); the counters `electorate_persistence_refused`, `acceptor_memory_empty_for_electorate`, `acceptor_promises_forgotten`; never a Layer I write
- **Guards:** Other
- **Depends on:** [`kv.propagation`](#kvpropagation)
- **Code:** `acceptor_guard::{persistence_required, check_memory_for, install, withheld}` · **Docs:** docs/design/consensus-electorate.md · **Tests:** `a_member_without_persistence_is_refused_an_electorate_by_name`, `a_member_restarted_over_an_empty_store_is_warned_once_its_genesis_is_learned`, `a_forgotten_promise_withholds_the_slot_so_a_second_value_is_not_decided`, `a_node_that_set_its_files_aside_takes_part_in_no_vote`

## `gateway.auth`

rev 1 · `mycelium::agent::http` · Authority · trace: catalogue only

Deny by default under `compliance`: a route needs its scope; with no credential model the gateway is open — on loopback only, since a non-loopback one refuses to start unless `gateway_allow_unauthenticated` waives it — and a table the build cannot enforce refuses to start.

- **Trigger:** every gateway request
- **Reads:**
  - the bearer or JWT presented, the token tables, `[oidc]` — scope: this node; freshness: local
- **Outcomes:**
  - Action: `admitted`, `anonymous_open_gateway`
  - Refusal: `authentication_required`, `insufficient_scope`
- **Effects:** the resolved principal and granted scopes travel to the handler
- **Guards:** Authority
- **May trigger:** [`ae.preflight`](#aepreflight)
- **Code:** `http::gateway_auth / required_scope` · **Docs:** docs/operations/rbac.md · **Tests:** `named_tokens_alone_still_close_the_gateway`, `a_token_table_this_build_cannot_enforce_refuses_to_start`, `an_exposed_gateway_with_no_credential_refuses_to_start`

## `host.emit_admission`

rev 3 · `mycelium-wasm-host::host` · Admission, Authority · trace: catalogue only

A component emits only under `comp/{namespace}/…` (a shadow-lane install's namespace is `{ns}.shadow`, rev 3; rev 2 gave it the entry's, so an unaccepted proposal emitted in the accepted incumbent's family) or a kind the host listed for it, and never — listed or not — a protected RPC kind, one of the substrate's own kinds (`consensus.*`, `sys.*`, `invoke.bulk`) or an RPC reply kind (`rpc.result`, `bulk.result`): an emit from inside the process is sent as the node, so it would reach a protected kind's handlers unframed, past the door that checks authority, the consensus acceptor and learner as a member's frame, and a waiting caller as its provider's reply (rev 2: the substrate's kinds and the reply kinds).

- **Trigger:** a hosted component calls its `mesh.emit(kind, payload)` import
- **Reads:**
  - the component's namespace, the kinds the host listed for it, and the node's `protected_rpc_kinds` — all set at instantiation — scope: this component instance; freshness: fixed at instantiation
- **Outcomes:**
  - Action: `admitted`
  - Refusal: `protected_kind`, `foreign_kind`, `malformed`
- **Effects:** the signal is emitted at cluster scope, or dropped — never sent — and counted: `mycelium_wasm_host_emits_refused_total{reason}`
- **Guards:** Authority
- **Code:** `host::HostState::emit` · **Docs:** docs/reference/unit-file.md · **Tests:** `a_component_cannot_emit_a_protected_kind_but_can_emit_in_its_own_namespace`, `a_protected_kind_is_refused_even_when_listed`, `a_substrate_kind_is_refused_even_when_listed`, `a_shadow_emits_only_in_its_own_family`

## `kv.expiry`

rev 4 · `mycelium::capability / mycelium-core::store` · Propagation · trace: catalogue only

No entry carries a TTL. A capability or requirement advertisement its writer stopped refreshing stays in the store until it is overwritten or tombstoned; every reader skips it once it is older than three refresh intervals (or that far in the future) — revision 3, which brought the A2A routing and card, the membership governor's eligibility, the gateway's lookups, the group projection and agent facts to it. A node judges its **own** entries on staleness only, at every reader of them — the provider preflight, the group projection, its own eligibility and its agent facts (revision 4) — so a clock that reads its own stamp as ahead neither refuses its own skill, drops it from a group, judges itself ineligible nor leaves it out of its facts; a peer's entry is judged both ways. The cost: an own entry stamped far ahead and persisted before a clock correction stays live until the wall clock catches up with its stamp. A tombstone is collected by the GC sweep once it is older than `default_ttl × propagation_window_secs × 10` seconds, on the wall clock, not the seam. A stale view is possible in between. The id predates this scope — freshness at the reader plus tombstone collection — and is kept because recorded traces and fault reports name it.

- **Trigger:** a read of a capability or requirement advertisement (resolve, watch, wiring, demand, coverage gaps, role concentration, the A2A routing and card, group eligibility and projection, the gateway's resolve, demand, shard and LLM lookups, the provider preflight, agent facts); the GC tick
- **Reads:**
  - `the LWW store and its HLC` — scope: this node; freshness: local, atomic
  - `the entry's HLC stamp, its refresh interval and the wall clock (a reader's through the seam; the GC tick's read directly)` — scope: this node; freshness: the decision clock
- **Outcomes:**
  - Action: `stale_skipped`, `tombstone_collected`
  - NoAction: `fresh`, `tombstone_in_window`
- **Effects:** a stale advertisement skipped by the reader, never deleted from the store; a tombstone older than the window removed
- **May trigger:** [`prov.presence_floor`](#provpresence_floor)
- **Code:** `capability::CapEntry::is_fresh / ReqEntry::is_fresh / store::sweep_stale_tombstones` · **Docs:** docs/guide/02-capabilities.md · **Tests:** `cap_entry_freshness`, `future_stamped_entry_is_quarantined_not_fresh`, `tombstone_gc_sweep_unpacks_hlc_timestamps`, `a_stale_provider_is_neither_routed_to_nor_listed_on_the_card`, `the_gateways_readers_skip_a_stale_advertisement_and_a_stale_requirement`, `a_stale_own_advertisement_is_not_served`, `a_stale_own_advertisement_is_not_projected_into_a_group`, `an_own_advertisement_stamped_ahead_is_still_served`, `a_node_whose_own_stamp_runs_ahead_is_still_eligible`

## `kv.propagation`

rev 2 · `mycelium-core::store / connection` · Propagation · trace: catalogue only

Every update converges by last-writer-wins on the HLC; propagation is unconditional and never taught a higher-layer law (detection, not prevention). A TLS node refuses an unsigned KV write frame and one signed in the bare pre-2.33 form, a self-authenticating identity or certificate record excepted (`mesh.signed_writes`); anti-entropy state replies are not authenticated.

- **Trigger:** a local write, an incoming update, an anti-entropy round
- **Reads:**
  - `the LWW store and its HLC` — scope: this node; freshness: local, atomic
  - `an incoming wire frame` — scope: one peer connection; freshness: as received
- **Outcomes:**
  - Action: `applied_newer`, `forwarded`
  - NoAction: `older_or_equal`, `seen`
  - Refusal: `frame_too_large`, `signature_invalid`, `sender_removed`, `unsigned_frame`, `bare_signature`
- **Effects:** the store (LWW by HLC), the WAL after it, the gossip shards; a refused frame dropped without tearing down the connection, an unsigned one counted (`mycelium_kv_unsigned_frames_total`)
- **Guards:** Provenance
- **May trigger:** [`signal.admission`](#signaladmission)
- **Code:** `store::apply_and_notify / connection::handle_connection` · **Docs:** docs/guide/01-gossip-kv.md · **Tests:** `test_two_node_propagation`, `lww_equal_timestamp_concurrent_data_converges`, `an_unsigned_data_frame_is_refused`, `a_bare_2_32_kv_signature_is_refused`, `every_frame_is_the_pinned_bytes`

## `membership.governed`

rev 4 · `mycelium::membership_governor` · Response · trace: instrumented

This node rolls to join or leave a governed group against the intent's band — after spacing and settling, and (under an enforcing profile) only on a confident view. An intent whose band is inverted (`min > max`) governs nothing: it is read as absent and counted (revision 4).

- **Trigger:** the governor tick
- **Reads:**
  - the governed group's roster and floor (`grp/`, `sys/`), less the members this node has evicted (its peer table) — revision 2, adopter-surface X6 — scope: the group as this node sees it; freshness: as gossiped; the confidence bound applies
  - the eligible set: the nodes whose `cap/` advertisements match the group's filter — revision 3, fresh ones only (`CapEntry::is_fresh`), so a crashed node is not counted eligible; this node's own judged on staleness only (rule `kv.expiry`) — scope: the fleet as this node sees it; freshness: as gossiped; three refresh intervals
  - `ViewConfidence (peers heard, staleness)` — scope: this node; freshness: computed at the tick
- **Outcomes:**
  - Action: `join`, `leave`
  - Deferral: `view_not_confident`, `settling`, `spacing`
  - NoAction: `hold`
- **Effects:** this node joins or leaves the group (`grp/`); the control ledger
- **Guards:** Settling, Cooldown
- **May trigger:** [`prov.presence_floor`](#provpresence_floor)
- **Depends on:** [`kv.propagation`](#kvpropagation)
- **Code:** `agent::membership_governor` · **Docs:** docs/guide/22-stability-and-control.md · **Tests:** `a_membership_decision_classifies_by_cost_not_by_verb`, `a_stale_membership_intent_stops_declaring_a_floor`, `healthy_membership_in_bounds_does_not_trip`, `a_node_whose_advertisement_has_gone_stale_is_not_eligible`, `a_node_whose_own_stamp_runs_ahead_is_still_eligible`, `an_inverted_membership_band_is_refused_and_read_as_absent`

## `prov.activation`

rev 4 · `mycelium-wasm-host::activation` · Response · trace: instrumented

After placement the declared command hands the blob to its local runtime — confined when the unit names a profile, which a node that cannot apply it refuses by name rather than run unconfined, as it refuses one whose egress proxy is not running; a failure is an install failure at stage `activation`, retried next round. Rev 4 (SR10): an installed `tool/{name}` component whose MCP name the node already serves is not bridged — refused `tool_name_held`, the install live and serving its `cap.invoke` kind; the bridge registers only into a vacant name.

- **Trigger:** a placed blob whose capability a `[[activation]]` names; a `tool/{name}` component's MCP bridge, at its activation
- **Reads:**
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
  - the placed path, and `artifact:<hex>` references rendered to placed paths — scope: this node; freshness: local
  - the activation's egress proxy, started with the stem (`[activation.confine.egress]`) — scope: this node; freshness: local; started once, at the stem's start
- **Outcomes:**
  - Action: `activated`
  - Refusal: `command_failed`, `command_timed_out`, `reference_not_placed_yet`, `render_failed`, `confinement_unavailable`, `confinement_failed`, `egress_proxy_unavailable`, `tool_name_held`
  - NoAction: `no_declaration`
- **Effects:** the operator's command — under its `[activation.confine]` profile (Seatbelt, or Landlock with seccomp) when the unit names one, else with the stem's privileges; with `[activation.confine.egress]`, confined to its egress proxy's port in a cleared environment
- **Guards:** Other
- **May trigger:** [`prov.probe`](#provprobe)
- **Depends on:** [`prov.install`](#provinstall)
- **Code:** `activation::hook` · **Docs:** docs/reference/unit-file.md · **Tests:** `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability`, `an_activation_resolves_artifact_references_to_placed_paths`, `a_verbose_command_that_succeeds_is_not_reported_as_a_timeout`, `a_hung_activation_is_recorded_as_a_timeout`, `a_profile_the_platform_cannot_apply_refuses_the_activation_by_name`, `a_confined_activation_reads_and_writes_only_what_its_profile_names`, `a_confined_activation_reaches_only_its_declared_tcp_ports`, `a_confined_activation_runs_in_a_stem_and_the_stem_says_which_applies`, `a_proxy_that_cannot_start_refuses_the_activation`, `an_installed_tools_refused_bridge_is_counted`

## `prov.activation_egress`

rev 1 · `mycelium-wasm-host::activation_egress` · Authority · trace: catalogue only

An activation's command reaches another host only through its proxy: a listed host by name, a credential attached by the node's gate where its binding authorises; anything else is refused with the proxy's marker, logged and counted per activation by reason (`mycelium_activation_egress_total{activation, event}`) — not recorded in the decision trace.

- **Trigger:** a request an egress-proxied activation's command sends through its proxy (absolute-form HTTP or `CONNECT`)
- **Reads:**
  - the activation's egress allow-list (`[activation.confine.egress] hosts`, replaced live by `Stem::set_activation_egress_hosts` / SIGHUP; lock-order row 64) — scope: this activation; freshness: read per request
  - the node's egress allow-list and credential bindings (`EgressCredentials`) — scope: this node; freshness: read at the agent's start
- **Outcomes:**
  - Action: `forwarded`, `tunnelled`
  - Refusal: `no_proxy_token`, `malformed_request`, `host_not_listed`, `credential_not_granted`, `credential_not_authorised`, `node_egress_denied`, `body_too_large`, `body_cap`, `connection_cap`, `preauth_evicted`, `peer_uid_other`, `peer_uid_unknown`, `fd_budget`, `credential_host_tunnel`, `encoded_response`, `self_connect`
- **Effects:** the request sent on over the entry's scheme with placeholders resolved by the node's gate, its answer relayed with the granted bindings' values masked; or a byte tunnel, closed when idle; `mycelium_activation_egress_total{activation, event}`
- **Guards:** Authority
- **Depends on:** [`prov.activation`](#provactivation)
- **Code:** `activation_egress::Inner::handle` · **Docs:** docs/reference/unit-file.md · **Tests:** `a_confined_command_reaches_an_allowed_host_through_its_proxy_and_is_refused_another`, `an_allow_list_change_takes_effect_without_a_restart`, `a_placeholder_is_replaced_only_at_the_bound_host_and_the_value_is_never_in_the_commands_environment`, `the_proxy_requires_its_token_and_limits_by_host`, `a_placeholder_the_activation_may_not_name_is_refused_and_never_sent`, `an_https_entry_gets_the_credential_over_tls_and_an_echo_of_it_is_masked`, `an_encoded_response_is_refused_where_a_value_could_hide_in_it`, `the_proxy_bounds_connections_header_reads_tunnels_and_bodies`, `token_less_connections_cannot_lock_the_command_out`, `a_tunnel_counts_against_the_connection_cap_until_it_closes`, `bodiless_requests_in_flight_are_not_counted_as_buffered_bodies`, `every_encoding_header_is_read_before_a_body_is_relayed`, `a_connection_another_user_owns_or_no_one_can_name_is_closed_at_accept`, `another_users_connection_is_closed_at_accept`, `a_bodiless_answer_or_repeated_identity_is_relayed`, `a_flood_of_other_users_connections_is_bounded_and_batched`, `a_proxy_holds_at_most_max_open_sockets`

## `prov.advertise`

rev 1 · `mycelium-wasm-host::provisioner` · Propagation · trace: catalogue only

A completed install advertises its capability to the mesh; the advertisement's lifetime is the install's.

- **Trigger:** an install that completed, before its state swaps to `Live`
- **Reads:**
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
- **Outcomes:**
  - Action: `advertised`
- **Effects:** `cap/` advertisement of the entry's capability, held by the install; tombstoned on withdrawal
- **May trigger:** [`prov.demand_response`](#provdemand_response)
- **Depends on:** [`prov.install`](#provinstall), [`prov.probe`](#provprobe)
- **Code:** `provisioner::Provisioner::start_install_as` · **Docs:** docs/guide/02-capabilities.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`

## `prov.demand_response`

rev 8 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

A requirement this line satisfies, attributes included, with no provider that satisfies it, as this node sees it, makes this node a candidate installer; an observed unmet requirement is not an instruction to install. A line no requirement of its name asks for is `no_matching_demand` (rev 3; rev 2 read every requirement of the name as wanting any line of it, so the first line was installed whatever edition was asked for). A line whose name ends `.shadow`, the shadow lane's, is refused `reserved_name` (rev 4; rev 3 installed it, and it blocked the proposal of the name it shadows), and so is a line whose namespace ends `.shadow`, where the shadow lane keeps its state (rev 5; rev 4 installed it, and it shared a shadow's KV subtree and signal family). One build per capability name: a line whose name another build here holds, reserved or live, waits (rev 2; rev 1 held the name for one round only). A line this node would act on whose verified signer is bound to other namespaces is refused `namespace_not_bound`, and a loadable line whose name a bound key earlier in the trusted list holds is refused `contested` (rev 6, SR5; rev 5 installed either). A line whose trusted signer no binding names is refused `namespace_not_bound` too (rev 7, #1060; rev 6 installed it, counted); a line in a substrate namespace or naming a plumbing mark is left to `prov.eligible`, which refuses it `reserved_namespace` for every publisher. A line that has expired, by this node's clock, is refused `line_expired`, and what it installed stays (rev 8).

- **Trigger:** every provisioning round, per catalogue entry this node could host
- **Reads:**
  - capabilities().demand(filter) — `demand/` and `cap/` as gossiped — scope: the fleet as this node sees it; freshness: as gossiped; may be stale or partial
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Action: `unmet_demand_live`, `unmet_demand_shadow`
  - Deferral: `self_election_declined`, `capability_already_held`
  - Refusal: `already_hosted`, `artifact_hosted_as`, `provenance_rejected`, `line_expired`, `namespace_not_bound`, `contested`, `ineligible`, `rights_refused`, `reserved_name`
  - NoAction: `no_demand`, `no_matching_demand`, `provider_present`
- **Effects:** start_install (live) or the shadow lane · `mycelium_artifact_shadow_installs_total`
- **Guards:** Provenance, ResourceBudget, Authority
- **May trigger:** [`prov.install`](#provinstall)
- **Depends on:** [`prov.provenance`](#provprovenance), [`prov.loadable`](#provloadable), [`prov.eligible`](#proveligible), [`prov.self_election`](#provself_election), [`prov.rights_admission`](#provrights_admission)
- **Code:** `provisioner::Provisioner::provision_round` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `a_hosting_stem_re_serves_its_verified_cache_to_a_late_joiner`, `a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it`, `a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs`, `the_trace_names_the_holder_when_a_name_is_held`, `the_demand_pass_names_an_artifact_hosted_as_another_capability`, `the_demand_pass_installs_the_edition_that_was_asked_for`, `a_catalogue_line_named_for_the_shadow_lane_is_refused_by_name`, `a_catalogue_line_in_a_shadow_namespace_is_refused`, `a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route`, `two_bound_publishers_for_one_name_install_the_first_in_trusted_order_and_count_the_other`, `an_unbound_trusted_publisher_is_refused_at_every_door`

## `prov.eligible`

rev 9 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

An entry providing a capability in a namespace the substrate gives a meaning — `llm-meta`, `schedule`, `prov-shed`, `artifact`, `locality` (`mycelium::capability::SUBSTRATE_NAMESPACES`) — or claiming a plumbing mark — a role the fleet elects (`{x}.primary`, `.secondary`, `.candidate`, `.curator`, and a store's state, `{x}.store`), a provisioning tier (`{ns}/loading`, `{ns}/installable`), `artifact/librarian`, `reason/blob-cache` (`mycelium::capability::is_plumbing_capability`) — is never hosted, whoever signed it (`reserved_namespace`; `llm-meta` since post-360 row R, the rest since rev 6, SR9; a store's state since rev 9); an entry of a kind outside `[hosts].kinds` is refused by name (rev 3); a wasm entry whose signed `mem_bytes` is above the host's memory cap (`[hosts].memory_limit_bytes`) is refused `memory_cap`, never installed with less than it signed for (rev 4, SR3); with a host policy attached, an entry is refused when this provisioner is looser than the policy the node reports — it requires no provenance where the policy requires signed entries, or trusts a key the policy does not list (`policy_provenance`), or would run the entry unmetered or under a larger budget than the policy names for its publisher (`policy_fuel`) (rev 5, SR3), or does not bind a publisher key to the namespaces the policy binds it to (`policy_binding`, rev 7, SR5); otherwise this node hosts the entry's kind, has install budget left, and has memory and disk headroom for it. The check has side effects (counters) and is never re-evaluated for a record. Rev 8: on a stem that fetches its artifacts, a line whose bytes are not here yet is passed over (`not_staged`), so another line may answer meanwhile.

- **Trigger:** a candidate entry that passed provenance
- **Reads:**
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
  - `ResourceProbe (memory, disk headroom)` — scope: this node; freshness: sampled at the decision
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
- **Outcomes:**
  - Action: `eligible`
  - Refusal: `reserved_namespace`, `kind_not_declared`, `no_runtime`, `budget`, `memory_cap`, `policy_provenance`, `policy_binding`, `policy_fuel`, `memory`, `disk`, `not_staged`
- **Effects:** `mycelium_artifact_ineligible_skips_total{reason}`
- **Guards:** ResourceBudget
- **May inhibit:** [`prov.demand_response`](#provdemand_response), [`prov.presence_floor`](#provpresence_floor)
- **Depends on:** [`prov.provenance`](#provprovenance)
- **Code:** `provisioner::Provisioner::eligible` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`, `an_entry_providing_a_model_metadata_ad_is_never_installed`, `a_substrate_namespace_is_refused_at_eligibility`, `a_line_claiming_a_plumbing_mark_is_refused_at_eligibility`, `a_blob_only_stem_never_installs_a_wasm_component`, `declared_kinds_hold_against_a_fuel_policy_and_a_registration`, `the_operator_memory_cap_bounds_an_instance_and_a_signed_request_only_lowers_it`, `a_provisioner_looser_than_the_attached_policy_installs_nothing`

## `prov.health_pass`

rev 1 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

A live install whose probe fails this round is withdrawn; restart ≡ provisioning brings it back.

- **Trigger:** every provisioning round, first
- **Reads:**
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - each live install's `probe()` (file present, and the activation health flag) — scope: this node; freshness: sampled under row 21
- **Outcomes:**
  - Action: `probe_failed`
  - NoAction: `all_healthy`
- **Effects:** withdraw(): the capability's advertisement is tombstoned and the install removed · `mycelium_artifact_probe_withdrawals_total`
- **Guards:** Health
- **May trigger:** [`prov.presence_floor`](#provpresence_floor), [`prov.demand_response`](#provdemand_response)
- **Depends on:** [`prov.probe`](#provprobe)
- **Code:** `provisioner::Provisioner::provision_round` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability`, `the_stem_fleet_fills_a_presence_floor_and_reheals`

## `prov.install`

rev 2 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

Fetch, verify, place and host the artifact under an install token; a superseded token tears its install down rather than advertising it. An install still running at its deadline fails as `deadline`, and a task that panics (as tokio reports it) as `panicked`; either releases its reservation and name (rev 2; rev 1 had no deadline, so a pull that never resolved held the name until restart).

- **Trigger:** an admitted install
- **Reads:**
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - `the artifact bytes, by content address (library, mesh, or store)` — scope: wherever the source reaches; freshness: verified against the entry's hash
  - `[hosts].install_deadline_secs` (`Provisioner::set_install_deadline`; default 3 600 s) — scope: this node; freshness: read at start; timed on the replay seam
- **Outcomes:**
  - Action: `completed`
  - Refusal: `fetch`, `verify`, `place`, `activation`, `resources`, `host`, `deadline`, `panicked`
  - NoAction: `superseded`
- **Effects:** `HostedState::Installing` → `Live` under the install token · the `{ns}/loading` tier while bytes arrive · `mycelium_artifact_installs_started_total`, `_completed_total`, `_failed_total{stage}`
- **Guards:** Provenance
- **May trigger:** [`prov.activation`](#provactivation), [`prov.advertise`](#provadvertise)
- **Depends on:** [`prov.rights_admission`](#provrights_admission)
- **Code:** `provisioner::Provisioner::start_install_as` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`, `an_installed_tool_component_is_bridged_as_an_mcp_tool`, `an_install_past_its_deadline_fails_and_frees_its_name`, `an_install_task_that_panics_releases_its_reservation_and_name`

## `prov.loadable`

rev 2 · `mycelium-wasm-host::catalog` · Authority · trace: catalogue only

A proposed entry loads live only once a listed reviewer has accepted it for this node's fleet, or for any fleet (rev 2); until then it may load into the shadow lane only (D20).

- **Trigger:** a candidate entry
- **Reads:**
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - `[hosts].trusted_reviewers` — scope: this node; freshness: read at start
  - the fleet this node is of (`GossipAgent::fleet_id`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Action: `accepted`, `not_a_proposal`
  - Refusal: `proposed_unaccepted`, `acceptance_not_for_this_fleet`
- **Guards:** Authority
- **Depends on:** [`prov.provenance`](#provprovenance)
- **Code:** `catalog::InstallableEntry::is_loadable` · **Docs:** docs/guide/16-guardrails.md · **Tests:** `a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it`, `an_acceptance_for_another_fleet_does_not_promote`

## `prov.presence_floor`

rev 9 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

Fewer live providers than the declared floor, as this node sees it, makes this node a candidate installer of the cheapest loadable entry that passes provenance and eligibility; a name this node already holds answers the floor, and a line whose artifact is hosted here as another capability is passed over; a floor on a name ending `.shadow` is refused `reserved_name` (rev 5; rev 4 could install a line named for the shadow lane), and so is a floor in a namespace ending `.shadow` (rev 6; rev 5 installed a line there, which shared a shadow's KV subtree and signal family). Rev 3 started a second build of a held name; earlier revisions chose the cheapest before checking, so a cheaper bad line any member gossiped stalled the floor. Rev 7 (SR5): a candidate whose verified signer is bound to other namespaces is dropped (`namespace_not_bound` when none is left), and where a bound key holds the name only that key's lines are candidates (`contested` when none is left) — so the cheapest is chosen among one bound publisher's lines; rev 6 chose among every trusted key's on an unsigned hint. Rev 8 (#1060): a candidate whose trusted signer no binding names is dropped too (`namespace_not_bound`; rev 7 installed it, counted). Rev 9: a line that has expired, by this node's clock, is dropped too (`line_expired` when none is left).

- **Trigger:** every provisioning round, per `[[presence]]` declaration
- **Reads:**
  - capabilities().demand(filter) — `demand/` and `cap/` as gossiped — scope: the fleet as this node sees it; freshness: as gossiped; may be stale or partial
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Action: `below_floor`
  - Deferral: `self_election_declined`, `capability_already_held`
  - Refusal: `already_hosted`, `artifact_hosted_as`, `provenance_rejected`, `line_expired`, `namespace_not_bound`, `contested`, `ineligible`, `no_loadable_candidate`, `rights_refused`, `reserved_name`
  - NoAction: `floor_met`
- **Effects:** start_install of the smallest loadable candidate that passes provenance and eligibility
- **Guards:** Provenance, ResourceBudget
- **May trigger:** [`prov.install`](#provinstall)
- **Depends on:** [`prov.provenance`](#provprovenance), [`prov.loadable`](#provloadable), [`prov.eligible`](#proveligible), [`prov.self_election`](#provself_election)
- **Code:** `provisioner::Provisioner::provision_round` · **Docs:** docs/reference/unit-file.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`, `a_cheaper_bad_entry_does_not_stall_the_presence_floor`, `a_presence_started_install_blocks_a_demand_sibling_next_round`, `a_demand_started_install_blocks_a_presence_sibling`, `a_floor_tries_another_digest_when_its_cheapest_is_hosted_as_another_capability`, `a_floor_reads_its_candidates_own_shadow_as_already_hosted`, `a_catalogue_line_in_a_shadow_namespace_is_refused`, `a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route`, `two_bound_publishers_for_one_name_install_the_first_in_trusted_order_and_count_the_other`, `an_unbound_trusted_publisher_is_refused_at_every_door`, `a_name_held_from_a_later_bound_key_is_kept_when_the_first_keys_line_arrives`, `a_node_holding_a_name_counts_no_contest_while_its_floor_is_unmet`

## `prov.probe`

rev 3 · `mycelium-wasm-host::activation` · Response · trace: instrumented

The probe gates the capability: a failing initial probe is an activation error (nothing advertised); a later failure flips the health flag the next health pass withdraws on. A confined re-probe re-resolves a profile whose declared path was replaced, every check repeated, and runs under the fresh one; only a refused re-resolution (`confinement_*`), or a path that changed under every attempt (`confinement_changed`), withdraws. Recorded under the install's token; a re-probe records only a change of verdict.

- **Trigger:** after activation, and on every re-probe tick
- **Reads:**
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
  - `the declared probe argv's exit status` — scope: this node; freshness: sampled
- **Outcomes:**
  - Action: `healthy`
  - Refusal: `initial_probe_failed`, `probe_failed`, `confinement_unavailable`, `confinement_failed`, `confinement_changed`
  - NoAction: `no_probe_declared`
- **Effects:** the install's health flag, which `prov.health_pass` reads
- **Guards:** Health
- **May trigger:** [`prov.health_pass`](#provhealth_pass)
- **May inhibit:** [`prov.advertise`](#provadvertise)
- **Depends on:** [`prov.activation`](#provactivation)
- **Code:** `activation::hook / activation::spawn_reprobe` · **Docs:** docs/reference/unit-file.md · **Tests:** `a_failing_initial_probe_is_an_activation_error`, `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability`, `a_replaced_write_directory_keeps_the_install_live_across_a_reprobe`, `a_declared_path_replaced_by_a_symlink_is_refused_at_the_reprobe_by_name`, `a_declared_path_swapped_during_the_probe_fails_closed`, `a_declared_path_swapped_during_the_initial_probe_fails_the_activation`, `a_symlink_planted_while_prepare_resolves_is_refused`, `a_flipped_ancestor_symlink_makes_the_profile_not_current`, `one_slow_reprobe_does_not_delay_the_others`, `an_intermediate_component_toggled_during_prepare_never_widens_the_profile`, `a_declared_path_spelt_in_another_case_or_normalisation_is_accepted`, `a_declared_fifo_socket_or_write_only_file_resolves_without_hanging`, `a_reprobe_round_runs_a_bounded_number_of_probes_at_once`, `an_operator_symlink_into_a_write_roots_interior_cannot_be_redirected`, `a_placement_directory_inside_a_write_root_cannot_be_redirected`, `a_symlink_on_a_second_mount_of_a_write_roots_filesystem_is_not_followed`

## `prov.promotion`

rev 3 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

A shadow install whose entry a listed reviewer has since accepted, or whose entry has left the catalogue, is withdrawn from the shadow lane (D20); it does not replace a live provider. Rev 3: a proposal a listed reviewer accepted for other fleets stays, `acceptance_not_for_this_fleet`.

- **Trigger:** every provisioning round, after the health pass
- **Reads:**
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - the unit file (`[hosts]`, `[[presence]]`, `[[activation]]`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Action: `accepted_withdraw_shadow`
  - NoAction: `still_proposed`
  - Refusal: `acceptance_not_for_this_fleet`
- **Effects:** withdraw() of the `{name}.shadow` install once the entry is accepted or has left the catalogue (both recorded `accepted_withdraw_shadow`); the accepted entry is installed live only where the demand pass finds demand unmet
- **Guards:** Provenance
- **May trigger:** [`prov.demand_response`](#provdemand_response)
- **Depends on:** [`prov.loadable`](#provloadable)
- **Code:** `provisioner::Provisioner::provision_round` · **Docs:** docs/guide/16-guardrails.md · **Tests:** `a_proposed_entry_loads_only_into_the_shadow_lane_until_a_listed_reviewer_accepts_it`

## `prov.provenance`

rev 5 · `mycelium-wasm-host::provisioner` · Authority · trace: catalogue only

An entry is a candidate only if a trusted publisher signed it; an empty trust list trusts everything, which the report says. Rev 3 (SR5): and, where its signer is bound, only for a namespace or name it is bound to — a described answer of this rule, not one `provenance_ok` returns: the refusal is read after it and traced `namespace_not_bound` under `prov.demand_response` and `prov.presence_floor`. Rev 4 (#1060, `deprecations.md` §243): a trusted key no binding names provides no name — its line is refused `namespace_not_bound` (counted `mycelium_artifact_publisher_unbound_total{at}`); rev 3 let it provide any name, its installs counted. Rev 5: the signature is a key pair's, Ed25519 and ML-DSA-65, and covers an expiry; a line past it, by this node's clock, is refused `line_expired` at both passes, and what it installed stays.

- **Trigger:** a candidate entry, before any other check
- **Reads:**
  - the signed catalogue (`installable/` as gossiped, or the library manifest) — scope: the fleet as this node sees it; freshness: as gossiped; verified on read
  - `[hosts].trusted_publishers` — scope: this node; freshness: read at start
  - the publisher bindings (`Provisioner::bind_publishers`) — scope: this node; freshness: read at start
- **Outcomes:**
  - Action: `signed_by_trusted_publisher`, `no_trust_list_configured`
  - Refusal: `not_signed_by_trusted_publisher`, `namespace_not_bound`
- **Guards:** Provenance
- **May inhibit:** [`prov.demand_response`](#provdemand_response), [`prov.presence_floor`](#provpresence_floor)
- **Code:** `provisioner::Provisioner::provenance_ok` · **Docs:** docs/operations/artifacts.md · **Tests:** `a_proposal_round_trips_and_its_signature_is_its_own`, `a_line_with_one_half_of_the_pair_is_refused`, `an_expired_line_installs_at_neither_pass_and_what_it_installed_stays`, `the_stem_fleet_fills_a_presence_floor_and_reheals`, `a_publisher_not_bound_to_a_namespace_is_refused_at_both_passes_and_the_route`, `an_unbound_trusted_publisher_is_refused_at_every_door`

## `prov.rights_admission`

rev 2 · `mycelium-wasm-host::provisioner` · Authority · trace: instrumented

An install takes a right from this node's allocation first; under `EnforceAllocated` a node with none left, or whose ledger is busy at that instant, refuses and records `allocation_exhausted`; under any other profile it admits, counts what it would have refused, and records no decision. An admission is not recorded.

- **Trigger:** an install about to start, when install rights are configured
- **Reads:**
  - `InstallRights::ledger (lock-order row 37)` — scope: this node's allocation; freshness: local; the head is published after
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
- **Outcomes:**
  - Refusal: `allocation_exhausted`
- **Effects:** the ledger's rejection record and published head · `mycelium_artifact_installs_refused_by_rights_total`
- **Guards:** Authority, ResourceBudget
- **May inhibit:** [`prov.install`](#provinstall)
- **Code:** `provisioner::Provisioner::admit_install` · **Docs:** docs/guide/22-stability-and-control.md · **Tests:** `an_install_is_refused_and_recorded_when_the_node_holds_no_rights`

## `prov.self_election`

rev 1 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

Herd damping: a candidate acts this round with probability p, drawn after the guards so a decline costs nothing. Replay-covered since the draw went through the seam.

- **Trigger:** a candidate that passed every other check
- **Reads:**
  - `StemOptions::self_elect_p` and one draw from the `select` RNG stream (through the seam since 2026-10-03) — scope: this node; freshness: the draw
- **Outcomes:**
  - Action: `elected`
  - Deferral: `declined`
- **Guards:** Cooldown
- **May inhibit:** [`prov.demand_response`](#provdemand_response), [`prov.presence_floor`](#provpresence_floor)
- **Code:** `provisioner::Provisioner::self_elects` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`

## `prov.shed`

rev 2 · `mycelium-wasm-host::provisioner` · Response · trace: instrumented

More live providers than the declared ceiling withdraws the hosts ranked beyond it by the band's rendezvous order, among the providers that advertise they will act on it (`prov-shed`; rev 2; rev 1 drew per host, and every host could withdraw at once).

- **Trigger:** every provisioning round, per `[[presence]]` declaration with a ceiling
- **Reads:**
  - capabilities().demand(filter) — `demand/` and `cap/` as gossiped — scope: the fleet as this node sees it; freshness: as gossiped; may be stale or partial
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
  - `prov-shed/{ns}:{name}:{hash}` advertisements — which providers will act on this band's shed — scope: the fleet as this node sees it; freshness: as gossiped; may be stale or partial
  - when each unmarked peer was first seen unmarked (`Provisioner::unmarked_since`) — fixed only after FIXED_AFTER — scope: this node; freshness: local, monotonic clock through the replay seam
- **Outcomes:**
  - Action: `above_ceiling`
  - NoAction: `within_ceiling`, `not_hosting`, `ranked_within_ceiling`
- **Effects:** withdraw() of this node's install · `mycelium_artifact_presence_sheds_total` · `mycelium_artifact_presence_unranked_departures_total` and a warning when the band fell below its ceiling as unmarked providers left
- **May inhibit:** [`prov.presence_floor`](#provpresence_floor)
- **Code:** `provisioner::Provisioner::provision_round` · **Docs:** docs/reference/unit-file.md · **Tests:** `the_stem_fleet_fills_a_presence_floor_and_reheals`, `exactly_the_surplus_above_a_ceiling_withdraws`, `a_provider_that_does_not_shed_does_not_hold_the_band_above_its_ceiling`, `a_wrong_view_costs_at_most_its_wrong_entries_and_never_cascades`, `bands_that_differ_only_in_attributes_or_ceiling_have_different_shed_names`, `a_herd_of_new_installs_lands_on_the_ceiling`, `a_partition_heals_without_emptying_the_band`, `an_unmarked_peer_is_timed_from_first_sight_and_reset_by_its_mark`, `an_unmarked_provider_leaving_a_band_below_its_ceiling_is_named`, `the_departure_watch_sees_a_dip_that_arrives_in_two_steps`

## `prov.withdraw`

rev 1 · `mycelium-wasm-host::provisioner` · Propagation, Response · trace: catalogue only

Withdrawal removes the install and tombstones its advertisement; restart ≡ provisioning is how it comes back.

- **Trigger:** a health-pass failure, a promotion, a shed, or a superseded install
- **Reads:**
  - `Provisioner::hosted (lock-order row 21)` — scope: this node; freshness: local, atomic
- **Outcomes:**
  - Action: `withdrawn`
  - NoAction: `not_hosted`
- **Effects:** the install removed under row 21, then uninstalled outside it; the advertisement tombstoned
- **May trigger:** [`prov.presence_floor`](#provpresence_floor)
- **Code:** `provisioner::Provisioner::withdraw` · **Docs:** docs/operations/capability-lifecycle.md · **Tests:** `a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability`

## `provider.enforcement`

rev 7 · `mycelium::agent::provider_enforcement` · Authority · trace: catalogue only

Authority where the work happens: a protected call is checked at the provider at the five receivers the node serves protected work through — `rpc_rx`, the MCP tool loop, the bridged MCP loop, the SDK serve stream and the node's built-in `llm.invoke` provider — and not at two others (`bulk_serve`; an application's raw `signal_rx` receiver: each not built). A hosted capability's kind, `cap.invoke/{ns}/{name}`, is protected work at the provider (through `rpc_rx`): decided on what the kind names, never the envelope's claim — `tools/call` on `tool:{name}@{self}` for the `tool` namespace, as the MCP tool loop decides the same component, and `cap.invoke` on `cap:{ns}/{name}@{self}` for any other — with the payload as its arguments (as JSON, or `{payload_b64}` when it is not JSON); a kind under the prefix that names no capability, or a JSON payload that repeats an object key (the component is handed the bytes), is `malformed_call`; the wasm host's MCP bridge reaches its component in process, so a frame naming this node as its sender is decided as the node. The `llm.invoke` provider decides on the prompt skill its payload names (`prompt:{ns}/{name}@{self}`) and answers a refusal in its own `{error, detail, code, data}` shape; with enforcement on and no evaluator it is refused (`no_evaluator`); with it off no authority is checked, though an attached cohort budget still verifies the caller context and admits by cohort (`caller_context_refused`, `at_capacity`). `mandate_lapsed_before_run` is the wire `detail` of a refusal whose reason is `authority_not_established`: a permit decided on an established mandate whose re-assessment at registration no longer finds it established; where the mandate was revoked, the reason is `action_denied` and the `detail` `mandate_revoked`. `call_mandate_not_established` is the same reason's `detail` for a call a cancellable rule permitted whose gateway's `call:` mandate is not established here — absent, not this envelope's, not verifying — or whose term is already revoked (identity-and-lifecycle I4): the call is refused rather than run where no cancel could stop it.

- **Trigger:** a protected RPC kind, or a hosted capability's `cap.invoke/…` kind, arriving at a provider with enforcement on, or with a cohort budget attached
- **Reads:**
  - the node's evaluator and execution authority; the carried mandate; the gateway's `call:` mandate in the envelope's second slot, and this node's KV copy of its checkpoint; the verified caller context; the cohort budget, if attached — scope: this node; freshness: the decision clock
- **Outcomes:**
  - Action: `permit`
  - Refusal: `deny`, `indeterminate`, `not_recorded`, `no_evaluator`, `caller_context_refused`, `malformed_call`, `resource_unnamed`, `resource_not_here`, `resource_not_served`, `at_capacity`, `mandate_lapsed_before_run`, `call_mandate_not_established`
  - NoAction: `enforcement_off`, `not_protected`
- **Effects:** the evidence journal; the handler never runs on a refusal
- **Guards:** Authority, ResourceBudget
- **Code:** `provider_enforcement::check` · **Docs:** docs/guide/20-authorising-actions.md · **Tests:** `test_c7_the_bypass_matrix_no_door_runs_revoked_work`, `a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call`, `a_permit_the_cohort_budget_refuses_is_recorded_as_nothing_ran`, `a_cancellable_call_runs_only_registered_under_its_call_mandate_and_a_cancel_stops_it`, `a_call_mandate_lifted_from_another_envelope_of_the_same_gateway_is_not_established`, `a_rule_on_llm_invoke_is_applied_at_the_built_in_provider`, `a_mandate_that_lapses_stops_a_running_llm_invoke`, `a_revoked_mandate_runs_no_llm_backend`, `a_cohort_budget_counts_llm_invoke_with_enforcement_off_and_a_full_pool_is_429`, `a_members_direct_call_of_a_hosted_capability_is_decided_at_an_enforcing_provider`, `the_envelopes_claim_does_not_redirect_a_hosted_capability_call`, `a_frame_naming_this_node_as_its_sender_is_decided_as_the_node`, `a_cohort_budget_counts_a_hosted_capability_call`, `what_is_decided_is_what_is_handed_over_at_both_doors`, `a_mandate_bound_at_the_mcp_door_verifies_on_a_direct_call_of_the_same_tool_and_arguments`

## `sched.missed`

rev 2 · `mycelium::schedule` · Response · trace: instrumented

A gap is decided, not replayed: skipped, run late each under its own key (at most 64), or run once for the gap under its newest slot's key; a schedule with no recorded run starts at the slot due.

- **Trigger:** a holder's tick that finds slots after the last recorded run and before the one due
- **Reads:**
  - the last slot the fleet ran (the highest `sched/{id}/last/{node}` under this period and phase) — scope: the fleet as this node sees it; freshness: as gossiped; never lowered within one declaration (revision 2: an entry no reader counts is replaced by its writer's next run, unless its stamp is newer); read only after the loop's warm-up
  - `the wall clock through the seam, and the slot it falls in` — scope: this node; freshness: the decision clock
  - the schedule's `on_missed` policy and the catch-up cap — scope: the declaration; freshness: fixed at load
- **Outcomes:**
  - Action: `ran_late`, `ran_late_capped`, `ran_once`
  - NoAction: `skipped`
- **Effects:** the runs it causes, each naming this record its parent
- **Guards:** Other
- **May trigger:** [`sched.run`](#schedrun)
- **Code:** `schedule::decide` · **Docs:** docs/features/recurring-work.md · **Tests:** `a_missed_run_is_decided_by_the_policy_with_its_reason`, `a_missed_run_is_a_decision_in_the_trace_with_its_reason`, `run_late_catches_up_at_most_the_cap_and_counts_the_rest`, `a_failed_late_run_is_traced_and_the_runs_after_it_go_on`, `a_failed_late_run_is_run_again_when_nothing_after_it_completes_and_the_trace_says_so`, `slots_missed_while_no_client_held_are_a_decision_with_its_reason`

## `sched.run`

rev 2 · `mycelium::schedule` · Response · trace: partial — every run, failure and overrun; a change to not_holder, not_eligible, warming_up, last_ahead, ignored_last_far_ahead, stood_down or declaration_mismatch, once; a tick that changes nothing records nothing

After a warm-up, the rendezvous winner among the live candidates that declare the same period and phase holds and runs the slot due, under the key `sched/{id}/{slot}`, within one period; a partition has a holder on each side, and only a destination that deduplicates makes that one effect — the voluntary singleton, not a lock.

- **Trigger:** a schedule's tick, through the timer seam (`sched/{id}`)
- **Reads:**
  - the schedule's candidates (`cap/*/schedule/{id}`, each carrying its period and phase) and this node's own capabilities against the `holders` filter — scope: the fleet as this node sees it; freshness: as gossiped; an advertisement times out at three of its refreshes; read only after the loop's warm-up
  - the last slot the fleet ran (the highest `sched/{id}/last/{node}` under this period and phase, an entry more than 64 slots ahead of this clock left out) — scope: the fleet as this node sees it; freshness: as gossiped; never lowered within one declaration — revision 2: a node's own entry that no reader would count (another period or phase, or more than 64 slots ahead) is replaced by the slot it runs, unless its stamp is newer: LWW keeps it and the run's trace says superseded
  - `the wall clock through the seam, and the slot it falls in` — scope: this node; freshness: the decision clock
- **Outcomes:**
  - Action: `ran`, `ran_late`, `ran_for_gap`
  - NoAction: `not_holder`, `not_eligible`, `not_due`, `already_ran`, `last_ahead`, `ignored_last_far_ahead`, `stood_down`
  - Deferral: `warming_up`, `work_failed`, `work_overran`, `unacknowledged`
  - Refusal: `declaration_mismatch`
- **Effects:** the application's work under the idempotency key `sched/{id}/{slot}`, given one period — or, for a client's schedule (Y12), the run handed to the client on `GET /gateway/schedules/run` and done when it acknowledges, a run never acknowledged traced `unacknowledged` and not recorded; this node's `sched/{id}/last/{node}`; the holder's advertisement `cap/{node}/schedule/{id}.holder`, which evaporates when it stops (the lease), withdrawn when work overruns — and, for a client's schedule, the candidacy too for the stand-down (`stood_down`), so another node holds; a client's stream is told each change of what the loop says when it runs nothing (a `status` event)
- **Guards:** Other
- **Depends on:** [`cap.match`](#capmatch), [`kv.expiry`](#kvexpiry), [`sched.missed`](#schedmissed)
- **Code:** `schedule::{decide, Runner::tick}` · **Docs:** docs/features/recurring-work.md · **Tests:** `a_tick_runs_the_slot_due_only_on_the_holder_and_only_once`, `two_holders_under_a_partition_give_one_effect_at_the_destination`, `a_host_outside_the_holder_band_never_runs`, `work_that_overruns_its_period_is_abandoned_and_traced`, `one_id_declared_two_ways_holds_nowhere_and_one_node_runs_one_loop_per_id`, `a_run_recorded_ahead_of_this_clock_is_said_and_runs_nothing_until_reached`, `a_run_recorded_too_far_ahead_is_left_out_said_once_and_the_schedule_runs`, `a_client_receives_its_schedules_runs_and_an_acknowledged_run_records_its_slot`, `a_run_never_acknowledged_is_traced_and_its_slot_is_not_recorded`, `two_clients_under_a_partition_are_handed_one_key_per_slot`, `a_stalled_clients_node_stands_down_and_the_healthy_one_takes_the_slots`, `a_node_outside_the_band_tells_its_client_not_eligible`, `a_client_declaring_an_applications_id_another_way_does_not_stop_it`, `a_client_copying_an_applications_declaration_cannot_take_its_slots`, `two_principals_schedules_of_one_id_run_independently`, `a_sole_candidate_does_not_stand_down_for_one_missed_answer`, `one_token_through_two_gateways_sharing_an_issuer_is_one_schedule`, `lengthening_a_period_runs_each_slot_once`, `a_poisoned_entry_is_replaced_by_the_next_run`, `stopping_and_restarting_with_a_longer_period_runs_each_slot_once`, `a_phase_change_does_not_skip_a_slot`, `a_clock_corrected_within_the_drift_bound_leaves_the_node_silent_until_it_catches_up`, `a_replacement_that_loses_to_a_newer_stamp_is_traced_superseded_not_replaced`, `a_clients_schedule_over_a_poisoned_entry_is_handed_one_run_per_slot`

## `signal.admission`

rev 1 · `mycelium-core::signal` · Admission · trace: partial — refusals and sheds only; an admitted signal is the hot path and records nothing. Of those that arrived from another node, one record for each kind and scope a minute, and a count (`DecisionSink::repeats`)

Admission is scoped (Cluster · Group · Individual) and shed under load — except Individual and the boundary transitions; shedding happens before the sender is recorded.

- **Trigger:** a signal arriving at this node, local or forwarded
- **Reads:**
  - the signal's scope and this node's boundary groups (`grp/`) — scope: this node; freshness: local
  - `the gossip shards' fill and the handlers' fill` — scope: this node; freshness: sampled
- **Outcomes:**
  - Action: `admitted`
  - Refusal: `scope_not_admitted`
  - Deferral: `shed_under_load`
- **Effects:** delivery to local handlers; the sender log
- **Guards:** Other
- **May trigger:** [`signal.suppression`](#signalsuppression)
- **Depends on:** [`signal.forwarding`](#signalforwarding)
- **Code:** `ops::deliver_locally` · **Docs:** docs/guide/03-signals.md · **Tests:** `individual_scope_bypasses_opacity`, `boundary_transition_signals_are_never_locally_shed`, `test_group_quorum_excludes_ex_member`

## `signal.forwarding`

rev 2 · `mycelium-core::ops / connection` · Propagation · trace: catalogue only

Forwarding is unconditional (flood fallback); only admission is scoped, and a frame addressed to this node terminates here. A received signal's hop budget is clamped to this node's own `default_ttl` before it is relayed, as a received write's is, and counted (`signal_ttl_clamped`) — revision 2 (#960); revision 1 relayed whatever budget arrived. The clamp limits reach at every scope alike; it filters none.

- **Trigger:** a signal emitted or received with TTL left
- **Reads:**
  - `an incoming wire frame` — scope: one peer connection; freshness: as received
- **Outcomes:**
  - Action: `forwarded`
  - NoAction: `ttl_exhausted`, `terminates_here`, `seen`
- **Effects:** the gossip shards
- **May trigger:** [`signal.admission`](#signaladmission)
- **Code:** `ops::emit_signal / forward_hint / connection::handle_connection` · **Docs:** docs/wiki/dev/architecture/runtime-invariants.md · **Tests:** `forwarding_is_unconditional_through_non_member_relay`, `a_received_signal_is_relayed_with_its_ttl_clamped_to_this_nodes_default_ttl`, `a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted`, `a_frame_addressed_to_this_node_is_delivered_and_not_counted_as_clamped`

## `signal.suppression`

rev 2 · `mycelium-core::signal` · Admission · trace: catalogue only

A kind can be suppressed until a time: until then its signals are dropped at delivery, not held, while quorum counting and the last-signal time still see them. Suppression never changes forwarding.

- **Trigger:** a signal delivered to this node of a kind it has suppressed until a time
- **Reads:**
  - `the suppression table` — scope: this node; freshness: local
- **Outcomes:**
  - Refusal: `suppressed`
  - Action: `delivered`
- **Effects:** a suppressed signal is dropped before its handlers, never held or delivered later, and counted (`gossip_signals_rejected_total`); the sender log and last-signal time still record it
- **Guards:** Cooldown
- **Depends on:** [`signal.admission`](#signaladmission)
- **Code:** `signal::SignalHandlers::deliver / SuppressionTable::is_suppressed_at` · **Docs:** docs/guide/03-signals.md · **Tests:** `test_suppress_blocks_delivery`, `test_suppress_allows_after_expiry`, `test_unsuppress_lifts_early`, `test_suppress_still_updates_last_signal`
