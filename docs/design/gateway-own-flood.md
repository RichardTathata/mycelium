# A gateway's own flood drops its own call requests: design note

**Status:** **agreed 2026-12-01 (maintainer); PR 1 built and merged (#865, released in 2.41.0, deprecations.md §178); PR 2 and A1 not built** — option (C), PR 1 = B-ii plus `not_sent` (§5, §6
answered). Issue #864 closes with PR 1; #863 rebases after it. Line numbers are from `origin/main` at `cc0d1fb5`.
Facts are marked *measured*, *code* or *inferred*.

**The promise at stake.** A gateway that accepts a client's `tools/call` promises that client an answer. The answer is
the provider's reply, or a receipt that names the rung it reached. Today, while the gateway is flooding its own peer
writers, it can lose the call's request without noticing. It then answers, 30 s later, `timeout`, which it records as
*unknown*. In fact it could have known that nothing left the node.

---

## 1. The defect and its evidence

**The hop** (*measured*, #864, debug, Apple M2 Max). I probed five points:
- the gateway's mint and send (`gateway_caller.rs:969-985`);
- `emit_signal`'s verdict in `rpc::call_framed` (`rpc.rs:540`);
- the shard's hand-off to the peer writer (`send_to_peer!` → `ChanVerdict::Full`, `tasks.rs:262-266`), decoding which
  kind was dropped;
- the provider's `mcp.invoke` loop and its `provider_enforcement::check` (`mcp.rs:151`, `:198`);
- the test's round boundaries.

I ran the mints test (`under_the_default_mode_…_behind_concurrent_mints`) with round 0 forced inconclusive, so round 1
always runs.

- **Unloaded, 3 of 3 passed.** In round 0 the request reached the provider in about 0.1 s. In round 1, behind round
  0's flood, it took 1.1 to 1.5 s: delayed, in order. At that point the gateway held about 30 000 `call/` records and
  the provider about 1 000. The gateway had dropped 20 000 to 22 000 frames.
- **Under load, 3 of 8 failed** (four copies at once plus eight busy loops, two batches) with CI's message
  `running_count 0 (wanted 1)`. Each failure shows the same sequence:
  1. `emit mcp.invoke queued_at_shard=true`;
  2. 83 µs later, `DROPPED signal mcp.invoke to writer (full)`;
  3. nothing more. The provider never received the request.

  Every passing run under load showed no `mcp.invoke` drop. The same probe also caught the shared copy of
  `sys.call-cancel.v1` dropped at that hand-off. That loss is harmless, because the lane carries its twin.
- **CI** (run 46431141753 on main, and #863's run 46557430147, three attempts of three) failed in the same place:
  round 0 inconclusive, round 1's call never registered. *Inferred* to be the same hop; CI ran no probe.
- **The two setup failures on main at `0b110315`** (`what-is-proven.md` `#call-cancel-forward-resent`: *"the client's
  call never ran, `running_count 0 (wanted 1)` … did not recur in 28 later runs"*) were never explained. They are
  *inferred* to be this hop: the same message, before any cancel, behind a mint flood.

**Why nothing notices** (*code*). There are four reasons:
- `rpc::call_framed` ignores `emit_signal`'s `bool` (`rpc.rs:540`). That `bool` means only "entered a shard queue"
  (drop point 1, control-lane.md §2.1).
- The drop happens later, in the shard worker (drop point 3), which tells no one and counts it in `dropped_frames`.
- The caller waits the whole dispatch timeout (30 s, `mcp_bridge.rs:340`) and answers `-32000 timeout`. It records the
  outcome as *unknown* (`mcp_bridge.rs:255`). The grant use the door claimed is **not** given back, because
  `release_grant_claim_after` releases it only for a refusal that happened before anything ran.
- Under `gateway_mint_call_mandates` the call's records are on disk, and its window is live until it lapses.

No retry exists for an `mcp.invoke` request, and a blind one would be refused anyway. A byte-identical repeat of an
envelope the provider already received is dropped unanswered, as a replay (`CallerError::unanswered`,
`gateway_caller.rs:374`; `mcp.rs:172`).

**Not a test defect.** The test only starts a call while the gateway's own flood is still in its writer channel.
Waiting for the outbound count to reach zero before each round makes it pass (4 of 4 under the same load), but that
wait hides the product's loss. The maintainer decided on 2026-12-01 that the product is fixed first.

## 2. Who promises what

- **The gateway** makes the flood. Group commit (#824) releases thousands of required-sync writes together, and each
  one is gossiped. The gateway also accepts the client's call and promises an answer. Both are its own behaviour, so
  the fix is its own behaviour: it can promise that it **sends its own request, or knows it did not**. It cannot
  promise that the provider receives the request.
- **The provider** promises to act on and answer each distinct call it accepts. What it accepts, and how it treats a
  repeat, is its own decision (O14's rule, decided 2026-11-30). No fix here may rest on what the gateway believes about
  the provider: that it is connected, that it is slow, or that it has the request. O2 showed that such beliefs are
  false.
- **Layer I** promises to apply and gossip what it is given. It learns no higher-layer law ("detection, not
  prevention"). Pacing a node's **own** sends, chosen by how the send was made rather than by key prefix, is the
  sender's behaviour. It is not a write guard.
- **The control lane stays for control signals** (D2 stands). `mcp.invoke` volume is set by clients, so it is not
  bounded the way `CONTROL_KINDS` must be.

## 3. The options

### (A) The gateway paces its own flood

The gateway's own gossip of required-sync writes (the mint's checkpoint and window, a revoke, the collector's
tombstones) waits for room at the shard→writer hand-off instead of being dropped. This is Appendix A's options (1) and
(2), and there are two forms:
- **A1, a paced push:** a node-local sender for the node's own required-sync gossip awaits writer room in its own
  task, with a bounded queue. Overflow is counted, and anti-entropy repairs it, as today. The shard worker keeps its
  never-block property.
- **A2, a bounded rate after a group commit:** a batch's gossip is released at the writer's drain rate.

**What it closes:**
- the flood at its source, for every best-effort frame that shares the writer behind it;
- the 15 000 to 22 000 dropped frames per run, which anti-entropy repairs only 25 to 30 s later.

**How it interacts with other parts:**
- **Group commit (#824):** unchanged. The records are still on disk before the envelope is sent. Only the push is
  spread out, not the sync.
- **Anti-entropy:** unchanged as the repair path, with fewer gaps to repair. StateResponse already awaits room
  (`connection.rs:800-806`).
- **Layer I:** the apply, the WAL and the receipts are untouched.

**Cost:**
- records reach peers at the writer's pace, not in a burst (*measured* drain about 2 850 records/s at a debug
  provider);
- one more task and queue per node;
- A2 needs a rate it can measure.

**What it leaves open:**
- floods the gateway does not make: plain `kv_set` from applications, frames relayed for other peers, Cluster signals;
- the writer's own drops (backoff, a failed write: drop points 4 and 5);
- the receiver's drops (points 6 and 7);
- the request is still not told when it is lost.

So A alone does not keep the call's promise.

### (B) The gateway learns its own drop

The request's send reports whether it was handed to a writer, and `call_framed` acts on that. There are two
mechanisms:
- **B-i, a hand-off report:** the request's `GossipItem` carries an optional one-shot notifier (`outbound.rs:189`),
  and the shard worker reports *handed* or *not handed* (Full, no route, no peers).
- **B-ii, await room for the requester's own request:** `call_framed` offers the request straight to the target's
  `WriterTx` with `send_counted` (`outbound.rs:265`), awaiting room up to its own deadline, as the lane offers its
  copy (`ops.rs:128`). Only the requester's task waits; no other emitter is blocked. With no direct writer (a relay
  route), it falls back to the shard as today, counted. *As built in PR 1* (`ops::emit_request`): the wait is
  cancel-safe (`send_counted_until` reserves a slot before it counts the frame), and the shard fallback also awaits
  room in the shard's own queue within the same deadline, so a full shard queue is `not_sent` too, never a silent
  drop at that hand.

**What the caller is told:**
- **Handed to a writer:** unchanged. The provider's reply, or at the deadline `-32000 timeout`, recorded as unknown
  (`DeliveryUnknown` in contracts-receipts terms; never a negative).
- **Not handed by the deadline:** an honest negative, because nothing left this node. The rung is "not sent". The
  client gets a distinct code (`not_sent`). The door's grant use is given back, as for a refusal before running. A
  minted call's mandate is revoked, as `cancelled_before_sent` is (`gateway_caller.rs:977`).
- **Re-sending a copy that was not handed** (B-i) is safe with identical bytes: the dropped copy provably never
  reached a socket, so no repeat can reach the provider. The re-send backs off (10 ms, doubling, capped by the
  deadline).

**Re-sending after an unknown fate** (a copy handed to a writer, then no reply) is a different question. It needs the
provider to treat a repeat as the same call:
- **Identity:** the hash of the whole signed envelope, as in O14, never the term alone. Identical bytes carry the
  identical signature, so a match is the genuine call. A copy keyed by term could otherwise be planted ahead of the
  genuine one. The call's term `c{n}` exists only under minting; the envelope id `n` exists on every v2 envelope.
- **The provider's answer to a repeat:**
  - join the answer in progress;
  - once the call has completed, give the retained answer if it holds one;
  - otherwise give a small `completed, answer not retained`, which tells the client the tool ran.

  The replay window's "dropped unanswered" stays for envelopes the provider has not verified.
- **Cost:** a bounded answer cache at the provider (results can be large).

This is not needed for the drop seen here, and is proposed only as a later step (§6, Q2).

**What B leaves open:**
- the flood itself (A);
- writer drops after the hand-off (points 4 and 5). Their fate is unknown and is answered at the deadline as today;
- the request still waits behind the flood (1 to 1.5 s *measured*). No bound on a call's latency is promised, so this
  is acceptable.

### (C) Both

B first, because it is the call's own promise. It is small, and it changes no throughput property. A follows as
Appendix A's row, after O11-2: the reader under `flush` changes how fast a burst drains, and A's rate depends on that.

### The other best-effort Individual signals on the same path

A covers these by removing the flood behind them; B covers only what is wrapped in `call_framed`:
- `rpc.result` replies (`rpc.rs:464`). A provider's own flood can drop its answer. B extended to `rpc_respond` would
  be the provider keeping its own promise to answer;
- `llm.invoke`, A2A `skill.invoke` and service RPC (all `call_framed`, so B covers their requests);
- bulk tickets and results (`bulk.rs:449`, `:574`, `:866`);
- mesh request/reply and gateway-emitted signals (`http/mesh.rs:762`, `:1107`; `http/signals.rs:84`);
- the mailbox to an owner (`service_handle.rs:364`);
- consensus PROPOSE and votes to a proposer (`consensus.rs:2961`, `:5354-5450`). Consensus re-proposes on its own
  timers, so a loss there is late, not wrong;
- and the KV `Data` frames themselves, which are not signals.

## 4. Recommendation and how to verify it

**Recommended: (C), with B-ii plus the `not_sent` answer as the first PR.** Awaiting room for its own request is the
gateway pacing its own send. It needs no re-send, so no identity question and no provider change. The deadline makes
the only negative an honest one.

To verify it:
- **Fail-first unit test:** hold the gateway's writer to the provider so its channel fills (the T2 shape in
  `control_lane_tests.rs`), then send a client's call.
  - Before the fix, the request is dropped at the hand-off, the provider never receives it, and the client gets
    `timeout`.
  - After the fix, with the hold released inside the deadline, the provider registers the call **exactly once** and
    the client gets the tool's answer.
  - With the hold kept past the deadline, the client gets `not_sent`, the grant use is released, and the provider
    never ran the call.
- **The flood test,** with both rounds forced (a test-only switch), under load (four copies plus busy loops), at least
  20 runs debug and 10 release, **without** the test-side wait: every round's call registers, with zero `mcp.invoke`
  drops at the hand-off. Plus the strict compliance lib line and `make check`.
- **Counters on `GET /stats`**, as built in PR 1: `rpc_requests` — `direct` (handed to the target's writer),
  `room_waits` (of those, after waiting for room), `via_shard` (no connected writer: relays, a first contact),
  `via_shard_unconnected` (of those, Q4's writer without a socket), `not_sent` — next to the existing `dropped_frames`
  and the outbound `unsent` count. No wait-time histogram in PR 1.

## 5. PR shape

1. **PR 1 (B-ii), fixing #864:**
   - the awaited offer in `call_framed` for a request with a direct writer;
   - `not_sent`, with its error code, the grant release and the minted call's revoke;
   - the counters;
   - the fail-first test and the forced-round flood test;
   - a feature page and registry entry for the new answer code;
   - `what-is-proven` rows and §9 O13's consequence updated.

   #863 rebases after it.
2. **PR 2 (optional), the provider's own reply:** `rpc_respond` awaits room the same way.
3. **Appendix A's row (A1),** after O11-2, decided separately.
4. **Re-send after an unknown fate,** with the provider's envelope-hash join, only if the counters show writer-side
   losses (Q2).

### As built in PR 1 (#865), beyond §5

- **One deadline bounds every wait** (#865's review, 2): the writer's room wait and, if that writer closes mid-wait (an
  eviction, a roots change, an abort), the shard fallback's, from one start — never a fresh full wait.
- **The reliable-emit route answers `{"ack": "timeout"}` for `not_sent`** (the maintainer's decision, #865's review, 5):
  the safe direction, never a false negative. The reason is `emit_reliable`'s `AckResult` and the SDKs' `emitReliable`,
  which have two values — not the route, which already answers the gateway's other refusals before sending as 4xx/5xx
  (`dispatch_refused`). **A possible follow-up:** answer `503 not_sent` there, so a caller learns a retry is safe.
- **Not covered, stated:** the shard fallback's own hand-off still drops on a full writer, silently (→ `Timeout`), and
  `bulk_call`'s ticket still goes by `emit_signal`; the grant's use is given back at `/mcp` and `/a2a` only — the LLM
  doors give back none on any refusal before sending (pre-existing); since fixed in 2.41.0, deprecations.md §181; the room wait does not watch a door's cancel (a call
  cancelled while it waits is sent once room comes, and stopped by the cancel's forward).
- **The mints test waits for the flood to reach the provider before round 1** (#865's CI, the maintainer's option
  (a), 2026-12-01). With round 1 forced, CI failed it twice more (runs 46624176186, 46644657320), and the diagnostics
  showed no drop: round 1's call was minted, waited for room, and was handed to the gateway's writer, which then held
  nothing; it lay in order on the connection behind the gateway's own gossip, which CI's provider applied at about 125
  `call/` records/s (557 → 3 057 in 20 s, the gateway holding 12 106), so it arrived after the 20 s registration wait.
  That is in-order latency, which no promise bounds (A1; and option (d) alone would not reorder the connection). Round 1
  now starts once a marker the gateway writes after round 0's flood is held by the provider (written again while it
  is not, in case its own frame is dropped). Drops stay covered by the held-writer tests. **#864's own CI failures may
  have been this latency rather than the hand-off drop** — inferred, not shown: CI never ran the probe, and the drop
  was shown locally under load. The provider's slow apply on CI is its own issue, #866.
- **What the forced round asserts** (#865's CI, the maintainer's decision, 2026-12-01). With the marker wait, round 1
  registered on CI, then missed bound 1 (the stop 3.56 s after the cancel, run 46659544068): after the long wait the
  gateway's data writer to the provider had no socket, the request went through the shard, and the cancel-forward took
  the shared path (D4) while the lane reconnected (425 ms). Why the writer was unconnected is #867 — a defect or
  idle-timeout behaviour, not established. The forced round now asserts only #864's property: the call registers after
  the flood and nothing is answered `not_sent`; its bound 1 is printed, not asserted. Bound 1 and every other assertion
  stay on the rounds that asserted them before #864 (round 0, and a later round only when the earlier ones were
  inconclusive).
- **A scatter's door outcome** (#865's review, 1, a pre-existing sibling made likelier by `not_sent`): a timed-out target
  beside a refused one is `Unknown`, never `Nothing` (`mesh::scatter_outcome`).

## 6. Questions, answered (the maintainer, 2026-12-01)

- **Q1 → a new client-visible code, `not_sent`, JSON-RPC `-32028`** (the number after #863's `-32027`, `store_full`);
  `503` at the raw routes (`dispatch_refused`). Documented in `deprecations.md` §178 and the feature page.
- **Q2 → not now;** decided from the counters (`GET /stats` `rpc_requests`).
- **Q3 → the provider's replies go in PR 2.**
- **Q4 → yes:** a writer with no connected socket counts as not handed; the request falls back to the shard, counted
  (`via_shard_unconnected`).
- **Q5 → A1 stays Appendix A's row,** after O11-2.

The questions as put:

- **Q1.** Is `not_sent` a new client-visible code, or `-32000` with a `reason`? It is the one negative the gateway can
  give, and it should not read as a timeout.
- **Q2.** Re-send after an unknown fate: wanted at all? If so, should a provider keep completed answers (memory), or
  answer `completed, answer not retained`?
- **Q3.** Should B also cover `rpc.result` replies in PR 1 (the provider's own promise), or in PR 2?
- **Q4.** For B-ii, should the awaited offer refuse to wait on a writer that has no connected socket? (D4's rule for
  the lane. In backoff, the writer drops whatever it dequeues, so waiting there buys a silent loss.) Recommended yes:
  treat it as not handed, and fall back to the shard.
- **Q5.** Is A1 still Appendix A's row after O11-2, or does B's evidence (zero request drops) move it later?
