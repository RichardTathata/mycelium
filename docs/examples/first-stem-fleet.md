---
source: mycelium-wasm-host/examples/first_stem_fleet.rs
scene: docs/examples/scenes/first-stem-fleet.scene.jsonl
recorded_from: mycelium-wasm-host/examples/first_stem_fleet.rs
chapter: 1
spine: 1
themes: [develop, operate, secure]
features: [stem, demand-provisioning, presence-bands, signed-catalogue]
patterns: [P12, P13]
ci: "✓"
---

# A stem fleet grows the capability it lacks, and re-heals it

## In brief

The Riverside Seed Library runs a few spare machines and wants one small service always answering, without
anyone choosing which machine runs it. Here the service is a stand-in, `demo/echo`, and the machines are three
generic hosts, called stems, that share one unit file: it asks for exactly two providers of `demo/echo` and trusts
one publisher for it. No stem is told what to run. Each stem sees the fleet below its floor, elects itself,
installs the signed component from the catalogue and advertises it; when one stops, the spare one does the same.

In this example you will:

- publish one signed catalogue entry and declare a floor of two providers for it;
- watch stems elect themselves and install the entry from a trusted, namespace-bound publisher;
- call the capability by discovery, not by address;
- stop a provider and see the standby restore the floor, with no operator acting.

<div class="flow-player" id="fleet-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/first-stem-fleet.scene.jsonl"
     data-flow-trace="examples/traces/first-stem-fleet.jsonl"
     data-flow-lead="recorded"
     data-flow-label="Three stems grow demo/echo and re-heal it"
     data-flow-record="cargo run -p mycelium-wasm-host --example first_stem_fleet -- --record docs/examples/traces/first-stem-fleet.jsonl">
<p>On the documentation site, an animated diagram plays here: a recorded run of this example when the build has
one, and the authored illustration of the pattern otherwise. The diagram below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A stem fleet grows the capability it lacks, and re-heals it
  accDescr: Three stems share one unit file that asks for two providers of demo/echo. Two elect themselves, install the signed component from the catalogue and serve it. When one stops, the third installs it and the floor of two is met again.
  subgraph c_stems["stems ×3 · one unit file"]
    c_s0(("stem-0"))
    c_s1(("stem-1"))
    c_s2(("stem-2"))
  end
  c_seed(("seed · caller"))
  c_cat[("signed catalogue")]
  c_cat -->|"① publish"| c_s0
  c_cat -->|"① publish"| c_s1
  c_cat -->|"① publish"| c_s2
  c_s0 -->|"② self-elect"| c_s0
  c_cat -->|"③ signed install"| c_s0
  c_cat -->|"③ signed install"| c_s1
  c_s0 -->|"④ serve: gossip"| c_seed
  c_s1 -->|"④ serve: gossip"| c_seed
  c_seed -->|"④ serve: call"| c_s0
  c_s0 -->|"④ serve: answer"| c_seed
  c_s0 -->|"⑤ provider stops"| c_s0
  c_cat -->|"⑥ re-heal: install"| c_s2
  c_s2 -->|"⑥ re-heal: gossip"| c_seed
```

## Run it

You need the repository's Rust toolchain and permission to bind loopback sockets. From the repository root:

```bash
cargo run -p mycelium-wasm-host --example first_stem_fleet
```

To record the run for the diagram at the top of this page, and to build and serve the site:

```bash
cargo run -p mycelium-wasm-host --example first_stem_fleet -- --record docs/examples/traces/first-stem-fleet.jsonl
pip install -r docs/requirements-docs.txt
python3 scripts/build-docs-site.py --serve
```

The [trace format](traces/FORMAT.md) (version 2) describes what the recorder writes.

**You should see**, after the declaration it prints (the node addresses vary from run to run;
`…` is a line that only a run with an export path prints):

<!-- output: examples::first_stem_fleet -->
```text
PASS: two generic hosts installed demo/echo; one remains available
PASS: discovered provider echoed hello stem
…
PASS: observed providers map to units that declare WASM hosting
PASS: remaining hosts restored the declared floor after graceful removal
```

With `--record`, one more line follows: `PASS: recorded the run to …`, with the number of events and decisions.

## What this run shows, and what it does not

**What it asserts.** The run exits non-zero unless the seed resolves exactly two `demo/echo` providers and
exactly two stems host it; those two agree for a full declare-and-tick cycle; a provider found by discovery
echoes `hello stem`; `wire-check` says the three declarations can host the floor, and each observed provider maps
to a unit that declares WASM hosting; and, after one hosting stem stops, the seed again resolves two providers,
none of them the stopped one, and both remaining stems host. With `--record`, the recorder also checks that the
six walkthrough steps were seen in order, that the seed resolved two providers before the stop, and that a stem
other than the stopped one completed an install after it; it exits non-zero otherwise, and leaves no trace. The
example's tests feed those checks runs that go wrong, so each is shown to fail. Recording only reads: each stem's
decisions go to a sink the recorder taps, and a decision sink never changes a decision, so `--record` runs the
same fleet as the plain command. What it prints beyond those lines (the declaration, the export path) is not
checked.

**What is a stand-in.** Everything runs in one process on loopback: four nodes (the seed and three stems) share
one runtime, so no message crosses a machine boundary. The component is a checked-in echo fixture, signed with a
key made from fixed bytes that the example prints as a demo key. Self-election is set to always elect
(`self_elect_p = 1.0`), so all three stems may install at first and the third withdraws above the ceiling
(`prov.shed`); the authored illustration shows the two-stem path and a recording shows what this run did.

**What was in force.** The default development settings: no TLS, no CA admission, no audit trail, no
authentication on the call. The unit file binds the publisher to `demo/echo`
(`[hosts].publisher_namespaces`), so the install is refused for any other namespace. The stop is graceful
(`Stem::stop`, then `shutdown`), not a crash.

**What it does not exercise.**

- **Limitation:** a crash, a partition or a restart. The provider stops cleanly; nothing is killed, cut off or
  restarted from disk, so recovery after a crash is not shown here
  ([what is proven: the teaching checks](../operations/what-is-proven.md#developer-teaching-checks-added-2026-10-02)).
- **Limitation:** more than one machine, and scale. Four nodes on one host; multi-machine recovery and a fleet at
  scale are separate claims
  ([what is proven: the nightly scale runner](../operations/what-is-proven.md#v1-nightly-scale-runner)).
- **Limitation:** a deployment. No named third-party deployment runs this
  ([what is proven: deployments](../operations/what-is-proven.md#named-third-party-production-deployment)).
- **Limitation:** the floor is a target the fleet converges to, not a count it guarantees at every instant; the
  example waits for it, and a recording may show the band at three, or the gap after the stop not at all
  ([presence bands](../features/presence-bands.md)).

## Walkthrough

### ① The library publishes a signed entry

<a class="flow-step" id="step-1" href="#fleet-flow" data-flow-step="1">▶ Show this step</a>

The seed runs a librarian over a local library: one artifact, the echo component, listed in a manifest entry
signed by the publisher key. The librarian publishes the entry into the gossip KV, where every stem reads it as
`installable/demo/echo/{artifact-hex}`.

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#library -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
let lib_dir = std::env::temp_dir().join(format!(
    "mycelium-first-fleet-{}-{}",
    std::process::id(),
    alloc_port()
));
let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
let key = PairKey::for_demo(7);
let artifact = lib.store(ECHO_COMPONENT).unwrap();
let entry = InstallableEntry::new(Capability::new("demo", "echo"), artifact)
    .with_cost(ECHO_COMPONENT.len() as u64, 1)
    .valid_for_days(365).signed_by(&key).unwrap();
Manifest::from_entries(vec![entry])
    .save(&lib_dir.join(MANIFEST_FILE))
    .unwrap();
let seed = agent(alloc_port(), None, None).await;
let _librarian = spawn_librarian(
    Arc::clone(&seed),
    Arc::clone(&lib) as Arc<_>,
    LibrarianConfig::new(lib_dir.join(MANIFEST_FILE), key.id(), Duration::from_millis(200)),
);
```

The unit file every stem starts with trusts that publisher, binds it to `demo/echo`, and asks for a floor and a
ceiling of two:

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#declare -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
    let units_toml = format!(
        r#"principal = "stem"

[hosts]
kinds = ["wasm-component"]
trusted_publishers = ["pair:{publisher_hex}"]
publisher_namespaces = {{ "pair:{publisher_hex}" = ["demo/echo"] }}

[[presence]]
ns = "demo"
name = "echo"
min_providers = 2
max_providers = 2

[[requirement]]
ns = "demo"
name = "echo"
"#
    );
```

1. `[[presence]]` is the band: `min_providers` is the floor, `max_providers` the ceiling.
2. `publisher_namespaces` limits what the trusted key may provide; an entry it signs for another name is refused.
3. `[[requirement]]` says the fleet itself wants `demo/echo`. Each provisioning round runs two passes: the demand
   pass answers a requirement no live provider meets (`prov.demand_response`), and the floor pass keeps the band's
   floor (`prov.presence_floor`). Declaring both is what makes step 3 start on demand and step 6 on the floor.

### ② Stems see the gap and elect themselves

<a class="flow-step" id="step-2" href="#fleet-flow" data-flow-step="2">▶ Show this step</a>

Each stem runs a provisioning round on its own tick. With no provider live, the requirement is unmet and the fleet
is below its floor, so the round asks `prov.self_election`; here it always elects. The chevron marks a stem that
took the job.

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#stems -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
let mut opts = StemOptions::default();
opts.source = StemSource::Mesh {
    timeout: Duration::from_secs(5),
};
opts.tick = Duration::from_millis(300);
opts.self_elect_p = 1.0;
opts.declare_interval = Duration::from_secs(2);
opts.reprobe_every = Duration::from_secs(1);
opts.trace = None;
opts.stage_dir = None;
opts.max_stage_bytes = mycelium_wasm_host::DEFAULT_MAX_STAGE_BYTES;
let mut fleet: Vec<(Arc<GossipAgent>, Stem)> = Vec::new();
for _ in 0..3 {
    let a = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port()), Some(&units)).await;
    let mut stem_opts = opts.clone();
    // With --record, each stem's provisioning decisions go to a sink the recorder taps.
    if let Some(r) = &recorder {
        stem_opts.trace = Some(r.lock().unwrap().stem(&a));
    }
    let s = Stem::start(Arc::clone(&a), &units, stem_opts).unwrap();
    fleet.push((a, s));
}
```

1. The three stems are identical: the same unit file and the same options. Nothing assigns one of them.
2. With `--record`, each stem gets a decision sink (`StemOptions::trace`); the recorder only reads it.

### ③ A signed install

<a class="flow-step" id="step-3" href="#fleet-flow" data-flow-step="3">▶ Show this step</a>

The elected stem resolves the catalogue entry, checks that a trusted publisher bound to `demo/echo` signed it,
and starts installing it. No provider is live, so the requirement is unmet, and the demand pass, which runs
before the floor pass in each round, starts the install (`prov.demand_response`, reason `unmet_demand_live`).
The chip is dashed while the install runs and the component's probe has not yet passed.

### ④ Serve: advertise, discover, call

<a class="flow-step" id="step-4" href="#fleet-flow" data-flow-step="4">▶ Show this step</a>

When the install completes (`prov.install`, `completed`), the stem advertises `cap/{node_id}/demo/echo`. The
seed never learns an address: it resolves `demo/echo` and waits until it sees two providers.

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#floor -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
let converged = wait_until(90, || live(&seed) == 2).await;
assert!(
    converged,
    "the fleet converges to the presence floor: {} live",
    live(&seed)
);
```

Then it calls one of the providers it discovered:

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#call -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
let provider = settled[0].clone();
if let Some(r) = &recorder {
    // Take every decision made so far first, so none made before the call is stamped after it.
    let mut r = r.lock().unwrap();
    r.observe(&seed, &filter);
    r.push(flow::Obs::Call(provider.clone()));
}
let reply = seed
    .service()
    .rpc_call(
        provider.clone(),
        cap_invoke_kind("demo", "echo"),
        b"hello stem".to_vec(),
        Duration::from_secs(5),
    )
    .await
    .unwrap();
assert_eq!(reply.as_ref(), b"hello stem");
```

1. `cap_invoke_kind("demo", "echo")` names the capability, not the node.
2. The reply is the component's own output, checked byte for byte.

### ⑤ A provider stops

<a class="flow-step" id="step-5" href="#fleet-flow" data-flow-step="5">▶ Show this step</a>

The example stops one hosting stem and shuts its node down. Its advertisement leaves the seed's view, and the
fleet is below its floor again.

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#stop -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
let victim = hosting[0];
let (dead_agent, dead_stem) = fleet.remove(victim);
let removed = dead_agent.node_id().clone();
if let Some(r) = &recorder {
    // Take every decision made before the stop first, so none can be read as the standby's answer to it.
    let mut r = r.lock().unwrap();
    r.observe(&seed, &filter);
    r.push(flow::Obs::Stopped(removed.clone()));
}
dead_stem.stop().await;
dead_agent.shutdown().await;
```

### ⑥ The fleet re-heals

<a class="flow-step" id="step-6" href="#fleet-flow" data-flow-step="6">▶ Show this step</a>

The standby stem's next round sees one provider against a floor of two. The requirement is met (one provider is
live), so this time the floor pass starts the install (`prov.presence_floor`, reason `below_floor`): the standby
elects itself and installs the same signed entry, and the seed resolves two providers again. The example only
waits for it.

<!-- snippet: mycelium-wasm-host/examples/first_stem_fleet.rs#reheal -->
```rust title="mycelium-wasm-host/examples/first_stem_fleet.rs"
// Recovery may happen between observations; do not require seeing a transient gap.
let rehealed = wait_until(90, || {
    let providers = seed.capabilities().resolve(&filter);
    providers.len() == 2 && providers.iter().all(|(node, _)| node != &removed)
})
.await;
assert!(rehealed, "the standby re-provisions: {} live", live(&seed));
```

1. Recovery may finish between two looks, so the example does not require seeing the gap.

## What to try next

- Change `publisher_namespaces` to `["demo/other"]`. No stem installs `demo/echo`: the key is trusted but not
  bound to that name, so each round refuses it (`prov.presence_floor`, reason `namespace_not_bound`) and the
  example's first wait fails.
- Set `self_elect_p` to `0.3`. Fewer stems elect in each round, so the band overshoots less often and the floor
  fills over more rounds.

## Where this matters

- [Developer](../develop/README.md): asking for a capability by name and letting the fleet provide it.
- [Operations](../operate/README.md): presence bands, and recovery from a lost provider with no operator.
- [Security](../secure/README.md): installing only what a trusted publisher signed, for the names it is bound to.
- Next in chapter 1: the tutorial's [code to declarations](../guide/tutorials/02-code-to-declarations.md).

## Tested by

- The CI job **wasm-host** runs the recorder's tests (`cargo test -p mycelium-wasm-host --examples`), then this
  example on every change, with `--record`, and then `scripts/check-stem-observations.py` against its export (✓).
- The `docs-site` workflow records the diagram at the top of this page from this example, checks the trace
  names the commit built, runs the renderer's seek test over the recording and the authored scene, and checks the
  scene's names against the library code.
