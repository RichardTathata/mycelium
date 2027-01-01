## [2027-01-01] ingest | an external effect needs its history

- **A memory that is begun by itself is no memory**: both `Reconciler::open` and `SqliteDestination::open` made an empty one where none was, so a lost file had every effect of
  the past carried out again, with or without an upgrade. An open never makes one now; that there is none is said apart, once.
- The first record of a ledger says where its history begins; in a database a table of one row does.
- An import reads the 2.x ledger whole or writes nothing. What was in flight becomes `unknown`, and is listed.
- The fixtures are what the released 2.46.0 wrote, not what this tree thinks it did.
- What 3.0 cannot know is on the operator's list in `deprecations.md` §305: the queue, the commitments, the schedule's slot, the application's own keys.
- Pages: [side effects](../../../features/side-effects.md), [destination commit](../../../features/destination-commit.md).
