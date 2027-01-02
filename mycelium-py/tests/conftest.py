"""The stubs of these tests stand in for one route each and count what they are asked, so a handle here does not first ask
which API the node speaks. `test_api_generation.py` and the live suites do (`api_look`)."""

import pytest

from mycelium._pool import LOOKS


@pytest.fixture(autouse=True)
def _no_look(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch) -> None:
    LOOKS.forget()
    monkeypatch.setattr(LOOKS, "off", "api_look" not in request.fixturenames and request.node.path.parent.name != "live")


@pytest.fixture
def api_look() -> None:
    """The handles of this test ask the node which API it speaks, as they do outside the tests."""
