# Operating the companions

> Audience: **DevOps**. The developer "which companion do I want / how do I build on one" story is
> [building-on-mycelium §5](../guide/building-on-mycelium.md#5-start-from-a-template-not-a-blank-file)
> and the [FAQ](../guide/faq.md). This runbook is about *running one in production*.

Every companion builds only on Mycelium's public API, but each has an operational surface the
core-cluster runbooks don't cover. [Production-readiness §7](production-readiness.md#7--the-companions-you-actually-use)
is the go-live gate; this is the detail behind it.

**Four have a stateful serving role** — `mycelium-tuple-space`, `mycelium-blackboard`,
`mycelium-wiki`, `mycelium-reason` — and the shared shape below is about those. The rest have a
thinner surface and are covered in [§Companions with a thinner surface](#companions-with-a-thinner-surface);
one, `mycelium-sim`, has **no production surface at all, by design**, and that is recorded rather than
left blank. The obligations every companion owes are the
[onboarding checklist](../wiki/dev/companions/onboarding-checklist.md).

**The shared shape** (true of the four stateful ones):

- **Failover is the capability ring, not consensus.** Each serving role advertises a capability
  (`.curator`; each store of a tuple space or a board `{ns}.{life}.store`, which says whether it serves); a watcher promotes when that capability *evaporates*. The ring's
  **negotiated election rule** picks the holder, reconciled continuously — there is no
  leader-election consensus and no distributed lock. Since 2026-09-24 that rule is **rendezvous**
  (`hash(ring, node)`), so two rings do not hand the same node both jobs; a fleet whose candidates
  cannot all compute it stays on the older *lowest-node-id* rule until the upgrade completes, which
  is why a half-upgraded fleet can still look concentrated
  ([diagnostics](diagnostics.md#a-coordinator-by-accretion-p10)).
  Promotion latency ≈ the capability refresh/evaporation window (`cap_refresh`): failover is
  **seconds**, not instantaneous. *Why the ring and not the (CP) distributed lock — and how the
  eventual-single election is made safe rather than merely convergent:*
  [design/coordination-approaches.md](../design/coordination-approaches.md).
- **Durability is opt-in.** Tuple-space and blackboard ship with their WAL **off** (`persist: false`);
  the wiki needs a node-independent store. A `persist: false` primary that crashes with no secondary
  **loses un-mirrored state**. Provision durability before you depend on it.
- **`shutdown()` is required.** The background loops hold `Arc<Self>`; dropping a companion without
  `shutdown()` leaks it (the wiki makes this a hard invariant, with a canary test).
- **Four Prometheus counters, and no more:** two for [the stores](metrics.md#companion-stores) of each of the tuple space and the blackboard. Observe the rest via their API
  (`status()` / `depth()` / `is_primary()` / `is_curator()` / `last_lint()`), tuple-space's `sys/tuple/…` KV
  soft-state (`GET /gateway/tuple/overview`, `tuple:read`), and `tracing` logs.

## The stores of a tuple space and a blackboard

Both keep their items the same way: one node serves, others mirror it, and every node with a store keeps a log of its own if it is configured to. This section holds for both;
what is each one's own is below.

- **Durability.** The log is off by default — set `persist: true` and a `wal_path`, **a folder of its own** for each store on each node. It is made if it
  is missing, and the folder and all in it are closed to other users (`0700`, `0600`), so keep nothing else there. The log is synced about every second,
  after `checkpoint_every` changes (default **500**) and on shutdown. No log **and** no mirror ⇒ a primary
  crash is total loss.
- **What the log does with a fault.** A crash leaves a torn end: it is cut, and the cut is logged. Damage further in is told from that by
  checksums: the file is kept aside as `damaged-…`, every whole record is read, and the node **does not serve beside a mirror that lost nothing**; it
  fills from that one. Where no whole store is left it waits, and logs the file's name: start the store that is missing, or accept the loss with
  `accept_incomplete = "<that name>"`. A full disk or a failed sync refuses changes by name, and after 30 s a mirror with room takes the
  role. One process at a time has the folder (`log.lock`); a second is refused.
- **A primary with an empty or lost log can simply be started.** It takes in what its mirrors hold before it opens. Nothing has to
  be moved or renamed.
- **The first start of a space or a board.** An empty primary that was given peers looks for a store that holds something: until one is heard, or up to
  20 s at the defaults where nobody answers (twice the settle, which is the longer of 2 × `cap_refresh` and 2 × `reconnect_backoff_secs`). Set `start_empty` for one that you know to be
  new, and take it away afterwards: with it, a node that lost its log hides what its mirrors have until the two have compared.
- **Failover.** `cap_refresh` (default **3 s**) is how often a store looks. After a primary died a mirror serves in about 13 s, on a busy machine up to some
  20 s; after `shutdown()` well under a second, as the primary asks a mirror to serve and the mirror has everything. Each store costs every node of the
  fleet about 1.4 KB/s at 3 s, idle, so a fleet with hundreds of stores takes a longer `cap_refresh`. A mirror that never saw a primary serves after
  100 s. Calls wait meanwhile: a change for ten `cap_refresh`, a `take` for its own timeout, and a `depth` not at all.
- **A node that was stalled** longer than three `cap_refresh` (a paused machine, a starved runtime) asks its mirrors before it hands anything out again. What
  the mirror had not heard of when it took over can be handed out twice.
- **When a clock is wrong** the stores still find each other: an advertisement counts while it is written again, whatever time it says.
  A client without a store takes a primary that is fresh by the clock; where there is none, one that it has seen write again, once that one answers. Its first call then takes up to one
  `cap_refresh` longer.
- **When two clocks are more than ten minutes apart** (twice [`max_clock_drift_ms`](../reference/configuration.md#max_clock_drift_ms)) a node no longer takes
  [what the one that is ahead writes](../features/gossip-kv.md). That one sees the other store and is not seen by it. So **the store that is ahead does not serve while another that could is there**:
  it hands over all it holds, with what is out with workers, and mirrors. Nobody can tell from two clocks which one is right: beside one that is an hour slow, the slow one serves.
  - **On a node with an HTTP port it cannot hand over,** with `[tls]` or without: such a node dates its calls, and one dated more than five minutes ahead is refused
    (`calls_refused_by_caller` on [`/stats`](observability.md#reading-stats): `stale`, or `unknown_signer` under `[tls]`). Then
    - beside a store that is **slow, both serve** until the clock is set. Each gives out what it holds: an item that both had may be handed out twice, and what is put into one the other does not have;
    - a store that is **fast does not serve, and is no copy** of the one that does: it holds what it had before, or nothing.

    **Set the clock, then restart that node with its store's log**: the two become one again, with the items of both, and what one of them finished is done. A store without a log
    forgets at a restart what only it held, so let its workers finish that first.
  - **When it begins:** at the latest when the clocks are about 8 minutes 45 seconds apart. It goes by what the two write into their stamps, and the slower one's may run up to five
    minutes before its clock. So **clocks that are six minutes apart are wrong too, and no store says so**: watch the clocks themselves.
  - **How long it takes,** measured at the defaults on one machine: of two that start together one serves, and is found, within 24 s, about as long as any first start of a space takes.
    Where a configured primary comes back ahead and its mirror is started again with it, the mirror serves after 6 s: the primary tells it so. Should none of these messages get
    through, it waits 100 s, as one does that has seen no primary since its start.
    Where an empty store joins one that is ahead and holds items, both serve side by side for about 3 s, and then the one that joined, with every item.
  - **A store that is ahead and alone serves, and only the nodes near its own time find it.** To a client with a right clock the space is down until that clock is set **and** the node is restarted.
  - **It is a state to end.** Set the wrong clock, and restart that node: until then its stamps stay ahead. The store that is ahead logs `ClockAhead` with the other's name and by how much
    at least, for the clocks can be up to five minutes further apart. `Status::ahead_of` says it in Rust, for both companions, and `store.clock_ahead` in the tuple space's overview
    **at that node**, since the others do not take what it writes. So ask each store's node for its overview when one is missing in another's. A board has no overview: read the log, or
    `Blackboard::status()`.
  - **A client on a node whose own clock is that far behind** finds no primary but one that is as far behind.
  - **Where the store that is ahead may not know it:** `cap_refresh` is 75 s or longer; a clock was set back without a restart of its node; the two nodes have different values of
    `max_clock_drift_ms`. Then only the stores' messages to each other are left to end a second primary, and no test shows that they do.
- **What a mirror has:** every change, whatever its size, a moment after the primary accepted it. An item that no message could carry, about 10.4 MB with its stage and key or its
  attributes, is refused wherever it is put, with the limit and HTTP 413. A name or value over 65 535 bytes is refused too (HTTP 400).

### Upgrading from 2.x

3.0 reads no log of 2.x and does not talk to a 2.x node. So a space or a board is emptied with 2.x, and begins anew with 3.0. All nodes and all clients of one
namespace change together; another namespace can wait.

1. **Stop the producers**, and let the 2.x workers go on until nothing is left. `GET /gateway/tuple/depth` and `GET /gateway/bb/depth` ask **the primary alone**, and a mirror can hold work
   that the primary does not know of. So ask for every node:
   - **A tuple space:** `GET /gateway/tuple/overview`, at each node that has a log. Every entry of `nodes`, the secondaries too, has to show `depth` 0 and `inflight` 0 at every stage.
     Each node writes its figures about every 10 s, so look twice.
   - **A board** has no such view. The primary's `depth` has to show `available` 0 and `inflight` 0, and step 3 asks the others. Facts that nobody will ack: `read` them and keep them, to
     post them again in step 7.
2. **Stop the workers, then the nodes.** Look once more before the last node goes.
3. **Look into the log of each secondary that showed work, and of each secondary of a board.** One after the other, with nothing else of that namespace running: start the 2.x node
   alone, on a copy of its log, as `Primary` and without bootstrap peers. Now its own `depth` says what it holds.
   - **The log does not say whether that work was done, and 2.x logs no warning of it.** It may never have reached the present primary, and then nobody did it. Or it was done, and the
     secondary was never told. Three clean stops in turn were enough for either, and one log held both kinds. So look each one up where its effect would be: done again it would be done twice,
     and thrown away it may be lost.
   - **To take it out:** `take` or `claim` each, and `ack` it. What was not done, keep, and put it into 3.0 in step 7. Where doing it twice does no harm, let the workers finish it here.
4. **Keep every 2.x log.** Move `wal_path` and `wal_path.lock` aside on every node, and delete them only when you miss nothing: 2.x can still read them, and 3.0 cannot. Set `wal_path`
   to a folder, or leave it: 3.0 makes the folder there. If a file is left, the node says `is a tuple-space log of Mycelium 2.x` (or `a blackboard log`), names it, and does not
   start the store.
5. **Start the 3.0 nodes**, the primary with `start_empty = true` for this one start. Without it an empty primary that was given peers waits up to 20 s for a store that holds
   something. Wait until `status()` says `Serving` on one node and `Mirror` on the others, then take `start_empty` away.
6. **Set the policy on who may serve again**, if you have one: on `tuple/{ns}.store` or `blackboard/{ns}.store`, and no longer on `{ns}.primary`.
7. **Start the 3.0 workers, then the producers**, and put the work and post the facts that you kept. They get new ids.

- **Why empty:** an effect that was committed under 2.x is not recognised by its [destination](../features/destination-commit.md), so work that crossed the upgrade would be done twice.
- **A 2.x client against a 3.0 node** gets ids it cannot read: Python fails on `int(...)`. One that sends an old number gets a 400 that names the new form.
- **Back to 2.x:** while the files are aside you can start 2.x with them. What was put with 3.0 is not in them.

## Two primaries of one namespace

**They become one by themselves**, after a partition or a slow start, without an operator. (The wiki's curators do so by their own sentinel, below.) A partition longer
than a few `cap_refresh` always makes two. Until they meet, an item or a fact can be handed out at both. No accepted item is lost, and what one of them finished stays
finished.

- **Of two results for one tuple one is dropped**, though both workers were told that theirs is accepted: the node logs
  `two contents of an item met, and one was dropped` with the item, and counts it in `results_dropped`. **Alert on it where a result is money.** A blackboard has
  no results, so nothing is dropped there.
- **To keep one node the primary**, configure it as `Primary` and the others as `Secondary`. **To move the role, stop the node that has it**: a configured primary that comes back
  beside another that serves becomes its mirror, and says so (`configured_as_mirror`).

## mycelium-tuple-space — staged pull pipelines

- **Its store** works as [every store](#the-stores-of-a-tuple-space-and-a-blackboard).
- **Un-acked work re-queues.** `worker_timeout_secs` (default **300**): an item taken but not
  `complete`d within the window is re-queued (at-least-once). Set it above
  your longest task — too low duplicates work, too high slows recovery of a dead worker's item. A worker that is late can still
  finish its item, if nobody else has.
- **Backpressure.** `high_watermark` (default **500**) — `put` signals backpressure above it
  (hysteresis clears at 0.7×).
- **Observe.** `status()` on a node with a store: `stand` (`opening`, `candidate`, `filling`, `serving`, `mirror`), whom it waits for or follows, `held`, and `lost_at`, the
  nodes that may have lost their last changes. `is_primary()` / `is_secondary()`, `depth()` (does not wait — safe as a probe). Per node
  `sys/tuple/{node}/{ns}/…` KV keys (role, wal_bytes, `stand`, `held`, `waiting_for`, `lost_at`, `results_dropped`, per-stage depth/waiters/inflight/…),
  exposed over HTTP at `GET /gateway/tuple/overview` (`tuple:read`), and two [counters](metrics.md#companion-stores).
  **Alert on** `lost_at` above 0, on `results_dropped`, and on a space where no node says `serving` for a minute.
- **Teardown.** `shutdown()` hands the role over, withdraws the advertisement and syncs the log before it returns. Call it: a dropped space
  is a crash for everybody else.

## mycelium-blackboard — shared fact pool

- **Its store** works as [every store](#the-stores-of-a-tuple-space-and-a-blackboard).
- **No TTL, no eviction.** A posted fact lives until it is **acked**. An un-drained board grows **unbounded** unless `high_watermark` is set; size it against
  consumer throughput and alert on `depth().available`. `claim_timeout_secs` (default **300**) re-queues an *in-flight* claim whose
  claimer missed the deadline — that is **not** eviction. A claimer that is late can still ack its fact, if nobody else has.
- **A claim goes with the role** when the primary is stopped: its claimer acks at the new one. When the primary dies who had claimed what is lost, and the facts can be claimed again.
- **A `read` has to fit one answer**, about 10 MB, when it is asked from another node. A larger one is refused (HTTP 413): narrow the predicate.
- **Observe.** `status()` as for the tuple space. `is_primary()` / `is_secondary()`, `depth()` → `{available, inflight}`, also
  `GET /gateway/bb/depth`; `stats()` at the node that serves. There is no overview route: ask each node with a store. Two
  [counters](metrics.md#companion-stores).
- **Teardown.** `shutdown()` hands the role over, withdraws the advertisement and syncs the log before it returns. Call it: a dropped board is a crash for everybody
  else.

## mycelium-wiki — durable curated canon

The wiki has a genuinely different operational model: a **node-independent store** and an elected
**curator**. (Feature `control-plane`; the data plane is Mycelium-agnostic.)

- **The store is the record of record — and it is NOT gossiped KV.** The corpus lives in a pluggable
  external store (`WikiStore`; `FsStore` = a shared filesystem mount, `GitStore` = a git checkout; no object-store
  implementation ships, though the trait admits one). Only the
  *evaporating proposal queue* is in KV. **This is the load-bearing operational fact:** failover
  transfers *nothing* — a promoted curator resumes against the **same** store. If the store is on
  node-local disk and that node dies, the curated corpus is **gone**. Provision a genuinely
  node-independent store before production. (FsStore writes are atomic per object, manifest-committed
  last for torn-read safety; dropped sections become orphans and there is **no GC yet** — orphan
  growth is unbounded, so schedule a periodic prune.)
- **Curator election / failover.** Each `Auto` node advertises `{group}.candidate`; the **lowest
  rule** picks it and it advertises `{group}.curator`. A reader promotes after two consecutive
  empty `curator` resolves one `cap_refresh` apart (split-brain guard). A `sentinel` task applies
  **the same rule** *continuously*, so a superseded curator `resign`s — the same rule, because a
  sentinel ordering curators differently from the election would leave two that never converge. Promotion latency ≈ the capability
  evaporation window.
- **Who is the curator?** `is_curator()` locally; cluster-wide, resolve the `{group}.curator`
  capability on any node. `request_store_access` returns `NoCurator` when none is elected — a usable
  liveness probe. No metric or endpoint names the curator.
- **Config.** `role` (`Auto` / `Curator` / `Reader`), `cap_refresh` (**2 s** — advertisement + failover
  granularity), `drain_interval` (**200 ms** — proposal drain), `lint_interval` (**30 s** — group-health
  lint, runs only when the corpus changed). Access-broker membership: `Open` (default) or
  `Allowlist(node-ids)`.
- **Observe.** `is_curator()`, `last_lint()` / `lint_pass_count()` (the group-health report), lint
  `warn!` logs. No metrics series.
- **Optional git mirror (feature `git-mirror`).** A `GitMirror` change sink on the `CuratorBrain`
  renders each applied drain round into a git worktree — one commit per round with proposal
  provenance — and optionally pushes to a remote you own. Operational facts:
  - **It is a projection, never the record.** Best-effort by contract: a mirror failure (dir gone,
    `git` absent, push refused) is a `warn!` and can neither fail nor delay an apply. Losing the
    mirror loses nothing — `rebuild()` regenerates it wholesale from the store. Do **not** point
    pipelines at the mirror for anything that must be current-to-the-write; read the store.
  - **Runs on the curator node only** — that is the only place git tooling and push credentials need
    to exist (deploy key / token custody is yours; scope it to the one mirror repo, read-write).
  - **Egress is fail-closed.** A non-local `remote` is checked against the configured `EgressPolicy`
    at construction *and* before every push; a denied or unparseable host refuses. Local-path
    remotes are exempt (they leave no machine). Add the git host to `allow_hosts` deliberately —
    the mirror carries the whole corpus off-box.
  - **The divergence tripwire.** After each push the mirror compares `ls-remote` with its local
    head; a mismatch increments `push_divergences()` and logs `warn!`. A non-zero count means the
    remote moved outside the mirror's own pushes — someone force-pushed or wrote to the mirror repo
    directly. Treat the remote as read-only for humans; investigate, then `rebuild()` + push to
    restore the true projection. The mirror never force-fixes on its own (detection, not prevention).
  - **Erasure interplay:** the mirror's git history retains erased content until you delete the
    mirror repo (local + remote) and `rebuild()` — see the erasure runbook
    ([data-erasure](data-erasure.md)). Only deploy the mirror for corpora where permanent history is
    acceptable, or fold the mirror step into your erasure procedure. The record-side step is
    `Wiki::erase_page(page, label)` on the curator node (curator-local by design — no mesh RPC, no
    gateway route): it removes the page from the system of record (`WikiStore::remove_page`),
    after which you run the mirror step above.
  - Config: `GitMirrorConfig::default()`, then assign `dir`, `branch`, `remote`, `egress`, `author_name`,
    `author_email`; zero new
    dependencies (shells to the `git` CLI — install git on the curator node). Design + the rejected
    git-as-datastore alternative: [`docs/design/wiki-git-store.md`](../design/wiki-git-store.md).
- **Git-as-truth deployments (`GitStore`, feature `git-store`) — envelope-gated.** Only for corpora
  meeting the E1–E4 envelope (public record · single curator per scope · an operator-owned,
  force-push-locked remote · git-native readers — the council-wiki shape;
  [`wiki-git-store.md`](../design/wiki-git-store.md)). Operational facts:
  - **Topology: one clone per curator node**, `GitStoreConfig::for_group(dir, group)` per group,
    `remote` = your locked shared repo. Co-locating many groups over one checkout re-introduces a
    shared-ref write ceiling (documented in the module docs) — prefer clone-per-group.
  - **Failover = pull-on-promote / push-per-round**: a promoted curator adopts the remote head
    before serving, and **refuses the curatorship if it cannot refresh** (a stale curator is the
    data-loss path — watch for the `refusing the curatorship` error log). Durability window: a dead
    curator's **un-pushed tail (≤ one round) is discarded on failover** and re-lands via
    resubmission — size your push cadence expectations to that, and keep the remote
    **force-push-locked** (the post-push `push_divergences()` tripwire warns if it moved outside
    the store's own pushes; investigate, never auto-fix).
  - **The write gate** (`validate_cmd`): your validator command runs once per batch with the
    candidate file list; nonzero exit refuses the **whole batch** (nothing commits — no partial
    meetings). Wrap warnings-only exits to 0 if your validator distinguishes them.
  - **Authority at execution** (feature `execution-authority`, optional). Set
    `GitStoreConfig::authority` to an `ExecutionGateAuthority` built from the curator's mandate (it
    must enumerate `wiki.write`), and feed it the authority's signed revocation checkpoints with
    `offer_checkpoint`. Every commit and push attempt is then re-checked: an expired, revoked, or
    out-of-touch curator writes and publishes nothing, and its proposals stay queued. **Fails
    closed:** until the first checkpoint arrives, and whenever the newest is older than *F* − 2*s* by the node's clock (at most *F* in real time),
    nothing is written. Watch for `apply refused, no present authority` in the curator's log.
    Design: [`authority-at-execution.md`](../design/authority-at-execution.md) §7. The filesystem store takes the
    same authority: `FsStore::open(root, group)?.with_authority(Arc::new(authority))` (closure plan C6).
  - **At the remote** (closure plan C9): install `mycelium-wiki/hooks/pre-receive-mandate-window` as the shared
    repo's `hooks/pre-receive`, set `git config mycelium.mandateRef refs/mycelium/mandate/<scope>`, and record the
    appointment as `appointment.json` (`{"term": …, "valid_until_ms": …}`) in the commit the mandate ref points at.
    Pushes after expiry are then refused by the remote's clock. Locally, watch `GitStore::late_writes()`.
  - **Bulk ingest**: workers stage a batch (one **meeting** per batch — the sizing contract) in
    your `BatchSource` (S3), then submit the *reference* via `Wiki::submit_batch`, the
    `wiki.{group}.ingest` RPC, or **`POST /gateway/wiki/ingest`** (+ `ingest` on the py/ts SDKs) —
    the payload never rides the mesh. Resubmission after a partial failure is a no-op re-apply.
  - **Removal is redaction, not erasure.** `Wiki::erase_page` on a git-as-truth store commits a
    deletion at tip — the page stops being served, but **git history retains it by design** (the
    public record is the point). If a corpus can receive erasure obligations, it fails the envelope
    and belongs on an erasable store with the mirror ([data-erasure](data-erasure.md)).
  - Deployment architecture + the measured ten-council numbers:
    [`transparency-council-substrate.md`](../design/transparency-council-substrate.md) ·
    [`council-substrate-hardening.md`](../plans/council-substrate-hardening.md).
- **Teardown — required.** `shutdown()` is **mandatory** to reclaim a `Wiki`: the background loops hold
  strong `Arc<Self>` references, so without it the wiki is a reference cycle that outlives its caller
  (a real leak for any process that creates and discards wikis). Idempotent; it aborts the loops,
  awaits cancellation so the `Arc`s drop, then retracts the advertisements.

## mycelium-reason — routed inference, the OpenAI façade, fleet traces

The Tier-3 reasoning companion (`mycelium-reason`, its own version line — 0.7.0 since 2026-10-07: 0.6.0 the PAIR imports, 0.6.1 the atomic
rank-and-reserve, 0.6.2 the OpenAI façade no longer fabricating a token split, 0.7.0 the blob route's
404 / 503 / 502 reasons).
Nothing to persist: routing state is capability pheromone + **node-local** in-flight reservations
(never gossiped); traces ride the KV log (`log/reason/{run}`); payload blobs live in the blob tier
(`BLOB_DIR`, content-addressed, fetched peer-to-peer on demand).

- **Run.** A serving node is one of the examples (`mycelium-reason/examples/README.md`):
  `reason_node` (blob tier + gateway routes the LangGraph checkpointer needs), `ollama_serve`
  (serve a local Ollama model, `--features llm,gateway,ollama`; env `OLLAMA_URL`, `MODEL`), or
  `openai_serve` (Mycelium **over** any OpenAI-compatible engine — PAIR, vLLM, LM Studio — the
  `llm-meta` ad declared by env, `--features llm,gateway`). Common env: `BIND_PORT`, `HTTP_PORT`,
  optional `BOOTSTRAP`, optional `GOSSIP_GATEWAY_AUTH_TOKEN`.
- **Checkpointer reads (`langgraph-checkpoint-mycelium` ≥ 0.2.0).** A client raising
  `IncompleteCheckpoint` means an index row arrived before its blobs were fetchable — transient while
  blobs propagate when `e.retriable` is true. If it persists: `GET /gateway/capability/resolve?ns=reason&name=blob-cache` must list a
  live holder, and `GET /gateway/reason/blob/{id}` (scope `llm:read`) for a full 64-hex id from the exception's `e.missing` says why (its message prints
  only the first 12 characters, which the route refuses **400** `bad_id`)
  (`mycelium-reason` 0.7.0): **404 `not_found`** — no holder has it yet; **503 `unavailable`** — a holder
  could not be reached, or its RPC layer refused for now (0.7.1, #564); **403 `refused`** — every holder that could be
  asked refused for good (a removed member, a denied action, a bad envelope; 0.7.1); **502 `corrupt`** — every copy currently on offer (this node's, and each provider still
  advertising `reason/blob-cache`) fails its content address
  (a copy damaged on a holder's disk, or bytes a provider forged) and no provider merely lacks it or is
  unreachable; the node logs each bad copy (`mesh blob failed content verification — trying next provider`,
  `blob failed content verification on read — damaged at rest`, `blob present but unreadable — damaged at
  rest`). The client's `IncompleteCheckpoint.reasons`
  carries the same word per blob — read from the route's body, so a proxy's own 502 page is `unavailable` —
  plus `unauthorized` for a 401/403 and `unsupported` for a bare 404 (that node serves no blob route), and
  `retriable` is false for `corrupt`, `unauthorized`, `refused` and `unsupported`: a damaged or forged blob, a refused
  read, or a node without the reason companion — each needs a person, not a retry. The client
  tells the two 403s apart (checkpointer 0.3.1): `unauthorized` is the gateway refusing the token (no
  `llm:read`) — and **through 0.3.1 the checkpointer presents no bearer at all** (its clients carry no
  `Authorization` header), so a gateway with any token model answers its every call 401: it works only against
  an open gateway; `refused` is the route's own — every holder refused for good — so fix the holder's membership or
  authority, not the token (a 0.3.0 client reports both as `unauthorized`; `GET /gateway/reason/blob/{id}`
  shows which). `refused` needs a substrate ≥ 2.28.0; against
  an older one every holder refusal reads as 503 `unavailable`. **Which providers a miss asked** — and what each
  answered (`miss`, `refused(reason)`, `unreachable`) — is a `debug` line, `blob fetch missed`: raise
  `mycelium_reason` to `debug` in the node's log filter to see it (the `reason_node` example reads
  `RUST_LOG=warn,mycelium_reason=debug`).
  **Upgrade order:** the checkpointer to 0.3.0 before the reason nodes to 0.7.0 (a 0.2.x checkpointer reads a
  503 or 502 as an unrelated HTTP error). A damaged copy on disk is repaired by putting the right bytes again —
  the next successful mesh fetch on that node does it.
- **Bounded (0.9.0, post-360 row H).** The blob store holds at most its quota — **1 GiB** from `FsBlobStore::open`,
  or `open_with_quota(dir, bytes)` (`reason_node` reads `BLOB_QUOTA_BYTES`; `u64::MAX` is no bound) — counted from
  the files at open; `PUT blob` answers **507 `quota_exceeded`** past it (a blob already held is 200; 413 `too_large`
  stays the 8 MiB per-blob ceiling) and the mesh write-back of a fetched blob that no longer fits is logged. Nothing
  evicts: the files are named by content address, so what to drop is yours. A **`run_id`** is one bounded segment
  (≤ 128 bytes, ASCII letters, digits, `- _ . : @ +`): `GET trace/{run_id}` and `POST route` answer **400
  `bad_run_id`**, the façade `400 invalid_request_error`/`bad_run_id` — a run id with `/` used to write into another
  run's trace, which `anchor` then sealed. Run ids are validated, **runs are not owned**: any caller holding
  `llm:invoke` can record into any valid run id, so a trace is a record of what was written under a name, not of who
  owns it. The quota is accounted **per digest** (racing puts of one blob count it once), each file at least one 4 KiB
  block (`BLOB_FILE_MIN_COST`, so the quota bounds files and memory, not just bytes); a file added or deleted by
  hand is credited at the next open; `.tmp-*` files are removed at open as abandoned — one store per directory.
- **What is exposed** (all under `/gateway/reason/`, all behind the gateway bearer since 2026-09-04):
  `POST route` and the **OpenAI-compatible façade** `POST v1/chat/completions` + `GET v1/models`
  (scope `llm:invoke` / `llm:read`) — point any OpenAI client at `http://node:HTTP_PORT/gateway/reason/v1`;
  its `model` field becomes an `llm/{model}` route across the fleet and its API key is the gateway
  bearer. `GET trace/{run_id}` and `GET blob/{id}` (`llm:read`), `PUT blob` (`llm:write`). A
  scoped-token deployment grants these by name — `llm:invoke`, `llm:read`, `llm:write`
  (`required_scope`, `src/agent/http/authz.rs`). A family wildcard such as `llm:*` is **refused at start**:
  `validate()` accepts only exact scopes or the single `"*"`, because a family wildcard matched
  nothing at the gateway and admitted no one — [rbac.md](rbac.md) §2.
- **Routing you can observe.** Each node ranks providers by advertised load (the pheromone) plus its
  own reservations (`RouterConfig::reservation_weight`, default 0.1), drops opaque nodes, and fails over
  down the candidate list; there is no proxy process to run or scale. Metrics family
  `mycelium_reason_route_*` — [metrics.md](metrics.md#reason-routing).
- **The Ollama collector** (`ollama` feature): `OllamaProbe` fills the `llm_meta` vocabulary
  (`engine`, `warm`, `vram_used_mb`, `family`, `ctx_window`, …) and `spawn_meta_refresher(interval)`
  re-advertises only on change — the ad is the daemon's view, so a stale daemon shows as a stale ad.
- **Position.** PAIR-class GPU planes place the GPU work; Mycelium is the agent plane — stackable,
  not competing (`docs/plans/mycelium-reason.md`, 2026-09-04 addendum; Dev chapter
  [15 · Reasoning and LangGraph](../guide/15-reasoning-and-langgraph.md)).

## Companions with a thinner surface

Seven more companions ship. None has a stateful serving role, so none needs the failover and WAL
material above — but *"no failover story"* is a fact an operator should read rather than infer from
an absent section.

### mycelium-agentfacts — the public discovery document

- **What it serves.** Two routes deliberately **outside** the `/gateway` scope wall:
  `/.well-known/agent-facts.json` (this node's own signed facts) and
  `/.well-known/agent-facts/domain.json` (the gossiped multi-author board). Public and
  cryptographically verified is the point; token-gating them would defeat it.
- **It runs dark until mounted.** Nothing is published until you mount the router **before**
  `start()`. There is no "accidentally exposed" state.
- **Needs a `tls` identity.** The facts are self-certified, so the signing key *is* the node's Ed25519
  identity. Without one the route answers **`503`** — the node is up but has nothing to self-certify.
  A 503 here is a configuration answer, not a fault.
- **Observe.** Fetch the routes. Two counters: `mycelium_agentfacts_records_refused_total{record,reason}`, records that did not
  verify (it should stay flat; `another_node`, `another_field` and `another_fleet` are genuine fields out of their place), and `mycelium_agentfacts_unsafe_number_total{outcome}`, numbers of 2^53 or more, and values
  nested too deeply to be read back, met while signing.
- **Outside readers** check a signature with what the routes serve, by
  [these steps](../reference/signatures.md#checking-agentfacts-from-outside-the-fleet). One that must know whose facts it reads needs
  **each node's public key** from you, with the node's id, by a way it trusts: a copy that names your node and your fleet's id, signed by somebody
  else's key, verifies too. Tell those readers when a node changes its key, and at once when one is stolen: they do not see your
  revocations. The fleet id (`mycelium tls show`) is no proof.
- **The federation runbook** is [federation.md](federation.md); this crate is only the *public
  discovery* half of chapter 17.

### mycelium-commitment — the contract net

- **State lives in the medium.** A `cn/` KV head per requirement plus append-only log streams for
  offers, reports and assessments. No local store, no WAL, nothing to fail over.
- **The award is receipt-bearing.** Written with `set_with_receipt` under a stable operation
  identity, so its durability is whatever the receipt says and a retry is recognisable. One award per
  requirement; a second is refused and the first is never overwritten.
- **The declarer closes; then it awards (post-360 row H).** No stamp an offerer writes decides lateness — not
  `offered_at_ms`, not the HLC in its log key (both are offerer-written). At or after `deadline_ms` on its own clock
  the declarer calls `close(&announcement, key, now_ms)`, appending to `cn/{requirement}/closes` a record of every offer
  its node holds, bound to the announcement; an award counts only those and is refused `NotClosed` before a close.
  **Sign the close, keep the `Close` it returns,** and award with `plan_award_verified`: the checked path takes the
  earliest close (by its signed `closed_at_ms`) your key signed, so a forged close cannot pre-empt yours. If yours is
  overwritten, calling `close` again on the same handle re-appends **the same close** (it never re-decides); after a
  restart, pass the close you kept to `reassert_close`. A declarer that restarts without its close and is overwritten
  everywhere re-decides — keep it. A close too large for one KV
  write is refused `CloseTooLarge` (compact the offer stream or narrow the market). The residual is the declarer's: a
  signed close shows which offers it counted, not when it closed — `closed_at_ms` is the declarer's own claim.
- **Signing needs a `[tls]` node.** Announcements, offers, closes, awards, reports and assessments are signed for one fleet, which the node reads from its
  CA certificate; a key given on a node without one is refused, `NoFleet`, and nothing is written. The times inside,
  `announced_at_ms`, `offered_at_ms`, `deadline_ms` and `closed_at_ms`, are their authors' claims: the signature proves who wrote them, not that
  they are right. A record that does not verify is left out, and with `metrics` counted in
  `mycelium_signatures_refused_total{domain="commitment/…"}`.
- **Keep three records over a restart: the `Announcement`, the `Close` and the `Award`.** Every offer, close, award, report and assessment answers one
  announcement, by the digest of its terms, criteria, deadline and time. A declarer that restarts and announces with a new deadline has
  made another announcement, and its offers must be made again. Put the kept one back with `announce_again`, which writes nothing if it still
  stands, or announce the very same words. After an award, a new deadline is a second job. Put the close back with `reassert_close` and the award with `award_again`.
- **On the plain path a restarted declarer that did not keep its award can give the work twice.** A member writes over
  `cn/{requirement}/award` and deletes the winner's offer; the offers left name another. A declarer that holds its award refuses to
  choose again; hold it in one `ContractNet`, cloned where you need more. Where work must not be done twice, use `commit_award_linearizable_verified`, whose slot is decided once.
- **A name is used once, and has no `/`.** Announcing other terms after an award gives a second job. A record in the consensus slot that
  the declarer did not sign spends the name: `UnprovenAwardHolds`, or `AwardNotWritten` on the plain path.
- **When a declarer changes its key**, give the replaced key beside the new one in the directory, and what it signed still counts. If the
  key was stolen, or may have leaked, leave it out; the declarer signs its announcement, close and award again (`signed`) and puts them
  back. It does not announce them anew. A replaced key keeps its full power, for new records too, until you take it out.
- **`HeadDiffers` means somebody else's text stands at `cn/{requirement}`**, or none does. Any member can write that key. The declarer
  runs `announce_again` with what it kept; nothing signed is lost, and this hides no award. An award that is gone is another matter:
  its own key was written over, and `award_again` puts it back. If either returns, look for the writer.
- **A linearizable award is decided once for a name.** After a changed announcement the slot still holds the earlier award
  (`AwardAnswersAnotherAnnouncement`): announce under a new name.
- **Read with the check you need.** Offers, reports and assessments are read only for their own requirement.
  `award_of` reports only a record naming its requirement and operation; `award_of_verified(&announcement, declarer,
  resolve)` only one the declarer *you* name signed; `plan_award_verified` / `commit_award_linearizable_verified` are
  the checked path. On the unverified path any member that can write `cn/{requirement}/award` can block an award.
  The checked path can still be steered by deletion: a close names offers by log position and hash, and the award re-reads them from the stream — so a member who deletes or rewrites another participant's named offer removes it from the candidates, and the award does not show it (the close and `close_sha256` are untouched). **Follow-up, not built:** carry each named offer's signed bytes inside the close and award from that copy.
- **An unknown award is not "no award".** A linearizable round that reached no commit answers
  `AwardUnknown`; retry, and it resolves as `AlreadyAwarded` or a fresh commit.
- **Retention is yours.** The log streams grow with traffic and the crate never prunes them. The
  verb is `KvHandle::compact_log(stream, before_hlc)` (`agent.kv().compact_log(…)`): it tombstones
  every entry in `stream` with HLC below `before_hlc`, and the tombstones gossip like any delete. A
  requirement's streams are `cn/{requirement}/offers`, `cn/{requirement}/reports` and
  `cn/{requirement}/assessments`; `offers(requirement)` returns each offer with its HLC. Compact a
  requirement's offers only **after its award is settled** (`award_of` returns it) — the award is
  planned from those offers. There is no HTTP door for it: since 2.27.0 `POST /gateway/overlay/log/{append,compact}`
  refuse a stream under `cn/` **403** `protected_stream` (the commitment net owns those streams), so
  compaction runs in the embedding process through `agent.kv().compact_log(…)`. The read routes refuse it the
  same way (`GET /gateway/overlay/log/{scan,subscribe,group/subscribe}`,
  [deprecations.md §101](../guide/deprecations.md)): a commitment's offers, closes, reports and assessments are
  read in process, through this crate. So is its **award**: the consensus slot `cn/{requirement}/award` is not
  read through `GET /consensus/{slot}` nor proposed through `POST /gateway/consensus/cross_group_propose` — both
  answer **403** `protected_slot` ([deprecations.md §102](../guide/deprecations.md)); read it with `award_of` /
  `award_of_verified`.
- **Observe.** The KV heads and streams directly. No metrics.

### mycelium-effects — the transactional destination

- **It owns one SQLite file** and one table, `effects_dedup`, keyed by the caller's operation
  identity. Back it up like any database of record: it is the only thing that can say whether an
  effect happened.
- **The durability that matters is SQLite's.** The dedup row and the business change commit in **one
  transaction**; a failure rolls both back, which is what makes a later retry `Fresh` rather than a
  false `Replayed`. Do not add a dedup write outside that transaction.
- **A deadline overrun does not cancel the apply.** `apply_within` returns `DeliveryUnknown` and the
  work may still land. The resolution is a retry under the same identity, never a second identity.
- **A composed refusal leaves nothing here.** `apply_composed` refuses with
  `EffectRefusal::Unauthorised { leg, reason }` before the transaction: no row, no dedup entry, and
  the crate counts nothing. The durable trace is the one the **provider** writes — an
  `AeEvidence::for_destination_refusal(&envelope, leg, reason)` record in its evidence journal
  (enforcement point `destination`, verdict deny, `checked = ["composition:{leg}"]`;
  `src/agent/action_evaluator.rs`, written by `examples/composed_commit.rs`). So watch the journal
  exporter ([audit.md §10](audit.md#10-evidence-export--what-a-gap-looks-like-to-the-consumer)) for
  destination-point refusals. A provider that does not write that record leaves no trace at all.
- **Observe.** `committed_count()`, and since v2.22.0 `Counting<D>` — wrap the destination and read
  `counts()`: commits, and refusals by kind and by composition leg (`RefusalSnapshot`); with the
  crate's `metrics` feature the same wrapper emits `mycelium_effects_refusals_total{kind, leg}`. A
  rising `unauthorised_attribution` is effects presented under someone else's mandate; a rising
  `conflict` is a retry that changed its content.
- **Beyond the fleet (adopter-surface X5; in the substrate since X9, `mycelium::effects`, re-exported here).**
  `Reconciler` owns a **ledger of its own — a node-local journal**, append-only, fsynced, folded at open, one
  owner at a time (a SQLite file until X9): the prepared record — operation, dedup scope, declared class, content hash, probe
  budget, its hash — before the destination is reached (`prepared`), then the state (`unknown`, `not_done`,
  `committed`, `failed`, `unresolved`, `compensated`), probes and retries. A found record binds what may be
  presented under its operation (content, class, scope), and a record found `prepared` is unknown, never re-sent. Back it up with the dedup file: an `unresolved`
  row is an escalation a human owes an answer, and the ledger is where it is. The egress allow-list it is opened
  with gates the effect **and every probe**; a probe to an unlisted host never leaves. With an evidence journal
  attached (`with_evidence`, the `envelope` feature — a `gateway` + `tls` substrate) every settled outcome, probe and compensation is an execution
  record at enforcement point `destination`, the compensation's `parent` the compensated record's hash — so the
  journal exporter sees them, and `mycelium explain --closure <hash>` shows an effect with its compensation.
- **See it:** `cargo run -p mycelium-effects --example destination_commit`, and
  `--example counting_destination` for the counter.

### mycelium-guardrails — the structural gate

- **Tier-C needs `compliance`.** The invoke gate seals every blocked call into this node's signed,
  hash-chained audit trail, so its operational story is the audit runbook's: see
  [audit.md §8](audit.md).
- **Per-node, by design.** Absence of a denial in one provider's chain is not proof of absence
  elsewhere. Only *guarded* capabilities that reach the gate seal denials.
- **Observe.** `mycelium_guardrails_*` ([metrics.md](metrics.md)).

### mycelium-wasm-host — artifact install

- **Installs are node-local and eligibility-gated.** A node skips an artifact it cannot host; the skip
  is counted with its reason rather than logged and lost.
- **Observe.** `mycelium_artifact_*` ([metrics.md](metrics.md)) — watch
  `installs_started` ≫ `completed + failed` for installs wedged mid-flight, and
  `ineligible_skips_total{reason}` for a fleet asking a node to host what it cannot.
- **The runbook** is [artifacts.md](artifacts.md).

### strands-session-mycelium — a Strands session in the fleet's KV

- **What it is.** A Python package, not a node component. Strands agents use it as their `session_manager`, and it
  writes through a node's gateway with the Python SDK (`kv:read` and `kv:write` under scoped tokens). There is no
  route to mount and nothing to start.
- **What it stores.** One row per session, agent, message and swarm or graph, under `strands/` (the prefix is
  settable). KV rows reach every node, so it is sized for conversations, not bulk payloads: one row is at most
  about 1.5 MiB (the gateway's 2 MiB request limit, the row base64-encoded), and a larger message is refused by
  name before it is sent, holding later messages back until it is dealt with.
- **What a save promises.** Local application on the gateway node and that node's disk state, not replication. A
  session is readable on another node once it has gossiped there; a read that sees part of it raises
  `IncompleteSession` (retry) rather than the rows that are there; a node behind as a whole is the next point.
- **Claims need a voting fleet.** By default the store claims every agent, swarm or graph record and every message
  index by a consensus write before writing it, so nothing is written over what the writing node has not seen: a
  node that is behind raises `IncompleteSession` or `StaleWriter` instead. That needs `consensus:read`/`consensus:write`
  and **a quorum for every write** — while a majority is unreachable, writes fail and are held. The fleet's nodes
  must vote: embedders start `start_consensus_listener`; the `mycelium` binary does since 2.35.0 (before it, a
  fleet of binaries timed out on every consensus write). Give the voters `[persistence]`: one without it forgets
  its promises on restart, and a quorum counting it can decide a claim twice.
- **Moving a session between nodes.** Resume where its rows have arrived: before then the new node raises (it does
  not start the agent afresh). With `claims=False` there is no such guard — wait for the agent's count row on the new
  node to reach the old node's count, and keep one writer per agent id.
- **Observe.** The gateway's KV routes and the receipts the package hands back. No metrics of its own.
- **The reference** is [its README](../../strands-session-mycelium/README.md).

### mycelium-sim — no production surface, deliberately

**There is nothing to operate.** The replay harness routes through a seam that is **off in every
shipped build**: without the `sim` feature the seam's body is the call it replaced, with no
indirection and no kernel. A production node does not link it.

What an operator *may* do is **capture a bundle** from a build that has the feature on — a deliberate
act with a cost, not a flag left set. The redaction rules and the witness check are in
[diagnostics.md §Capturing a replay bundle](diagnostics.md).

## See also

- [production-readiness §7](production-readiness.md#7--the-companions-you-actually-use) — the go-live checklist.
- Design & rationale (maintainer-facing): [`dev/companions/`](../wiki/dev/companions/companions.md) —
  [wiki curator/failover](../wiki/dev/companions/wiki.md#curator-election--failover-the-recallable-role-not-the-coordinator-trap),
  [tuple-space](../wiki/dev/companions/tuple-space.md), [blackboard](../wiki/dev/companions/blackboard.md).
- Developer "which one / how to build on it": [building-on-mycelium](../guide/building-on-mycelium.md), [FAQ](../guide/faq.md).

## Knowledge layer — what an operator owns

The knowledge layer is library-embedded (no route, no SDK verb), but three things in it are the
operator's, not the integrator's:

- **The trusted external issuers.** `TrustedExternalIssuers::trust(issuer, key)` is configuration: which
  operators, partners and catalogue owners may sign records your readers accept. A `node:` name is
  refused there by construction. To change a key, `untrust` the name and `trust` the new key; its records count again once the issuer has
  [signed them again](../guide/23-knowledge.md#after-a-key-is-stolen). While both keys are trusted, both count.
- **Cohort declarations.** A `CohortDeclaration` is signed by *you* (`operator`, `seq` monotonic,
  `valid_from_ms`/`valid_until_ms`), for one fleet's id (`mycelium tls show`): sign once for each fleet. A provider that budgets by cohort admits your fleet under the
  declared cap and strangers under the `undeclared` pool; `cohort_budget_refusals()` is the counter to
  chart.
- **The durable stores.** `DurableKnowledgeStore` and `DurableHeadCheckpoints` are node-local files
  (the paths you passed to `open`), never gossiped; they go in the backup set beside `auto_cert_dir`
  ([deployment.md § Backup & restore](deployment.md#backup--restore)).
- **A rotated node key.** Records dated up to the rotation still count. The node's stream heads are refused until its application sends them
  again ([when](../guide/23-knowledge.md#after-a-rotation-and-after-a-start)): plan rotations with its developer.
- **A stolen node key.** Once you [call it stolen](cert-rotation.md), that node's knowledge records and heads stop counting, whatever
  their dates, until the node [signs them again](../guide/23-knowledge.md#after-a-key-is-stolen), its withdrawals first. Tell its developer.
- **`knowledge/own-heads.journal`** under the node's `base_path` belongs in the backup set. After its loss, or an older copy put back, the developer
  takes each stream's last head from the application's own records, never from the shared store.

**What it rests on:** the member signing path's keys are the ones the fleet CA certified for that member
([cert-rotation.md § Authenticated identity](cert-rotation.md#authenticated-identity--whose-key-a-node-trusts)). Dev chapter: [guide 23](../guide/23-knowledge.md).

