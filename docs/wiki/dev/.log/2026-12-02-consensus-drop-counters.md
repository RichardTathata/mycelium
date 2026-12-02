## [2026-12-02] ingest | Consensus drop counters; the carrier flake is a shed consensus message

The maintainer's decision: an uncounted Layer III drop is a defect. Every door at which a node loses a signal is now
counted (`SignalDrops`, `mycelium-core/src/signal.rs`): `shed_inbound` (the receiver's load-shed in `connection.rs`),
`shed_local` (`ops::deliver_locally`), `forward_full` (`connection::relay_signal`), `handler_full`, `outbound_unqueued`
(`emit_signal*`); a per-door tally for the four `consensus.*` kinds (`/stats` `consensus_signal_drops`), and the
engine's own refusals (`consensus_messages_refused`: `unverified`, `abstained`). Detection only.

**The durable findings.** (1) The receiver's shed runs *after* the seen-set mark, so a shed signal's relayed copies are
duplicates: an epidemic relay never rescues a shed message. (2) A phase-2 vote is emitted on its proposal's scope
(Group), not to the proposer, so it is sheddable at the proposer; a phase-1 promise is Individual and is not. (3) A
consensus message lost at any door is not re-sent inside its ballot; the only recovery is the proposer's next ballot,
after its phase timeout.

**The carrier flake** (`a_carrier_with_the_switch_off_carries_as_before…` and its five siblings; CI 2026-11-29):
reproduced once in 720 test runs, three processes beside `make check`, with the counters in its failure message —
ballot 2 `Timeout { votes_last_ballot: 1 }` after 30.2 s, N2 promised ballot 2 and accepted nothing, and the only loss
on any node was N2's `consensus.propose` `shed_inbound = 1`: ballot 2's proposal, shed by its receiver — **inferred**
from N2's state and that counter (which counted over the whole test; the helper now prints each step's losses since
the step began). In 450 further test runs (75 process runs × 6 tests), all passing, 79 shed at least one consensus
message (60 vote entries, 19 commit, 9 proposal), each harmless where it fell: a vote at a non-proposer (every Group member receives every vote), the
unbound legacy vote beside the counted one, a commit whose record gossip carries, a proposal in a step that retries.
The CI failure
(`votes_last_ballot: 0`, N2 holding the acceptance) fits the vote shed at the proposer. The tests allow one ballot by
design, so a single shed fails them. Whether consensus messages may be shed (their own lane, or exemption from the
shed as boundary transitions already are, or votes addressed to the proposer) is the maintainer's decision, not
built.

Pages: `dev/architecture/runtime-invariants.md` (§ resource bounds, "Every signal loss is counted, by door"). Outside
the wiki: feature page `signal-mesh.md`; `operations/metrics.md`; the engineering-review plan's flake note;
`CHANGELOG.md`.
