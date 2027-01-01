#!/usr/bin/env python3
"""The release workflow publishes only what it has verified, and only from a tag push (security-operations SO3).

WHY IT EXISTS
  `.github/workflows/release.yml` attests every asset and verifies each attestation before it attaches the asset to a
  Release or moves an image tag. A workflow change cannot be unit-tested, so this checks the file's shape instead. It
  is two things, and says which: an **allow-list** for the workflow's triggers, permissions, actions, step conditions,
  the `gh release` and `imagetools` commands, the env keys each level may set, the lines a verification step may run,
  publish's refusals and what the version step may write — anything there it does not know fails it, so a change to the publishing path is a change to this file too,
  made in the open; and a **deny-list** for the rest of a step's shell, which can do anything a shell can, so a
  publishing route it has no pattern for passes (KNOWN, below). Its first version checked a narrower shape and missed
  all seventeen of #827's review plants; its second missed thirteen of the re-review's fifteen; its third, sixteen of
  #830's review's nineteen (mostly the environment a verification runs in). Each is a self-test case.

THE RULES (each failure names its rule)
  triggers     `on:` is only `push` (of `v*` tags, nothing else), `pull_request` and `workflow_dispatch` — no
               `pull_request_target`, `workflow_run` or other privileged trigger.
  permissions  the top level is `permissions: {}`; every job states a mapping (never `write-all`/`read-all`);
               `id-token`/`attestations: write` only in a job that attests, and both there; `contents: write` only in
               `publish`; `packages: write` only in `linux` and `publish`.
  env          an allow-list per level: the workflow sets only `IMAGE`, `NODE_FEATURES`, `STEM_FEATURES`; a job only
               `VERSION`, `DRY_RUN`, `GH_TOKEN`, `ATTEST`; a step only `BUNDLE_*`, `DIGEST_*` and `LATEST`. So no
               `PATH`, `BASH_ENV`, `ENV`, `LD_*`, `GITHUB_*`, `GIT_*` or `GH_*` (a fake `gh`, a stub sourced into the
               verification script, another run's identity) and no step-level `VERSION` or `IMAGE` (another subject).
               No step writes `$GITHUB_ENV` or `$GITHUB_PATH`, which would set the same for every later step.
  jobs         no job-level `uses:` (reusable workflows); no `continue-on-error` anywhere.
  timeout      every job states `timeout-minutes`, a whole number from 1 to TIMEOUT_CEILING (120), so a stalled
               runner (a hung `apt-get` held v2.43.0's Linux aarch64 build for GitHub's 6-hour default) fails within
               the hour or two and can be re-run, not after six. The slowest builds seen: macOS 39 minutes, Linux 20.
  conditions   a job- or step-level `if:` is one of the few this workflow uses, where it uses it (`publish` runs only
               on `dry_run == 'false'`; its steps have no condition at all).
  pinned       every step `uses:` is a known action at a full 40-hex SHA; every checkout sets
               `persist-credentials: false`.
  dry-run      `version`'s only writes to GITHUB_OUTPUT are `version=$tag`, `dry_run=false`, `version=$crate`,
               `dry_run=true`, in that order, the first two inside `if [[ "${GITHUB_EVENT_NAME}" == "push" &&
               "${GITHUB_REF_TYPE}" == "tag" ]]` and after the tag's ancestry check, which is exactly `origin/main` and
               `origin/release-*` and is acted on; `publish`'s first step refuses again by itself anything but a push
               of the tag, and a tag that no longer points at GITHUB_SHA — each refusal checked as its exact line.
  shell        no `|| true`, `|| :`, `set +e`, `curl`, `wget`, `gh api`, `uploads.github.com`, `docker push` or
               registry tool (`crane`, `oras`, `skopeo`, `regctl`), `buildx create`, `buildx use` or `--builder` (a
               builder the `builder` rule does not hold) in any step; every `||` ends `{ …; exit 1; }`
               with no other `exit` or `return` in the block, so no guard is made non-fatal; a script under
               `scripts/` is named only as the command a line starts with, or in the two `release-is-latest.py`
               lines, so no step rewrites one before it runs; lines joined across `\\` and comments dropped before any matching, so a
               verification in a comment is no verification.
  verify       a verification is a line that is exactly `scripts/verify-release-attestation.sh <mode> …`, nothing
               chained to it, and the script is named nowhere else; a step that verifies files or images runs only
               `set -euo pipefail`, `cp "$BUNDLE_…" "bundle/mycelium-$VERSION….sigstore.json"` and verification lines
               (no `exit`, no `if`); every `actions/attest` is followed in its job by the matching verification. The
               files attestation's subjects are exactly the tarballs, `seeds-lookup.wasm` and `SHA256SUMS`; the three image attestations
               are `attest-amd64`, `attest-arm64`, `attest-index`, each of its own digest; the image verification
               names the amd64, arm64 and index digests once each, each with its own bundle, each from its own step's
               output.
  component    `bundle` needs the job `component`, which has `contents: read` only and runs exactly the component's
               `build.sh --check`: the sample component is built again before its sum is signed.
  upload       `gh release create` names no asset; `gh release upload` names exactly the four verified globs, after
               `… assets` in the same step and after the files' and every image's verification; nothing else
               publishes (gh release and imagetools only in `publish`; `buildx build` only in `linux`; a push —
               `push=true`, `--push`, `type=registry` — only in `linux`, and only by digest, with no tag).
  tags         `publish` tags the image exactly three times, each with one `-t`: `sha-$GITHUB_SHA` from the two
               per-arch digests before any attestation; `$VERSION` from the verified digest after the images verify;
               `latest` from the verified digest in the job's last step, after the upload. `:latest` appears nowhere else.
  latest       `latest` moves only for the highest `vX.Y.Z` (maintainer, 2026-11-22): `publish` has one step
               `highest`, before the Release, that runs exactly `git ls-remote --tags origin 'refs/tags/v*' |
               scripts/release-is-latest.py "$VERSION"` into its output; `gh release create` passes exactly
               `--latest="$LATEST"` and the step that moves `:latest` first leaves (`exit 0`) unless `$LATEST` is
               `true`, both with `LATEST` from that output, then asks the remote again and leaves unless it still
               answers `true` (a higher tag pushed during the run).
  builder      docker.io pulls go through the mirror `.github/actions/docker-hub-mirror` names (its `mirror` input's
               default), Docker Hub the fallback: `linux` has the daemon step (`DAEMON_MIRROR_STEP`) before
               `docker/setup-buildx-action`, its lines exactly DAEMON_LINES (merging exactly that URL with `jq --arg m
               <url>`, nothing after that rewrites daemon.json, and its canary any digest under that host); every `docker/setup-buildx-action` sets exactly `driver-opts`, `buildkitd-flags` and
               `buildkitd-config-inline` (no other driver or endpoint); its `buildkitd-flags` exactly
               `--allow-insecure-entitlement network.host` (BUILDKITD_FLAGS: left empty, the action grants
               `security.insecure` too, and with no entitlement at all buildx adds `network.host` itself); its `driver-opts` exactly
               `image=moby/buildkit:<tag>@sha256:<64 hex>` (the builder image by digest, since its pull now resolves at
               the mirror first), and its inline config, read as TOML, exactly `[registry."docker.io"] mirrors =
               ["<host>"]` — no other registry, no `http` or `insecure`.

KNOWN (shell this does not catch; each sits behind the run-time refusals, the `publish` job's `if:` and the
`release-tags` ruleset, and is answered by review)
  HTTP from an interpreter (`python3 -c 'urllib…'`, `node -e 'fetch…'`); a command reached through indirection (`G="gh
  release"; $G upload …`, `eval`, `sh -c`, an encoded string); anything else a shell can do with `GH_TOKEN` or the
  registry login, outside the commands and lines the allow-lists above name — a file written somewhere a later
  command reads (a git config, `~/.docker/config.json`, `~/.config/gh`), say, rather than through `env:` or under
  `scripts/`.

USAGE
  scripts/with-pyyaml.sh scripts/check-release-workflow.py              # check the workflow
  scripts/with-pyyaml.sh scripts/check-release-workflow.py --self-test  # and each planted fault fails it
"""
import copy
import tomllib
import re
import shlex
import sys
from pathlib import Path

import yaml

WORKFLOW = Path(__file__).resolve().parent.parent / ".github/workflows/release.yml"
MIRROR_ACTION = Path(__file__).resolve().parent.parent / ".github/actions/docker-hub-mirror/action.yml"
DAEMON_MIRROR_STEP = "Point the Docker daemon at the docker.io mirror"
# The daemon step's logical lines, exactly ({url} and {host} from the action's mirror; the canary is any digest under
# that host), so no later line can rewrite daemon.json or the mirror.
DAEMON_LINES = [
    "set -euo pipefail", "f=/etc/docker/daemon.json", "cur='{{}}'",
    'if sudo test -s "$f"; then cur=$(sudo cat "$f"); fi',
    "jq --arg m {url} '.\"registry-mirrors\" = ((.\"registry-mirrors\" // []) | if index([$m]) then . else . + [$m] end)'"
    ' <<<"$cur" | sudo tee "$f.new" >/dev/null',
    'sudo mv "$f.new" "$f"', 'echo "daemon.json:"; sudo cat "$f"', "sudo systemctl restart docker",
    "mirrors=$(docker info --format '{{{{json .RegistryConfig.Mirrors}}}}')",
    'echo "Registry Mirrors (docker info): $mirrors"', 'if ! grep -qF {host} <<<"$mirrors"; then',
    'echo "::error::the Docker daemon did not take the docker.io mirror {url}"', "exit 1", "fi",
    None,  # canary={host}/library/<name>@sha256:<64 hex>
    'if timeout 120 docker pull -q "$canary"; then', 'echo "canary pulled from the mirror: $canary"', "else",
    'echo "::warning::the docker.io mirror did not serve the canary $canary; pulls fall back to Docker Hub"', "fi"]
BUILDX_WITH = {"driver-opts", "buildkitd-flags", "buildkitd-config-inline"}
# The narrowest builder buildx makes. setup-buildx-action (src/context.ts:61-65 at the pinned SHA) passes its default
# `--allow-insecure-entitlement security.insecure --allow-insecure-entitlement network.host` whenever the input is empty;
# buildx (builder/builder.go:759-763, v0.39.1) adds `network.host` whenever no entitlement is named. So this value is the
# only one that grants neither security.insecure nor anything beyond what buildx forces.
BUILDKITD_FLAGS = "--allow-insecure-entitlement network.host"
BUILDKIT_IMAGE = re.compile(r"^image=moby/buildkit:v[0-9][\w.-]*@sha256:[0-9a-f]{64}$")
SHA = re.compile(r"^([\w.-]+/[\w.-]+)@[0-9a-f]{40}$")
ACTIONS = {"actions/checkout", "actions/upload-artifact", "actions/download-artifact", "actions/attest",
           "docker/login-action", "docker/setup-buildx-action", "dtolnay/rust-toolchain", "Swatinem/rust-cache"}
DRY = "needs.version.outputs.dry_run == 'false'"
# Where each condition may stand: (job, level) -> allowed `if:` values. A job or step not listed has none.
CONDITIONS = {("publish", "job"): {DRY}, ("linux", "step"): {DRY},
              ("bundle", "step"): {"env.ATTEST == 'true'", "env.ATTEST != 'true'"}}
UPLOADABLE = {"bundle/mycelium-*.tar.gz", "bundle/seeds-lookup.wasm", "bundle/SHA256SUMS", "bundle/*.sigstore.json"}
VERIFY = re.compile(r'^scripts/verify-release-attestation\.sh (files|image|assets) [^|;&]+$')
FORBIDDEN = [(r"\|\|\s*(true|:)(\s|$)", "a failure swallowed by `|| true`"), (r"\bset\s+\+e\b", "`set +e`"),
             (r"\bcurl\b", "curl"), (r"\bwget\b", "wget"), (r"\bgh\s+api\b", "`gh api`"),
             (r"uploads\.github\.com", "a direct upload"), (r"\bdocker\s+push\b", "`docker push`"),
             (r"\b(crane|oras|skopeo|regctl)\b", "a registry tool"),
             # A builder made or chosen in shell would bypass the `builder` rule's setup-buildx inputs.
             (r"\bbuildx\s+(create|use)\b", "a buildx builder made or switched in shell"),
             (r"(^|\s)--builder(\s|=|$)", "`--builder`, a build on a builder the `builder` rule does not hold")]
SIGNING = {"id-token", "attestations"}
ATTEST_EXPR = ("${{ ((github.event_name == 'push' && github.ref_type == 'tag') || (github.event_name == 'workflow_dispatch'"
               " && github.ref_type != 'tag') || (github.event_name == 'pull_request' && github.event.pull_request.head"
               ".repo.full_name == github.repository && github.actor != 'dependabot[bot]')) && 'true' || 'false' }}")
TRIGGER_GUARD = '[[ "${GITHUB_EVENT_NAME}" == "push" && "${GITHUB_REF_TYPE}" == "tag" ]]'
# The version step's only writes to GITHUB_OUTPUT, in this order: the tag branch's two, then the dry run's two.
VERSION_OUTPUTS = ['echo "version=$tag" >> "$GITHUB_OUTPUT"', 'echo "dry_run=false" >> "$GITHUB_OUTPUT"',
                   'echo "version=$crate" >> "$GITHUB_OUTPUT"', 'echo "dry_run=true" >> "$GITHUB_OUTPUT"']
ANCESTRY = ["for b in $(git for-each-ref --format='%(refname)' refs/remotes/origin/main 'refs/remotes/origin/release-*'); do",
            'if git merge-base --is-ancestor "$GITHUB_SHA" "$b"; then on_line="$b"; break; fi', "done"]
# A step that verifies files or images runs these lines and nothing else (no `exit`, no `if`, no other command).
VERIFY_STEP_LINE = re.compile(r'^(set -euo pipefail|cp "\$BUNDLE_(PATH|AMD64|ARM64|INDEX)" '
                              r'"bundle/mycelium-\$VERSION(-image-(amd64|arm64|index))?\.sigstore\.json")$')
FILES_SUBJECTS = ["bundle/mycelium-*.tar.gz", "bundle/seeds-lookup.wasm", "bundle/SHA256SUMS"]
ARCHES = ("amd64", "arm64", "index")
COMPONENT_CHECK = "bash mycelium-wasm-host/tests/fixtures/seeds-lookup-component/build.sh --check"
# The image verification: each bundle copied from its own attestation, verified against its own digest, once each.
IMAGE_ENV = {**{f"BUNDLE_{a.upper()}": f"${{{{ steps.attest-{a}.outputs.bundle-path }}}}" for a in ARCHES},
             **{f"DIGEST_{a.upper()}": f"${{{{ steps.index.outputs.{a} }}}}" for a in ARCHES}}
IMAGE_LINES = sorted([f'cp "$BUNDLE_{a.upper()}" "bundle/mycelium-$VERSION-image-{a}.sigstore.json"' for a in ARCHES]
                     + [f'scripts/verify-release-attestation.sh image "bundle/mycelium-$VERSION-image-{a}.sigstore.json"'
                        f' "$IMAGE@$DIGEST_{a.upper()}"' for a in ARCHES])
# `latest` moves only for the highest vX.Y.Z (scripts/release-is-latest.py; maintainer, 2026-11-22).
HIGHEST = ["set -euo pipefail",
           "latest=$(git ls-remote --tags origin 'refs/tags/v*' | scripts/release-is-latest.py \"$VERSION\")",
           'echo "latest=$latest" >> "$GITHUB_OUTPUT"']
LATEST_ENV = "${{ steps.highest.outputs.latest }}"
LATEST_GUARD = 'if [ "$LATEST" != "true" ]; then'
# An env key that would change what the runner, git or gh believe about the run.
# The env keys each level may set; anything else fails (PATH, BASH_ENV, ENV, LD_*, GITHUB_*, GH_* aside from GH_TOKEN,
# and VERSION or IMAGE below the level that sets them, are what a fake `gh` or a different subject would need).
ENV_ALLOWED = {"workflow": {"IMAGE", "NODE_FEATURES", "STEM_FEATURES"},
               "job": {"VERSION", "DRY_RUN", "GH_TOKEN", "ATTEST"},
               "step": {"BUNDLE_PATH", "LATEST"} | {f"{p}_{a.upper()}" for p in ("BUNDLE", "DIGEST") for a in ARCHES}}
ENV_DANGER = re.compile(r"^(PATH|BASH_ENV|ENV|LD_.*|GITHUB_.*|RUNNER_.*|ACTIONS_.*|GIT_.*|GH_.*)$")
# The scripts a run line may name: each only as the exact lines below, or as the command that starts the line.
SCRIPT_LINES = {"latest=$(git ls-remote --tags origin 'refs/tags/v*' | scripts/release-is-latest.py \"$VERSION\")",
                "again=$(git ls-remote --tags origin 'refs/tags/v*' | scripts/release-is-latest.py \"$VERSION\")"}
# publish's first step: its refusals, as their exact lines.
PUBLISH_GUARDS = [
    '[ "$GITHUB_EVENT_NAME" = "push" ] || { echo "::error::only a tag push publishes; this is a $GITHUB_EVENT_NAME"; exit 1; }',
    '[ "$GITHUB_REF" = "refs/tags/$tag" ] || { echo "::error::run ref $GITHUB_REF is not refs/tags/$tag"; exit 1; }',
    'now=$(git rev-parse "refs/tags/$tag^{commit}")',
    '[ "$now" = "$GITHUB_SHA" ] || { echo "::error::$tag now points at $now, not $GITHUB_SHA, which this run built; the'
    ' re-pointed tag\'s own run publishes it"; exit 1; }']
LATEST_AGAIN = ["again=$(git ls-remote --tags origin 'refs/tags/v*' | scripts/release-is-latest.py \"$VERSION\")",
                'if [ "$again" != "true" ]; then']


def env_errors(where, level, env):
    E = []
    for k in env or {}:
        if str(k) not in ENV_ALLOWED[level]:
            why = "which changes what a shell, git or gh runs or believes" if ENV_DANGER.match(str(k)) else \
                f"not a key this workflow sets at the {level} level"
            E.append(f"env: {where} sets {k}, {why}")
    return E


def lines(run):
    """Logical lines: continuations joined, full-line comments and blanks dropped."""
    out, buf = [], ""
    for raw in (run or "").splitlines():
        s = raw.rstrip()
        if s.endswith("\\"):
            buf += s[:-1] + " "
            continue
        s = (buf + s).strip()
        buf = ""
        if s and not s.startswith("#"):
            out.append(s)
    if buf.strip():
        out.append(buf.strip())
    return out


def words(line):
    try:
        return shlex.split(line, comments=True)
    except ValueError:
        return line.split()


def writes(perms):
    return {k for k, v in perms.items() if v == "write"} if isinstance(perms, dict) else set()


TIMEOUT_CEILING = 120


def mirror_url():
    """The docker.io mirror the CI action configures: release.yml must name the same one."""
    return str(yaml.safe_load(MIRROR_ACTION.read_text())["inputs"]["mirror"]["default"]).rstrip("/")


def check_mirror(jobs, url):
    E = []
    host = re.sub(r"^https?://", "", url)
    for jn, job in jobs.items():
        for i, s in enumerate(job.get("steps") or []):
            if not str(s.get("uses", "")).startswith("docker/setup-buildx-action@"):
                continue
            w = s.get("with") or {}
            if set(w) != BUILDX_WITH:
                E.append(f"builder: {jn} step {i} (setup-buildx) sets {sorted(w)}, not exactly {sorted(BUILDX_WITH)}")
            if str(w.get("buildkitd-flags", "")).strip() != BUILDKITD_FLAGS:
                E.append(f"builder: {jn} step {i} (setup-buildx) buildkitd-flags {w.get('buildkitd-flags')!r} is not"
                         f" exactly {BUILDKITD_FLAGS!r} (empty restores the action's security.insecure)")
            if not BUILDKIT_IMAGE.match(str(w.get("driver-opts", "")).strip()):
                E.append(f"builder: {jn} step {i} (setup-buildx) driver-opts {w.get('driver-opts')!r} is not exactly"
                         " image=moby/buildkit:<tag>@sha256:<digest>")
            try:
                conf = tomllib.loads(str(w.get("buildkitd-config-inline", "")))
            except tomllib.TOMLDecodeError as e:
                conf = f"(not TOML: {e})"
            if conf != {"registry": {"docker.io": {"mirrors": [host]}}}:
                E.append(f"builder: {jn} step {i} (setup-buildx) buildkitd config is {conf!r}, not exactly"
                         f" [registry.\"docker.io\"] mirrors = [\"{host}\"]")
    steps = (jobs.get("linux") or {}).get("steps") or []
    names = [s.get("name") for s in steps]
    bx = [i for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("docker/setup-buildx-action@")]
    if DAEMON_MIRROR_STEP not in names:
        E.append(f"builder: linux has no step `{DAEMON_MIRROR_STEP}`")
    else:
        d = names.index(DAEMON_MIRROR_STEP)
        ls = lines(steps[d].get("run"))
        if bx and d > min(bx):
            E.append("builder: the daemon's mirror is set after setup-buildx, whose builder image the daemon pulls")
        if not any(f"jq --arg m {url} " in ln for ln in ls):
            E.append(f"builder: the daemon step does not merge exactly {url}, the mirror .github/actions/docker-hub-mirror names")
        if not any(ln.startswith(f"canary={host}/") for ln in ls):
            E.append(f"builder: the daemon step's canary is not pulled from {host}")
        want = [t.format(url=url, host=host) if t is not None else None for t in DAEMON_LINES]
        ls = [" ".join(ln.split()) for ln in ls]  # a `\\` continuation keeps the next line's indent
        canary = re.compile(rf"^canary={re.escape(host)}/library/[a-z0-9._-]+@sha256:[0-9a-f]{{64}}$")
        if len(ls) != len(want) or any(not (canary.match(g) if t is None else g == t) for g, t in zip(ls, want)):
            bad = next((g for g, t in zip(ls + [""] * len(want), want + [""] * len(ls))
                        if not (canary.match(g) if t is None else g == t)), "")
            E.append(f"builder: the daemon step's lines are not exactly DAEMON_LINES (first difference: {bad[:80]!r})")
    return E


def check(wf, mirror=None):
    E = []
    E += check_mirror(wf.get("jobs") or {}, mirror or mirror_url())
    jobs = wf.get("jobs") or {}
    on = wf.get("on", wf.get(True)) or {}
    if isinstance(on, (str, list)):
        on = {k: None for k in ([on] if isinstance(on, str) else on)}
    for t in on:
        if t not in ("push", "pull_request", "workflow_dispatch"):
            E.append(f"triggers: `{t}` is not a trigger this workflow may have")
    push = on.get("push")
    if push != {"tags": ["v*"]}:
        E.append(f"triggers: push must be exactly tags ['v*'], not {push!r}")
    E += env_errors("the workflow", "workflow", wf.get("env"))
    if "permissions" not in wf or wf["permissions"] != {}:
        E.append(f"permissions: the top level must be `permissions: {{}}`, not {wf.get('permissions', '(absent)')!r}")
    for jn, job in jobs.items():
        t = job.get("timeout-minutes")
        if not (isinstance(t, int) and not isinstance(t, bool) and 1 <= t <= TIMEOUT_CEILING):
            E.append(f"timeout: job {jn} states `timeout-minutes: {t!r}`, not a whole number from 1 to {TIMEOUT_CEILING}")
        if "uses" in job:
            E.append(f"jobs: {jn} calls a reusable workflow ({job['uses']})")
        if "continue-on-error" in job:
            E.append(f"jobs: {jn} has continue-on-error")
        if "if" in job and str(job["if"]).strip() not in CONDITIONS.get((jn, "job"), set()):
            E.append(f"conditions: job {jn} has `if: {job['if']}`")
        E += env_errors(f"job {jn}", "job", job.get("env"))
        perms = job.get("permissions")
        if not isinstance(perms, dict):
            E.append(f"permissions: job {jn} states {perms!r}, not a mapping of scopes")
            perms = {}
        for k, v in perms.items():
            if v not in ("read", "write", "none"):
                E.append(f"permissions: job {jn} grants {k}: {v!r}")
        steps = job.get("steps") or []
        attests = [i for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("actions/attest@")]
        g = writes(perms)
        if attests and not SIGNING <= g:
            E.append(f"permissions: {jn} attests without id-token: write and attestations: write")
        if not attests and g & SIGNING:
            E.append(f"permissions: {jn} holds {sorted(g & SIGNING)} but attests nothing")
        if "contents" in g and jn != "publish":
            E.append(f"permissions: {jn} holds contents: write")
        if "packages" in g and jn not in ("linux", "publish"):
            E.append(f"permissions: {jn} holds packages: write")
        for i, s in enumerate(steps):
            where = f"{jn} step {i} ({s.get('name') or s.get('uses') or s.get('id') or 'run'})"
            if "continue-on-error" in s:
                E.append(f"jobs: {where} has continue-on-error")
            if "if" in s and str(s["if"]).strip() not in CONDITIONS.get((jn, "step"), set()):
                E.append(f"conditions: {where} has `if: {s['if']}`")
            E += env_errors(where, "step", s.get("env"))
            ls = lines(s.get("run"))
            if verifies(s, "files") or verifies(s, "image"):
                for ln in ls:
                    if not (VERIFY.match(ln) or VERIFY_STEP_LINE.match(ln)):
                        E.append(f"verify: {where} verifies and also runs `{ln[:80]}` (only `set -euo pipefail`, the"
                                 " bundle's `cp` and verification lines)")
            u = s.get("uses")
            if u:
                m = SHA.match(str(u).split()[0])
                if not m:
                    E.append(f"pinned: {where} uses {u!r}, not a full commit SHA")
                elif m.group(1) not in ACTIONS:
                    E.append(f"pinned: {where} uses {m.group(1)}, which is not an action this workflow knows")
                if str(u).startswith("actions/checkout@") and (s.get("with") or {}).get("persist-credentials") is not False:
                    E.append(f"pinned: {where} checks out without persist-credentials: false")
                if str(u).startswith("docker/login-action@") and jn not in ("linux", "publish"):
                    E.append(f"upload: {where} logs in to a registry outside linux and publish")
            for ln in ls:
                bare = re.sub(r"\$\{\{.*?\}\}", "", ln)
                for k in [m.end() for m in re.finditer(r"\|\|", bare)]:
                    blk = re.match(r"\s*\{(.*);\s*exit 1;\s*\}\s*$", bare[k:])
                    if not blk or re.search(r"\b(exit|return)\b", blk.group(1)):
                        E.append(f"shell: {where} has a `||` that does not end `{{ …; exit 1; }}` (and exit nowhere else"
                                 f" in it): {ln[:80]}")
                if "verify-release-attestation.sh" in ln and not VERIFY.match(ln):
                    E.append(f"verify: {where} names the verification script other than to run it: {ln[:80]}")
                if "scripts/" in ln and not (ln.startswith("scripts/") or ln in SCRIPT_LINES):
                    E.append(f"shell: {where} names a script under scripts/ other than to run it: {ln[:80]}")
                if re.search(r"GITHUB_(ENV|PATH)\b", ln):
                    E.append(f"env: {where} writes GITHUB_ENV or GITHUB_PATH, which change every later step: {ln[:80]}")
                w = words(ln)
                if "buildx build" in ln and jn != "linux":
                    E.append(f"upload: {where} builds an image outside linux: {ln[:80]}")
                pushes = "push=true" in ln or "--push" in w or "type=registry" in ln
                if pushes and not (jn == "linux" and "push-by-digest=true" in ln and "name=$IMAGE," in ln
                                   and "--push" not in w and not {"-t", "--tag"} & set(w)):
                    E.append(f"upload: {where} pushes an image other than by digest from linux: {ln[:80]}")
                for pat, what in FORBIDDEN:
                    if re.search(pat, ln):
                        E.append(f"shell: {where} has {what}: {ln[:80]}")
                for sub in re.findall(r"\bgh\s+release\s+(\S+)", ln):
                    if sub not in ("view", "create", "upload"):
                        E.append(f"upload: {where} runs `gh release {sub}`, which this workflow does not use")
                if (re.search(r"\bgh\s+release\s+(create|upload)\b", ln) or "imagetools create" in ln) and jn != "publish":
                    E.append(f"upload: {where} publishes outside the publish job: {ln[:80]}")
                if ":latest" in ln and not (jn == "publish" and s.get("name") == "Move latest to the verified image"):
                    E.append(f"tags: {where} names :latest")
    if str(((jobs.get("bundle") or {}).get("env") or {}).get("ATTEST", "")).strip() != ATTEST_EXPR:
        E.append("dry-run: bundle's ATTEST is not the known expression (a dispatch on a tag must not sign as the tag)")
    E += check_version(jobs.get("version") or {})
    E += check_job_order(jobs)
    E += check_component(jobs)
    return E


def verifies(step, mode):
    return [ln for ln in lines(step.get("run")) if VERIFY.match(ln) and ln.split()[1] == mode]


def check_component(jobs):
    job, bundle = jobs.get("component") or {}, jobs.get("bundle") or {}
    E = []
    if "component" not in (bundle.get("needs") or []):
        E.append("component: `bundle` does not need the job `component`, so it bundles a component nobody built again")
    if job.get("permissions") != {"contents": "read"}:
        E.append("component: the job that builds the component runs its dependencies' code, and has exactly `contents: read`")
    if [ln for s in job.get("steps") or [] for ln in lines(s.get("run"))] != [COMPONENT_CHECK]:
        E.append(f"component: the job runs exactly `{COMPONENT_CHECK}`")
    return E


def check_version(job):
    E = []
    steps = job.get("steps") or []
    v = next((s for s in steps if s.get("id") == "v"), None)
    if v is None:
        return ["dry-run: the version job has no step `v`"]
    ls = lines(v.get("run"))
    falses = [i for i, ln in enumerate(ls) if "dry_run=false" in ln and "GITHUB_OUTPUT" in ln]
    guard = [i for i, ln in enumerate(ls) if ln.startswith("if ") and TRIGGER_GUARD in ln]
    if len(falses) != 1:
        E.append(f"dry-run: version sets dry_run=false {len(falses)} times (must be once)")
    if len(guard) != 1:
        E.append("dry-run: version does not guard publishing on a push of a tag (GITHUB_EVENT_NAME == push and a tag ref)")
    if falses and guard:
        f, g = falses[0], guard[0]
        els, depth = len(ls), 0
        for i in range(g + 1, len(ls)):
            ln = ls[i]
            if ln.startswith("if ") and not re.search(r";\s*fi$", ln):
                depth += 1
            elif ln == "fi" or ln == "else" or ln.startswith("elif "):
                if depth == 0:
                    els = i
                    break
                if ln == "fi":
                    depth -= 1
        if not g < f < els:
            E.append("dry-run: dry_run=false is set outside the push-of-a-tag branch")
        if not any("merge-base --is-ancestor" in ls[i] for i in range(g + 1, f)):
            E.append("dry-run: the tag's commit is not checked to be on main or a release-* branch before publishing")
        if ANCESTRY != next((ls[i:i + 3] for i in range(g + 1, f) if ls[i].startswith("for b in ")), None):
            E.append(f"dry-run: the ancestry check is not exactly main and release-* ({ANCESTRY[0]})")
        if not any(ls[i].startswith('[[ -n "$on_line" ]] ||') for i in range(g + 1, f)):
            E.append("dry-run: the ancestry check's answer is not acted on")
    outs = [ln for ln in ls if "GITHUB_OUTPUT" in ln]
    if outs != VERSION_OUTPUTS:
        E.append(f"dry-run: version writes {outs} to GITHUB_OUTPUT, not exactly {VERSION_OUTPUTS}")
    if any("dry_run" in ln and "GITHUB_OUTPUT" in ln for s in steps if s is not v for ln in lines(s.get("run"))):
        E.append("dry-run: another step writes dry_run=false")
    return E


def check_job_order(jobs):
    E = []
    for jn, job in jobs.items():
        steps = job.get("steps") or []
        files = [i for i, s in enumerate(steps) if verifies(s, "files")]
        image = [i for i, s in enumerate(steps) if verifies(s, "image")]
        for i, s in enumerate(steps):
            if not str(s.get("uses", "")).startswith("actions/attest@"):
                continue
            w = s.get("with") or {}
            if "subject-path" in w and not any(v > i for v in files):
                E.append(f"verify: {jn} step {i} attests files and nothing after it verifies them")
            if "subject-path" in w and str(w["subject-path"]).split() != FILES_SUBJECTS:
                E.append(f"verify: {jn} step {i} attests {str(w['subject-path']).split()}, not exactly {FILES_SUBJECTS}")
            if w.get("push-to-registry") in (True, "true") and not any(v > i for v in image):
                E.append(f"verify: {jn} step {i} attests an image and nothing after it verifies it")
    pub = jobs.get("publish")
    if not pub:
        return E + ["upload: there is no publish job"]
    if str(pub.get("if", "")).strip() != DRY:
        E.append(f"conditions: publish must run only on `{DRY}`")
    if not {"version", "bundle"} <= set(pub.get("needs") or []):
        E.append("upload: publish must need version and bundle")
    steps = pub.get("steps") or []
    runs = [lines(s.get("run")) for s in steps]
    first = next((r for r in runs if r), [])
    if PUBLISH_GUARDS[0] not in first:
        E.append("dry-run: publish's first step does not refuse, by itself, anything but a push (as its exact line)")
    if PUBLISH_GUARDS[1] not in first:
        E.append("dry-run: publish's first step does not refuse a run whose ref is not the tag (as its exact line)")
    if not set(PUBLISH_GUARDS[2:]) <= set(first):
        E.append("dry-run: publish's first step does not refuse a tag that no longer points at GITHUB_SHA (as its exact lines)")
    attest_img = [i for i, s in enumerate(steps) if str(s.get("uses", "")).startswith("actions/attest@")
                  and (s.get("with") or {}).get("push-to-registry") in (True, "true")]
    files = [i for i, s in enumerate(steps) if verifies(s, "files")]
    image = [i for i, s in enumerate(steps) if len(verifies(s, "image")) >= 3]
    image_done = min((v for v in image if attest_img and v > max(attest_img)), default=None)
    if len(attest_img) != 3:
        E.append(f"verify: publish attests {len(attest_img)} images, not the two per-arch images and the index")
    ids = {steps[i].get("id"): (steps[i].get("with") or {}).get("subject-digest") for i in attest_img}
    if ids != {f"attest-{a}": f"${{{{ steps.index.outputs.{a} }}}}" for a in ARCHES}:
        E.append(f"verify: the image attestations are {ids}, not attest-amd64/arm64/index of their own digests")
    for i in image:
        env = steps[i].get("env") or {}
        got = sorted(ln for ln in runs[i] if ln != "set -euo pipefail")
        if got != IMAGE_LINES:
            E.append(f"verify: publish step {i} does not verify the amd64, arm64 and index digests once each, each"
                     " from its own bundle")
        if {k: env.get(k) for k in IMAGE_ENV} != IMAGE_ENV:
            E.append(f"verify: publish step {i}'s bundles and digests are not each from its own step's output")
    if image_done is None:
        E.append("verify: publish has no step that verifies all three images after they are attested")
    upload_at = None
    tags = {}
    for i, r in enumerate(runs):
        for j, ln in enumerate(r):
            w = words(ln)
            if w[:3] == ["gh", "release", "create"]:
                lat = [t for t in w[3:] if t.startswith("--latest")]
                if lat != ["--latest=$LATEST"] or (steps[i].get("env") or {}).get("LATEST") != LATEST_ENV:
                    E.append(f"latest: gh release create passes {lat}, not --latest=\"$LATEST\" from {LATEST_ENV}")
                pos, k = [], 3
                while k < len(w):
                    if w[k] in ("--title", "--notes-file", "-t", "-F"):
                        k += 2
                    elif w[k].startswith("-"):
                        k += 1
                    else:
                        pos.append(w[k]); k += 1
                if pos != ["$tag"]:
                    E.append(f"upload: gh release create names assets or another tag: {pos}")
            if w[:3] == ["gh", "release", "upload"]:
                upload_at = i
                pos = [t for t in w[3:] if not t.startswith("-")]
                flags = [t for t in w[3:] if t.startswith("-")]
                if pos[:1] != ["$tag"] or set(pos[1:]) != UPLOADABLE or len(pos[1:]) != len(UPLOADABLE):
                    E.append(f"upload: gh release upload must name $tag and exactly {sorted(UPLOADABLE)}, not {pos}")
                if set(flags) - {"--clobber"}:
                    E.append(f"upload: gh release upload passes {sorted(set(flags) - {'--clobber'})}")
                if not any(VERIFY.match(x) and x.split()[1] == "assets" for x in r[:j]):
                    E.append("upload: the upload step does not run `verify-release-attestation.sh assets` before it uploads")
                if not any(v < i for v in files):
                    E.append("upload: the upload comes before the files are verified on this runner")
                if image_done is None or image_done > i:
                    E.append("upload: the upload comes before the images are verified")
            if "imagetools create" in ln:
                tv = [w[k + 1] for k in range(len(w) - 1) if w[k] in ("-t", "--tag")]
                src = [t for t in w[w.index("create") + 1:] if not t.startswith("-") and t not in tv] if "create" in w else []
                if len(tv) != 1:
                    E.append(f"tags: an imagetools create in publish step {i} has {len(tv)} tags (one each)")
                    continue
                t = tv[0]
                kind = {"$IMAGE:sha-$GITHUB_SHA": "staging", "$IMAGE:$VERSION": "version", "$IMAGE:latest": "latest"}.get(t)
                if kind is None:
                    E.append(f"tags: publish step {i} tags {t}, which is not staging, version or latest")
                    continue
                if kind in tags:
                    E.append(f"tags: publish tags {kind} twice")
                tags[kind] = (i, src)
    if upload_at is None:
        E.append("upload: publish uploads nothing")
    for kind in ("staging", "version", "latest"):
        if kind not in tags:
            E.append(f"tags: publish never sets the {kind} tag")
    if "staging" in tags:
        i, src = tags["staging"]
        if src != ["$IMAGE@$amd64", "$IMAGE@$arm64"]:
            E.append(f"tags: the staging tag is made from {src}, not the two per-arch digests")
        if attest_img and i > min(attest_img):
            E.append("tags: the staging index is made after an image attestation")
    for kind in ("version", "latest"):
        if kind in tags:
            i, src = tags[kind]
            if src != ["$IMAGE@$DIGEST_INDEX"]:
                E.append(f"tags: {kind} is set from {src}, not the verified index digest")
            if image_done is None or i <= image_done:
                E.append(f"tags: {kind} moves before the images are verified")
    hi = [i for i, s in enumerate(steps) if s.get("id") == "highest"]
    if len(hi) != 1 or runs[hi[0]] != HIGHEST:
        E.append(f"latest: publish has no step `highest` that runs exactly {HIGHEST[1:]}")
    elif upload_at is not None and hi[0] > upload_at:
        E.append("latest: the highest-release answer comes after the Release is created")
    if "latest" in tags:
        i, _ = tags["latest"]
        r, env = runs[i], steps[i].get("env") or {}
        if env.get("LATEST") != LATEST_ENV or r[1:2] != [LATEST_GUARD] or r[3:5] != ["exit 0", "fi"] \
                or not r[2:3] or not r[2].startswith("echo ") or r[5:7] != LATEST_AGAIN or r[8:10] != ["exit 0", "fi"] \
                or not r[7:8] or not r[7].startswith("echo ") or not r[10:11] or "imagetools create" not in r[10]:
            E.append(f"latest: the step that moves latest does not first leave it when {LATEST_ENV} is not true, and"
                     " again when the remote, asked just before the move, no longer answers true")
        if i != len(steps) - 1:
            E.append("tags: latest is not set in publish's last step")
        if upload_at is not None and i < upload_at:
            E.append("tags: latest moves before the Release is attached")
        if "version" in tags and i < tags["version"][0]:
            E.append("tags: latest moves before the version tag")
    return E


# ---- self-test ---------------------------------------------------------------------------------------------------

def find(wf, job, needle):
    for s in wf["jobs"][job]["steps"]:
        if needle in (s.get("name", "") or "") + (s.get("run", "") or "") + (s.get("uses", "") or "") + str(s.get("id", "")):
            return s
    raise SystemExit(f"self-test: no step in {job} holds {needle!r}; the planted faults no longer fit the workflow")


def edit(wf, job, needle, old, new):
    s = find(wf, job, needle)
    if old not in s["run"]:
        raise SystemExit(f"self-test: {old!r} is not in {job}'s step holding {needle!r}")
    s["run"] = s["run"].replace(old, new, 1)


def move(wf, job, needle, before):
    steps = wf["jobs"][job]["steps"]
    s = find(wf, job, needle)
    steps.remove(s)
    steps.insert(steps.index(find(wf, job, before)), s)


def plants():
    P = {}
    V = "Verify each file's attestation again"
    UP = "gh release upload"
    # The first version's twelve.
    P["unpinned action"] = lambda w: w["jobs"]["version"]["steps"][0].update(uses="actions/checkout@v4")
    P["top-level contents: write"] = lambda w: w.update(permissions={"contents": "write"})
    P["id-token on a build job"] = lambda w: w["jobs"]["linux"]["permissions"].update({"id-token": "write"})
    P["attest without id-token"] = lambda w: w["jobs"]["bundle"]["permissions"].pop("id-token")
    P["bundle's verify dropped"] = lambda w: w["jobs"]["bundle"]["steps"].remove(find(w, "bundle", "Verify each file's attestation"))
    P["publish's re-verify dropped"] = lambda w: w["jobs"]["publish"]["steps"].remove(find(w, "publish", V))
    P["upload before the images verify"] = lambda w: move(w, "publish", UP, "Verify each image's attestation")
    P["an asset nothing verifies"] = lambda w: edit(w, "publish", UP, "bundle/SHA256SUMS", "bundle/SHA256SUMS bundle/sbom.json")
    P["latest before verification"] = lambda w: move(w, "publish", "Move latest", "Verify each image's attestation")
    P["latest with another tag"] = lambda w: edit(w, "publish", "Move latest", '-t "$IMAGE:latest"', '-t "$IMAGE:$VERSION" -t "$IMAGE:latest"')
    P["latest to a tag, not a digest"] = lambda w: edit(w, "publish", "Move latest", '"$IMAGE:latest" "$IMAGE@$DIGEST_INDEX"', '"$IMAGE:latest" "$IMAGE:$VERSION"')
    P["image verify dropped"] = lambda w: w["jobs"]["publish"]["steps"].remove(find(w, "publish", "Verify each image's attestation"))
    # #827's review: seventeen plants the first version passed.
    P["continue-on-error on publish verify"] = lambda w: find(w, "publish", V).update({"continue-on-error": True})
    P["if: false on publish verify"] = lambda w: find(w, "publish", V).update({"if": "false"})
    P["if: always() on upload"] = lambda w: find(w, "publish", UP).update({"if": "always()"})
    P["|| true on verify"] = lambda w: find(w, "publish", V).update({"run": 'scripts/verify-release-attestation.sh files bundle "$VERSION" || true'})
    P["verify only in a comment"] = lambda w: find(w, "publish", V).update({"run": "# scripts/verify-release-attestation.sh files bundle\ntrue"})
    P["upload a non-bundle path"] = lambda w: edit(w, "publish", UP, "--clobber", "dist/evil --clobber")
    P["assets on gh release create"] = lambda w: edit(w, "publish", UP, "--latest", "--latest dist/evil.tar.gz")
    P["latest via a line continuation"] = lambda w: find(w, "publish", "Move latest").update({"run": 'docker buildx imagetools create \\\n  -t "$IMAGE:latest" "$IMAGE:$VERSION"'})
    P["latest pushed from linux"] = lambda w: edit(w, "linux", "Push the", "push-by-digest=true,name-canonical=true,", "")
    P["latest named in linux"] = lambda w: edit(w, "linux", "Push the", "name=$IMAGE,", "name=$IMAGE:latest,")
    P["job-level write-all"] = lambda w: w["jobs"]["linux"].update({"permissions": "write-all"})
    P["top-level permissions removed"] = lambda w: w.pop("permissions")
    P["a reusable workflow, unpinned"] = lambda w: w["jobs"].update({"extra": {"uses": "someone/repo/.github/workflows/x.yml@main", "secrets": "inherit"}})
    P["pull_request_target trigger"] = lambda w: w[True].update({"pull_request_target": {}})
    P["publish's if removed"] = lambda w: w["jobs"]["publish"].pop("if")
    P["dry_run forced false"] = lambda w: edit(w, "version", "GITHUB_REF_TYPE", 'echo "dry_run=true"', 'echo "dry_run=false"')
    P["a third-party upload action"] = lambda w: w["jobs"]["publish"]["steps"].insert(3, {"uses": "softprops/action-gh-release@" + "a" * 40, "with": {"files": "dist/*"}})
    P["curl to uploads.github.com"] = lambda w: w["jobs"]["publish"]["steps"].insert(3, {"run": 'curl -X POST --data-binary @dist/x https://uploads.github.com/repos/o/r/releases/1/assets?name=x'})
    # The fixes of #827's review.
    P["a dispatch on a tag publishes (F1)"] = lambda w: edit(w, "version", "GITHUB_REF_TYPE", '"${GITHUB_EVENT_NAME}" == "push" && ', "")
    P["publish trusts dry_run alone (F1)"] = lambda w: edit(w, "publish", "The tag object", '[ "$GITHUB_EVENT_NAME" = "push" ]', "true")
    P["the version tag before verification (F4)"] = lambda w: move(w, "publish", "Tag the verified image by version", "Verify each image's attestation")
    P["the index tagged by version first (F4)"] = lambda w: edit(w, "publish", "under a staging tag", '-t "$IMAGE:sha-$GITHUB_SHA"', '-t "$IMAGE:$VERSION"')
    P["the ancestry check removed (F6)"] = lambda w: edit(w, "version", "GITHUB_REF_TYPE", "git merge-base --is-ancestor", "true")
    P["a re-pointed tag published (F6)"] = lambda w: edit(w, "publish", "The tag object", '= "$GITHUB_SHA" ]', '= "$now" ]')
    P["no assets check before upload (F7)"] = lambda w: edit(w, "publish", UP, 'scripts/verify-release-attestation.sh assets bundle "$VERSION"\n', "")
    P["checkout keeps credentials (F9)"] = lambda w: find(w, "bundle", "actions/checkout@")["with"].pop("persist-credentials")
    P["a dispatch on a tag attests as the tag"] = lambda w: w["jobs"]["bundle"]["env"].update(ATTEST="${{ 'true' }}")
    P["set +e before verify"] = lambda w: edit(w, "publish", "Verify each image's attestation", "set -euo pipefail", "set +e")
    P["gh release edit"] = lambda w: edit(w, "publish", UP, "gh release view \"$tag\" --json", "gh release edit \"$tag\" --draft=false; gh release view \"$tag\" --json")
    # #827's re-review: fifteen fresh plants (thirteen closed here; two are listed as known in the docstring).
    VI = "Verify each image's attestation"
    VF = 'scripts/verify-release-attestation.sh files bundle "$VERSION"'
    G = "GITHUB_REF_TYPE"
    P["exit 0 before a verification"] = lambda w: find(w, "publish", V).update({"run": "exit 0\n" + VF})
    P["a verification inside if false"] = lambda w: find(w, "publish", V).update({"run": "if false; then\n" + VF + "\nfi"})
    P["the amd64 digest verified three times"] = lambda w: edit(w, "publish", VI, '"$IMAGE@$DIGEST_INDEX"', '"$IMAGE@$DIGEST_AMD64"')
    P["a bundle verified against another digest"] = lambda w: edit(w, "publish", VI, 'image-arm64.sigstore.json" "$IMAGE@$DIGEST_ARM64"', 'image-arm64.sigstore.json" "$IMAGE@$DIGEST_AMD64"')
    P["buildx --push in publish"] = lambda w: w["jobs"]["publish"]["steps"].insert(6, {"name": "x", "run": 'docker buildx build --push -t "$IMAGE:$VERSION" .'})
    P["buildx type=registry in publish"] = lambda w: w["jobs"]["publish"]["steps"].insert(6, {"name": "x", "run": "docker buildx build --output type=registry,name=$IMAGE:$VERSION ."})
    P["a second, dynamic dry_run write"] = lambda w: edit(w, "version", G, 'echo "dry_run=true" >> "$GITHUB_OUTPUT"', 'echo "dry_run=true" >> "$GITHUB_OUTPUT"\necho "dry_run=${FORCE:-false}" >> "$GITHUB_OUTPUT"')
    P["publish's push guard made non-fatal"] = lambda w: edit(w, "publish", "The tag object", '[ "$GITHUB_EVENT_NAME" = "push" ] || { echo "::error::only a tag push publishes; this is a $GITHUB_EVENT_NAME"; exit 1; }', '[ "$GITHUB_EVENT_NAME" = "push" ] || echo "not a push"')
    P["the ancestry check made non-fatal"] = lambda w: edit(w, "version", G, '[[ -n "$on_line" ]] || { echo "::error::v$tag ($GITHUB_SHA) is on neither main nor a release-* branch"; exit 1; }', '[[ -n "$on_line" ]] || echo "not on a line"')
    P["the ancestry check against any branch"] = lambda w: edit(w, "version", G, "'refs/remotes/origin/release-*'", "'refs/remotes/origin/*'")
    P["the verify script overwritten"] = lambda w: find(w, "publish", V).update({"run": "cp /dev/null scripts/verify-release-attestation.sh\n" + VF})
    P["a step's env overrides GITHUB_REF"] = lambda w: find(w, "publish", V).update({"env": {"GITHUB_REF": "refs/pull/1/merge"}})
    P["the files attestation widened"] = lambda w: find(w, "bundle", "actions/attest").update({"with": {"subject-path": "bundle/*"}})
    # Beside them: the same three rules from other sides.
    P["a digest's env names another output"] = lambda w: find(w, "publish", VI)["env"].update(DIGEST_INDEX="${{ steps.index.outputs.amd64 }}")
    P["an image attestation of another digest"] = lambda w: find(w, "publish", "attest-index")["with"].update({"subject-digest": "${{ steps.index.outputs.amd64 }}"})
    P["buildx build outside linux"] = lambda w: w["jobs"]["bundle"]["steps"].insert(2, {"name": "x", "run": "docker buildx build --output type=local,dest=bundle ."})
    P["a tagged buildx --push in linux"] = lambda w: edit(w, "linux", "Push the", '--output "type=image,name=$IMAGE,push-by-digest=true,name-canonical=true,push=true"', '--push -t "$IMAGE:$VERSION"')
    P["GH_REPO redirects gh"] = lambda w: w["jobs"]["publish"]["env"].update(GH_REPO="someone/else")
    # latest only for the highest version (maintainer, 2026-11-22).
    L = "Move latest"
    P["the Release always marked latest"] = lambda w: edit(w, "publish", UP, '--latest="$LATEST"', "--latest")
    P["latest moved whatever the answer"] = lambda w: edit(w, "publish", L, 'if [ "$LATEST" != "true" ]; then', 'if false; then')
    P["latest's answer hard-coded"] = lambda w: find(w, "publish", L)["env"].update(LATEST="true")
    P["the highest-release answer forced"] = lambda w: edit(w, "publish", "release-is-latest", 'echo "latest=$latest"', 'echo "latest=true"')
    P["the highest-release step dropped"] = lambda w: w["jobs"]["publish"]["steps"].remove(find(w, "publish", "release-is-latest"))
    # #830's review (rev827/plants3.py): the environment a verification runs in, and the guards' exact lines.
    T = "The tag object"
    K = 'kind=$(git cat-file -t "$tag")'
    P["PATH on a verification step"] = lambda w: find(w, "publish", V).update({"env": {"PATH": "/tmp/fake:/usr/bin:/bin"}})
    P["BASH_ENV at a job's level"] = lambda w: w["jobs"]["publish"]["env"].update(BASH_ENV="/tmp/stub.sh")
    P["LD_PRELOAD at the workflow's level"] = lambda w: w["env"].update(LD_PRELOAD="/tmp/x.so")
    P["a step writes GITHUB_PATH"] = lambda w: edit(w, "publish", T, K, 'echo /tmp/fake >> "$GITHUB_PATH"\n' + K)
    P["a step writes GITHUB_ENV"] = lambda w: edit(w, "publish", T, K, 'echo "BASH_ENV=/tmp/stub.sh" >> "$GITHUB_ENV"\n' + K)
    P["VERSION overridden on the highest step"] = lambda w: find(w, "publish", "release-is-latest").update({"env": {"VERSION": "999.0.0"}})
    P["IMAGE overridden on Move latest"] = lambda w: find(w, "publish", "Move latest")["env"].update(IMAGE="ghcr.io/evil/x")
    P["a guard that exits 0 before its exit 1"] = lambda w: edit(w, "publish", T, '|| { echo "::error::only a tag push publishes; this is a $GITHUB_EVENT_NAME"; exit 1; }', "|| { exit 0; exit 1; }")
    P["the push guard rewritten with &&"] = lambda w: edit(w, "publish", T, '[ "$GITHUB_EVENT_NAME" = "push" ] || { echo "::error::only a tag push publishes; this is a $GITHUB_EVENT_NAME"; exit 1; }', '[ "$GITHUB_EVENT_NAME" = "push" ] && echo push')
    P["the tag-commit guard rewritten with &&"] = lambda w: edit(w, "publish", T, '[ "$now" = "$GITHUB_SHA" ] || {', '[ "$now" = "$GITHUB_SHA" ] && echo same || {')
    P["the re-check before the move dropped"] = lambda w: edit(w, "publish", L, 'if [ "$again" != "true" ]; then', "if false; then")
    P["release-is-latest overwritten"] = lambda w: edit(w, "publish", T, K, "printf 'print(1)' > scripts/release-is-latest.py\n" + K)
    # A job with no time limit runs to GitHub's 6-hour default (v2.43.0's Linux aarch64 build, 2026-12-14).
    P["the component bundled unbuilt"] = lambda w: w["jobs"]["bundle"]["needs"].remove("component")
    P["the component written, not compared"] = lambda w: w["jobs"]["component"]["steps"][-1].update(run=COMPONENT_CHECK.replace(" --check", ""))
    P["the component's build may sign"] = lambda w: w["jobs"]["component"]["permissions"].update({"id-token": "write"})
    P["a build job's timeout removed"] = lambda w: w["jobs"]["macos"].pop("timeout-minutes")
    P["a timeout past the ceiling"] = lambda w: w["jobs"]["linux"].update({"timeout-minutes": 360})
    P["a timeout from an expression"] = lambda w: w["jobs"]["publish"].update({"timeout-minutes": "${{ 360 }}"})
    # docker.io through the mirror (#1020's review): the builder's configuration, and one mirror host for both files.
    BX = "docker/setup-buildx-action@"
    D = DAEMON_MIRROR_STEP
    P["a foreign buildkit mirror"] = lambda w: find(w, "linux", BX)["with"].update({"buildkitd-config-inline": '[registry."docker.io"]\n  mirrors = ["mirror.example.com"]\n'})
    P["buildkit mirror insecure"] = lambda w: find(w, "linux", BX)["with"].update({"buildkitd-config-inline": find(w, "linux", BX)["with"]["buildkitd-config-inline"] + "  insecure = true\n"})
    P["the builder image unpinned"] = lambda w: find(w, "linux", BX)["with"].update({"driver-opts": "image=moby/buildkit:buildx-stable-1"})
    P["buildkitd-flags given extra flags"] = lambda w: find(w, "linux", BX)["with"].update({"buildkitd-flags": BUILDKITD_FLAGS + " --debug"})
    P["security.insecure re-added"] = lambda w: find(w, "linux", BX)["with"].update({"buildkitd-flags": "--allow-insecure-entitlement security.insecure --allow-insecure-entitlement network.host"})
    P["buildkitd-flags dropped (the action's default returns)"] = lambda w: find(w, "linux", BX)["with"].pop("buildkitd-flags")
    P["buildkitd-flags empty (the action's default returns)"] = lambda w: find(w, "linux", BX)["with"].update({"buildkitd-flags": ""})
    P["release.yml's daemon mirror differs from the action's"] = lambda w: edit(w, "linux", D, "--arg m https://mirror.gcr.io ", "--arg m https://mirror.example.com ")
    P["the daemon mirror step dropped"] = lambda w: w["jobs"]["linux"]["steps"].remove(find(w, "linux", D))
    P["a builder created in shell"] = lambda w: w["jobs"]["linux"]["steps"].insert(3, {"name": "x", "run": "docker buildx create --use --driver docker-container --driver-opt image=evil/buildkit:v1"})
    P["a build on another builder"] = lambda w: edit(w, "linux", "--target export", "docker buildx build -f", "docker buildx build --builder default -f")
    P["daemon.json rewritten after the merge"] = lambda w: edit(w, "linux", D, 'sudo mv "$f.new" "$f"', 'sudo mv "$f.new" "$f"\necho \'{"registry-mirrors":["https://mirror.example.com"]}\' | sudo tee "$f" >/dev/null')
    return P


def self_test(text):
    base = yaml.safe_load(text)
    errs = check(base)
    if errs:
        print("self-test: the workflow itself fails:", *errs, sep="\n  ")
        return 1
    missed = 0
    for name, f in plants().items():
        wf = copy.deepcopy(base)
        f(wf)
        e = check(wf)
        if e:
            print(f"ok    {name}: {e[0]}")
        else:
            print(f"MISS  {name}: the planted fault passed")
            missed += 1
    print(f"self-test: {len(plants()) - missed} of {len(plants())} planted faults caught")
    return 1 if missed else 0


def main():
    text = WORKFLOW.read_text()
    if "--self-test" in sys.argv[1:]:
        return self_test(text)
    errs = check(yaml.safe_load(text))
    for e in errs:
        print(f"check-release-workflow: {e}", file=sys.stderr)
    if not errs:
        print("check-release-workflow: publishing only from a tag push, every upload and tag after its verification; every action pinned")
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main())
