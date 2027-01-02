## [2026-12-27] ingest | 3.0: a node that nobody forwards to asks for a route

#922. No forwarder can promise that somebody forwards to a seed; the seed can tell, and asks.

- **Neither silence nor age is the sign.** An idle fleet is silent. "A pull brought an entry older than a tick" hardly ever holds,
  since a pull comes every tick: the seed asked after 52 s. What holds is an entry written in this silence.
- **Name the entries before settling a rule.** Asking on two such ticks hid a cause: a node that has just started pulls what the others
  wrote as they started. It asked all the same in one run of eight. Three to seven members forwarded to it when it did: what it
  had missed was written before their links stood. So a node that joins is not silent for its first three ticks.
- **Model the clocks both ways.** A condition on an entry's age, harmless with clocks that are right or behind, never held with one
  that is ahead. A condition on the silence's beginning is only delayed.
- **A request that is stopped when all is well swings**, because it is the reason all is well. It ends by itself and is made for longer.
- A test helper that reads without a limit turns a fault into a hang: a planted fault held a build slot for 75 minutes.

Pages: `architecture/runtime-invariants.md`, `docs/features/signal-mesh.md`, `docs/operations/{what-is-proven,metrics,observability}.md`,
`docs/guide/deprecations.md` §292.

## [2027-01-01] ingest | 3.0: without SWIM it is the late joiner that asks

The de-pin runs under SWIM alone, and so does the shuffle. Without them a seed stays in every set, and a node that joins when every set is full stays in none,
for good. It was read in `reconcile_active_targets` and then measured: none of ten joiners heard a fleet signal in 60 s, though they forwarded to each other.

- The sign there is a tick without a `Ping`, not a silent pull: whoever forwards Pings, and a peer not heard for three ticks is dropped, after which there
  would be nobody left to ask.
- At its first tick a node knows nobody. Asking the configured peers then took the seed's three places as the fleet started, and a late joiner was refused
  there; found because the time at the default tick was measured and did not fit the reckoning.
- No greeting beside the request: it would pass for the Ping of a member that forwards.
