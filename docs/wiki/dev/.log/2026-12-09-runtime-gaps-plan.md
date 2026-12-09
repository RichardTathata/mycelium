## [2026-12-09] ingest | three runtime-gap rows from a comparative reading

A comparative reading of Akka's published capabilities page against `main` at `867130c0` produced
[`docs/plans/runtime-gaps-2026-12-09.md`](../../../plans/runtime-gaps-2026-12-09.md) (agreed 2026-12-09 by delegation,
rev 0.1). Most of what the reading raised was already a *not yet shown* line on `what-is-proven.md`; three items are new
work, rows RG1–RG3. Nothing was built or run.

- **RG1, disaster recovery for an electorate that lost its majority — a design row.** Durable point: a minority cannot
  promise what the lost majority decided, so ordinary consensus cannot authorise its own repair (retirement: a
  strict-majority decision on `electorate/{g}/retire`, §8.3; supersession: `check_genesis`, §8.4). The
  repair is an operator's signed imposition, adopted only under a configured authority, with the former members on the
  removal ledger and what may be lost stated in the record. The design note also decides whether a member restarted over
  an empty or older store moves from *warned* (`src/agent/acceptor_guard.rs`, `cons.acceptor_memory`) to *refused*.
- **RG2, a footprint and load measurement** on the published node with TLS, persistence and evidence recording on; no
  footprint claim enters a front door before the numbers. The benches are compiled in CI, never run.
- **RG3, one application under failure** (the pilot kit's food-bank domain), across independent nodes, with no new
  mechanism; each gap it finds becomes its own row.
- **Left out, recorded:** platform programmes (managed runtime, operator console, eval/model-lifecycle tooling, a
  workflow engine) — library, not platform. Durable workflows and entity ownership lifecycle: an open question for the
  maintainer.
- **Drift fixed toward the code** (review round 1): `what-is-proven.md`'s disaster-recovery row said an empty or older
  store is *not detected*. It now states the four cases from `src/agent/acceptor_guard.rs`: no `[persistence]` refused;
  an empty store warned once a committed genesis naming the member is known; an older store caught only by a peer's
  copy of its own record arriving above memory before a higher ballot (the slot withheld until the next start),
  otherwise not detected; nothing refuses the start. In `docs/design/consensus-electorate.md` the superseded pre-#605
  bullet of §8.5 is deleted, §8.5's migration bullet says #605 *warns* (not *refuses*) at start, and §8.3's "no
  empty-acceptor guard" is dated *before #605*. The unmeasured "~20 MB RSS" in
  `tests/integration/docker-compose.scale.yml` is marked unmeasured, pending RG2.
- **Touched:** the new plan, `docs/plans/README.md`, `what-is-proven.md` (two rows point at RG1 and RG2; the
  disaster-recovery row's hazard text corrected toward the code), `docs/design/consensus-electorate.md`,
  `tests/integration/docker-compose.scale.yml` (a comment), `CLAUDE.md` (one line under *Open elsewhere*).
