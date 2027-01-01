---
source: examples/<name>.rs
scene: docs/examples/scenes/<slug>.scene.jsonl
chapter: 4
themes: [develop, operate]
capabilities: [<id>]
patterns: [P21]
ci: "✓"
---

# <A plain verb phrase: what the reader will see done>

<!-- scripts/check-example-pages.py holds these sections, in this order, and no other. docs/examples/redistribution-cn.md
is the page to copy. The front matter: `source` is the program, `members` (optional) are more programs this page
carries, `chapter` is 1 to 10, `themes` are the hubs, `capabilities` are the rows of docs/examples/capabilities.toml that
name this program, `patterns` are the scene's (docs/examples/patterns.md; docs/templates/scene.py helps to write one),
and `ci` is the cell of the example's row in examples/README.md. Write for somebody who has not read any other page:
short sentences, no history, no plan or issue numbers. -->

## In brief

<!-- Three to five sentences: one scene in Riverside, and what goes wrong without this. -->

In this example you will:

- <three to five points>

<!-- The player, then the figure. `node scripts/scene-to-mermaid.mjs --write` writes the figure from the scene. -->

<div class="flow-player" id="<slug>-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/<slug>.scene.jsonl"
     data-flow-label="<what the diagram shows>">
<p>On the documentation site an animated diagram plays here. The figure below shows the same steps.</p>
</div>

## Run it

<!-- What you need, one command, and "**You should see**" with the real output: take it from the CI job's log, and write before the
fence `<!-- output: <case> -->`, with the case as the log prints it after @@case@@. CI compares the block with its own run;
`…` stands for what varies. -->

## What this run shows, and what it does not

<!-- Four paragraphs that begin in bold: **What it asserts.** (what would stop the run) **What is a stand-in.**
**What was in force.** **What it does not exercise.** The last is a list, and each item begins "**Limitation:**" and
links its row in ../operations/what-is-proven.md or the feature page that states it. -->

## Walkthrough

<!-- One heading for each step of the scene, with the step's numeral, then the link that shows it, one or two
sentences, and the code. Write the snippet line and an empty fence; `python3 scripts/sync-snippets.py --write` fills it.

### ① <The step>

<a class="flow-step" id="step-1" href="#<slug>-flow" data-flow-step="1">▶ Show this step</a>

-->

## What to try next

<!-- Two or three changes, and what happens then. Try each one first. -->

## Where this matters

<!-- One line for each hub in `themes`, with a link; the guide and feature page; the next example. -->

## Tested by

<!-- The CI job that runs it. -->
