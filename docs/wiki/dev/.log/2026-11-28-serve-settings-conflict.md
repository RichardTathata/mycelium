## [2026-11-28] ingest | two `[[serve]]` sections of one name with different settings are refused at a stem's start

Bucket C, beside ER10's R21 (two editions of one requirement): a node holds one registration of a prompt-skill name
that serves (ER10's holders, newest wins), so two `[[serve]]` sections of one `ns/name` with different settings meant
one section's template answered the other's calls. **Where a node can publish one record per name, two declarations
of the name that would publish different records are refused at the declaring door**, by name, before anything is
declared (`NodeCapabilityConfig::serve_settings_conflict`, called by `Stem::start`); declarations that agree are one.
`while_live` is not a setting — two sections waiting for different installs with the same settings keep the skill
while either is live (ER24's case). The loader does not refuse (`wire-check` reads shapes).

Pages: none in the wiki. Outside it: `docs/features/model-serving.md`, `stem.md`, `docs/reference/unit-file.md`,
`docs/guide/deprecations.md` §TBD-SERVE-SETTINGS, `CHANGELOG.md`.
