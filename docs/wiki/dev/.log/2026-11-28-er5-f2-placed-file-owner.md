## [2026-11-28] ingest | ER5-F2: a stale blob install removes only the file it owns

A blob's placed path is content-addressed, so two installs of one artifact share `{place}/{hex}`: a withdrawn install
that finished late ran `uninstall` and deleted the file a newer reservation placed or reused. **A shared resource is
removed only by its owner**: `BlobRuntime::placements` (lock-order row 84, a leaf) records the newest install token that
started for a path or placed it — tokens rise, so `max` decides whichever order the tasks reach it — and `uninstall`
checks and removes in one hold. Rejected: deciding in the provisioner's completion hold whether a newer reservation
exists (the removal runs outside that hold, so a reservation made between the decision and the removal still lost its
file). Ownership is per runtime instance; across provisioners the stale path is `retire`, which removes nothing.

Pages: `concurrency/lock-order.md` row 84. Outside the wiki: `docs/features/stem.md`, `docs/guide/deprecations.md`
§TBD-ER5-F2, `CHANGELOG.md`.
