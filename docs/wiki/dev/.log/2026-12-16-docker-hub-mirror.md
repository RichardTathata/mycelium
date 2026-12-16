## [2026-12-16] ingest | CI's docker.io pulls go through mirror.gcr.io

PR #1003's Docker jobs failed when Docker Hub refused anonymous pulls from shared runner IPs (429, "too many failed
login attempts"; `alpine:3.19`, `kindest/node`). No workflow logs in to Docker Hub. The fix needs no secret: a
composite step (`.github/actions/docker-hub-mirror`) adds `mirror.gcr.io` to the daemon's `registry-mirrors` in the
five cluster-suite jobs and `wasm-host`, with Docker Hub as the daemon's fallback; the kind node's containerd, which the
daemon mirror does not reach, gets the same mirror through a `hosts.toml` written by `scripts/test-confined-fleet.sh`.
Pins and digests unchanged. Not covered: `release.yml`'s buildx builder (`docker-container` driver) and
`one-hour.yml`'s job container. Updated: [cluster-suites](../testing/cluster-suites.md) (*docker.io pulls go through a
mirror*).
