## [2026-12-27] ingest | a person revokes a grant at the terminal

- **#1167.** `mycelium dev consent revoke` (`src/dev_consent.rs`, `revoke_one`) signs a revocation with the consent key. The node's
  revoke route took one all along; what was missing was a signer, and a route that serves an issued grant
  (`GET /gateway/grants/issued/{request}`).
- **A person has to see what they end.** An open request was all a supervisor could read. The prompt is rendered from the signed
  grant; the arguments come from an unsigned record and are shown only where they hash to the grant's digest.
- **The words are apart:** `approve` typed at a revocation signs nothing, nor does `revoke` at a request.
- **A `barred` grant is still there to revoke:** whoever barred it, only its issuer's signature stops the work under way.
- **A live grant counts before any other record under its id**, or a member could hide it with a request record of another holder.
- Pages: `docs/features/consent-certificates.md`, `docs/features/grants.md`, `docs/operations/rbac.md`, `docs/guide/deprecations.md` §259.
