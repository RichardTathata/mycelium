## [2026-12-19] ingest | SR3 closed: the production profiles require the capability host's confinement

- **`secure-single-domain` rev 7 (26 ids) and `secure-multi-domain` rev 3 (33)** require `host.component_bounded`,
  `host.component_no_ambient`, `host.install_signed`, `stem.activation_confined` and `stem.activation_egress`
  (`src/agent/guarantee.rs`). `deprecations.md` §234; the plan row's closure, promise by promise, is in
  `docs/plans/external-security-review-2026-12-17.md` §SR3.
- **The pattern that made it safe to require a role-bound guarantee:** the ids are core-declared and resolve
  `not_applicable` from an absent attachment (no host policy, no activation assessor), so a node that hosts nothing —
  an embedded node, the `mycelium` binary, a stem with no `[hosts]` and no `[[activation]]` — starts unchanged.
  A *registered* id in a profile would have refused every such node ("a requirement does not vanish with its
  registrar"). Shown by `a_node_without_a_stem_reads_the_activation_ids_not_applicable` (embedded and the binary's
  start path, in-process) and the no-`[hosts]` control of `a_stem_without_agent_fuel_is_refused_under_secure_single_domain`.
- **An external prerequisite is never in a profile:** `check` reads one as unmet on every node it applies to (for `host.os_bounded`, every node that hosts), so `host.os_bounded`
  stays listed, not required (`the_secure_profiles_required_set_is_pinned` asserts it is absent).
- **A refusal test needs a control on the same fixture:** the stem test builds a node providing every other
  requirement from a configuration file (`[authority]`, no code attachments), so the refusal is the profile's; the same
  stem with `fuel_per_call` starts. Fixture: `mycelium-wasm-host/src/secure_profile_tests.rs`.
- **A consequence the plan did not name:** on Linux, `stem.activation_egress` reads not configured for an activation
  with `[activation.confine.egress]` (Landlock bounds a port, not an address), so such a stem is refused under both
  profiles.
