#!/usr/bin/env bash
# Local nightly scale-suite runner for macOS / Apple Silicon (Option B — no GitHub runner).
# Fired by a launchd LaunchAgent (scripts/launchd/com.mycelium.scale-nightly.plist), or run
# by hand. Starts Colima if Docker isn't reachable, runs the scale suites, tees each to a
# timestamped log, appends one result line per suite to a local CSV, and always tears the
# clusters down. Docker Desktop is deliberately NOT used — it needs a GUI session; Colima is
# headless and works unattended (the schedule itself runs at 08:00, when the operator is
# present — the Local Network grant for bare CLI tools under launchd is session-scoped).
#
#   scripts/scale-nightly-local.sh            # all three suites
#   scripts/scale-nightly-local.sh resilience # one suite: all|scale|resilience|entries
#
# Results land in $MYCELIUM_SCALE_RESULTS (default ~/mycelium-scale-results): per-suite logs
# plus results.csv (timestamp,suite,exit_code,result,note,log).

set -uo pipefail

# launchd runs with a minimal PATH — put Homebrew (arm64), cargo, and system bins on it.
export PATH="/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:${HOME}/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin"

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RESULTS="${MYCELIUM_SCALE_RESULTS:-${HOME}/mycelium-scale-results}"
STAMP="$(date +%Y%m%d-%H%M%S)"
SUITE="${1:-all}"
CSV="${RESULTS}/results.csv"

mkdir -p "${RESULTS}"
cd "${REPO}"

log() { printf '%s  %s\n' "$(date +%H:%M:%S)" "$*"; }

# Operator post-run hook. The Colima restarts below stop EVERY container on this machine, not only
# the scale clusters, so an operator with other local stacks can have them brought back when the run
# ends. Set MYCELIUM_NIGHTLY_POST_HOOK to an executable, or install one at the default path; absent,
# nothing runs. It runs on every exit (an abort included), after the teardown, and its failure is
# logged, never fatal. It is the operator's script: this runner passes it nothing and reads nothing back.
POST_HOOK="${MYCELIUM_NIGHTLY_POST_HOOK:-${HOME}/.config/mycelium/nightly-post-hook}"
run_post_hook() {
  [ -x "${POST_HOOK}" ] || return 0
  log "Running the post-run hook ${POST_HOOK}…"
  "${POST_HOOK}" || log "post-run hook failed (rc=$?): ${POST_HOOK}"
}
trap run_post_hook EXIT

# Keep this runner checkout current with the committed state (best-effort — if the box is offline
# or git auth isn't available to the background session, just run whatever is checked out).
# Say WHY a pull didn't happen: a dirty checkout aborts `--ff-only` silently, and for 17 days
# (2026-08-17 → 09-03) that read as "offline" in this log while the nightly tested a stale HEAD.
if [ -n "$(git -C "${REPO}" status --porcelain)" ]; then
  log "git pull skipped: runner checkout has LOCAL CHANGES — running stale HEAD $(git -C "${REPO}" rev-parse --short HEAD)"
elif git -C "${REPO}" pull --ff-only >/dev/null 2>&1; then
  log "runner checkout updated to $(git -C "${REPO}" rev-parse --short HEAD)"
else
  log "git pull failed (offline / auth / diverged) — running current checkout $(git -C "${REPO}" rev-parse --short HEAD)"
fi

# ── Docker runtime (Colima; headless, unlike Docker Desktop) ────────────────────────────────
# A 100-node run saturates the VM's conntrack/iptables; the documented remedy is to restart the VM
# between rounds (docs/wiki/dev/testing/scale-tests.md) — otherwise the daemon can go unreachable and
# the *next* suite fails to even start ("Cannot connect to the Docker daemon", make Error 1). So we
# bring Colima up once, then hand each SUBSEQUENT suite a freshly-restarted VM.
# --disk applies only when Colima creates its VM (a disk can grow, never shrink); 120 matches this box's VM.
COLIMA_ARGS="--cpu 8 --memory 16 --disk 120"
DOCKER_UP=0
wait_docker() { local i; for i in $(seq 1 45); do docker info >/dev/null 2>&1 && return 0; sleep 2; done; return 1; }
ensure_docker() {   # arg "fresh" ⇒ restart the VM to clear between-round fatigue
  if [ "${1:-}" = "fresh" ] && [ "${DOCKER_UP}" = "1" ]; then
    log "Restarting Colima for a clean VM (clears between-round conntrack/iptables fatigue)…"
    colima restart >/dev/null 2>&1 || colima start ${COLIMA_ARGS} >/dev/null 2>&1
  elif ! docker info >/dev/null 2>&1; then
    log "Starting Colima (${COLIMA_ARGS})…"
    colima start ${COLIMA_ARGS} >/dev/null 2>&1 || true
  fi
  docker context use colima >/dev/null 2>&1 || true
  if ! wait_docker; then
    # Colima can wedge in a "Running-but-broken" state (empty runtime/address) after a heavy round
    # or the box sleeping — `colima start` then no-ops ("already running, ignoring") and never
    # recovers. A forced stop+start is the only fix; escalate to it before giving up.
    log "Docker still unreachable — force-recovering Colima (stop -f + start)…"
    colima stop -f >/dev/null 2>&1 || true
    colima start ${COLIMA_ARGS} >/dev/null 2>&1 || true
    docker context use colima >/dev/null 2>&1 || true
    wait_docker || { log "Docker unreachable after force-recover — aborting"; exit 1; }
  fi
  DOCKER_UP=1
}

# CSV header once.
[ -f "${CSV}" ] || echo "timestamp,suite,exit_code,result,note,log" > "${CSV}"

run_suite() {
  local name="$1" target="$2"
  local logf="${RESULTS}/${STAMP}-${name}.log"
  log "▶ ${name}  (make ${target}) → ${logf}"
  make "${target}" >"${logf}" 2>&1
  local rc=$?
  local result; [ "${rc}" -eq 0 ] && result=PASS || result=FAIL
  # Best-effort: pull a formation/summary hint from the log for the CSV note column.
  local note
  note="$(grep -aoiE 'formed [0-9]+/[0-9]+|[0-9]+/[0-9]+ nodes|converged|integrity|PASS|FAIL' "${logf}" | tail -1 | tr ',' ' ')"
  echo "${STAMP},${name},${rc},${result},${note:-},${logf}" >> "${CSV}"
  log "  ${name} → ${result} (rc=${rc})"
}

case "${SUITE}" in
  all)        SUITES="scale resilience entries" ;;
  scale)      SUITES="scale" ;;
  resilience) SUITES="resilience" ;;
  entries)    SUITES="entries" ;;
  *) log "unknown suite '${SUITE}' — use: all|scale|resilience|entries"; exit 2 ;;
esac

FIRST=1
for s in ${SUITES}; do
  # First suite: bring Docker up. Subsequent suites: restart the VM first (clears the 100-node
  # conntrack/iptables fatigue that otherwise leaves the daemon unreachable).
  [ "${FIRST}" = 1 ] && ensure_docker || ensure_docker fresh
  FIRST=0
  case "${s}" in
    scale)      run_suite scale      test-scale ;;
    resilience) run_suite resilience test-scale-resilience ;;
    entries)    run_suite entries    test-scale-entries ;;
  esac
done

# Always leave the box clean (the make targets clean on success; this catches a mid-run abort).
log "Tearing down any leftover clusters…"
make test-scale-clean test-scale-resilience-clean test-scale-entries-clean >/dev/null 2>&1 || true

log "Done. Results appended to ${CSV}"
