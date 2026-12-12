## [2026-12-12] ingest | the co-op card feed: a fleet reports the card its agent runs (Novus-i2/lens#425, #511)

A fleet has no fixed address per agent, so a governance tool cannot fetch an agent's card. New co-op demo
`card_feed` (module `coop::card_feed`): each running copy of the procurement agent reports one `agent_card`
record, and the fleet signs the batch with its own key, in the shape of NovusLens's Agent Evidence contract 1.6.
Both card formats NovusLens reads are built (A2A with the `urn:novuslens:agent-card:v1` extension; NovusLens's
extended AgentFacts document — Mycelium's own `mycelium-agentfacts` describes a node, not an agent's calls, so the
reporter writes those fields itself).

- The canonical form must match the receiver byte for byte: sorted keys, compact, every character outside printable
  ASCII as a lowercase `\u` escape (UTF-16 beyond the basic plane), integers only. Pinned by the module's doctests
  against digests NovusLens computes; CI runs the crate's doctests (`cargo test -p mycelium-coop-examples --doc`),
  not its unit tests, which is why the pins are doctests.
- Public API only; no substrate change.
- Pages touched: `dev/examples.md` (the suite's list and counts), `examples/coop/README.md`, `examples/README.md`.
