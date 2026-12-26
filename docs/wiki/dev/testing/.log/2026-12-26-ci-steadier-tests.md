## [2026-12-26] ingest | Ten unreliable tests and CI steps: what was wrong in each

Reproduced on `main` at 8f7d25f4 before each fix, by forcing the order where the failure is rare.

- **#1189, the coverage job's self-test.** Two cases gave stubs 5 s of real time. With stubs that take 3 s to start, both
  failed. The script now runs on a clock that only its own sleeps move, and the cases count polls exactly. Four planted
  faults (no sleep, listing asked once, log asked once, a longer wait) each fail a case.
- **#1190, the confined-fleet job.** Calico's v3.28.2 manifest is in `tests/confined-fleet/calico-v3.28.2/` with its
  digest, checked before a cluster is made. No Docker daemon was running here, so the cluster run is CI's to show.
- **#1185, the minted-again grant request.** A background write took the tick the test had pushed the clock to. The door
  asks `SpentDecisions::mint_tick`, which a test answers. A write forced in between: 0 of 3 before, 3 of 3 after.
- **#1132, the late joiner.** Not a rollback. Its health tick, 10 s by default, is what pulls the records, and the test
  allowed 10 s. Two orders read `Unknown`: the first pull's answer lost (0 of 3), and a first tick drawn before the
  peer was known (3 of 4). The nodes tick every second now (3 of 3 and 4 of 4).
- **#1113, the forced drop.** The hypothesis on the issue holds: the record, taken out of a store, came back. A late copy
  forced: 0 of 3. The lag is now held by a frame filter on the two nodes.
- **#882 and #877, contended decisions: the product, not the tests.** Proposers pre-empt one another through all three
  ballots and answer `Timeout` with time to spare and no message lost. Three members electing at once do it in 59 and 60
  of 60 rounds (`members_that_elect_at_once_run_out_of_ballots`, ignored). The lock race failed 1 of 20 under load, 0 of
  65 plain, in the same way. The engine change is decided on #877 and not built. The overlay job had kept no logs of a
  failure; it does now.
- **#1117, forgeries sent once.** With every send taken out, two of the old tests still passed; each converted test then
  fails at its receipt. Two sites are left: `by_default_a_poisoned_identity_key_does_not_sign_for_a_legacy_certificate_node`
  and `rotation_does_not_launder_a_poisoned_key_into_live_trust_on_a_legacy_certificate`, which the fleet-CA work
  rewrites and deletes. In the rewritten one the peer trusts no key of the victim, and there the reader does not mark the
  nonce, so the seen-set will not serve as its receipt.
- **#925, who refused the revoked mandate.** A gateway that lets the mandated call through: the old test passed 2 of 2,
  the new one fails 2 of 2, on the journal's (provider decisions, gateway permits, gateway refusals).
- **#809, the marker wait.** Only `run_client_grant.mjs` had the gap: its gateway is not the node that prints `ready`. The
  Eve demo's and the Strands nodes print `ready` once they hold every marker; scenario 09 repeats its call; in scenario
  12 node-b serves the skill itself, so the door always has a provider. For the same reason scenario 12 does not
  show the cross-node call its header claims.
- **Found on the way:** `junk_revocation_records_keep_a_fold_bounded` bounded a fold's cost by 250 ms of wall clock, and
  failed once under load (280 ms). It now counts the certificates the fold asks about, cached ones included. Counting
  chain checks would have shown nothing: the junk is one certificate many times over, checked once with or without the cap.
- **`check-kv-namespaces.sh --self-test`** said once that a name was missing which its own output held: `printf | grep -q`
  under `pipefail`. Fixed there, in `check-release-blockers.sh`'s self-test, in `ops-console-render.sh`, and in
  `ci-retest.sh`, whose crash check could have read a crashed test binary as none. The smoke scripts of the companions and
  a few CI steps have the same shape and are left.

Each changed test then passed 20 of 20 plain and 20 of 20 with 16 busy loops on 12 cores (load average up to 142).

Pages: `testing.md` (three new sections, the receipts paragraph), `cluster-suites.md`, `docs/features/test-faults.md`,
`docs/plans/post-360-hardening.md` §3.6.
