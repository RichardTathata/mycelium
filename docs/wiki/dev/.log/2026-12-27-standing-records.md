# 2026-12-27 — removals and capability policies under an authority's own key (signature work, PR 7a)

- One signed record for both (`mycelium_core::tls::standing`), one reader (`src/agent/standing.rs`), one command (`mycelium authority`):
  `deprecations.md` §290, `docs/operations/cert-rotation.md` § Removing a member, `docs/operations/rbac.md` § Who may provide a
  capability, security.md, owner-signed-records.md.
- **Why not sign again at every rotation:** it needs the authority alive, leaves a gap between the two keys, and still cannot tell a retired
  key's new record from an old one.
- **Closed with it:** #1127, by taking the consensus round away: a policy counts by its signature.
- **Not built:** a policy under two authorities; the store refusing a deletion.
