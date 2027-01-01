"""
Integration tests for the mycelium-py HTTP gateway client.

Requires a running Mycelium node with http_port configured.

Run with (CI adds MYCELIUM_LIVE_REQUIRED, which makes a missing node an error, and runs the whole directory):
    # terminal 1 — start a Mycelium node
    GOSSIP_HTTP_PORT=9312 cargo run --bin mycelium -- --port 9302

    # terminal 2
    cd mycelium-py
    pip install -e ".[dev]"
    MYCELIUM_TEST_HOST=127.0.0.1 MYCELIUM_TEST_PORT=9312 pytest tests/live/test_gateway.py -v
"""

import asyncio
import os
import pytest

from mycelium import API, MyceliumAgent, DemandStatus, RpcRequest, MailboxEvent, ProtectedSlotError, ProtectedStreamError

# A live suite: it runs only when MYCELIUM_TEST_HOST names a node, and skips itself otherwise, so a
# directory-wide `pytest mycelium-py/tests` collects it without a node (verification policy rule 3).
# MYCELIUM_TEST_PORT alone is not enough — the reason suites use it for a different node.
pytestmark = pytest.mark.skipif(
    not os.getenv("MYCELIUM_TEST_HOST"),
    reason="MYCELIUM_TEST_HOST not set — the live gateway suite needs a running node",
)

# Default to n-0's HTTP port; override with MYCELIUM_TEST_PORT env var.
TEST_HOST = os.getenv("MYCELIUM_TEST_HOST", "127.0.0.1")
TEST_PORT  = int(os.getenv("MYCELIUM_TEST_PORT", "8100"))


@pytest.fixture
def agent() -> MyceliumAgent:
    return MyceliumAgent(TEST_HOST, TEST_PORT)


class TestHealth:
    def test_health_responds(self, agent: MyceliumAgent) -> None:
        data = agent.health()
        assert data["status"] == "ok"
        assert "node_id" in data
        assert data["api"] == API, "the generation this SDK speaks, which its first call reads here"
        assert "version" not in data

    def test_stats_responds(self, agent: MyceliumAgent) -> None:
        data = agent.stats()
        assert "node_id" in data
        assert "store_entries" in data


class TestCapabilityGateway:
    def test_advertise_returns_handle_id(self, agent: MyceliumAgent) -> None:
        handle = agent.advertise_capability("test", "advertise-probe", interval_secs=5)
        assert handle.handle_id
        handle.drop()

    def test_context_manager_drops_on_exit(self, agent: MyceliumAgent) -> None:
        with agent.advertise_capability("test", "ctx-probe", interval_secs=5) as h:
            assert h.handle_id

    def test_resolve_finds_advertised_cap(self, agent: MyceliumAgent) -> None:
        import time
        with agent.advertise_capability("test", "resolve-probe", interval_secs=5):
            time.sleep(0.2)   # let the gossip settle
            providers = agent.resolve_capability("test", "resolve-probe")
            assert len(providers) >= 1
            p = providers[0]
            assert p["ns"] == "test"
            assert p["name"] == "resolve-probe"
            assert "node_id" in p

    def test_authorized_callers_restricts_resolve(self, agent: MyceliumAgent) -> None:
        import time
        with agent.advertise_capability(
            "test", "auth-probe",
            interval_secs=5,
            authorized_callers=["privileged-caller"],
        ):
            time.sleep(0.2)
            # Unrestricted — should NOT see this capability
            visible_unrestricted = agent.resolve_capability("test", "auth-probe")
            assert len(visible_unrestricted) == 0

            # Privileged caller — should see it
            visible_privileged = agent.resolve_capability(
                "test", "auth-probe", caller_id="privileged-caller"
            )
            assert len(visible_privileged) == 1

            # Different caller — should NOT see it
            visible_other = agent.resolve_capability(
                "test", "auth-probe", caller_id="unprivileged"
            )
            assert len(visible_other) == 0

    def test_drop_tombstones_capability(self, agent: MyceliumAgent) -> None:
        import time
        handle = agent.advertise_capability("test", "drop-probe", interval_secs=5)
        time.sleep(0.2)
        providers_before = agent.resolve_capability("test", "drop-probe")
        assert len(providers_before) >= 1

        handle.drop()
        # Allow time for the tombstone to gossip
        time.sleep(0.5)
        providers_after = agent.resolve_capability("test", "drop-probe")
        assert len(providers_after) == 0


class TestSignalGateway:
    def test_emit_returns_ok(self, agent: MyceliumAgent) -> None:
        ok = agent.emit("test.probe", b"hello")
        assert ok is True

    def test_emit_with_attributes(self, agent: MyceliumAgent) -> None:
        ok = agent.emit("test.probe", b'{"action":"ping"}', scope="cluster")
        assert ok is True

    @pytest.mark.asyncio
    async def test_on_signal_receives_emitted(self, agent: MyceliumAgent) -> None:
        received: list = []

        async def listener() -> None:
            async for sig in agent.on_signal("test.roundtrip"):
                received.append(sig)
                break

        # Start listener then emit after a brief delay
        listener_task = asyncio.create_task(listener())
        await asyncio.sleep(0.05)
        agent.emit("test.roundtrip", b"payload-data")
        await asyncio.wait_for(listener_task, timeout=5.0)

        assert len(received) == 1
        assert received[0].payload == b"payload-data"
        assert received[0].kind == "test.roundtrip"


class TestDemandGateway:
    def test_demand_returns_status(self, agent: MyceliumAgent) -> None:
        status = agent.demand("test", "demand-probe")
        assert isinstance(status, DemandStatus)
        assert status.ns == "test"
        assert status.name == "demand-probe"
        assert status.providers >= 0
        assert status.requirers >= 0
        assert isinstance(status.demand_pressure, float)

    def test_demand_pressure_reflects_providers(self, agent: MyceliumAgent) -> None:
        import time
        with agent.advertise_capability("test", "pressure-probe", interval_secs=5):
            time.sleep(0.2)
            status = agent.demand("test", "pressure-probe")
            assert status.providers >= 1
            assert status.demand_pressure == pytest.approx(0.0, abs=0.1)


class TestKvGateway:
    def test_set_and_get(self, agent: MyceliumAgent) -> None:
        agent.set("gw-test/key1", b"hello-world")
        val = agent.get("gw-test/key1")
        assert val == b"hello-world"

    def test_get_missing_returns_none(self, agent: MyceliumAgent) -> None:
        val = agent.get("gw-test/does-not-exist-xyz")
        assert val is None

    def test_delete_tombstones_key(self, agent: MyceliumAgent) -> None:
        import time
        agent.set("gw-test/delete-me", b"to-be-deleted")
        time.sleep(0.05)
        assert agent.get("gw-test/delete-me") is not None
        agent.delete("gw-test/delete-me")
        assert agent.get("gw-test/delete-me") is None

    def test_keys_lists_written_keys(self, agent: MyceliumAgent) -> None:
        import time
        agent.set("gw-test/k-list-a", b"a")
        agent.set("gw-test/k-list-b", b"b")
        time.sleep(0.05)
        ks = agent.keys(prefix="gw-test/k-list-")
        assert "gw-test/k-list-a" in ks
        assert "gw-test/k-list-b" in ks

    def test_scan_prefix_returns_values(self, agent: MyceliumAgent) -> None:
        import time
        agent.set("gw-test/scan-x", b"val-x")
        agent.set("gw-test/scan-y", b"val-y")
        time.sleep(0.05)
        result = agent.scan_prefix("gw-test/scan-")
        assert result.get("gw-test/scan-x") == b"val-x"
        assert result.get("gw-test/scan-y") == b"val-y"


class TestRpcGatewayServe:
    @pytest.mark.asyncio
    async def test_rpc_serve_receives_request(self, agent: MyceliumAgent) -> None:
        """Verify rpc_serve yields a request and rpc_respond completes the loop."""
        node_id = agent.health()["node_id"]

        received: list[RpcRequest] = []

        async def serve_once() -> None:
            async for req in agent.rpc_serve("gw-test.echo"):
                received.append(req)
                agent.rpc_respond(req, req.payload + b"-reply")
                break

        import asyncio
        server_task = asyncio.create_task(serve_once())
        await asyncio.sleep(0.05)

        # Issue a call to self via rpc_call so we don't need a second node.
        loop = asyncio.get_event_loop()
        reply = await loop.run_in_executor(
            None,
            lambda: agent.rpc_call(node_id, "gw-test.echo", b"ping", timeout_secs=5),
        )
        await asyncio.wait_for(server_task, timeout=5.0)

        assert len(received) == 1
        assert received[0].payload == b"ping"
        assert reply == b"ping-reply"


    @pytest.mark.asyncio
    async def test_a_declaring_serve_stream_is_served_and_a_stray_confirmation_refused(self, agent: MyceliumAgent) -> None:
        """Identity-and-lifecycle I4, PR 3b: the node takes ``stops_on_cancel``, names the stream, and serves it as any
        other on a node that cancels nothing; ``rpc_confirm_stopped`` for a call never cancelled is refused by the SDK
        itself (:class:`CancelNotReceivedError`), and nothing is sent."""
        import asyncio
        from mycelium import CancelNotReceivedError
        node_id = agent.health()["node_id"]
        confirmed: list[bool] = []

        async def serve_once() -> None:
            async for req in agent.rpc_serve("gw-test.declared-echo", stops_on_cancel=True):
                assert req.stream, "the node names the stream"
                try:
                    agent.rpc_confirm_stopped(req)
                    confirmed.append(True)
                except CancelNotReceivedError:
                    confirmed.append(False)
                agent.rpc_respond(req, req.payload + b"-reply")
                break

        server_task = asyncio.create_task(serve_once())
        await asyncio.sleep(0.3)
        loop = asyncio.get_event_loop()
        reply = await loop.run_in_executor(
            None, lambda: agent.rpc_call(node_id, "gw-test.declared-echo", b"ping", timeout_secs=5),
        )
        await asyncio.wait_for(server_task, timeout=5.0)
        assert confirmed == [False]
        assert reply == b"ping-reply"


class TestMailboxGateway:
    @pytest.mark.asyncio
    async def test_deliver_and_receive(self, agent: MyceliumAgent) -> None:
        """Deliver a mailbox event to self and receive it via the SSE stream."""
        import asyncio
        node_id = agent.health()["node_id"]
        received: list[MailboxEvent] = []

        async def recv_one() -> None:
            async for event in agent.mailbox("gw-test.task"):
                received.append(event)
                break

        recv_task = asyncio.create_task(recv_one())
        await asyncio.sleep(0.05)

        agent.deliver_event(node_id, "gw-test.task", b"task-payload")
        await asyncio.wait_for(recv_task, timeout=10.0)

        assert len(received) == 1
        assert received[0].payload == b"task-payload"
        assert received[0].kind == "gw-test.task"


class TestLogGateway:
    """The ordered log, and the streams the log routes do not read (CR1's follow-up, 2026-11-12)."""

    def test_append_and_scan_round_trip(self, agent: MyceliumAgent) -> None:
        import time
        stream = f"py-test-log-{time.time_ns()}"
        first = agent.append(stream, b"entry-1")
        second = agent.append(stream, b"entry-2")
        assert second > first
        assert [e.value for e in agent.scan_log(stream)] == [b"entry-1", b"entry-2"]

    @pytest.mark.asyncio
    async def test_subscribe_log_delivers_an_application_stream(self, agent: MyceliumAgent) -> None:
        import time
        stream = f"py-test-sub-{time.time_ns()}"
        agent.append(stream, b"one")

        async def first() -> bytes:
            async for entry in agent.subscribe_log(stream):
                return entry.value
            raise AssertionError("the stream ended without an entry")

        assert await asyncio.wait_for(first(), timeout=10.0) == b"one"

    @pytest.mark.parametrize("stream", ["cn/py-live/offers", "wiki/py-live/proposals", "reason/py-live/n"])
    def test_scan_log_refuses_a_component_owned_stream(self, agent: MyceliumAgent, stream: str) -> None:
        with pytest.raises(ProtectedStreamError) as e:
            agent.scan_log(stream)
        assert e.value.stream == stream
        assert e.value.response.status_code == 403

    @pytest.mark.asyncio
    @pytest.mark.parametrize("verb", ["subscribe_log", "subscribe_log_group"])
    async def test_a_subscription_to_a_component_owned_stream_is_refused_before_any_entry(
        self, agent: MyceliumAgent, verb: str,
    ) -> None:
        stream = "reason/py-live/n"
        gen = agent.subscribe_log(stream) if verb == "subscribe_log" else agent.subscribe_log_group(stream, "py-live")
        with pytest.raises(ProtectedStreamError) as e:
            await asyncio.wait_for(gen.__anext__(), timeout=10.0)
        assert e.value.stream == stream
        assert "/gateway/reason/trace/" in e.value.message

    # The slot decision (2026-11-12): the cross-group route proposes on application slots only.
    @pytest.mark.parametrize("slot", ["cn/py-live/award", "capauthz/py-live/x", "electorate/py-live/1",
                                      "ae-seat/py-live/x/0", "clog/py-live/g/claim", "lock/py-live",
                                      "leader/py-live", "consistent/py-live"])
    def test_cross_group_propose_refuses_a_component_owned_slot(self, agent: MyceliumAgent, slot: str) -> None:
        with pytest.raises(ProtectedSlotError) as e:
            agent.cross_group_propose(slot, b"forged", [{"group": "py-live", "quorum": 0.5}])
        assert e.value.slot == slot
        assert e.value.response.status_code == 403


class TestScatterGateway:
    def test_scatter_to_self_returns_reply(self, agent: MyceliumAgent) -> None:
        """Scatter to a single target (self) using an echo RPC registered externally.

        This test requires the test node to have an RPC handler for
        ``"gw-test.scatter-echo"`` registered. Since the integration fixture
        doesn't start one, this test is marked xfail when no handler is
        present (504 response).
        """
        import pytest as _pytest
        node_id = agent.health()["node_id"]
        try:
            replies = agent.scatter_gather(
                [node_id], "gw-test.scatter-echo", b"scatter-ping",
                min_ok=1, timeout_secs=2,
            )
            assert len(replies) >= 1
            assert replies[0]["sender"] == node_id
        except TimeoutError:
            _pytest.xfail("No scatter-echo handler registered on the test node")
