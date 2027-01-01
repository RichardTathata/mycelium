"""The stubs of these tests stand in for a few routes and record what they are asked, so a saver here does not first ask which API the
node speaks. `test_node_generation.py` and the live suite do."""

import pytest

from langgraph_checkpoint_mycelium._node import LOOKS


@pytest.fixture(autouse=True)
def _no_look(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch) -> None:
    LOOKS.forget()
    monkeypatch.setattr(LOOKS, "off", request.node.path.name not in ("test_node_generation.py", "test_checkpointer.py"))
