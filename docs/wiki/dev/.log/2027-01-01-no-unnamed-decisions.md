## [2027-01-01] ingest | a grant decision always names what its decider saw

- `shown_refusal` takes no configuration any more: an issue or refusal without the block is refused before a key is used. The switch was a rollout's, and a
  3.0 fleet has no decider from before it.
- The setting stays known as a removed one (`GossipConfig::REMOVED_SETTINGS`): `true` refuses the start, `false` is what every node does.
- Both SDKs build the block from the pending request and have no other form.
