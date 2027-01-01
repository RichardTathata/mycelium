# Examples

Every example is a program that you can run, and uses only what is public in the library. Many have [a page with a moving diagram](../docs/journey/README.md). This index has all of them.

## What do you want to see?

<!-- chooser:start -->
- **The mesh** — [`conway`](../docs/develop/sharing-state.md#examples-that-show-this): 256 nodes play the Game of Life, one cell each, and know each other's cells only from the shared state. `cargo run --example conway --features metrics`, then open `http://127.0.0.1:8090/` and choose *Live (Rust)*.
- **Self-provisioning** — [`provisioning_viz`](coop/README.md#browser-showcases): work needs something that no node has. One installs it, and when that one is stopped, another does. `cargo run -p mycelium-coop-examples --features wasm,metrics --bin provisioning_viz`, then open `http://127.0.0.1:8101/`.
- **Governed action** — [`procurement_authority`](../docs/examples/procurement-authority.md): an agent may buy up to a limit. One purchase goes through, one is refused, and for one nobody can say whether it may. `cargo run -p mycelium-coop-examples --bin procurement_authority`.
- **Operational insight** — [`diagnostics`](../docs/examples/diagnostics.md): something is wrong, and a node that nobody told finds it and says what to do. `cargo run -p mycelium-coop-examples --bin diagnostics`.
<!-- chooser:end -->

The first two run until you stop them.

## Learning path

<!-- path:start -->
1. **[`first_fleet`](../docs/examples/first-fleet.md)** — from the published programs, with no compiler: a spare machine installs a component you signed, because somebody asks for it, and a second one takes over when it stops.
2. **[`fridge_board`](../docs/examples/fridge-board.md)** — in a program of your own: three nodes keep one list with nobody in charge of it, and one that was switched off catches up.
3. **[`provisioning`](coop/README.md#04--provisioning--the-flagship)** — work waits while no depot can do it; a depot installs what is missing, the work goes through, and another depot takes over when that one is stopped.
4. **[guide 20](../docs/guide/20-authorising-actions.md) with [`authority_drain`](../docs/examples/authority-drain.md)** — what an agent may do, checked where the work happens, and stopped when its authority lapses.
5. **[`what-is-proven.md`](../docs/operations/what-is-proven.md)** — what CI proves on every merge, what is demonstrated with its bound stated, and what is not yet shown.
<!-- path:end -->

Without a compiler, and in Python or TypeScript, begin with [the first hour](../docs/develop/first-hour.md).

## Which example fits my situation?

| You want to | Look at |
|---|---|
| understand how nodes work together | [`fridge_board`](../docs/examples/fridge-board.md), then [`seed_exchange_calls`](../docs/examples/seed-exchange-calls.md), then [`stigmergy`](../docs/examples/stigmergy.md) |
| connect a program that you have | [the quickstart in Python and TypeScript](../docs/examples/sdk-quickstart.md), then [`two_doors`](../docs/examples/two-doors.md) |
| see a fleet mend itself | [`first_fleet`](../docs/examples/first-fleet.md), [`provisioning_viz`](coop/README.md#browser-showcases), [`coordinator_by_accretion`](../docs/examples/coordinator-by-accretion.md) |
| limit what agents may do | [`guardrail_fleet`](../docs/examples/guardrail-fleet.md), [`procurement_authority`](../docs/examples/procurement-authority.md), [`authority_drain`](../docs/examples/authority-drain.md) |
| show afterwards what happened | `auditor_questions` and `receipt_ladder` below, [`why_not_installed`](../docs/examples/why-not-installed.md), [`replay_a_bundle`](../docs/examples/replay-a-bundle.md) |
| work with another organisation | [`foodbank_federation`](../docs/examples/foodbank-federation.md) |

## The capability matrix

| Column | |
|---|---|
| I, II, III, IV | what it uses: shared state, signals, agreement, capabilities and agents. ● much, ○ also, · not |
| Level | `Intro` or `Adv`anced. ★ is one of the best to show to others |
| Surface | `Web`, in a browser, or `CLI`, in the terminal |
| LLM | `real` needs a model, `mock` has a stand-in |
| Audit, Metrics | it writes signed records; it offers numbers |
| CI | ✓ runs on every change. ✓ᵖ runs when certain files change, and every night. · is only built |
| Declared | there is [a directory with unit files](units/README.md) for it |

`scripts/check-example-matrix.py` compares the column *CI* with what CI really runs.

| Example | I | II | III | IV | Level | Surface | LLM | Audit | Metrics | CI | Declared |
|---|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|
| **Start here**: one file each, and nothing to set up | | | | | | | | | | | |
| [`first_fleet`](../docs/examples/first-fleet.md) · [src](first_fleet) | ○ | · | · | ● | Intro | CLI | · | · | · | ✓ | · |
| [`fridge_board`](../docs/examples/fridge-board.md) · [src](fridge_board.rs) | ● | · | · | · | Intro | CLI | · | · | · | ✓ | · |
| [`hello_capability`](../docs/develop/service-calls.md#examples-that-show-this) · [src](hello_capability.rs) | · | · | · | ● | Intro | CLI | · | · | · | · | [✓](units/hello_capability/) |
| [`repair_manuals`](../docs/examples/repair-manuals.md) · [src](../mycelium-wasm-host/examples/repair_manuals.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`why_not_installed`](../docs/examples/why-not-installed.md) · [src](../mycelium-wasm-host/examples/why_not_installed.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`first_stem_fleet`](../docs/examples/first-stem-fleet.md) · [src](../mycelium-wasm-host/examples/first_stem_fleet.rs) | ○ | · | · | ● | Intro | CLI | · | · | · | ✓ | · |
| [`compare_stem_observations`](../docs/audit/declared-versus-observed.md) · [src](compare_stem_observations.rs) | · | · | · | · | Intro | CLI | · | · | · | ✓ | · |
| [`conway`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](conway.rs) | ● | ○ | · | · | Intro | Web | · | · | ✓ | · | · |
| [`distributed_lock`](../docs/develop/agreeing.md#be-alone-with-something) · [src](distributed_lock.rs) | · | · | ● | · | Intro | CLI | · | · | · | · | · |
| [`invoke_skill`](../docs/examples/community.md) · [src](invoke_skill.rs) | ○ | · | · | ● | Intro | CLI | · | · | · | · | · |
| [`semantic_coordination`](../docs/develop/meaning-and-knowledge.md#examples-that-show-this) · [src](semantic_coordination.rs) | · | ● | · | ○ | Intro | CLI | · | · | · | · | [✓](units/semantic_coordination/) |
| [`ride_share_signals`](../docs/examples/ride-share-signals.md) · [src](ride_share_signals.rs) | · | ● | · | ○ | Intro | CLI | · | · | · | ✓ | [✓](units/ride_share_signals/) |
| **More in this directory** | | | | | | | | | | | |
| [`harvest_log`](../docs/examples/harvest-log.md) · [src](harvest_log.rs) | ● | · | · | ○ | Adv | CLI | · | · | · | ✓ | · |
| [`seed_exchange_calls`](../docs/examples/seed-exchange-calls.md) · [src](seed_exchange_calls.rs) | ● | ● | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`bike_depots`](../docs/examples/bike-depots.md) · [src](bike_depots.rs) | ● | ○ | · | ● | Adv | CLI | · | · | · | ✓ | [✓](units/bike_depots/) |
| [`llm_agent`](../docs/develop/a-fleet-that-grows.md#examples-that-show-this) · [src](llm_agent.rs) | ○ | ○ | · | ● | Adv | Web | mock | · | ✓ | · | [✓](units/llm_agent/) |
| [`coordinator_comparison`](README.md#for-our-papers) · [src](coordinator_comparison.rs) | ● | · | · | ● | Adv | CLI | · | · | · | · | · |
| [`three_arm_workdist`](README.md#for-our-papers) · [src](three_arm_workdist.rs) | ● | · | · | ● | Adv | CLI | · | · | · | · | · |
| [`three_node_demo`](chat/README.md) · [src](three_node_demo.rs) ★ | ● | ● | ● | ● | Adv | Web | real | · | · | ✓ | [✓](units/three_node_demo/) |
| [`ops_console`](ops_console/README.md#how-to-run) · [src](ops_console) † | ○ | ○ | ○ | ○ | Adv | Web | · | · | · | · | · |
| [`observed_fleet`](ops_console/README.md#how-to-run) · [src](observed_fleet.rs) | ● | · | · | ● | Adv | Web | · | · | ● | ✓ | · |
| [`operators_morning`](../docs/examples/operators-morning.md) · [src](operators_morning.rs) | ○ | ○ | · | ● | Adv | CLI | · | · | ● | ✓ | [✓](units/operators_morning/) |
| **What an answer proves, and who may do what** | | | | | | | | | | | |
| [`receipt_ladder`](../docs/develop/what-an-answer-means.md#examples-that-show-this) · [src](receipt_ladder.rs) | ● | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`replay_a_bundle`](../docs/examples/replay-a-bundle.md) · [src](../mycelium-sim/examples/replay_a_bundle.rs) | · | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`curator_handover`](../docs/examples/curator-handover.md) · [src](../mycelium-wiki/examples/curator_handover.rs) | · | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`strict_eligibility`](../docs/examples/strict-eligibility.md) · [src](strict_eligibility.rs) | ○ | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`control_envelope_viz`](../docs/operate/stability-and-control.md#examples-that-show-this) · [src](control_envelope_viz.rs) | ○ | · | · | ● | Adv | Web | · | · | ✓ | · | · |
| [`knowledge_layer`](../docs/design/knowledge-layer.md#7-what-lands-next) · [src](knowledge_layer.rs) | ● | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`foodbank_federation`](../docs/examples/foodbank-federation.md) · [src](foodbank_federation.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`procurement_authority`](../docs/examples/procurement-authority.md) · [src](coop/src/bin/procurement_authority.rs) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`card_feed`](../docs/examples/card-feed.md) · [src](coop/src/bin/card_feed.rs) | · | · | · | · | Intro | CLI | · | · | · | ✓ | · |
| [`two_doors`](../docs/examples/two-doors.md) · [src](two_doors.rs) | ○ | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | [✓](units/two_doors/) |
| [`destination_commit`](../docs/operations/companions.md#mycelium-effects--the-transactional-destination) · [src](../mycelium-effects/examples/destination_commit.rs) | ● | · | · | · | Adv | CLI | · | · | · | ✓ | · |
| [`counting_destination`](../docs/operations/companions.md#mycelium-effects--the-transactional-destination) · [src](../mycelium-effects/examples/counting_destination.rs) | ● | · | · | · | Adv | CLI | · | · | · | · | · |
| [`redistribution_cn`](../docs/examples/redistribution-cn.md) · [src](../mycelium-commitment/examples/redistribution_cn.rs) | · | ● | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`authority_drain`](../docs/examples/authority-drain.md) · [src](authority_drain.rs) | · | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| [`composed_commit`](../docs/design/composed-effect.md#9-enforced-at-the-destination-2026-09-29) · [src](composed_commit.rs) | · | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| [`confined_fleet_node`](../docs/operations/confined-fleet.md#1-before-you-start-does-your-cni-enforce-networkpolicy) · [src](confined_fleet_node.rs) | ○ | · | · | ● | Adv | CLI | · | ✓ | · | ✓ᵖ | [✓](units/confined_fleet_node/) |
| [`strands_fleet_node`](../docs/examples/strands-fleet.md) · [src](strands_fleet_node.rs) | ● | · | ○ | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| [`eve_fleet_node`](../docs/examples/eve-weather.md) · [src](eve_fleet_node.rs) | ○ | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| **Votes, leaders and identity** | | | | | | | | | | | |
| [`coordination_integrity`](../docs/develop/agreeing.md#choose-a-leader) · [src](coordination_integrity.rs) | · | · | ● | ○ | Adv | CLI | · | · | · | ✓ | · |
| [`battery_dispatch`](../docs/examples/battery-dispatch.md) · [src](battery_dispatch.rs) | ○ | · | ● | · | Adv | CLI | · | · | · | ✓ | · |
| [`coordinator_by_accretion`](../docs/examples/coordinator-by-accretion.md) · [src](coordinator_by_accretion.rs) | · | · | ○ | ● | Adv | CLI | · | · | · | ✓ | · |
| [`coordination_viz`](../docs/examples/coordinator-by-accretion.md) · [src](coordination_viz.rs) | · | · | ○ | ● | Adv | Web | · | · | ✓ | · | · |
| [`identity_one_record`](../docs/guide/09-security.md#identity-proofs-on-by-default-and-what-turning-them-off-means) · [src](identity_one_record.rs) | ● | · | · | ○ | Adv | CLI | · | · | · | ✓ | · |
| [`auditor_questions`](../docs/guide/09-security.md#three-questions-an-auditor-asks) · [src](auditor_questions.rs) | ● | · | · | ○ | Adv | CLI | · | ✓ | · | ✓ | · |
| [`federation_trust_is_not_transitive`](../docs/guide/17-federation.md#three-domains--the-question-two-cannot-ask) · [src](federation_trust_is_not_transitive.rs) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| **Food-Rescue Co-op** — [`coop/README.md`](coop/README.md), one constructive world | | | | | | | | | | | |
| [`mailbox_llm`](../docs/examples/mailbox-llm.md) · [src](coop/src/bin/mailbox_llm.rs) | ○ | · | · | ● | Adv | CLI | mock | · | · | ✓ | [✓](units/mailbox_llm/) |
| [`stigmergy`](../docs/examples/stigmergy.md) · [src](coop/src/bin/stigmergy.rs) | · | ● | · | ○ | Adv | CLI | · | · | · | ✓ | [✓](units/stigmergy/) |
| [`stigmergy_viz`](../docs/examples/stigmergy.md) · [src](coop/src/bin/stigmergy_viz.rs) | · | ● | · | ○ | Adv | Web | · | · | ✓ | · | [✓](units/stigmergy/) |
| [`elastic_intent`](../docs/examples/elastic-intent.md) · [src](coop/src/bin/elastic_intent.rs) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | [✓](units/elastic_intent/) |
| [`provisioning`](coop/README.md#04--provisioning--the-flagship) · [src](coop/src/bin/provisioning.rs) ★ | · | · | · | ● | Adv | CLI | · | · | · | ✓ | [✓](units/provisioning/) |
| [`provisioning_viz`](coop/README.md#browser-showcases) · [src](coop/src/bin/provisioning_viz.rs) ★ | · | · | · | ● | Adv | Web | · | · | ✓ | · | [✓](units/provisioning/) |
| [`federation_facts`](coop/README.md#05--federation_facts) · [src](coop/src/bin/federation_facts.rs) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | [✓](units/federation_facts/) |
| [`rotation`](coop/README.md#06--rotation) · [src](coop/src/bin/rotation.rs) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`consensus`](coop/README.md#07--consensus) · [src](coop/src/bin/consensus.rs) | · | ○ | ● | · | Adv | CLI | · | · | · | ✓ | · |
| [`llm_pipeline`](coop/README.md#08--llm_pipeline) · [src](coop/src/bin/llm_pipeline.rs) | · | · | · | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`mcp_toolgrowth`](coop/README.md#09--mcp_toolgrowth) · [src](coop/src/bin/mcp_toolgrowth.rs) | ○ | · | · | ● | Adv | CLI | mock | · | · | ✓ | [✓](units/mcp_toolgrowth/) |
| [`llm_council`](coop/README.md#10--llm_council) · [src](coop/src/bin/llm_council.rs) | · | · | · | ● | Adv | CLI | mock | · | · | ✓ | [✓](units/llm_council/) |
| [`llm_council_viz`](coop/README.md#browser-showcases) · [src](coop/src/bin/llm_council_viz.rs) | · | · | · | ● | Adv | Web | mock | · | ✓ | · | [✓](units/llm_council/) |
| [`catalog`](../docs/examples/catalog.md) · [src](coop/src/bin/catalog.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | [✓](units/catalog/) |
| [`catalog_viz`](../docs/examples/catalog.md) · [src](coop/src/bin/catalog_viz.rs) | ○ | · | · | ● | Adv | Web | · | · | ✓ | · | [✓](units/catalog/) |
| [`model_deploy`](coop/README.md#with-a-real-model) · [src](coop/src/bin/model_deploy.rs) | ○ | · | · | ● | Adv | CLI | real | · | · | · | [✓](units/model_deploy/) |
| [`reheal_deploy`](coop/README.md#with-a-real-model) · [src](coop/src/bin/reheal_deploy.rs) | ○ | · | · | ● | Adv | CLI | mock | · | · | · | [✓](units/reheal_deploy/) |
| [`diagnostics`](../docs/examples/diagnostics.md) · [src](coop/src/bin/diagnostics.rs) | · | ● | · | ○ | Adv | CLI | · | · | · | ✓ | · |
| **Companions** — blackboard · tuple-space · wiki, atop I/II | | | | | | | | | | | |
| [`microgrid`](../mycelium-blackboard/examples/README.md#microgrid) · [src](../mycelium-blackboard/examples/microgrid.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`microgrid_viz`](../mycelium-blackboard/examples/README.md#microgrid_viz) · [src](../mycelium-blackboard/examples/microgrid_viz.rs) | ○ | · | · | ● | Adv | Web | · | · | ✓ | ✓ | · |
| [`redistribution`](../mycelium-tuple-space/examples/README.md#redistribution) · [src](../mycelium-tuple-space/examples/redistribution.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`redistribution_viz`](../mycelium-tuple-space/examples/README.md#redistribution_viz) · [src](../mycelium-tuple-space/examples/redistribution_viz.rs) | ○ | · | · | ● | Adv | Web | · | · | ✓ | · | · |
| [`admission`](../docs/operate/stability-and-control.md#examples-that-show-this) · [src](../mycelium-tuple-space/examples/admission.rs) | ○ | · | · | ● | Adv | CLI | · | · | · | · | · |
| [`fluid_pipeline`](fluid_pipeline/README.md) · [src](fluid_pipeline) | · | · | · | ● | Adv | CLI | · | · | · | ✓ | · |
| [`wiki_chat`](../docs/examples/wiki-chat.md) · [src](../mycelium-wiki/examples/wiki_chat.rs) | ○ | · | · | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`wiki_council_viz`](../docs/examples/wiki-chat.md) · [src](../mycelium-wiki/examples/wiki_council_viz.rs) ★ | ○ | · | · | ● | Adv | Web | real | · | ✓ | · | · |
| **Reasoning** — [`mycelium-reason/examples/README.md`](../mycelium-reason/examples/README.md) | | | | | | | | | | | |
| [`fleet_reasoning`](../docs/examples/fleet-reasoning.md) · [src](../mycelium-reason/examples/fleet_reasoning.rs) | · | · | · | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`reason_node`](../docs/examples/fleet-reasoning.md) · [src](../mycelium-reason/examples/reason_node.rs) | ○ | · | · | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`reheal_node`](../docs/examples/fleet-reasoning.md) · [src](../mycelium-reason/examples/reheal_node.rs) | ○ | · | ○ | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`ollama_serve`](../mycelium-reason/examples/README.md#ollama_serve) · [src](../mycelium-reason/examples/ollama_serve.rs) | · | · | · | ● | Adv | CLI | real | · | · | · | · |
| [`openai_serve`](../mycelium-reason/examples/README.md#openai_serve) · [src](../mycelium-reason/examples/openai_serve.rs) | · | · | · | ● | Adv | CLI | real | · | · | · | · |
| **Guardrails** — [`mycelium-guardrails/examples/README.md`](../mycelium-guardrails/examples/README.md) | | | | | | | | | | | |
| [`guardrail_fleet`](../docs/examples/guardrail-fleet.md) · [src](../mycelium-guardrails/examples/guardrail_fleet.rs) | · | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| [`guardrail_wedge`](../docs/examples/guardrail-fleet.md) · [src](../mycelium-guardrails/examples/guardrail_wedge.rs) | · | · | · | ● | Adv | CLI | · | ✓ | · | ✓ | · |
| [`guardrail_viz`](../docs/examples/guardrail-fleet.md) · [src](../mycelium-guardrails/examples/guardrail_viz.rs) ★ | · | · | · | ● | Adv | Web | · | ✓ | ✓ | · | · |
| **Python interop** — external agents & skills | | | | | | | | | | | |
| [`a2a_langchain`](a2a_langchain/README.md) · [src](a2a_langchain) | · | · | · | ● | Adv | CLI | real | · | · | · | · |
| [`sdk_quickstart`](../docs/examples/sdk-quickstart.md) · [src](sdk_quickstart) | ● | ● | · | ● | Intro | CLI | · | · | · | ✓ | · |
| [`langgraph`](../docs/examples/langgraph.md) · [src](langgraph) | ○ | · | ○ | ● | Adv | CLI | mock | · | · | ✓ | · |
| [`community`](../docs/examples/community.md) · [src](community) | · | · | · | ● | Adv | Web | real | ✓ | · | ✓ | · |

† The Ops Console only looks at other nodes, so it has an ○ in every column.

**Harness binaries.** `federation_node`, `scrape_fleet_node`, `scrape_worker_node` and `a2a_sdk_node` are not in the list. Tests start them, and they show nothing by themselves.

## Browser showcases

They run until you stop them. Each has a port of its own, so several can run at once.

| Showcase | Port | Run |
|---|:--:|---|
| [`microgrid_viz`](../mycelium-blackboard/examples/README.md) | `:8091` | `cargo run -p mycelium-blackboard --example microgrid_viz --features gateway,metrics` |
| [`stigmergy_viz`](../docs/examples/stigmergy.md) | `:8092` | `cargo run -p mycelium-coop-examples --bin stigmergy_viz --features metrics` |
| [`control_envelope_viz`](../docs/operate/stability-and-control.md#examples-that-show-this) | `:8096` | `cargo run --example control_envelope_viz --features metrics` |
| [`redistribution_viz`](../mycelium-tuple-space/examples/README.md) | `:8093` | `cargo run -p mycelium-tuple-space --example redistribution_viz --features gateway,metrics` |
| [`llm_council_viz`](coop/README.md) | `:8094` | `cargo run -p mycelium-coop-examples --bin llm_council_viz --features metrics` |
| [`provisioning_viz`](coop/README.md) ★ | `:8101` | `cargo run -p mycelium-coop-examples --features wasm,metrics --bin provisioning_viz` |
| [`catalog_viz`](../docs/examples/catalog.md) | `:8098` | `cargo run -p mycelium-coop-examples --features wasm,metrics --bin catalog_viz` |
| [`wiki_council_viz`](../docs/examples/wiki-chat.md) ★ | `:8095` | `cargo run -p mycelium-wiki --example wiki_council_viz --features gateway,llm,metrics` |
| [`guardrail_viz`](../docs/examples/guardrail-fleet.md) ★ | `:8097` | `cargo run -p mycelium-guardrails --example guardrail_viz --features compliance,gateway,metrics-export` |
| [`conway`](../docs/develop/sharing-state.md) | `:8090` | `cargo run --example conway --features metrics` |
| [`coordination_viz`](../docs/examples/coordinator-by-accretion.md) | `:8100` | `cargo run --example coordination_viz --features metrics` |
| [`conway-gpu`](conway-gpu/README.md) | — | `cargo run --release -p conway-gpu` (GPU/wgpu; no gateway) |

## Ops Console

[One page](ops_console/README.md) that shows several nodes side by side, in your browser. It works with any node that names the page's address in its configuration.

```
cargo run --example observed_fleet --features metrics
python3 -m http.server 8099 --bind 127.0.0.1 --directory examples/ops_console
```

## For our papers

[`coordinator_comparison.rs`](coordinator_comparison.rs) and [`three_arm_workdist.rs`](three_arm_workdist.rs) are experiments, and no introduction. The first compares how good a guess a program in the middle makes about free workers. The second
compares how long the work takes if it is sent, if it is guessed, and if it is fetched. Each says at its top how it is made.

## Shared setup

**Rust** is needed for most of them. The repository names the version, and `cargo` fetches it by itself.

**Ollama**, for a real model on your own machine, where an example asks for one:

```bash
ollama serve                 # in a terminal of its own
ollama pull llama3.2         # some examples name another one
```

Any service that speaks the OpenAI protocol will do as well: set `OLLAMA_BASE_URL` and `OLLAMA_MODEL`, or `OPENAI_API_KEY` where the example says so. Small models sometimes choose the wrong tool. `qwen3:14b` was reliable.

**Python** 3.11 or later, for the examples in Python:

```bash
python -m venv .venv && source .venv/bin/activate
pip install './mycelium-py[typed]' ./langgraph-checkpoint-mycelium
```

**Docker** with Compose 2, for those that say so.

## Write one

An example has a page in [`docs/examples/`](../docs/examples/redistribution-cn.md), which begins as a copy of [the template](../docs/templates/example-page.md). The README beside the code says in a few lines what it is and how to run it, and links that page.
