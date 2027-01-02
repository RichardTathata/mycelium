## [2027-01-02] ingest | every node records the group it accepted in

- The switch of critique plan CR30 is removed: every acceptance is written with its group (record tag `0x05`) and every carry asks
  for it. One node set differently opened the gap for a whole migration, silently, and the switch had no other use.
- The case of an unknown group stays, because a record can be rewritten and because a slot can be accepted outside the lineage.
  The engine's tests reach it by reading the older record shape back (`forget_where_it_accepted`), not by a setting.
- In the model recording is the default, and "nobody" and "all but one" are planted faults. No pinned count moved.
- Cost: no extra record, sync, message or round; 2 bytes a record outside electorates, 3 and the group's name on one.
