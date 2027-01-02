## [2027-01-02] ingest | under `[tls]` a call counts only where its sender is shown

- A request that names nobody's signature counts on a connection whose certificate names its sender, with a key trusted at that moment (`Signal::straight`);
  else it needs the sender's envelope (`gateway_caller::verify_at`, `OwnCall`). Found by a probe: a member's call in another's name ran as that other's.
- **The unsigned form carries the time and the id of the signed one**, and a provider admits them once. Found by review: an answer is not signed, so a relay that carries it
  can put a refusal in its place, and the signed copy that this draws ran the call a second time.
- One frame is one arrival: every receiver of a kind reads it. The window refuses another copy, not another reader (two serving streams of one kind).
- Bytes that a node only passes on (`mesh().emit`, a hosted component's) are not its own call, on that node either.
- Numbers of calls come from a secret of the process (`sim_seam::rng_u64_from`), no longer from `fastrand`.
- A bulk ticket is a call: refused with its reason, and sent again by the same loop (`send_until_known`, `Way`), the payload held under each copy's number.
- **Open:** an answer is not signed.
- **For tests:** a scene that cuts a link loses the first call now and then (`dial_failed`), signed or not: let a call go round first. `mesh().emit` to all is shed at random where
  a queue is not empty: emit until it is counted.
