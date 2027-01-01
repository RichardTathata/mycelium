## [2027-01-01] ingest | the LangGraph and Strands stores refuse a node of another generation

- The Strands store has the Python SDK under it and passes its refusal on. The LangGraph saver depends on httpx alone, so it holds the same rule in
  `_node.py`: a change of the SDK's (`_pool.py`, `_version.py`) is one there too.
- What matters in both: a refusal is an error of its own. Read as *nothing there*, it would start a thread or a session over.
