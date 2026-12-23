## [2026-12-23] ingest | /wiki-lint narrowed to the wiki notebook

`.claude/commands/wiki-lint.md` now checks the wiki notebook against the code and never edits reader pages;
drift it sees on a reader page goes to that page's owner (`/doc-coverage`, the no-history and link lints, the
release's docs housekeeping pass). Its gate list is read from the Makefile's `check` target, the workflows'
`run:` steps and CLAUDE.md's gate block. It keeps the ungated sweeps (lock order, watch-channel
read-modify-write, identifier existence, closed-set enumeration) and adds sweeps for the owner-signed inventory,
the sim-seam baseline, the acceptor model's pinned counts (compared with separators stripped), counted windows
(enumerated from `deprecations.md` and matched across line breaks), the verification policy's enforcement list,
route existence and status, and the example names in `examples-layer-matrix.html`. It runs once per MINOR and
reads every check against `docs/philosophy.md#principles`, stopping if that section is missing. `AGENTS.md`
allows an area-level `.log/` beside the section's, and `dev/testing/.log/` gained its `log.md`.
