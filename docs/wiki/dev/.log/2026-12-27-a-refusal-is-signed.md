## [2026-12-27] ingest | a grant request's refusal is signed by the node that answered

- **#1222.** `grant/…/refused` was signed by nobody, so any member stopped a waiting agent and made a request unanswerable. It is `grant/refusal` now
  (`src/agent/grant_refusals.rs`), and every reader goes through one function, `at`; the ones that ask only whether a request was answered through `stands`.
- **A signature says who, not whether they may.** Any member can sign a refusal in its own name. The agent therefore reads it through
  the same table as a grant: a node it takes no grants from stops nothing.
- **Verify last.** The lists check the expiry first and the signature after, so records that are over cost no verification at each read.
- **Dropped rather than shown unsigned:** the relay and the decider's own signature. They are on the evidence record.
- **Left:** a deleted refusal is remembered only where it was given.
- Pages: `docs/features/grants.md`, `docs/reference/signatures.md`, `docs/guide/deprecations.md` §295, `docs/wiki/dev/owner-signed-records.md`.
