//! The substrate's own decision points, described (plan I1) — catalogue-only entries for propagation,
//! admission, matching, membership and the authority gates. Metadata only (`mycelium_core::rule`).

use mycelium_core::rule::{Guard, Input, Outcome, OutcomeKind::*, Responsibility::*, RuleDescriptor, TracePolicy::*};

const STORE: Input = Input { source: "the LWW store and its HLC", scope: "this node", freshness: "local, atomic" };
const FRAME: Input = Input { source: "an incoming wire frame", scope: "one peer connection", freshness: "as received" };

pub static RULES: &[RuleDescriptor] = &[
    RuleDescriptor {
        id: "kv.propagation", revision: 2, subsystem: "mycelium-core::store / connection", responsibilities: &[Propagation],
        trigger: "a local write, an incoming update, an anti-entropy round",
        inputs: &[STORE, FRAME],
        outcomes: &[Outcome { kind: Action, reasons: &["applied_newer", "forwarded"] }, Outcome { kind: NoAction, reasons: &["older_or_equal", "seen"] }, Outcome { kind: Refusal, reasons: &["frame_too_large", "signature_invalid", "sender_removed", "unsigned_frame", "bare_signature"] }],
        effects: &["the store (LWW by HLC), the WAL after it, the gossip shards; a refused frame dropped without tearing down the connection, an unsigned one counted (`mycelium_kv_unsigned_frames_total`)"],
        guards: &[Guard::Provenance], may_trigger: &["signal.admission"], may_inhibit: &[], depends_on: &[],
        symbol: "store::apply_and_notify / connection::handle_connection", docs: "docs/guide/01-gossip-kv.md",
        tests: &["test_two_node_propagation", "lww_equal_timestamp_concurrent_data_converges", "an_unsigned_data_frame_is_refused", "a_bare_2_32_kv_signature_is_refused", "every_frame_is_the_pinned_bytes"], trace: CatalogueOnly,
        summary: "Every update converges by last-writer-wins on the HLC; propagation is unconditional and never taught a higher-layer law (detection, not prevention). A TLS node refuses an unsigned KV write frame and one signed in the bare pre-2.33 form, a self-authenticating identity or certificate record excepted (`mesh.signed_writes`); anti-entropy state replies are not authenticated.",
    },
    RuleDescriptor {
        id: "kv.expiry", revision: 4, subsystem: "mycelium::capability / mycelium-core::store", responsibilities: &[Propagation],
        trigger: "a read of a capability or requirement advertisement (resolve, watch, wiring, demand, coverage gaps, role concentration, the A2A routing and card, group eligibility and projection, the gateway's resolve, demand, shard and LLM lookups, the provider preflight, agent facts); the GC tick",
        inputs: &[STORE, Input { source: "the entry's HLC stamp, its refresh interval and the wall clock (a reader's through the seam; the GC tick's read directly)", scope: "this node", freshness: "the decision clock" }],
        outcomes: &[Outcome { kind: Action, reasons: &["stale_skipped", "tombstone_collected"] }, Outcome { kind: NoAction, reasons: &["fresh", "tombstone_in_window"] }],
        effects: &["a stale advertisement skipped by the reader, never deleted from the store; a tombstone older than the window removed"],
        guards: &[], may_trigger: &["prov.presence_floor"], may_inhibit: &[], depends_on: &[],
        symbol: "capability::CapEntry::is_fresh / ReqEntry::is_fresh / store::sweep_stale_tombstones", docs: "docs/guide/02-capabilities.md",
        tests: &["cap_entry_freshness", "future_stamped_entry_is_quarantined_not_fresh", "tombstone_gc_sweep_unpacks_hlc_timestamps", "a_stale_provider_is_neither_routed_to_nor_listed_on_the_card", "the_gateways_readers_skip_a_stale_advertisement_and_a_stale_requirement", "a_stale_own_advertisement_is_not_served", "a_stale_own_advertisement_is_not_projected_into_a_group", "an_own_advertisement_stamped_ahead_is_still_served", "a_node_whose_own_stamp_runs_ahead_is_still_eligible"], trace: CatalogueOnly,
        summary: "No entry carries a TTL. A capability or requirement advertisement its writer stopped refreshing stays in the store until it is overwritten or tombstoned; every reader skips it once it is older than three refresh intervals (or that far in the future) — revision 3, which brought the A2A routing and card, the membership governor's eligibility, the gateway's lookups, the group projection and agent facts to it. A node judges its **own** entries on staleness only, at every reader of them — the provider preflight, the group projection, its own eligibility and its agent facts (revision 4) — so a clock that reads its own stamp as ahead neither refuses its own skill, drops it from a group, judges itself ineligible nor leaves it out of its facts; a peer's entry is judged both ways. The cost: an own entry stamped far ahead and persisted before a clock correction stays live until the wall clock catches up with its stamp. A tombstone is collected by the GC sweep once it is older than `default_ttl × propagation_window_secs × 10` seconds, on the wall clock, not the seam. A stale view is possible in between. The id predates this scope — freshness at the reader plus tombstone collection — and is kept because recorded traces and fault reports name it.",
    },
    RuleDescriptor {
        id: "signal.admission", revision: 1, subsystem: "mycelium-core::signal", responsibilities: &[Admission],
        trigger: "a signal arriving at this node, local or forwarded",
        inputs: &[Input { source: "the signal's scope and this node's boundary groups (`grp/`)", scope: "this node", freshness: "local" }, Input { source: "the gossip shards' fill and the handlers' fill", scope: "this node", freshness: "sampled" }],
        outcomes: &[Outcome { kind: Action, reasons: &["admitted"] }, Outcome { kind: Refusal, reasons: &["scope_not_admitted"] }, Outcome { kind: Deferral, reasons: &["shed_under_load"] }],
        effects: &["delivery to local handlers; the sender log"],
        guards: &[Guard::Other], may_trigger: &["signal.suppression"], may_inhibit: &[], depends_on: &["signal.forwarding"],
        symbol: "ops::deliver_locally", docs: "docs/guide/03-signals.md",
        tests: &["individual_scope_bypasses_opacity", "boundary_transition_signals_are_never_locally_shed", "test_group_quorum_excludes_ex_member"], trace: Partial("refusals and sheds only; an admitted signal is the hot path and records nothing. Of those that arrived from another node, one record for each kind and scope a minute, and a count (`DecisionSink::repeats`)"),
        summary: "Admission is scoped (Cluster · Group · Individual) and shed under load — except Individual and the boundary transitions; shedding happens before the sender is recorded.",
    },
    RuleDescriptor {
        id: "signal.forwarding", revision: 2, subsystem: "mycelium-core::ops / connection", responsibilities: &[Propagation],
        trigger: "a signal emitted or received with TTL left",
        inputs: &[FRAME],
        outcomes: &[Outcome { kind: Action, reasons: &["forwarded"] }, Outcome { kind: NoAction, reasons: &["ttl_exhausted", "terminates_here", "seen"] }],
        effects: &["the gossip shards"],
        guards: &[], may_trigger: &["signal.admission"], may_inhibit: &[], depends_on: &[],
        symbol: "ops::emit_signal / forward_hint / connection::handle_connection", docs: "docs/wiki/dev/architecture/runtime-invariants.md",
        tests: &["forwarding_is_unconditional_through_non_member_relay", "a_received_signal_is_relayed_with_its_ttl_clamped_to_this_nodes_default_ttl", "a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted", "a_frame_addressed_to_this_node_is_delivered_and_not_counted_as_clamped"], trace: CatalogueOnly,
        summary: "Forwarding is unconditional (flood fallback); only admission is scoped, and a frame addressed to this node terminates here. A received signal's hop budget is clamped to this node's own `default_ttl` before it is relayed, as a received write's is, and counted (`signal_ttl_clamped`) — revision 2 (#960); revision 1 relayed whatever budget arrived. The clamp limits reach at every scope alike; it filters none.",
    },
    RuleDescriptor {
        id: "signal.suppression", revision: 2, subsystem: "mycelium-core::signal", responsibilities: &[Admission],
        trigger: "a signal delivered to this node of a kind it has suppressed until a time",
        inputs: &[Input { source: "the suppression table", scope: "this node", freshness: "local" }],
        outcomes: &[Outcome { kind: Refusal, reasons: &["suppressed"] }, Outcome { kind: Action, reasons: &["delivered"] }],
        effects: &["a suppressed signal is dropped before its handlers, never held or delivered later, and counted (`gossip_signals_rejected_total`); the sender log and last-signal time still record it"],
        guards: &[Guard::Cooldown], may_trigger: &[], may_inhibit: &[], depends_on: &["signal.admission"],
        symbol: "signal::SignalHandlers::deliver / SuppressionTable::is_suppressed_at", docs: "docs/guide/03-signals.md",
        tests: &["test_suppress_blocks_delivery", "test_suppress_allows_after_expiry", "test_unsuppress_lifts_early", "test_suppress_still_updates_last_signal"], trace: CatalogueOnly,
        summary: "A kind can be suppressed until a time: until then its signals are dropped at delivery, not held, while quorum counting and the last-signal time still see them. Suppression never changes forwarding.",
    },
    RuleDescriptor {
        id: "cap.match", revision: 4, subsystem: "mycelium::capability", responsibilities: &[Response],
        trigger: "a resolve, a demand, the offline check, a group filter",
        inputs: &[Input { source: "`cap/` advertisements as gossiped", scope: "the fleet as this node sees it", freshness: "as gossiped; every reader skips an entry older than three refresh intervals (`CapEntry::is_fresh`, rule `kv.expiry`) — revision 3" }],
        outcomes: &[Outcome { kind: Action, reasons: &["matched"] }, Outcome { kind: NoAction, reasons: &["ns_or_name_differs", "schema_id_differs", "constraint_unmet"] }],
        effects: &[], guards: &[], may_trigger: &["prov.demand_response"], may_inhibit: &[], depends_on: &["kv.propagation"],
        symbol: "capability::CapFilter::matches", docs: "docs/guide/02-capabilities.md",
        tests: &["filter_matches_capability", "constraint_matches_eq_ne", "constraint_matches_ordering", "a_ne_across_types_fails_like_every_type_cross_constraint"], trace: CatalogueOnly,
        summary: "The one matching rule, shared by the resolver and the offline check: namespace, name, schema id, typed attribute constraints. A constraint across value types never matches — `ne` included, which until revision 4 matched any value of another type. Matching does not consult opacity: a caller that wants to route around a busy provider reads its trail itself (`is_node_opaque`, `peer_load`).",
    },
    RuleDescriptor {
        id: "membership.governed", revision: 4, subsystem: "mycelium::membership_governor", responsibilities: &[Response],
        trigger: "the governor tick",
        inputs: &[Input { source: "the governed group's roster and floor (`grp/`, `sys/`), less the members this node has evicted (its peer table) — revision 2, adopter-surface X6", scope: "the group as this node sees it", freshness: "as gossiped; the confidence bound applies" }, Input { source: "the eligible set: the nodes whose `cap/` advertisements match the group's filter — revision 3, fresh ones only (`CapEntry::is_fresh`), so a crashed node is not counted eligible; this node's own judged on staleness only (rule `kv.expiry`)", scope: "the fleet as this node sees it", freshness: "as gossiped; three refresh intervals" }, Input { source: "ViewConfidence (peers heard, staleness)", scope: "this node", freshness: "computed at the tick" }],
        outcomes: &[Outcome { kind: Action, reasons: &["join", "leave"] }, Outcome { kind: Deferral, reasons: &["view_not_confident", "settling", "spacing"] }, Outcome { kind: NoAction, reasons: &["hold"] }],
        effects: &["this node joins or leaves the group (`grp/`); the control ledger"],
        guards: &[Guard::Settling, Guard::Cooldown], may_trigger: &["prov.presence_floor"], may_inhibit: &[], depends_on: &["kv.propagation"],
        symbol: "agent::membership_governor", docs: "docs/guide/22-stability-and-control.md",
        tests: &["a_membership_decision_classifies_by_cost_not_by_verb", "a_stale_membership_intent_stops_declaring_a_floor", "healthy_membership_in_bounds_does_not_trip", "a_node_whose_advertisement_has_gone_stale_is_not_eligible", "a_node_whose_own_stamp_runs_ahead_is_still_eligible", "an_inverted_membership_band_is_refused_and_read_as_absent"], trace: Instrumented,
        summary: "This node rolls to join or leave a governed group against the intent's band — after spacing and settling, and (under an enforcing profile) only on a confident view. An intent whose band is inverted (`min > max`) governs nothing: it is read as absent and counted (revision 4).",
    },
    RuleDescriptor {
        id: "gateway.auth", revision: 1, subsystem: "mycelium::agent::http", responsibilities: &[Authority],
        trigger: "every gateway request",
        inputs: &[Input { source: "the bearer or JWT presented, the token tables, `[oidc]`", scope: "this node", freshness: "local" }],
        outcomes: &[Outcome { kind: Action, reasons: &["admitted", "anonymous_open_gateway"] }, Outcome { kind: Refusal, reasons: &["authentication_required", "insufficient_scope"] }],
        effects: &["the resolved principal and granted scopes travel to the handler"],
        guards: &[Guard::Authority], may_trigger: &["ae.preflight"], may_inhibit: &[], depends_on: &[],
        symbol: "http::gateway_auth / required_scope", docs: "docs/operations/rbac.md",
        tests: &["named_tokens_alone_still_close_the_gateway", "a_token_table_this_build_cannot_enforce_refuses_to_start", "an_exposed_gateway_with_no_credential_refuses_to_start"], trace: CatalogueOnly,
        summary: "Deny by default under `compliance`: a route needs its scope; with no credential model the gateway is open — on loopback only, since a non-loopback one refuses to start unless `gateway_allow_unauthenticated` waives it — and a table the build cannot enforce refuses to start.",
    },
    RuleDescriptor {
        id: "ae.preflight", revision: 5, subsystem: "mycelium::agent::http", responsibilities: &[Authority],
        trigger: "a gateway dispatch that an evaluator covers",
        inputs: &[
            Input { source: "the action envelope, the presented mandate, the deployed policy revision", scope: "this request", freshness: "the decision clock" },
            Input { source: "the actor's recent decisions, when the evaluator asks for them (post-360 row K); carried on the evidence record", scope: "this enforcement point (its evidence journal)", freshness: "the journal, read in the background once an evaluator that asks for history is attached (unavailable until then), and kept current by every record appended" },
            Input { source: "from a routing door (post-360 row R), the destination decided on with its declared locality and the request's data class; carried on the evidence record with the destinations already refused", scope: "this request; the locality is the provider's own `llm-meta` declaration", freshness: "the provider's ad as gossiped; the class as classified at the door" },
            Input { source: "a fleet counter's seats — consensus decisions under `consensus/life/`, slot `ae-seat/…` (post-360 row K2, `HistoryScope::FleetConsensus`); a permit then claims a seat by consensus before admission", scope: "the fleet (the exclusive verbs' electorate)", freshness: "this node's replica for the hint; the claim is a consensus round, `Indeterminate` without a quorum" },
            Input { source: "the fleet tally — every enforcement point's `sys/ae-tally/` entries and heartbeats (post-360 row K2, `HistoryScope::FleetTally`)", scope: "this node and every peer whose heartbeat is fresh", freshness: "as gossiped: `control_max_staleness_ms`, with this node's view under the governors' confidence bound; approximate (detection, not prevention); a member with no heartbeat, a stale one or one from the future is unknown coverage, and the tally is not established" },
        ],
        outcomes: &[Outcome { kind: Action, reasons: &["permit"] }, Outcome { kind: Refusal, reasons: &["deny", "indeterminate", "mandate_revoked", "mandate_expired", "stale_policy"] }, Outcome { kind: NoAction, reasons: &["inert_no_evaluator"] }],
        effects: &["the evidence journal record before dispatch; the audit chain reference under `compliance`", "a fleet-consensus permit: a seat decided by consensus after the per-actor gate is released, held a window from admission and then released by its holder, leased for the rule's window plus a margin as the crash fallback (row K2)", "a fleet-tally permit: this node's `sys/ae-tally/` entry and heartbeat (row K2)"],
        guards: &[Guard::Authority], may_trigger: &[], may_inhibit: &[], depends_on: &["gateway.auth"],
        symbol: "http::ae_preflight / ae_record; fleet_history::{establish, claim_seat, publish_permit}", docs: "docs/guide/20-authorising-actions.md",
        tests: &["an_expired_envelope_is_denied_before_the_evaluator_runs", "test_c7_the_bypass_matrix_no_door_runs_revoked_work", "at_most_three_posts_in_ten_minutes_counted_at_this_gateway", "the_consensus_scope_admits_at_most_n_across_three_gateways_under_concurrent_calls", "without_a_quorum_the_consensus_scope_is_not_established", "the_tally_scope_converges_and_refuses_after_convergence", "a_stale_publisher_makes_the_tally_not_established", "a_claim_waiting_on_a_quorum_holds_up_no_other_call", "a_seat_decided_too_late_for_its_window_is_not_admitted", "a_peer_with_no_heartbeat_makes_the_tally_not_established", "a_routed_call_claims_a_seat_and_carries_its_route", "a_fleet_counter_past_the_bounds_is_not_established_at_the_enforcement_point", "a_confidential_request_to_an_external_destination_is_denied_naming_class_and_locality"], trace: CatalogueOnly,
        summary: "Permit, deny or indeterminate, recorded before the work runs; a refused mandate denies before policy runs, so a policy engine cannot launder a revocation. A history limit counts at the scope its rule names: this point, a consensus counter (exact; a seat claimed before admission) or the gossiped tally (approximate, and not established when its coverage is not); a fleet limit past 1 024 seats or a 24-hour window is not established.",
    },
    RuleDescriptor {
        id: "ae.exposure", revision: 2, subsystem: "mycelium::agent::exposure", responsibilities: &[Authority],
        trigger: "a gateway dispatch an evaluator permitted, of an actor and operation an exposure `[[rule]]` selects, under the `observe` profile or an enforcing one (adopter-surface Y5); revision 2, adopter-surface Y11 — also a tuple take, a blackboard claim and the four emit doors (`signal.emit`, `mailbox.deliver`, `overlay.emit_reliable`, `shard.emit`), by their Rust verbs and gateway routes, each decided only when a rule selects its operation and untouched otherwise",
        inputs: &[
            Input { source: "the request's causal fields (`_meta.parent`, `_meta.correlation`) and the unresolved effects they name — an effect whose outcome is not known (prepared and unanswered, unknown, unresolved) whose prepared record or latest execution evidence is the parent, or whose run is the correlation — counted, and the oldest one's preparation time, from the attached exposure source, the external-effect reconciler", scope: "this enforcement point (`enforcement_point`, which needs a source), or this node's source if any and every node's `sys/ae-exposure/` summary (`fleet_tally`)", freshness: "the source read at the decision; a peer's summary as gossiped, `control_max_staleness_ms`, under the governors' confidence bound — a peer with no summary or an unreadable, stale, future-dated or truncated one, or a member out of view whose last summary lists a record the request extends, is unknown coverage" },
            Input { source: "the node's control profile", scope: "this node", freshness: "read at the decision" },
        ],
        outcomes: &[Outcome { kind: Action, reasons: &["clear", "independent", "shadow_would_hold", "shadow_would_not_establish"] }, Outcome { kind: Refusal, reasons: &["held", "not_established"] }, Outcome { kind: NoAction, reasons: &["exempt"] }],
        effects: &["on a hold, the evaluator's permit becomes a deny naming the threshold, recorded in the evidence journal and nothing dispatched; in shadow, the permit stands and what an enforcing profile would have done is added to what it checked", "this node's `sys/ae-exposure/{node}` summary, on the tally heartbeat's tick; out-of-view nodes' unreadable, forged or past-the-horizon summaries collected"],
        guards: &[Guard::Authority], may_trigger: &[], may_inhibit: &[], depends_on: &["ae.preflight"],
        symbol: "exposure::{gate, judge, sum_fleet, collect_summaries}; http::ae_decide; door::decide", docs: "docs/features/exposure-policy.md",
        tests: &["every_door_holds_work_extending_an_unresolved_closure_and_admits_independent_work", "in_shadow_every_door_admits_and_counts_what_it_would_hold", "in_shadow_a_door_admits_what_a_default_deny_evaluator_refuses", "a_raw_call_of_a_doors_kind_runs_that_doors_decision", "a_door_no_rule_selects_is_untouched", "a_compensation_is_admitted_while_a_new_dependent_call_is_held", "independent_work_passes_while_work_extending_the_closure_is_held", "the_shadow_profile_counts_and_holds_nothing", "the_aged_record_threshold_fires_with_the_size_threshold_unmet", "a_policy_denial_counts_nothing", "an_unreadable_closure_is_not_established_on_an_enforcing_rung", "the_reconcilers_own_work_and_a_grant_are_never_held", "unknown_coverage_in_the_tally_is_not_established"], trace: CatalogueOnly,
        summary: "Hold new work that extends an unresolved closure — its parent an unresolved effect's record, or its run that effect's — while that closure is past a threshold, its size or its oldest record's age, each on its own; work that names no unresolved effect passes; never a probe, a compensation, a protective shed or a rescue from zero; shadow under `observe`, held under the enforcing profiles, untouched under `legacy`; a closure that cannot be read is not established, never empty.",
    },
    RuleDescriptor {
        id: "provider.enforcement", revision: 7, subsystem: "mycelium::agent::provider_enforcement", responsibilities: &[Authority],
        trigger: "a protected RPC kind, or a hosted capability's `cap.invoke/…` kind, arriving at a provider with enforcement on, or with a cohort budget attached",
        inputs: &[Input { source: "the node's evaluator and execution authority; the carried mandate; the gateway's `call:` mandate in the envelope's second slot, and this node's KV copy of its checkpoint; the verified caller context; the cohort budget, if attached", scope: "this node", freshness: "the decision clock" }],
        outcomes: &[Outcome { kind: Action, reasons: &["permit"] }, Outcome { kind: Refusal, reasons: &["deny", "indeterminate", "not_recorded", "no_evaluator", "caller_context_refused", "malformed_call", "resource_unnamed", "resource_not_here", "resource_not_served", "at_capacity", "mandate_lapsed_before_run", "call_mandate_not_established"] }, Outcome { kind: NoAction, reasons: &["enforcement_off", "not_protected"] }],
        effects: &["the evidence journal; the handler never runs on a refusal"],
        guards: &[Guard::Authority, Guard::ResourceBudget], may_trigger: &[], may_inhibit: &[], depends_on: &[],
        symbol: "provider_enforcement::check", docs: "docs/guide/20-authorising-actions.md",
        tests: &["test_c7_the_bypass_matrix_no_door_runs_revoked_work", "a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call", "a_permit_the_cohort_budget_refuses_is_recorded_as_nothing_ran", "a_cancellable_call_runs_only_registered_under_its_call_mandate_and_a_cancel_stops_it", "a_call_mandate_lifted_from_another_envelope_of_the_same_gateway_is_not_established", "a_rule_on_llm_invoke_is_applied_at_the_built_in_provider", "a_mandate_that_lapses_stops_a_running_llm_invoke", "a_revoked_mandate_runs_no_llm_backend", "a_cohort_budget_counts_llm_invoke_with_enforcement_off_and_a_full_pool_is_429", "a_members_direct_call_of_a_hosted_capability_is_decided_at_an_enforcing_provider", "the_envelopes_claim_does_not_redirect_a_hosted_capability_call", "a_frame_naming_this_node_as_its_sender_is_decided_as_the_node", "a_cohort_budget_counts_a_hosted_capability_call", "what_is_decided_is_what_is_handed_over_at_both_doors", "a_mandate_bound_at_the_mcp_door_verifies_on_a_direct_call_of_the_same_tool_and_arguments"], trace: CatalogueOnly,
        summary: "Authority where the work happens: a protected call is checked at the provider at the five receivers the node serves protected work through — `rpc_rx`, the MCP tool loop, the bridged MCP loop, the SDK serve stream and the node's built-in `llm.invoke` provider — and not at two others (`bulk_serve`; an application's raw `signal_rx` receiver: each not built). A hosted capability's kind, `cap.invoke/{ns}/{name}`, is protected work at the provider (through `rpc_rx`): decided on what the kind names, never the envelope's claim — `tools/call` on `tool:{name}@{self}` for the `tool` namespace, as the MCP tool loop decides the same component, and `cap.invoke` on `cap:{ns}/{name}@{self}` for any other — with the payload as its arguments (as JSON, or `{payload_b64}` when it is not JSON); a kind under the prefix that names no capability, or a JSON payload that repeats an object key (the component is handed the bytes), is `malformed_call`; the wasm host's MCP bridge reaches its component in process, so a frame naming this node as its sender is decided as the node. The `llm.invoke` provider decides on the prompt skill its payload names (`prompt:{ns}/{name}@{self}`) and answers a refusal in its own `{error, detail, code, data}` shape; with enforcement on and no evaluator it is refused (`no_evaluator`); with it off no authority is checked, though an attached cohort budget still verifies the caller context and admits by cohort (`caller_context_refused`, `at_capacity`). `mandate_lapsed_before_run` is the wire `detail` of a refusal whose reason is `authority_not_established`: a permit decided on an established mandate whose re-assessment at registration no longer finds it established; where the mandate was revoked, the reason is `action_denied` and the `detail` `mandate_revoked`. `call_mandate_not_established` is the same reason's `detail` for a call a cancellable rule permitted whose gateway's `call:` mandate is not established here — absent, not this envelope's, not verifying — or whose term is already revoked (identity-and-lifecycle I4): the call is refused rather than run where no cancel could stop it.",
    },
    RuleDescriptor {
        id: "cons.acceptor_memory", revision: 2, subsystem: "mycelium::agent::acceptor_guard", responsibilities: &[Response],
        trigger: "an electorate adoption, declaration or genesis answer; a committed genesis found at start or arriving by gossip; an inbound copy of this node's own acceptor record; every prepare and proposal for a slot",
        inputs: &[
            Input { source: "`[persistence]` in the node's configuration", scope: "this node", freshness: "fixed at start" },
            Input { source: "the acceptor memory (`TaskCtx::consensus_accepted`), restored once at start", scope: "this node", freshness: "local, atomic" },
            Input { source: "a peer's copy of `sys/consensus-accepted/{me}/{slot}` and `consensus/committed/electorate/…`, as they arrive", scope: "one inbound update", freshness: "as gossiped; may be stale or forged" },
            Input { source: "the mark `votes-withheld` in the node's KV directory (`persistence::votes_withheld`)", scope: "this node", freshness: "read at start" },
        ],
        outcomes: &[
            Outcome { kind: Refusal, reasons: &["persistence_required", "slot_withheld", "votes_withheld"] },
            Outcome { kind: Action, reasons: &["memory_empty_warned", "promise_forgotten_withheld"] },
            Outcome { kind: NoAction, reasons: &["not_a_member", "copy_at_or_below_memory", "genesis_not_decided"] },
        ],
        effects: &["`TaskCtx::acceptor_withheld` (cleared only by a restart); the counters `electorate_persistence_refused`, `acceptor_memory_empty_for_electorate`, `acceptor_promises_forgotten`; never a Layer I write"],
        guards: &[Guard::Other], may_trigger: &[], may_inhibit: &[], depends_on: &["kv.propagation"],
        symbol: "acceptor_guard::{persistence_required, check_memory_for, install, withheld}", docs: "docs/design/consensus-electorate.md",
        tests: &["a_member_without_persistence_is_refused_an_electorate_by_name", "a_member_restarted_over_an_empty_store_is_warned_once_its_genesis_is_learned", "a_forgotten_promise_withholds_the_slot_so_a_second_value_is_not_decided", "a_node_that_set_its_files_aside_takes_part_in_no_vote"], trace: CatalogueOnly,
        summary: "An electorate member must keep its promises across a restart: no `[persistence]` is refused by name at every door, an empty store is warned once its genesis is known, and a peer's copy of this node's own record above its memory withholds the slot until the next start — detection, never prevention, and only of a copy that arrives before the next higher ballot. A node whose start set its files aside takes part in no vote at all, for good.",
    },
    RuleDescriptor {
        id: "a2a.admission", revision: 1, subsystem: "mycelium::agent::a2a", responsibilities: &[Admission, Authority],
        trigger: "a request on `/a2a`",
        inputs: &[Input { source: "an optional bearer or federation credential", scope: "this request", freshness: "local" }],
        outcomes: &[Outcome { kind: Action, reasons: &["identified", "anonymous"] }, Outcome { kind: Refusal, reasons: &["credential_invalid"] }],
        effects: &["a principal whose scopes are dropped; the AE preflight decides the rest"],
        guards: &[], may_trigger: &["ae.preflight"], may_inhibit: &[], depends_on: &[],
        symbol: "http::a2a_optional_auth", docs: "docs/operations/production-readiness.md",
        tests: &["a2a_is_anonymous_dispatch_whatever_bearer_is_configured", "a2a_beyond_loopback_with_no_evaluator_refuses_to_start"], trace: CatalogueOnly,
        summary: "An absent credential is anonymous and a present bearer's scopes are dropped: a bearer does not gate this route, an evaluator does.",
    },
    RuleDescriptor {
        id: "sched.run", revision: 2, subsystem: "mycelium::schedule", responsibilities: &[Response],
        trigger: "a schedule's tick, through the timer seam (`sched/{id}`)",
        inputs: &[
            Input { source: "the schedule's candidates (`cap/*/schedule/{id}`, each carrying its period and phase) and this node's own capabilities against the `holders` filter", scope: "the fleet as this node sees it", freshness: "as gossiped; an advertisement times out at three of its refreshes; read only after the loop's warm-up" },
            Input { source: "the last slot the fleet ran (the highest `sched/{id}/last/{node}` under this period and phase, an entry more than 64 slots ahead of this clock left out)", scope: "the fleet as this node sees it", freshness: "as gossiped; never lowered within one declaration — revision 2: a node's own entry that no reader would count (another period or phase, or more than 64 slots ahead) is replaced by the slot it runs, unless its stamp is newer: LWW keeps it and the run's trace says superseded" },
            Input { source: "the wall clock through the seam, and the slot it falls in", scope: "this node", freshness: "the decision clock" },
        ],
        outcomes: &[Outcome { kind: Action, reasons: &["ran", "ran_late", "ran_for_gap"] }, Outcome { kind: NoAction, reasons: &["not_holder", "not_eligible", "not_due", "already_ran", "last_ahead", "ignored_last_far_ahead", "stood_down"] }, Outcome { kind: Deferral, reasons: &["warming_up", "work_failed", "work_overran", "unacknowledged"] }, Outcome { kind: Refusal, reasons: &["declaration_mismatch"] }],
        effects: &["the application's work under the idempotency key `sched/{id}/{slot}`, given one period — or, for a client's schedule (Y12), the run handed to the client on `GET /gateway/schedules/run` and done when it acknowledges, a run never acknowledged traced `unacknowledged` and not recorded; this node's `sched/{id}/last/{node}`; the holder's advertisement `cap/{node}/schedule/{id}.holder`, which evaporates when it stops (the lease), withdrawn when work overruns — and, for a client's schedule, the candidacy too for the stand-down (`stood_down`), so another node holds; a client's stream is told each change of what the loop says when it runs nothing (a `status` event)"],
        guards: &[Guard::Other], may_trigger: &[], may_inhibit: &[], depends_on: &["cap.match", "kv.expiry", "sched.missed"],
        symbol: "schedule::{decide, Runner::tick}", docs: "docs/features/recurring-work.md",
        tests: &["a_tick_runs_the_slot_due_only_on_the_holder_and_only_once", "two_holders_under_a_partition_give_one_effect_at_the_destination", "a_host_outside_the_holder_band_never_runs", "work_that_overruns_its_period_is_abandoned_and_traced", "one_id_declared_two_ways_holds_nowhere_and_one_node_runs_one_loop_per_id", "a_run_recorded_ahead_of_this_clock_is_said_and_runs_nothing_until_reached", "a_run_recorded_too_far_ahead_is_left_out_said_once_and_the_schedule_runs", "a_client_receives_its_schedules_runs_and_an_acknowledged_run_records_its_slot", "a_run_never_acknowledged_is_traced_and_its_slot_is_not_recorded", "two_clients_under_a_partition_are_handed_one_key_per_slot", "a_stalled_clients_node_stands_down_and_the_healthy_one_takes_the_slots", "a_node_outside_the_band_tells_its_client_not_eligible", "a_client_declaring_an_applications_id_another_way_does_not_stop_it", "a_client_copying_an_applications_declaration_cannot_take_its_slots", "two_principals_schedules_of_one_id_run_independently", "a_sole_candidate_does_not_stand_down_for_one_missed_answer", "one_token_through_two_gateways_sharing_an_issuer_is_one_schedule", "lengthening_a_period_runs_each_slot_once", "a_poisoned_entry_is_replaced_by_the_next_run", "stopping_and_restarting_with_a_longer_period_runs_each_slot_once", "a_phase_change_does_not_skip_a_slot", "a_clock_corrected_within_the_drift_bound_leaves_the_node_silent_until_it_catches_up", "a_replacement_that_loses_to_a_newer_stamp_is_traced_superseded_not_replaced", "a_clients_schedule_over_a_poisoned_entry_is_handed_one_run_per_slot"], trace: Partial("every run, failure and overrun; a change to not_holder, not_eligible, warming_up, last_ahead, ignored_last_far_ahead, stood_down or declaration_mismatch, once; a tick that changes nothing records nothing"),
        summary: "After a warm-up, the rendezvous winner among the live candidates that declare the same period and phase holds and runs the slot due, under the key `sched/{id}/{slot}`, within one period; a partition has a holder on each side, and only a destination that deduplicates makes that one effect — the voluntary singleton, not a lock.",
    },
    RuleDescriptor {
        id: "sched.missed", revision: 2, subsystem: "mycelium::schedule", responsibilities: &[Response],
        trigger: "a holder's tick that finds slots after the last recorded run and before the one due",
        inputs: &[
            Input { source: "the last slot the fleet ran (the highest `sched/{id}/last/{node}` under this period and phase)", scope: "the fleet as this node sees it", freshness: "as gossiped; never lowered within one declaration (revision 2: an entry no reader counts is replaced by its writer's next run, unless its stamp is newer); read only after the loop's warm-up" },
            Input { source: "the wall clock through the seam, and the slot it falls in", scope: "this node", freshness: "the decision clock" },
            Input { source: "the schedule's `on_missed` policy and the catch-up cap", scope: "the declaration", freshness: "fixed at load" },
        ],
        outcomes: &[Outcome { kind: Action, reasons: &["ran_late", "ran_late_capped", "ran_once"] }, Outcome { kind: NoAction, reasons: &["skipped"] }],
        effects: &["the runs it causes, each naming this record its parent"],
        guards: &[Guard::Other], may_trigger: &["sched.run"], may_inhibit: &[], depends_on: &[],
        symbol: "schedule::decide", docs: "docs/features/recurring-work.md",
        tests: &["a_missed_run_is_decided_by_the_policy_with_its_reason", "a_missed_run_is_a_decision_in_the_trace_with_its_reason", "run_late_catches_up_at_most_the_cap_and_counts_the_rest", "a_failed_late_run_is_traced_and_the_runs_after_it_go_on", "a_failed_late_run_is_run_again_when_nothing_after_it_completes_and_the_trace_says_so", "slots_missed_while_no_client_held_are_a_decision_with_its_reason"], trace: Instrumented,
        summary: "A gap is decided, not replayed: skipped, run late each under its own key (at most 64), or run once for the gap under its newest slot's key; a schedule with no recorded run starts at the slot due.",
    },
];

/// A rule's catalogued revision, for a recorder in this crate to stamp on its record — so a descriptor's bump
/// reaches its records (#740: `membership.governed` was bumped to 3 in #734 while its recorder still wrote 2).
/// A rule not in [`RULES`] answers 0, which the catalogue refuses for any descriptor, and trips in a debug build.
pub(crate) fn catalogued_revision(id: &str) -> u32 {
    let revision = RULES.iter().find(|d| d.id == id).map_or(0, |d| d.revision);
    debug_assert!(revision != 0, "rule `{id}` is not in the catalogue");
    revision
}

/// #740's review, finding 1: the root crate's recorders write their rule's revision by hand
/// (`schedule.rs`, `membership_governor.rs`, and `mycelium-core`'s `ops.rs`, which cannot see this
/// table), so nothing tied a record to its descriptor. A test that drives a recorder hands the records
/// here: every record must carry its descriptor's revision, and each rule in `drove` must have been
/// recorded at least once, so a test that drove nothing does not pass.
#[cfg(test)]
pub(crate) fn assert_catalogued_revisions(records: &[mycelium_core::decision::DecisionRecord], drove: &[&str]) {
    for id in drove {
        assert!(records.iter().any(|r| r.rule == *id), "no {id} record: the test drove nothing for it: {records:?}");
    }
    for r in records {
        let d = RULES.iter().find(|d| d.id == r.rule).unwrap_or_else(|| panic!("{} is recorded but not in rules::RULES", r.rule));
        assert_eq!(r.rule_revision, d.revision, "a {} record carries its descriptor's revision", r.rule);
    }
}

#[cfg(test)]
mod catalogue_tests {
    /// This crate's descriptors pass the structural checks on their own — revision 0 refused among them
    /// (#740's review, finding 3). Relations into another crate are external here; the full gate is
    /// `mycelium-wasm-host`'s `rule_catalogue` test.
    #[test]
    fn the_root_catalogue_is_structurally_sound() {
        if let Err(errs) = mycelium_core::rule::Catalogue::gather_partial(&[super::RULES]) {
            panic!("{}", errs.iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n"));
        }
    }
}
