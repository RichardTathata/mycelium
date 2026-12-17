## [2026-12-17] ingest | the security architecture review's four rows (SR1–SR4)

New plan `docs/plans/external-security-review-2026-12-17.md`, from a documentation-only review of v2.43.0. Durable
findings from reading the code for it:

- **The merged-router gate decides on the raw path, by prefix** (`gateway_auth_if_gateway_path`,
  `src/agent/http/authz.rs:215`). A merged route outside `/gateway/`, `/a2a` and `/federation/` passes with no bearer.
  One such route is listed nowhere: skillrunner's static `GET /mgmt` (`src/bin/skillrunner/main.rs:259`). SR1 proposes
  default-closed on `MatchedPath`.
- **A profile cannot require a guarantee the wasm host registers** without refusing every node that hosts no
  components (`guarantee.rs:382`–`398`). SR3 proposes core-declared ids that resolve from a policy the host attaches.
- **Wasm guest grants not pinned by a test:** no filesystem, environment or sockets (by construction,
  `mycelium-wasm-host/src/host.rs:249`). Clocks and randomness are granted. Memory is a fixed 256 MiB, and fuel is
  opt-in.
- **No publisher-to-namespace binding at install.** Any trusted publisher may sign for any capability except
  `llm-meta/` (`provisioner.rs:716`). SR4's audit starts from this.

No wiki page changed; `owner-signed-records.md` is unchanged (its `installable/` and `req/` rows already hold).
