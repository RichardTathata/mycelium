"""The Python on docs/develop/sdks-and-frameworks.md, run against a node. `scripts/sync-snippets.py` copies the regions."""

import asyncio
import os

import pytest

from mycelium import MyceliumAgent

pytestmark = pytest.mark.skipif(
    not os.getenv("MYCELIUM_TEST_HOST"),
    reason="MYCELIUM_TEST_HOST not set — the live gateway suite needs a running node",
)
HOST = os.getenv("MYCELIUM_TEST_HOST", "127.0.0.1")
PORT = int(os.getenv("MYCELIUM_TEST_PORT", "8100"))


def test_state_is_shared_through_the_node() -> None:
    agent = MyceliumAgent(HOST, PORT)
    # ANCHOR: state
    receipt = agent.set("pages/north/shelves", b"12")
    assert receipt.local_durability is not None      # whether it is on the node's disk, or only in memory
    assert agent.get("pages/north/shelves") == b"12"
    assert "pages/north/shelves" in agent.scan_prefix("pages/")
    agent.delete("pages/north/shelves")
    # ANCHOR_END: state


@pytest.mark.asyncio
async def test_a_service_is_offered_and_called() -> None:
    agent = MyceliumAgent(HOST, PORT)

    # ANCHOR: serve
    async def weigh() -> None:
        async for request in agent.rpc_serve("pages.weigh"):
            crates = int(request.payload)
            agent.rpc_respond(request, f"{crates * 12} kg".encode())
    # ANCHOR_END: serve

    worker = asyncio.create_task(weigh())
    try:
        await asyncio.sleep(0.5)  # the stream registers when it connects
        # ANCHOR: offer-and-call
        with agent.advertise_capability("pages", "weigh", lease_secs=30) as offer:
            offer.heartbeat()                          # again every 10 seconds, or the offer ends
            provider = agent.resolve_capability("pages", "weigh")[0]["node_id"]
            answer = await asyncio.to_thread(agent.rpc_call, provider, "pages.weigh", b"6", timeout_secs=5)
            assert answer == b"72 kg"
        # ANCHOR_END: offer-and-call
    finally:
        worker.cancel()
