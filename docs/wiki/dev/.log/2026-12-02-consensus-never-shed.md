## [2026-12-02] ingest | Consensus messages are never shed (option C, stacked on #873)

The maintainer's option C, agreed in advance for the case #873's counters then showed (a shed consensus message
stalls a ballot): the four `consensus.*` kinds are exempt from the load-adaptive shed, through one predicate,
`mycelium_core::signal::never_shed`, consulted at both shed sites — the receiver's admission (`connection.rs`) and
`ops::deliver_locally` (every `emit_signal*`). Exact kinds, not a prefix. Reason, recorded on the pages: an electorate
is fixed, so a shed moves no work and costs the proposer a ballot; an overloaded acceptor steps out with
`abstain_when_opaque`. Full queues still drop, counted by #873's doors. Option B (phase-2 votes Individual to the
proposer) is a separate, wire-visible decision, not taken here.

Pages: `dev/architecture/runtime-invariants.md` (the shed exemption and the grep that finds the shed sites). Outside
the wiki: `features/signal-mesh.md`, `features/consensus-electorates.md`, `guide/deprecations.md` §183 (provisional),
the engineering-review plan's flake note, `CHANGELOG.md`.
