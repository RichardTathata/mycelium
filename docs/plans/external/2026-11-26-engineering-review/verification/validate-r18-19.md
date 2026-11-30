# Validation of the third-party review — Rounds 18 and 19 (7 tickets)

Method: read-only. Reviewed code = `542df4ae` (and tag v2.40.0); HEAD = `01bb75b2`.
`git diff 542df4ae HEAD -- mycelium-wasm-host docs/operations/{metrics,capability-lifecycle,artifacts}.md`
shows **one** change under `mycelium-wasm-host/` (a test in `provisioner.rs` ~2272, fuel → deadline), nothing in
`tools.rs`, `catalog.rs`, `object_store_source.rs`, `bin/mycelium-artifact.rs`, `Cargo.toml`; `artifacts.md` untouched;
`metrics.md` and `capability-lifecycle.md` changed only in unrelated rows. So every line number below is valid at both
commits (the metrics row moved from line 176 to 187), and **every finding that holds at 542df4ae holds at HEAD**.
Nothing was built or run; the reviewer's scripts were read, not executed.

GitHub: `gh issue list --search` for "unranked departures", "mycelium-artifact publish", "azure object_store",
"manifest acceptance publish retry", "render_entry", "zero-length range fetch_range" returned nothing. No plan row or
what-is-proven entry found for any of the seven.

---

## R18-01 — Departure counter guidance (their: Low) — CONFIRMED · my bucket: LOW

- **Code.** `mycelium-wasm-host/src/provisioner.rs:1213-1221`: below/at ceiling, `self.departures.observe(...)`; counter
  and `warn!` in the same branch (as the reviewer says). `DepartureWatch::above` (:1373) overwrites the band's
  `(unranked set, now)` on every above-ceiling round (:1249). `observe` (:1378-1389) forgets the band when
  `now - at > DEPARTURE_WINDOW` (:1363, `4 × ADVERTISE_INTERVAL` = 20 s; `ADVERTISE_INTERVAL` = 5 s, :41).
  `FIXED_AFTER` = 10 s (:1325). `unranked_departures` (:1401) returns empty unless `providers.len() < max`.
- **Cause accurate.** An observer whose last above-ceiling round is more than 20 s before its first below-ceiling
  round counts nothing. In the reviewer's fixture that is an observer started with `--tick-ms 24000`
  (`Round 18/production/observer_timing.py:86`), against a default of 500 ms (`bin/mycelium-stem.rs:69`,
  `capability-lifecycle.md:158`).
- **Doc.** `docs/operations/metrics.md:187` (176 at 542df4ae): "as observed by this node — every stem supervising the
  band counts the same departure". That sentence already warns about per-observer counting (so "summing double-counts"
  is half-stated), but "every stem ... counts" is an over-claim: one that misses the window counts zero. The 20 s window
  is only in CHANGELOG (:5077 at HEAD) and the code comment; `capability-lifecycle.md` "Rolling upgrade" bullet names
  only the two-interval rule.
- **Critique.** Priority fair. The trigger is engineered (a tick 48× the default, via a public flag); with fixed
  providers a default-tick observer refreshes `above` every 500 ms, so it does not miss. A realistic miss needs a stem
  whose reconcile round stalls > 20 s. Acceptance criteria are doc-only and conflict with nothing. Criterion 3's
  "correlate by band, provider id and time" is the right advice and costs nothing.
- **Sibling.** `mycelium_artifact_presence_sheds_total` is per-node by construction (no issue). The wiki's
  owner-signed-records page (:239) calls this counter "the one indirect count" for forged `prov-shed` marks — the same
  window caveat applies to that reliance.

## R19 — departure-warning-delayed-markers (their: Low) — CONFIRMED (by reading; the schedule is engineered) · LOW

- **Code.** Same branch, `provisioner.rs:1213-1219`. Warning text names only "a stem older than 2.26.0 ... or they
  crashed". The trace: remaining hosts see two providers' `cap/` entries without `prov-shed` marks for ≥ `FIXED_AFTER`
  → `rank_entries` (:1341-1359) classes them fixed → `shed_view` (:1413) gives `keep = max − fixed = 0` → each remaining
  host is ranked beyond `keep` and withdraws (:1267). `above` (:1249) remembered the two as unranked; when the band is
  next seen below the ceiling with them absent, `observe` counts both. So a cooperative, ranked withdrawal by a healthy
  current-version peer is counted as an "unranked departure" by an observer that saw the `cap/` entry and not the mark.
- **By design in part.** `capability-lifecycle.md` "Bound": "A view with *k* wrong entries (a crashed provider still
  advertised, a mark not yet arrived) can leave the band at `max − k` for a round, and it never cascades." The zero
  placements the README reports are `max − k` with k = 2 = max, inside the documented bound; the floor refilled. The
  ticket is correctly limited to the diagnostic wording.
- **Critique.** Priority fair. The reproduction hand-copies KV entries between four separate stores and withholds one
  key family (`prov-shed`) while delivering another (`cap/{ns}`) from the same origin for 10.25 s
  (`Round 19/tests/view_replay.rs:106-135, 241`). Gossip does not split one origin's keys by prefix for 10 s on a live
  connection; the reviewer says the frequency is unmeasured. A reachable order, not a demonstrated field event.
  Criteria 1–3 are wording and guidance; no invariant conflict (they keep detection-not-prevention).
- **Sibling.** `metrics.md:187` cause list; `capability-lifecycle.md` "See it" sentence; the `rules.rs:82` input
  description for the shed rule.

## R19 — publish-retry-loses-review (their: Medium) — CONFIRMED · MEDIUM

- **Code.** `tools.rs:166-183` `publish` → `build_entry` (:112-120) always builds a row with `acceptance: None` →
  `Manifest::append_entry` (`catalog.rs:474-481`) → `upsert` (:486-493) replaces the row whose `kv_key`
  (`installable/{ns}/{name}/{artifact-hex}`, :362) matches. The accepted row is overwritten by an un-accepted one.
  Store mode: `object_store_source.rs:282-292` `publish_to_store` does the same `manifest.upsert(entry)`.
  Cold start: `Provisioner::loadable` (`provisioner.rs:507`) → `is_loadable` (`catalog.rs:244`) is false for a proposal
  without a verified acceptance → shadow lane only. Reviewer's cause is exact.
- **Doc.** `artifacts.md:220-221`: "idempotent: the same bytes are one line and one blob" — true for counts, silent on
  review. Not documented as intended; `accept`'s doc (`tools.rs:146-149`) says the acceptance is "rewritten in place
  (same KV key)", and nothing says publish resets it.
- **Realism.** Re-running a CI publish job is the ordinary way this happens. Scope is narrower than the title: only
  entries published with `proposed = true` (D19/D20 agent-authored); an ordinary entry carries no acceptance. Direction
  is fail-closed (review lost → shadow), an availability loss, not an authority breach. Medium is fair.
- **Wider than the ticket (inferred, not run).** `Manifest::diff` (`catalog.rs:499-519`) republishes any row whose
  encoding changed, so a running librarian would push the un-accepted row over the accepted one in `installable/`;
  what a running stem then does with a live primary whose entry stopped being loadable I did not trace to a
  conclusion — the reviewer tested cold starts only. Worth a test.
- **Criteria that need care.** "Preserve a review of precisely that proposal" must be decided by the signed content and
  the publisher's signature being byte-identical (the acceptance signs both, `catalog.rs:204`; Ed25519 is
  deterministic, which is why the reviewer saw a byte-identical manifest on a pre-review retry) and by the kept
  acceptance still verifying — not by KV key. The key omits `est_install_secs`, `requires`, attributes and the signer,
  all of which can differ under one key. That keeps the owner-signed-records rule intact.
- **Sibling.** Same key, different publisher: a second trusted publisher publishing the same bytes under the same
  `ns/name` replaces the first publisher's row and its acceptance (`upsert` keys on neither signer). The gateway
  publish route (`POST /gateway/artifacts/publish`) and `publish_installable` (`catalog.rs:374`) write the same key —
  not checked for the same overwrite.

## R19 — description-verification (their: Medium) — CONFIRMED · MEDIUM

- **Code.** `tools.rs:305`: `m.entries().iter().find(|e| ns == cap.namespace && name == cap.name)` — the **first** row
  with that ns/name, then `e.artifact != now` → "bytes changed under an unchanged manifest ... publish again"
  (:307-310). Two versions have different keys (`catalog.rs:362`) so `upsert` appends the second; the first row is
  always the oldest. Cause exact.
- **Realism.** Not engineered: it is the documented CI check (`artifacts.md:216, 225-227`) failing on the first version
  bump of any artifact, permanently, with advice that cannot fix it (the tool has no command that removes a row).
  Fail-closed (a false failure), so no wrong result ships — Medium is fair, and I would not go lower.
- **Internal inconsistency.** `select_entry` (`tools.rs:122-123`) states "Ambiguity is refused by name, never resolved
  by luck" and does so for `accept ns/name`; `verify --descriptions` resolves the same ambiguity by position.
- **Criteria that need care.** "Passes when its bytes match *a* signed row for that capability" makes the check accept
  a description rolled back to any older published bytes — the manifest has no notion of the current version. That is
  a stated loss of the check's purpose ("the reviewable file and the signed truth cannot drift") unless current is
  defined. The match also ignores attributes, `schema_id` and signer: two entries of one ns/name with different
  attributes collide the same way.
- **Related limitation, confirmed.** `bin/mycelium-artifact.rs:270-274`: against a URL, `--descriptions` prints a
  stderr line and the check is skipped; exit follows the rest of verify. Not in the help text or `artifacts.md`. LOW.
- **Sibling.** `verify_store` (store mode) has no description check at all.

## R19 — store-backends (their: Medium) — CONFIRMED · MEDIUM (LOW if read as doc-only)

- **Code.** `mycelium-wasm-host/Cargo.toml:75`: `object_store = { version = "0.14", features = ["aws", "gcp"] }`.
  `ObjectStoreFetcher::from_url` → `parse_url_opts` (`object_store_source.rs:140`). In object_store 0.14.2
  `src/parse.rs:232` returns `feature for {s:?} not enabled` for a scheme whose feature is off; `http` and `azure` are
  separate features (crate `Cargo.toml:59, 96`); `fs` is the default, so `file://` works. Release and image builds use
  `stem,gateway,llm,object_store,compliance` (`release.yml:67`, `docker/Dockerfile.stem:13`), which adds neither.
- **Advertised.** CLI help `bin/mycelium-artifact.rs:37` ("s3://, gs://, az://, https://, file://"); module doc
  `object_store_source.rs:1-5`; `artifacts.md:281-283` and the egress table (`https://host/…`, `az://…`);
  `what-is-proven.md:163` ("S3, GCS, Azure, HTTP, local"). The plan (`design-time-tooling.md:373-374`) says
  "`store-azure` for free" — it was never wired.
- **Critique.** Fails at construction with a clear upstream message, no data at risk; but an operator following the
  guide to an `https://` or `az://` library cannot get there with any shipped binary, and `dial_hosts`' https/az arms
  are dead code in every build. Medium for a documented capability that does not exist; the cheap resolution is to
  correct the docs and help. Enabling the features carries a cost the ticket does not state: more dependencies under
  `cargo audit` (the tree already carries two accepted unmaintained advisories via `object_store`, `ci.yml:1156-1159`)
  and, for Azure, an endpoint the egress gate does not model (it is refused under any non-empty allow-list).
- **Sibling.** `mycelium-stem --library <url>` / `--manifest-source <url>` go through the same constructor.

## R19 — list-attribute-keys (their: Low) — CONFIRMED · LOW

- **Code.** `tools.rs:220`: `format!("{} = {}\n", k.as_ref(), toml_value(v))` — the attribute key verbatim in a TOML
  key position. Keys are an unrestricted `BTreeMap<String, _>` (`src/capability_config.rs:818`), so a quoted key with a
  space or dot is accepted at publish. Cause exact. The signed row is unaffected; only the rendering is wrong.
- **Critique.** Priority fair. `list` output is for reading and review; it is not a publishable description (no
  `bytes` field) and the multi-entry form is blank-line-joined blocks, not one TOML document. The dotted case is the
  one that matters to a reviewer: `"service.region"` reads back as a different attribute.
- **Sibling (same function).** Every string is rendered with Rust `{:?}` (`tools.rs:185-193, 208, 214, 216`), which is
  not TOML escaping: a control character becomes `\u{1b}`, invalid TOML; a non-finite float renders `NaN`/`inf` where
  TOML wants `nan`. `list_store` uses the same renderer.

## R19 — r13-08-extension (their: Low, addendum) — CONFIRMED · LOW · adds nothing new

- **Code.** `object_store_source.rs:258-262`: `if len == 0 { return Ok(Some(Bytes::new())) }` before the backend is
  consulted. Identical early returns at `http_source.rs:313` and `mesh_source.rs:196`. Contract at
  `http_source.rs:58-61` gives `Ok(None)` to a miss.
- **What it adds.** Nothing beyond the earlier validation: one line in one adapter, already confirmed; "file and
  memory" are two upstream backends behind that same line, not two implementations. Useful only as two more
  acceptance cases.
- **Reach.** No in-tree caller passes `len == 0`: `hash_matches` uses `chunk.max(1)` inside `off < total`
  (`object_store_source.rs:212-214`); disk staging and the runtime ask for `want > 0` after a size lookup
  (`http_source.rs:457`, `runtime.rs:861`). Only an external caller of the public trait sees it.

---

## Not verified
- None of the reviewer's measured outputs (exit codes, counter values, provider counts) were reproduced; all verdicts
  are from reading the code paths their fixtures call.
- R19 publish retry on a **running** fleet (librarian republish of the un-accepted row; whether a live primary is
  demoted) — inferred from `Manifest::diff`, not traced to the end, not run.
- Whether the delayed-marker schedule can occur over real gossip, and how often.
- The gateway publish route's behaviour on a re-publish of an accepted proposal.
- The published v2.40.0 binaries' feature set was taken from `release.yml`, not inspected.
