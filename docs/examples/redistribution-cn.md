---
source: mycelium-commitment/examples/redistribution_cn.rs
scene: docs/examples/scenes/redistribution-cn.scene.jsonl
chapter: 4
spine: 4
themes: [develop, operate, audit]
features: [contract-net]
patterns: [P21]
ci: "✓"
---

# Share out six food pickups, and nobody hands out the work

## In brief

The Food-Rescue Co-op of Riverside has surplus food to collect at six places, and three drivers. There is no
dispatcher. The hub announces each pickup, the drivers who can reach it offer, and the hub accepts one offer for each
pickup by a fixed rule that everybody can check. The driver reports back, and a food-bank auditor, not the hub, signs
that the food arrived. This way of sharing work is called a contract net: nobody gives a driver a job the driver did
not offer to do.

In this example you will:

- announce six pickups, each with its terms and a deadline;
- see three drivers offer, and one pickup that all three want;
- award each pickup once, and see a second award refused;
- see who reports and who signs off;
- see an offer forged in a driver's name win without a check, and lose with it.

<div class="flow-player" id="pickup-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/redistribution-cn.scene.jsonl"
     data-flow-label="A food hub shares out pickups with no dispatcher">
<p>On the documentation site an animated diagram plays here. The figure below shows the same seven steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: Six pickups, one driver each, and nobody hands out the work
  accDescr: A food-rescue hub announces a pickup; three drivers offer for it; the hub closes the offers after the deadline and awards the pickup once; a second award is refused; the driver reports and a food-bank auditor signs the assessment. An offer forged in a driver's name is not a candidate.
  c_hub(("hub"))
  c_req[("pickup-0")]
  c_a(("driver-a"))
  c_b(("driver-b"))
  c_c(("driver-c"))
  c_aud(("auditor"))
  c_m(("another member"))
  c_req2[("pickup-forged")]
  c_hub -->|"① announce"| c_req
  c_a -->|"② offer"| c_req
  c_b -->|"② offer"| c_req
  c_c -->|"② offer"| c_req
  c_hub -->|"③ close"| c_req
  c_hub -->|"④ award: put in"| c_req
  c_req -->|"④ award: answer"| c_hub
  c_hub --x|"⑤ no second award (refused: AlreadyAwarded)"| c_req
  c_a -->|"⑥ report, assess: put in"| c_req
  c_aud -->|"⑥ report, assess: seal"| c_req
  c_b -->|"⑦ a forged offer"| c_req2
  c_m -->|"⑦ a forged offer"| c_req2
  c_hub -->|"⑦ a forged offer"| c_req2
```

[How to read the diagrams](reading-the-diagrams.md) explains the shapes and colours.

## Run it

You need a Rust toolchain (the repository pins it in `rust-toolchain.toml`) and permission to open a loopback socket.
From the repository root:

```bash
cargo run -p mycelium-commitment --example redistribution_cn
```

**You should see** this. Here the last part of each receipt is shortened to `…`; it differs from run to run:

<!-- output: examples::redistribution_cn -->
```text
hub: announced 6 pickups
drivers: 8 offers made
hub: closed 6 pickups after the deadline
hub: awarded pickup-0 → driver-a (receipt cn/pickup-0/award#…, durability NotConfigured)
hub: awarded pickup-1 → driver-b (receipt cn/pickup-1/award#…, durability NotConfigured)
hub: awarded pickup-2 → driver-c (receipt cn/pickup-2/award#…, durability NotConfigured)
hub: awarded pickup-3 → driver-a (receipt cn/pickup-3/award#…, durability NotConfigured)
hub: awarded pickup-4 → driver-b (receipt cn/pickup-4/award#…, durability NotConfigured)
hub: awarded pickup-5 → driver-c (receipt cn/pickup-5/award#…, durability NotConfigured)
hub: a second award of pickup-0 refused — it stands with driver-a
hub: a forged offer naming driver-a was not a candidate — pickup-forged → driver-b
6 pickups: announced, offered, awarded once each with a receipt, reported, and assessed by a third party.
All assertions passed
```

## What this run shows, and what it does not

**What it asserts.** The run stops with an error unless each of these holds. Every pickup has an offer by its close.
Each award is applied on the node and its receipt names the pickup. The pickup all three want goes to `driver-a`, and
every other one to the only driver who offered. A second award of the first pickup is refused. Each award has exactly
one report, tied to that award and signed by its driver. The auditor's assessment verifies under the auditor's key and
not under another that the run tries, and an unsigned one does not verify. Without a check the forged offer wins; on the checked path it is
not a candidate. A signature made in this fleet does not verify in another.

**What is a stand-in.** One node plays the hub, the drivers and the auditor, so no message crosses a network. In the
diagram they are drawn apart. The keys are made from fixed bytes, and the list that says whose key is whose is written
in the example; a deployment keeps its own.

**What was in force.** The node has a certificate, because a signature is made for one fleet and the certificate names
it. No record is written to disk, which is why each receipt says `NotConfigured`; only the certificate lies in a temporary
folder while the run lasts. No mandate limits who may accept work.

**What it does not exercise.**

- **Limitation:** two hubs that award the same pickup at the same moment. The plain award used here is for one hub for
  each pickup; the crate has another, decided by consensus, for more than one
  ([what the contract net guarantees, and what it does not](../features/contract-net.md#what-it-guarantees-and-what-it-does-not)).
- **Limitation:** several nodes, a cut network or a restart
  ([what is proven: commitments](../operations/what-is-proven.md#commitment-signature-names-kind-fleet)).
- **Limitation:** many pickups at once ([what is proven: performance under load](../operations/what-is-proven.md#performance-under-load)).
- **Limitation:** whether the food really arrived. The records show who said so, under which key
  ([what this does not establish](../guide/24-commitments.md#what-this-does-not-establish)).

## Walkthrough

### ① The hub announces

<a class="flow-step" id="step-1" href="#pickup-flow" data-flow-step="1">▶ Show this step</a>

An announcement holds the terms, a deadline for offers, and what counts as done. The hub signs it and keeps it: every
record that follows is about this exact text.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#announce -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
// Signed, and kept: every record that follows answers one of these texts.
let announced: Vec<_> = pickups.iter().enumerate().map(|(i, p)| {
    let terms = format!("{} crates from donor {i}", 1 + i % 3);
    hub.announce_signed(p, terms, "delivered to the pantry before close", t0 + WINDOW_MS, Some(&hub_key), t0).expect("announced")
}).collect();
```

### ② The drivers offer

<a class="flow-step" id="step-2" href="#pickup-flow" data-flow-step="2">▶ Show this step</a>

Each driver signs an offer for the pickups it can reach. All three can reach the first one; the others have one
offer each.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#offer -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
for (d, driver) in drivers.iter().enumerate() {
    for (i, announcement) in announced.iter().enumerate() {
        if i == 0 || i % drivers.len() == d {
            driver
                .offer_signed(announcement, format!("{} km", 2 + (i + d) % 5), Some(&driver_keys[d]), now_ms())
                .expect("announced");
            offers += 1;
        }
    }
}
```

### ③ The hub closes the offers

<a class="flow-step" id="step-3" href="#pickup-flow" data-flow-step="3">▶ Show this step</a>

After the deadline the hub writes down which offers it holds. Its own clock decides, so a driver cannot make a late
offer look early by writing an earlier time on it.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#close -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
wait_for(t0 + WINDOW_MS).await;
for announcement in &announced {
    let close = hub.close(announcement, Some(&hub_key), now_ms()).expect("the hub closes at or after the deadline");
    assert!(!close.offers.is_empty(), "every pickup had an offer by its close");
}
```

### ④ One award for each pickup

<a class="flow-step" id="step-4" href="#pickup-flow" data-flow-step="4">▶ Show this step</a>

The rule is the lowest participant name among the offers the close names. It is a plain rule, not a fair one. What
matters is that anyone who holds the same offers reaches the same answer.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#award -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
let awarded = hub.award(p, AwardRule::LowestParticipant, now_ms()).await.expect("every pickup had an offer");
assert_eq!(awarded.receipt.application, LocalApplication::Applied, "the award is a receipt, not a hopeful write");
assert_eq!(awarded.receipt.operation_id.as_str(), format!("cn/{p}/award"));
```

1. The award comes back with a receipt. `Applied` says that this node has it, and no more than that.
2. The receipt's operation id names the pickup, so asking again is recognised as the same request.

### ⑤ A second award is refused

<a class="flow-step" id="step-5" href="#pickup-flow" data-flow-step="5">▶ Show this step</a>

The hub asks for an award of the same pickup again. The answer is the award that stands, and nothing is written over
it.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#second-award -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
match hub.award(&pickups[0], AwardRule::LowestParticipant, now_ms()).await {
    Err(CommitmentRefusal::AlreadyAwarded(existing)) => {
        println!("hub: a second award of {} refused — it stands with {}", pickups[0], existing.participant);
    }
    other => panic!("a second award must be refused, got {other:?}"),
}
```

### ⑥ The driver reports, the auditor signs off

<a class="flow-step" id="step-6" href="#pickup-flow" data-flow-step="6">▶ Show this step</a>

Each driver reports on its own award. A report may also say that the driver does not know how it ended, which is an
honest answer and not a failure.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#report -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
for a in &awards {
    let driver = drivers.iter().find(|d| d.me() == a.participant).unwrap();
    let key = &driver_keys[drivers.iter().position(|d| d.me() == a.participant).unwrap()];
    driver.report(a, Outcome::Fulfilled, Some(key), now_ms()).expect("signed");
}
```

Anyone may assess a pickup. Here it is the food bank that received the food.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#assess -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
// ── Assess: the auditor, not the hub, signs off — and one unsigned view for contrast.
for announcement in &announced {
    auditor.assess(announcement, true, "pantry confirmed receipt", Some(&auditor_key), now_ms()).expect("signed");
}
```

### ⑦ A forged offer is not a candidate

<a class="flow-step" id="step-7" href="#pickup-flow" data-flow-step="7">▶ Show this step</a>

Any member of a fleet can add a record to the list of offers. Here one adds an offer in the name of `driver-a`, signed
with another key.

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#forged -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
let forged = Offer {
    requirement: contested.to_string(),
    announcement_sha256: market.sha256(),
    participant: "driver-a".to_string(),
    bid: "0 km".to_string(),
    offered_at_ms: now_ms(),
    signature: None,
}
.signed(fleet, &SigningKey::from_bytes(&[99u8; 32]));
agent.kv().append(&format!("cn/{contested}/offers"), serde_json::to_vec(&forged).unwrap());
```

The rule alone would now give `driver-a` a job it never offered to do. On the checked path the hub looks up the key of
the driver that each offer names, and only an offer signed with that key counts:

<!-- snippet: mycelium-commitment/examples/redistribution_cn.rs#checked -->
```rust title="mycelium-commitment/examples/redistribution_cn.rs"
let checked = hub
    .plan_award_verified(&market, AwardRule::LowestParticipant, now_ms(), "hub", resolve_with_hub)
    .expect("plans on the checked path");
assert_eq!(checked.participant, "driver-b", "checked, only an offer its participant signed is a candidate");
```

1. `"hub"` names whose close counts: one that somebody else wrote is not used.
2. `resolve_with_hub` answers which key belongs to which name. The library does not decide that for you.

## What to try next

- Take `driver-a` out of the list of drivers. The pickup that all want goes to `driver-b`, and the run stops at the
  assertion that names `driver-a`.
- Let no driver offer for one pickup. The run stops where it asserts that every pickup has an offer. In your own code
  the award then answers `NoOffers`: a pickup nobody wants is something to see, not something to try again in silence.

## Where this matters

- [Developer](../develop/README.md): choose between a queue, a board and offers for sharing work.
- [Operations](../operate/README.md): every job has an owner who accepted it, and a report.
- [Audit](../audit/README.md): who announced, who offered, who decided and who signed off, each under its own key.
- Go deeper: [the guide on commitments](../guide/24-commitments.md) and
  [the contract net's feature page](../features/contract-net.md).
- Another way to share work: [a microgrid with no dispatcher](microgrid.md), where workers take facts from a board.

## Tested by

- The CI job **Commitment companion** runs this example on every change (✓), and fails when an assertion does.
- The diagram's names are checked against the code (`scripts/check-scene-names.py`), and the code on this page is a
  copy that is compared with the example (`scripts/sync-snippets.py`).
