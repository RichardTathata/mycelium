## [2027-01-02] ingest | a call to a node that missed the caller's certificate brings it

- Cause of a red in CI that passed for a flake: one callee never got the caller's record, though both relays held it and were connected to it. Records are passed on once.
- From the second copy on the envelope has the record (`nr`), outside the signature, which it does not need: it proves itself. Time and id stay, so it is the same call.
- **For tests:** a scene that starts nodes and calls by relays at once meets this; do not take `unknown_signer` in it for a flake.
