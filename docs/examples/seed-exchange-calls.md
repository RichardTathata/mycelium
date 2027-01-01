---
source: examples/seed_exchange_calls.rs
scene: docs/examples/scenes/seed-exchange-calls.scene.jsonl
chapter: 3
themes: [develop]
capabilities: [SG6, KV13]
patterns: [P1]
ci: "✓"
---

# Ask one library or all of them, and know when you do not know

## In brief

A garden in Riverside looks for beans. Three seed libraries may have some: one around the corner, one in the south of
the town, one at the harbour of the next town. It would like to ask the nearest first. Sometimes it wants to ask all of
them. And when one does not answer, it must decide what to believe.

No answer is not a "no". The library may have noted the loan and lost its power a moment later. This example makes
that happen, and shows what helps: a number on the loan, so that one can ask twice.

In this example you will:

- find the libraries, the nearest first, and ask one of them;
- ask all at once, and say how many answers are enough;
- send a catalogue that is too large for a message;
- stop a library in the middle of its work, and ask again.

<div class="flow-player" id="seeds-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/seed-exchange-calls.scene.jsonl"
     data-flow-label="A garden asks seed libraries, and one stops before it has answered">
<p>On the documentation site an animated diagram plays here. The figure below shows the same six steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Ask the nearest library, ask all, and learn what you do not know
  accDescr: A garden finds three seed libraries, the nearest first. It asks one, then all of them, and sends one a catalogue. The last library stops before it has answered, and the garden does not know whether its loan was noted. It asks again, and the library recognises the loan.
  c_g(("garden"))
  c_n(("north"))
  c_s(("south"))
  c_h(("harbour"))
  c_b[("book")]
  c_n -->|"① the nearest first"| c_g
  c_s -->|"① the nearest first"| c_g
  c_h -->|"① the nearest first"| c_g
  c_g -->|"② ask one: call"| c_n
  c_n -->|"② ask one: answer"| c_g
  c_g -->|"③ ask all: call"| c_n
  c_g -->|"③ ask all: call"| c_s
  c_g -.->|"③ ask all: call (no answer: unknown)"| c_h
  c_n -->|"③ ask all: answer"| c_g
  c_s -->|"③ ask all: answer"| c_g
  c_g -->|"④ move a catalogue: call"| c_n
  c_n -->|"④ move a catalogue: answer"| c_g
  c_g -->|"⑤ no answer: call"| c_h
  c_h -->|"⑤ no answer: put in"| c_b
  c_g -->|"⑥ ask again: call"| c_h
  c_h -->|"⑥ ask again: answer"| c_g
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open loopback sockets. From the repository root:

```bash
cargo run --example seed_exchange_calls
```

**You should see** a line for each of the five parts, with its number in front, one more when the garden asks again, and
at the end `All assertions passed.`

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. The garden finds three libraries, in the
order of how much of its address they share. The nearest one answers a question. Of three that are asked together two
answer, and the answers say who gave them; that is enough for two, and an error when three are needed. A catalogue of
more than 10 MiB arrives with all its lines. A library that stops in the middle has noted the loan and not answered, and
the garden gets one of the two results that mean "unknown". Asked again, the library says that it noted the loan before,
and the book holds one loan.

**What is a stand-in.** The nodes run in one process, each with its own port. The book is a table in the memory of that
process, so it is still there when the library starts again. In a real library it would be on a disk.

**What was in force.** No TLS, and no rule about who may call. The default build has all that this example uses.

**What it does not exercise.**

- **Limitation:** a call that other nodes pass on. Here each node has a direct line to the others, so the lost answer
  ends as `Timeout`. When a call goes by other nodes and the library has started again meanwhile, the new process says so
  at once, and the call ends as `CalleeRestarted`. It means the same: unknown
  ([service calls](../features/service-calls.md#a-request-the-node-could-not-send)).
- **Limitation:** a failure without a word. The library is shut down in order here, and its machine does not fail
  ([service calls](../features/service-calls.md)).
- **Limitation:** whether an answer is true. An address is what a node says of itself, and any member can answer a call
  that it gets ([locality: what it guarantees, and what it does
  not](../features/locality.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** a catalogue that is refused. If the library does not accept it, the garden gets no reason, only
  `Timeout` ([service calls](../features/service-calls.md)).

## Walkthrough

### ① The nearest first

<a class="flow-step" id="step-1" href="#seeds-flow" data-flow-step="1">▶ Show this step</a>

Each node says where it is, from large to small. The garden is `riverside`, `north`, `garden`:

<!-- snippet: examples/seed_exchange_calls.rs#place -->
```rust title="examples/seed_exchange_calls.rs"
cfg.locality_path = place.iter().map(|s| s.to_string()).collect();
```

`resolve_with_locality` counts the parts that two addresses have in common, from the left. `PreferShared(1)` puts those
with more in common first, and leaves nobody out:

<!-- snippet: examples/seed_exchange_calls.rs#nearest -->
```rust title="examples/seed_exchange_calls.rs"
let libraries = CapFilter::new("seeds", "library");
let near_first = || garden.capabilities().resolve_with_locality(&libraries, LocalityPreference::PreferShared(1));
let shared = || near_first().into_iter().map(|(_, _, shared)| shared).collect::<Vec<_>>();
until("three libraries, and where they are", || shared() == [2, 1, 0]).await;
let found: Vec<NodeId> = near_first().into_iter().map(|(id, _, _)| id).collect();
assert_eq!(found, [north.node_id().clone(), south.node_id().clone(), harbour.node_id().clone()]);
```

### ② Ask one

<a class="flow-step" id="step-2" href="#seeds-flow" data-flow-step="2">▶ Show this step</a>

A library listens for a kind of question and answers each one:

<!-- snippet: examples/seed_exchange_calls.rs#serve -->
```rust title="examples/seed_exchange_calls.rs"
fn answer_stock(library: &GossipAgent, packets: u32) -> JoinHandle<()> {
    let mut questions = library.service().rpc_rx(STOCK);
    let service = library.service();
    tokio::spawn(async move {
        while let Some(question) = questions.recv().await {
            service.rpc_respond(&question, format!("{packets} packets"));
        }
    })
}
```

A call names the node, the kind, and how long to wait:

<!-- snippet: examples/seed_exchange_calls.rs#one -->
```rust title="examples/seed_exchange_calls.rs"
let answer = garden.service().rpc_call(found[0].clone(), STOCK, "beans", 10 * second).await;
assert_eq!(answer, Ok(Bytes::from("12 packets")));
```

### ③ Ask all

<a class="flow-step" id="step-3" href="#seeds-flow" data-flow-step="3">▶ Show this step</a>

The last argument of `scatter_gather` says how many answers are enough. It does not wait for more:

<!-- snippet: examples/seed_exchange_calls.rs#many -->
```rust title="examples/seed_exchange_calls.rs"
let two = garden.service().scatter_gather(found.clone(), STOCK, "beans", 10 * second, 2).await;
let who: HashSet<NodeId> = two.expect("two answers are enough").into_iter().map(|a| a.node_id).collect();
assert_eq!(who, HashSet::from([north.node_id().clone(), south.node_id().clone()]), "each answer says who gave it");

let three = garden.service().scatter_gather(found.clone(), STOCK, "beans", 3 * second, 3).await;
assert!(matches!(three, Err(ScatterError::InsufficientReplies { got: 2, needed: 3 })), "{three:?}");
```

### ④ Move a catalogue

<a class="flow-step" id="step-4" href="#seeds-flow" data-flow-step="4">▶ Show this step</a>

One message has a limit of 10 MiB. `bulk_call` sends only a note about the catalogue, and the library fetches the
catalogue itself from the garden's HTTP port. So the garden's node needs one:

<!-- snippet: examples/seed_exchange_calls.rs#move -->
```rust title="examples/seed_exchange_calls.rs"
let catalogue = "beans, climbing, sow in May, keep three years\n".repeat(300_000);
assert!(catalogue.len() > mycelium_core::framing::MAX_FRAME_BYTES, "no single message can carry it");
let expected = format!("300000 lines, {} bytes", catalogue.len());
let receipt = garden.service().bulk_call(north.node_id().clone(), CATALOGUE, catalogue, 30 * second).await;
assert_eq!(receipt, Ok(Bytes::from(expected)));
```

The library counts what has arrived, and this is the answer that the garden gets:

<!-- snippet: examples/seed_exchange_calls.rs#receive -->
```rust title="examples/seed_exchange_calls.rs"
let _receiving = north.service().bulk_serve(CATALOGUE, |_from, bytes: Bytes| async move {
    let lines = bytes.iter().filter(|b| **b == b'\n').count();
    Bytes::from(format!("{lines} lines, {} bytes", bytes.len()))
});
```

### ⑤ No answer

<a class="flow-step" id="step-5" href="#seeds-flow" data-flow-step="5">▶ Show this step</a>

Each loan has a number. The library writes it into the book first and answers then:

<!-- snippet: examples/seed_exchange_calls.rs#loans -->
```rust title="examples/seed_exchange_calls.rs"
fn note_loans(library: &GossipAgent, book: &Book, stuck: bool) -> JoinHandle<()> {
    let mut requests = library.service().rpc_rx(LOAN);
    let (service, book) = (library.service(), Arc::clone(book));
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let text = String::from_utf8_lossy(&request.payload()).to_string();
            let number = text.split(' ').next().expect("a loan begins with its number");
            let known = book.lock().unwrap().iter().any(|line| line.split(' ').next() == Some(number));
            if !known {
                book.lock().unwrap().push(text.clone());
            }
            if !stuck {
                service.rpc_respond(&request, if known { "noted before" } else { "noted" });
            }
        }
    })
}
```

The first time, the harbour is `stuck`: it notes the loan and never answers. Then it stops and starts again at the same
address. The garden gets one of two errors, and neither says that nothing was done:

<!-- snippet: examples/seed_exchange_calls.rs#stops -->
```rust title="examples/seed_exchange_calls.rs"
let (service, to) = (garden.service(), harbour.node_id().clone());
let asking = tokio::spawn(async move { service.rpc_call(to, LOAN, "17 beans", 10 * second).await });
until("the loan is in the book", || *book.lock().unwrap() == ["17 beans"]).await;
harbour.shutdown_with_timeout(5 * second).await;
let harbour = node(harbour_port, &[garden_port], &["harbour", "quay", "library"]).await;
let _loans = note_loans(&harbour, &book, false);

let ended = asking.await.unwrap();
assert!(matches!(ended, Err(RpcError::Timeout | RpcError::CalleeRestarted)), "unknown: {ended:?}");
```

The library that you call does not ask again by itself, and neither does Mycelium. Only you know whether asking twice
does harm.

### ⑥ Ask again

<a class="flow-step" id="step-6" href="#seeds-flow" data-flow-step="6">▶ Show this step</a>

Here it does none, because the number is the same. The library finds it in the book. The garden asks up to five times,
because the first call after a restart may still be meant for the process that is gone:

<!-- snippet: examples/seed_exchange_calls.rs#again -->
```rust title="examples/seed_exchange_calls.rs"
let mut answer = Err(RpcError::Timeout);
for _ in 0..5 {
    answer = garden.service().rpc_call(harbour.node_id().clone(), LOAN, "17 beans", 5 * second).await;
    if answer.is_ok() {
        break;
    }
}
assert_eq!(answer, Ok(Bytes::from("noted before")));
assert_eq!(book.lock().unwrap().len(), 1, "asked again, and noted once");
```

## What to try next

- Give the harbour the address `["riverside", "north", "quay"]`, in both places. It then shares as
  much with the garden as the nearest library. The run waits half a minute for the old order and stops with
  `not within 30 s`.
- Ask again with `18 beans`. The library notes a second loan, and the run stops, because the answer is `noted` and not
  `noted before`.
- Leave out `cfg.http_port`. The catalogue cannot be fetched, and the run stops with `NoHttpPort`.

## Where this matters

- [Developer](../develop/README.md): three ways to ask, and what each result means.
- Go deeper: [call a service by what it does](../develop/service-calls.md), [service calls](../features/service-calls.md)
  and [locality](../features/locality.md).
- Before: [Hand a question to one node](mailbox-llm.md), when the other side may be away.

## Tested by

- The CI job **Test (core, binaries, integration, examples)** runs this example on every change (✓), and fails when an
  assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
