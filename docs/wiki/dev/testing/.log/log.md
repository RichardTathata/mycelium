# dev/testing/.log — ingest history for the testing area

The testing area keeps its own log beside `dev/.log/`, because it is large and its entries (flakes, gates,
harness changes) are read together. One dated file per ingest: `YYYY-MM-DD-<slug>.md`, containing
`## [YYYY-MM-DD] ingest | <topic>` plus a few lines on what changed and which pages were touched. Never append
to an existing file. An ingest about testing goes here; anything else under `dev/` goes to `dev/.log/`.
