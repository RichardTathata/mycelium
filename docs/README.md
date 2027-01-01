# Map of the documentation

[The website's front page](index.md) asks what you want to do. This map lists what there is.

## By who you are

| You | Begin with | Then |
|---|---|---|
| wonder whether it fits | [questions others had](guide/faq.md), [the deck for buyers](publications/customer-pitch.html) | [what it can do](capabilities.md), [what is proven](operations/what-is-proven.md), [a bounded pilot](operations/customer-pilot.md) |
| build with it | [the Developer pages](develop/README.md), [the first hour](develop/first-hour.md) | [installation](guide/installation.md), [the contract for integrators](guide/building-on-mycelium.md) |
| run it | [the Operations pages](operate/README.md) | [before you go live](operate/before-go-live.md), [diagnosing](operate/diagnosing.md) |
| protect it | [the Security pages](secure/README.md) | [the threat model](threat-model.md) |
| have to show what happened | [the Audit pages](audit/README.md) | [what is proven](operations/what-is-proven.md) |
| study it | [the research guide](publications/research-guide.md) | [the papers](publications/README.md) |

Mycelium is a library. What its users see is your application, and the instructions for that belong there.

## By what you look for

| | What is in it |
|---|---|
| [Examples](../examples/README.md) | every example, by what it shows. [The journey](journey/README.md) puts some of them in an order; [how to read the diagrams](examples/reading-the-diagrams.md) |
| [Features](features/README.md) | a short page for each feature: what it is, when to use it, how to turn it on, what it does not do |
| [Every capability](reference/capabilities.md) | one line for each thing the library can do, and where you see it |
| [Words](guide/00-concepts.md) | what we mean by each word |
| [Every setting](reference/configuration.md), [unit files](reference/unit-file.md) | what a node reads |
| [Every promise](reference/guarantee-catalogue.md), [every rule](reference/rule-catalogue.md) | what a node says it enforces, and by which rules it decides by itself |
| [Output as JSON](reference/cli-json.md), [signatures](reference/signatures.md), [object identifiers](reference/oid-arcs.md), [the skill runner](reference/skillrunner.html) | for programs that read what Mycelium writes |
| [Releases](releases.md), [what goes away](guide/deprecations.md) | what changed |

## Why it is as it is

| | |
|---|---|
| [Philosophy](philosophy.md) | what Mycelium is for, and why nobody is in charge |
| [Sovereignty](sovereignty.md) | the same thought for an organisation and the platforms it uses |
| [Design records](design/) | single decisions, each with its reasons and its date |
| `docs/plans/` | what we mean to do. A plan shows nothing about what there is |
| [How we examine ourselves](analysis/README.md) | our own reviews of the project |
| [The look of these pages](brand/README.md) | colours, type, diagrams |

## For those who work on Mycelium

Begin with [the wiki](wiki/wiki.md): the structure, the rules for the code, and how we test. If a page and the code differ, the code is right. Coding agents also read
[`AGENTS.md`](../AGENTS.md) or [`CLAUDE.md`](../CLAUDE.md), and [the roadmap](../ROADMAP.md) says where it goes.
