---
source: examples/authority_drain.rs
scene: docs/examples/scenes/authority-drain.scene.jsonl
chapter: 6
spine: 8
themes: [secure, operate, audit]
capabilities: [GA3, GA4, GA18]
patterns: [P15, P14]
ci: "✓"
---

# A right ends while work runs under it

## In brief

The Food-Rescue Co-op in Riverside has a cold store. During a shift the front desk may watch the store and open it. The
co-op's office signs that right, and today it takes it back early, while a watch is running. To refuse the next call is the
easy part. The running one has to stop as well, and somebody has to be able to say when it did. The store does this by
itself: it checks each call where the work is done.

In this example you will:

- give a right for one shift, and use it;
- take it back, and measure how long the running work goes on;
- restart the store, and see that an old right stays ended;
- cancel a call as the one who made it, and as somebody else.

<div class="flow-player" id="drain-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/authority-drain.scene.jsonl"
     data-flow-label="A store stops work when its right ends">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A right ends while work runs under it
  accDescr: The office gives the front desk a right to a cold store. When the office takes it back, the store stops the work that runs under it and refuses more. A restart does not bring it back. A running count is stopped by the one who asked for it, and by nobody else.
  c_office["#gt;_ office"]
  c_desk{{"front desk"}}
  c_store(("cold store"))
  c_office -->|"① a right: command"| c_desk
  c_desk -->|"① a right: call"| c_store
  c_office -->|"② it ends"| c_store
  c_desk --x|"③ refused (refused: mandate_revoked)"| c_store
  c_desk --x|"④ a restart (refused: Superseded)"| c_store
  c_desk -->|"⑤ a cancel: call"| c_store
  c_desk -->|"⑤ a cancel: command"| c_store
```

## Run it

You need the repository and a Rust toolchain. From the repository root:

```bash
cargo run --example authority_drain --features compliance
```

**You should see**:

<!-- output: examples::authority_drain -->
```text
the shift   dana's front desk opens the store under the right shift-1
the end     the office takes shift-1 back: 1 watch ran, and was stopped after … ms (to expect: … ms at most)
afterwards  the same right opens nothing: …
a restart   the store is configured with round 1 and still knows round 3: …
a cancel    eli cannot stop dana's count, and dana can: …

authority_drain: PASS
```

## What this run shows, and what it does not

**What it asserts.** The program stops with an error unless: the store opens under the right; the watch that runs when the
right ends is stopped, and this is confirmed; no watch begins after the end, but for 100 milliseconds that two clocks may differ; the same right is refused afterwards; a right of the
second round is refused after a restart, while one of the third works; and eli cannot stop dana's count, and dana can.

**What is a stand-in.** The office is a key in the program, made from fixed bytes that anybody can read here. The store and
the front desk are two nodes in one process, on loopback. The office's word reaches the store by a function call, and the
program sets the new round at the store itself: nothing carries either over a network. The watch only waits, so stopping it
is easy: work that writes or pays must be able to stop between two steps.

**What was in force.** Node certificates from one CA, a rule at the store that asks for the right, the store's own check of
each call (`with_provider_enforcement`), and the office's word, sent every second and good for two. The build needs the
feature `compliance`.

**What it does not exercise.**

- **Limitation:** the time of a real fleet. The bound counts from the moment the store hears of the end. A store that is cut
  off hears nothing. After two seconds, here, it trusts no right any more, and stops the running work too
  ([mandates](../features/mandates.md)).
- **Limitation:** the bound itself. The program prints the time beside it and does not insist on it, as a busy machine can
  stand still for longer ([what is proven: running work stops](../operations/what-is-proven.md#running-work-stops)).
- **Limitation:** work that cannot be stopped. It is recorded as not confirmed, and no bound is claimed for it
  ([provider enforcement](../features/provider-enforcement.md)).
- **Limitation:** what the work has already done. Stopping it takes nothing back
  ([side effects](../features/side-effects.md)).

## Walkthrough

### ① A right for one shift

<a class="flow-step" id="step-1" href="#drain-flow" data-flow-step="1">▶ Show this step</a>

The store says what it asks for, whose word it trusts, and how fresh that word must be:

<!-- snippet: examples/authority_drain.rs#store -->
```rust title="examples/authority_drain.rs"
/// The store decides for itself, whoever passes a call on. It is configured with epoch 1, the first round of rights.
async fn store(port: u16, front: u16, certs: &Path, epochs: &Path, office: &SigningKey) -> Store {
    let mut config = config(port, certs);
    config.bootstrap_peers = vec![NodeId::new("127.0.0.1", front).unwrap()];
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config));
    let here = |tool: &str| format!("tool:{tool}@127.0.0.1:{port}");
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("cold-store-1")
            .with_catalogue("cold-store", "1")
            .map_action("tools/call", "*")
            .allow(Rule::new("*", "tools/call", here("store.watch")).requiring_mandate(SCOPE))
            .allow(Rule::new("*", "tools/call", here("store.open")).requiring_mandate(SCOPE))
            .allow(Rule::new("*", "tools/call", here("store.count")).cancellable()),
    ));

    // Rights for the cold store come from the office, and count only while its word is fresh: two seconds.
    let mut entitled = EntitlementTable::new();
    entitled.entitle(SCOPE, PrincipalId::new(OFFICE).unwrap());
    let mut trusted = TrustedExternalIssuers::new();
    trusted.trust(IssuerId::new(OFFICE).unwrap(), office.verifying_key().to_bytes()).unwrap();
    let fresh = FreshnessPolicy { freshness_ms: 2_000, interval_ms: 1_000, delivery_ms: 500 };
    let gate = ExecutionGate::strict(ResourceAuthority::new(SCOPE, 1), ResourceTier::Serialised, ClockModel { skew_ms: SKEW_MS }, fresh)
        .expect("a valid profile");
    let authority = Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(entitled), trusted));
    authority.with_durable_epochs(DurableEpochs::open(epochs).expect("the journal of epochs opens"));
    agent.with_execution_authority(Arc::clone(&authority));
    agent.with_provider_enforcement();
    agent.start().await.expect("the store opens");
```

1. `requiring_mandate` puts two tools under a right of the scope `cold-store`.
2. `entitle` and `trust` say that only the office gives such rights, and which key the office signs with.
3. `with_provider_enforcement` makes the store check every call itself, also one from a member of the fleet.

The front desk shows the right with each call, and proves that it is the one the right was given to:

<!-- snippet: examples/authority_drain.rs#right -->
```rust title="examples/authority_drain.rs"
/// The office's right for one term: these two tools, at the cold store, for the front desk. The office signs one right
/// for a round. Were there two different ones, the store would take neither.
fn right(&self, term: &str, epoch: u64) -> SignedMandateGrant {
    let mandate = Mandate {
        holder: PrincipalId::new(format!("node:{}", self.agent.node_id())).unwrap(),
        established_by: PrincipalId::new(OFFICE).unwrap(),
        purpose: "dana's shift".into(),
        scope: SCOPE.into(),
        operations: vec!["tools/call:tool:store.watch".into(), "tools/call:tool:store.open".into()],
        epoch,
        term: TermId::new(term).unwrap(),
        valid_from_ms: 0,
        valid_until_ms: wall_ms() + 600_000,
    };
    SignedMandateGrant::sign(mandate, &SecretKey::ed25519(&self.office), self.fleet).expect("the office signs")
}

/// Call a tool of the store under a right. The front desk proves that the right is its own, for this one call.
async fn call(&self, tool: &str, right: SignedMandateGrant) -> Result<String, String> {
    let (arguments, resource) = (json!({}), format!("tool:{tool}@{}", self.store));
    let proof = self.agent
        .prove_possession(&right.mandate, &possession_request("tools/call", &resource, &arguments_digest(&arguments)))
        .expect("the front desk has an identity");
    let presented = serde_json::to_value(PresentedMandate::new(right, &proof)).unwrap();
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let answer = self.agent.service()
        .rpc_call_with_mandate(self.store.clone(), "mcp.invoke", call.to_string().into_bytes(), &presented, &resource, Duration::from_secs(15))
        .await;
    let answer: Value = serde_json::from_slice(&answer.map_err(|e| format!("{e:?}"))?).map_err(|e| e.to_string())?;
    match answer.get("error") {
        Some(e) => Err(e["message"].as_str().unwrap_or("refused").to_string()),
        None => Ok(answer["result"]["content"][0]["text"].as_str().unwrap_or("").to_string()),
    }
}
```

### ② The right ends, and the watch stops

<a class="flow-step" id="step-2" href="#drain-flow" data-flow-step="2">▶ Show this step</a>

A watch is running, and more of them wait behind it:

<!-- snippet: examples/authority_drain.rs#load -->
```rust title="examples/authority_drain.rs"
// The front desk starts a watch again and again. The store runs one at a time, and the others wait behind it.
let load = {
    let (desk, shift_1) = (desk.clone(), shift_1.clone());
    tokio::spawn(async move {
        loop {
            let (desk, shift_1) = (desk.clone(), shift_1.clone());
            tokio::spawn(async move { desk.call("store.watch", shift_1).await });
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
};
```

The office repeats every second what it has taken back:

<!-- snippet: examples/authority_drain.rs#office -->
```rust title="examples/authority_drain.rs"
// The office says every second what it has taken back, also when that is nothing. A store that hears nothing for two
// seconds no longer trusts a right.
let fleet = front.fleet_id().expect("a node with [tls] is in a fleet");
let (ended, said) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
let at = Arc::new(Mutex::new(Arc::clone(&cold.agent)));
let say = {
    let (office, ended, said, at) = (office.clone(), Arc::clone(&ended), Arc::clone(&said), Arc::clone(&at));
    move || {
        let word = RevocationCheckpoint {
            authority: PrincipalId::new(OFFICE).unwrap(),
            scope: SCOPE.into(),
            seq: said.fetch_add(1, Ordering::SeqCst) + 1,
            issued_at_ms: wall_ms(),
            revoked: if ended.load(Ordering::SeqCst) { [TermId::new("shift-1").unwrap()].into() } else { Default::default() },
        };
        let signed = SignedRevocationCheckpoint::sign(word, &SecretKey::ed25519(&office), fleet).expect("the office signs");
        at.lock().unwrap().offer_revocation_checkpoint(&signed);
    }
};
say();
let every_second = say.clone();
tokio::spawn(async move {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        every_second();
    }
});
```

To end the shift, it adds the right to that list and says so at once:

<!-- snippet: examples/authority_drain.rs#end -->
```rust title="examples/authority_drain.rs"
let ended_at = wall_ms();
ended.store(true, Ordering::SeqCst);
say(); // at once, and then every second with the rest
```

The store looks at its running work at short intervals, and stops what has lost its right. Two times matter: when the last
watch began, and when the last one is confirmed to have stopped.

<!-- snippet: examples/authority_drain.rs#measure -->
```rust title="examples/authority_drain.rs"
let begun = cold.watches.lock().unwrap().clone();
let stops = cold.authority.stop_records();
let report = drain_report(ended_at, &begun, &stops);
let promise = StopContract {
    continuation: Continuation::ReauthorizeAt { interval_ms: cold.authority.sweep_interval_ms() },
    cancellation_latency_ms: Some(50), // ours to say: how long this work needs to notice
    confirmation_latency_ms: Some(50), // and to be gone
};
let DrainBound::Bounded(bound) = promise.drain_bound(ClockModel { skew_ms: SKEW_MS }, 0) else {
    panic!("work that can be stopped has a bound");
};
```

The bound adds up four times: what two clocks may differ by, how often the store looks, and the two that the program states
for its own work, to notice the stop and to be gone. It leaves out how long the word takes to arrive.

### ③ More work is refused

<a class="flow-step" id="step-3" href="#drain-flow" data-flow-step="3">▶ Show this step</a>

The front desk went on trying all the time. The calls behind the running watch reached the check after the right had ended,
and were refused before any work began.

### ④ A restart does not bring an old right back

<a class="flow-step" id="step-4" href="#drain-flow" data-flow-step="4">▶ Show this step</a>

Rights come in rounds, called epochs. Whoever runs the store sets the round, and a new one ends every right of the rounds
before. The office signs one right for each round: of two different ones the store would take neither. Here `shift-2`
belongs to round 2, and the store moves on to round 3:

<!-- snippet: examples/authority_drain.rs#epoch -->
```rust title="examples/authority_drain.rs"
// Whoever runs the store sets a new round. Every right that the office signed for an earlier round ends with it.
cold.authority.install_epoch_durably(3).await.expect("the new epoch is on the disk");
```

The store writes the number to its disk before it takes effect. Its configuration still says round 1. At the next start the
higher of the two counts. The list of single rights that were taken back is not on the disk. The store gets it again with
the office's next word, and until then trusts no right.

### ⑤ The one who asked can stop it

<a class="flow-step" id="step-5" href="#drain-flow" data-flow-step="5">▶ Show this step</a>

A person who started a long count should be able to stop it without the office. With `gateway_mint_call_mandates` the front
desk gives each call a right of its own:

<!-- snippet: examples/authority_drain.rs#front -->
```rust title="examples/authority_drain.rs"
let mut config = config(front_port, &certs);
config.http_port = Some(http);
config.gateway_identity_issuer = Some("coop".into());
config.gateway_named_tokens = ["dana", "eli"]
    .map(|name| GatewayNamedToken::new(name, format!("{name}-token"), vec!["mcp:invoke".to_string()]))
    .into();
config.gateway_mint_call_mandates = true; // each call gets a right of its own, which ends when the call is cancelled
let front = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", front_port).unwrap(), config));
front.with_action_evaluator(Arc::new(
    ReferenceEvaluator::new("front-1")
        .with_catalogue("front", "1")
        .map_action("tools/call", "*")
        .allow(Rule::new("*", "tools/call", format!("tool:store.count@127.0.0.1:{store_port}")).cancellable()),
));
front.start().await.expect("the front desk opens");
```

An MCP client says `notifications/cancelled` with the number of its request. The front desk ends the right of that call and
tells the store:

<!-- snippet: examples/authority_drain.rs#cancel -->
```rust title="examples/authority_drain.rs"
let count = post("dana", json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "store.count", "arguments": {}}}));
let count = tokio::spawn(count);
let authority = Arc::clone(&cold.authority);
wait_until("the count runs", || authority.running_count() == 1).await;

let stop = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7}});
post("eli", stop.clone()).await.expect("the front desk answers");
tokio::time::sleep(Duration::from_millis(500)).await;
assert_eq!(cold.authority.running_count(), 1, "eli did not ask for the count, and cannot stop it");

post("dana", stop).await.expect("the front desk answers");
wait_until("the count is stopped", || authority.running_count() == 0).await;
```

The number alone is not enough. It is looked up among the calls of the one who asks.

## What to try next

- Make the office fall silent: take out the task that repeats its word, and keep a watch running.
- Let the watch ignore the stop, with `register_mcp_tool_unstoppable`, and read the record of its stop.
- Next in the journey: who may hold such a right next, in [who may coordinate next](strict-eligibility.md).

## Where this matters

Use this where work outlives the moment it was allowed: long jobs, streams, machines that somebody may drive for a while. For
calls that take a second, the check at the door is enough ([two doors](two-doors.md)). For security,
[authorising actions](../guide/20-authorising-actions.md) and [the Security pages](../secure/README.md) go on from here. For
operators, [the Operations pages](../operate/README.md) say how to watch a fleet and what to check before it goes live. For
auditors, [the Audit pages](../audit/README.md) say [what is left on record](../audit/endings-on-the-record.md) when a right ends.

## Tested by

CI runs this program on every change, in the job `Test`, and compares what it prints with this page. The
[design record](../design/authority-at-execution.md) says what the two times mean and how the bound is made up.
