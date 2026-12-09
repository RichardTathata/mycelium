## [2026-12-09] ingest | a platform distribution around the library — a sketch

- New design sketch `docs/design/platform-sketch.md`, recorded at the maintainer's request: not a plan, no rows, no
  commitment; positioning unchanged. Indexed under *Design sketches* in `docs/plans/README.md`.
- Durable point: every platform service is a participant making promises to the fleet, never a dependency of its
  execution; losing the platform loses management, visibility and new provisioning, not gossip, decisions, healing or
  enforcement. Delicate: the CA key concentrates authority (customer-held keys); the platform's own data plane is the
  multi-tenancy risk; a federation directory must not vouch (trust is not transitive).
- Corrections found while checking the brief against the code: the object-store adapter (S2) carries artifacts, not
  snapshots; model serving (`[[serve]]`) and inference routing exist, so only operating the model servers is outside.
- Page touched: [deployment-framing](../strategy/deployment-framing.md) (one paragraph). Folder notes unchanged.
