## [2027-01-01] ingest | the SDKs ask which API a node speaks

- `GET /health` names the generation of the HTTP API (`api`, `API_GENERATION` in `src/agent/http/node.rs`) and not the version: anyone who reaches the port reads it.
  A new major version needs a new one, in the node and in both SDKs (`_version.py`, `version.ts`); a test holds the node's to the crate's major.
- **Silence is no mismatch.** A proxy may hide `/health`. Only an answer that is a node's refuses.
- The stubs of the SDKs' tests count what they are asked, so the look is off there (`conftest.py`, `tests/setup.ts`), and on in the live suites.
- `mycelium-py/tests/test_sdk_names.py` compares the two packages' names and verbs; a difference is written down there with its reason.
- Found by the live run: a route of a `compliance` build is a 404 on the default binary. The companions' node has both.
