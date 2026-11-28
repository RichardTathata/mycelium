## [2026-11-28] ingest | ER20: the demand pass chooses by what was asked for

`mycelium-wasm-host/src/provisioner.rs` `provision_round`'s demand pass now reads the requirement filters of a line's
name (`src/agent/demand.rs` `requirement_filters`, the same freshness and legacy decoding as `demand_snapshot`, exposed
as `CapabilitiesHandle::requirement_filters`) and keeps those the line's `provides` satisfies; unmet = one of them has
no provider satisfying it. `no_matching_demand` is a new NoAction reason; `prov.demand_response` is rev 3 and the rule
catalogue (`docs/reference/rule-catalogue.{json,md}`) is regenerated. R17-01's remaining half — one artifact served
under two names — is aliasing: hosted state is keyed by digest, ER4 names the refusal `artifact_hosted_as`, and
serving both is a later decision, not built. Two editions of one name on one node also stay not built (ER4's one build
per name).

Pages: `docs/features/demand-provisioning.md`, `docs/guide/deprecations.md` §TBD-ER20, `CHANGELOG.md`.
