## [2026-12-25] ingest | a split-detector test raced anti-entropy

`a_relayed_commit_names_its_signer_where_verified_and_a_copier_elsewhere` failed once in CI on #1142 (docs only): the
third node's evidence named `AntiEntropy`, not the relay's signed copy. The detector was right; a pull from a
peer that held the record delivered it before the gossiped frame. `a_signed_gossip_record_above_a_live_record_names_its_copier`
and `an_unsigned_record_frame_counts_with_its_claimed_sender` had the same race. All three now offer a fresh slot when a pull wins. Page: `testing/testing.md` § *A record's first copy may come by
anti-entropy*.
