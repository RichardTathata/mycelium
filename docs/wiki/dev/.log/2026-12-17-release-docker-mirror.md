## [2026-12-17] ingest | release.yml's docker.io pulls go through mirror.gcr.io

The follow-up the 2026-12-16 entry left open. `release.yml`'s `linux` job now runs the configuring half of
`.github/actions/docker-hub-mirror` inline, before `docker/setup-buildx-action`: `scripts/check-release-workflow.py`
admits only SHA-pinned actions from its list (a local `./.github/actions/…` fails `pinned`), forbids writing
`$GITHUB_ENV` and allows no step `if:` there but the dry-run one, so the copy exports no `DOCKER_IO_MIRROR` and has no
evidence step. Its canary is the smoke's own
`debian:bookworm-slim` digest pulled straight from `mirror.gcr.io`, bounded by `timeout 120`, and only warns. The `docker-container` builder does
not read the daemon's mirrors, so `buildkitd-config-inline` gives it `[registry."docker.io"] mirrors =
["mirror.gcr.io"]`: BuildKit's `util/resolver` lists the mirrors before `registry-1.docker.io`, and containerd's
resolver and fetcher move to the next host on an error or an error status. Review (#1020) found the builder image
itself was buildx's default tag (`moby/buildkit:buildx-stable-1`), now resolved at the mirror first: it is pinned by its
multi-arch index digest through `driver-opts`. The builder also granted `security.insecure`: setup-buildx-action passes
`--allow-insecure-entitlement security.insecure --allow-insecure-entitlement network.host` whenever `buildkitd-flags` is
empty (`src/context.ts:61-65` at the pinned SHA), and buildx adds `network.host` whenever no entitlement is named
(`builder/builder.go:759-763`, v0.39.1), so `--allow-insecure-entitlement network.host` is the narrowest value and the
one now set. The checker gains a `builder` rule — setup-buildx's `with:` exactly `driver-opts` (a
`moby/buildkit:<tag>@sha256` image), those `buildkitd-flags` and the one-registry, one-mirror TOML, the daemon step
merging the mirror URL the action's `mirror` input defaults to, in exactly its expected lines — forbids `buildx
create`, `buildx use` and `--builder` in any step (a shell-made builder would bypass it), and gains twelve planted faults (91). BuildKit's min provenance names each
source by its LLB reference (`source/containerimage/identifier.go`, `Capture`), so the mirror host does not appear in
it. Durable rule: a change to the action's mirror is made in `release.yml` too, and the checker fails until it is. Updated:
[cluster-suites](../testing/cluster-suites.md) (the `release.yml` row).
