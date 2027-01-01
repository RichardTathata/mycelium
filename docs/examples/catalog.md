---
source: examples/coop/src/bin/catalog.rs
members: [examples/coop/src/bin/catalog_viz.rs]
scene: docs/examples/scenes/catalog.scene.jsonl
chapter: 5
themes: [develop, operate, secure]
capabilities: [GC5, GC14]
patterns: [P12]
ci: "✓"
---

# Install a tool after the library it came from is gone

## In brief

The Food-Rescue Co-op of Riverside uses a small tool that works out delivery routes. Somebody publishes it once. Every
depot that needs it should be able to install it, also next month, and also when the machine that first offered it has
been switched off. And no depot should install a tool that only claims to be the right one.

Here the tool is listed in a catalogue that every node holds. Each entry is signed and names the tool by a fingerprint
of its bytes. So it does not matter who hands the bytes over: whoever fetches them can check them.

In this example you will:

- sign a component and put it into a library on disk;
- let one node, the librarian, list it for all the others;
- install it on a second node, and call it from a third;
- stop the first node, delete the library, and install the component on a new node.

<div class="flow-player" id="catalog-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/catalog.scene.jsonl"
     data-flow-label="A component is installed twice, the second time without its origin">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: The library is gone, and a new node still installs the tool
  accDescr: A signed component is put into a library. A librarian node serves it and lists it in the catalogue. One node installs it and keeps a copy. The librarian stops and the library is deleted, and a node that joins later installs the same component from the copy.
  c_ci["publisher"]
  c_lib[("library")]
  c_li(("librarian"))
  c_in(("installer"))
  c_ca(("caller"))
  c_la(("late"))
  c_ci -->|"① publish"| c_lib
  c_lib -->|"② list: take out"| c_li
  c_li -->|"② list: gossip"| c_in
  c_li -->|"② list: gossip"| c_ca
  c_li -->|"③ install"| c_in
  c_ca -->|"④ call it: call"| c_in
  c_in -->|"④ call it: answer"| c_ca
  c_li -->|"⑤ the origin is gone"| c_li
  c_in -->|"⑥ a late node installs: gossip"| c_la
  c_in -->|"⑥ a late node installs: install"| c_la
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. The first build takes a few minutes, because it includes a WebAssembly runtime. From the repository root:

```bash
cargo run -p mycelium-coop-examples --features wasm --bin catalog
```

**You should see** one or two lines for each step. These are the last ones, here with the closing line shortened at
`…`:

<!-- output: examples/coop/ci_smoke.sh::catalog -->
```text
[cluster] librarian dead + library deleted — origin tier is gone
…
[late] joined after the origin died — installed from a peer cache and ran it
…
All assertions passed — runtime-read bytes → durable library → librarian → discovered pull → provisioned → origin killed → late joiner installed from a peer cache. …
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The installer finds the signed entry in the
catalogue. The entry verifies under the publisher's key, and not under another. The bytes arrive from a node that was
looked up and not named. The caller gets the component's answer. After the librarian has stopped and the library is
deleted, a new node finds the entry, fetches the bytes and runs the component.

**What is a stand-in.** The route tool is a test component that gives back what it is sent, so no route is worked out.
The nodes run in one process, each with its own port. The publisher's key is made from a fixed number.

**What was in force.** The nodes talk over TLS, with certificates made for this run. The co-op's programs are built with
the library's `tls` feature, which is not in its default build. The installer trusts one publisher, and that publisher
may provide only the two names that the program lists. Components run inside a WebAssembly sandbox.

**What it does not exercise.**

- **Limitation:** whether the tool is any good, or safe. A signature says who published it
  ([the signed catalogue: what it guarantees, and what it does not](../features/signed-catalogue.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** taking a published tool back. Any member can offer a removed entry again until the entry's time runs
  out ([the same page](../features/signed-catalogue.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a copy that has gone too. If no node has the bytes and the library is deleted, nobody can install the
  tool ([the artifact library](../features/artifact-library.md)).
- **Limitation:** a node that decides by itself to install. Here the program does each step by hand
  ([a stem fleet](first-stem-fleet.md) does it without).

## Walkthrough

### ① Sign it and put it into the library

<a class="flow-step" id="step-1" href="#catalog-flow" data-flow-step="1">▶ Show this step</a>

No node takes part in this. `store` keeps the bytes and answers with their fingerprint. The entry says what the
component provides and how long the entry is valid, and the publisher signs it.

<!-- snippet: examples/coop/src/bin/catalog.rs#publish -->
```rust title="examples/coop/src/bin/catalog.rs"
let library = Arc::new(FsLibrarySource::open(&lib_dir)?);
let artifact_id = library.store(&optimizer_wasm)?;
let entry = InstallableEntry::new(Capability::new("route", "optimize"), artifact_id)
    .with_cost(optimizer_wasm.len() as u64, 1)
    .valid_for_days(365).signed_by(&publisher_key).unwrap();
Manifest::from_entries(vec![entry]).save(&lib_dir.join(MANIFEST_FILE))?;
```

### ② A librarian lists it

<a class="flow-step" id="step-2" href="#catalog-flow" data-flow-step="2">▶ Show this step</a>

One node gets the job of librarian. It serves the bytes in the library and keeps the catalogue in step with the list
that the publisher signed. It has the publisher's public key and not the secret one.

<!-- snippet: examples/coop/src/bin/catalog.rs#librarian -->
```rust title="examples/coop/src/bin/catalog.rs"
let librarian_role = spawn_librarian(
    Arc::clone(&librarian.agent),
    Arc::clone(&library) as Arc<_>,
    LibrarianConfig::new(lib_dir.join(MANIFEST_FILE), publisher_pub, Duration::from_millis(500)),
);
```

### ③ Another node installs it

<a class="flow-step" id="step-3" href="#catalog-flow" data-flow-step="3">▶ Show this step</a>

The installer looks for a component that provides `route/optimize`. Entries that no trusted publisher has signed are
left out before it chooses.

<!-- snippet: examples/coop/src/bin/catalog.rs#choose -->
```rust title="examples/coop/src/bin/catalog.rs"
let entry = trusted_line(&installer.agent.kv(), &filter, ArtifactKind::WasmComponent, &[publisher_pub], &[]).expect("entry");
```

It does not know which node has the bytes. It asks for any node that says it can hand out components:

<!-- snippet: examples/coop/src/bin/catalog.rs#pull -->
```rust title="examples/coop/src/bin/catalog.rs"
let mesh_source = Arc::new(MeshArtifactSource::resolving(
    Arc::clone(&installer.agent), librarian_filter(), Duration::from_secs(3)));
```

`provision` checks the bytes against the fingerprint in the entry and starts the component. Code that comes from
outside runs on a thread of its own, away from the node's own work.

<!-- snippet: examples/coop/src/bin/catalog.rs#install -->
```rust title="examples/coop/src/bin/catalog.rs"
let (src, id) = (Arc::clone(&mesh_source), entry.artifact);
let instance = tokio::task::spawn_blocking(move || host.provision(&*src, &id, state))
    .await?
    .expect("provision (fetch from cache + verify + instantiate)");
```

Last, the installer offers its checked copy to others, in the same way as the librarian does:

<!-- snippet: examples/coop/src/bin/catalog.rs#serve-copy -->
```rust title="examples/coop/src/bin/catalog.rs"
let _peer_serve = serve_artifacts(
    Arc::clone(&installer.agent), Arc::clone(&mesh_source) as Arc<_>);
let _peer_cap = installer.agent.capabilities().advertise_capability(
    Capability::new(LIBRARIAN_NS, LIBRARIAN_NAME), Duration::from_secs(5));
```

### ④ A third node calls it

<a class="flow-step" id="step-4" href="#catalog-flow" data-flow-step="4">▶ Show this step</a>

<!-- snippet: examples/coop/src/bin/catalog.rs#call -->
```rust title="examples/coop/src/bin/catalog.rs"
let (provider, _) = caller.agent.capabilities().resolve(&filter).into_iter().next().unwrap();
let reply = caller.agent.service()
    .rpc_call(provider, Arc::clone(&invoke_kind), b"optimize-this-route".to_vec(), Duration::from_secs(5))
    .await?;
```

### ⑤ The librarian stops and the library is deleted

<a class="flow-step" id="step-5" href="#catalog-flow" data-flow-step="5">▶ Show this step</a>

<!-- snippet: examples/coop/src/bin/catalog.rs#origin-gone -->
```rust title="examples/coop/src/bin/catalog.rs"
drop(librarian_role);          // retracts artifact/librarian + stops serve/sync
librarian.shutdown().await;
std::fs::remove_dir_all(&lib_dir)?;
```

The entry stays in the catalogue, because the catalogue is not on the librarian: every node holds it.

### ⑥ A new node installs it all the same

<a class="flow-step" id="step-6" href="#catalog-flow" data-flow-step="6">▶ Show this step</a>

The new node joins through the installer. It runs the same code as in step ③, and the only node left that hands out
components is the installer.

<!-- snippet: examples/coop/src/bin/catalog.rs#late -->
```rust title="examples/coop/src/bin/catalog.rs"
let late_source = MeshArtifactSource::resolving(
    Arc::clone(&late.agent), librarian_filter(), Duration::from_secs(3));
```

## What to try next

- Leave out the two statements in step ③ with which the installer offers its copy, `_peer_serve` and `_peer_cap`. The new node still finds the entry and finds
  nobody who has the bytes, and the run stops there.
- Write `.signed_by(&PairKey::for_demo(43))` in step ①, and leave `publisher_key` as it is, because the trusted key is made
  from it. The librarian and the installer do not
  accept the entry, and the run stops where the installer looks for it.
- Watch it: `cargo run -p mycelium-coop-examples --features wasm,metrics --bin catalog_viz`, then open
  `http://127.0.0.1:8098/`. It runs until you stop it.

## Where this matters

- [Developer](../develop/README.md): publish a component once and let any node install it.
- [Operations](../operate/README.md): the library can be down without stopping installs, as long as one node has a copy.
- [Security](../secure/README.md): every install checks a signature and a fingerprint, whoever hands over the bytes.
- Go deeper: [the signed catalogue](../features/signed-catalogue.md), [the artifact
  library](../features/artifact-library.md) and [artifacts in operation](../operations/artifacts.md).
- Before: [a stem fleet](first-stem-fleet.md), where nodes install what is missing by themselves.

## Tested by

- The CI job **Food-Rescue Co-op example suite** runs this example on every change (✓), and fails when an assertion
  does.
- The browser version, `catalog_viz`, is compiled in CI and not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
