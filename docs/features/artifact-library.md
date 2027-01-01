# The artifact library and publishing

## What it is

An [artifact](../guide/00-concepts.md#artifact) is deployable bytes — a WASM component, model weights, a profile —
addressed by the hash of its content. The [library](../guide/00-concepts.md#library) is where the bytes and their signed
manifest live: a directory, an HTTP server or an object store. A librarian is the node role that serves a library's
bytes over the mesh and keeps the gossiped catalogue reconciled to the manifest, adding what it lists and tombstoning
what it no longer does, for the entries its own publisher key signed. An installer may pull from the librarian over the
mesh, in ranges for a blob past the frame cap, or read the library directly; whatever the source, the bytes are
checked against their content address before use.

## When to use it, and when not

- **Use it when** a fleet installs from a durable, reviewable set of artifacts, and the publisher's key should never be
  on a node.
- **Not when** you need a registry that decides who may install what: the library serves bytes and a manifest, and the
  trust decision is each host's ([the signed catalogue](signed-catalogue.md)).

## Turn it on

This feature is turned on in code or by the stem's flags. `object_store` (on `mycelium-wasm-host`) adds `s3://` and
`gs://` libraries; `gateway` adds the publish route.

- `mycelium-stem --library <dir | url>`: read bytes from a directory or an object store; `--librarian <manifest>` with
  `--publisher pair:<hex>` takes the librarian role, and `--manifest-source <url>` reads the manifest from the store
  ([capability lifecycle § Running a stem](../operations/capability-lifecycle.md#running-a-stem)).
- In code, [`FsLibrarySource`](../../mycelium-wasm-host/src/artifact.rs),
  [`ObjectStoreFetcher`](../../mycelium-wasm-host/src/object_store_source.rs) (`object_store`), and
  [`spawn_librarian`](../../mycelium-wasm-host/src/librarian.rs) with a
  [`LibrarianConfig`](../../mycelium-wasm-host/src/librarian.rs).
- [`MeshArtifactSource`](../../mycelium-wasm-host/src/mesh_source.rs): pull from whoever serves the content address.
  A held zero-byte artifact is fetched too: `artifact.fetch` answers empty for it as for a miss, so the puller asks
  `artifact.size` for that one digest (R13-06, `a_held_empty_artifact_is_fetched_and_an_unheld_one_is_still_a_miss`).
- [`artifact_router_with_bindings`](../../mycelium-wasm-host/src/gateway.rs) (`gateway`): `POST /gateway/artifacts/publish`, under
  `artifact:publish`; `mycelium-stem` mounts it when its `[hosts].trusted_publishers` is non-empty, served on its
  `http_port`. A written line is answered `200` with the write's receipt, as `POST /gateway/kv` answers: `operation_id`,
  `application` (`applied`, `already_current`), `local_durability` and `queued_for_gossip` — `false` there is *applied
  here, the gossip hand-off refused*, which anti-entropy carries. `507 store_full` when the node's store is at its
  live-entry cap (`max_store_entries`; ER43) and `503 not written` when the write was otherwise refused before
  anything was applied (an oversized line) — nothing was applied in either case; `409 superseded` when a newer value already holds the key — not lost and
  not failed, and a retry would overwrite that value with a fresh stamp, so read it first (ER12, R15-01).
  The scope is checked only in a build with `compliance`, which the published `mycelium-stem` carries
  (`stem,gateway,llm,object_store,compliance`, since the release after 2.39.0); a stem built without it admits any
  valid bearer (or anyone, on an open gateway with no token model) — either way the line's provenance is still checked
  against the trusted publishers before it is written.
- `mycelium-artifact verify <library> --unit <unit.toml>` checks a library against one node's unit file (#1081): the
  trusted publishers and reviewers are that unit's `[hosts]` ([unit-file § hosts](../reference/unit-file.md#hosts)), and
  each line the node refuses is a problem, exit 1 — `namespace_not_bound` when its signer is bound in
  `[hosts].publisher_namespaces` to other namespaces or to none, by the rule both provisioning passes read
  (`PublisherStanding::refuses_install`, in [`catalog.rs`](../../mycelium-wasm-host/src/catalog.rs); what
  [`host.install_namespaced`](../reference/guarantee-catalogue.md#host.install_namespaced) enforces), `reserved_namespace`
  for a substrate namespace or a plumbing mark, `shadow_name` and `shadow_namespace` for a name or namespace ending
  `.shadow` (which every node's catalogue refuses at load, and `publish` refuses first), an accepted proposal
  the unit does not promote, and `line_expired`. With `--fleet-ca <ca-cert.pem>`, an acceptance for other fleets than that one is a
  problem too; without it a note says it was not checked. The unit is read and validated as a stem reads it at start; `--unit` beside `--trusted` or
  `--reviewer`, or given twice, exits 2, since a node reads only its unit and one run checks one node. Without `--unit`, `verify` checks provenance and bytes and says
  on stderr that no node's bindings were read; its output and exit codes are unchanged. In code,
  [`verify_against_unit`](../../mycelium-wasm-host/src/tools.rs) (re-exported as `verify_library_against_unit`) and
  [`verify_store_against_unit`](../../mycelium-wasm-host/src/object_store_source.rs) with a
  [`UnitTrust`](../../mycelium-wasm-host/src/tools.rs); the tests are `unit_tests` in `tools.rs`.
- `reconciles_manifest_to_catalogue_scoped_to_its_own_signer`, in
  [`mycelium-wasm-host/src/librarian.rs`](../../mycelium-wasm-host/src/librarian.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`model_deploy`](../../examples/README.md#the-capability-matrix): real model weights and their profile travel the library
as two signed, content-addressed artifacts; it needs Ollama, so it is a manual run, not CI's. The run CI does is the
[`catalog`](../../examples/README.md#the-capability-matrix) example, and the publish route end to end is
`a_signed_entry_reaches_a_second_node_and_the_refusals_are_by_name`, in
[`mycelium-wasm-host/tests/gateway.rs`](../../mycelium-wasm-host/tests/gateway.rs).

## What it guarantees, and what it does not

- No guarantee or rule id of its own: provenance is [`prov.provenance`](../reference/rule-catalogue.md#provprovenance)'s
  ([the signed catalogue](signed-catalogue.md)), and the content check is in every source.
- **The librarian reconciles to a manifest it can read** (ER18): an absent manifest skips the pass, counted, while the
  catalogue holds the publisher's rows — only an existing manifest withdraws them; a repeated key is read as its last
  line; the mirror stages from the manifest reconciliation reads; a stage directory's earlier-process `.part` files are
  swept at open ([artifacts § librarian](../operations/artifacts.md)).
- **Not built:** the blob-reuse gap of the engineering review (§1) — waiting on decision D4's reproduction, nothing
  is claimed about it until it is observed; a real S3 or GCS bucket in CI — `s3://` is proved against S3Mock and `gs://` only against a real bucket
  when one is configured ([artifacts § Object stores](../operations/artifacts.md#object-stores-what-ci-proves-and-what-it-does-not));
  redirects inside `object_store`'s own client are outside the egress check; Azure and plain HTTPS object stores (the
  `object_store` crate is built with `aws` and `gcp` only, ER22); a librarian reconciles only its own
  signer's entries — scoped to the key, not the node, so a librarian on another node holding the same key with a
  different manifest tombstones what this one lists; `verify --unit` reads one unit per run, and does not report a
  `contested` line (a second bound key's line for a name an earlier key's line holds) or what a node's eligibility
  refuses (`kind_not_declared`, its footprint, its memory cap).
- **Evidence:** the ledger rows
  [a signed catalogue line reaches a second node](../operations/what-is-proven.md#signed-catalogue-line-reaches-second-node)
  and [models pulled from S3 or GCS](../operations/what-is-proven.md#models-pulled-from-s3-gcs) (not yet shown).

## Go deeper

- **Guide:** [call a service by what it does](../develop/service-calls.md).
- **Runbook:** [artifacts](../operations/artifacts.md) (operating the catalogue, authoring and publishing).
- **Design:** [`design/artifact-library.md`](../design/artifact-library.md).
- **Code:** [`mycelium-wasm-host/src/artifact.rs`](../../mycelium-wasm-host/src/artifact.rs),
  [`librarian.rs`](../../mycelium-wasm-host/src/librarian.rs), [`mesh_source.rs`](../../mycelium-wasm-host/src/mesh_source.rs),
  [`object_store_source.rs`](../../mycelium-wasm-host/src/object_store_source.rs).
