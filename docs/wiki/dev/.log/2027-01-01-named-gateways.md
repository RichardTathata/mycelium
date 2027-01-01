## [2027-01-01] ingest | only a named gateway speaks for a client

- `GossipConfig::gateways` lists the nodes from which a provider takes a client's name; one check in `gateway_caller::verify_at`, after the token's rule
  and before the envelope's id is kept. A node's own calls and its own gateway's clients need no entry; no node, a gateway included, speaks for another.
- `node:{other}` is refused at every provider, before the question whether a list is given (found by review: a provider with neither list nor
  enforcement believed it).
- Refused (`not_a_named_gateway`) with the list, or with provider enforcement on. Otherwise taken, counted by node and logged once for each.
- `None` and an empty list are two things: the production profiles ask that the question was answered (`prov.gateways_named`), not that a gateway exists.
- The list without `[tls]` is refused at load: no sender is known there, and a list would say otherwise.
- **Open:** a gateway that is itself taken over. The list is the configuration's; a signed role `gateway` is the next step.
