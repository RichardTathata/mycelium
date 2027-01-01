"""The SDK asks each address once which API the node there speaks, and remembers it. The stubs of these tests come and go, and a later one may
be given an earlier one's port: nothing is remembered from one test to the next."""

import pytest
from mycelium._pool import LOOKS


@pytest.fixture(autouse=True)
def _nothing_remembered() -> None:
    LOOKS.forget()
