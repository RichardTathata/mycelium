## [2026-12-27] ingest | the issuing node revokes by what it remembers issuing

- **#1219.** `grant/…/issued` in the shared store was the only place the revoke route could learn a grant's tool, resource and end from, so a
  member that removed it prevented the revocation, while the holder kept its signed copy. The decision journal's entry for an issue is a kind of
  its own now, `issued`, with the whole grant.
- **What a node promised, it has to be able to say without asking the store.** The whole grant is kept, not a digest: a digest tells that a
  record is wrong, and then there is still nothing to revoke by.
- **An entry that says "issued" and not what** is no entry of this form: it raises the start fence, as any that does not decode.
- **The collector** takes this node's grant records under a key it has replaced too. A kept copy of that key can write a grant that ended long ago
  over a live one, so nothing goes while the journal holds the answer, and a checkpoint's own time has to say that its grant has ended.
- **Left:** a node without `[persistence]` after a restart.
- Pages: `docs/features/grants.md`, `docs/guide/deprecations.md` §295, `docs/wiki/dev/owner-signed-records.md`.
