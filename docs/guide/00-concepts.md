# Concepts

The words of Mycelium, and the ideas behind them. Read the first part once. Come back to [the list of words](#glossary-quick-reference) when you meet one that you do not know.

## The ideas

**Every node is equal.** A node is one running program with Mycelium in it. There is no server that the others need, and none that knows everything. Each node has its own picture of the fleet, and the pictures become alike because nodes tell each other.

**Nodes say what they can do.** They publish it, and say it again every few seconds. Whoever needs something looks for a node that offers it. Nobody keeps a list. If a node stops, its offer is no longer repeated, and soon nobody believes it any more.

**Work is taken, and not given out.** A node that has time takes the next piece. Where something must be true only once, the nodes [vote](../develop/agreeing.md).

**A node speaks for itself only.** It can promise what it will do itself, and refuse what it does not want to do. It cannot promise for another. So an answer says only what the one who answers knows. If nobody knows, it says that it is unknown.

[Philosophy](../philosophy.md) explains why it is built like this.

## The three layers

| Layer | Gives you | Read |
|---|---|---|
| 1. Shared state | every node has the same entries, after a while. If two nodes write at once, the later one wins | [share state between nodes](../develop/sharing-state.md) |
| 2. Signals | events that go to all nodes, to a group, or to one, and are kept nowhere | [send an event to the nodes it concerns](../develop/events-and-scopes.md) |
| 3. Agreement | a vote, for what may be true only once | [agree where only one answer may stand](../develop/agreeing.md) |

On top of these are offers and calls, groups, tools, and the gateway for other programs. Layers 1 and 2 are a crate of their own, `mycelium-core` ([the library in one picture](../develop/one-picture.md)).

## Capability, skill, tool, agent card

Inside the fleet, you think in capabilities and skills. At its edge, a node speaks the forms that others know. Those are made from what the fleet has inside, and never the other way round.

| Word | What it is | Who uses it | See it |
|---|---|---|---|
| **Capability** | an offer: "I can do `nlp/summarize`". By itself it does nothing. It is there to be found | nodes of the fleet | [call a service by what it does](../develop/service-calls.md) |
| **Skill** | a capability with something behind it that answers. It can be a text for a model, or a program | nodes of the fleet | [a council of models](../../examples/coop/README.md) |
| **MCP tool** | a function with a described input, in the form of the Model Context Protocol | a model that looks for tools | [tools that appear when needed](../../examples/coop/README.md) |
| **A2A agent card** | a page that says what an agent can do, at `/.well-known/agent-card.json` | agents written with another framework | [LangChain calls the fleet](../../examples/a2a_langchain/README.md) |
| **AgentFacts** | a signed page about a node, at `/.well-known/agent-facts.json` | another organisation that looks for somebody | [AgentFacts](../features/agentfacts.md) |

### A skill or a tool?

| | MCP tool | Skill |
|---|---|---|
| Use it to | look something up, calculate, call another service | let a model think about something |
| Written in | any language | a text, or a small file without code |
| Calls a model | if it wants to | always |
| Uses other skills | no | yes |

They work together: a model can have tools and skills at the same time. [Give agents tools, and let agents call each other](../develop/tools-and-agents.md) shows both.

## What is easily mixed up

### Ways to tell somebody something

| You want to | Use | If the other is away |
|---|---|---|
| keep something for all to see | an entry in the shared state | it gets it when it is back |
| say that something happened | a signal | it misses it |
| be sure that it gets the event | a [mailbox](../features/mailbox.md) | the event waits |
| ask one node, and get an answer | a [call](../develop/service-calls.md) | you are told that it did not answer in time |
| ask many, and put the answers together | a call to several at once | you get the answers that came |
| send something large | a bulk transfer | as with a call |

### Ways to share work

| Your work | Use |
|---|---|
| goes through stages that you know | a [tuple space](../features/tuple-space.md) |
| is taken by whoever it fits | a [blackboard](../features/blackboard.md) |
| is offered, chosen and reported on | a [contract net](../features/contract-net.md) |
| comes back at fixed times | [recurring work](../features/recurring-work.md) |

[Share out work](../develop/coordinating-work.md) compares them. What a fleet learns and wants to keep belongs in a [wiki](../features/wiki-substrate.md).

### A copy or a disk

Other nodes have a copy of each entry. That saves it when **one** node is lost. When **all** nodes stop, only what was written to a disk is left. Writing to a disk is off until you [turn it on](../features/persistence.md).

### Two things called TTL

One is in each message, and counts how many more times it is passed on. The other belongs to an offer, and says how often it is repeated. Who reads an offer believes it for three such times. An entry does not go away by getting old: readers stop believing it.

### Two kinds of groups

| | Signal group | Capability group |
|---|---|---|
| Who is in it | who calls `join_group` | every node that offers what the group asks for |
| What it is for | sending an event to some nodes only | finding, or keeping, a set of nodes |
| How large it is | as many as join | as many as fit, or a number [that you set](../features/governed-membership.md) |

**Do not give both the same name.** They would then be one group: a signal to it reaches the members of both, and who calls `join_group` counts in its votes.

### Refused, unknown, and not proven

Answers say what you should do next. So these are kept apart:

| Answer | It says | And not |
|---|---|---|
| `DeliveryUnknown` | nobody knows if it happened. Ask again | that nothing happened |
| `Deny` | a rule forbids it | |
| `Indeterminate` | it could not be found out whether it is allowed. It does not run | that it is forbidden |
| `Conflict` | the same operation, with another content | |
| `MandateSuperseded` | your right has ended. Do not try again | a conflict |
| `InsufficientEvidence` | too little is known to judge | that it is bad |

### What a rule is worth

Some rules are enforced: who breaks them is refused. Others are agreements: every node keeps to them, and if one does not, it is noticed and counted, but not stopped. Which of the two it is, each page says under its limits.
[Records you can trust](../secure/records-you-can-trust.md) lists it for the shared state.

## Fleet growth

How a fleet gets something that it lacks:

1. Somebody needs a capability that nobody offers. That is **demand**. Or you want a number of providers at all times. That is **presence**.
2. The **catalogue** says what could be installed. Every node has it. It is only a list: the files are in a **library**, and a **librarian** hands them out.
3. A **stem** is a node that does what its **unit file** says. If the file has the section `[hosts]`, it also installs things. Like a stem cell, it is nothing in particular until something is needed. Each stem decides for itself, by chance, if it will do it now. So it can happen that two do it.
4. It fetches the file, checks the signature and the checksum, and starts it. Then it offers the new capability.

It can install two kinds of things: components, which run in a sandbox, and files for a program that is already on the machine, such as a model. It cannot install a new version of itself. And it installs only what was signed with keys that you trust, unless you turn that off.

[A fleet that grows](../develop/a-fleet-that-grows.md) shows all of it, and [the first example](../examples/first-fleet.md) lets you try it in fifteen minutes.

## Glossary quick-reference

Each word links to the page that explains it.

### Nodes and their state

| Term | What it means |
|---|---|
| <a id="signal"></a>Signal | An event for all nodes, for a group or for one. Nobody keeps it ([signals](../features/signal-mesh.md)) |
| <a id="boundary"></a>Boundary | What a node listens to. It passes every signal on, and acts only on those inside its boundary ([signals](../features/signal-mesh.md)) |
| <a id="control-lane"></a>Control lane | A second connection to each neighbour, for the few messages that must not wait behind others ([signals](../features/signal-mesh.md)) |
| <a id="mailbox"></a>Mailbox | Events that wait until their receiver has taken them, in order ([mailbox](../features/mailbox.md)) |
| <a id="opacity"></a>Opacity | A node says "not me now" when it is full, and others go elsewhere. Such a mark that others follow is also called a *pheromone* ([opacity](../features/opacity.md)) |
| <a id="group"></a>Group | Nodes that belong together because of what they offer ([groups](../features/governed-membership.md)) |
| <a id="consensus"></a>Consensus | A vote: more than half must agree ([who may vote](../features/consensus-electorates.md)) |
| <a id="intent"></a>Intent | What somebody wishes for the fleet, such as "five to ten of these". Each node works towards it by itself ([intents](../features/intents.md)) |
| <a id="governor"></a>Governor | The part of a node that works towards an intent: the size of a group, or settings ([stability](../features/adaptive-stability.md)) |
| <a id="allocated-right"></a>Allocated right | A share of something limited that a node holds and has written to its disk. It does not go away when the node is silent, and so it is never given out twice ([stability](../features/adaptive-stability.md)) |
| <a id="no-control-plane"></a>"No control plane" | *Control decisions live in participating nodes: enabled governors and provisioners act locally, subject to configured consensus and resource-side authority checks. No separate Mycelium control-plane service is required.* So there is control, and no separate service for it |

### Offers and calls

| Term | What it means |
|---|---|
| <a id="capability"></a>Capability | "This node offers `ns/name`" ([capabilities](../features/capability-discovery.md)) |
| <a id="requirement"></a>Requirement | "This node needs `ns/name`" ([demand](../features/demand-provisioning.md)) |
| <a id="demand"></a>Demand | A requirement that nobody can meet ([demand](../features/demand-provisioning.md)) |
| <a id="skill"></a>Skill | A capability with a model or a program behind it ([skills](../features/skills.md)) |
| <a id="mcp-tool"></a>MCP tool | A function that models can find and call ([tools](../features/mcp-tools.md)) |
| <a id="a2a-agent-card"></a>A2A agent card | The page by which agents of other frameworks find what they can call here ([A2A](../features/a2a.md)) |
| <a id="agentfacts"></a>AgentFacts | What a node says of itself in public, signed ([AgentFacts](../features/agentfacts.md)) |
| <a id="domain"></a>Domain | One fleet with its own members and its own rules. Two domains can share services, and stay two ([federation](../features/federation.md)) |
| <a id="award"></a>Award | The offer that was accepted for a piece of work. There is one for each ([contract net](../features/contract-net.md)) |
| <a id="recurring-work"></a>Recurring work | Work that comes back at fixed times, and that one of several nodes does each time ([recurring work](../features/recurring-work.md)) |
| <a id="data-class"></a>Data class, locality | How confidential a request says it is, and whether a model runs inside or outside the fleet. Both are stated by somebody, and not measured ([routing](../features/inference-routing.md)) |

### How far something came

| Term | What it means |
|---|---|
| <a id="receipt"></a>Receipt | What an answer proves: applied here, on the disk here, on the disk of others, done at the destination ([receipts](../features/durability-receipts.md)) |
| <a id="operation-id"></a>`operation_id`, `attempt_id` | The name of a piece of work, which stays the same when you try again, and the name of each try ([receipts](../features/durability-receipts.md)) |
| <a id="delivery-unknown"></a>`DeliveryUnknown` | No answer came in time. It may have happened, or not ([receipts](../features/durability-receipts.md)) |
| <a id="buffered"></a>`Buffered` | Written, but not yet safe on the disk. It survives a crash of the program, and not a power cut ([receipts](../features/durability-receipts.md)) |
| <a id="destination-commit"></a>Destination commit | The destination did it, and remembers the `operation_id`, so a repeat does nothing ([destination commit](../features/destination-commit.md)) |
| <a id="side-effect-contract"></a><a id="effect-class"></a><a id="reconciliation-probe"></a>Side effect, its class, its probe | Something done outside the fleet. Its class says what to do if no answer came: repeat it, make up for it, or neither. Before that, a probe asks the destination whether it happened ([side effects](../features/side-effects.md)) |
| <a id="selective-recovery"></a>Selective recovery | Find all that depends on an action with an unknown outcome, and mend only that ([selective recovery](../features/selective-recovery.md)) |

### A fleet that grows

| Term | What it means |
|---|---|
| <a id="artifact"></a>Artifact | Something that can be installed: a component or a file ([library](../features/artifact-library.md)) |
| <a id="catalogue"></a>Catalogue | The list of what can be installed, which every node has ([catalogue](../features/signed-catalogue.md)) |
| <a id="library"></a>Library, librarian | Where the files are, and the node that hands them out ([library](../features/artifact-library.md)) |
| <a id="stem"></a>Stem | A node that does what its unit file says, and installs things if the file has `[hosts]` ([the stem](../features/stem.md)) |
| <a id="provisioner"></a>Provisioner | The part of a stem that finds what is missing and installs it ([demand](../features/demand-provisioning.md)) |
| <a id="self-election"></a>Self-election | Each node throws dice to decide if it acts now. Nobody is told to ([demand](../features/demand-provisioning.md)) |
| <a id="runtime-kind"></a>Runtime kind | What a machine can run: `wasm-component`, or `blob`, a file for a program that is already there ([demand](../features/demand-provisioning.md)) |
| <a id="unit-file"></a>Unit file | What one part of the fleet offers, needs and may do ([unit files](../reference/unit-file.md)) |
| <a id="lane"></a>Lane | A stage of work that a unit puts something into or takes something from ([unit files](../features/unit-files-and-wire-check.md)) |
| <a id="wire-check"></a>`wire-check` | Checks unit files without a fleet, and says what would not fit together ([wire-check](../features/unit-files-and-wire-check.md)) |
| <a id="wiring-report"></a>Wiring report | What `wire-check` found. It says what would fit, and not what is running ([wire-check](../features/unit-files-and-wire-check.md)) |
| <a id="presence"></a>Presence | At least so many providers, and at most so many, whether somebody asks or not. It is a goal ([presence](../features/presence-bands.md)) |
| <a id="activation"></a>Activation | What to run after a file was installed, and how to see that it works ([activation](../features/declared-activation.md)) |
| <a id="serve"></a>`[[serve]]` | Offers a model for as long as its file is installed ([models](../features/model-serving.md)) |
| <a id="shadow"></a>Shadow, reviewer | A proposed component runs beside the real one, under another name, until a reviewer accepts it ([shadow](../features/shadow-acceptance.md)) |
| <a id="incumbent"></a>Incumbent | The one that does the work while the proposed one is tried ([shadow](../features/shadow-acceptance.md)) |

### Who may do what

| Term | What it means |
|---|---|
| <a id="enforcement-point"></a>Enforcement point | Where it is checked whether something is allowed, before it runs: at the gateway, and at the node that does the work. What does not pass there is not checked ([authorisation](../features/action-authorisation.md)) |
| <a id="evaluator"></a>Evaluator | Decides: permit, deny, or indeterminate ([authorisation](../features/action-authorisation.md)) |
| <a id="action-envelope"></a>Action envelope | What the evaluator sees: who wants to do what, on what, with which arguments ([authorisation](../features/action-authorisation.md)) |
| <a id="indeterminate"></a>`Indeterminate` | It could not be found out whether it is allowed. Then it is not done ([authorisation](../features/action-authorisation.md)) |
| <a id="policy-revision"></a>Policy revision | Which rules decided: their checksum, if they come from a unit file, or the name that your program gave them ([authorisation](../features/action-authorisation.md)) |
| <a id="gateway-caller"></a>Gateway caller | The client behind a call that came in through a gateway. The provider judges this client, and not the gateway. In the code also *caller context* and, as it is sent, *caller envelope* ([who is calling](../features/gateway-caller-identity.md)) |
| <a id="mandate"></a>Mandate, term, epoch | A right to do certain things for a time. The term says which appointment it is. The epoch is its number: once a higher one is known, a lower one counts for nothing ([mandates](../features/mandates.md)) |
| <a id="continuation"></a>Continuation | What happens to long work when its right ends: check again and stop, or finish within a limit ([mandates](../features/mandates.md)) |
| <a id="strict-eligibility"></a>Strict eligibility | Who may hold an office again, by how long and how often they held it. If that is not known, they may not ([mandates](../features/mandates.md)) |
| <a id="grant"></a>Grant | A yes for one call. Without an answer, the call does not happen ([grants](../features/grants.md)) |
| <a id="history-scope"></a>History scope | Whose past counts when a rule says "at most three times": what this gateway saw, or the whole fleet ([limits over time](../features/fleet-history-limits.md)) |
| <a id="exposure-policy"></a>Exposure policy | Holds new work back while too much before it has no known outcome ([exposure policy](../features/exposure-policy.md)) |
| <a id="egress-allow-list"></a>Egress allow-list | The hosts that a node may call ([allow-list](../features/egress-allow-list.md)) |
| <a id="credential-binding"></a>Credential binding | A secret that the node puts into a request on its way out, and only to the right host. Who sends the request never sees it ([secrets](../features/credentials-at-egress.md)) |

### What can be shown afterwards

| Term | What it means |
|---|---|
| <a id="evidence-journal"></a>Evidence journal | What an enforcement point decided, and what came of it, on the disk of that node ([journal](../features/evidence-journal.md)) |
| <a id="causal-records"></a><a id="correlation"></a><a id="parent"></a><a id="closure"></a>Causal records: correlation, parent, closure | The name of a run, and the record that came before this one. Together they show all that belongs to a run. The closure is all that led to one record ([causal records](../features/causal-records.md)) |
| <a id="decision-trace"></a>Decision trace | Why a node did something: what it looked at, and which rule decided ([decision trace](../features/rule-catalogue-and-decision-trace.md)) |
| <a id="rule-catalogue"></a>Rule catalogue | All the decisions that the library makes by itself, each with a name ([rules](../reference/rule-catalogue.md)) |
| <a id="bundle"></a>Bundle | A recorded run that can be played again ([replay](../features/replay.md)) |
| <a id="seam"></a>Seam | A place where the recorder sits: between the program and the clock, chance, the disk or the network ([replay](../features/replay.md)) |
| <a id="assessment"></a>Claim, observation, assessment | Somebody says something, reports what they saw, or judges. Only a judgement by another counts as evidence ([knowledge](../features/knowledge-layer.md)) |
| <a id="context-selection"></a>Context selection | Choosing what an agent gets to know for a task, with who said it and what speaks against it ([context](../features/context-selection.md)) |
| <a id="span-export"></a>Span export | Sends the outline of each record to an OpenTelemetry collector. It is for looking, and is no evidence ([spans](../features/span-export.md)) |
| <a id="guarantee-report"></a>Guarantee report | What this node enforces, and why not the rest ([report](../features/guarantee-report.md)) |

### The program and its tools

| Term | What it means |
|---|---|
| <a id="published-node"></a>Published node | The finished programs and the container that come with each release ([published node](../features/published-node.md)) |
| <a id="init"></a>`init` | Makes a new project from a template ([init](../features/init.md)) |
| <a id="declaration-watch"></a>`declare` | Sends your unit files to a gateway, and again when they change ([declare](../features/declare.md)) |
| <a id="doctor"></a><a id="effective-configuration"></a>`doctor`, effective configuration | Says if a node would start with this file, which settings hold, and where each comes from ([doctor](../features/doctor.md)) |
| <a id="test-faults"></a>`test --faults` | Lets things go wrong in a small fleet made from your files: a key is taken back, a node stops, the network breaks ([fault tests](../features/test-faults.md)) |
| <a id="agent-guide"></a>Agent guide | A guide for a coding agent, printed by the program. It is not a [skill](#skill) in the sense above ([agent guide](../features/agent-guide.md)) |
| <a id="adapter-contract"></a>Adapter contract | What each language and framework can do with a fleet, and what not ([adapters](../reference/adapter-contract.md)) |

### Words with several meanings

| Term | What it means |
|---|---|
| <a id="admission"></a>Admission | Letting a node into the fleet · acting on a signal · letting a call through to the work · taking an item into a queue that is not full |
| <a id="catalogue-meanings"></a>Catalogue | What can be installed · the services that a partner may see · all rules of the library · all its guarantees |
| <a id="claim"></a>Claim | A statement of somebody · taking a piece of work · the right to read a log for a group · the right to write into a session · a role that a node says it has |
| <a id="journal"></a>Journal | A file on the disk of one node that is only added to: for evidence, for allocated rights, or for the handing over of an office. The decision trace is not one: when it is full, it drops something |
| <a id="profile-meanings"></a>Profile | What a node must protect, or else not start (`secure-single-domain`, `secure-multi-domain`) · whether the fleet is a domain for others (`domain_profile`) · how strictly governors act (`Legacy`, `Observe`, `EnforceLocal`, `EnforceAllocated`) · how a vote is held. None brings another with it, but `secure-multi-domain` asks for `domain_profile` |
| <a id="scope"></a>Scope | Whom a signal goes to · what a token may do · what a mandate covers · whose past is counted |
