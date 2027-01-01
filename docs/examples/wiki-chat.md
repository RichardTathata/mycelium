---
source: mycelium-wiki/examples/wiki_chat.rs
members: [mycelium-wiki/examples/wiki_council_viz.rs]
scene: docs/examples/scenes/wiki-chat.scene.jsonl
chapter: 10
themes: [develop]
features: [wiki-substrate]
patterns: [P20, P22]
ci: "✓"
---

# Ask the council what it decided, and get the decision

## In brief

The council of Riverside has decided many things: a bike lane, a bus route, the hours of the library. People ask about
them. A language model that answers from memory sounds right and may be wrong, because it has never seen these
decisions.

So the decisions go into a wiki, and the answer comes from there. A reader first looks up the sections that fit the
question. Then a model puts them into words. It is given those sections, and told to
use nothing that it knows from elsewhere.

In this example you will:

- put nine decisions into a wiki, where one node, the curator, does all the writing;
- ask a question and see which section it finds;
- use the same program for another set of documents;
- ask something that the wiki does not cover.

<div class="flow-player" id="wiki-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/wiki-chat.scene.jsonl"
     data-flow-label="Documents go into a wiki, and a question is answered from it">
<p>On the documentation site an animated diagram plays here. The figure below shows the same five steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Ask the council what it decided
  accDescr: Documents are proposed to a wiki, and one curator writes them into it. To answer a question, a reader looks for sections that fit, and hands only those to a model. When nothing fits, the model is told so.
  c_d["nine documents"]
  c_c(("curator"))
  c_w[("the wiki")]
  c_r["reader"]
  c_m["a model"]
  c_d -->|"① propose"| c_c
  c_c -->|"② the curator writes"| c_w
  c_w -->|"③ look it up"| c_r
  c_r -->|"④ put it into words: call"| c_m
  c_m -->|"④ put it into words: answer"| c_r
  c_w -.->|"⑤ nothing fits (nothing there)"| c_r
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`). You need no model and no key. From the repository root:

```bash
./mycelium-wiki/ci_smoke.sh
```

**You should see** three parts. This is the first one, after the names of the nine files. The place of the temporary
folder is shortened to `…`:

<!-- output: mycelium-wiki/ci_smoke.sh::uc2-council -->
```text
imported 9 document(s) into group 'council' at …/council
[mock LLM — grounded in the wiki]
WIKI CONTEXT:
## Resolution 2026-14 — Elm Street Bike Lane (decisions/elm-street-bike-lane)
On 2026-03-10 the council approved Resolution 2026-14, installing a protected
bike lane on Elm Street between 1st Avenue and 5th Avenue. Funding is £120,000
from the active-travel budget. The vote was 7 in favour, 2 against. Construction
is scheduled to begin 2026-06-01 and finish before 2026-09-30.
```

The last line is `PASS: import + grounded chat over both corpora (UC1 + UC2) from one template`.

## What this run shows, and what it does not

**What it asserts.** The script stops with an error unless each of these holds. The answer about the bike lane has the
number of the resolution and the sum in it, and both are only in the imported documents. The same program, given two
other documents, answers a question from those. For a question about baking bread it finds no section.

**What is a stand-in.** With `--mock` there is no model. The program gives back the sections it found, so what you see is
what a model would get. The documents are made up.

**What was in force.** The wiki is a folder on disk. The import starts one node, which is the curator, and stops it
again. Asking a question starts none.

**What it does not exercise.**

- **Limitation:** what a model makes of it. It is told to use only the sections and to name them, and nothing in this
  program checks that it does ([the wiki](../features/wiki-substrate.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** sections that do not fit. One word in common is enough to be found. A question that the wiki does not
  answer, but that has the word "council" in it, still gets up to three sections, and the model has to notice. The
  question about bread shares no word, which is the easy case ([the knowledge layer](../features/knowledge-layer.md)).
- **Limitation:** questions in other words. The search counts words that the question and a section share, and "cycle
  path" does not find a bike lane ([the knowledge layer](../features/knowledge-layer.md)).
- **Limitation:** several curators or proposals that contradict each other. Here one curator is named in advance, and no
  two documents are about the same page ([the same
  page](../features/wiki-substrate.md#what-it-guarantees-and-what-it-does-not)).

## Walkthrough

### ① Documents are proposed

<a class="flow-step" id="step-1" href="#wiki-flow" data-flow-step="1">▶ Show this step</a>

Each file becomes a section on a page of its own. `propose` hands it to the curator.

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#propose -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
let page = format!("decisions/{stem}");
let sid = wiki.new_section_id(&page);
let attrs = BTreeMap::from([
    ("source".to_string(), stem.clone()),
    ("group".to_string(), group.to_string()),
]);
wiki.propose(&page, sid, heading, body, attrs);
```

### ② One curator writes

<a class="flow-step" id="step-2" href="#wiki-flow" data-flow-step="2">▶ Show this step</a>

A wiki has one curator at a time. So two people who propose something at once do not overwrite each other. If
both write about the same section, the curator keeps both texts or has a model join them, and the result may
contradict itself. In a larger
fleet the nodes work out who it is; here the program says so.

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#curator -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
let mut wcfg = WikiConfig::new(group);
wcfg.role = WikiRole::Curator;
wcfg.cap_refresh = Duration::from_millis(500);
wcfg.drain_interval = Duration::from_millis(100);
wcfg.lint_interval = Duration::from_secs(5);
let wiki = Wiki::new(Arc::clone(&agent), wcfg, Arc::clone(&store)).await;
```

### ③ A reader looks it up

<a class="flow-step" id="step-3" href="#wiki-flow" data-flow-step="3">▶ Show this step</a>

Asking needs only the folder. Many readers can do this at the same time, and no node has to be up.

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#reader -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
let store = FsStore::open(store_dir, group).unwrap();
let backend = backend(mock);
println!("{}", answer(&store, &backend, question).await);
```

The search is a simple one. It takes the words of the question, leaves out the small ones, and counts how many of them
are in each section.

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#retrieve -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
let q = tokens(question);
let mut hits: Vec<Hit> = Vec::new();
for path in store.list_pages().unwrap_or_default() {
    let Some(page) = store.read(&path).ok().flatten() else { continue };
    for s in page.sections {
        let hay = tokens(&format!("{} {}", s.heading, s.body));
        let score = q.iter().filter(|t| hay.contains(t)).count();
        if score > 0 {
            hits.push(Hit { page: path.clone(), heading: s.heading, body: s.body, score });
        }
    }
}
hits.sort_by_key(|h| std::cmp::Reverse(h.score));
hits.truncate(k);
```

### ④ A model puts it into words

<a class="flow-step" id="step-4" href="#wiki-flow" data-flow-step="4">▶ Show this step</a>

The three best sections and the question become one text for the model:

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#answer -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
let hits = retrieve(store, question, 3);
let prompt = ground_prompt(&hits, question);
```

With it goes this instruction:

<!-- snippet: mycelium-wiki/examples/wiki_chat.rs#rules -->
```rust title="mycelium-wiki/examples/wiki_chat.rs"
const SYSTEM: &str = "You are an assistant for a group's shared wiki. Answer the user's question using \
    ONLY the provided wiki context. Cite the section heading(s) you used. If the context does not cover \
    the question, say so plainly — do not guess.";
```

### ⑤ A question that nothing answers

<a class="flow-step" id="step-5" href="#wiki-flow" data-flow-step="5">▶ Show this step</a>

If no section fits, the text says so in the place where the sections would be. The model is told to say that the wiki
does not cover the question, and not to guess.

## What to try next

- Use a model. Set `WIKI_CHAT_LLM_KEY`, `WIKI_CHAT_LLM_URL` and `WIKI_CHAT_LLM_MODEL` to any service that speaks the
  OpenAI protocol, leave out `--mock`, and use `chat` in place of `ask` to go on asking. Without an address, the
  sections are sent to OpenAI, so do not do this with confidential documents. The commands are at the top of the source.
- Point `--corpus` at a folder of your own, with one decision in each `.md` or `.txt` file. The first line, if it starts
  with `#`, becomes the heading.
- Watch several specialists answer from one wiki:
  `cargo run -p mycelium-wiki --example wiki_council_viz --features gateway,llm,metrics`, then open
  `http://127.0.0.1:8095/`. It runs until you stop it. Without a local model it shows sentences from the wiki.

## Where this matters

- [Developer](../develop/README.md): let a model answer from documents that somebody looks after.
- Go deeper: [the wiki](../features/wiki-substrate.md) and [companions in
  operation](../operations/companions.md#mycelium-wiki--durable-curated-canon).
- Before: [hand over a job](curator-handover.md), where the curator of a wiki changes.

## Tested by

- The CI job **Wiki (data plane)** runs `mycelium-wiki/ci_smoke.sh` on every change (✓), and fails when a check in it
  does.
- The browser version, `wiki_council_viz`, is compiled in CI and not run there.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
