## [2026-12-17] ingest | rustdoc with warnings denied becomes a gate, crate by crate (rustdoc-gate)

- **Measured on main** (public items / `--document-private-items`): `mycelium` 226 / 365, `mycelium-core` 66 / 67,
  `mycelium-wasm-host` 19 / 20, `mycelium-reason` 14 / 15, `mycelium-coop-examples` 8 / 8 (`invalid_html_tags`),
  `mycelium-wiki` 7 / 11, `mycelium-guardrails` 2 / 7, `mycelium-blackboard`, `mycelium-agentfacts`, `mycelium-effects`
  1 each; `mycelium-model` 0 / 1; the rest 0. Lints: `broken_intra_doc_links`, `private_intra_doc_links`, one
  `redundant_explicit_links`, eight `invalid_html_tags`.
- **The gate is public items only**: the root lib's private items would add ~140 fixes across 50 files.
- **First crate: `mycelium-core`**, gated under `tls,metrics,compliance` and CI's provisional-OID test line
  (`make doc-check`, CI's Clippy job). Later PRs add the root lib and the companions to the same two places.
- **docs.rs** builds core with `tls,metrics,compliance` (`[package.metadata.docs.rs]`, which
  `check-release-blockers.sh` already vets); the default build's 7 `tls.rs` links are not gated.
- **The mixed-docs trap**: an outer `///` on `pub mod x;` plus `//!` inside `x` resolves *all* links from the parent.
- **The root crate joins** (part 4c, after #1024, #1026, #1029): both lines carry `compliance`
  (`tls,metrics,a2a,llm,compliance`, and the provisional test line); its docs.rs table builds the same set. A module
  re-exported from the private `agent` (`pub use agent::door;`) is inlined at the root, so its `//!` links need
  `crate::` paths whatever outer doc it carries. `check-release-blockers.sh`'s root docs.rs self-test case now plants
  into the root table instead of appending a second one, which was invalid TOML and refused only by the crash.

Page: [testing](../testing.md) § "Run the full feature matrix before pushing".
