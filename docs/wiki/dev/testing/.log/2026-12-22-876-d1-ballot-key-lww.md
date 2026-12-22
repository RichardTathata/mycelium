## [2026-12-22] ingest | a test premise on the LWW ballot key is a flake (#876)

- **The flake**: `d1_a_renewal_never_adopts_a_lower_value_over_its_own` wrote `consensus/ballot/leader/d1 = b′` and
  waited for P to read it once. A late vote from the first election (a voter writes the key after its acceptor fsync)
  could lower it to b1 afterwards, so P's renewal drew b1+1 < b′ and the next renewal correctly adopted the fabricated
  foreign acceptance W at b′. The cause is inferred from the code; the failure message was not kept.
- **The fix, test-only**: P's own acceptor promises b′ to X (`prepare_slot`), so P's prepares at or below b′ are refused
  locally and its draw goes above b′. The test now lowers the key on purpose after its wait (X writes b1), so it always
  runs the failing interleaving. b′ is taken from P's own decided ballot, not C's gossiped one. The second partition is
  installed before the first is healed. Every wait and assert prints the acceptor timeline. The wait for b′ is not
  asserted: a real late vote can lower the key before anyone reads b′, which is the race itself. X writes b1 only
  once it has read b′, so its stamp follows C's.
- **Sibling f2** publishes no ballot key (C's claim at b′ carries its premise) and asserts `Ok(Observed)` positively,
  so a timeout no longer passes it.
- **Crate docs**: `src/lib.rs`'s namespace table and `src/consensus.rs`'s design notes called the key monotonic; they
  now say last-writer-wins, a liveness aid, with the decided floor and each acceptor's promise as what keeps a draw up.
- **Not changed**: the voter's unconditional ballot-key write. The key is a liveness aid; a higher-only check would
  narrow the window, not close it.

Page: [testing](../testing.md) § "The ballot key is an LWW liveness aid, not a max-register".
