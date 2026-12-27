## [2026-12-26] ingest | the caller envelope is one signature, and a first call is sent again

- `call/envelope` replaces the two signatures of `src/agent/gateway_caller.rs`; the payload is the former second one without its
  prefix, and with the kind of call, the claimed resource and a digest of the mandates, the client's signature and the exchanged token at its end. The token's own signature is gone. `sys/caller-context-id/` is gone: with one form there is nothing for a
  marker to say, and a marker any member can delete had decided whether the weaker form was taken.
- The signer's keys are read once, in the node's one `sig::KeyCache`; which of them count is asked at each use.
- The envelope's bytes are in `tests/fixtures/wire/13.txt` with the rest of what version 13 carries.
- #753 after the certificate record became the first frame of each connection: a call that comes straight is served. A call to a
  provider that joined through a third node was refused in about half the rounds, with no artificial delay. A test that held the
  provider's judging back showed it first, and hid how common it was.
- Three drafts of that test were wrong: holding the judging from before `start()` stops the start itself; pausing a dial leaves a
  writer that takes the frame and never sends it, so nothing is relayed; and a hold longer than the reader's 200 ms wait tests the hold.
- The kind is not in the envelope: the provider puts in the kind the call came under, so there is no second copy to compare.
- Left open: a bare frame proves nothing about its sender. That needs a signature on the mesh message.
- Pages: [security](../security.md), [owner-signed records](../owner-signed-records.md), [testing](../testing/testing.md).
