## [2027-01-02] ingest | a revoked mandate is denied

- `assess` gives `Refused(Revoked)` for a revoked appointment and a revoked grant, as it did for a `call:` mandate; the fence before the
  policy denies it, so it is refused also where the rule asks for no mandate.
- The preflight's refusal and the provider's re-assessment answer the same: `action_denied`, `data.detail` `mandate_revoked`.
- It stays *not established* where nobody entitled to has spoken: no fresh checkpoint, or something else at the revocation key (`GRANT_BARRED`).
  A call's own mandate that is revoked stays a cause of `call_mandate_not_established`: it is the gateway's handle, and no client presented it.
- Pages: authorising actions, error handling, grants, provider enforcement, evidence journal, rbac, observability, deprecations §319.
