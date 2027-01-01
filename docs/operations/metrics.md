# Metrics

Every number that a node can give to Prometheus, and every number in `GET /stats`. To look up one, search for its name. [Watch the fleet](../operate/watching-the-fleet.md) says which of them to begin with and how to collect them.

- **They are at `GET /metrics`** of each node that was built with the feature `metrics`. The published node was. Collect from every node: each one knows only what it saw itself.
- **A name ending in `_total` only counts up,** from 0 at each start. Look at how fast it rises. The others, marked *gauge*, say how it is now. Those marked *histogram* give times in milliseconds, in buckets from 1 ms to 30 s.
- **A number is there only after its event has happened once.** If one is missing, nothing of that kind has happened, or this node does not do such work.
- `cluster="<name>"` is on each of them if you [gave the fleet a name](../operate/how-a-fleet-runs.md#give-the-fleet-a-name).
- If several nodes run in one program, they share the numbers.

| If you want to know about | Look at |
|---|---|
| nodes that cannot reach each other, lost messages, a slow disk | [the network and the store](#the-network-and-the-store) |
| what the whole fleet looks like from here | [the state of the fleet](#the-state-of-the-fleet) |
| votes that do not come about | [agreement](#agreement) |
| who was refused, and why | [who may do what](#who-may-do-what) |
| installing | [the artifact library](#artifact-library) |
| models | [routing to models](#reason-routing) |
| alerts to copy | [alerts for Prometheus](#prometheus-alert-recipes) |
| the same without Prometheus | [reading `/stats`](#reading-stats) |

## The network and the store

[The dashboard for Grafana](../../dashboards/mycelium-grafana.json) shows most of these.

### Connections to other nodes

| Metric | What it says | What to do |
|---|---|---|
| `gossip_peers_connected` | Gauge. Nodes that this one sends to, also while it is still trying to reach them | 0 although it knows others (`mycelium_emergent_peers_known`): it cannot reach them |
| `gossip_messages_received_total` | Messages from other nodes | stands still: this node is cut off |
| `gossip_inbound_signal_silent_rounds` | Gauge. Rounds in a row in which no other node sent it a signal | rises here and not elsewhere: nobody passes signals on to this node |
| `gossip_connections_closed_by_peer_total` | Connections that the other side closed. What was sent last may not have arrived | a few when a node restarts. Steady: that node keeps refusing this one |
| `gossip_outbound_stalls_total` | Connections given up because the other side took nothing for `peer_write_stall_timeout_ms` | the other node hangs, or the way to it is very slow |
| `gossip_inbound_frames_stalled_total` | Connections closed in the middle of a message, because nothing or too little came | a very slow line, or somebody who opens connections and sends nothing |
| `gossip_inbound_connections_timed_out_total` | Connections closed because nothing was said on them in time | steady with healthy nodes: `inbound_idle_timeout_secs` must be larger than `writer_idle_timeout_secs` of the others |
| `gossip_inbound_per_source_refused_total` | Connections refused because one address already had `max_connections_per_source` | several nodes behind one address: raise the limit to two for each |
| `gossip_outbound_self_connects_total` | A dial to a stopped node on the same machine that reached itself, and was dropped | harmless. Steady: a local node is down |
| `gossip_other_process_refused_total` | Calls meant for another run of this node, before or after a restart. They were not carried out | a few after a restart. Without one: two nodes have the same address |
| `gossip_wire_version_refused_total` | Nodes of another version that were refused. `door`: `frame`, `datagram` | the log names the address. [Upgrade it, or keep it apart](deployment.md#rolling-upgrades) |
| `gossip_wire_unreadable_total` | Messages of the right version that could not be read | compare `wire_digest` in `/stats` of both nodes: one is of another build |

### Who is refused at the door

| Metric | What it says | What to do |
|---|---|---|
| `gossip_mesh_handshakes_refused_total` | Certificates that were refused. `reason`: `removed`, `no_identity_key`, `unreadable_names`, `client`, `consent`, `revoked`, `other_fleet`, `ended` | see [`mesh_handshakes_refused`](#reading-stats) for each reason |
| `gossip_identity_cert_days_left` | Gauge. Days until the certificate of this node ends | below 60: [renew it](cert-rotation.md#renewing-a-certificate) |
| `gossip_removed_member_frames_refused_total` | Messages refused because they come from a node that you removed. `frame` says what kind | that node still runs: stop it. With certificates, look at the handshakes too |
| `gossip_sessions_closed_by_removal_total` | Connections closed because their node was removed | expected after a removal |
| `mycelium_signatures_refused_total` | Signatures that do not count. `domain` says [for what](../reference/signatures.md#the-registry-of-domains), `reason` [why](../reference/signatures.md#refusals) | something was changed, or signed with a key that is not allowed or for another fleet. With `federation/call`: a partner changed its key, or somebody tries |
| `mycelium_kv_unsigned_frames_total` | Entries refused because they came without a signature, in a fleet with certificates | a node runs without `[tls]` |
| `mycelium_kv_signer_mismatch_total` | Entries refused because another node had signed them than the one they name | a member writes in another's name: find it |
| `mycelium_kv_future_stamps_total` | Entries with a time in the future. They were taken all the same. `door` says how they came | check the clocks. [It does not say whose](#kv_future_stamps) |

### Messages that got lost

| Metric | What it says | What to do |
|---|---|---|
| `gossip_individual_frames_dropped_total` | Calls, answers and votes dropped here. `door` says where: [the list](#individual_frames_dropped) | look here first when calls time out |
| `gossip_frames_dropped_total` | Messages that never left: the other node was down, or too much waited | grows all the time: raise `GOSSIP_WRITER_CHANNEL_DEPTH` ([tuning](../operate/tuning-and-scaling.md)), or find the node that is down |
| `gossip_frames_dropped_on_evict_total` | Of these, the ones that waited for a node when this one gave it up | expected when a node dies |
| `gossip_frames_fate_unknown_total` | Messages whose sending broke off. Perhaps they arrived | rises with `gossip_outbound_stalls_total`: a node does not read |
| `gossip_outbound_count_underflows_total` | A mistake in our own counting | should be 0. Report it |
| `gossip_signal_ttl_clamped_total` | Signals that wanted to go further than this node allows, and were cut | the nodes have different `default_ttl` |
| `gossip_signal_later_copies_more_hops_total` | Signals of which a later copy could have gone further. `first`: `spent` if this node passed the first on to nobody, `relayed` if it did | `spent` rises steadily: `default_ttl` is too small for this fleet |

### Signals and calls

| Metric | What it says | What to do |
|---|---|---|
| `gossip_signals_emitted_total` | Signals sent, by `scope` | |
| `gossip_signals_delivered_total` | Signals handed to a part of this program, by `kind` | |
| `gossip_signals_rejected_total` | Signals that this node did not act on because it was full, or the kind is switched off | the node has too much to do |
| `gossip_signal_handler_drops_total` | Signals lost because the one who listens was too slow | a handler or a stream does not read |
| `gossip_signal_client_evictions_total` | Clients that served a kind over HTTP, and were sent away because this node now does it itself | serve each kind in one way only |
| `gossip_signal_log_kinds_evicted_total` | Kinds of signals dropped from the log of senders, which has room for 4096 | somebody makes up new kinds all the time |
| `gossip_signal_log_kinds_refused_total` | New kinds refused there, because all 4096 are in use | this node listens to too many |
| `gossip_quorum_evidence_skipped_total` | Notes on who sent a kind that were not written, because there were too many senders | somebody floods a kind |
| `gossip_rpc_latency_ms` | Histogram. From a call to its answer | `histogram_quantile(0.99, sum(rate(gossip_rpc_latency_ms_bucket[5m])) by (le))`. Climbs: the callees are slow or full |
| `mycelium_bulk_fetches_refused_total` | Large transfers that could not be fetched. `reason`: `transport`, `too_large`, `no_tls_trust`, `status` | look at the node that sends |

### The control lane

A second connection to a node, for what must not wait, such as a cancel. What goes there also goes the usual way.

| Metric | What it says | What to do |
|---|---|---|
| `gossip_control_lanes_connected` | Gauge. Open now | |
| `gossip_control_lane_sent_total` | Messages sent there | |
| `gossip_control_lane_full_total` | Messages that found it full | too many cancels to one node |
| `gossip_control_lane_connect_failed_total` | It could not be opened | with TLS: the other node allows too few connections from one address. Raise `max_connections_per_source` to two for each node, or set `control_lane = false` |
| `gossip_control_lane_yielded_total` | Closed because the usual connection was gone | rises with `gossip_inbound_per_source_refused_total` there: the same |
| `gossip_control_lane_dropped_total` | Taken, and not sent | the same |
| `gossip_control_late_duplicates_total` | The second copy came later, and was dropped | expected |
| `gossip_control_lane_connect_ms` | Histogram. How long it took to open | so much later comes the first cancel to a node |

### Finding out that a node is dead

| Metric | What it says | What to do |
|---|---|---|
| `gossip_swim_local_health_multiplier` | Gauge, 1 to 4. How much longer this node waits before it calls another dead, because it is slow itself | above 1: this node has too little processor time, or a bad line |
| `gossip_swim_suspicions_held_by_traffic_total` | Nodes that did not answer, and were kept because they still sent something | UDP is blocked in one direction |
| `gossip_swim_gossiped_dead_held_total` | Others said that a node is dead, and this one still hears it | nodes disagree: one of them does not hear well |

### The store

| Metric | What it says | What to do |
|---|---|---|
| `gossip_store_entries` | Gauge. Entries that this node holds | grows without end: a program writes ever new keys. It stops at `max_store_entries` |
| `gossip_store_tombstones` | Gauge. Marks of deleted entries that are still kept | never goes down: report it |
| `gossip_kv_writes_total` | Writes by this node itself | a jump shows who writes much |
| `gossip_kv_deletes_total` | Deletes by this node itself | |
| `gossip_anti_entropy_rounds_total` | Comparisons with another node, to fill gaps | stands still while others are there: gaps are not filled. Calls that can be cancelled raise it too |
| `gossip_anti_entropy_replies_skipped_total` | Comparisons not answered, because the last answer to the same node was still on its way | that node does not read |
| `mycelium_kv_receipts_total` | How far writes with a receipt came. `local_durability`: `on_disk`, `buffered`, `not_configured`, `failed`, `unknown` | `failed`: the disk. Much `buffered`: [a power cut would lose it](../develop/what-an-answer-means.md) |
| `mycelium_locality_withdrawals_total` | An old note on where this node stands, taken back after you removed `locality_path` | rises steadily: another node keeps writing it |

### The disk

| Metric | What it says | What to do |
|---|---|---|
| `gossip_wal_append_failures_total` | Writes to the log that failed | **above 0: the disk is full or broken.** Nothing more is written until a snapshot repairs it |
| `gossip_wal_appends_refused_total` | Writes refused since then | rises on: the repair fails too. The log says why |
| `gossip_local_write_wait_timeouts_total` | Writes that gave up waiting. `wait`: `wal_queue`, `wal_ack`, `wal_sync` for the disk, `shard_room` for the program | the disk hangs, or the program gets no processor time |
| `gossip_local_write_slow_waits_total` | Writes that waited longer than a second. The same `wait`, without `wal_queue` | the same, earlier |
| `gossip_wal_wait_timeouts_behind_snapshot_total` | Of the first, those during a snapshot | the store is large: raise `wal_ack_timeout_ms` ([how far](../operate/tuning-and-scaling.md#wal-ack-timeout-sizing)) |
| `gossip_wal_inbound_in_flight` | Gauge. Entries from others that are not yet in the log | stays above 0: the disk is too slow. While it is, this node confirms to nobody that it has written |
| `gossip_wal_inbound_lead_waits_total` | With `sync_mode = "Flush"`: receiving waited for the disk | rises steadily: the same |
| `gossip_wal_syncs_total` | Times the disk was told to write at once | |
| `gossip_wal_batches_total`, `gossip_wal_batch_appends_total` | Groups of writes, and writes in them | the second divided by the first is how many share one |
| `gossip_dir_syncs_passed_over_total` | Directories above the data that this system cannot make safe | look in the log which one. If your data is in it, a power cut can lose the file |
| `mycelium_journal_slow_appends_total` | Entries in a journal that waited longer than a second. `journal` names it, `held_by` says `disk` or `process` | `ae/journal` is the evidence: calls wait for it |
| `mycelium_journal_append_timeouts_total` | Entries in a journal that got no answer in time. The same labels | nobody knows if they were written. With strict evidence, the calls were refused |

### The gateway

| Metric | What it says | What to do |
|---|---|---|
| `gateway_connections_open` | Gauge. Open now | near `gateway_max_connections`: raise it, or find who holds them |
| `gateway_connection_cap_waits_total` | Times nobody new was let in, because all were taken | the same. `/health` waits then too |
| `gateway_connections_timed_out_total` | Connections closed because nothing was asked | somebody opens connections and says nothing |

## The state of the fleet

What this node thinks of the whole. They are there only if you turn them on: `GOSSIP_EMERGENT_DETECTORS=1`. [What is wrong?](../operate/diagnosing.md) says what to do about each.

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_emergent_peers_known` | Gauge. Nodes that it knows of | |
| `mycelium_emergent_peers_heard` | Gauge. Nodes that it hears now | far fewer than it knows: do not trust its other numbers, and ask another node |
| `mycelium_emergent_max_staleness_ms` | Gauge. How old its oldest news is | **missing if it hears nobody.** So alert on `peers_heard` being 0 |
| `mycelium_emergent_capability_coverage_gaps` | Gauge. Things that somebody needs and nobody offers | start a provider |
| `mycelium_emergent_governed_group_conflicts` | Gauge. Groups that are too small or too large | [see here](../operate/diagnosing.md#a-group-has-the-wrong-size) |
| `mycelium_emergent_membership_flaps` | Gauge. Of these, groups that keep changing | the same, and more urgent |
| `mycelium_emergent_opaque_node_pct` | Gauge. How many of a hundred nodes say that they are full | from 34 on, the fleet has too little room |
| `mycelium_emergent_opacity_oscillations` | Gauge. Nodes that are full and free in turn | the limits are too tight |
| `mycelium_emergent_role_concentration_pct` | Gauge. How many of a hundred single roles one node has | [one node does everything](../operate/diagnosing.md#one-node-does-everything) |
| `mycelium_schema_mismatch` | Gauge. Offers passed over because they have another version of a schema. It only goes up, so look at how much it changed | [see here](../operate/diagnosing.md#schema-mismatch) |

What the tuner of a node does:

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_governor_auto_enabled` | Gauge. 1 if it may change settings by itself | |
| `mycelium_governor_floor`, `mycelium_governor_ceiling` | Gauge. The limits for each `param`. 0 is no lower limit, and -1 no upper one | a setting does not grow under load: its upper limit is too low |
| `mycelium_governor_ratchet` | Gauge. Whether a `param` may only go in one direction | |
| `mycelium_governor_locally_pinned` | Gauge. 1 if the `param` is fixed on this node | it then does not follow what the fleet wishes |
| `mycelium_control_decisions_total` | What governors did. `decision`: `proceed`, `held`, `would-hold`. `class`: what kind of act | `would-hold` shows what a stricter [profile](../operate/stability-and-control.md) would stop |

## Agreement

A vote without enough voters waits, and then ends in a timeout. It never decides by itself.

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_consensus_timeouts_total` | Votes that came to nothing. `reason` says why: below | [an agreement does not come about](../operate/diagnosing.md#an-agreement-does-not-come-about) |
| `mycelium_consensus_commit_conflicts` | Gauge that only goes up. Something was decided twice | [two answers were decided](../operate/diagnosing.md#two-answers-were-decided) |
| `mycelium_consensus_split_decisions` | Gauge that only goes up. Two decisions that hold at the same time. `kind`: `above_live`, `same_ballot`, `against_own_acceptance`, `outside_safety_profile` | the same |
| `mycelium_consensus_split_decisions_pending` | Gauge. Perhaps two decisions. It waits before it says so | |
| `mycelium_consensus_split_undeterminable` | Gauge that only goes up. Two decisions of which nobody can say if they held at the same time | happens when the holder of a lock dies. No alarm |
| `mycelium_consensus_same_value_other_identity` | Gauge that only goes up. The same answer, decided twice | no alarm |
| `mycelium_consensus_unrecorded_total` | A vote not cast because it could not be written to the disk. `role`: `proposer`, `acceptor` | look at the disk |
| `mycelium_consensus_ungoverned_safety_total` | Votes that matter, without a [fixed list of voters](../develop/agreeing.md#fix-who-may-vote) | fix who may vote. `consensus_require_electorate` refuses such votes |
| `mycelium_consensus_decided_floor_anomalies_total` | Votes blocked by an entry that cannot be right | somebody wrote it. The log names the entry |
| `gossip_electorate_routes` | Gauge. Direct ways to those who ask for a vote | |
| `gossip_electorate_route_floods_total` | Votes that had to take the long way | rises steadily: this node cannot reach them directly |

| `reason` of a timeout | What happened |
|---|---|
| `no_voters` | nobody answered: a broken network, or no other node is there |
| `promise_short`, `quorum_short` | too few answered |
| `contended` | somebody else was faster. It is no fault, if it does not go on |
| `all_opaque` | all said that they are full |
| `blocked` | the last vote is known only by its checksum |
| `unrecorded` | this node could not write to its disk |
| `ballot_exhausted` | an entry that cannot be right blocks the vote |
| `empty_groups` | the program asked for a vote of nobody |

When the list of voters is fixed, or is changed:

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_acceptor_guard_total` | `event`: `persistence_required`: a voter without a disk was refused. `memory_empty`: a voter has lost what it knew. `promise_forgotten`: it had forgotten one vote. `group_rewritten`: somebody wrote over its record | give voters [a disk](../features/persistence.md), and replace one that has lost its files. After `promise_forgotten` the node does not vote on that question until it is started again |
| `mycelium_electorate_roster_mismatch_total` | The nodes in the group are not those on the list | bring them together |
| `mycelium_electorate_stale_refusals_total` | Votes refused because they name an older list | a few during a change |
| `mycelium_electorate_waiting_refusals_total` | Votes refused because a change is not finished | the same |
| `mycelium_electorate_records_refused_total` | Lists that did not come from a vote, and do not count | somebody wrote them |
| `mycelium_electorate_retirements_undecided_total` | The old list could not be retired yet | try again. Until then, votes wait |
| `mycelium_electorate_migration_completions_total`, `mycelium_electorate_manifests_total`, `mycelium_electorate_slots_carried_total` | Changes finished, pages read, and decisions taken over | |
| `mycelium_electorate_carry_conflicts_total` | A decision could not be taken over, because there is another | [two answers were decided](../operate/diagnosing.md#two-answers-were-decided) |

## Who may do what

### Decisions and their record

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_ae_decisions_total` | Every decision at the gateway. `verdict`: `permit`, `deny`, `indeterminate`. `mapping`: `mapped`, `unmapped`, `ambiguous` | `permit` with `unmapped` must be 0. If not, report it |
| `mycelium_ae_preflight_refusals_total` | What was refused. `reason`: `action_denied`, `authority_not_established`, `evidence_not_recorded` | `evidence_not_recorded`: it was allowed, and could not be written down. Look at the disk |
| `mycelium_evidence_refusals_not_recorded_total` | Refusals that were not written down. `reason`: `rate`, one caller had too many. `queue_room`, the disk was too slow | above 0: a flood, or somebody who hides something. The audit log says whose |
| `mycelium_ae_exposure_total` | What the [exposure policy](../features/exposure-policy.md) did. `outcome`: `clear`, `independent`, `exempt`, `held`, `not_established`, and with `shadow_` what it would have done | `held`: clear up the actions with an unknown outcome |
| `mycelium_causal_fields_misplaced_total` | Calls that name their run in the wrong place, where nobody reads it | mend the client ([where it belongs](../features/causal-records.md)) |
| `mycelium_gateway_caller_refusals_total` | Calls whose gateway did not prove who is calling. `reason` says what was wrong | the clocks, or an old or wrongly set up gateway |
| `mycelium_gateway_providers_passed_over_total` | Providers not asked, because they have not said that they check who is calling. `door` says where | a few at a start. Steady: that provider cannot, or its note was deleted |
| `mycelium_gateway_actions_unsigned_refused_total`, `mycelium_provider_actions_unsigned_refused_total` | Calls without the signature that this client must give, at the gateway and at the provider. `kind` says what | the client does not sign |
| `mycelium_provider_cohort_refusals_total` | Calls refused because their [group of callers](../features/provider-enforcement.md) used up its share | |

### Grants

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_grants_pending` | Gauge. Questions that wait for a person | stays up: nobody answers |
| `mycelium_grants_requested_total`, `mycelium_grants_issued_total`, `mycelium_grants_refused_total`, `mycelium_grants_expired_total`, `mycelium_grants_revoked_total`, `mycelium_grants_verified_total` | Asked, given, refused, without an answer in time, taken back, and checked by the agent | many without an answer: `grant_window` is too short for people |
| `mycelium_grant_request_refusals_total` | Questions that could not be asked. `code`: `tool_name_too_long`, `store_full` | the name of the tool is longer than 1 KiB, or the store is full |
| `mycelium_grant_decision_refusals_total` | Answers that did not count. `code` says [why](../features/grants.md) | `not_the_decider` or `decision_predates_start` rises: somebody forges or repeats answers |
| `mycelium_grant_decision_memory_refusals_total` | Answers refused because of what this node remembers. `reason`: `answered_off_record`, `before_start` | the question was answered before, or is older than this run of the node |
| `mycelium_grant_use_reads_total` | Notes on the use of a grant that were not as they should be. Each counts as used. `reading` says what was found | [each of them](#grant_use) |
| `mycelium_gateway_decisions_unnamed_total` | Answers that do not say what the person saw, and were taken because you allowed it | let the client send it, and take the exception back |
| `mycelium_gateway_decisions_mismatched_total` | Answers refused because they are for another question. `field` says what differs | the person saw something else than what was asked |
| `mycelium_gateway_issues_arguments_unverified_total` | Grants not given because the arguments shown are not those asked for | somebody changed the question |

### Cancelling a call

[Mandates](../features/mandates.md) explains how it works.

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_gateway_call_mints_total` | Calls that can be cancelled | |
| `mycelium_gateway_call_mints_refused_total` | Calls for which that was not possible | if a rule demands it, they were refused |
| `mycelium_gateway_calls_cancelled_total` | Cancelled | |
| `mycelium_gateway_call_cancel_receipts_total` | What the provider said. `class`: `stopped`, `stop_requested`, `unbounded`, `not_running`, `forgotten`, `not_registered`, `not_held`, `refused`, `delivery_unknown`, `not_forwarded` | `delivery_unknown` and `forgotten`: nobody knows if it stopped |
| `mycelium_gateway_cancel_answers_delivery_unknown_total` | Clients that were told so | |
| `mycelium_gateway_call_cancel_forwards_total` | How asking the provider ended. `outcome`: `answered_first`, `answered_on_retry`, `answered_after_receipt`, `unanswered`, `superseded` | late answers all the time: messages get lost between the two |
| `mycelium_gateway_call_cancel_forward_attempts_total` | Every try. `attempt`: `first`, `retry` | |
| `mycelium_gateway_call_revokes_past_bound_total` | The client was answered before the cancel was safe on the disk. `site` says where | the disk is slow |
| `mycelium_gateway_call_checkpoints_reasserted_total` | Cancels that this node had to write again | somebody had deleted or replaced them |
| `mycelium_gateway_mcp_cancels_unmatched_total` | Cancels for a call that is not running | |
| `mycelium_gateway_mcp_cancel_table_full_total` | Calls that cannot be cancelled by their id, because too many run | |
| `mycelium_provider_call_cancel_forwards_refused_total` | Cancels that this provider refused. `reason` says why | somebody cancels what is not theirs |
| `mycelium_provider_call_cancel_exact_repeats_total` | The same cancel again. `outcome`: `answered`, `unanswered`, `promoted` | `unanswered`: another node repeats what it overheard |
| `mycelium_provider_call_mandate_refusals_total` | Calls not begun, because they were cancelled before or cannot be. `cause` says which | |
| `mycelium_provider_mandate_lapsed_total` | Calls not begun, because the right had ended in the meantime | |
| `mycelium_provider_door_cannot_stop_total` | Calls refused because a rule wants them to be cancellable, and this `door` cannot stop them | offer the service in another way, or change the rule |
| `mycelium_provider_door_stops_total` | This node stopped waiting for a program behind it. `door` says which. If that program stopped, nobody knows | |
| `mycelium_rpc_rx_answered_after_lapse_total`, `mycelium_rpc_serve_answered_after_lapse_total` | Work that went on and answered after it should have stopped, by `kind`: in this program, and over HTTP | mend the handler: it does not listen |
| `mycelium_call_checkpoints_refused_total`, `mycelium_call_checkpoints_stale_total`, `mycelium_call_checkpoints_missing_total` | Notes on cancelled calls that did not count, were older than one already known, or are gone | not 0 for long: somebody writes or deletes them |
| `mycelium_call_windows_refused_total` | One gateway has too many calls at once to keep track of each | |
| `mycelium_call_holds_refused_total` | Cancels for calls that had not arrived yet, and that this node had no room to remember | |

### Actions outside, and hosts to call

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_effects_refusals_total` | [Actions outside](../features/side-effects.md) that were refused or not clear. `kind`: `conflict`, `failed`, `delivery_unknown`, `unauthorised`, `external`. `leg` says more | `probe_budget_exhausted`: a person must find out. `retry_without_probe`: the program repeats without asking first. `egress_denied`: the host is not on the list |
| `mycelium_egress_credential_total` | Use of each secret, by `binding`. `event`: `attached`, `refused`, `dropped_on_redirect` | `refused`: somebody wanted to send it elsewhere |
| `mycelium_activation_egress_total` | What the proxy of an installed command did. `event`: `forwarded`, `tunnelled`, `refused`, `tunnel_idle`, `preauth_evicted` | `refused`: the command wants to go where it may not |
| `mycelium_agentfacts_records_refused_total` | Public lines or pages about a node that do not count. `record`, `reason` | somebody forged one, or it is too old |
| `mycelium_agentfacts_unsafe_number_total` | Numbers too large to be read the same in every language. `outcome`: `field_refused`, `document_refused`, `schema_as_text` | write such numbers as text |

## Artifact library

Installing components and files ([a fleet that grows](../develop/a-fleet-that-grows.md)).

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_artifact_installs_started_total`, `mycelium_artifact_installs_completed_total` | Begun, and finished | far more begun than finished or failed: some hang |
| `mycelium_artifact_installs_failed_total` | Failed. `stage`: `fetch`, `verify`, `place`, `activation`, `resources`, `host`, `deadline`, `panicked` | `verify`: the file is not the one that was signed |
| `mycelium_artifact_invocations_total` | Calls of components. `outcome`: `completed`, `component_error`, `host_error`, `fuel_exhausted`, `deadline_exceeded` | the last two: a component needs more than it may use |
| `mycelium_artifact_probe_withdrawals_total` | Taken out because it no longer worked | steady: it comes back and fails again |
| `mycelium_artifact_ineligible_skips_total` | Not installed here. `reason`: `reserved_namespace`, `kind_not_declared`, `no_runtime`, `budget`, `memory`, `disk` | the machine is too small, or `[hosts].kinds` leaves it out. Some are normal |
| `mycelium_artifact_installs_refused_by_rights_total` | Installs beyond the share of this node. Under the [control profile](../operate/stability-and-control.md) `EnforceAllocated` they were not done. Under any other they were done, and only counted | [shares](../features/adaptive-stability.md) |
| `mycelium_artifact_shadow_installs_total` | Proposals that run beside the real one | |
| `mycelium_artifact_acceptances_for_other_fleets` | Gauge. Proposals that were accepted for another fleet, and not for this one | let the reviewer accept it for this fleet too |
| `mycelium_artifact_publisher_unbound_total` | Refused, because you trust the key but did not say [what it may provide](../reference/unit-file.md#hosts). `at` says where | add it to `publisher_namespaces` |
| `mycelium_artifact_namespace_not_bound_total` | Refused, because the key may not provide this. `pass` says where | a publisher signs what is not theirs, or your list is too narrow |
| `mycelium_artifact_publisher_contested_total` | Not installed, because another trusted key provides the same name | give each its own names |
| `mycelium_artifact_trust_list_refused_total` | A program wanted to change whom it trusts after the start. Nothing was changed. `setter` says how | set it before the first round |
| `mycelium_artifact_catalog_lines_refused_total` | Lines in the catalogue that do not count. `reason`: `shadow_name`, `shadow_namespace`, `old_format`, `wrong_key` | publish again. `wrong_key`: a member copied a line to where it does not belong |
| `mycelium_artifact_lines_expiring`, `mycelium_artifact_lines_expired` | Gauge. Lines that end soon, or have ended. Nothing is installed from those that have | [publish again](artifacts.md#keys-fleets-and-expiry). On one node only: look at its clock |
| `mycelium_artifact_presence_sheds_total` | Taken out because there were too many | steady: the limits are too close together |
| `mycelium_artifact_presence_unranked_departures_total` | Providers that left, and were not stems | each stem counts it, so do not add them up |
| `mycelium_artifact_tool_name_held_total` | Components not offered as a tool, because this node has one of that name | rename one |
| `mycelium_wasm_host_emits_refused_total` | Signals that a component may not send. `reason`: `protected_kind`, `foreign_kind`, `malformed` | read the component: it tries more than it should |
| `mycelium_artifact_librarian_published_total`, `mycelium_artifact_librarian_tombstoned_total` | Lines that the librarian added and took out | |
| `mycelium_artifact_librarian_manifest_absent_total` | The librarian found no list, and left everything as it was | a wrong path, or a disk that is not there |
| `mycelium_artifact_holder_wrong_bytes_total` | A node gave another file than it should | the log names it: its disk is broken, or it lies |
| `mycelium_artifact_stage_refused_total` | Files not kept for others. `reason`: `size_not_the_lines`, `size_past_ceiling`, `stage_full` | `stage_full`: raise `--stage-limit-gib` |
| `mycelium_artifact_stage_parts_swept_total` | Halves of files, left by an earlier run and cleared away | |

Tools of other servers that a node [brings in](../features/mcp-tools.md). `bridge` is its number in your file, from 0:

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_mcp_bridge_up` | Gauge. 1 if it is connected | 0: the other server is away |
| `mycelium_mcp_bridge_connect_attempts_total` | `outcome`: `connected`, `failed` | |
| `mycelium_mcp_bridge_names_refused_total` | Tools not taken, because the name is in use, too long, or there are more than 256 | rename one |
| `mycelium_mcp_bridge_names_displaced_total` | Tools that took the place of an installed one with the same name | rename one |

## Guardrails

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_guardrails_admits_total` | Calls let through by a [limit for an agent](../secure/guardrails.md) | |
| `mycelium_guardrails_denials_sealed_total` | Calls stopped, and written to the audit log | find out who tries |

## Reason routing

Calls to models through the [router](../features/reason-router.md).

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_reason_route_attempts_total` | Tries | |
| `mycelium_reason_route_failovers_total` | Another node had to be tried | nodes with models stop, or are full |
| `mycelium_reason_route_no_provider_total` | Nobody has this model | install or start it |
| `mycelium_reason_route_exhausted_total` | All were tried, and all failed | the models do not answer |
| `mycelium_reason_route_cancelled_total` | The caller cancelled | |
| `mycelium_reason_route_policy_refusals_total` | A rule did not let it go to a node, or nobody was there to decide | see [where data may go](../features/inference-routing.md) |
| `mycelium_reason_route_inflight` | Gauge. Calls that are running | stays high while the tries stand still: they hang |

## Companion syncs

The second store of a [tuple space](../features/tuple-space.md) or a [blackboard](../features/blackboard.md), by `ns`.

| Metric | What it says | What to do |
|---|---|---|
| `mycelium_tuple_sync_failures_total`, `mycelium_blackboard_sync_failures_total` | It could not copy the first | **rises: it has only a part,** and would have only a part if it took over. The log says why |
| `mycelium_tuple_sync_oversized_total`, `mycelium_blackboard_sync_oversized_total` | At the first store: something is too large to be copied | only this node has it. The log names it |

## Prometheus alert recipes

Ready to copy. Collect from every node: if two nodes disagree, one of them is cut off. The first group needs `GOSSIP_EMERGENT_DETECTORS=1`.

```yaml
groups:
- name: mycelium-emergent
  rules:
  # Governed-group thrash — a conflict that is ALSO flapping. Critical.
  - alert: MyceliumGovernedGroupThrash
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps > 0
    for: 2m
    labels: { severity: critical }
    annotations:
      summary: "Governor-vs-auto-join thrash on {{ $labels.cluster }}"
      runbook: "docs/operate/diagnosing.md#a-group-has-the-wrong-size"

  # Steady governed-group conflict (intent vs reality) — warning.
  - alert: MyceliumGovernedGroupConflict
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps == 0
    for: 5m
    labels: { severity: warning }

  # A coordinator by accretion — one node holding most single-writer roles. Warning, and a long
  # `for:` on purpose: this is a standing structural condition, not an incident, and it should not
  # page. It is the thing you want noticed at the next review rather than at 3am.
  - alert: MyceliumCoordinatorByAccretion
    expr: mycelium_emergent_role_concentration_pct >= 60
    for: 30m
    labels: { severity: warning }
    annotations:
      summary: "One node holds {{ $value }}% of single-writer roles on {{ $labels.cluster }}"
      runbook: "docs/operate/diagnosing.md#one-node-does-everything"

  # Fleet-opacity storm — a third or more of the fleet shedding load. Critical.
  - alert: MyceliumOpacityStorm
    expr: mycelium_emergent_opaque_node_pct >= 34
    for: 2m
    labels: { severity: critical }

  # Capability-coverage gap — a demand with no provider, sustained.
  - alert: MyceliumCoverageGap
    expr: mycelium_emergent_capability_coverage_gaps > 0
    for: 5m
    labels: { severity: warning }

  # Unstable back-pressure — opacity oscillating.
  - alert: MyceliumOpacityOscillation
    expr: mycelium_emergent_opacity_oscillations > 0
    for: 5m
    labels: { severity: warning }

  # A node whose own view is badly partial — its diagnoses are a floor, not the whole
  # picture. Not a fleet pathology; a signal to cross-check, or that THIS node is the partitioned one.
  - alert: MyceliumObserverPartialView
    expr: mycelium_emergent_peers_heard < mycelium_emergent_peers_known * 0.5
    for: 5m
    labels: { severity: info }
    annotations:
      summary: "{{ $labels.instance }} hears < half its peers — diagnoses from here are partial"

- name: mycelium-consensus
  rules:
  # Consensus rounds timing out — the CP overlay is blocking (no quorum). Partition if reason=no_voters / promise_short.
  # `contended` is left out: another proposer was ahead — contention, not a stall.
  - alert: MyceliumConsensusStalled
    expr: rate(mycelium_consensus_timeouts_total{reason!="contended"}[5m]) > 0
    for: 3m
    labels: { severity: warning }
    annotations:
      summary: "Consensus timing out on {{ $labels.cluster }} (reason={{ $labels.reason }})"
      runbook: "docs/operate/diagnosing.md#an-agreement-does-not-come-about"

  # Two live decisions for one slot: a gauge per split kind, at 0 from the listener's start, so the
  # first split is seen. Same-value and undeterminable rows have their own gauges, outside this alert.
  - alert: MyceliumConsensusSplitDecision
    expr: delta(mycelium_consensus_split_decisions[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      summary: "Split consensus decision on {{ $labels.instance }} (kind={{ $labels.kind }})"
      runbook: "docs/operate/diagnosing.md#two-answers-were-decided"

  # Split-brain double-commit (healed partition). Gauge mirrors the /stats scalar → alert on delta.
  - alert: MyceliumCommitConflict
    expr: delta(mycelium_consensus_commit_conflicts[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operate/diagnosing.md#two-answers-were-decided"

  # Schema version skew — a provider is being routed around.
  - alert: MyceliumSchemaMismatch
    expr: delta(mycelium_schema_mismatch[10m]) > 0
    for: 2m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operate/diagnosing.md#schema-mismatch"
```

Add these, which need nothing turned on: `gossip_wal_append_failures_total` above 0, `gossip_identity_cert_days_left` below 60, and `mycelium_evidence_refusals_not_recorded_total` above 0.

## Reading `/stats`

`GET /stats` gives the numbers of one node as JSON, and needs no token. Most count from 0 at each start. Besides those here, it has `node_id`, `cluster_name` and `peers`. Many are the same as a metric above, and there you find what to do.

| In `/stats` | As a metric, or what it says |
|---|---|
| `store_entries`, `store_tombstones` | `gossip_store_entries`, `gossip_store_tombstones` |
| `dropped_frames` | more than `gossip_frames_dropped_total`: also what found a queue full |
| `frames_dropped_on_evict`, `frames_fate_unknown` | `gossip_frames_dropped_on_evict_total`, `gossip_frames_fate_unknown_total` |
| `connections_closed_by_peer`, `outbound_self_connects_refused` | `gossip_connections_closed_by_peer_total`, `gossip_outbound_self_connects_total` |
| `local_write_slow_waits`, `local_write_wait_timeouts`, `local_write_wait_timeouts_behind_snapshot` | the three in [the disk](#the-disk) |
| `evidence_slow_appends`, `evidence_append_timeouts`, `evidence_waits_not_the_disk` | the journals in [the disk](#the-disk), for the evidence. The third says how many of them the disk does not explain |
| `removed_member_frames_refused`, and `…_by_frame` | `gossip_removed_member_frames_refused_total` |
| `sessions_closed_by_removal` | `gossip_sessions_closed_by_removal_total` |
| `wire_version`, `wire_digest` | what this node speaks. Two nodes of a fleet have the same |
| `wire_version_refused`, `wire_unreadable`, and `…_by_door` | `gossip_wire_version_refused_total`, `gossip_wire_unreadable_total` |
| `signal_ttl_clamped` | `gossip_signal_ttl_clamped_total` |
| `signal_later_copies_more_hops`, `signal_later_copies_more_hops_spent_first` | `gossip_signal_later_copies_more_hops_total` |
| `signal_relays_hops_spent` | signals that could not go further, and ended here. Steady: `default_ttl` is too small |
| `signals_shed_inbound`, `signals_shed_local` | signals that this node did not act on because it was full: from others, and its own |
| `signal_forwards_dropped`, `signal_forwards_closed`, `signal_emits_unqueued` | signals not passed on, or not sent, because a queue was full or a part of the node has stopped |
| `signal_handler_drops`, `inbound_signal_silent_rounds` | `gossip_signal_handler_drops_total`, `gossip_inbound_signal_silent_rounds` |
| `consensus_signal_drops` | messages of votes that were lost, by kind and place. The next round of the vote makes up for them |
| `consensus_messages_refused` | `unverified`: messages of votes that could not be checked. `abstained`: votes not cast because this node was full |
| `consensus_split_decisions`, `consensus_split_undeterminable`, `commit_conflicts`, `consensus_decided_floor_anomalies` | the same names in [agreement](#agreement) |
| `consensus_ballot_space_exhausted` | votes that ended with `ballot_exhausted` |
| `electorate_routes`, `electorate_route_floods` | `gossip_electorate_routes`, `gossip_electorate_route_floods_total` |
| `sys_namespace_violations` | somebody wrote an entry that belongs to another node. It was written, and counted. Find out who |
| `cap_authz_violations`, `cap_authz_unsigned_policies` | offers left out, because their node lacks the role that a policy asks for, and policies that nobody you trust has signed |
| `schema_mismatch`, `locality_withdrawals` | `mycelium_schema_mismatch`, `mycelium_locality_withdrawals_total` |
| `governance_changes`, `governance_unaudited` | changes to how the fleet is run that this gateway took, and those of them that are not in the audit log |
| `rate_limited_senders` | nodes that send too much |
| `task_count` | parts of the program that run side by side. About 20 in a fleet of three. Grows without end: report it |
| `grant_decisions_refused`, `grant_requests_refused` | `mycelium_grant_decision_refusals_total`, `mycelium_grant_request_refusals_total` |
| `call_cancel_receipts`, `call_cancel_forwards`, `door_stops` | the numbers in [cancelling a call](#cancelling-a-call) |
| `mcp_bridges` | the tools of other servers, one for each |
| `federation_wrong_destination_refused`, `federation_replays_refused`, `federation_replays_undecidable`, `federation_credentials_already_answered`, `federation_catalogues_refused` | calls of partners that were refused, and lists of partners that did not count ([each](../operate/federation-in-operation.md#watch-the-link)) |

Only a program that holds the node can see these, with `GossipAgent::system_stats()`: `gc_alive` and `health_monitor_alive`, which must be true, and `dead_shards`, which must be 0. Otherwise a part of the node has stopped: restart it, and report it.

Some need more words:

### `individual_frames_dropped`

Calls, answers and votes that this node dropped. Who sent them sees only a timeout, and nobody sends them again. It counts copies: another copy may have arrived. The log has a line too, at most every ten seconds for each reason.

| | What happened | What to do |
|---|---|---|
| `dial_failed`, `backoff` | the other node is down, or refuses this one | look there |
| `no_route`, `relay_no_route` | this node knows nobody who could take it | it is cut off |
| `shard_full`, `writer_full` | too much waits | [tuning](../operate/tuning-and-scaling.md) |
| `writer_stopped` | the connection was being closed | |
| `fate_unknown` | the sending broke off. Perhaps it arrived | |
| `hops_spent` | it could not go further | `default_ttl` is too small |
| `oversize` | it was too large | use a bulk transfer |
| `rate_limited` | the sender sends too much | |
| `unnamed`, `question` | the callee could not be asked in time which run of it is there | a few after a restart |
| `left_to_relays` | left to others, because the direct way is broken | |

### `process_names`

A call names the run of the node that it is for, so that a restarted node does not carry out what was meant for the one before ([calls](../features/service-calls.md)).

| | What it says |
|---|---|
| `refused` | calls for another run of this node. Without a restart: two nodes have one address |
| `turned_away` | calls of this node that another refused for that reason. The caller was told `callee_restarted` |
| `asked` | times it had to ask for the name |
| `records_refused` | names that their node had not signed. Rises steadily: a member writes another's |

### `mesh_handshakes_refused`

Certificates refused, also one by one in `mesh_handshakes_refused_by_reason`. It counts tries, and not nodes. A certificate from a CA that this fleet does not know is not counted.

| | Whose it is | What to do |
|---|---|---|
| `removed` | a node that you removed | it still runs: stop it |
| `revoked` | a node whose key was replaced, or called stolen | find out who uses it |
| `ended` | a node whose time is over | [renew it](cert-rotation.md#renewing-a-certificate). The log says whose |
| `other_fleet` | a node of another fleet | a wrong address |
| `client`, `consent` | a client or a person | they must use the gateway |
| `no_identity_key`, `unreadable_names` | nobody that a fleet would issue | issue a new one |

### `individual_flood_fallbacks`

Calls that had no direct way, and were sent to everybody to be passed on. If it keeps growing while no node comes or goes, two nodes call each other often and are not connected. [Connect them](../features/service-calls.md#two-nodes-that-call-each-other-all-the-time). If the log says `reconnect backoff`, the other node
does not answer, and connecting them does not help.

### `grant_use`

What a node found where the use of a grant is written down, if it was neither empty nor in order. **Each counts as used, so nobody can use a grant twice by it.**

| | What it says |
|---|---|
| `tombstone`, `release_forged`, `release_replayed` | a member wrote where it may not |
| `unverifiable` | the same, or another node has changed its key since it used the grant |
| `superseded` | the note of this node was overwritten at once. The call was refused |
| `not_stored` | the store is full. The call was refused |
| `release_elsewhere` | a client tried again at another gateway. Nothing is wrong |

### `kv_future_stamps`

Entries with a time later than the clock of this node allows, which is five minutes ahead (`max_clock_drift_ms`). **They are counted, and taken.** Such an entry stays until its time has come: nobody can overwrite it before, with a right clock. `kv_future_stamps_by_door` says how they came.

**It does not say who did it.** There are three causes:

1. The clock of a node is ahead. All others count what it writes.
2. The clock of **this** node is behind. It counts what everybody writes.
3. Somebody once sent an entry from the far future. Nodes that saw it move their clocks as far ahead as they may, and what they write then is counted by others, although their clocks are right.

So first compare the clocks. If they are right, somebody caused it, and each member can. It goes on counting after that, since nodes compare what they have and count the same entry again.
