## [2026-12-17] ingest | release.yml's docker.io pulls go through mirror.gcr.io

The follow-up the 2026-12-16 entry left open. `release.yml`'s `linux` job now runs the configuring half of
`.github/actions/docker-hub-mirror` inline, before `docker/setup-buildx-action`: `scripts/check-release-workflow.py`
admits only SHA-pinned actions from its list (a local `./.github/actions/…` fails `pinned`), forbids writing
`$GITHUB_ENV` and allows no step `if:` there but the dry-run one, so the copy exports no `DOCKER_IO_MIRROR` and has no
evidence step; the check itself is unchanged (79 of 79 planted faults still caught). Its canary is the smoke's own
`debian:bookworm-slim` digest pulled straight from `mirror.gcr.io`, and only warns. The `docker-container` builder does
not read the daemon's mirrors, so `buildkitd-config-inline` gives it `[registry."docker.io"] mirrors =
["mirror.gcr.io"]`: BuildKit's `util/resolver` lists the mirrors before `registry-1.docker.io`, and containerd's
resolver and fetcher move to the next host on an error or an error status. Durable rule: a change to the action's
configuring half is made in `release.yml` too (the action's header says so). Updated:
[cluster-suites](../testing/cluster-suites.md) (the `release.yml` row).
