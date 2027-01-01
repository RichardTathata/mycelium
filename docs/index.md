<div class="brand-hero" markdown>

<p class="brand-hero__label">Embedded Rust library · no coordinator · no daemon</p>

# A fleet that grows the capabilities it lacks, under rules it can show it kept.

<p class="brand-hero__sub">Mycelium is an embedded library for agent fleets with no coordinator. Generic nodes install signed capabilities when demand goes unmet and re-heal what they declared when a provider dies. Where you configure an enforcement point, it checks authority before work runs and records what it decided; a recorded run replays.</p>

<svg class="brand-thread brand-thread--wide" viewBox="0 0 1000 110" preserveAspectRatio="xMinYMid meet" aria-hidden="true" focusable="false"><path class="brand-thread__main" pathLength="1" d="M0 74C110 74 190 44 310 52S520 92 640 66S850 34 900 40"/><path pathLength="1" style="animation-delay:.72s" d="M300 51C334 31 374 18 430 14"/><path pathLength="1" style="animation-delay:1.2s" d="M556 80C596 96 640 104 700 106"/><path pathLength="1" style="animation-delay:1.6s" d="M770 46C798 34 816 20 834 6"/><path class="brand-thread__tip" pathLength="1" style="animation-delay:2s" d="M900 40C925 43 950 46 972 49"/></svg>
<svg class="brand-thread brand-thread--narrow" viewBox="0 0 400 110" preserveAspectRatio="xMinYMid meet" aria-hidden="true" focusable="false"><path class="brand-thread__main" pathLength="1" d="M0 74C60 74 110 44 170 52S270 88 320 62"/><path pathLength="1" style="animation-delay:.9s" d="M166 51C186 36 206 26 236 22"/><path class="brand-thread__tip" pathLength="1" style="animation-delay:2s" d="M320 62C334 55 350 50 368 47"/></svg>

</div>

<div class="brand-cards" markdown>

**[Start here](start-here.md)** Watch a fleet grow what it lacks, then run one yourself.

**[The journey](journey/README.md)** Ten short chapters, from shared state to proof, each built on examples.

**[Examples](../examples/README.md)** Every example, by what it shows.

</div>

## By what you want to do

| You want to | Start with |
|---|---|
| Build on the library | [Developer](develop/README.md) |
| Run, watch and repair a fleet | [Operations](operate/README.md) |
| Decide who is in and who may act | [Security](secure/README.md) |
| Show, prove and replay what happened | [Audit](audit/README.md) |
| Check what has been shown, and what has not | [What is proven](operations/what-is-proven.md) |
| Look something up | [Reference](features/README.md) |

Mycelium is a library, not a platform. There is no daemon to run and no control plane: the nodes of your own
application find each other and do the rest. [Why it is built this way](philosophy.md).
