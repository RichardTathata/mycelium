"""Food matching in Python: a bakery and a pantry, each with a node next to it.

    examples/sdk_quickstart/with_two_nodes.sh python3 examples/sdk_quickstart/quickstart.py

Both parts are in this one program, so that it can check what each of them sees. In a real fleet they are two
programs on two machines. The run stops with an error unless every `assert` holds.
"""

import asyncio
import os

import httpx
from mycelium import MyceliumAgent


def connect(variable: str, token: str) -> MyceliumAgent:
    host, port = os.environ[variable].rsplit(":", 1)
    return MyceliumAgent(host, int(port), token=token)


async def until(what: str, check) -> None:
    for _ in range(100):
        if await asyncio.to_thread(check):
            return
        await asyncio.sleep(0.2)
    raise AssertionError(f"not within 20 s: {what}")


# ANCHOR: ask
async def ask(caller: MyceliumAgent, provider: str, question: bytes) -> bytes:
    """Ask again when nothing was sent, or when no answer comes: this question may be asked twice."""
    for _ in range(10):
        try:
            return await asyncio.to_thread(caller.rpc_call, provider, "match.bread", question, timeout_secs=3)
        except TimeoutError:
            pass
        except httpx.HTTPStatusError as refused:
            if refused.response.status_code not in (412, 503):  # nothing was sent
                raise
            await asyncio.sleep(0.5)
    raise AssertionError("no answer after ten questions")
# ANCHOR_END: ask


async def main() -> None:
    # ANCHOR: connect
    bakery = connect("BAKERY", "bakery-token")
    pantry = connect("PANTRY", "pantry-token")
    bakery_node, pantry_node = bakery.health()["node_id"], pantry.health()["node_id"]
    # ANCHOR_END: connect
    print("1. each program has reached the node next to it")

    # ANCHOR: state
    pantry.set("match/pantry/needs", b"bread")
    await until("the bakery reads the need", lambda: bakery.get("match/pantry/needs") == b"bread")
    # ANCHOR_END: state
    print("2. the pantry wrote that it needs bread, and the bakery read it at its own node")

    asked_by = []

    # ANCHOR: serve
    async def serve() -> None:
        async for request in bakery.rpc_serve("match.bread"):
            asked_by.append(request.caller)
            crates = min(int(request.payload), 6)
            await asyncio.to_thread(bakery.rpc_respond, request, f"{crates} crates".encode())
    # ANCHOR_END: serve

    serving = asyncio.create_task(serve())
    try:
        # ANCHOR: offer-and-call
        with bakery.advertise_capability("match", "bread", lease_secs=60):
            await until("the pantry finds the offer", lambda: pantry.resolve_capability("match", "bread"))
            provider = pantry.resolve_capability("match", "bread")[0]["node_id"]
            assert provider == bakery_node
            assert await ask(pantry, provider, b"9") == b"6 crates"
        # ANCHOR_END: offer-and-call
        # ANCHOR: who
        assert asked_by[-1]["principal"] == f"token:{pantry_node}/pantry"
        # ANCHOR_END: who
        print("3. the pantry asked for 9 crates and got 6; the bakery saw that the pantry had asked")
    finally:
        serving.cancel()

    # ANCHOR: signal
    async def first_signal():
        async for signal in pantry.on_signal("match.ready"):
            return signal

    hearing = asyncio.create_task(first_signal())
    for _ in range(20):  # a signal is not kept for a late listener, so say it until it is heard
        await asyncio.to_thread(bakery.emit, "match.ready", b"at the back door", scope=f"node:{pantry_node}")
        done, _ = await asyncio.wait({hearing}, timeout=0.5)
        if done:
            break
    signal = await asyncio.wait_for(hearing, 1)
    assert (signal.sender, signal.payload) == (bakery_node, b"at the back door")
    # ANCHOR_END: signal
    print("4. the bakery said that the bread is ready, and the pantry heard it")

    # ANCHOR: refused
    try:
        bakery.set("match/pantry/needs", b"nothing")
        raise AssertionError("the bakery's token must not write")
    except httpx.HTTPStatusError as refused:
        assert refused.response.status_code == 403
    assert pantry.get("match/pantry/needs") == b"bread"
    # ANCHOR_END: refused
    print("5. the bakery's token may not write, and its node refused")
    print("PYTHON QUICKSTART OK")


asyncio.run(main())
