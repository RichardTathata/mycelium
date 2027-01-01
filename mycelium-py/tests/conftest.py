"""The stubs of these tests stand in for one route each and count what they are asked, so a handle here does not first ask
which API the node speaks. `test_api_generation.py` and the live suites take that out again (`api_look`)."""

import pytest

from mycelium._pool import ClientPool


@pytest.fixture(autouse=True)
def _no_look(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch) -> None:
    if "api_look" in request.fixturenames or request.node.path.parent.name == "live":
        return
    init = ClientPool.__init__

    def looked(self: ClientPool, *args: object, **kwargs: object) -> None:
        init(self, *args, **kwargs)  # type: ignore[arg-type]
        self._looked = True

    monkeypatch.setattr(ClientPool, "__init__", looked)


@pytest.fixture
def api_look() -> None:
    """The handles of this test ask the node which API it speaks, as they do outside the tests."""
