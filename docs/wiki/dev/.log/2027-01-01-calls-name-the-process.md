## [2027-01-01] ingest | A call in more than one copy names the process it is for

- A relay can hold a copy of a call for as long as it is paused, so no rule at a relay keeps the copy from the callee's next process. #1187's rule
  (a relayed frame does not wait for a dial) left about one relayed call in ten around a restart run twice when the callee was outside the
  caller's forwarding set. Its gates had the callee inside the set only: **a gate for relayed calls needs the callee inside and outside it.**
- The review turned each name against the rule once: a promise held for the next process, a made-up `unknown_signer` that draws the envelope
  again, an unsigned record, an answer nobody asked for, and a refusal of a signal nobody waits for after a clock set back.
- Pages: `architecture/runtime-invariants.md` (the rules), `owner-signed-records.md` (`sys/process/{node}`).
