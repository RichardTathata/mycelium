# Round 13 validation — artifact library, librarian, HTTP and mesh sources

Validated by reading code only (nothing built or run; the reviewer's scripts and tests were read, not executed).
Repo `the repository` at HEAD `542df4ae`; compared with tag `v2.40.0` by `git diff` / `git show`.

**HEAD vs v2.40.0, for all eight tickets.** `git diff v2.40.0 HEAD` over `mycelium-wasm-host/src/`:
`http_source.rs`, `artifact.rs` and `bin/mycelium-stem.rs` are unchanged; `librarian.rs`, `mesh_source.rs`,
`catalog.rs` and `object_store_source.rs` changed only in `#[cfg(test)]` helpers (the `GossipConfig`
non-exhaustive rewrite, CR12); `stem.rs` changed, but the three cited lines (517, 700, 731) are identical at
the tag. So every finding holds equally on both revisions, nothing has been fixed since the tag, and the
reviewer's line numbers are accurate on both.

**Already known?** For all eight: no GitHub issue (`gh issue list --search` on librarian/manifest/mesh
source/staging terms found nothing relevant), no row in `docs/operations/what-is-proven.md`, no
`deprecations.md` note, no plan row. Nearest neighbours are noted per ticket.

All paths below are relative to ``.

---

## 01 · The librarian mirrors from the wrong manifest (theirs: High)

1. **Verdict: CONFIRMED.** Mine: **Medium**.
2. **Evidence.** `mycelium-wasm-host/src/bin/mycelium-stem.rs:195` builds `store` from `--library`;
   `:199-201` builds `manifest_store` from `--manifest-source` (defaulting to the library URL);
   `:203-218` the mirror task calls `mirror_store.read_manifest()` (`:209`) — the **library's** manifest — while
   `:219-222` hands `manifest_store` to `spawn_librarian` for catalogue reconciliation. The stated cause and
   the cited lines 199–222 are exact. The reproduction (`tests/librarian_cli.rs`) drives the real binary with
   two `file://` stores; the observed "advertised A, staged B, served B" follows directly.
   It contradicts the docs, which all say the mirror follows the manifest the flag names:
   `docs/guide/13-cluster-topology.md:181-183` ("gives the librarian its manifest from the store … where it
   mirrors what the manifest names"), `docs/operations/capability-lifecycle.md:153` ("with a URL `--library`,
   the librarian also mirrors what the manifest names to its stage"), `docs/operations/artifacts.md:309`.
   Note that in this branch `--manifest-source` defaults to `--library` (`:199`), so the flag only *does*
   anything when the two differ — the split layout is precisely what the flag exists for here.
3. **HEAD:** holds; file unchanged since the tag.
4. **Critique.** Reproduction is realistic (unmodified binary, production object-store adapter, second
   node). Priority is somewhat high: it fails closed (no wrong bytes; an advertised entry that cannot be
   fetched, which the design already counts as `artifact_unresolvable_total`), needs a specific non-default
   layout that no shipped example uses (`examples/units/catalog/README.md:9` passes the same URL to both
   flags), and has a trivial workaround (keep the manifest beside the bytes). It is silent, though: the
   mirror discards both errors (`if let Ok(m)` at `:209`, `let _ =` at `:214`). Acceptance criteria are
   sound and conflict with no invariant.
5. **Known?** No. Zero-gaps D1 (`docs/plans/zero-gaps.md:101-106`) introduced the flag; its gate
   (`a_store_backed_stem_installs_from_the_bucket`) is co-located only.
6. **Siblings.** The same mirror task also does not filter by publisher (it stages rows the librarian's
   reconcile would ignore, `librarian.rs:124`) and never evicts a row removed from the manifest. The
   directory branch (`mycelium-stem.rs:231-245`) has no mirror and is unaffected.

## 02 · Temporary manifest loss withdraws valid entries (theirs: Medium)

1. **Verdict: CONFIRMED** (the loader's behaviour is documented; its use for reconciliation is the defect).
   Mine: **Medium**.
2. **Evidence.** `mycelium-wasm-host/src/catalog.rs:444-452` — `Manifest::load` returns `Ok(Self::new())`
   on `NotFound` (doc: "A missing file is an empty manifest (a new library)"). `librarian.rs:108-111`
   `sync_once` uses it; an `Ok(empty)` skips the "unreadable → keep last-good" arm (`:112-121`) and reaches
   the diff (`:137-144`), which tombstones every entry of this publisher in the cluster's KV. The reviewer's
   cause is accurate. The module's own stated intent is the opposite: `librarian.rs:57-60` and `:115-116`
   ("the catalogue keeps its last-good state until the source heals").
3. **HEAD:** holds; non-test code unchanged.
4. **Critique.** Medium is fair. `Manifest::save` is rename-atomic (`catalog.rs:456-466`), so the project's
   own writer never opens the gap; the realistic triggers are outside it and documented as supported:
   `docs/operations/artifacts.md:303-305` tells operators to sync the file down by "a CI artifact, a cron
   `curl`, or a mounted volume" — an unmounted volume or a typo in `--librarian <path>` is `NotFound`, and
   the result is a cluster-wide withdrawal of the publisher's catalogue within one 5 s pass. Mitigations:
   live installs are not torn down and the rows return one pass after the file does. The paused-clock test
   is fine (it only steps the poll). Acceptance criteria fit the design: "no state carried across restarts"
   (`librarian.rs:103-106`) is kept if the rule is "manifest absent and KV holds our rows → skip the pass",
   since the KV view is the remembered state. They do not conflict with detection-not-prevention; they
   apply it.
5. **Known?** No. `what-is-proven.md:127` (withdrawal is an unsigned tombstone) is adjacent, not this.
6. **Sibling the reviewer missed.** `object_store_source.rs:182-193` — `read_manifest` maps
   `StoreError::NotFound` to an empty manifest too, and is the `ManifestSource` (`:272-276`). A wrong
   prefix or a deleted `manifest` object withdraws the catalogue the same way; the reviewer's
   `ManifestSource` control only exercised an `Err`, so it reads as if store-backed librarians were safe.

## 03 · Cancelling an HTTP download leaves a partial file (theirs: Medium)

1. **Verdict: CONFIRMED**, and the exposure is wider than the ticket says. Mine: **Medium** (low end).
2. **Evidence.** `mycelium-wasm-host/src/http_source.rs:444-450` creates `.part-<id>-<pid>-<seq>`;
   cleanup exists only on returned errors (`:482`, `:488`). There is no drop guard, so dropping the future
   at the `fetch_range` await (`:457`) leaves the file. Nothing ever sweeps it: `FsLibrarySource::open`
   (`artifact.rs:246-250`) only creates the directory, `list` skips non-hex names (`:296-307`), and the
   name embeds pid and a sequence so a later run never reuses it. This contradicts the doc at
   `http_source.rs:401-404` ("nothing partial is left behind"). Cited lines (444, 482, 488, `stem.rs:517`,
   `stem.rs:700`) are exact.
3. **HEAD:** holds; `http_source.rs` unchanged.
4. **Critique.** The reproduction is a direct public-API call with a task abort — legitimate, slightly
   artificial. The reviewer's in-tree trigger (`Drop for Stem` aborting the ticker, `stem.rs:694-702`) is
   real but minor: the binary calls `stem.stop().await` (`mycelium-stem.rs:283`), which waits for the ticker
   rather than cancelling it. The realistic triggers they did not name: (a) the librarian mirror task is a
   detached `tokio::spawn` (`mycelium-stem.rs:204`) that nothing stops, so every graceful shutdown that
   lands mid-stage drops it at an await and leaves a `.part`; (b) any process death (OOM, SIGKILL, the
   second-signal immediate exit) — which a drop guard cannot cover. So the first acceptance criterion
   (clean up on cancellation) is necessary but not sufficient; a sweep of stale `.part-*` at open is the fix
   for the crash case, and it must respect their second clause (a concurrent transfer in the same directory)
   — the pid in the name allows that. Size: one partial is bounded by `max_stage_bytes`, default 64 GiB
   (`http_source.rs:369`), and they accumulate across restarts in a default stage under the temp dir
   (`mycelium-stem.rs:196`).
5. **Known?** No. The design doc covers crash-mid-install only for the placed file
   (`docs/design/artifact-library.md:380-384`), not the stage.
6. **Sibling.** `FsLibrarySource::store` leaves `.tmp-<id>-<pid>-<seq>` on a crash between write and rename
   (`artifact.rs:273-281`), likewise never swept; `Manifest::save`'s `.tmp-manifest-*` (`catalog.rs:459-465`)
   the same. Small files, same pattern.

## 04 · Mesh fetchers report an RPC timeout as an artifact miss (theirs: Medium)

1. **Verdict: PARTIALLY — behaviour real, largely by design; a genuine contract inconsistency remains.**
   Mine: **Low**.
2. **Evidence.** `mycelium-wasm-host/src/mesh_source.rs:161-163` — `ask` does `.ok().filter(|b| !b.is_empty())`,
   folding `RpcError` and an empty reply into `None`; `size` (`:183-193`), `fetch_range` (`:195-207`) and
   `fetch_remote` (`:170-178`, via `pull_artifact` `:219-223`) return `Ok(None)` once candidates are
   exhausted. These impls never return `Err` at all. `http_source.rs:429-436` maps `Ok(None)` → `NoHolder`,
   and `stem.rs:731` records no backoff for it. All citations are exact.
   What is by design: `pull_artifact`'s doc (`mesh_source.rs:210-212`) says `None` covers a timeout;
   `StageOutcome::NoHolder` is documented "No holder answered for it — nothing was attempted"
   (`http_source.rs:357-359`); `stem.rs:705-709` says "No holder answering is not a failure", pinned by
   `a_missing_holder_is_not_a_failed_stage_and_a_failure_backs_off_from_the_failure` (`stem.rs:771-800`,
   written fail-first). What is inconsistent: the trait this adapter implements says "`Err` = the attempt
   failed (unreachable, denied, 5xx)" (`http_source.rs:50-52`), and the HTTP and object-store impls honour
   it. The reviewer states this split correctly and does not overclaim.
3. **HEAD:** holds.
4. **Critique.** Medium is over. The only in-tree consequence is retry cadence: a stem whose candidate
   holder is listed but silent (a dead librarian whose capability ad has not yet expired) re-asks every
   tick, each ask costing the full timeout (5 s, `mycelium-stem.rs:123`) serially inside the ticker
   (`stem.rs:513-519`) ahead of `provision_round` — a real but self-limiting slowdown that ends when the ad
   lapses. The reproduction (aborting the serve task on a live node) is artificial but equivalent to a dead
   peer. Acceptance criterion 2 would change a deliberately pinned behaviour (no backoff when nobody
   answers); the ticket hedges this properly ("specify that separately"). The mixed case in criterion 3 is a
   genuine open design question, not a defect.
5. **Known?** Not as an issue; the behaviour is documented in the three comments above.
6. **Sibling.** `MeshArtifactSource::prefetch` (`mesh_source.rs:271-290`) returns a bare `bool` with the same
   fold; `PrefetchingSource::prefetch` (`http_source.rs:111-115`) logs `Err` but not `Ok(None)`, so a mesh
   timeout is also unlogged there.

## 05 · An unchanged manifest can change catalogue metadata on every poll (theirs: Medium)

1. **Verdict: CONFIRMED.** Mine: **Low**.
2. **Evidence.** `mycelium-wasm-host/src/catalog.rs:410-412` (`add` pushes without a key check), `:429-442`
   (`parse` keeps duplicates), `:499-519` (`diff`): `new_keys` is a set but `to_publish` iterates every `new`
   row and keeps each whose encoding differs from the single KV value for its key (`:506-511`). With two rows
   under one key, exactly the one not currently in KV is published each pass, so the value flips every
   `sync_interval` (`librarian.rs:137-141`). Both cost fields are in the encoding (`catalog.rs:261-262`), so
   the reviewer's fixture triggers it. Cause as stated is accurate.
3. **HEAD:** holds.
4. **Critique.** Over-rated at Medium. Every in-tree writer upserts by key — `append_entry`
   (`catalog.rs:474-493`), `publish_to_store` / `accept_in_store` (`object_store_source.rs:291`, `:323`),
   `tools.rs:163` — and a test pins it (`catalog.rs:906`). Reaching the state needs the public
   `Manifest::add` or a hand-edited file; the reviewer says so. Cost when it happens: one KV write and its
   gossip per 5 s, and a flapping ranking hint. Two things the reviewer did not draw out: the line-per-entry
   format invites `cat >>`, and the same flip would apply to a proposed row and its accepted successor
   (same key, `catalog.rs:1048`), which alternates installability, not just an estimate — that variant is
   inferred from the code, not reproduced by them or by me. Acceptance criteria are sound; "reject and keep
   last-good" matches `parse`'s stated stance that corruption is an error, not a skip (`catalog.rs:427-428`).
5. **Known?** No. `what-is-proven.md:127` notes the ranking fields are outside the signature (why both
   duplicate rows verify).
6. **Sibling.** `InstallableCatalog::add` (`catalog.rs:588`) also appends without a key check; I did not
   check whether `mycelium-artifact verify` flags duplicate keys (a grep for "duplicate" in `tools.rs`
   found nothing).

## 06 · Whole-object mesh reads lose a held empty blob (theirs: Low)

1. **Verdict: CONFIRMED.** Mine: **Low** (borderline None).
2. **Evidence.** `mycelium-wasm-host/src/mesh_source.rs:100` — the responder sends `unwrap_or_default()`, so
   "not held" and "held, zero bytes" are the same empty reply (the wire doc says so: `:84`, "empty if not
   held"); `pull_artifact` rejects any empty reply before the hash check (`:224`); the size responder
   distinguishes them (`:105-108`). `prefetch` (`:284`) inherits the miss. Citations exact.
3. **HEAD:** holds.
4. **Critique.** Low is fair. A zero-byte artifact is storable (`FsLibrarySource::store(b"")`) and
   publishable as a blob, but has no practical use as a component or model, and the ranged/disk path already
   handles it. A real fix cannot be client-only without an extra round trip: "empty means absent" is the
   wire convention of `artifact.fetch`, so it needs either a size probe for the one well-known empty digest
   or a reply encoding change (a rolling-upgrade consideration, not a wire-version one — RPC payload).
   Criterion 2 acknowledges this.
5. **Known?** No.
6. **Siblings.** `ask` filters empty replies for the range kind too (`mesh_source.rs:162`);
   `mycelium-reason/src/blob.rs:421` uses the same "empty reply = Miss" convention for `reason.blob.fetch`.

## 07 · Dropping the standalone mesh serving handle leaves it running (theirs: Low)

1. **Verdict: CONFIRMED** (a documentation/contract defect). Mine: **Low**.
2. **Evidence.** `mycelium-wasm-host/src/mesh_source.rs:86-87` documents "drop/abort to stop serving";
   `:88-120` returns a bare `tokio::task::JoinHandle`, and dropping one detaches the task. The task also
   holds an `Arc<GossipAgent>` (`:89`, moved in at `:95`), so it keeps the agent alive until shutdown.
   `LibrarianHandle` aborts explicitly (`librarian.rs:75-80`), as the ticket says.
3. **HEAD:** holds.
4. **Critique.** Low is fair; the ticket offers both resolutions (owning handle or corrected doc) and
   neither conflicts with anything. The in-tree unit tests bind `let _serve = serve_artifacts(…)`
   (`mesh_source.rs:349`, `:388`), which suggests the author held the same belief.
5. **Known?** No.
6. **Sibling the reviewer missed, in shipped code.** `Stem` stores the handle as `_peer_serve`
   (`stem.rs:129`, created `:403-405`). `Stem::stop` aborts it (`:682-684`) but `Drop for Stem` aborts only
   the ticker (`:694-702`) — while the struct doc says dropping it retracts everything (`:116-118`). A
   dropped-not-stopped `Stem` therefore keeps re-serving its stage, and likewise leaves `reprobe` and
   `serve` (`:131`, `:133`) running.

## 08 · A zero-byte range masks a missing artifact on HTTP and mesh (theirs: Low)

1. **Verdict: CONFIRMED** against the trait's doc. Mine: **None/Low** (no reachable consequence in-tree).
2. **Evidence.** `mycelium-wasm-host/src/http_source.rs:313-315` and `mesh_source.rs:196-198` return
   `Ok(Some(Bytes::new()))` for `len == 0` before any request; the contract at `http_source.rs:58-61` says
   `Ok(None)` for a miss. The disk-backed source returns `None` for an absent id at any length
   (`artifact.rs:328-331`, the open fails first). Citations exact.
3. **HEAD:** holds.
4. **Critique.** Low is the ceiling. No in-tree caller passes zero: `try_stage` asks `min(chunk, total -
   fetched)` inside `while fetched < total` with `chunk >= 1` (`http_source.rs:391-393`, `:455-457`);
   `hash_matches` uses `chunk.max(1)` (`object_store_source.rs:213`); the blob runtime's loop
   (`runtime.rs:861`) is the same shape. The ticket says this ("Disk staging probes size first"). Honouring
   the criterion costs a request per zero-length read (a HEAD, or `artifact.size`) — on the mesh the
   responder cannot signal it either, since an empty range reply already means "not held or out of range"
   (`mesh_source.rs:32-33`). Reasonable alternative: document the zero-length case as "no presence check".
5. **Known?** No.
6. **Sibling the reviewer missed.** `object_store_source.rs:260-262` has the identical early return — a
   third implementation of the same trait, in the file their CLI test exercised.

---

## Could not be settled by reading

- That the six-poll alternation in 05 is exactly 1,2,1,2,1,2 and the timings in 04 — taken from the
  reviewer's logs; the code predicts both, I did not run them.
- The proposed/accepted variant of 05 and the shutdown-mid-mirror variant of 03 are my inferences from the
  code, not reproduced by anyone.
- Whether `mycelium-artifact verify` reports duplicate manifest keys (not traced).
- The reviewer's coverage percentages and the Quint conformance claim (not examined).
