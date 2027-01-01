# Dynamically deployable artifacts

How a Mycelium cluster distributes and installs **artifacts** — deployable bytes
(a WASM component, a model) that a node pulls, verifies, instantiates, and then
advertises as a **Capability**. See [00 · Concepts](../guide/00-concepts.md) for
the Artifact → Capability → Skill → Tool vocabulary.

Two audiences:

- **[DevOps](#devops--operating-the-catalogue)** — where the catalogue lives,
  how to stand one up, how bytes are distributed, trust/provenance.
- **[Solution/Dev](#solutiondev--authoring--publishing-an-artifact)** — how to
  author a deployable artifact and publish it.

Runnable reference: [`examples/coop/src/bin/catalog.rs`](../../examples/coop/src/bin/catalog.rs)
(`cargo run -p mycelium-coop-examples --features wasm --bin catalog`).

---

## DevOps — operating the catalogue

### Where is the catalogue kept? There is no registry server.

The catalogue **is the gossip KV store**. An installable artifact is announced
by writing one entry under the `installable/{ns}/{name}/{hex}` prefix; that key
replicates to every node by the same anti-entropy that heals all KV state.
*Every node holds the whole catalogue.* There is no Docker-registry-style server
to deploy, secure, or keep available — the catalogue's availability is the
cluster's availability.

```text
installable/{ns}/{name}/{artifact-hex}   →  InstallableEntry { provides, kind, artifact_id, cost hints, requires{disk,mem}, signature }
```

Two distinct things travel separately:

| | What | How it's distributed |
|---|---|---|
| **Catalogue entry** | the *announcement*: capability → content address (+ cost, signature) | gossiped KV (`installable/`) — every node sees it |
| **Artifact bytes** | the actual component | pulled peer-to-peer over an `artifact.fetch` RPC, on demand |

### How do I make the catalogue available to a cluster?

You don't stand anything up — you **publish to it** and **serve the bytes**:

1. A node holding the bytes calls `serve_artifacts(agent, source)` — it answers
   `artifact.fetch` RPCs (payload = 32-byte content address) with the bytes.
2. The same (or any) node calls `publish_installable(kv, &entry)` — the entry
   gossips cluster-wide.

That's it for an **ad-hoc publish** (a dev node offering a one-off). For
production, use the **durable library** instead: CI publishes blob + signed
manifest row into an `FsLibrarySource` directory (or an HTTP blob store), and a
node takes the librarian role — `spawn_librarian(agent, source, config)` serves
the bytes, advertises `artifact/librarian`, and keeps the catalogue reconciled
to the manifest (publishes additions, tombstones removals, scoped to the
library's publisher key). Any node then discovers the entry
(`InstallableCatalog::from_kv`) and pulls from a *discovered* holder
(`MeshArtifactSource::resolving(agent, librarian_filter(), timeout)` — no
hardcoded node-ids). The [`catalog`](../../examples/coop/src/bin/catalog.rs)
example runs the whole durable flow, including the origin dying.

### Trust & provenance

**Agent-authored entries (D19/D20).** A `[hosts]` table decides, per entry and from its *verified
signer*, who pays for fuel and who may load for real: keys in `operator_publishers` (a subset of
`trusted_publishers`) run unbounded or under `operator_fuel_per_call`; every other trusted key is an
agent principal and runs under `fuel_per_call` — a call that runs past it is stopped and recorded as
*fuel exhausted* with the budget named (`Provisioner::invocations()`; counter
`mycelium_artifact_invocations_total{outcome}`). Every call, whoever signed the entry, is also bounded in wall-clock
time by `call_deadline_ms` (default 5000): past it the call is interrupted and recorded as *deadline
exceeded*, and the guest runs on a blocking thread, never on the node's async workers. A description with `proposed = true` publishes an
entry the host loads only into the shadow lane (`{ns}/{name}.shadow`, callable by name, never
resolved by a requirer's filter) until a key in `trusted_reviewers` co-signs it with
`mycelium-artifact accept <library> <ns/name> --key <reviewer.key>`, for the fleets that acceptance names
([Keys](#keys-fleets-and-expiry)); `verify --reviewer` names a forged or unlisted acceptance. The four uses this envelope exists for, the five gates and the honest
limit are in [guide 16 § Agent-authored functions](../guide/16-guardrails.md#agent-authored-functions-the-legitimate-uses-of-dynamic-load).

The byte source is **untrusted**: `pull_artifact` / `MeshArtifactSource` verify
the returned bytes against the requested **content address** (`ArtifactId`, a
hash) on arrival — a peer cannot substitute different bytes. That covers
*integrity*.

For *origin*, sign the catalogue entry. A publisher signs with a key
(`InstallableEntry::signed_by(&key)`); an installer that sets
`Provisioner::require_provenance([publisher_id])` and binds the key (below) (or, installing by hand,
chooses with `catalog.resolve_bound(&filter, &[publisher_id], &bindings, &reviewers, fleet)`,
which checks before it chooses — [§ 3](#3--how-another-node-installs-it)) refuses
any entry not signed by a trusted publisher — even if its bytes hash correctly.
Calling `verify_provenance` on a line some other chooser already picked is not
enough: a cheaper unsigned line is then the one picked, every time. Publisher keys are an
operator concern (wrap a KMS); the demo uses a fixed seed. Set the list before
the provisioner's first round: after it `require_provenance` (and
`require_reviewers`) is refused by name and the list is unchanged, so rotating a
publisher's key means a new `Provisioner` with the new list — in process, with an
availability gap while it re-installs, or on restart (SR7, deprecations §238).

**Which publisher may provide which namespace (SR5).** A signature says who published a line, not
whether that publisher may provide its name here — any trusted key could sign any `(ns, name)` and
take what the name reaches on the node (its KV subtree, the `[[activation]]` for it, the MCP tool of
that name, the rules written for it). Bind each trusted key to what it publishes for:

```toml
[hosts]
trusted_publishers = ["pair:<the data team's key>", "pair:<the tools team's key>"]
  [hosts.publisher_namespaces]
  "pair:<the data team's key>"  = ["data", "route"]
  "pair:<the tools team's key>" = ["tool/echo", "tool/grep"]
```

A line whose signer is bound, but not to its namespace or name, is refused `namespace_not_bound` at
both provisioning passes, at the publish route (403), at staging and by `resolve_bound`; where two bound keys provide one
name, a new install takes the line of the key first in `trusted_publishers` (a node already holding
the name from another key's line keeps it until a probe failure, a withdrawal or a restart) and the other's line is counted
`contested` (`mycelium_artifact_publisher_contested_total`), whatever sizes the lines
state. In code: `Provisioner::bind_publishers` with a `PublisherBindings`, before the first round, and
`resolve_bound` for a hand-wired choice. **A trusted key with no binding provides nothing**: it has
promised no namespace here, so every line it signs is refused `namespace_not_bound` at the same doors,
counted (`mycelium_artifact_publisher_unbound_total{at}`, `at` ∈ `demand` · `presence` · `publish`),
and the stem names the unbound keys once at start
(the refusal's [upgrade note](../guide/deprecations.md#243-a-trusted-publisher-key-no-binding-names-is-refused-2450-1060-sr5)).
Bind every key before upgrading. `host.install_namespaced` reads *enforced* on every signed host.

### Keys, fleets and expiry

**Every publisher and every reviewer has a key pair**, Ed25519 and ML-DSA-65, made once, where the key will be used:

```sh
mycelium-artifact keygen --out publisher.key                             # on the publishing host
mycelium-artifact keygen --out reviewer.key --fleet-ca ca-cert.pem       # on the reviewer's, for their fleet
```

`keygen` writes the file for its owner alone (mode 0600), never over a file that is there, and prints the line a unit file
names the key by, `pair:<64 hex>`. The file is the only copy of the key: put it in the secret store. `--key <file>` reads it,
and `--key-env <VAR>` reads the same text from a variable. The unit names the key's id, and each line carries the key itself, so
a host needs nothing else of the publisher.

**An acceptance names the fleets it is for.** A line is the same bytes in every fleet, and a reviewer may be listed in several.
`accept` accepts for the fleet the key was made for (`--fleet-ca`), or for those named by `--for <ca-cert.pem>`, given once a fleet,
up to 64. `--any-fleet` accepts for every fleet that lists the reviewer, and has to be typed; with none of the three, `accept`
refuses. A host of another fleet keeps the proposal in the shadow lane and says so (`acceptance_not_for_this_fleet`). A node with
no `[tls]` is of no fleet: only `--any-fleet` reaches it. The same reviewer may accept a line again for other fleets, which
replaces their acceptance in the library.

**An acceptance cannot be taken back.** Accepting again for fewer fleets, or publishing the line again, changes what the library
announces. Any member that kept the earlier line can offer it again, and it is good until the line expires. So accept for the fleets
you mean, use `--any-fleet` seldom, and publish a proposal for a short time if you may change your mind
(`--expires-in-days`). To end an acceptance before that, take the reviewer or the publisher out of `[hosts]` on each host.

**A line expires.** `publish` signs a new one for 365 days, or for `--expires-in-days <n>`, and a renewal for as long as the line it
renews. From then on no node installs from it
(`line_expired`). **What it installed goes on running** until it stops for another reason: a restart, a failed probe, a
withdrawal. Then it does not come back, so renew lines in time:

| When | What you see |
|---|---|
| 30 days before, or halfway through a line made for less than 60 | each host that trusts the line warns once, naming it; `mycelium_artifact_lines_expiring` is above 0; `mycelium-artifact list` and `verify` say *publish it again* |
| from the expiry on | a warning that nothing installs from it; `mycelium_artifact_lines_expired`; the trace says `line_expired`; `verify` exits 1; the publish route answers 403 |

To renew, run the same `publish` again. The line says when it was issued, so a renewal knows how long it was for. Before the time in the table it changes nothing (*unchanged*), and a reviewer's
acceptance stands. From then on it signs the line anew, and a proposal has to be accepted again, since the reviewer accepted the
old date. So a publish job that runs every week renews by itself; one that runs
monthly can miss the thirty days, and a line made for two weeks or less needs a job every day or two. A 14-day line stays a 14-day line;
passing `--expires-in-days` always signs anew, for the days it says, so leave it out of the job.

**One publisher and one job at a time write a library.** `publish` and `accept` read the manifest, change it and write it back, and
nothing locks it: of two that run at once, from two machines or in two CI jobs, the last to write wins and the other's line is
missing. Run them one after the other, and look for the line with `mycelium-artifact list`. A line is one publisher's: a second one who
publishes the same bytes under the same name replaces the first one's line. Give two publishers a library each.

**Each node reads the expiry by its own clock.** A node whose clock is behind goes on installing from an expired line for as long
as it is behind. One whose clock is ahead refuses a good line early, by that much, and says `line_expired` with the number of
days. Neither stops anything that runs. A host with no clock at start (1970) takes every line, expired ones too, until its time
is set, so set the time first. A publisher whose clock is wrong writes a wrong date: `publish` prints the date it signed. After one signed
with a clock far ahead, a plain `publish` finds a line good for years and changes nothing. Put the clock right and publish once with
`--expires-in-days`; renewals are then for that long again.

### Publishing through a gateway (A3)

A line the CI step already signed can be announced to a running cluster without touching the
library's manifest: `POST /gateway/artifacts/publish` with `{"entry_hex": "<the manifest line>"}`
(`entry_hex` is exactly one manifest line)
under a bearer holding `artifact:publish` (both SDKs: `agent.artifacts().publish(line)`). The node
verifies the line against its `[hosts].trusted_publishers` **and their bindings** (`[hosts].publisher_namespaces`)
and writes it to `installable/`; the bytes stay at the library. It is refused by name when unsigned, untrusted,
altered after signing, in a substrate namespace or naming a plumbing mark (`reserved_namespace`, ahead of the
binding), signed by a key `[hosts].publisher_namespaces` binds to other namespaces, or binds nowhere
(`namespace_not_bound`), or when the node lists no trusted publishers (403), when the signer is a key a librarian on that
node manages (409 — the librarian's manifest would tombstone it at the next sync; publish to the
library instead), or malformed (400). The stem binary mounts the route when built with the
`gateway` feature and the hosts table names trusted publishers. The route is served by the node's
HTTP gateway, so it exists only when the node's `GossipConfig` sets `http_port`, and a caller needs a
bearer token whose scopes include `artifact:publish`.

### Object stores: what CI proves and what it does not

The adapter (`object_store` feature) is exercised in CI against S3Mock for `s3://`. For `gs://` the
same test takes `MYCELIUM_GCS_TEST_URL` with the builder's credentials from the environment
(workload identity or a service account), but **no GCS emulator runs in CI**: `fake-gcs-server`'s XML
API accepts only signed-URL uploads, and `object_store` 0.14 puts with a plain PUT under a bearer, so
the GCS path is proved only against a real bucket (plan S4). An emulator proves the code path — URL
parsing, the manifest round trip, ranged staging under the memory bound, provenance and the streamed
hash — and never the cloud: IAM, bucket policies, region and egress behaviour. Neither cloud's real
run is recorded yet; this page will carry the dates when they are.

### Operational notes

- **Metrics.** The provisioner/librarian emit Prometheus-ready counters through the `metrics`
  facade (visible on `/metrics` when the `metrics` feature's recorder is installed):
  `mycelium_artifact_installs_{started,completed}_total`,
  `mycelium_artifact_installs_failed_total{stage=fetch|verify|place|activation|resources|host|deadline|panicked}`,
  `mycelium_artifact_ineligible_skips_total{reason=kind_not_declared|no_runtime|budget|memory|disk}` (the
  resource-election tripwire — a storm here means the fleet can't fit an artifact),
  `mycelium_artifact_probe_withdrawals_total`, and
  `mycelium_artifact_librarian_{published,tombstoned}_total`.

- **Size ceiling.** `artifact.fetch` rides the gossip frame (`MAX_FRAME_BYTES` =
  10 MiB). Larger artifacts want the bulk transport
  (`ServiceHandle::bulk_serve`). Typical WASM components are well under.
- **The prefetch step.** `MeshArtifactSource::fetch` serves from a local cache;
  bytes must be `prefetch`ed (async, verified) before a synchronous `provision`
  reads them. The autonomic `Provisioner` and the `catalog` example both account
  for this; if you wire it by hand, prefetch first.
- **Eviction / GC.** Catalogue entries are ordinary KV; tombstone an entry to
  withdraw it. Held artifact bytes live as long as the serving node holds them.
- **Durability — the library tier.** For bytes that must outlive any serving node,
  use the durable library: `FsLibrarySource` (a content-addressed blob directory +
  signed `Manifest`) or any HTTP(S) blob store via `HttpLibrarySource` +
  `PrefetchingSource` (egress-gated, credential headers; implement `BlobFetcher`
  for vendor SDKs). A node takes the **librarian** role with `spawn_librarian` —
  it serves the bytes, advertises `artifact/librarian` for discovery
  (`MeshArtifactSource::resolving` finds it; no hardcoded node-ids), and keeps the
  catalogue reconciled to the manifest. The library is an *origin tier*, never a
  mandatory read path — peers that pulled an artifact serve the same verified
  bytes. Design record: [design/artifact-library.md](../design/artifact-library.md);
  live demos: the coop `catalog` example (origin dies, installs continue) and
  `model_deploy` (manual — a real GGUF deployed end-to-end into Ollama, generating
  real tokens).

### Sharing a catalogue across clusters

The catalogue is the **per-cluster** gossip KV — it does *not* automatically span
clusters. But because an `InstallableEntry` is **content-addressed and
signed**, and its signature names no fleet, the *same* artifact is byte-identical and verifies identically in
every cluster, so an org-wide catalogue is a publishing pattern, not missing
machinery:

1. **Publish the same signed entry into each cluster** (CI runs `publish_installable`
   against each cluster's gateway/seed). The hash + signature mean a runtime in any
   cluster pulls and verifies the exact same bytes.
2. **Serve the bytes from a shared store.** Point `serve_artifacts` at a common
   object store (S3 / OCI registry / artifact server) that all clusters can reach,
   or let one bridge node in each cluster mirror from it — so you publish bytes once
   and every cluster's mesh fetch resolves them.

What Mycelium deliberately does *not* provide is a cross-cluster catalogue **sync
daemon** — that would re-introduce a coordinator. Cross-*domain* capability
*discovery* (which domain offers what) is the federation story instead — see the
[AgentFacts](../operate/watching-the-fleet.md#show-the-outside-what-a-node-is) edge and the `federation_facts`
demo; artifact-byte distribution stays the publish-per-cluster + shared-store
pattern above.

---

## Solution/Dev — authoring & publishing an artifact

### 1 · Author the deployable component

Artifacts are WASM components built against the host's WIT world. The reference
fixture is [`mycelium-wasm-host/tests/fixtures/echo-component/`](../../mycelium-wasm-host/tests/fixtures/echo-component/)
(the `wit/` interface + a `build.sh`); the host boundary is documented in the
[`mycelium-wasm-host`](../../mycelium-wasm-host/) crate. A component exports an
`invoke(payload) -> result` and may import the host's confined `kv` (scoped to
its `comp/{node}/{ns}/` subtree). Build it to a `.wasm` and you have your bytes.

```bash
# in mycelium-wasm-host/tests/fixtures/echo-component/
./build.sh        # → echo_component.wasm
```

### 2 · Declare the footprint, sign, and publish to the library

The publish step runs in CI (no node, no mesh). **Describe** the artifact in a TOML file a reviewer
can read — its kind, the capability it will provide, and the resource footprint — and let the tool
derive the signed manifest line from it (`docs/plans/design-time-tooling.md` D10):

```toml
# artifacts/route-optimizer.toml
kind             = "wasm-component"          # wasm-component | blob
bytes            = "build/route_optimizer.wasm"
est_install_secs = 1
[provides]
ns = "route"
name = "optimize"
  [provides.attrs]
  engine = { version = "1.4.0" }
[requires]                                   # the signed footprint — see below
disk_bytes = 0
mem_bytes  = 67108864
```

```sh
# the key: the file `mycelium-artifact keygen` wrote, or its text in a variable
mycelium-artifact publish artifacts/route-optimizer.toml --library /srv/mycelium-library --key-env PUBLISHER_KEY
mycelium-artifact list   /srv/mycelium-library                       # the manifest, in the description shape
mycelium-artifact verify /srv/mycelium-library --trusted pair:<hex> --descriptions artifacts/
mycelium-artifact verify /srv/mycelium-library --unit deploy/units/host.toml       # what a node with this unit refuses
```

`publish` stores the bytes content-addressed, builds and signs the entry, and appends the manifest
line (idempotent: the same bytes are one line and one blob). Re-running a publish of the same content keeps the line it
has, a reviewer's acceptance with it, until the line is [due for renewal](#keys-fleets-and-expiry); any change to the content drops
the acceptance, since the review was of other content. A name every node refuses is refused here, before a byte is stored: one
of the shadow lane's (`shadow_name`, `shadow_namespace`) or of the substrate's (`reserved_namespace`). In a directory a blob already at the address is checked — its size, then its hash, streamed — and replaced if
damaged, at the cost of one more read of it (the publish already read and hashed the source bytes). To an object store the bytes are
put again each time. The manifest (`manifest` in the
library directory) is **line-hex**: one signed `InstallableEntry` per line, the lowercase hex of its
canonical encoding, signature included. A malformed line is an error, not a skip. `list` renders every line back into the
description shape with the content address and the signer shown, as TOML a description reader parses back (keys
quoted where TOML needs it, strings escaped as TOML spells them). `verify` exits 1 naming each
problem: a signer outside the trusted keys, a line that has expired, bytes missing from the library, not hashing to their
address or not of the size the line states, an acceptance for other fleets than `--fleet-ca <ca-cert.pem>` names, and — with `--descriptions` — a description whose bytes differ from the **newest** row of its capability (the one published last: a
republished row moves to the end of the manifest, so a rollback to an earlier version reads as the newest),
which is the check a CI job runs so the reviewable file and the signed truth cannot drift. `--trusted` checks only who
signed a line, not whether a node takes it: `verify --unit <unit.toml>` reads one node's `[hosts]` instead — its
trusted publishers and reviewers and its `publisher_namespaces` bindings — and names each line that node refuses
(`namespace_not_bound`, `reserved_namespace`, `shadow_name`, `shadow_namespace`) and each accepted proposal the unit
does not promote, by the rule the provisioner reads. It does not report `contested` or what eligibility refuses
(`kind_not_declared`, footprint, memory cap). `--unit` with `--trusted` or `--reviewer`, or given twice, exits 2;
without `--unit`, a note on stderr says no node's bindings were read. The tool is
the `mycelium-artifact` binary of `mycelium-wasm-host` (feature `stem`). The same in code, for a
pipeline that already has the types: store the bytes in the library, describe them, sign, append:

```rust
use mycelium_wasm_host::{ArtifactKind, FsLibrarySource, InstallableEntry, Manifest,
                         MANIFEST_FILE};
use mycelium::Capability;

let bytes = std::fs::read("my_component.wasm")?;
let library = FsLibrarySource::open("/srv/mycelium-library")?;
let id = library.store(&bytes)?;                        // content address = hash of the bytes

let entry = InstallableEntry::new(Capability::new("route", "optimize"), id)
    .with_kind(ArtifactKind::WasmComponent)             // install dispatch (Blob for models)
    .with_cost(bytes.len() as u64, /* est_install_secs */ 1)
    .with_requirements(/* disk */ 0, /* mem */ 64 << 20) // the resource footprint — see below
    .valid_for_days(365)                                // a signed line says when it stops being good
    .signed_by(&publisher_key)?;                        // a `mycelium::PairKey`, last
Manifest::append_entry(&std::path::Path::new("/srv/mycelium-library").join(MANIFEST_FILE), entry)?;
```

**Declaring `with_requirements(disk_bytes, mem_bytes)`** — what hosting the
artifact *consumes*, as opposed to `with_cost` (the artifact's size, which is signed and held to, and an install estimate):

- `disk_bytes` — the placed footprint at the runtime's placement root. For a
  `Blob` this is the file size; for a `WasmComponent` it is `0` (memory-resident).
- `mem_bytes` — the working set once live. For a model: the loaded size, not the
  file size (a 4 GB quantised model typically wants 5 GB+ activated — weights +
  KV-cache/session overhead; measure with your runtime). For a WASM component:
  the instance memory bound you run it with — **a request honoured only downward** (SR3): the instance's limit is
  the lesser of `mem_bytes` and the host's cap (`[hosts].memory_limit_bytes`, default 256 MiB), `0` gets the cap,
  and an entry whose `mem_bytes` is above the cap is refused at election (`prov.eligible`, reason `memory_cap`),
  never installed with less than it signed for. Declare too little and the component's start-up or growth is
  refused.
- `0` = undeclared = unchecked **for headroom** (for a WASM component, `0` gets the host's cap as its limit, and
  reserves nothing for the headroom check while it may use up to the cap). Declare honestly: nodes **refuse to self-elect**
  for entries whose requirements exceed their headroom
  (`headroom × available − reserved`, default 0.8 — `Provisioner::set_resource_policy`),
  so an undeclared 5 GB model will be attempted by nodes that cannot host it,
  and an over-declared one will be installed by nobody (the
  `ineligible_skips` tripwire tells you which is happening).
- Requirements are **inside the provenance signature** — they are install-safety
  claims. Changing them means re-signing (unlike the cost hints); tampered
  requirements fail `verify_provenance`.

Sign **after** `with_kind`/`with_requirements`. For an ad-hoc publish without a
library (a dev one-off), the `InMemorySource` + `publish_installable` flow above
still works — it just dies with the process.

**Remote blob stores:** blobs can live in any HTTP(S) store, egress-gated, with credential
headers. Two paths, by size. A **small** artifact (a WASM component) goes through
`HttpLibrarySource` + `PrefetchingSource` into memory, bounded at
`DEFAULT_MAX_IN_MEMORY_BYTES` (64 MiB) and **refused by name** past it — the body is read in
pieces and counted, so a chunked response with no `Content-Length` is bounded too. A **large**
artifact (a model) goes through `DiskStagedSource`: pulled in HTTP `Range` pieces
(`RangedBlobFetcher`, `HEAD` for the size, `206` or nothing), hashed as it streams, written to a
node-local staging directory, and served to the blob runtime from disk; peak memory is one piece
whatever the size, and a store that ignores `Range` gets its `200` dropped unread. Implement
`BlobFetcher` (and `RangedBlobFetcher` for large artifacts) for a vendor SDK, or use the shipped
**object-store adapter** (`ObjectStoreFetcher`, feature `object_store`): one URL selects the store —
`s3://bucket/prefix`, `gs://bucket/prefix` or `file:///dir`, and an `https://` URL only where
`object_store` reads it as S3 (a host ending `amazonaws.com` or `r2.cloudflarestorage.com`) — and the
credentials are the node's cloud identity from the environment (an instance or task role, or
`AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY`; `AWS_ENDPOINT` + `AWS_ALLOW_HTTP=true` for an
S3-compatible store), never a file this project defines. It is ranged, so a model
stages to disk in pieces; under a non-empty `egress.allow_hosts` the store is gated on the **endpoint
host it dials** — not the bucket name — before a client is built (2.23.0, `dial_hosts`):

| Store URL | The host to allow |
|---|---|
| `s3://bucket/…` | `AWS_ENDPOINT_URL_S3`'s host, else `AWS_ENDPOINT`'s; otherwise `s3.<region>.amazonaws.com`, the region from `AWS_REGION` / `AWS_DEFAULT_REGION`, default **`us-east-1`** — or `<bucket>.s3.<region>.amazonaws.com` under `AWS_VIRTUAL_HOSTED_STYLE_REQUEST=true`. `.amazonaws.com` (leading dot) covers both. S3 Express is refused |
| `gs://bucket/…` | `storage.googleapis.com`, or `GOOGLE_BASE_URL`'s host |
| `https://<s3 host>/…` | the URL's host, **and** any endpoint variable above that is set |

**Azure and plain HTTPS stores are not built** (ER22, decision D8): the adapter is compiled with
`object_store`'s `aws` and `gcp` features only, so `az://…`, an `https://` URL on a
`*.core.windows.net` host, and an `https://` URL on any host `object_store` does not read as S3 are
refused when the store is opened (`feature for … not enabled`), with or without an allow-list. Blobs on
a plain HTTP(S) server are read by `HttpLibrarySource`, above.

A store that does not pass is refused with `egress policy denies <url>: the store dials <host>`; an
endpoint that cannot be derived, with `egress policy cannot gate <url>: …`. **The manifest lives in the store too**, at `<prefix>/manifest`: a
librarian fronting the store reads it from there (`LibrarianConfig::manifest_source`), and
`mycelium-artifact publish --library s3://bucket/prefix` writes blob and manifest through the same
adapter, so nothing has to be synced down. Without a `manifest_source` the librarian reads the
manifest from the local file at `LibrarianConfig::manifest_path`. That is what the stem binary
does: `mycelium-stem --librarian <manifest>` sets `manifest_source: None`, so a stem librarian
in front of a remote store needs the manifest file synced down to its node (a CI artifact, a
cron `curl`, or a mounted volume) while the bytes stay remote — the librarian mirrors what its
manifest names (`PrefetchingSource::prefetch_all`). A stem's byte sources are a library directory
(`--library <dir>`), **an object store by URL** (`--library s3://bucket/prefix`, `StemSource::Store` —
zero-gaps Z1: credentials from the environment, the endpoint gated by the node's egress policy (table above), every blob
staged by ranged pull; a librarian over a store takes `--manifest-source <url>` and mirrors what the
manifest names to its stage, so peers without credentials pull from it) or a mesh pull from a
librarian (`StemSource::Library`, `StemSource::Mesh`); the mesh
pull **stages to disk** through the same `DiskStagedSource` — a component in one `artifact.fetch`, a
blob past the frame cap in `artifact.fetch_range` pieces of 4 MiB (`MeshRangedFetcher`, zero-gaps Z3)
— under `<placement_root>/stage-<node>` (`--stage-dir`), and re-serves what it staged in ranges too.

**What a stem stages.** Only what it could install: a line a trusted publisher signed, of a kind it declares, inside its publisher's
binding and not expired. Staging runs beside the provisioning rounds, four artifacts at a time, the ones never tried first, so a
holder that does not answer holds up no install. Until its bytes are here a line is passed over (`not_staged`).

Anybody in the fleet can say that they hold an artifact. A holder that answers with fewer bytes than were asked for, or with wrong ones, is not asked
for that artifact again for five minutes, and is asked last for any other (`mycelium_artifact_holder_wrong_bytes_total`, and a warning that names it).
One that does not answer is asked last. A pull that comes in slower than 256 KiB a second, after its first 30 seconds, is given up and tried again.
**On a site with a slow line lower that** with `--stage-least-kib-per-sec`: 256 KiB a second is about 2 Mbit/s, and four pulls share the line. The lower it is,
the longer a holder that means harm can keep one of the four places.

The stage has a limit in all, 256 GiB unless `--stage-limit-gib` says otherwise. When an artifact would not fit, the stem removes files from the stage, one
at a time, until it does. It removes only files it fetched itself (`.staged` lists them) and that no line it could install has named for five minutes, and none if that would not
be enough. **Where `.staged` is missing, or the files were there before a stem that keeps it, it removes nothing**, and a full stage refuses every artifact: stop
the stem, empty the directory and start it. A `--stage-dir` that holds a `manifest` is a library, and the stem does not start with it. If the artifact
still does not fit, it is refused (`mycelium_artifact_stage_refused_total{reason="stage_full"}`) and asked for again later.

**What the librarian does with its manifest** (ER18). The mirror that stages a store's blobs reads the manifest
reconciliation reads — `--manifest-source` when given, else the library's own — so the stage holds what the catalogue
announces. An **absent** manifest (a wrong path, an unmounted volume, a store manifest not yet written) is not a
library that withdrew everything: while the catalogue holds the publisher's rows the pass is skipped, warned and counted
(`mycelium_artifact_librarian_manifest_absent_total`), and nothing is tombstoned; an *empty* manifest that exists still
withdraws them. A key the manifest carries on two lines is read as its last line, so the pass settles instead of
republishing every time. Opening a stage directory removes the `.part` files an earlier run left half-written (a
shutdown mid-mirror) — any part without this process's boot nonce, so a restart that reuses the pid is still an
earlier run — counted as `mycelium_artifact_stage_parts_swept_total`; one stage directory belongs to one process, and a
librarian over a store defaults to its own, `$TMPDIR/mycelium-librarian-stage-<node>`. To withdraw a whole catalogue,
publish an empty manifest: an absent one is not a withdrawal.

**The tool against a store.** `mycelium-artifact` opens a store URL only when built with the
`object_store` feature, beside the `stem` feature the binary needs:

```sh
cargo build -p mycelium-wasm-host --features stem,object_store --bin mycelium-artifact
```

The stem Docker image (`docker/Dockerfile.stem`) and the published binaries build the tool with
`stem,gateway,llm,object_store,compliance`, so their `mycelium-artifact` reads an `s3://` library; a
build without `object_store` refuses one with *a store URL needs a build with the object_store
feature*. The tool's store requests pass the egress policy read
from `MYCELIUM_EGRESS_ALLOW_HOSTS` — a comma-separated host allowlist, where an entry starting with
`.` matches that domain and its subdomains. List the store's **endpoint** host, as in the table above —
a bucket name on the list admits nothing. Unset (or empty) allows every host, as `EgressPolicy`'s
default does.

### 3 · How another node installs it

> **How a host gets there in the first place.** The node that installs is itself a *direct*
> deployment — an image with the mesh binary, the wasm host, a provisioner, the runtimes for the
> kinds its `[hosts]` table names, the publisher keys it trusts and its egress policy. The whole
> workflow, from the unit files through the offline check to what the fleet reports back, is
> [capability lifecycle](../operate/capability-lifecycle.md); this section is its step 4 and step 5.

The installing node needs no configuration beyond being in the cluster and its operator's binding of the
publisher's key (`bindings` below, what a stem reads from `[hosts].publisher_namespaces`):

```rust
use mycelium_wasm_host::{librarian_filter, ArtifactKind, InstallableCatalog, MeshArtifactSource,
                         PublisherBindings, WasmHost, HostState};
use mycelium::capability::NamespacePattern;
use mycelium::CapFilter;

let filter = CapFilter::new("route", "optimize");
// The gossiped catalogue, narrowed to the kind this host runs: `resolve_bound` leaves the kind to the caller, and a
// cheaper trusted line of another kind (a blob) would otherwise be chosen and fail to instantiate every time.
let mut catalog = InstallableCatalog::new();
for line in InstallableCatalog::from_kv(&agent.kv()).entries() {
    if line.kind == ArtifactKind::WasmComponent { catalog.add(line.clone()); }
}
// The operator's binding: `trusted_pub` may provide `route` here (a key bound nowhere provides nothing).
let mut bindings = PublisherBindings::new();
bindings.bind(trusted_pub, vec![NamespacePattern::parse("route")?])?;
// Check, then choose: only lines `trusted_pub` signed inside its binding, and no proposal a listed reviewer has not accepted.
let entry = catalog.resolve_bound(&filter, &[trusted_pub], &bindings, &[]).expect("a trusted line").clone();

// Holders are DISCOVERED via the capability ring — no node-ids in installer code.
let src = MeshArtifactSource::resolving(agent.clone(), librarian_filter(), timeout);
src.prefetch(&entry.artifact).await;                       // pull bytes over the mesh (verified)

let host = WasmHost::new()?;
let state = HostState::new(agent.node_id().clone(), entry.provides.namespace.clone(),
                           agent.kv(), agent.mesh());
let mut instance = host.provision(&src, &entry.artifact, state)?;  // verify + instantiate
// register an rpc handler on `cap_invoke_kind(ns, name)`, advertise `entry.provides`, serve.
```

`resolve_bound` checks before it chooses. Choosing first — `resolve_best`, then `verify_provenance` on the one line
it returned — lets any member gossip an unsigned line with a smaller `size_bytes`: that line is chosen every time, the
check refuses it every time, and the trusted line is never reached. `resolve_best` checks nothing; it is for asking
whether the catalogue names a capability at all. `resolve_bound` does not read what depends on the node (a runtime
for the line's kind, budget, headroom), which a `Provisioner` does.

The fully wired version (publisher + installer + caller, with the serve loop) is
[`examples/coop/src/bin/catalog.rs`](../../examples/coop/src/bin/catalog.rs).

### Doing it autonomically

Hand-wiring is for understanding; production nodes run the `Provisioner`
(register a `BlobRuntime` for model artifacts alongside the built-in WASM
runtime). It applies everything above automatically per round: provenance
policy, kind dispatch, **and the resource-eligibility check** — a node whose
free memory/disk (minus in-flight reservations) can't fit an entry's declared
requirements silently never elects; some node that fits does.

The [`provisioning`](../../examples/coop/src/bin/provisioning.rs) flagship runs
this loop *on demand*: a `Provisioner` watches for unmet demand and installs the
matching artifact automatically. That demo uses a node-local `InMemorySource`
shortcut (single process); point its `catalog` at `InstallableCatalog::from_kv`
and its `source` at a (prefetched) `MeshArtifactSource` for the cluster-wide
version shown here — see the [patterns chapter](../guide/14-patterns-and-pitfalls.md)
§10.
