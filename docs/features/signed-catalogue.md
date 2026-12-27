# The signed catalogue

## What it is

The [catalogue](../guide/00-concepts.md#catalogue) is what a fleet can install: gossiped entries under
`installable/{ns}/{name}/{hex}`, each naming a capability, a runtime kind, a content address and a footprint, signed by
its publisher, with a date on which it expires. There is no registry server — the catalogue is the gossip store, and every node holds it. Two checks
keep it honest. The bytes are verified against the entry's content address when they arrive, so a peer cannot
substitute others; and a host installs only an entry a key in its `trusted_publishers` signed, so an entry that
hashes correctly but comes from anyone else is refused — and a trusted key provides only the namespaces its operator
bound it to (`[hosts].publisher_namespaces`). Publisher keys stay with the publisher: a node names a key's id, and the line
carries the public key.

## When to use it, and when not

- **Use it when** generic hosts should install what you publish and nothing anyone else gossips, whoever serves the
  bytes.
- **Not when** you want a host to run whatever arrives: an empty trust list is refused unless `accept_unsigned = true`
  says so on purpose, and the stem warns once at start.

## Turn it on

Make a key with `mycelium-artifact keygen --out publisher.key`, sign entries where it is, and list the id it prints on each host.

- `mycelium-artifact keygen | publish | list | verify | accept`, in
  [`mycelium-wasm-host/src/bin/mycelium-artifact.rs`](../../mycelium-wasm-host/src/bin/mycelium-artifact.rs): sign a
  description into a library's manifest, list it, verify it, and co-sign a proposal as a reviewer. An option given
  without its value exits 2 naming it — a trailing `verify <lib> --descriptions` once verified without the
  descriptions ([deprecations § 172](../guide/deprecations.md#172-an-option-that-takes-a-value-and-has-none-is-a-usage-error-2410-engineering-review-er47);
  `mycelium-wasm-host/tests/cli_option_values.rs`); `verify` and `list` of a library with no manifest — a directory or a store
  URL — are refused rather than read as a library of zero lines. `verify --unit <unit.toml>` checks each line against one
  node's `[hosts]`, its publisher bindings included, and names each line that node refuses `namespace_not_bound`
  (#1081; [the artifact library](artifact-library.md)).
- `[hosts].trusted_publishers` ([unit-file § hosts](../reference/unit-file.md#hosts)), `pair:<hex>` key ids, each bound
  in `[hosts].publisher_namespaces` (below: a key with no binding provides nothing); in code,
  [`require_provenance`](../../mycelium-wasm-host/src/provisioner.rs) — without it a provisioner checks only that the
  bytes match their content address, not who signed them. Call it before the provisioner's first round: after it the
  call is refused by name (`TrustListError`, `fixed_after_first_round`) and the list is unchanged, so a change of list —
  a publisher's key rotation included — is a new `Provisioner` (in process, with an availability gap while it re-installs, or on restart), which re-decides what is hosted
  ([deprecations § 238](../guide/deprecations.md#238-a-provisioners-trust-lists-are-fixed-after-its-first-round-2440-sr7)).
- **Which publisher may provide which namespace** (SR5): `[hosts].publisher_namespaces`
  ([unit-file § hosts](../reference/unit-file.md#hosts)) binds each trusted key to the namespaces, or `ns/name`
  patterns, it may provide on this node; in code, [`Provisioner::bind_publishers`](../../mycelium-wasm-host/src/provisioner.rs)
  with a [`PublisherBindings`](../../mycelium-wasm-host/src/catalog.rs), set before the first round as the trust lists are.
  A line whose signer is bound elsewhere — **or bound nowhere** — is refused `namespace_not_bound` at both provisioning
  passes, at the publish route (403), at a stem's staging and by `resolve_bound`; where two bound keys hold lines for one name, a new
  install takes the line of the key that comes first in `trusted_publishers` and counts the other `contested` — a node
  that already holds the name from another key's line keeps it until a probe failure, a withdrawal or a restart. **A
  trusted key with no binding provides nothing**: it has promised no namespace here, so each line it signs is refused,
  counted (`mycelium_artifact_publisher_unbound_total{at}`, beside `_namespace_not_bound_total`) and named once in a
  warning at start ([upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5)).
- **What a line says, and until when:** the signature is a pair's, Ed25519 and ML-DSA-65, and both halves must verify. It covers
  the capability, the kind, the content address, the size, the requirements, whether it is a proposal, a sequence number and an
  expiry; only the install estimate is outside it. A line is good for 365 days unless `publish --expires-in-days` says otherwise. An
  expired line installs nowhere, `line_expired`: at neither provisioning pass, nor staged, chosen by `resolve_bound` or
  admitted by the publish route. What it installed before stays. Thirty days before, each host warns and counts it
  (`mycelium_artifact_lines_expiring`), and `publish` signs it anew. What a wrong clock does, and how to renew, is in
  [the runbook](../operations/artifacts.md#keys-fleets-and-expiry).
- In code, [`refresh_catalog`](../../mycelium-wasm-host/src/provisioner.rs) each round: a provisioner's catalogue is a
  snapshot taken at construction, so entries gossiped later are unseen until it is refreshed (a stem does this every
  tick).
- [`InstallableEntry::signed_by`](../../mycelium-wasm-host/src/catalog.rs) and
  [`verify_provenance`](../../mycelium-wasm-host/src/catalog.rs) for code that signs or checks one itself, with
  `valid_for_days` before the first and `is_expired` beside the second.
- To choose a line to install by hand, [`InstallableCatalog::resolve_bound(filter, trusted, bindings, reviewers, fleet)`](../../mycelium-wasm-host/src/catalog.rs):
  it checks before it chooses — only lines a trusted key signed inside its binding, none that has expired, and no proposal a listed
  reviewer has not accepted for the node's fleet — then takes the cheapest, so a cheaper unsigned line any member gossips is never the one chosen.
  `resolve_best` checks nothing: it ranks lines already checked.
- `POST /gateway/artifacts/publish` announces an already-signed line to a running cluster, on a stem built with
  `gateway`, with an `http_port`, whose `[hosts]` names trusted publishers, under `artifact:publish`
  ([artifacts § Publishing through a gateway](../operations/artifacts.md#publishing-through-a-gateway-a3)).
  The scope is checked only in a build with `compliance`, which the published `mycelium-stem` carries
  (`stem,gateway,llm,object_store,compliance`, since the release after 2.39.0); a stem built without it admits any
  valid bearer (or anyone, on an open gateway with no token model) — either way the line's provenance is still checked
  against the trusted publishers before it is written.
- `require_provenance_refuses_unsigned_but_installs_trusted_signed` and
  `an_expired_line_installs_at_neither_pass_and_what_it_installed_stays`, in
  [`mycelium-wasm-host/src/provisioner.rs`](../../mycelium-wasm-host/src/provisioner.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`catalog`](../../examples/README.md#the-capability-matrix): a component read from disk into a library with a signed
manifest, a librarian syncing it into the catalogue, and an installer that discovers the entry, verifies its
provenance and pulls it over the mesh. CI runs it.

## What it guarantees, and what it does not

- **Rule:** [`prov.provenance`](../reference/rule-catalogue.md#provprovenance) — `signed_by_trusted_publisher`, or
  refused `not_signed_by_trusted_publisher` (an invalid signature and an untrusted publisher are one answer), rev 2;
  `no_trust_list_configured` only where unsigned entries were accepted on purpose, and refused `namespace_not_bound`
  where the signer is bound to other namespaces (rev 3, SR5) or, rev 4 (#1060), bound nowhere. These are the rule's described answers; a trace records a refused line as `provenance_rejected` or `namespace_not_bound`, and a line whose name a bound key earlier in the trusted list holds as `contested`, under the calling rule (`prov.demand_response` or `prov.presence_floor`).
- **Guarantee:** [`host.install_namespaced`](../reference/guarantee-catalogue.md#host.install_namespaced) (rev 2) reads
  *enforced* on every signed host — an unbound key is refused, so no key provides a name outside a binding — and
  *not_configured* for `accept_unsigned` or an empty list, as `host.install_signed` does (rev 1 read *not_configured*
  while any key was unbound). **Both production profiles require it** — `secure-single-domain` rev 8 and
  `secure-multi-domain` rev 4 ([upgrade note](../guide/deprecations.md#246-the-production-profiles-require-hostinstall_namespaced-2450-1076)); since it resolves as `host.install_signed` does, which both already
  required, the revision refuses no node the previous one admitted.
- **Not built:** signing proves who published an entry, not that the component is safe — the publisher keys are the
  posture to review; there is no revocation of a published entry beyond removing it from
  the manifest, and any member can offer a removed line again until it expires (the sequence is signed, and nothing compares it yet); a gateway
  publish is refused when the signer is a key a librarian on that node manages (409).
- **Evidence:** the ledger row
  [a signed catalogue line reaches a second node with provenance intact](../operations/what-is-proven.md#signed-catalogue-line-reaches-second-node).

## Go deeper

- **Guide:** [16 § Agent-authored functions](../guide/16-guardrails.md#agent-authored-functions-the-legitimate-uses-of-dynamic-load).
- **Runbook:** [artifacts § Trust and provenance](../operations/artifacts.md#trust--provenance) and
  [§ Declare the footprint, sign, and publish](../operations/artifacts.md#2--declare-the-footprint-sign-and-publish-to-the-library).
- **Design:** [`design/artifact-library.md`](../design/artifact-library.md).
- **Code:** [`mycelium-wasm-host/src/catalog.rs`](../../mycelium-wasm-host/src/catalog.rs).
