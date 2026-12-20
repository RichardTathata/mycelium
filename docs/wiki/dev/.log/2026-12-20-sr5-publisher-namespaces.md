## [2026-12-20] ingest | SR5: a publisher bound to the namespaces it may provide

- **The invariant:** a signature is the publisher's promise about its own bytes ("these bytes, as `ns/name`"); whom a
  node accepts for a namespace is its operator's promise about the node, made in `[hosts].publisher_namespaces` and read
  at the receiver. The binding is read only after provenance verifies, so the signer it reads is the key, not a claim
  (`PublisherBindings::standing`: untrusted, unbound, bound with its trusted-list rank, or bound elsewhere).
- **One rule for a contested name:** `PublisherBindings::first_bound` — of the loadable, verified lines for a name, the
  bound key first in `trusted_publishers` holds it. The provisioner computes it once a round per name
  (`name_holders`) for both passes; `resolve_bound` reads the same function. It is decided on lines, not on the node,
  so nodes pick the same key's line for a new install; a bound key takes a name against an unbound one; a proposal
  holds none. **A choice, not a re-decision** (review round 1, M1): a node already holding the name from a later key's
  line keeps it until a probe failure, a withdrawal or a restart — no switch, by D9; convergence of a held name is not
  built.
- **Counted before refused:** an unbound trusted key installs this release, warned and counted per install
  (`mycelium_artifact_publisher_unbound_total`), and is refused from the next (§240, #1060). `namespace_not_bound` and
  `contested` are counted only where the node would act (as eligibility's tripwire), not for every idle line.
- **The report cannot be looser than the provisioner:** `host.install_namespaced` (new; no profile requires it yet)
  reads the attached policy, and a provisioner that does not bind a key the policy binds is refused `policy_binding`
  at eligibility, as SR3's `policy_provenance`.
- **CR7:** built ahead of it; once a bound key holds a name, the candidates are that key's lines, so CR7 item 3's
  per-(publisher, name) sequence compares within one key. Staging still reads no provenance (CR7 item 1); it now skips
  a line refused `namespace_not_bound`.
- Pages: [security](../security.md) (the SR4 paragraph), `docs/features/signed-catalogue.md`, `hosted-components.md`,
  `stem.md`, `docs/reference/unit-file.md` § `[hosts]`, `docs/operations/artifacts.md`, `docs/operations/metrics.md`,
  `docs/guide/deprecations.md` §240, the plan's SR5 row (the plan's last).
