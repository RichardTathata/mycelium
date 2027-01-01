# What the library can do

<!-- Made from docs/examples/capabilities.toml by scripts/check-capabilities.py --write. Edit that file. -->

Every capability, by the chapter of [the journey](../journey/README.md) it belongs to. A dash means that no
example shows it on its own.

## 1. A fleet that grows

| Capability | Feature page | Example |
|---|---|---|
| <a id="st1"></a>Embed the library in a program, and leave out what it does not need | — | [`fridge_board`](../examples/fridge-board.md) |
| <a id="st2"></a>Run the published node | [Published node](../features/published-node.md) | [`first_fleet`](../examples/first-fleet.md) |
| <a id="st3"></a>`mycelium init`: a project to start from | [Init](../features/init.md) | [`first_fleet`](../examples/first-fleet.md) |
| <a id="st4"></a>`mycelium doctor`: what a node enforces, before it starts | [Doctor](../features/doctor.md) | [`first_fleet`](../examples/first-fleet.md) |
| <a id="st5"></a>`mycelium skills get fleet`: the guide for a coding agent | [Agent guide](../features/agent-guide.md) | [`first_fleet`](../examples/first-fleet.md) |
| <a id="st6"></a>Choose what is built in | — | [`operators_morning`](../examples/operators-morning.md) |

## 2. Share state

| Capability | Feature page | Example |
|---|---|---|
| <a id="kv1"></a>Shared state that every node holds: the later write wins, and gaps repair themselves | [Gossip KV](../features/gossip-kv.md) | [`conway`](../../examples/README.md#the-capability-matrix), [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv2"></a>Entries that expire | — | [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv3"></a>A limit on the size of a write, refused by name | — | [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv4"></a>State that survives a restart | [Persistence](../features/persistence.md) | [`receipt_ladder`](../../examples/README.md#the-capability-matrix), [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv5"></a>State encrypted on disk | [Data-at-rest encryption](../features/data-at-rest-encryption.md) | — |
| <a id="kv6"></a>Receipts that say how far a write got | [Durability receipts](../features/durability-receipts.md) | [`receipt_ladder`](../../examples/README.md#the-capability-matrix) |
| <a id="kv7"></a>Logs that nodes append to and follow | [Log overlay](../features/log-overlay.md) | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`harvest_log`](../examples/harvest-log.md) |
| <a id="kv8"></a>Schemas, and changing them | — | [`harvest_log`](../examples/harvest-log.md) |
| <a id="kv9"></a>A manifest of the mesh | — | [`harvest_log`](../examples/harvest-log.md) |
| <a id="kv10"></a>Who owns which keys, and how a stray write is noticed | — | — |
| <a id="kv11"></a>How nodes find each other | — | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv12"></a>Noticing that a node has failed | [Failure detection (SWIM, local-health aware)](../features/failure-detector.md) | [`fridge_board`](../examples/fridge-board.md) |
| <a id="kv13"></a>Nearest first | [Topology locality](../features/locality.md) | [`seed_exchange_calls`](../examples/seed-exchange-calls.md) |

## 3. Signal

| Capability | Feature page | Example |
|---|---|---|
| <a id="sg1"></a>Signals to everyone, a group or one node | [Signal mesh: admission, forwarding, suppression](../features/signal-mesh.md) | [`semantic_coordination`](../../examples/README.md#the-capability-matrix), [`ride_share_signals`](../examples/ride-share-signals.md) |
| <a id="sg2"></a>Groups, and who may join | [Groups and governed membership](../features/governed-membership.md) | [`elastic_intent`](../examples/elastic-intent.md) |
| <a id="sg3"></a>Routing by load, with no router | [Opacity and stigmergic routing](../features/opacity.md) | [`stigmergy`](../examples/stigmergy.md) |
| <a id="sg4"></a>Intents: a wanted state that fades when nobody renews it | [Intents (evaporating desired state)](../features/intents.md) | [`elastic_intent`](../examples/elastic-intent.md) |
| <a id="sg5"></a>A mailbox: delivered in order, and kept | [The mailbox (durable, ordered delivery)](../features/mailbox.md) | [`mailbox_llm`](../examples/mailbox-llm.md) |
| <a id="sg6"></a>Calls: to one node, to many, and in bulk | [Service calls: RPC, scatter-gather and bulk](../features/service-calls.md) | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`seed_exchange_calls`](../examples/seed-exchange-calls.md) |
| <a id="sg7"></a>Signals that are confirmed, ordered or spread over shards | — | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`ride_share_signals`](../examples/ride-share-signals.md) |
| <a id="sg8"></a>Lanes, so that urgent traffic is not held up | — | — |
| <a id="sg9"></a>Coordinating by meaning instead of address | — | [`semantic_coordination`](../../examples/README.md#the-capability-matrix), [`ride_share_signals`](../examples/ride-share-signals.md) |
| <a id="sg10"></a>Signals over HTTP | — | [`sdk_quickstart`](../examples/sdk-quickstart.md) |

## 4. Agree

| Capability | Feature page | Example |
|---|---|---|
| <a id="ag1"></a>Deciding one value: proposals, votes and a quorum | [Consensus, electorates, locks and leadership](../features/consensus-electorates.md) | [`consensus`](../../examples/README.md#the-capability-matrix), [`coordination_integrity`](../../examples/README.md#the-capability-matrix), [`battery_dispatch`](../examples/battery-dispatch.md) |
| <a id="ag2"></a>Who may vote | [Consensus, electorates, locks and leadership](../features/consensus-electorates.md) | [`battery_dispatch`](../examples/battery-dispatch.md) |
| <a id="ag3"></a>Choosing a leader, and what winning means | [Consensus, electorates, locks and leadership](../features/consensus-electorates.md) | [`coordination_integrity`](../../examples/README.md#the-capability-matrix), [`battery_dispatch`](../examples/battery-dispatch.md) |
| <a id="ag4"></a>Locks with fencing tokens | [Consensus, electorates, locks and leadership](../features/consensus-electorates.md) | [`distributed_lock`](../../examples/README.md#the-capability-matrix), [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`battery_dispatch`](../examples/battery-dispatch.md) |
| <a id="ag5"></a>A value that everybody reads the same | — | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`battery_dispatch`](../examples/battery-dispatch.md) |
| <a id="ag6"></a>The pitfall of one node that collects every single-writer role | — | [`coordinator_by_accretion`](../examples/coordinator-by-accretion.md) |
| <a id="ag7"></a>The contract net: announce, offer, award, report | [The contract net (commitments)](../features/contract-net.md) | [`redistribution_cn`](../examples/redistribution-cn.md) |

## 5. Grow capabilities

| Capability | Feature page | Example |
|---|---|---|
| <a id="gc1"></a>Finding who can do something | [Capability discovery](../features/capability-discovery.md) | [`hello_capability`](../../examples/README.md#the-capability-matrix), [`first_fleet`](../examples/first-fleet.md) |
| <a id="gc2"></a>Groups that form around a capability | — | [`elastic_intent`](../examples/elastic-intent.md) |
| <a id="gc3"></a>The stem: a generic host | [The stem node](../features/stem.md) | [`first_stem_fleet`](../examples/first-stem-fleet.md), [`first_fleet`](../examples/first-fleet.md), [`provisioning`](../../examples/README.md#the-capability-matrix) |
| <a id="gc4"></a>Installing what is asked for and missing | [Demand-driven provisioning](../features/demand-provisioning.md) | [`first_fleet`](../examples/first-fleet.md), [`provisioning`](../../examples/README.md#the-capability-matrix), [`first_stem_fleet`](../examples/first-stem-fleet.md) |
| <a id="gc5"></a>The signed catalogue, and the peer cache | [Signed catalogue](../features/signed-catalogue.md) | [`first_fleet`](../examples/first-fleet.md), [`catalog`](../examples/catalog.md), [`first_stem_fleet`](../examples/first-stem-fleet.md) |
| <a id="gc6"></a>Publishing a component | [Artifact library and publishing](../features/artifact-library.md) | [`model_deploy`](../../examples/README.md#the-capability-matrix), [`repair_manuals`](../examples/repair-manuals.md) |
| <a id="gc7"></a>Presence bands: floors and ceilings | [Presence bands (floors and ceilings)](../features/presence-bands.md) | [`first_stem_fleet`](../examples/first-stem-fleet.md) |
| <a id="gc8"></a>Trying a new version in its shadow before accepting it | [Shadow acceptance (proposed, shadow, accept)](../features/shadow-acceptance.md) | [`provisioning`](../../examples/README.md#the-capability-matrix) |
| <a id="gc9"></a>Programs started from a declaration | [Declared activation](../features/declared-activation.md) | [`model_deploy`](../../examples/README.md#the-capability-matrix), [`repair_manuals`](../examples/repair-manuals.md) |
| <a id="gc10"></a>Programs confined to what they need | [Confined activations](../features/confined-activations.md) | [`repair_manuals`](../examples/repair-manuals.md) |
| <a id="gc11"></a>A proxy that holds a program to the hosts it may reach | [Activation egress proxy](../features/activation-egress-proxy.md) | [`repair_manuals`](../examples/repair-manuals.md) |
| <a id="gc12"></a>Serving a model as a skill | [Serving a model as a skill](../features/model-serving.md) | [`reheal_deploy`](../../examples/README.md#the-capability-matrix), [`reheal_node`](../examples/fleet-reasoning.md), [`fleet_reasoning`](../examples/fleet-reasoning.md) |
| <a id="gc13"></a>WASM components | [Hosted WASM components](../features/hosted-components.md) | [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix) |
| <a id="gc14"></a>What a host agrees to install, and from whom | — | [`provisioning`](../../examples/README.md#the-capability-matrix), [`catalog`](../examples/catalog.md), [`repair_manuals`](../examples/repair-manuals.md) |
| <a id="gc15"></a>Replacing a provider that stopped | — | [`rotation`](../../examples/README.md#the-capability-matrix), [`reheal_node`](../examples/fleet-reasoning.md), [`provisioning`](../../examples/README.md#the-capability-matrix) |
| <a id="gc16"></a>Unit files, and checking that they fit | [Unit files and wire-check](../features/unit-files-and-wire-check.md) | [`compare_stem_observations`](../../examples/README.md#the-capability-matrix), [`bike_depots`](../examples/bike-depots.md) |
| <a id="gc17"></a>`mycelium declare`: units kept current at a gateway | [Declare](../features/declare.md) | [`bike_depots`](../examples/bike-depots.md) |
| <a id="gc18"></a>Comparing what was declared with what is there | — | [`compare_stem_observations`](../../examples/README.md#the-capability-matrix), [`bike_depots`](../examples/bike-depots.md) |
| <a id="gc19"></a>Work that recurs | [Recurring work](../features/recurring-work.md) | [`bike_depots`](../examples/bike-depots.md) |
| <a id="gc20"></a>Skill files and `skillrunner` | [Skills](../features/skills.md) | [`community`](../examples/community.md), [`invoke_skill`](../examples/community.md) |
| <a id="gc21"></a>MCP tools | [MCP tools](../features/mcp-tools.md) | [`three_node_demo`](../../examples/README.md#the-capability-matrix), [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix), [`two_doors`](../examples/two-doors.md) |
| <a id="gc22"></a>An MCP tool served from Python or TypeScript | — | [`mcp_toolgrowth`](../../examples/README.md#the-capability-matrix) |
| <a id="gc23"></a>Prompts as skills | [LLM prompt skills](../features/llm-prompt-skills.md) | [`mailbox_llm`](../examples/mailbox-llm.md), [`llm_pipeline`](../../examples/README.md#the-capability-matrix) |

## 6. Govern authority

| Capability | Feature page | Example |
|---|---|---|
| <a id="ga1"></a>Deciding on an action: permit, deny, or not established | [Authorising actions (the action evaluator)](../features/action-authorisation.md) | [`procurement_authority`](../examples/procurement-authority.md), [`two_doors`](../examples/two-doors.md) |
| <a id="ga2"></a>Rules and mandates from the declaration | [Authority from the declaration](../features/declared-authority.md) | — |
| <a id="ga3"></a>Checking again where the work runs | [Provider enforcement](../features/provider-enforcement.md) | [`authority_drain`](../examples/authority-drain.md) |
| <a id="ga4"></a>Mandates, and authority that ends | [Mandates and authority drain](../features/mandates.md) | [`authority_drain`](../examples/authority-drain.md), [`curator_handover`](../examples/curator-handover.md) |
| <a id="ga5"></a>Only those with a known history are eligible | — | [`strict_eligibility`](../examples/strict-eligibility.md) |
| <a id="ga6"></a>Grants: a person approves, and silence refuses | [Grants](../features/grants.md) | — |
| <a id="ga7"></a>The evidence journal | [Evidence journal](../features/evidence-journal.md) | [`procurement_authority`](../examples/procurement-authority.md) |
| <a id="ga8"></a>Linking a request to everything it caused | [Causal records](../features/causal-records.md) | — |
| <a id="ga9"></a>Holding new work while an effect is unknown | [Causal exposure policy](../features/exposure-policy.md) | — |
| <a id="ga10"></a>Limits over the whole fleet's history | [Fleet-wide history limits](../features/fleet-history-limits.md) | — |
| <a id="ga11"></a>Sending data only to models that may see it | [Inference routing as policy](../features/inference-routing.md) | — |
| <a id="ga12"></a>Guardrails | [Guardrails](../features/guardrails.md) | [`guardrail_fleet`](../examples/guardrail-fleet.md), [`guardrail_wedge`](../examples/guardrail-fleet.md) |
| <a id="ga13"></a>Budgets and governors that keep a fleet steady | [Adaptive stability (governors and profiles)](../features/adaptive-stability.md) | — |
| <a id="ga14"></a>A change committed once at its destination | [Destination commit (exactly-once effects)](../features/destination-commit.md) | [`destination_commit`](../../examples/README.md#the-capability-matrix), [`composed_commit`](../../examples/README.md#the-capability-matrix) |
| <a id="ga15"></a>Saying what an action changes outside, and how to find out | [The side-effect contract](../features/side-effects.md) | [`counting_destination`](../../examples/README.md#the-capability-matrix) |
| <a id="ga16"></a>Repeating only what failed | [Selective recovery](../features/selective-recovery.md) | — |
| <a id="ga17"></a>Turning work away before the queue is too long | — | [`admission`](../../examples/README.md#the-capability-matrix), [`redistribution`](../../examples/README.md#the-capability-matrix) |
| <a id="ga18"></a>Cancelling a call that is running | — | [`authority_drain`](../examples/authority-drain.md) |
| <a id="ga19"></a>Limits on an agent's turns and tools | — | [`llm_agent`](../../examples/README.md#the-capability-matrix) |

## 7. Secure

| Capability | Feature page | Example |
|---|---|---|
| <a id="se1"></a>Encrypted links and signed writes | [Mesh mTLS and signed writes](../features/mesh-mtls.md), [Signing envelope](../features/signing-envelope.md) | — |
| <a id="se2"></a>Node identity, and ending a key | [Node identity, proofs and revocation](../features/node-identity.md) | [`identity_one_record`](../../examples/README.md#the-capability-matrix) |
| <a id="se3"></a>The certificate authority off the node, and its successor | — | — |
| <a id="se4"></a>Certificates for services, and signed calls | [Client certificates for services](../features/client-certificates.md) | [`eve_fleet_node`](../examples/eve-weather.md) |
| <a id="se5"></a>Certificates for a developer's consent | [Developer consent certificates](../features/consent-certificates.md) | — |
| <a id="se6"></a>The HTTP gateway and its tokens | [The HTTP gateway and its credentials](../features/http-gateway.md) | — |
| <a id="se7"></a>Single sign-on | [Single sign-on at the gateway (OIDC)](../features/gateway-sso.md) | — |
| <a id="se8"></a>TLS at the gateway | [Gateway TLS](../features/gateway-tls.md) | — |
| <a id="se9"></a>Telling a provider who called the gateway | [Gateway caller identity](../features/gateway-caller-identity.md) | [`two_doors`](../examples/two-doors.md) |
| <a id="se10"></a>The hosts a node may call | [Egress allow-list](../features/egress-allow-list.md) | — |
| <a id="se11"></a>Credentials added on the way out | [Credentials attached at egress](../features/credentials-at-egress.md) | — |
| <a id="se12"></a>Agents that reach nothing but their gateway | [Confined fleet (agent pods reach only their gateway)](../features/confined-fleet.md) | [`confined_fleet_node`](../../examples/README.md#the-capability-matrix) |
| <a id="se13"></a>Roles, who may use or offer a capability, and removing a member | — | [`identity_one_record`](../../examples/README.md#the-capability-matrix) |
| <a id="se14"></a>Key exchange that also resists a quantum computer | — | — |
| <a id="se15"></a>Calls between separate organisations | [Federated domains](../features/federation.md) | [`foodbank_federation`](../examples/foodbank-federation.md) |
| <a id="se16"></a>Trust that does not pass through a third party | — | [`federation_trust_is_not_transitive`](../../examples/README.md#the-capability-matrix), [`foodbank_federation`](../examples/foodbank-federation.md) |
| <a id="se17"></a>AgentFacts: what an organisation says in public about its agents | [AgentFacts (public discovery across domains)](../features/agentfacts.md) | [`federation_facts`](../../examples/README.md#the-capability-matrix) |
| <a id="se18"></a>The profile for several organisations | [The multi-domain profile](../features/multi-domain-profile.md) | — |
| <a id="se19"></a>Records checked against their owner's signature when read | — | — |

## 8. Operate

| Capability | Feature page | Example |
|---|---|---|
| <a id="op1"></a>Metrics, traces and health | [Metrics and tracing](../features/metrics-and-tracing.md) | [`observed_fleet`](../examples/operators-morning.md), [`operators_morning`](../examples/operators-morning.md) |
| <a id="op2"></a>The Ops Console | [The Ops Console](../features/ops-console.md) | [`ops_console`](../../examples/README.md#the-capability-matrix), [`operators_morning`](../examples/operators-morning.md) |
| <a id="op3"></a>Finding out why something is missing | — | [`diagnostics`](../examples/diagnostics.md) |
| <a id="op4"></a>Exporting spans | [Span export](../features/span-export.md) | [`operators_morning`](../examples/operators-morning.md) |
| <a id="op5"></a>The report of what a node guarantees, and profiles | [Guarantee report and profiles](../features/guarantee-report.md) | [`operators_morning`](../examples/operators-morning.md) |
| <a id="op6"></a>Changing limits while the fleet runs | — | — |
| <a id="op7"></a>`mycelium test --faults`: a declaration against faults | [Fault classes against a declaration](../features/test-faults.md) | [`operators_morning`](../examples/operators-morning.md) |
| <a id="op8"></a>A fleet that reports the model card its agent runs | — | [`card_feed`](../examples/card-feed.md) |
| <a id="op9"></a>Deploying with Compose or Kubernetes | — | [`fluid_pipeline`](../../examples/README.md#the-capability-matrix) |
| <a id="op10"></a>Advice on settings from the fleet itself | — | [`operators_morning`](../examples/operators-morning.md) |
| <a id="op11"></a>Counters that say what the next release will refuse | — | — |

## 9. Audit and prove

| Capability | Feature page | Example |
|---|---|---|
| <a id="au1"></a>The audit trail, and exporting it | [Audit trail and audit export](../features/audit-trail.md) | [`auditor_questions`](../../examples/README.md#the-capability-matrix) |
| <a id="au2"></a>Every rule, and the trace of what each decided | [Rule catalogue and decision trace](../features/rule-catalogue-and-decision-trace.md) | [`why_not_installed`](../examples/why-not-installed.md) |
| <a id="au3"></a>Replaying a recorded run | [Replay bundles](../features/replay.md) | [`replay_a_bundle`](../examples/replay-a-bundle.md) |
| <a id="au4"></a>Looking up one decision and its evidence | — | — |
| <a id="au5"></a>What is proven, and the model of the consensus | — | — |
| <a id="au6"></a>The comparisons behind the papers | — | — |

## 10. Extend

| Capability | Feature page | Example |
|---|---|---|
| <a id="ex1"></a>The tuple space: a queue with stages | [Tuple space](../features/tuple-space.md) | [`llm_pipeline`](../../examples/README.md#the-capability-matrix), [`redistribution`](../../examples/README.md#the-capability-matrix) |
| <a id="ex2"></a>The blackboard: facts that many read and one uses | [Blackboard](../features/blackboard.md) | [`microgrid`](../examples/microgrid.md) |
| <a id="ex3"></a>Routing a request to a model | [The reason router](../features/reason-router.md) | [`fleet_reasoning`](../examples/fleet-reasoning.md), [`reason_node`](../examples/fleet-reasoning.md) |
| <a id="ex4"></a>Choosing what a model gets to read | [Context selection](../features/context-selection.md) | — |
| <a id="ex5"></a>Knowledge that keeps its source and its disagreements | [Knowledge layer](../features/knowledge-layer.md) | [`knowledge_layer`](../../examples/README.md#the-capability-matrix) |
| <a id="ex6"></a>A wiki that agents write | [Wiki substrate (git store, mirror, curator)](../features/wiki-substrate.md) | [`wiki_chat`](../examples/wiki-chat.md) |
| <a id="ex7"></a>Pipelines that slow down instead of filling up | — | [`fluid_pipeline`](../../examples/README.md#the-capability-matrix) |
| <a id="ex8"></a>Several prompts that decide together | — | [`llm_council`](../../examples/README.md#the-capability-matrix) |
| <a id="ex9"></a>Models on your own machine | — | [`ollama_serve`](../../examples/README.md#the-capability-matrix), [`openai_serve`](../../examples/README.md#the-capability-matrix) |
| <a id="ex10"></a>Python | — | [`langgraph`](../examples/langgraph.md), [`a2a_langchain`](../../examples/README.md#the-capability-matrix), [`sdk_quickstart`](../examples/sdk-quickstart.md) |
| <a id="ex11"></a>TypeScript | — | [`sdk_quickstart`](../examples/sdk-quickstart.md) |
| <a id="ex12"></a>LangGraph checkpoints | — | [`langgraph`](../examples/langgraph.md) |
| <a id="ex13"></a>Strands sessions | — | [`strands_fleet_node`](../examples/strands-fleet.md) |
| <a id="ex14"></a>A2A: agents of other frameworks | [A2A interoperability](../features/a2a.md) | [`two_doors`](../examples/two-doors.md), [`a2a_langchain`](../../examples/README.md#the-capability-matrix) |
| <a id="ex15"></a>Eve agents | [The Eve loader](../features/eve-loader.md) | [`eve_fleet_node`](../examples/eve-weather.md) |
| <a id="ex16"></a>What each adapter carries | [The adapter contract](../features/adapter-contract.md) | [`sdk_quickstart`](../examples/sdk-quickstart.md) |
