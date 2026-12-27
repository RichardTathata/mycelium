# Docker cluster suites — the CI-gated cross-node tests

↑ [testing](testing.md) · sibling: [scale-tests](scale-tests.md)

The two multi-container suites cover what in-process tests structurally cannot: real TCP,
anti-entropy over a Docker bridge, container restarts, late joiners, and cross-node RPC under
genuine network latency. **Both are CI-gated since 2026-07-10** (`.github/workflows/
cluster-suites.yml`) — wiring them into CI is what surfaced five substrate/companion defects
in one week (#149 exact-once, #150 flood-relay + spurious-promotion split-brain, #159
succession data loss, #160 restart AddrInUse panic). None were reproducible on fast local
hardware alone.

## The suites

| Suite | Command | Shape | Covers |
|---|---|---|---|
| Integration | `make test` | 4 nodes (a, b, late-joiner c, mgmt) + runner | 13 scenarios: KV convergence/persistence, restarts, signals, capabilities, scatter-gather, AFN, prompt skills, tuple space (`tests/integration/scenarios/`) |
| Overlay | `make test-overlay` | 3 nodes + runner | S11 task auction (exact-once), S12 leader election + consensus config, S13 shared reasoning log (`tests/overlay/`) |

Note the trap that cost a day: **overlay "S13" (shared log) and integration scenario 13
(tuple space) are different tests.** Execution evidence must name the suite that tests the
claim (calibration ledger, 2026-07-10).

## The CI gate (`cluster-suites.yml`)

- Runs on substrate PRs (path-filtered: `src/`, the crates, harnesses, `docker/`, the demo),
  merges to main (same filter — docs-only pushes skip), nightly 05:00 UTC, and
  `workflow_dispatch`.
- **No retries, by design.** A red gate is signal; both historic flakes were real bugs fixed
  at the substrate layer, not papered over (#155/#158). Do not add retry loops to make it
  green — diagnose (the harness self-diagnoses, below).
- **Every case is observed** (verification policy rule 3): each job first lists its suite's cases with no
  Docker (`run.sh --list`, `run.py --list`, `run_federation.sh --list`, `test-confined-fleet.sh --list`,
  `make -s list-stem-examples`), each case prints `@@case@@ <suite>::<case>` as it starts, and the
  `case-coverage` job fails on a listed case that never did, or on a job whose named listing is missing or
  empty — [verification-policy](verification-policy.md).
- The 100-node **scale** suites run separately: `.github/workflows/scale-nightly.yml`,
  nightly 06:00 UTC on a **self-hosted** runner labelled `mycelium-scale` (hosted 2-core
  runners hit the Docker-bridge iptables ceiling ~50 nodes — [scale-tests](scale-tests.md)).

A pull request's newer commit cancels its older run of this workflow, and `case-coverage` does not start in a
cancelled run ([testing.md](testing.md), *A pull request's older CI run is cancelled by its newer one*, 2026-12-15).

### docker.io pulls go through a mirror (2026-12-16)

Hosted runners pull anonymously from shared IPs, and Docker Hub throttles them: PR #1003's Docker jobs failed with
429 *too many failed login attempts* on `alpine:3.19` and `kindest/node`. Each Docker job (the five here and
`ci.yml`'s `wasm-host`, which runs `adobe/s3mock`) runs `.github/actions/docker-hub-mirror` before its first pull. It
adds `mirror.gcr.io` (Google's public pull-through cache, no credential) to the daemon's `registry-mirrors` (existing
mirrors keep their order), turns on the daemon's debug log, restarts the daemon, prints `Registry Mirrors` and fails if
the mirror is absent. It then pulls a canary straight from the mirror (`mirror.gcr.io/library/alpine:3.19`, no
fallback), so an unreachable mirror is named by a `::warning::` (not a failure: the pulls still fall back). The daemon falls back to Docker Hub on any mirror miss or
error, so the mirror can only remove failures.

**Reading a run.** Configured: the action's step prints `Registry Mirrors (docker info): ["https://mirror.gcr.io/"]`
and `canary pulled from the mirror: …`. Used: each job's last step (the same action, `evidence: 'true'`, `if:
always()`) prints `docker.io pulls via the mirror: N daemon log line(s) name mirror.gcr.io` and up to 20 of those
journal lines, counted after a journal cursor taken after the canary so its own lines are excluded (with no cursor the
line says `cursor missing; count includes the canary`). The confined-fleet log prints the same count per
kind node (`== <node>: docker.io pulls via the mirror: N containerd log line(s) name mirror.gcr.io`), from the node
containerd's debug log, which `tests/confined-fleet/kind.yaml` turns on; that count is a hint, not a pull count, since
containerd also names the host in config-load and resolve lines. **Known limit:** whether the daemon names the
registry host at debug level depends on its image store; with the containerd image store it may not, and a zero
count then shows only that the mirror was configured and served the canary, not that each pull used it. The step
warns on zero rather than failing.

The daemon mirror covers what the daemon pulls: `docker run`/`pull`, compose's pulls, and `docker build` / compose
builds on the default builder (dockerd's embedded BuildKit reads the daemon's mirrors). A pull by digest is still
verified against its digest. **Unpinned tags** (`adobe/s3mock:latest`, `ollama/ollama:latest`, `alpine:3.19`,
`rust:1.88-slim` and the like) now resolve at the mirror's cache first and may lag Docker Hub; this change pins
nothing new.

| Puller | Covered how |
|---|---|
| kind's node image (`kindest/node`) | The host daemon pulls it: covered. |
| The kind node's own containerd (Calico's three `docker.io/calico/*` images, `busybox`, `curlimages/curl`) | `scripts/test-confined-fleet.sh` writes `certs.d/docker.io/hosts.toml` in each node from `DOCKER_IO_MIRROR`, which the action exports, and fails if kind lists no nodes; `tests/confined-fleet/kind.yaml` sets containerd's `config_path` for older node images. |
| `release.yml` (tag pushes, dispatch, and pull requests touching `docker/Dockerfile.node`, `src/main.rs`, the stem's binaries or the workflow) | Its `linux` job carries the action's configuring half inline (`scripts/check-release-workflow.py` admits only SHA-pinned actions it knows; it may not write `$GITHUB_ENV` or use `if: always()`, so no `DOCKER_IO_MIRROR` and no evidence step), before `docker/setup-buildx-action`: the daemon then pulls the builder image and the smoke's `debian:bookworm-slim@sha256:…` through the mirror, and the canary is that smoke image by digest (`timeout 120`, a warning on failure). The `docker-container` builder pulls `Dockerfile.node`'s `# syntax=` frontend and digest-pinned bases itself and does not read the daemon's mirrors, so `buildkitd-config-inline` gives it `[registry."docker.io"] mirrors = ["mirror.gcr.io"]`: BuildKit lists the mirror before `registry-1.docker.io` and containerd's resolver moves to the next host on an error or error status. The builder image is pinned (`driver-opts: image=moby/buildkit:v0.35.2@sha256:…`, not buildx's default tag `buildx-stable-1`), so every image the job pulls is pinned by digest; BuildKit's provenance records each source by its Dockerfile reference, not the mirror host. The builder grants no `security.insecure`: `buildkitd-flags: --allow-insecure-entitlement network.host`, since an empty value falls back to setup-buildx's default (both `security.insecure` and `network.host`) and buildx adds `network.host` whenever none is named. The checker's `builder` rule holds setup-buildx's `with:` to exactly those three keys and values and the daemon step to the action's mirror URL (2026-12-17). A pull request touching the workflow runs it as a dry run, which builds, smokes and attests but pushes nothing; the by-digest image push is first exercised with the mirror by the next tag. |
| A job `container:` (`one-hour.yml`'s `python:3.12-slim-bookworm`) | **Not covered**: it is pulled before any step runs. |
| `scale-nightly.yml` | Self-hosted runner, its own IP: not affected. |

**What a suite installs is in the repository, with its digest.** The confined-fleet test applied Calico's manifest straight
from another project's host, and a 503 there failed the job before any test ran (#1190). The manifest is now in
`tests/confined-fleet/calico-v3.28.2/`, unchanged, and `scripts/test-confined-fleet.sh` refuses to start if it does not
match its digest. Its images are still pulled. Where `kind` is not installed (CI's runner has it), the script also
downloads that binary, once and with no digest check.

Images not in the mirror's cache still come from Docker Hub, anonymously; if that becomes the failure, the remaining
fix is a `docker/login-action` step with a Docker Hub token, which needs a credential the maintainer creates.

## Harness diagnostics (a red gate names its own cause)

Added 2026-07-10 after a bare "FAIL" with empty stderr cost several diagnosis rounds:

- **ERR trap + errtrace** (`tests/integration/lib/helpers.sh`): every scenario runs
  `set -euo pipefail` with `curl -sf`, which dies silently — the trap prints
  `script:line: command exited N` for any unguarded failure (`if`/`&&`/`||`-guarded helper
  internals stay silent). `set -o errtrace` is load-bearing: without it the trap is NOT
  inherited by shell *functions*, so a curl inside a helper (e.g. `gw_kv_set`) still died
  silently — exactly the undiagnosable AFN failure (#161). Any new harness lib must set both.
- **Node-log dump**: `make test` dumps the last 200 log lines per node when the runner fails
  — this is what named the spurious-promotion split-brain and the AddrInUse panic directly.
- **Phase-0 data-plane barrier** (`tests/integration/run.sh`): health + mgmt visibility prove
  the control plane only; the barrier proves one KV round-trip in each direction (bounded
  60 s, warn-not-block) before scenarios run, so scenario windows measure convergence, not
  bring-up lag.
- **S13 take-loop instrumentation** (`13_tuple_space.sh`): each take reports iteration + HTTP
  code + body on failure (408 vs 5xx tell different stories). **The put loop beside it went
  uninstrumented until 2026-09-15** — it piped `curl -sf` into `jq` and so reported a lost put as
  `jq exited 28`, with no iteration, status or body. Instrumentation added to one loop is not
  instrumentation added to the scenario; check the siblings.
- **Truncate the `-o` body file before every request** (`13_tuple_space.sh`, 2026-09-15): curl
  leaves it untouched when no response arrives, so a failure report prints the *previous*
  iteration's body. The run that found this reported `take #9 ... body='{"id":8,…}'` — which reads
  as a wrong-id bug and was a timeout. A diagnostic that invents a second, fictional defect is
  worse than no diagnostic.
- **Client deadlines must outlive the callee's own budget** (2026-09-15): every single-shot
  assertion in S13 was set below the server-side budget of the call it made (5 s against a put
  whose worst case is 16 s; exactly 10 s against a take's 16 s), so a request frame lost to writer
  backoff surfaced as curl's impatience rather than the gateway's answer. Raising those is *not*
  the forbidden timeout-widening — see [testing](testing.md) §*A client deadline below the
  server's budget is a defect, not a flake* for the distinction and the check that precedes any
  deadline change.

## The operating lesson

A CPU-starved 2-core runner is a *feature*: it stretches timing windows (cap propagation,
TIME_WAIT, connection warmup) into ranges fast local hardware never exhibits. Every "hosted
CI is flaky" episode this suite has produced so far decomposed into a real defect — including the
2026-09-15 pair that went red at the v2.5.0 tag, where the defect was arithmetic in the scenario's
own deadlines and the merge it landed next to turned out to be a pure-insertion diff. Diagnose
from captured node logs, never from code-reading — four wrong hypotheses in the #150 arc were
each killed by data (full narrative: `.log/2026-07-09-connect-peer-s13.md`,
`.log/2026-07-10-spurious-promotion-s13.md` in [dev](../dev.md)'s log).
