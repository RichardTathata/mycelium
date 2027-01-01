---
source: mycelium-wasm-host/examples/repair_manuals.rs
scene: docs/examples/scenes/repair-manuals.scene.jsonl
chapter: 5
themes: [develop, operate, secure]
capabilities: [GC6, GC9, GC10, GC11, GC14]
patterns: [P12, P14]
ci: "✓"
---

# Install a file, and keep its set-up on a short lead

## In brief

The Repair Café of Riverside publishes its manuals as one file: how to mend a toaster, a lamp, a bicycle chain. A
computer at the library, called the shelf, should fetch the file, make an index of it, and answer questions.

Making the index means that a command runs on the shelf. That command should read the manuals, write the index, and look
at a list of spare parts on the web. It has no need for the members' telephone numbers, or for any other address. So
the shelf says what the command may reach, and the operating system holds it to that.

In this example you will:

- sign two files and put them into a library;
- write down what the shelf should hold, whom it trusts, and for what;
- see one file installed, and the other one refused although its signature is good;
- see what the command could reach, and ask the shelf a question.

<div class="flow-player" id="repair-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/repair-manuals.scene.jsonl"
     data-flow-label="A shelf installs a file and runs a confined command">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A file is installed, and its set-up command reaches only what is named
  accDescr: A repair café publishes two signed files. A generic host, the shelf, installs the one that the café may provide and refuses the other. It runs a command that makes an index, and the command reaches only what its profile names. A visitor asks the shelf and gets an answer.
  c_l[("library")]
  c_s(("shelf"))
  c_p["parts list"]
  c_x["elsewhere"]
  c_v(("visitor"))
  c_l -->|"① publish"| c_l
  c_l -->|"② install"| c_s
  c_l --x|"③ refuse (refused: namespace_not_bound)"| c_s
  c_s -->|"④ confine"| c_p
  c_s --x|"④ confine (refused: host_not_listed)"| c_x
  c_v -->|"⑤ offer and ask: call"| c_s
  c_s -->|"⑤ offer and ask: answer"| c_v
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. You also need `python3`, and macOS or Linux 6.7 or later with Landlock. The first build takes a few minutes,
because it includes a WebAssembly runtime. From the repository root:

```bash
cargo run -p mycelium-wasm-host --example repair_manuals
```

**You should see** a line for each part with its number in front, four of them with what the command reached, and at the
end `All assertions passed.`

<!-- output: examples::repair_manuals -->
```text
1. the café has published two signed files: repair/manuals and kitchen/recipes
2. the shelf has installed repair/manuals, and its index is made
3. kitchen/recipes is refused: namespace_not_bound
4. private file: refused
4. parts list: chains in stock: 4
4. other address: refused
4. past the proxy: refused
5. a visitor asks for "chain" and gets: bicycle chain: remove, clean, oil, refit
All assertions passed.
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The machine can confine the command. The
shelf offers the manuals, and when a visitor sees the offer the index is there. The recipes are refused with the reason
`namespace_not_bound`, and the shelf holds one file. The command could not read the members' file. It got the parts
list. It did not get the other address, neither through the proxy nor past it, and the other web server was not asked
once. The visitor's question for "chain" is answered with the one line about it.

**What is a stand-in.** All nodes run in one process. The two web addresses are small servers on the same machine. The
café's key is a fixed test key.

**What was in force.** The confinement: Seatbelt on macOS, Landlock and a system call filter on Linux. Signatures are
checked at the install. The nodes talk without TLS.

**What it does not exercise.**

- **Limitation:** a harmful command. The profile limits what a command can read, write and reach. It does not make a
  command safe that you do not trust
  ([confined activations: what it guarantees, and what it does not](../features/confined-activations.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** the system's own files. Every confined command can read the directories with the system's programs, and
  some files such as `/etc/passwd` ([the list](../reference/unit-file.md#activationconfine)).
- **Limitation:** memory and processor time. The profile has no limit for them, and only the time until the command must
  be done is declared ([the same page](../features/confined-activations.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a parts list that needs a key. The proxy can add one without the command seeing it, and this run does
  not do that ([the egress proxy](../features/activation-egress-proxy.md)).

## Walkthrough

### ① Publish

<a class="flow-step" id="step-1" href="#repair-flow" data-flow-step="1">▶ Show this step</a>

The library is a folder. Each file goes in under a fingerprint of its bytes, and an entry with a name, a size and a last
day of validity is signed with the café's key:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#publish -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
let cafe = PairKey::for_demo(21);
let lib = Arc::new(FsLibrarySource::open(&library).unwrap());
let publish = |ns: &str, name: &str, text: &str| {
    let id = lib.store(text.as_bytes()).unwrap();
    InstallableEntry::new(Capability::new(ns, name), id)
        .with_kind(ArtifactKind::Blob)
        .with_cost(text.len() as u64, 1)
        .valid_for_days(30)
        .signed_by(&cafe)
        .unwrap()
};
let entries = vec![publish("repair", "manuals", MANUALS), publish("kitchen", "recipes", "soup: water, and time")];
Manifest::from_entries(entries).save(&library.join(MANIFEST_FILE)).unwrap();
```

### ② Install

<a class="flow-step" id="step-2" href="#repair-flow" data-flow-step="2">▶ Show this step</a>

The shelf is a generic host. Its unit file says which two files it should hold, whom it trusts, and what to do when the
manuals have arrived:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#unit -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
    let units = format!(
        r#"principal = "shelf"

[hosts]
kinds = ["blob"]
trusted_publishers = ["pair:{cafe}"]
publisher_namespaces = {{ "pair:{cafe}" = ["repair"] }}
placement_root = "{shelf}"

[[presence]]
ns = "repair"
name = "manuals"
min_providers = 1

[[presence]]
ns = "kitchen"
name = "recipes"
min_providers = 1

[[activation]]
ns = "repair"
name = "manuals"
command = ["python3", "-I", "-S", "-c", '''{MAKE_INDEX}''', "{{path}}", "{{dir}}", "{private}",
           "http://127.0.0.1:{parts}/", "http://127.0.0.1:{other}/", "{other}"]
probe = ["test", "-s", "{{dir}}/index.txt"]
timeout_secs = 60

[activation.confine]
read = ["{python}"]
write = ["{{dir}}"]

[activation.confine.egress]
hosts = ["http://127.0.0.1:{parts}"]
"#,
        cafe = cafe.id(),
        shelf = shelf_dir.display(),
        private = private.display(),
        python = python_home(),
    );
```

`probe` is the question whether the work is done. The shelf offers the manuals only when it says yes. A machine that
cannot confine the command says so at the start:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#start -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
let stem = Stem::start(Arc::clone(&shelf), &units, opts).expect("the shelf starts");
let confined = stem.activation_confinement();
assert!(
    matches!(confined.as_slice(), [(what, Confinement::Confined { .. })] if what == "repair/manuals"),
    "this machine can confine the command: {confined:?}"
);
```

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#installed -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
until("the shelf offers the manuals", || visitor.capabilities().resolve(&manuals).len() == 1).await;
assert!(read(&shelf_dir.join("index.txt")).starts_with("bicycle chain"), "offered only once the index is there");
```

### ③ Refuse

<a class="flow-step" id="step-3" href="#repair-flow" data-flow-step="3">▶ Show this step</a>

Both files have the same good signature. But `publisher_namespaces` binds the café's key to names that begin with
`repair`. So a key that is trusted for one thing is not trusted for everything:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#not-bound -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
until("the other file is refused by name", || {
    decisions.snapshot().iter().any(|d| d.reason == "namespace_not_bound")
})
.await;
until("the shelf holds the manuals", || stem.hosted_count() == 1).await;
assert!(visitor.capabilities().resolve(&CapFilter::new("kitchen", "recipes")).is_empty());
```

### ④ Confine

<a class="flow-step" id="step-4" href="#repair-flow" data-flow-step="4">▶ Show this step</a>

This is the command. It makes the index, and before that it tries four things that the run wants to know about:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#command -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
const MAKE_INDEX: &str = r#"
import socket, sys, urllib.request
placed, out, private, parts, other, other_port = sys.argv[1:7]

def attempt(what):
    try:
        return what()
    except OSError:
        return 'refused'

def fetch(url):
    return urllib.request.urlopen(url, timeout=10).read().decode()

lines = sorted(open(placed).read().splitlines())
open(out + '/reached.txt', 'w').write('\n'.join([
    'private file: ' + attempt(lambda: open(private).read()),
    'parts list: ' + attempt(lambda: fetch(parts)),
    'other address: ' + attempt(lambda: fetch(other)),
    'past the proxy: ' + attempt(lambda: str(socket.create_connection(('127.0.0.1', int(other_port)), 5))),
]))
open(out + '/index.txt', 'w').write('\n'.join(lines))
"#;
```

The profile names one folder to write in and one address on the web. The address is reached through a small proxy that
the shelf runs for this command, and the command can connect to nothing but this proxy. So the answers are:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#reached -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
assert_eq!(
    reached.lines().collect::<Vec<_>>(),
    ["private file: refused", "parts list: chains in stock: 4", "other address: refused", "past the proxy: refused"],
);
assert!(parts_asked.load(Ordering::SeqCst) >= 1, "the parts list was asked");
assert_eq!(other_asked.load(Ordering::SeqCst), 0, "the other address never heard of it");
```

### ⑤ Offer and ask

<a class="flow-step" id="step-5" href="#repair-flow" data-flow-step="5">▶ Show this step</a>

The shelf answers questions from the index that the command has made:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#answer -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
let index = shelf_dir.join("index.txt");
let mut questions = shelf.service().rpc_rx("repair.search");
let answering = Arc::clone(&shelf);
let answers = tokio::spawn(async move {
    while let Some(q) = questions.recv().await {
        let word = String::from_utf8_lossy(&q.payload()).to_string();
        let found = read(&index).lines().filter(|l| l.contains(&word)).collect::<Vec<_>>().join("\n");
        answering.service().rpc_respond(&q, found.into_bytes());
    }
});
```

A visitor does not need the address of the shelf. It asks who offers the manuals:

<!-- snippet: mycelium-wasm-host/examples/repair_manuals.rs#ask -->
```rust title="mycelium-wasm-host/examples/repair_manuals.rs"
let (who, _) = visitor.capabilities().resolve(&manuals).remove(0);
let service = visitor.service();
let ask = service.rpc_call(who, "repair.search", b"chain".to_vec(), Duration::from_secs(10));
let found = ask.await.expect("an answer");
assert_eq!(found.as_ref(), b"bicycle chain: remove, clean, oil, refit");
```

## What to try next

- Add `kitchen` to the names in `publisher_namespaces`. Nothing is refused any more, and the run stops where it waits
  for the refusal.
- Add the second address to `hosts`. The command reaches it, and the run stops at the comparison of the four lines.
- Take out `[activation.confine.egress]` with its line. The command then reaches no address at all.

## Where this matters

- [Security](../secure/README.md): say for each publisher which names it may provide, and for each command what it may
  reach.
- [Operations](../operate/README.md): a host that cannot confine a command does not run it.
- [Developer](../develop/README.md): publish a file with its set-up, and let hosts install it.
- Go deeper: [declared activation](../features/declared-activation.md), [confined
  activations](../features/confined-activations.md), [the egress proxy](../features/activation-egress-proxy.md) and
  [the signed catalogue](../features/signed-catalogue.md).
- Before: [Install a tool after the library it came from is gone](catalog.md).

## Tested by

- The CI job **WASM host (WS-E M12)** runs this example on Linux on every change (✓), and fails when an assertion does.
- On macOS the confinement itself is tested in CI, and this example is not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
