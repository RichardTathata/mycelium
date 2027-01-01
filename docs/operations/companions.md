# Operating the companions

> Audience: **DevOps**. The developer "which companion do I want / how do I build on one" story is
> [building-on-mycelium §5](../guide/building-on-mycelium.md#5-start-from-a-template-not-a-blank-file)
> and the [FAQ](../guide/faq.md). This runbook is about *running one in production*.

Every companion builds only on Mycelium's public API, but each has an operational surface the
core-cluster runbooks don't cover. [The checklist before go-live](../operate/before-go-live.md)
is the go-live gate; this is the detail behind it.

**Four have a stateful serving role** — `mycelium-tuple-space`, `mycelium-blackboard`,
`mycelium-wiki`, `mycelium-reason` — and the shared shape below is about those. The rest have a
thinner surface and are covered in [§Companions with a thinner surface](#companions-with-a-thinner-surface);
one, `mycelium-sim`, has **no production surface at all, by design**, and that is recorded rather than
left blank. The obligations every companion owes are the
[onboarding checklist](../wiki/dev/companions/onboarding-checklist.md).

**The shared shape** (true of the four stateful ones):

- **Failover is the capability ring, not consensus.** Each serving role advertises a capability
  (`{ns}.primary` / `.curator`); a watcher promotes when that capability *evaporates*. The ring's
  **negotiated election rule** picks the holder, reconciled continuously — there is no
  leader-election consensus and no distributed lock. Since 2026-09-24 that rule is **rendezvous**
  (`hash(ring, node)`), so two rings do not hand the same node both jobs; a fleet whose candidates
  cannot all compute it stays on the older *lowest-node-id* rule until the upgrade completes, which
  is why a half-upgraded fleet can still look concentrated
  ([diagnosing](../operate/diagnosing.md#one-node-does-everything)).
  Promotion latency ≈ the capability refresh/evaporation window (`cap_refresh`): failover is
  **seconds**, not instantaneous. *Why the ring and not the (CP) distributed lock — and how the
  eventual-single election is made safe rather than merely convergent:*
  [design/coordination-approaches.md](../design/coordination-approaches.md).
- **Durability is opt-in.** Tuple-space and blackboard ship with their WAL **off** (`persist: false`);
  the wiki needs a node-independent store. A `persist: false` primary that crashes with no secondary
  **loses un-mirrored state**. Provision durability before you depend on it.
- **`shutdown()` is required.** The background loops hold `Arc<Self>`; dropping a companion without
  `shutdown()` leaks it (the wiki makes this a hard invariant, with a canary test).
- **Four Prometheus counters, and no more:** the tuple space's and the blackboard's
  [sync counters](metrics.md#companion-syncs). Observe the rest via their API
  (`depth()` / `is_primary()` / `is_curator()` / `last_lint()`), tuple-space's `sys/tuple/…` KV
  soft-state (`GET /gateway/tuple/overview`, `tuple:read`), and `tracing` logs.

### What a mirror's sync can carry

A mirror copies its primary when it joins, in answers of at most half a frame (5 MiB of the 10 MiB one frame carries) or
one whole item, and is then sent each write as it is made. How many items there are is not bounded. A tuple space without
a log is scanned whole for every 200 items sent, so the time that takes grows with the square of their number.

- **What a tuple space's mirror does not have: an item put with a payload over `mirror_payload_limit`** (1 MiB) after the
  mirror joined. It gets such an item only from the primary's log at a promotion, if that node still answers. Raise the
  limit on the primary where larger items must survive it. An item completed into a larger one is replicated, whatever
  its size, and the blackboard replicates every fact.
- **One item has a limit:** a frame less 64 KiB (10 420 224 bytes), for the payload with its encoding: a few tens of
  bytes, and the stage and key, or the attributes, which can pass it by themselves. The tuple space's error gives the
  largest payload; the blackboard's gives the whole fact's size and the limit.
- **Over it, the write is refused** when the space or board has a mirror, or when the writer is on another node:
  `TupleError::ItemTooLarge`, `BlackboardError::FactTooLarge`. The gateway answers 413 with that error; a request body over
  15 029 588 bytes, a frame in base64 and 1 MiB, gets the web server's 413, which names no limit. With no mirror, a writer on
  the primary's own node may still store a larger one, and so may a gateway there.
- **A stage, a key, and an attribute's name or value take at most 65 535 bytes, and a fact at most 65 535 attributes**, mirror
  or not: `TupleError::NameTooLong`, `BlackboardError::AttributesTooLong`, HTTP 400. A `take`, `read` or `claim` that names a
  longer one is refused too.
- **An item too large for a frame, stored before the mirror joined, does not hold the sync up.** The primary leaves it out,
  logs `no frame can carry` with its id and size, and counts it. Only that node holds it: take it there, and keep large
  payloads elsewhere, with a reference in the item.
- **A failed sync is retried, counted and said once.** The mirror logs a WARN, `this mirror's sync from the primary
  failed`, naming the space or board, the primary and the reason, then stays quiet until a sync succeeds. **Until the first
  sync succeeds the mirror holds only what was replicated since it joined, and a promotion would serve only that.** Success is
  the INFO line `join-time wal backfill drained` (tuple space) or `initial mirror sync drained` (blackboard). A sync that is
  `still running` after three minutes is said once too.
- **A promotion does not wait for all of an old primary that still answers.** It reads for at most 30 s, then promotes with what
  is mirrored and logs a WARN that says so; a promotion cut off that way can serve completed items again. The tuple space always reads the old primary's log; the blackboard reads its board
  only when this mirror's own log had refused a fact.

**Watch both counts, on each node since it started.** `mycelium_tuple_sync_failures_total` and
`mycelium_blackboard_sync_failures_total` on the mirror, `mycelium_tuple_sync_oversized_total` and
`mycelium_blackboard_sync_oversized_total` on the primary ([metrics](metrics.md#companion-syncs)). For the tuple space
`GET /gateway/tuple/overview` shows them for every node, as `sync.failures` and `sync.oversized`. In code they are
`mirror_sync_failures()`, `sync_oversized_items()` and `sync_oversized_facts()`.

## Two primaries of one namespace

**Two primaries of one tuple-space or blackboard namespace do not become one yet. An operator has to act.** (The wiki's
curators do converge, by their own sentinel, below.)

**How it happens.** Two `Auto` nodes elect before they have seen each other — a slow start, a cold cluster, a partition —
or a secondary promotes because it cannot *see* a primary that is alive. Each then serves its own items. A caller on
either node uses that node's. Every other caller uses the primary whose node id comes first **as text**:
`10.0.0.10:7100` before `10.0.0.9:7100`. Nothing is lost while both live, but work given to one is invisible at the other.

**What makes it rarer.** A candidate elects only after its settle: 2 × `cap_refresh`, at least 2 s, and at least
2 × `reconnect_backoff_secs` (the live value, where the timing governor changes it) if it was given bootstrap peers or a
peer has found it: a seed that a peer has found settles like the others. By then the candidates it sees must have held
still for a `cap_refresh` and, for a node with peers of either kind, another node's advertisement must have reached it. These two waits end at twice the settle: 20 s and 40 s at the defaults,
for each node from its own start. A node whose peers answer but advertise nothing waits the whole time, like one whose
peers do not answer.

Two primaries still arise where a node cannot see another for longer than that: a partition; a slower start; or **a peer
whose reconnect backoff is longer than this node's**, since a node waits by its own. And hearing any one node is enough:
two candidates that both reach a third, but not yet each other, can both elect, which nodes started a second or two apart
have shown. So can a node with no bootstrap peers, a seed, that no peer has found when its settle ends. Keep
`reconnect_backoff_secs` the same on every node; a longer `cap_refresh` lengthens every settle. Where one node must be the
primary, say so: one `Primary`, the others `Secondary`.

**When a clock is wrong, a namespace may have no primary.** Advertisements carry the time of the furthest clock in the
cluster, and one stamped too far ahead of a node's own clock does not count there. So while a clock is more than 2 ×
`cap_refresh` ahead (20 s by default), a node can see neither the other candidates nor a living primary. An `Auto` node then
does not elect itself, and a mirror does not promote, even if its primary has died. A primary that is already serving goes
on, but other nodes may not find it. The log says at ERROR, once a minute, `the cluster's clock runs ahead of this node's`,
with `ahead_secs`. **Correct the clock**, which may be this node's (behind) or any peer's (ahead). The namespace has a
primary again once real time has caught up with the wrong stamps: after a clock was 5 minutes ahead, about 5 minutes. **The exception:** a node whose own clock is more than 5 minutes ahead (`max_clock_drift_ms`) sees no other node's
advertisement and its own looks right to it: it may lead beside a living primary, and neither counts the other.

**How you see it.** Each primary looks for another every `cap_refresh`. One counts when its advertisement is refreshed after
it was first seen, so the last advertisement of a node that died does not. The primary then logs an error that names both
nodes and the one to keep, and another if a different primary appears. `TupleSpace::rivals()` and `Blackboard::rivals()`
give `rivals`, the other primaries it sees now, and `detected`, how often it began to see any; a link that comes and goes
makes one split several. The tuple space also publishes them, once there is something to report, as
`sys/tuple/{node}/{ns}/rivals/now` and `…/detected`, and in `GET /gateway/tuple/overview`; they go when that node stops or
starts again. **Alert on `rivals` above 0.**

**What to do.** Steps 2 and 3 move the work; an item that is only acked is gone.

1. Keep the primary the log names, the first by text: remote callers already use it.
2. Stop giving new work to the other node.
3. Through the **other** node (its handle, or its gateway), where calls are served from its own store, take or claim each
   item. Then either do its work, or put it again **through the kept primary's node**, with the same stage and key, or the
   same attributes. **Only then ack it on the other node.** If the kept one refuses it (`Backpressure`), do not ack: retry.
   Go on until `depth()` on the other node shows nothing queued **and nothing in flight**. An item a remote worker took
   stays in flight until the worker finishes it or its deadline passes (`worker_timeout_secs`, `claim_timeout_secs`: 300 s
   by default), and is then queued again.
4. Restart the other node. An `Auto` node finds the primary and becomes its mirror. If both were configured `Primary`, make
   it `Secondary` first.
5. **Tuple space: restart every other mirror too, one at a time**, and wait for `join-time wal backfill drained` in its log
   before the next. A mirror that followed the other node never had what the kept one stored before they met, and would
   serve without it after a failover. A blackboard's mirror finds this by itself, within about two and a half minutes at the
   defaults, and logs `the mirror's digest differs from the primary's — re-syncing`.

- **An item put again has a new id.** An effect recorded under the old one
  ([destination commit](../features/destination-commit.md)) does not recognise it, so move only items whose work has not
  begun. If you stop between the put and the ack, both nodes hold the item.
- **Facts that are only read** have to be moved too: claim each on the other node, post it on the kept one, ack it. Nobody
  finds them on the kept primary otherwise.
- **Restarting before step 3 is done strands work.** With `persist: false` it is gone. With a log it is held by a mirror,
  which serves it only if it is promoted later.

## mycelium-tuple-space — staged pull pipelines

- **Durability.** WAL off by default — set `persist: true` + `wal_path`. fsync every `checkpoint_every`
  appends (default **500**) plus a ~1 s safety sync and on shutdown. Format v2 (reads v1 for rolling
  upgrade; refuses a *newer* format rather than truncating). No WAL **and** no secondary ⇒ a primary
  crash is total loss.
- **WAL integrity (both companions, since row C of the post-360 hardening).** One owner per `wal_path` —
  a second store on the same path, in this process or another, is refused with `WouldBlock` naming the
  file (the lock is `<wal_path>.lock`; do not delete it — the OS releases it with its holder). A failed
  append (`ENOSPC`, `EIO`) **poisons the writer**: every later write is refused by name until a
  maintenance tick's compaction rewrites the log, or a restart truncates the torn tail. Maintenance runs
  on **every node holding a WAL**, primary or secondary (a compaction that keeps failing backs off to
  one try per ~10 s); a mirrored record refused meanwhile is re-fetched from the primary once the WAL is
  repaired (never while it still refuses), a promotion with one pending replays the old primary from the
  start (tuple space) or re-syncs from it first (blackboard), and a mirror never re-applies an item it saw
  acked. An Auto-mode node whose store refuses to open logs why and withdraws its candidacy. At open, a file ending *inside* its last record is a crash's torn tail and is truncated; a
  record that is all there and does not decode, **with data after it**, refuses the open (`InvalidData`,
  file and byte named, file untouched) — the node does not become primary. With **no mirror**, move the file
  aside to start empty; there is no quarantine switch. **With a mirror, do not start the primary empty:** clients
  would be served from it while the mirror still holds the items and serves none of them. Leave the node
  down until the mirror has promoted (`is_primary()` there, or its log line `primary evaporated — promoting`:
  up to about five `cap_refresh`, 50 s by default, and 10 s more for the tuple space). Then move the file aside and
  start the node as `Secondary`. Compaction rewrites the log from the log itself (never from
  memory, so a write in flight is never left out) into `<wal_path>.compact`, syncs it, renames it, then
  syncs the directory, so it survives a power loss; it keeps the id high-water mark, so a restart never
  reissues an acked id.
- **Un-acked work re-queues.** `worker_timeout_secs` (default **300**): an item taken but not
  `complete`d within the window is re-queued (at-least-once); the scan runs every 30 s. Set it above
  your longest task — too low duplicates work, too high slows recovery of a dead worker's item.
- **Backpressure.** `high_watermark` (default **500**) — `put` signals backpressure above it
  (hysteresis clears at 0.7×). `mirror_payload_limit` (**1 MiB**): an item put with a larger payload is **not** replicated
  as it is put ([what a mirror holds](#what-a-mirrors-sync-can-carry)).
- **Failover.** `cap_refresh` default **10 s**; promotion after a primary crash ≈ 3× that.
  **Cold-start subtlety:** the first-ever promotion on a fresh cluster waits a 10× orphan-grace (the
  #150 startup-lag split-brain guard) — a cold secondary that never saw a primary can take ~100 s to
  self-promote.
- **Observe.** `is_primary()` / `is_secondary()`, `depth()` (non-blocking — safe as a probe); cluster
  metrics as `sys/tuple/{node}/{ns}/…` KV keys (role, wal_bytes, per-stage depth/waiters/inflight/…),
  exposed over HTTP at `GET /gateway/tuple/overview` (`tuple:read`; `/api/tuple` until 2.32.0, which sat
  outside the gateway's auth boundary and answered without a bearer — it now answers 404).
- **Teardown.** `shutdown()` retracts the caps, aborts tasks, and **fsyncs the WAL** before returning.
- **Lock note (advanced).** The store has a documented 3-tier lock order (WAL → stage → inflight,
  released in reverse) — relevant only if you profile the hot/compaction path.

## mycelium-blackboard — shared fact pool

- **Durability.** WAL off by default (`persist: true` + `wal_path`); fsync every `checkpoint_every`
  (**500**) plus a 1 s periodic task. Same rule: no WAL + no secondary = total loss on crash.
- **No TTL, no eviction.** A posted fact lives until it is **claimed _and_ acked** — ack is the only
  terminal. An un-drained board grows **unbounded**; size it against consumer throughput and alert on
  `depth().available`. `claim_timeout_secs` (default **300**) re-queues an *in-flight* claim whose
  claimer missed the deadline — that is **not** eviction.
- **Failover.** `cap_refresh` **10 s**; promotion as for the tuple space, with the same 10× orphan grace: a cold secondary
  that never saw a primary can take ~100 s to promote itself. Two boards that both became primary stay so
  ([two primaries of one namespace](#two-primaries-of-one-namespace)).
- **A returning or lost-ack mirror is reconciled** (ER6). The snapshot carries the primary's acked ids (100 000 in
  memory, 16 384 kept through compaction) and its next id; a mirror discards what the primary names acked, never what
  the snapshot merely lacks, and fences its ids. A running mirror probes a digest every 3 × `cap_refresh` and re-syncs
  after four consecutive mismatches (within about two minutes at the default `cap_refresh`); a re-sync that repaired
  nothing doubles that, up to 32 probes (about 16 minutes), so an always-behind mirror costs one copy of the
  whole board, in pages, per 16 minutes. Watch `Blackboard::mirror_retired()`, `mirror_unvouched()` (facts kept that the primary
  could not vouch for — nonzero after a mirror returns from a long absence or a primary restarted empty),
  `mirror_refused_acked()` (a replicated post under an id this node remembers acked: counted at each full sync —
  most often a fact the primary still holds whose `Ack` was lost before an old primary died, kept out of the digest's
  mismatch; growing on every replicated post, two primaries' ids met) and
  `mirror_digest_resyncs()` (lost replication). A tombstone costs 13 bytes in the WAL; 16 384 of them about 213 kB.
- **Observe.** `is_primary()` / `is_secondary()`, `depth()` → `{available, inflight}`, also
  `GET /gateway/bb/depth`. (`BoardStats` counters exist in-process but are **not** wired to a route or
  KV key — don't rely on them operationally.)
- **Teardown.** `shutdown()` aborts tasks and retracts caps but **does not fsync the WAL** — the
  periodic 1 s sync is the last durability point, so a clean shutdown can lose up to ~1 s (plus up to
  `checkpoint_every` un-synced appends) of tail. Reopen truncates a torn tail cleanly — bounded
  freshness loss, not corruption; a corrupt record with data after it refuses the open instead (the WAL
  integrity rules above apply to the blackboard as written). For hard-durability teardown, quiesce writers ~2 s before shutdown.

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
    ([data-erasure](../audit/export-retention-erasure.md#delete-a-persons-data)). Only deploy the mirror for corpora where permanent history is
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
    and belongs on an erasable store with the mirror ([data-erasure](../audit/export-retention-erasure.md#delete-a-persons-data)).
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
  [use Python, TypeScript or an agent framework](../develop/sdks-and-frameworks.md)).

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
- **The federation runbook** is [federation.md](../operate/federation-in-operation.md); this crate is only the *public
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
[diagnosing](../operate/diagnosing.md).

## See also

- [before go-live](../operate/before-go-live.md) — the checklist.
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
  [signed them again](../features/knowledge-layer.md#after-a-key-is-stolen). While both keys are trusted, both count.
- **Cohort declarations.** A `CohortDeclaration` is signed by *you* (`operator`, `seq` monotonic,
  `valid_from_ms`/`valid_until_ms`), for one fleet's id (`mycelium tls show`): sign once for each fleet. A provider that budgets by cohort admits your fleet under the
  declared cap and strangers under the `undeclared` pool; `cohort_budget_refusals()` is the counter to
  chart.
- **The durable stores.** `DurableKnowledgeStore` and `DurableHeadCheckpoints` are node-local files
  (the paths you passed to `open`), never gossiped; they go in the backup set beside `auto_cert_dir`
  ([deployment.md § Backup & restore](deployment.md#backup--restore)).
- **A rotated node key.** Records dated up to the rotation still count. The node's stream heads are refused until its application sends them
  again ([when](../features/knowledge-layer.md#after-a-rotation-and-after-a-start)): plan rotations with its developer.
- **A stolen node key.** Once you [call it stolen](cert-rotation.md), that node's knowledge records and heads stop counting, whatever
  their dates, until the node [signs them again](../features/knowledge-layer.md#after-a-key-is-stolen), its withdrawals first. Tell its developer.
- **`knowledge/own-heads.journal`** under the node's `base_path` belongs in the backup set. After its loss, or an older copy put back, the developer
  takes each stream's last head from the application's own records, never from the shared store.

**What it rests on:** the member signing path's keys are the ones the fleet CA certified for that member
([cert-rotation.md § Authenticated identity](cert-rotation.md#authenticated-identity--whose-key-a-node-trusts)). Dev chapter: [work with what others say](../develop/meaning-and-knowledge.md).

